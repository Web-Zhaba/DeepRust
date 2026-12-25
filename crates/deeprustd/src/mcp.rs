//! Zero-dependency stdio MCP (Model Context Protocol) server for `deeprustd`.
//!
//! Speaks newline-delimited JSON-RPC 2.0 over stdin/stdout with zero external
//! crates. Never write non-JSON text to stdout while running `--mcp`.

use deeprust_core::config::{Config, DisplayMode};
use deeprust_core::hid::list_devices;
use deeprust_core::ipc;
use deeprust_core::logger;
use deeprust_core::protocol::{
    active_frame_len, build_close_report, build_update_report_with_alert, format_hex,
};
use deeprust_core::sysinfo::SystemSpecs;
use deeprust_core::telemetry::{TelemetryCollector, TelemetrySnapshot};
use deeprust_core::DeviceInfo;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const MCP_PROTOCOL_VERSION: &str = "2024-11-05";
const MAX_JSON_DEPTH: usize = 64;
const MAX_MCP_LINE_BYTES: usize = 1_048_576;
const MAX_BATCH_LEN: usize = 128;

/// Minimal JSON value representation with zero external dependencies.
#[derive(Debug, Clone, PartialEq)]
pub enum JsonValue {
    Null,
    Bool(bool),
    Int(i64),
    Number(f64),
    String(String),
    Array(Vec<JsonValue>),
    Object(Vec<(String, JsonValue)>),
}

impl JsonValue {
    pub fn obj(fields: Vec<(&str, JsonValue)>) -> Self {
        Self::Object(
            fields
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect(),
        )
    }

    pub fn str(s: impl Into<String>) -> Self {
        Self::String(s.into())
    }

    pub fn int(n: i64) -> Self {
        Self::Int(n)
    }

    pub fn get(&self, key: &str) -> Option<&JsonValue> {
        match self {
            Self::Object(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Int(n) => Some(*n),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Int(n) => Some(*n as f64),
            Self::Number(n) if n.is_finite() => Some(*n),
            _ => None,
        }
    }

    /// Serialize this value to compact JSON text.
    pub fn to_json_string(&self) -> String {
        let mut out = String::new();
        self.write_json(&mut out);
        out
    }

    fn write_json(&self, out: &mut String) {
        match self {
            Self::Null => out.push_str("null"),
            Self::Bool(true) => out.push_str("true"),
            Self::Bool(false) => out.push_str("false"),
            Self::Int(n) => out.push_str(&n.to_string()),
            Self::Number(n) => {
                if !n.is_finite() {
                    out.push_str("null");
                } else {
                    let s = n.to_string();
                    out.push_str(&s);
                    if !s.contains('.') && !s.contains('e') && !s.contains('E') {
                        out.push_str(".0");
                    }
                }
            }
            Self::String(s) => write_json_string(s, out),
            Self::Array(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    item.write_json(out);
                }
                out.push(']');
            }
            Self::Object(entries) => {
                out.push('{');
                for (i, (k, v)) in entries.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write_json_string(k, out);
                    out.push(':');
                    v.write_json(out);
                }
                out.push('}');
            }
        }
    }
}

fn write_json_string(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                use std::fmt::Write as _;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Parse a JSON text document into a [`JsonValue`].
pub fn parse_json(input: &str) -> Result<JsonValue, String> {
    let mut parser = JsonParser::new(input);
    let value = parser.parse_value(0)?;
    parser.skip_ws();
    if !parser.is_eof() {
        return Err(format!(
            "unexpected trailing character at byte {}",
            parser.pos
        ));
    }
    Ok(value)
}

struct JsonParser<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

fn fmt_byte(b: u8) -> String {
    if b.is_ascii_graphic() || b == b' ' {
        format!("'{}'", b as char)
    } else {
        format!("0x{b:02X}")
    }
}

impl<'a> JsonParser<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
        }
    }

    fn is_eof(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while let Some(b) = self.peek() {
            if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn expect_byte(&mut self, expected: u8) -> Result<(), String> {
        match self.peek() {
            Some(b) if b == expected => {
                self.pos += 1;
                Ok(())
            }
            Some(b) => Err(format!(
                "expected '{}' at byte {}, found {}",
                expected as char,
                self.pos,
                fmt_byte(b)
            )),
            None => Err(format!(
                "expected '{}' at byte {}, found EOF",
                expected as char, self.pos
            )),
        }
    }

    fn parse_value(&mut self, depth: usize) -> Result<JsonValue, String> {
        if depth > MAX_JSON_DEPTH {
            return Err("JSON nesting depth exceeded".to_string());
        }
        self.skip_ws();
        match self.peek() {
            Some(b'n') => {
                self.consume_literal(b"null")?;
                Ok(JsonValue::Null)
            }
            Some(b't') => {
                self.consume_literal(b"true")?;
                Ok(JsonValue::Bool(true))
            }
            Some(b'f') => {
                self.consume_literal(b"false")?;
                Ok(JsonValue::Bool(false))
            }
            Some(b'"') => self.parse_string().map(JsonValue::String),
            Some(b'[') => self.parse_array(depth + 1),
            Some(b'{') => self.parse_object(depth + 1),
            Some(b'-' | b'0'..=b'9') => self.parse_number(),
            Some(b) => Err(format!(
                "unexpected byte {} at byte {}",
                fmt_byte(b),
                self.pos
            )),
            None => Err("unexpected end of JSON input".to_string()),
        }
    }

    fn consume_literal(&mut self, lit: &[u8]) -> Result<(), String> {
        let end = self.pos + lit.len();
        if end <= self.bytes.len() && &self.bytes[self.pos..end] == lit {
            self.pos = end;
            Ok(())
        } else {
            Err(format!("invalid token at byte {}", self.pos))
        }
    }

    fn parse_number(&mut self) -> Result<JsonValue, String> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => {
                self.pos += 1;
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err(format!("invalid number at byte {start}")),
        }
        let mut has_frac_or_exp = false;
        if self.peek() == Some(b'.') {
            has_frac_or_exp = true;
            self.pos += 1;
            let frac_start = self.pos;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
            if self.pos == frac_start {
                return Err(format!("invalid fractional number at byte {start}"));
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            has_frac_or_exp = true;
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            let exp_start = self.pos;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
            if self.pos == exp_start {
                return Err(format!("invalid exponent in number at byte {start}"));
            }
        }
        let slice = &self.src[start..self.pos];
        if !has_frac_or_exp {
            if let Ok(i) = slice.parse::<i64>() {
                return Ok(JsonValue::Int(i));
            }
        }
        let n = slice
            .parse::<f64>()
            .map_err(|_| format!("invalid number '{slice}' at byte {start}"))?;
        if !n.is_finite() {
            return Err(format!("non-finite number '{slice}' at byte {start}"));
        }
        Ok(JsonValue::Number(n))
    }

    fn parse_string(&mut self) -> Result<String, String> {
        self.expect_byte(b'"')?;
        let mut out = String::new();
        while !self.is_eof() {
            let start = self.pos;
            let rest = &self.src[start..];
            let ch = rest
                .chars()
                .next()
                .ok_or_else(|| "unterminated string".to_string())?;
            self.pos += ch.len_utf8();

            match ch {
                '"' => return Ok(out),
                '\\' => {
                    let esc = self
                        .peek()
                        .ok_or_else(|| "unterminated escape sequence".to_string())?;
                    self.pos += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\x08'),
                        b'f' => out.push('\x0c'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let code = self.parse_hex_u16()?;
                            if (0xD800..=0xDBFF).contains(&code) {
                                // High surrogate must be followed by a low surrogate (\uXXXX).
                                if self.peek() != Some(b'\\')
                                    || self.bytes.get(self.pos + 1) != Some(&b'u')
                                {
                                    return Err("unpaired UTF-16 high surrogate".to_string());
                                }
                                self.pos += 2;
                                let low = self.parse_hex_u16()?;
                                if !(0xDC00..=0xDFFF).contains(&low) {
                                    return Err("invalid UTF-16 low surrogate".to_string());
                                }
                                let combined = 0x1_0000
                                    + (((code - 0xD800) as u32) << 10)
                                    + ((low - 0xDC00) as u32);
                                let decoded = char::from_u32(combined)
                                    .ok_or_else(|| "invalid Unicode scalar value".to_string())?;
                                out.push(decoded);
                            } else if (0xDC00..=0xDFFF).contains(&code) {
                                return Err("unexpected UTF-16 low surrogate".to_string());
                            } else {
                                let decoded = char::from_u32(code as u32)
                                    .ok_or_else(|| "invalid Unicode code unit".to_string())?;
                                out.push(decoded);
                            }
                        }
                        other => {
                            return Err(format!("invalid escape byte {}", fmt_byte(other)));
                        }
                    }
                }
                c if (c as u32) < 0x20 => {
                    return Err(format!("unescaped control character U+{:04X}", c as u32));
                }
                c => out.push(c),
            }
        }
        Err("unterminated string".to_string())
    }

    fn parse_hex_u16(&mut self) -> Result<u16, String> {
        let end = self
            .pos
            .checked_add(4)
            .ok_or_else(|| "incomplete \\uXXXX escape".to_string())?;
        let Some(slice) = self.bytes.get(self.pos..end) else {
            return Err("incomplete \\uXXXX escape".to_string());
        };
        if !slice.iter().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!("invalid \\uXXXX escape at byte {}", self.pos));
        }
        let hex = std::str::from_utf8(slice)
            .map_err(|_| format!("invalid \\uXXXX escape at byte {}", self.pos))?;
        let val = u16::from_str_radix(hex, 16)
            .map_err(|_| format!("invalid \\uXXXX escape '\\u{hex}'"))?;
        self.pos = end;
        Ok(val)
    }

    fn parse_array(&mut self, depth: usize) -> Result<JsonValue, String> {
        self.expect_byte(b'[')?;
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(JsonValue::Array(items));
        }
        loop {
            items.push(self.parse_value(depth)?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b']') => {
                    self.pos += 1;
                    return Ok(JsonValue::Array(items));
                }
                _ => return Err(format!("expected ',' or ']' at byte {}", self.pos)),
            }
        }
    }

    fn parse_object(&mut self, depth: usize) -> Result<JsonValue, String> {
        self.expect_byte(b'{')?;
        let mut entries = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(JsonValue::Object(entries));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(format!("expected object key string at byte {}", self.pos));
            }
            let key = self.parse_string()?;
            self.skip_ws();
            self.expect_byte(b':')?;
            let val = self.parse_value(depth)?;
            if let Some((_, existing)) = entries.iter_mut().find(|(k, _)| k == &key) {
                *existing = val;
            } else {
                entries.push((key, val));
            }
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(JsonValue::Object(entries));
                }
                _ => return Err(format!("expected ',' or '}}' at byte {}", self.pos)),
            }
        }
    }
}

pub struct McpServer {
    config_path: PathBuf,
    collector: TelemetryCollector,
    demo: bool,
    pid_filter: Option<u16>,
    warmed: bool,
    last_snap: Option<TelemetrySnapshot>,
    last_sample_at: Option<Instant>,
}

impl McpServer {
    #[cfg(test)]
    pub fn new(config_path: PathBuf, demo: bool) -> Self {
        Self::with_pid_filter(config_path, demo, None)
    }

    pub fn with_pid_filter(config_path: PathBuf, demo: bool, pid_filter: Option<u16>) -> Self {
        Self {
            config_path,
            collector: TelemetryCollector::new(demo),
            demo,
            pid_filter,
            warmed: false,
            last_snap: None,
            last_sample_at: None,
        }
    }

    fn sample_for_status(&mut self) -> TelemetrySnapshot {
        if !self.warmed {
            let first = self.collector.sample();
            self.warmed = true;
            let snap = if self.demo {
                first
            } else {
                std::thread::sleep(Duration::from_millis(200));
                self.collector.sample()
            };
            self.last_snap = Some(snap.clone());
            self.last_sample_at = Some(Instant::now());
            return snap;
        }
        let snap = self.collector.sample();
        self.last_snap = Some(snap.clone());
        self.last_sample_at = Some(Instant::now());
        snap
    }

    fn sample_for_log(&mut self) -> TelemetrySnapshot {
        if let (Some(snap), Some(at)) = (&self.last_snap, self.last_sample_at) {
            if at.elapsed() < Duration::from_secs(2) {
                return snap.clone();
            }
        }
        let snap = self.collector.sample();
        self.warmed = true;
        self.last_snap = Some(snap.clone());
        self.last_sample_at = Some(Instant::now());
        snap
    }

    /// Process a single JSON-RPC line. Returns `None` for blank lines and notifications.
    pub fn handle_line(&mut self, line: &str) -> Option<String> {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return None;
        }
        let msg = match parse_json(trimmed) {
            Ok(v) => v,
            Err(e) => {
                return Some(
                    jsonrpc_error(JsonValue::Null, -32700, &format!("Parse error: {e}"))
                        .to_json_string(),
                );
            }
        };
        self.handle_message(&msg).map(|v| v.to_json_string())
    }

    fn handle_message(&mut self, msg: &JsonValue) -> Option<JsonValue> {
        if let JsonValue::Array(items) = msg {
            if items.is_empty() {
                return Some(jsonrpc_error(
                    JsonValue::Null,
                    -32600,
                    "Invalid Request: empty batch",
                ));
            }
            if items.len() > MAX_BATCH_LEN {
                return Some(jsonrpc_error(
                    JsonValue::Null,
                    -32600,
                    "Invalid Request: batch too large",
                ));
            }
            let mut responses = Vec::new();
            for item in items {
                if let Some(resp) = self.handle_single_message(item) {
                    responses.push(resp);
                }
            }
            return (!responses.is_empty()).then_some(JsonValue::Array(responses));
        }
        self.handle_single_message(msg)
    }

    fn handle_single_message(&mut self, msg: &JsonValue) -> Option<JsonValue> {
        if !matches!(msg, JsonValue::Object(_)) {
            return Some(jsonrpc_error(JsonValue::Null, -32600, "Invalid Request"));
        }

        if msg.get("jsonrpc").and_then(JsonValue::as_str) != Some("2.0") {
            return Some(jsonrpc_error(
                JsonValue::Null,
                -32600,
                "Invalid Request: expected jsonrpc 2.0",
            ));
        }

        let id = match msg.get("id") {
            None => None,
            Some(v @ (JsonValue::String(_) | JsonValue::Int(_))) => Some(v.clone()),
            Some(_) => {
                return Some(jsonrpc_error(
                    JsonValue::Null,
                    -32600,
                    "Invalid Request: id must be a string or integer",
                ));
            }
        };

        let Some(method) = msg.get("method").and_then(JsonValue::as_str) else {
            return Some(jsonrpc_error(
                id.unwrap_or(JsonValue::Null),
                -32600,
                "Invalid Request: missing method",
            ));
        };

        let params = msg.get("params");
        if let Some(p) = params {
            if !matches!(p, JsonValue::Object(_) | JsonValue::Array(_)) {
                return Some(jsonrpc_error(
                    id.unwrap_or(JsonValue::Null),
                    -32600,
                    "Invalid Request: params must be an object or array",
                ));
            }
        }

        // Notifications have no `id` and MUST NOT produce a response.
        let id = id?;

        let resp = match method {
            "initialize" => jsonrpc_result(
                id,
                JsonValue::obj(vec![
                    ("protocolVersion", JsonValue::str(MCP_PROTOCOL_VERSION)),
                    (
                        "capabilities",
                        JsonValue::obj(vec![("tools", JsonValue::obj(vec![]))]),
                    ),
                    (
                        "serverInfo",
                        JsonValue::obj(vec![
                            ("name", JsonValue::str("deeprustd")),
                            ("version", JsonValue::str(env!("CARGO_PKG_VERSION"))),
                        ]),
                    ),
                ]),
            ),
            "ping" => jsonrpc_result(id, JsonValue::obj(vec![])),
            "tools/list" => jsonrpc_result(id, tools_list_result()),
            "tools/call" => {
                let result = self.handle_tool_call(params);
                jsonrpc_result(id, result)
            }
            _ => jsonrpc_error(id, -32601, &format!("Method not found: {method}")),
        };
        Some(resp)
    }

    fn handle_tool_call(&mut self, params: Option<&JsonValue>) -> JsonValue {
        let Some(params) = params else {
            return tool_error("missing params for tools/call");
        };
        let Some(name) = params.get("name").and_then(JsonValue::as_str) else {
            return tool_error("missing tool name in tools/call");
        };
        let empty = JsonValue::obj(vec![]);
        let args = match params.get("arguments") {
            None | Some(JsonValue::Null) => &empty,
            Some(v @ JsonValue::Object(_)) => v,
            Some(_) => return tool_error("tool arguments must be an object"),
        };

        match name {
            "list_devices" => {
                if let Err(e) = check_allowed_args(args, &[]) {
                    return tool_error(&e);
                }
                self.tool_list_devices()
            }
            "get_status" => {
                if let Err(e) = check_allowed_args(args, &[]) {
                    return tool_error(&e);
                }
                self.tool_get_status()
            }
            "get_config" => {
                if let Err(e) = check_allowed_args(args, &[]) {
                    return tool_error(&e);
                }
                self.tool_get_config()
            }
            "set_mode" => {
                if let Err(e) = check_allowed_args(args, &["mode"]) {
                    return tool_error(&e);
                }
                self.tool_set_mode(args)
            }
            "set_power" => {
                if let Err(e) = check_allowed_args(args, &["screen_on"]) {
                    return tool_error(&e);
                }
                self.tool_set_power(args)
            }
            "get_log" => {
                if let Err(e) = check_allowed_args(args, &["lines"]) {
                    return tool_error(&e);
                }
                self.tool_get_log(args)
            }
            "get_specs" => {
                if let Err(e) = check_allowed_args(args, &[]) {
                    return tool_error(&e);
                }
                self.tool_get_specs()
            }
            "get_rgb_status" => {
                if let Err(e) = check_allowed_args(args, &[]) {
                    return tool_error(&e);
                }
                self.tool_get_rgb_status()
            }
            "set_rgb_lighting" => {
                if let Err(e) = check_allowed_args(
                    args,
                    &[
                        "enabled",
                        "mode",
                        "primary_color",
                        "secondary_color",
                        "brightness",
                        "speed",
                        "reverse",
                        "target_channel",
                        "scene",
                    ],
                ) {
                    return tool_error(&e);
                }
                self.tool_set_rgb_lighting(args)
            }
            other => tool_error(&format!("unknown tool: {}", sanitize_text(other, false))),
        }
    }

    fn tool_list_devices(&self) -> JsonValue {
        let devices = list_devices();
        let arr: Vec<JsonValue> = devices.iter().map(device_to_json).collect();
        tool_text(&JsonValue::Array(arr).to_json_string())
    }

    fn rgb_config_path(&self) -> PathBuf {
        if self.config_path.file_name().is_some()
            && self
                .config_path
                .parent()
                .is_some_and(|p| !p.as_os_str().is_empty())
        {
            self.config_path.with_file_name("rgb.toml")
        } else {
            deeprust_core::RgbConfig::default_path()
        }
    }

    fn tool_get_rgb_status(&self) -> JsonValue {
        let rcfg = deeprust_core::RgbConfig::load_or_default(&self.rgb_config_path());
        let ctrl = deeprust_core::RgbController::new(self.demo);
        let st = ctrl.status();
        let ch = if rcfg.target_channel == deeprust_core::CHANNEL_ALL {
            JsonValue::str("all")
        } else {
            JsonValue::int(rcfg.target_channel as i64)
        };
        let payload = JsonValue::obj(vec![
            ("connected", JsonValue::Bool(st.connected)),
            (
                "vendor",
                JsonValue::str(if st.connected {
                    st.vendor.as_str()
                } else {
                    "none"
                }),
            ),
            (
                "device_name",
                JsonValue::str(sanitize_text(&st.device_name, false)),
            ),
            (
                "firmware",
                JsonValue::str(sanitize_text(&st.firmware, false)),
            ),
            ("enabled", JsonValue::Bool(rcfg.enabled)),
            ("mode", JsonValue::str(rcfg.mode.as_str())),
            (
                "primary_color",
                JsonValue::str(deeprust_core::rgb::format_hex_color(rcfg.primary_color)),
            ),
            (
                "secondary_color",
                JsonValue::str(deeprust_core::rgb::format_hex_color(rcfg.secondary_color)),
            ),
            ("brightness", JsonValue::int(rcfg.brightness as i64)),
            ("speed", JsonValue::int(rcfg.speed as i64)),
            ("reverse", JsonValue::Bool(rcfg.reverse)),
            ("target_channel", ch),
            (
                "scene",
                JsonValue::str(rcfg.active_scene.map(|s| s.as_str()).unwrap_or("none")),
            ),
            ("night_enabled", JsonValue::Bool(rcfg.night_enabled)),
        ]);
        tool_text(&payload.to_json_string())
    }

    fn tool_set_rgb_lighting(&mut self, args: &JsonValue) -> JsonValue {
        let path = self.rgb_config_path();
        let mut rcfg = deeprust_core::RgbConfig::load_or_default(&path);

        if let Some(v) = args.get("scene") {
            let Some(sc_s) = v.as_str() else {
                return tool_error("invalid 'scene': expected string (work, game, or night)");
            };
            let Some(sc) = deeprust_core::RgbSceneId::parse(sc_s) else {
                return tool_error("invalid scene (expected work, game, or night)");
            };
            rcfg.apply_scene(sc);
        }
        // Apply `mode` before explicit `enabled` so {"mode":"static","enabled":false} stays off.
        if let Some(v) = args.get("mode") {
            let Some(m_s) = v.as_str() else {
                return tool_error("invalid 'mode': expected string");
            };
            let Some(m) = deeprust_core::RgbMode::parse(m_s) else {
                return tool_error("invalid RGB mode");
            };
            rcfg.mode = m;
            rcfg.enabled = m != deeprust_core::RgbMode::Off;
            rcfg.active_scene = None;
        }
        if let Some(v) = args.get("enabled") {
            let Some(en) = v.as_bool() else {
                return tool_error("invalid 'enabled': expected boolean");
            };
            rcfg.enabled = en;
        }
        if let Some(v) = args.get("primary_color") {
            let Some(c_s) = v.as_str() else {
                return tool_error("invalid 'primary_color': expected #RRGGBB string");
            };
            let Some(c) = deeprust_core::rgb::parse_hex_color(c_s) else {
                return tool_error("invalid primary_color (expected #RRGGBB)");
            };
            rcfg.primary_color = c;
            rcfg.active_scene = None;
        }
        if let Some(v) = args.get("secondary_color") {
            let Some(c_s) = v.as_str() else {
                return tool_error("invalid 'secondary_color': expected #RRGGBB string");
            };
            let Some(c) = deeprust_core::rgb::parse_hex_color(c_s) else {
                return tool_error("invalid secondary_color (expected #RRGGBB)");
            };
            rcfg.secondary_color = c;
            rcfg.active_scene = None;
        }
        if let Some(v) = args.get("brightness") {
            let Some(b) = v.as_i64().filter(|n| (0..=100).contains(n)) else {
                return tool_error("invalid 'brightness': expected integer 0..=100");
            };
            rcfg.brightness = b as u8;
        }
        if let Some(v) = args.get("speed") {
            let Some(sp) = v.as_i64().filter(|n| (1..=10).contains(n)) else {
                return tool_error("invalid 'speed': expected integer 1..=10");
            };
            rcfg.speed = sp as u8;
        }
        if let Some(v) = args.get("reverse") {
            let Some(rev) = v.as_bool() else {
                return tool_error("invalid 'reverse': expected boolean");
            };
            rcfg.reverse = rev;
        }
        if let Some(ch_v) = args.get("target_channel") {
            match ch_v {
                JsonValue::String(s) => {
                    let trimmed = s.trim();
                    if trimmed.eq_ignore_ascii_case("all") {
                        rcfg.target_channel = deeprust_core::CHANNEL_ALL;
                    } else if let Some(n) = match trimmed {
                        "0" => Some(0),
                        "1" => Some(1),
                        "2" => Some(2),
                        "3" => Some(3),
                        _ => None,
                    } {
                        rcfg.target_channel = n;
                    } else {
                        return tool_error(
                            "invalid 'target_channel': expected \"all\", \"0\"..\"3\", or integer 0..=3",
                        );
                    }
                }
                JsonValue::Int(n) if (0..=3).contains(n) => {
                    rcfg.target_channel = *n as u8;
                }
                _ => {
                    return tool_error(
                        "invalid 'target_channel': expected \"all\", \"0\"..\"3\", or integer 0..=3",
                    );
                }
            }
        }

        let cfg = Config::load_or_default(&self.config_path);
        let temp_c = if rcfg.effective_mode() == deeprust_core::RgbMode::TempReactive {
            let snap = self.sample_for_status();
            match rcfg.temp_source {
                deeprust_core::rgb::RgbTempSource::Cpu => snap.cpu_temp_c,
                deeprust_core::rgb::RgbTempSource::Gpu => snap.gpu_temp_c,
            }
        } else {
            0.0
        };

        let (connected, vendor, controller_error) = if !self.demo {
            if let Err(e) = rcfg.save(&path) {
                return tool_error(&format!("failed to save rgb.toml: {e}"));
            }
            let mut ctrl = deeprust_core::RgbController::new(false);
            ctrl.apply_now(&rcfg, temp_c, cfg.crit_temp_c);
            let st = ctrl.status();
            let vendor = if st.connected {
                st.vendor.as_str()
            } else {
                "none"
            };
            (st.connected, vendor, sanitize_text(&st.last_error, false))
        } else {
            let mut ctrl = deeprust_core::RgbController::new(true);
            ctrl.apply_now(&rcfg, temp_c, cfg.crit_temp_c);
            let st = ctrl.status();
            let vendor = if st.connected {
                st.vendor.as_str()
            } else {
                "none"
            };
            (st.connected, vendor, sanitize_text(&st.last_error, false))
        };

        let ch = if rcfg.target_channel == deeprust_core::CHANNEL_ALL {
            JsonValue::str("all")
        } else {
            JsonValue::int(rcfg.target_channel as i64)
        };
        tool_text(
            &JsonValue::obj(vec![
                ("ok", JsonValue::Bool(true)),
                ("mode", JsonValue::str(rcfg.mode.as_str())),
                ("enabled", JsonValue::Bool(rcfg.enabled)),
                (
                    "primary_color",
                    JsonValue::str(deeprust_core::rgb::format_hex_color(rcfg.primary_color)),
                ),
                (
                    "secondary_color",
                    JsonValue::str(deeprust_core::rgb::format_hex_color(rcfg.secondary_color)),
                ),
                ("brightness", JsonValue::int(rcfg.brightness as i64)),
                ("speed", JsonValue::int(rcfg.speed as i64)),
                ("reverse", JsonValue::Bool(rcfg.reverse)),
                ("target_channel", ch),
                (
                    "scene",
                    JsonValue::str(rcfg.active_scene.map(|s| s.as_str()).unwrap_or("none")),
                ),
                ("connected", JsonValue::Bool(connected)),
                ("vendor", JsonValue::str(vendor)),
                ("controller_error", JsonValue::str(controller_error)),
            ])
            .to_json_string(),
        )
    }

    fn tool_get_status(&mut self) -> JsonValue {
        let cfg = Config::load_or_default(&self.config_path);
        let devices = list_devices();
        let selected = crate::select_device(&devices, &cfg.device_serial, self.pid_filter);
        let proto = crate::resolve_protocol(&devices, &cfg.device_serial, self.pid_filter);

        let mut snap = self.sample_for_status();
        snap.apply_psu_rating(cfg.psu_rated_w);

        let round1 = |v: f32| ((v as f64) * 10.0).round() / 10.0;

        let fans: Vec<JsonValue> = snap
            .fans
            .iter()
            .map(|f| {
                JsonValue::obj(vec![
                    ("id", JsonValue::str(sanitize_text(&f.id, false))),
                    ("label", JsonValue::str(sanitize_text(&f.label, false))),
                    ("rpm", JsonValue::int(f.rpm as i64)),
                ])
            })
            .collect();

        let gpus: Vec<JsonValue> = snap
            .gpus
            .iter()
            .map(|g| {
                JsonValue::obj(vec![
                    ("name", JsonValue::str(sanitize_text(&g.name, false))),
                    ("temp_c", JsonValue::Number(g.temp_c as f64)),
                    ("usage_pct", JsonValue::Number(g.usage_pct as f64)),
                    ("power_w", JsonValue::Number(g.power_w as f64)),
                    ("clock_mhz", JsonValue::Number(g.clock_mhz as f64)),
                    ("vram_used_mb", JsonValue::int(g.vram_used_mb as i64)),
                    ("vram_total_mb", JsonValue::int(g.vram_total_mb as i64)),
                    ("discrete", JsonValue::Bool(g.discrete)),
                ])
            })
            .collect();

        let disks: Vec<JsonValue> = snap
            .disks
            .iter()
            .map(|d| {
                JsonValue::obj(vec![
                    ("label", JsonValue::str(sanitize_text(&d.label, false))),
                    ("mount", JsonValue::str(sanitize_text(&d.mount, false))),
                    ("used_gb", JsonValue::Number(round1(d.used_gb))),
                    ("total_gb", JsonValue::Number(round1(d.total_gb))),
                    ("usage_pct", JsonValue::Number(round1(d.usage_pct))),
                ])
            })
            .collect();

        let active_mode = if cfg.auto_cycle {
            "auto"
        } else {
            cfg.mode.as_str()
        };

        let payload = JsonValue::obj(vec![
            (
                "source",
                JsonValue::str(sanitize_text(snap.source_note, false)),
            ),
            (
                "psu_source",
                JsonValue::str(if snap.psu_source.is_empty() {
                    "estimated".to_string()
                } else {
                    sanitize_text(snap.psu_source, false)
                }),
            ),
            ("needs_admin", JsonValue::Bool(snap.needs_admin)),
            (
                "cpu_name",
                JsonValue::str(sanitize_text(&snap.cpu_name, false)),
            ),
            (
                "cpu",
                JsonValue::obj(vec![
                    ("temp_c", JsonValue::Number(snap.cpu_temp_c as f64)),
                    ("usage_pct", JsonValue::Number(snap.cpu_usage_pct as f64)),
                    ("power_w", JsonValue::Number(snap.cpu_power_w as f64)),
                    ("clock_mhz", JsonValue::Number(snap.cpu_clock_mhz as f64)),
                ]),
            ),
            (
                "gpu",
                JsonValue::obj(vec![
                    ("temp_c", JsonValue::Number(snap.gpu_temp_c as f64)),
                    ("usage_pct", JsonValue::Number(snap.gpu_usage_pct as f64)),
                    ("power_w", JsonValue::Number(snap.gpu_power_w as f64)),
                    ("clock_mhz", JsonValue::Number(snap.gpu_clock_mhz as f64)),
                ]),
            ),
            ("gpus", JsonValue::Array(gpus)),
            (
                "psu",
                JsonValue::obj(vec![
                    ("temp_c", JsonValue::Number(snap.psu_temp_c as f64)),
                    ("usage_pct", JsonValue::Number(snap.psu_usage_pct as f64)),
                    ("power_w", JsonValue::Number(snap.psu_power_w as f64)),
                    ("fan_rpm", JsonValue::int(snap.psu_fan_rpm as i64)),
                ]),
            ),
            (
                "ram",
                JsonValue::obj(vec![
                    ("usage_pct", JsonValue::Number(snap.ram_usage_pct as f64)),
                    ("used_mb", JsonValue::int(snap.ram_used_mb as i64)),
                    ("total_mb", JsonValue::int(snap.ram_total_mb as i64)),
                ]),
            ),
            ("ram_speed_mhz", JsonValue::int(snap.ram_speed_mhz as i64)),
            ("disks", JsonValue::Array(disks)),
            (
                "disk_read_mb_s",
                JsonValue::Number(round1(snap.disk_read_mb_s)),
            ),
            (
                "disk_write_mb_s",
                JsonValue::Number(round1(snap.disk_write_mb_s)),
            ),
            ("net_up_kb_s", JsonValue::Number(round1(snap.net_up_kb_s))),
            (
                "net_down_kb_s",
                JsonValue::Number(round1(snap.net_down_kb_s)),
            ),
            ("fans", JsonValue::Array(fans)),
            (
                "config",
                JsonValue::obj(vec![
                    ("screen_on", JsonValue::Bool(cfg.screen_on)),
                    ("mode", JsonValue::str(active_mode)),
                    ("base_mode", JsonValue::str(cfg.mode.as_str())),
                    ("auto_cycle", JsonValue::Bool(cfg.auto_cycle)),
                    ("unit", JsonValue::str(cfg.unit.as_str())),
                    (
                        "rotate_secs",
                        JsonValue::int(cfg.rotate_interval.secs() as i64),
                    ),
                    ("poll_ms", JsonValue::int(cfg.poll_ms as i64)),
                ]),
            ),
            (
                "device",
                selected.map(device_to_json).unwrap_or(JsonValue::Null),
            ),
            ("protocol", JsonValue::str(proto.as_str())),
        ]);
        tool_text(&payload.to_json_string())
    }

    fn tool_get_config(&self) -> JsonValue {
        let cfg = Config::load_or_default(&self.config_path);
        tool_text(&config_to_json(&cfg).to_json_string())
    }

    fn tool_set_mode(&self, args: &JsonValue) -> JsonValue {
        let Some(raw_mode) = args.get("mode").and_then(JsonValue::as_str) else {
            return tool_error(
                "missing or invalid string argument 'mode' (expected cpu, gpu, psu, or auto)",
            );
        };
        let (target_auto, target_mode, ipc_cmd) = if raw_mode.trim().eq_ignore_ascii_case("auto") {
            (true, None, "SET auto_cycle=1".to_string())
        } else if let Some(m) = DisplayMode::parse(raw_mode) {
            (
                false,
                Some(m),
                format!("SET auto_cycle=0 mode={}", m.as_str()),
            )
        } else {
            return tool_error(&format!(
                "invalid mode '{}' (expected cpu, gpu, psu, or auto)",
                sanitize_text(raw_mode, false)
            ));
        };

        let use_ipc = paths_refer_to_same_file(&self.config_path, &Config::default_path());
        if use_ipc {
            if let Some(reply) = ipc::send_command(&ipc_cmd) {
                if reply.starts_with("OK ") {
                    let cfg = Config::load_or_default(&self.config_path);
                    logger::log_info(&format!(
                        "MCP set_mode via IPC: mode={} auto_cycle={}",
                        cfg.mode.as_str(),
                        cfg.auto_cycle
                    ));
                    let payload = JsonValue::obj(vec![
                        ("ok", JsonValue::Bool(true)),
                        ("ipc_sent", JsonValue::Bool(true)),
                        ("config", config_to_json(&cfg)),
                    ]);
                    return tool_text(&payload.to_json_string());
                }
                return tool_error(&format!(
                    "daemon rejected {ipc_cmd}: {}",
                    sanitize_text(reply.trim(), false)
                ));
            }
        }

        let mut cfg = Config::load_or_default(&self.config_path);
        cfg.auto_cycle = target_auto;
        if let Some(m) = target_mode {
            cfg.mode = m;
        }
        if let Err(e) = cfg.save(&self.config_path) {
            return tool_error(&format!("failed to save config: {e}"));
        }
        logger::log_info(&format!(
            "MCP set_mode: mode={} auto_cycle={} ipc=false",
            cfg.mode.as_str(),
            cfg.auto_cycle
        ));

        let payload = JsonValue::obj(vec![
            ("ok", JsonValue::Bool(true)),
            ("ipc_sent", JsonValue::Bool(false)),
            ("config", config_to_json(&cfg)),
        ]);
        tool_text(&payload.to_json_string())
    }

    fn tool_set_power(&self, args: &JsonValue) -> JsonValue {
        let Some(screen_on) = args.get("screen_on").and_then(JsonValue::as_bool) else {
            return tool_error("missing or invalid boolean argument 'screen_on'");
        };
        let ipc_cmd = format!("SET screen_on={}", u8::from(screen_on));
        let use_ipc = paths_refer_to_same_file(&self.config_path, &Config::default_path());
        if use_ipc {
            if let Some(reply) = ipc::send_command(&ipc_cmd) {
                if reply.starts_with("OK ") {
                    let cfg = Config::load_or_default(&self.config_path);
                    logger::log_info(&format!(
                        "MCP set_power via IPC: screen_on={}",
                        cfg.screen_on
                    ));
                    let payload = JsonValue::obj(vec![
                        ("ok", JsonValue::Bool(true)),
                        ("ipc_sent", JsonValue::Bool(true)),
                        ("config", config_to_json(&cfg)),
                    ]);
                    return tool_text(&payload.to_json_string());
                }
                return tool_error(&format!(
                    "daemon rejected {ipc_cmd}: {}",
                    sanitize_text(reply.trim(), false)
                ));
            }
        }

        let mut cfg = Config::load_or_default(&self.config_path);
        cfg.screen_on = screen_on;
        if let Err(e) = cfg.save(&self.config_path) {
            return tool_error(&format!("failed to save config: {e}"));
        }
        logger::log_info(&format!(
            "MCP set_power: screen_on={} ipc=false",
            cfg.screen_on
        ));

        let payload = JsonValue::obj(vec![
            ("ok", JsonValue::Bool(true)),
            ("ipc_sent", JsonValue::Bool(false)),
            ("config", config_to_json(&cfg)),
        ]);
        tool_text(&payload.to_json_string())
    }

    fn tool_get_log(&mut self, args: &JsonValue) -> JsonValue {
        let lines = match args.get("lines") {
            None | Some(JsonValue::Null) => 50usize,
            Some(v) => match v.as_i64() {
                Some(n) if n >= 1 => n.min(500) as usize,
                _ => return tool_error("argument 'lines' must be an integer >= 1 (max 500)"),
            },
        };

        let cfg = Config::load_or_default(&self.config_path);
        let devices = list_devices();
        let proto = crate::resolve_protocol(&devices, &cfg.device_serial, self.pid_filter);
        let mut snap = self.sample_for_log();
        snap.apply_psu_rating(cfg.psu_rated_w);
        let fan_rpm = snap.fan_rpm(&cfg.fan_sensor);
        let pkt = if cfg.screen_on {
            build_update_report_with_alert(
                proto,
                &snap,
                cfg.mode,
                cfg.unit,
                false,
                fan_rpm,
                cfg.crit_temp_c as f32,
            )
        } else {
            build_close_report(proto)
        };
        let pkt_hex = format_hex(&pkt[..active_frame_len(proto)]);
        let tail = sanitize_text(&logger::read_tail(lines), true);

        let payload = JsonValue::obj(vec![
            (
                "log_path",
                JsonValue::str(sanitize_text(
                    &logger::log_path().display().to_string(),
                    false,
                )),
            ),
            ("lines", JsonValue::int(lines as i64)),
            ("protocol", JsonValue::str(proto.as_str())),
            ("tx_packet_hex", JsonValue::str(pkt_hex)),
            ("log", JsonValue::str(tail)),
        ]);
        tool_text(&payload.to_json_string())
    }

    fn tool_get_specs(&self) -> JsonValue {
        let specs = SystemSpecs::collect(self.demo);
        let payload = JsonValue::obj(vec![
            (
                "device_name",
                JsonValue::str(sanitize_text(&specs.device_name, false)),
            ),
            (
                "os_name",
                JsonValue::str(sanitize_text(&specs.os_name, false)),
            ),
            (
                "cpu_name",
                JsonValue::str(sanitize_text(&specs.cpu_name, false)),
            ),
            (
                "gpus",
                JsonValue::Array(
                    specs
                        .gpus
                        .iter()
                        .map(|s| JsonValue::str(sanitize_text(s, false)))
                        .collect(),
                ),
            ),
            (
                "motherboard",
                JsonValue::str(sanitize_text(&specs.motherboard, false)),
            ),
            (
                "memory_modules",
                JsonValue::Array(
                    specs
                        .memory_modules
                        .iter()
                        .map(|s| JsonValue::str(sanitize_text(s, false)))
                        .collect(),
                ),
            ),
            (
                "storage_drives",
                JsonValue::Array(
                    specs
                        .storage_drives
                        .iter()
                        .map(|s| JsonValue::str(sanitize_text(s, false)))
                        .collect(),
                ),
            ),
        ]);
        tool_text(&payload.to_json_string())
    }
}

fn check_allowed_args(args: &JsonValue, allowed: &[&str]) -> Result<(), String> {
    if let JsonValue::Object(entries) = args {
        for (k, _) in entries {
            if !allowed.contains(&k.as_str()) {
                return Err(format!("unexpected argument '{}'", sanitize_text(k, false)));
            }
        }
    }
    Ok(())
}

fn paths_refer_to_same_file(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => {
            let canon_parent = |p: &Path| {
                let parent = p
                    .parent()
                    .filter(|par| !par.as_os_str().is_empty())
                    .unwrap_or_else(|| Path::new("."));
                let file = p.file_name()?;
                std::fs::canonicalize(parent).ok().map(|cp| cp.join(file))
            };
            matches!((canon_parent(a), canon_parent(b)), (Some(pa), Some(pb)) if pa == pb)
        }
    }
}

/// Strip ANSI escape sequences and ASCII control characters from MCP output text.
fn sanitize_text(input: &str, keep_newlines: bool) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            match chars.peek().copied() {
                // CSI sequence: ESC [ <params> <final byte 0x40..=0x7E>
                Some('[') => {
                    chars.next();
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                // OSC sequence: ESC ] ... (BEL or ESC \)
                Some(']') => {
                    chars.next();
                    while let Some(c) = chars.next() {
                        if c == '\x07' {
                            break;
                        }
                        if c == '\x1b' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                // Drop ESC alone (leave printable trailing bytes visible unless control).
                _ => {}
            }
            continue;
        }
        if ch.is_control() {
            if keep_newlines && matches!(ch, '\n' | '\t') {
                out.push(ch);
            }
            continue;
        }
        out.push(ch);
    }
    out
}

enum BoundedLine {
    Eof,
    Line(Vec<u8>),
    TooLong,
}

fn read_bounded_line<R: BufRead>(reader: &mut R, max_bytes: usize) -> io::Result<BoundedLine> {
    let mut buf = Vec::new();
    let mut overflowing = false;
    loop {
        let avail = match reader.fill_buf() {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if avail.is_empty() {
            if overflowing {
                return Ok(BoundedLine::TooLong);
            }
            if buf.is_empty() {
                return Ok(BoundedLine::Eof);
            }
            return Ok(BoundedLine::Line(buf));
        }
        if let Some(nl) = avail.iter().position(|&b| b == b'\n') {
            if !overflowing {
                if buf.len() + nl > max_bytes {
                    overflowing = true;
                } else {
                    buf.extend_from_slice(&avail[..nl]);
                }
            }
            reader.consume(nl + 1);
            if overflowing {
                return Ok(BoundedLine::TooLong);
            }
            return Ok(BoundedLine::Line(buf));
        }
        let chunk_len = avail.len();
        if !overflowing {
            if buf.len() + chunk_len > max_bytes {
                overflowing = true;
                buf.clear();
            } else {
                buf.extend_from_slice(avail);
            }
        }
        reader.consume(chunk_len);
    }
}

fn run_mcp_io<R: BufRead, W: Write>(
    reader: &mut R,
    writer: &mut W,
    server: &mut McpServer,
    max_line_bytes: usize,
) {
    loop {
        let resp = match read_bounded_line(reader, max_line_bytes) {
            Ok(BoundedLine::Eof) => break,
            Ok(BoundedLine::TooLong) => Some(
                jsonrpc_error(JsonValue::Null, -32700, "Parse error: line too long")
                    .to_json_string(),
            ),
            Ok(BoundedLine::Line(bytes)) => match std::str::from_utf8(&bytes) {
                Ok(line) => server.handle_line(line),
                Err(_) => Some(
                    jsonrpc_error(JsonValue::Null, -32700, "Parse error: invalid UTF-8")
                        .to_json_string(),
                ),
            },
            Err(_) => break,
        };
        if let Some(resp) = resp {
            if writer.write_all(resp.as_bytes()).is_err()
                || writer.write_all(b"\n").is_err()
                || writer.flush().is_err()
            {
                break;
            }
        }
    }
}

/// Run the blocking newline-delimited JSON-RPC 2.0 MCP loop on stdin/stdout.
pub fn run_stdio_mcp(config_path: PathBuf, demo: bool, pid_filter: Option<u16>) {
    let mut server = McpServer::with_pid_filter(config_path, demo, pid_filter);
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut in_lock = stdin.lock();
    let mut out_lock = stdout.lock();
    run_mcp_io(&mut in_lock, &mut out_lock, &mut server, MAX_MCP_LINE_BYTES);
}

fn jsonrpc_result(id: JsonValue, result: JsonValue) -> JsonValue {
    JsonValue::obj(vec![
        ("jsonrpc", JsonValue::str("2.0")),
        ("id", id),
        ("result", result),
    ])
}

fn jsonrpc_error(id: JsonValue, code: i64, message: &str) -> JsonValue {
    JsonValue::obj(vec![
        ("jsonrpc", JsonValue::str("2.0")),
        ("id", id),
        (
            "error",
            JsonValue::obj(vec![
                ("code", JsonValue::int(code)),
                ("message", JsonValue::str(message)),
            ]),
        ),
    ])
}

fn tool_text(text: &str) -> JsonValue {
    JsonValue::obj(vec![(
        "content",
        JsonValue::Array(vec![JsonValue::obj(vec![
            ("type", JsonValue::str("text")),
            ("text", JsonValue::str(text)),
        ])]),
    )])
}

fn tool_error(text: &str) -> JsonValue {
    JsonValue::obj(vec![
        (
            "content",
            JsonValue::Array(vec![JsonValue::obj(vec![
                ("type", JsonValue::str("text")),
                ("text", JsonValue::str(text)),
            ])]),
        ),
        ("isError", JsonValue::Bool(true)),
    ])
}

fn device_to_json(d: &DeviceInfo) -> JsonValue {
    JsonValue::obj(vec![
        (
            "name",
            JsonValue::str(sanitize_text(d.display_name(), false)),
        ),
        ("vid", JsonValue::str(format!("{:04x}", d.vid))),
        ("pid", JsonValue::str(format!("{:04x}", d.pid))),
        ("protocol", JsonValue::str(d.protocol.as_str())),
        ("serial", JsonValue::str(sanitize_text(&d.serial, false))),
        ("path", JsonValue::str(sanitize_text(&d.path, false))),
    ])
}

fn config_to_json(cfg: &Config) -> JsonValue {
    JsonValue::obj(vec![
        ("screen_on", JsonValue::Bool(cfg.screen_on)),
        ("mode", JsonValue::str(cfg.mode.as_str())),
        ("auto_cycle", JsonValue::Bool(cfg.auto_cycle)),
        ("unit", JsonValue::str(cfg.unit.as_str())),
        (
            "rotate_secs",
            JsonValue::int(cfg.rotate_interval.secs() as i64),
        ),
        ("poll_ms", JsonValue::int(cfg.poll_ms as i64)),
        (
            "fan_sensor",
            JsonValue::str(sanitize_text(&cfg.fan_sensor, false)),
        ),
        (
            "device_serial",
            JsonValue::str(sanitize_text(&cfg.device_serial, false)),
        ),
        ("psu_rated_w", JsonValue::int(cfg.psu_rated_w as i64)),
        ("hide_to_tray", JsonValue::Bool(cfg.hide_to_tray)),
        ("show_tray_icon", JsonValue::Bool(cfg.show_tray_icon)),
        ("high_priority", JsonValue::Bool(cfg.high_priority)),
        ("theme", JsonValue::str(cfg.theme.as_str())),
        ("warn_temp_c", JsonValue::int(cfg.warn_temp_c as i64)),
        ("crit_temp_c", JsonValue::int(cfg.crit_temp_c as i64)),
        ("blank_on_sleep", JsonValue::Bool(cfg.blank_on_sleep)),
        ("blank_on_lock", JsonValue::Bool(cfg.blank_on_lock)),
        ("blank_on_exit", JsonValue::Bool(cfg.blank_on_exit)),
        ("cycle_cpu", JsonValue::Bool(cfg.cycle_cpu)),
        ("cycle_gpu", JsonValue::Bool(cfg.cycle_gpu)),
        ("cycle_psu", JsonValue::Bool(cfg.cycle_psu)),
        ("hotkeys_enabled", JsonValue::Bool(cfg.hotkeys_enabled)),
        ("compact_mode", JsonValue::Bool(cfg.compact_mode)),
        ("always_on_top", JsonValue::Bool(cfg.always_on_top)),
        ("language", JsonValue::str(cfg.language.as_str())),
        ("auto_update", JsonValue::Bool(cfg.auto_update)),
    ])
}

fn empty_schema() -> JsonValue {
    JsonValue::obj(vec![
        ("type", JsonValue::str("object")),
        ("properties", JsonValue::obj(vec![])),
        ("additionalProperties", JsonValue::Bool(false)),
    ])
}

fn tools_list_result() -> JsonValue {
    let tools = vec![
        JsonValue::obj(vec![
            ("name", JsonValue::str("list_devices")),
            (
                "description",
                JsonValue::str("List connected DeepCool Digital USB HID devices (VID 0x3633)."),
            ),
            ("inputSchema", empty_schema()),
        ]),
        JsonValue::obj(vec![
            ("name", JsonValue::str("get_status")),
            (
                "description",
                JsonValue::str(
                    "Sample current CPU/GPU/PSU/RAM telemetry, multi-GPU/VRAM, disk capacity & I/O, network rates, fan RPMs, active config, and connected device/protocol.",
                ),
            ),
            ("inputSchema", empty_schema()),
        ]),
        JsonValue::obj(vec![
            ("name", JsonValue::str("get_config")),
            (
                "description",
                JsonValue::str("Read all current DeepRust configuration fields."),
            ),
            ("inputSchema", empty_schema()),
        ]),
        JsonValue::obj(vec![
            ("name", JsonValue::str("set_mode")),
            (
                "description",
                JsonValue::str("Set display mode (cpu, gpu, psu, or auto), save config, and notify Linux daemon IPC if running."),
            ),
            (
                "inputSchema",
                JsonValue::obj(vec![
                    ("type", JsonValue::str("object")),
                    (
                        "properties",
                        JsonValue::obj(vec![(
                            "mode",
                            JsonValue::obj(vec![
                                ("type", JsonValue::str("string")),
                                (
                                    "enum",
                                    JsonValue::Array(vec![
                                        JsonValue::str("cpu"),
                                        JsonValue::str("gpu"),
                                        JsonValue::str("psu"),
                                        JsonValue::str("auto"),
                                    ]),
                                ),
                            ]),
                        )]),
                    ),
                    ("required", JsonValue::Array(vec![JsonValue::str("mode")])),
                    ("additionalProperties", JsonValue::Bool(false)),
                ]),
            ),
        ]),
        JsonValue::obj(vec![
            ("name", JsonValue::str("set_power")),
            (
                "description",
                JsonValue::str("Turn the digital display on or off, save config, and notify Linux daemon IPC if running."),
            ),
            (
                "inputSchema",
                JsonValue::obj(vec![
                    ("type", JsonValue::str("object")),
                    (
                        "properties",
                        JsonValue::obj(vec![(
                            "screen_on",
                            JsonValue::obj(vec![("type", JsonValue::str("boolean"))]),
                        )]),
                    ),
                    (
                        "required",
                        JsonValue::Array(vec![JsonValue::str("screen_on")]),
                    ),
                    ("additionalProperties", JsonValue::Bool(false)),
                ]),
            ),
        ]),
        JsonValue::obj(vec![
            ("name", JsonValue::str("get_log")),
            (
                "description",
                JsonValue::str("Read tail of deeprust.log and the current outgoing HID packet hex."),
            ),
            (
                "inputSchema",
                JsonValue::obj(vec![
                    ("type", JsonValue::str("object")),
                    (
                        "properties",
                        JsonValue::obj(vec![(
                            "lines",
                            JsonValue::obj(vec![
                                ("type", JsonValue::str("integer")),
                                ("minimum", JsonValue::int(1)),
                                ("maximum", JsonValue::int(500)),
                                ("default", JsonValue::int(50)),
                            ]),
                        )]),
                    ),
                    ("additionalProperties", JsonValue::Bool(false)),
                ]),
            ),
        ]),
        JsonValue::obj(vec![
            ("name", JsonValue::str("get_specs")),
            (
                "description",
                JsonValue::str(
                    "Collect static hardware and OS specifications (device name, OS, CPU, GPUs, motherboard, memory modules, storage drives).",
                ),
            ),
            ("inputSchema", empty_schema()),
        ]),
        JsonValue::obj(vec![
            ("name", JsonValue::str("get_rgb_status")),
            (
                "description",
                JsonValue::str(
                    "Read current motherboard/fan RGB lighting config and connected multi-vendor RGB controller info (ASUS Aura, MSI Mystic Light, Gigabyte RGB Fusion 2.0, ASRock Polychrome).",
                ),
            ),
            ("inputSchema", empty_schema()),
        ]),
        JsonValue::obj(vec![
            ("name", JsonValue::str("set_rgb_lighting")),
            (
                "description",
                JsonValue::str(
                    "Control multi-vendor motherboard/fan RGB lighting (ASUS Aura, MSI Mystic Light, Gigabyte RGB Fusion 2.0, ASRock Polychrome): enabled, mode, color, brightness, speed, direction, channel, scene; saves rgb.toml and applies immediately.",
                ),
            ),
            (
                "inputSchema",
                JsonValue::obj(vec![
                    ("type", JsonValue::str("object")),
                    (
                        "properties",
                        JsonValue::obj(vec![
                            (
                                "enabled",
                                JsonValue::obj(vec![("type", JsonValue::str("boolean"))]),
                            ),
                            (
                                "mode",
                                JsonValue::obj(vec![
                                    ("type", JsonValue::str("string")),
                                    (
                                        "description",
                                        JsonValue::str(
                                            "RGB mode (off, static, breathing, rainbow_wave, color_cycle, comet, dual_gradient, pulse, temp_reactive, hw_breathing, hw_flashing, hw_color_cycle, hw_rainbow, hw_chase_fade).",
                                        ),
                                    ),
                                ]),
                            ),
                            (
                                "primary_color",
                                JsonValue::obj(vec![
                                    ("type", JsonValue::str("string")),
                                    ("description", JsonValue::str("Primary color in #RRGGBB format.")),
                                ]),
                            ),
                            (
                                "secondary_color",
                                JsonValue::obj(vec![
                                    ("type", JsonValue::str("string")),
                                    ("description", JsonValue::str("Secondary color in #RRGGBB format.")),
                                ]),
                            ),
                            (
                                "brightness",
                                JsonValue::obj(vec![
                                    ("type", JsonValue::str("integer")),
                                    ("minimum", JsonValue::int(0)),
                                    ("maximum", JsonValue::int(100)),
                                ]),
                            ),
                            (
                                "speed",
                                JsonValue::obj(vec![
                                    ("type", JsonValue::str("integer")),
                                    ("minimum", JsonValue::int(1)),
                                    ("maximum", JsonValue::int(10)),
                                ]),
                            ),
                            (
                                "reverse",
                                JsonValue::obj(vec![("type", JsonValue::str("boolean"))]),
                            ),
                            (
                                "scene",
                                JsonValue::obj(vec![
                                    ("type", JsonValue::str("string")),
                                    (
                                        "description",
                                        JsonValue::str("Scene preset: work, game, or night."),
                                    ),
                                ]),
                            ),
                            (
                                "target_channel",
                                JsonValue::obj(vec![
                                    (
                                        "type",
                                        JsonValue::Array(vec![
                                            JsonValue::str("string"),
                                            JsonValue::str("integer"),
                                        ]),
                                    ),
                                    (
                                        "description",
                                        JsonValue::str(
                                            "Target ARGB header: \"all\", \"0\"..\"3\", or integer 0..3.",
                                        ),
                                    ),
                                ]),
                            ),
                        ]),
                    ),
                    ("additionalProperties", JsonValue::Bool(false)),
                ]),
            ),
        ]),
    ];
    JsonValue::obj(vec![("tools", JsonValue::Array(tools))])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_config_path(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "deeprust-mcp-test-{tag}-{}-{nanos}.toml",
            std::process::id()
        ))
    }

    fn call_and_parse(server: &mut McpServer, req: &str) -> JsonValue {
        let raw = server.handle_line(req).expect("expected JSON-RPC response");
        parse_json(&raw).expect("response must be valid JSON")
    }

    #[test]
    fn json_parse_escape_and_round_trip() {
        let input = r#"{"a":null,"b":true,"c":false,"n":-42.5,"i":100,"s":"hi \"world\" \\ \n\r\t \u0041 \uD83D\uDE00","arr":[1,2,{"nested":"ok"}]}"#;
        let parsed = parse_json(input).expect("valid JSON");
        assert_eq!(parsed.get("a"), Some(&JsonValue::Null));
        assert_eq!(parsed.get("b"), Some(&JsonValue::Bool(true)));
        assert_eq!(parsed.get("c"), Some(&JsonValue::Bool(false)));
        assert_eq!(parsed.get("n").and_then(JsonValue::as_f64), Some(-42.5));
        assert_eq!(parsed.get("i").and_then(JsonValue::as_f64), Some(100.0));
        assert_eq!(
            parsed.get("s").and_then(JsonValue::as_str),
            Some("hi \"world\" \\ \n\r\t A 😀")
        );

        let serialized = parsed.to_json_string();
        let reparsed = parse_json(&serialized).expect("round-trip JSON must parse");
        assert_eq!(parsed, reparsed);
        assert!(serialized.contains(r#"\"world\""#));
        assert!(serialized.contains(r#"\n\r\t"#));
    }

    #[test]
    fn json_parse_rejects_invalid_inputs() {
        assert!(parse_json("").is_err());
        assert!(parse_json("{\"a\":1} trailing").is_err());
        assert!(parse_json("{\"a\":}").is_err());
        assert!(parse_json("[1,2,]").is_err());
        assert!(parse_json("\"\\uD800\"").is_err());
        assert!(parse_json("01").is_err());
    }

    #[test]
    fn jsonrpc_lifecycle_and_parse_errors() {
        let cfg_path = temp_config_path("lifecycle");
        let mut server = McpServer::new(cfg_path.clone(), true);

        // Blank lines and notifications produce no response.
        assert!(server.handle_line("   \n").is_none());
        assert!(server
            .handle_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
            .is_none());

        // Parse error -> -32700.
        let err = call_and_parse(&mut server, "{bad json");
        assert_eq!(
            err.get("error")
                .and_then(|e| e.get("code"))
                .and_then(JsonValue::as_f64),
            Some(-32700.0)
        );
        assert_eq!(err.get("id"), Some(&JsonValue::Null));

        // Unknown method -> -32601.
        let unk = call_and_parse(&mut server, r#"{"jsonrpc":"2.0","id":9,"method":"nope"}"#);
        assert_eq!(
            unk.get("error")
                .and_then(|e| e.get("code"))
                .and_then(JsonValue::as_f64),
            Some(-32601.0)
        );

        // initialize.
        let init = call_and_parse(
            &mut server,
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
        );
        let res = init.get("result").expect("initialize result");
        assert_eq!(
            res.get("protocolVersion").and_then(JsonValue::as_str),
            Some("2024-11-05")
        );
        assert!(res
            .get("capabilities")
            .and_then(|c| c.get("tools"))
            .is_some());
        assert_eq!(
            res.get("serverInfo")
                .and_then(|s| s.get("name"))
                .and_then(JsonValue::as_str),
            Some("deeprustd")
        );
        assert_eq!(
            res.get("serverInfo")
                .and_then(|s| s.get("version"))
                .and_then(JsonValue::as_str),
            Some(env!("CARGO_PKG_VERSION"))
        );

        // ping.
        let ping = call_and_parse(
            &mut server,
            r#"{"jsonrpc":"2.0","id":"p1","method":"ping"}"#,
        );
        assert_eq!(ping.get("id").and_then(JsonValue::as_str), Some("p1"));
        assert_eq!(ping.get("result"), Some(&JsonValue::obj(vec![])));

        // tools/list.
        let list = call_and_parse(
            &mut server,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        );
        let tools = match list.get("result").and_then(|r| r.get("tools")) {
            Some(JsonValue::Array(arr)) => arr,
            other => panic!("expected tools array, got {other:?}"),
        };
        let names: Vec<&str> = tools
            .iter()
            .filter_map(|t| t.get("name").and_then(JsonValue::as_str))
            .collect();
        assert_eq!(
            names,
            vec![
                "list_devices",
                "get_status",
                "get_config",
                "set_mode",
                "set_power",
                "get_log",
                "get_specs",
                "get_rgb_status",
                "set_rgb_lighting"
            ]
        );
        for t in tools {
            assert!(t.get("inputSchema").is_some());
        }

        let _ = fs::remove_file(&cfg_path);
    }

    #[test]
    fn tools_call_all_tools_and_error_cases() {
        let cfg_path = temp_config_path("tools");
        let _ = fs::remove_file(&cfg_path);
        let mut server = McpServer::new(cfg_path.clone(), true);

        let extract_text = |resp: &JsonValue| -> (String, bool) {
            let res = resp.get("result").expect("tool result");
            let is_err = res
                .get("isError")
                .and_then(JsonValue::as_bool)
                .unwrap_or(false);
            let content = match res.get("content") {
                Some(JsonValue::Array(arr)) => arr,
                other => panic!("expected content array, got {other:?}"),
            };
            let text = content[0]
                .get("text")
                .and_then(JsonValue::as_str)
                .expect("text content")
                .to_string();
            (text, is_err)
        };

        // list_devices.
        let r = call_and_parse(
            &mut server,
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"list_devices","arguments":{}}}"#,
        );
        let (text, is_err) = extract_text(&r);
        assert!(!is_err);
        assert!(matches!(parse_json(&text).unwrap(), JsonValue::Array(_)));

        // get_status (demo mode).
        let r = call_and_parse(
            &mut server,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"get_status","arguments":{}}}"#,
        );
        let (text, is_err) = extract_text(&r);
        assert!(!is_err);
        let status = parse_json(&text).unwrap();
        assert!(status.get("cpu").is_some());
        assert!(status.get("gpu").is_some());
        assert!(status.get("psu").is_some());
        assert!(status.get("config").is_some());
        assert!(status.get("protocol").is_some());

        // get_config.
        let r = call_and_parse(
            &mut server,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"get_config"}}"#,
        );
        let (text, is_err) = extract_text(&r);
        assert!(!is_err);
        let cfg_json = parse_json(&text).unwrap();
        assert_eq!(
            cfg_json.get("mode").and_then(JsonValue::as_str),
            Some("cpu")
        );
        assert_eq!(
            cfg_json.get("auto_cycle").and_then(JsonValue::as_bool),
            Some(true)
        );

        // set_mode -> gpu.
        let r = call_and_parse(
            &mut server,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"set_mode","arguments":{"mode":"gpu"}}}"#,
        );
        let (text, is_err) = extract_text(&r);
        assert!(!is_err);
        let updated = Config::load_or_default(&cfg_path);
        assert_eq!(updated.mode, DisplayMode::Gpu);
        assert!(!updated.auto_cycle);
        assert!(text.contains("\"gpu\""));

        // set_mode -> auto.
        let r = call_and_parse(
            &mut server,
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"set_mode","arguments":{"mode":"auto"}}}"#,
        );
        let (_, is_err) = extract_text(&r);
        assert!(!is_err);
        assert!(Config::load_or_default(&cfg_path).auto_cycle);

        // set_power -> false.
        let r = call_and_parse(
            &mut server,
            r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"set_power","arguments":{"screen_on":false}}}"#,
        );
        let (_, is_err) = extract_text(&r);
        assert!(!is_err);
        assert!(!Config::load_or_default(&cfg_path).screen_on);

        // get_log (with clamping > 500 -> 500).
        let r = call_and_parse(
            &mut server,
            r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"get_log","arguments":{"lines":999}}}"#,
        );
        let (text, is_err) = extract_text(&r);
        assert!(!is_err);
        let log_json = parse_json(&text).unwrap();
        assert_eq!(
            log_json.get("lines").and_then(JsonValue::as_f64),
            Some(500.0)
        );
        assert!(log_json
            .get("tx_packet_hex")
            .and_then(JsonValue::as_str)
            .is_some_and(|s| !s.is_empty()));

        // Invalid arguments & unknown tool -> isError: true.
        let bad_mode = call_and_parse(
            &mut server,
            r#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"set_mode","arguments":{"mode":"ram"}}}"#,
        );
        assert!(extract_text(&bad_mode).1);

        let bad_power = call_and_parse(
            &mut server,
            r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"set_power","arguments":{"screen_on":"yes"}}}"#,
        );
        assert!(extract_text(&bad_power).1);

        let bad_lines = call_and_parse(
            &mut server,
            r#"{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"get_log","arguments":{"lines":"abc"}}}"#,
        );
        assert!(extract_text(&bad_lines).1);

        let unknown = call_and_parse(
            &mut server,
            r#"{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"does_not_exist"}}"#,
        );
        assert!(extract_text(&unknown).1);

        let _ = fs::remove_file(&cfg_path);
    }

    #[test]
    fn tools_call_get_specs_and_enriched_status() {
        let cfg_path = temp_config_path("specs-status");
        let _ = fs::remove_file(&cfg_path);
        let mut server = McpServer::new(cfg_path.clone(), true);

        let extract_text = |resp: &JsonValue| -> (String, bool) {
            let res = resp.get("result").expect("tool result");
            let is_err = res
                .get("isError")
                .and_then(JsonValue::as_bool)
                .unwrap_or(false);
            let content = match res.get("content") {
                Some(JsonValue::Array(arr)) => arr,
                other => panic!("expected content array, got {other:?}"),
            };
            let text = content[0]
                .get("text")
                .and_then(JsonValue::as_str)
                .expect("text content")
                .to_string();
            (text, is_err)
        };

        // Enriched get_status (demo mode).
        let r = call_and_parse(
            &mut server,
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"get_status","arguments":{}}}"#,
        );
        let (text, is_err) = extract_text(&r);
        assert!(!is_err);
        let status = parse_json(&text).expect("valid status JSON");
        assert_eq!(
            status.get("cpu_name").and_then(JsonValue::as_str),
            Some("AMD Ryzen 5 7600X3D")
        );
        assert_eq!(
            status.get("ram_speed_mhz").and_then(JsonValue::as_f64),
            Some(6000.0)
        );
        assert!(status
            .get("disk_read_mb_s")
            .and_then(JsonValue::as_f64)
            .is_some());
        assert!(status
            .get("disk_write_mb_s")
            .and_then(JsonValue::as_f64)
            .is_some());
        assert!(status
            .get("net_up_kb_s")
            .and_then(JsonValue::as_f64)
            .is_some());
        assert!(status
            .get("net_down_kb_s")
            .and_then(JsonValue::as_f64)
            .is_some());

        let gpus = match status.get("gpus") {
            Some(JsonValue::Array(arr)) => arr,
            other => panic!("expected gpus array, got {other:?}"),
        };
        assert_eq!(gpus.len(), 2);
        let g0 = &gpus[0];
        assert_eq!(
            g0.get("name").and_then(JsonValue::as_str),
            Some("AMD Radeon RX 9070 XT")
        );
        assert!(g0.get("temp_c").and_then(JsonValue::as_f64).is_some());
        assert!(g0.get("usage_pct").and_then(JsonValue::as_f64).is_some());
        assert!(g0.get("power_w").and_then(JsonValue::as_f64).is_some());
        assert!(g0.get("clock_mhz").and_then(JsonValue::as_f64).is_some());
        assert!(g0.get("vram_used_mb").and_then(JsonValue::as_f64).is_some());
        assert_eq!(
            g0.get("vram_total_mb").and_then(JsonValue::as_f64),
            Some(16384.0)
        );
        assert_eq!(g0.get("discrete").and_then(JsonValue::as_bool), Some(true));
        assert_eq!(
            gpus[1].get("discrete").and_then(JsonValue::as_bool),
            Some(false)
        );

        let disks = match status.get("disks") {
            Some(JsonValue::Array(arr)) => arr,
            other => panic!("expected disks array, got {other:?}"),
        };
        assert_eq!(disks.len(), 2);
        assert_eq!(
            disks[0].get("label").and_then(JsonValue::as_str),
            Some("Disk 1")
        );
        assert!(disks[0].get("mount").and_then(JsonValue::as_str).is_some());
        assert!(disks[0]
            .get("used_gb")
            .and_then(JsonValue::as_f64)
            .is_some());
        assert!(disks[0]
            .get("total_gb")
            .and_then(JsonValue::as_f64)
            .is_some());
        assert!(disks[0]
            .get("usage_pct")
            .and_then(JsonValue::as_f64)
            .is_some());

        // get_specs (demo mode).
        let r = call_and_parse(
            &mut server,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"get_specs","arguments":{}}}"#,
        );
        let (text, is_err) = extract_text(&r);
        assert!(!is_err);
        let specs = parse_json(&text).expect("valid specs JSON");
        assert_eq!(
            specs.get("device_name").and_then(JsonValue::as_str),
            Some("PC")
        );
        assert!(specs
            .get("os_name")
            .and_then(JsonValue::as_str)
            .is_some_and(|s| s.contains("Windows 11")));
        assert_eq!(
            specs.get("cpu_name").and_then(JsonValue::as_str),
            Some("AMD Ryzen 5 7600X3D")
        );
        assert_eq!(
            specs.get("motherboard").and_then(JsonValue::as_str),
            Some("ASUS TUF GAMING A620M-PLUS WIFI")
        );
        for key in ["gpus", "memory_modules", "storage_drives"] {
            match specs.get(key) {
                Some(JsonValue::Array(arr)) => assert_eq!(arr.len(), 2, "{key} len"),
                other => panic!("expected {key} array, got {other:?}"),
            }
        }

        let _ = fs::remove_file(&cfg_path);
    }

    #[test]
    fn json_parse_hex_escape_bounds_depth_dup_keys_and_non_ascii_errors() {
        // Multi-byte UTF-8 inside \uXXXX must not panic on UTF-8 char boundary.
        assert!(parse_json("\"\\u000é\"").is_err());
        // Leading '+' in \uXXXX must be rejected.
        assert!(parse_json("\"\\u+041\"").is_err());
        assert!(parse_json("\"\\u004\"").is_err());
        assert_eq!(parse_json("\"\\u0041\"").unwrap().as_str(), Some("A"));

        // Non-ASCII unexpected byte formatted safely as 0xXX.
        let err = parse_json("\u{00e9}").unwrap_err();
        assert!(err.contains("0xC3"), "expected hex byte in error: {err}");

        // Duplicate object keys: last wins, no duplicates stored.
        let obj = parse_json(r#"{"a":1,"b":2,"a":3}"#).unwrap();
        assert_eq!(obj.get("a").and_then(JsonValue::as_i64), Some(3));
        match obj {
            JsonValue::Object(entries) => assert_eq!(entries.len(), 2),
            other => panic!("expected object, got {other:?}"),
        }

        // Depth limit enforced.
        let too_deep = format!(
            "{}{}",
            "[".repeat(MAX_JSON_DEPTH + 2),
            "]".repeat(MAX_JSON_DEPTH + 2)
        );
        assert!(parse_json(&too_deep).is_err());
        let ok_depth = format!(
            "{}{}",
            "[".repeat(MAX_JSON_DEPTH),
            "]".repeat(MAX_JSON_DEPTH)
        );
        assert!(parse_json(&ok_depth).is_ok());

        // Int vs Number distinction for exact round-trip and float rejection.
        let nums = parse_json(r#"{"i":5,"f":5.0,"e":1e2}"#).unwrap();
        assert_eq!(nums.get("i").and_then(JsonValue::as_i64), Some(5));
        assert_eq!(nums.get("f").and_then(JsonValue::as_i64), None);
        assert_eq!(nums.get("e").and_then(JsonValue::as_i64), None);
        assert_eq!(nums.get("f").and_then(JsonValue::as_f64), Some(5.0));
        assert_eq!(parse_json(&nums.to_json_string()).unwrap(), nums);
    }

    #[test]
    fn jsonrpc_strict_validation_and_batches() {
        let cfg_path = temp_config_path("strict-rpc");
        let mut server = McpServer::new(cfg_path.clone(), true);

        // Missing jsonrpc or wrong version -> -32600 even without id.
        let missing_ver = call_and_parse(&mut server, r#"{"method":"ping"}"#);
        assert_eq!(
            missing_ver
                .get("error")
                .and_then(|e| e.get("code"))
                .and_then(JsonValue::as_i64),
            Some(-32600)
        );
        assert_eq!(missing_ver.get("id"), Some(&JsonValue::Null));

        let bad_ver = call_and_parse(&mut server, r#"{"jsonrpc":"1.0","id":1,"method":"ping"}"#);
        assert_eq!(
            bad_ver
                .get("error")
                .and_then(|e| e.get("code"))
                .and_then(JsonValue::as_i64),
            Some(-32600)
        );

        // Missing method without id -> -32600 with id: null.
        let missing_method = call_and_parse(&mut server, r#"{"jsonrpc":"2.0"}"#);
        assert_eq!(
            missing_method
                .get("error")
                .and_then(|e| e.get("code"))
                .and_then(JsonValue::as_i64),
            Some(-32600)
        );
        assert_eq!(missing_method.get("id"), Some(&JsonValue::Null));

        // Invalid ids: null, bool, object, array, fractional, float 1.0.
        for bad_id in ["null", "true", "{}", "[]", "1.5", "1.0"] {
            let req = format!(r#"{{"jsonrpc":"2.0","id":{bad_id},"method":"ping"}}"#);
            let resp = call_and_parse(&mut server, &req);
            assert_eq!(
                resp.get("error")
                    .and_then(|e| e.get("code"))
                    .and_then(JsonValue::as_i64),
                Some(-32600),
                "bad id {bad_id} should fail"
            );
            assert_eq!(resp.get("id"), Some(&JsonValue::Null));
        }

        // Invalid params type.
        let bad_params = call_and_parse(
            &mut server,
            r#"{"jsonrpc":"2.0","id":1,"method":"ping","params":"oops"}"#,
        );
        assert_eq!(
            bad_params
                .get("error")
                .and_then(|e| e.get("code"))
                .and_then(JsonValue::as_i64),
            Some(-32600)
        );

        // notifications/initialized WITH an id returns -32601.
        let notif_with_id = call_and_parse(
            &mut server,
            r#"{"jsonrpc":"2.0","id":42,"method":"notifications/initialized"}"#,
        );
        assert_eq!(
            notif_with_id
                .get("error")
                .and_then(|e| e.get("code"))
                .and_then(JsonValue::as_i64),
            Some(-32601)
        );
        assert_eq!(
            notif_with_id.get("id").and_then(JsonValue::as_i64),
            Some(42)
        );

        // Empty batch -> -32600.
        let empty_batch = call_and_parse(&mut server, "[]");
        assert_eq!(
            empty_batch
                .get("error")
                .and_then(|e| e.get("code"))
                .and_then(JsonValue::as_i64),
            Some(-32600)
        );

        // Batch of only notifications -> None.
        assert!(server
            .handle_line(r#"[{"jsonrpc":"2.0","method":"notifications/initialized"}]"#)
            .is_none());

        // Mixed batch -> returns array of responses for requests only.
        let batch = call_and_parse(
            &mut server,
            r#"[{"jsonrpc":"2.0","id":1,"method":"ping"},{"jsonrpc":"2.0","method":"notifications/initialized"},{"jsonrpc":"2.0","id":"a","method":"nope"},[]]"#,
        );
        match batch {
            JsonValue::Array(items) => {
                assert_eq!(items.len(), 3);
                assert_eq!(items[0].get("id").and_then(JsonValue::as_i64), Some(1));
                assert_eq!(
                    items[1]
                        .get("error")
                        .and_then(|e| e.get("code"))
                        .and_then(JsonValue::as_i64),
                    Some(-32601)
                );
                assert_eq!(
                    items[2]
                        .get("error")
                        .and_then(|e| e.get("code"))
                        .and_then(JsonValue::as_i64),
                    Some(-32600)
                );
            }
            other => panic!("expected batch array response, got {other:?}"),
        }

        let _ = fs::remove_file(&cfg_path);
    }

    #[test]
    fn tools_additional_properties_null_args_float_lines_and_sanitize() {
        let cfg_path = temp_config_path("tool-validation");
        let _ = fs::remove_file(&cfg_path);
        let mut server = McpServer::new(cfg_path.clone(), true);

        let is_err = |resp: &JsonValue| -> bool {
            resp.get("result")
                .and_then(|r| r.get("isError"))
                .and_then(JsonValue::as_bool)
                .unwrap_or(false)
        };

        // arguments: null treated as empty object.
        let null_args = call_and_parse(
            &mut server,
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"get_config","arguments":null}}"#,
        );
        assert!(!is_err(&null_args));

        // additionalProperties: false enforced on all tools.
        for req in [
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"get_config","arguments":{"extra":1}}}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"set_mode","arguments":{"mode":"gpu","extra":true}}}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"set_power","arguments":{"screen_on":true,"foo":"bar"}}}"#,
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"get_log","arguments":{"lines":10,"extra":0}}}"#,
            r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"list_devices","arguments":{"x":1}}}"#,
            r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"get_status","arguments":{"x":1}}}"#,
            r#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"get_specs","arguments":{"x":1}}}"#,
        ] {
            let resp = call_and_parse(&mut server, req);
            assert!(is_err(&resp), "expected isError for {req}");
        }

        // Float / zero / negative / bool lines rejected.
        for bad_lines in ["1.5", "5.0", "1e2", "0", "-3", "true"] {
            let req = format!(
                r#"{{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{{"name":"get_log","arguments":{{"lines":{bad_lines}}}}}}}"#
            );
            let resp = call_and_parse(&mut server, &req);
            assert!(is_err(&resp), "expected isError for lines={bad_lines}");
        }

        // Control and ANSI ESC stripping.
        assert_eq!(
            sanitize_text("ok\x1b[31mred\x1b[0m\x07!\nline2\t", false),
            "okred!line2"
        );
        assert_eq!(
            sanitize_text("ok\x1b[31mred\x1b[0m\r\nline2\t\x00", true),
            "okred\nline2\t"
        );
        assert_eq!(
            sanitize_text("a\x1b]0;title\x07b\x1b]2;t2\x1b\\c", false),
            "abc"
        );

        let _ = fs::remove_file(&cfg_path);
    }

    #[test]
    fn run_mcp_io_handles_oversized_lines_and_invalid_utf8() {
        let cfg_path = temp_config_path("stdio-bounds");
        let mut server = McpServer::new(cfg_path.clone(), true);

        let mut input = Vec::new();
        // Oversized line (> 64 bytes) followed by newline.
        input.extend(std::iter::repeat_n(b'x', 100));
        input.push(b'\n');
        // Invalid UTF-8 line followed by newline.
        input.extend_from_slice(&[0xff, 0xfe, b'\n']);
        // Valid ping without trailing newline (EOF termination).
        input.extend_from_slice(br#"{"jsonrpc":"2.0","id":7,"method":"ping"}"#);

        let mut reader = io::Cursor::new(input);
        let mut output = Vec::new();
        run_mcp_io(&mut reader, &mut output, &mut server, 64);

        let text = String::from_utf8(output).expect("MCP output must be valid UTF-8");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3, "got output: {text}");

        let r0 = parse_json(lines[0]).unwrap();
        assert_eq!(
            r0.get("error")
                .and_then(|e| e.get("code"))
                .and_then(JsonValue::as_i64),
            Some(-32700)
        );
        assert!(r0
            .get("error")
            .and_then(|e| e.get("message"))
            .and_then(JsonValue::as_str)
            .is_some_and(|m| m.contains("line too long")));

        let r1 = parse_json(lines[1]).unwrap();
        assert_eq!(
            r1.get("error")
                .and_then(|e| e.get("code"))
                .and_then(JsonValue::as_i64),
            Some(-32700)
        );
        assert!(r1
            .get("error")
            .and_then(|e| e.get("message"))
            .and_then(JsonValue::as_str)
            .is_some_and(|m| m.contains("invalid UTF-8")));

        let r2 = parse_json(lines[2]).unwrap();
        assert_eq!(r2.get("id").and_then(JsonValue::as_i64), Some(7));
        assert_eq!(r2.get("result"), Some(&JsonValue::obj(vec![])));

        let _ = fs::remove_file(&cfg_path);
    }

    #[test]
    fn rgb_tools_schema_status_updates_ordering_and_validation() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("deeprust-mcp-rgb-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let cfg_path = dir.join("config.toml");
        let rgb_path = dir.join("rgb.toml");

        let mut server = McpServer::new(cfg_path.clone(), true);
        assert_eq!(server.rgb_config_path(), rgb_path);

        // Fallback when parent or filename is empty.
        let bare = McpServer::new(PathBuf::from("config.toml"), true);
        assert_eq!(
            bare.rgb_config_path(),
            deeprust_core::RgbConfig::default_path()
        );
        let root = McpServer::new(PathBuf::from("/"), true);
        assert_eq!(
            root.rgb_config_path(),
            deeprust_core::RgbConfig::default_path()
        );

        // Verify target_channel schema accepts both string and integer.
        let list = call_and_parse(
            &mut server,
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
        );
        let tools = match list.get("result").and_then(|r| r.get("tools")) {
            Some(JsonValue::Array(arr)) => arr,
            other => panic!("expected tools array, got {other:?}"),
        };
        let set_rgb = tools
            .iter()
            .find(|t| t.get("name").and_then(JsonValue::as_str) == Some("set_rgb_lighting"))
            .expect("set_rgb_lighting tool schema");
        let ch_schema = set_rgb
            .get("inputSchema")
            .and_then(|s| s.get("properties"))
            .and_then(|p| p.get("target_channel"))
            .expect("target_channel schema");
        assert_eq!(
            ch_schema.get("type"),
            Some(&JsonValue::Array(vec![
                JsonValue::str("string"),
                JsonValue::str("integer"),
            ]))
        );
        assert!(ch_schema
            .get("description")
            .and_then(JsonValue::as_str)
            .is_some_and(|d| !d.is_empty()));

        let extract_text = |resp: &JsonValue| -> (String, bool) {
            let res = resp.get("result").expect("tool result");
            let is_err = res
                .get("isError")
                .and_then(JsonValue::as_bool)
                .unwrap_or(false);
            let content = match res.get("content") {
                Some(JsonValue::Array(arr)) => arr,
                other => panic!("expected content array, got {other:?}"),
            };
            let text = content[0]
                .get("text")
                .and_then(JsonValue::as_str)
                .expect("text content")
                .to_string();
            (text, is_err)
        };

        // Seed sibling rgb.toml and verify get_rgb_status reads from it in demo mode.
        let seeded = deeprust_core::RgbConfig {
            brightness: 42,
            speed: 7,
            target_channel: 3,
            reverse: true,
            ..deeprust_core::RgbConfig::default()
        };
        seeded.save(&rgb_path).unwrap();

        let status_resp = call_and_parse(
            &mut server,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"get_rgb_status","arguments":{}}}"#,
        );
        let (status_txt, is_err) = extract_text(&status_resp);
        assert!(!is_err);
        let st = parse_json(&status_txt).expect("valid get_rgb_status JSON");
        assert_eq!(st.get("connected").and_then(JsonValue::as_bool), Some(true));
        assert_eq!(st.get("vendor").and_then(JsonValue::as_str), Some("demo"));
        assert_eq!(
            st.get("device_name").and_then(JsonValue::as_str),
            Some("Demo ARGB Controller")
        );
        assert_eq!(
            st.get("firmware").and_then(JsonValue::as_str),
            Some("SIM-1.0")
        );
        assert_eq!(st.get("enabled").and_then(JsonValue::as_bool), Some(true));
        assert_eq!(st.get("mode").and_then(JsonValue::as_str), Some("static"));
        assert_eq!(
            st.get("primary_color").and_then(JsonValue::as_str),
            Some("#D95826")
        );
        assert!(st
            .get("secondary_color")
            .and_then(JsonValue::as_str)
            .is_some());
        assert_eq!(st.get("brightness").and_then(JsonValue::as_i64), Some(42));
        assert_eq!(st.get("speed").and_then(JsonValue::as_i64), Some(7));
        assert_eq!(st.get("reverse").and_then(JsonValue::as_bool), Some(true));
        assert_eq!(
            st.get("target_channel").and_then(JsonValue::as_i64),
            Some(3)
        );
        assert_eq!(st.get("scene").and_then(JsonValue::as_str), Some("work"));
        assert_eq!(
            st.get("night_enabled").and_then(JsonValue::as_bool),
            Some(false)
        );

        // Apply scene, mode, colors, brightness, speed, reverse, and target_channel ("all", "1", 2).
        let apply_all = call_and_parse(
            &mut server,
            r##"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"set_rgb_lighting","arguments":{"scene":"game","mode":"dual_gradient","primary_color":"#112233","secondary_color":"#445566","brightness":65,"speed":8,"reverse":true,"target_channel":"all"}}}"##,
        );
        let (txt, is_err) = extract_text(&apply_all);
        assert!(!is_err, "unexpected error: {txt}");
        let res = parse_json(&txt).unwrap();
        assert_eq!(res.get("ok").and_then(JsonValue::as_bool), Some(true));
        assert_eq!(
            res.get("mode").and_then(JsonValue::as_str),
            Some("dual_gradient")
        );
        assert_eq!(res.get("enabled").and_then(JsonValue::as_bool), Some(true));
        assert_eq!(
            res.get("primary_color").and_then(JsonValue::as_str),
            Some("#112233")
        );
        assert_eq!(
            res.get("secondary_color").and_then(JsonValue::as_str),
            Some("#445566")
        );
        assert_eq!(res.get("brightness").and_then(JsonValue::as_i64), Some(65));
        assert_eq!(res.get("speed").and_then(JsonValue::as_i64), Some(8));
        assert_eq!(res.get("reverse").and_then(JsonValue::as_bool), Some(true));
        assert_eq!(
            res.get("target_channel").and_then(JsonValue::as_str),
            Some("all")
        );
        assert_eq!(res.get("scene").and_then(JsonValue::as_str), Some("none"));
        assert_eq!(
            res.get("connected").and_then(JsonValue::as_bool),
            Some(true)
        );
        assert_eq!(res.get("vendor").and_then(JsonValue::as_str), Some("demo"));
        assert_eq!(
            res.get("controller_error").and_then(JsonValue::as_str),
            Some("")
        );

        let apply_ch_str = call_and_parse(
            &mut server,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"set_rgb_lighting","arguments":{"scene":"night","target_channel":"1"}}}"#,
        );
        let (txt, is_err) = extract_text(&apply_ch_str);
        assert!(!is_err, "unexpected error: {txt}");
        let res = parse_json(&txt).unwrap();
        assert_eq!(res.get("scene").and_then(JsonValue::as_str), Some("night"));
        assert_eq!(
            res.get("target_channel").and_then(JsonValue::as_i64),
            Some(1)
        );

        let apply_ch_int = call_and_parse(
            &mut server,
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"set_rgb_lighting","arguments":{"mode":"temp_reactive","target_channel":2}}}"#,
        );
        let (txt, is_err) = extract_text(&apply_ch_int);
        assert!(!is_err, "unexpected error: {txt}");
        let res = parse_json(&txt).unwrap();
        assert_eq!(
            res.get("mode").and_then(JsonValue::as_str),
            Some("temp_reactive")
        );
        assert_eq!(
            res.get("target_channel").and_then(JsonValue::as_i64),
            Some(2)
        );

        // Demo mode does not overwrite the seeded rgb.toml on disk.
        assert_eq!(
            deeprust_core::RgbConfig::load_or_default(&rgb_path).brightness,
            42
        );

        // Explicit enabled=false wins over mode="static".
        let mode_and_off = call_and_parse(
            &mut server,
            r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"set_rgb_lighting","arguments":{"mode":"static","enabled":false}}}"#,
        );
        let (txt, is_err) = extract_text(&mode_and_off);
        assert!(!is_err, "unexpected error: {txt}");
        let res = parse_json(&txt).unwrap();
        assert_eq!(res.get("mode").and_then(JsonValue::as_str), Some("static"));
        assert_eq!(res.get("enabled").and_then(JsonValue::as_bool), Some(false));

        // Strict rejection of wrong types, out-of-range values, and unknown args.
        let invalid_cases = [
            r#"{"brightness":"80"}"#,
            r#"{"brightness":50.5}"#,
            r#"{"brightness":101}"#,
            r#"{"brightness":-1}"#,
            r#"{"enabled":"true"}"#,
            r#"{"speed":true}"#,
            r#"{"speed":0}"#,
            r#"{"speed":11}"#,
            r#"{"speed":3.0}"#,
            r#"{"reverse":"yes"}"#,
            r#"{"mode":123}"#,
            r#"{"mode":"sparkle"}"#,
            r#"{"scene":1}"#,
            r#"{"scene":"disco"}"#,
            r#"{"primary_color":255}"#,
            r#"{"primary_color":"orange"}"#,
            r#"{"secondary_color":false}"#,
            r#"{"target_channel":"9"}"#,
            r#"{"target_channel":"+1"}"#,
            r#"{"target_channel":4}"#,
            r#"{"target_channel":-1}"#,
            r#"{"target_channel":1.0}"#,
            r#"{"target_channel":true}"#,
            r#"{"unknown":1}"#,
        ];
        for (i, args_json) in invalid_cases.iter().enumerate() {
            let req = format!(
                r#"{{"jsonrpc":"2.0","id":{},"method":"tools/call","params":{{"name":"set_rgb_lighting","arguments":{args_json}}}}}"#,
                100 + i
            );
            let resp = call_and_parse(&mut server, &req);
            assert!(
                extract_text(&resp).1,
                "expected isError for set_rgb_lighting args {args_json}"
            );
        }

        // get_rgb_status rejects unexpected arguments.
        let bad_status = call_and_parse(
            &mut server,
            r#"{"jsonrpc":"2.0","id":200,"method":"tools/call","params":{"name":"get_rgb_status","arguments":{"x":1}}}"#,
        );
        assert!(extract_text(&bad_status).1);

        let _ = fs::remove_file(&rgb_path);
        let _ = fs::remove_file(&cfg_path);
        let _ = fs::remove_dir(&dir);
    }
}
