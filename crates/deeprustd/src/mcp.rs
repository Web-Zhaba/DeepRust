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
use deeprust_core::telemetry::TelemetryCollector;
use deeprust_core::{DeviceInfo, ProtocolFamily};
use std::io::{self, BufRead, Write};
use std::path::PathBuf;

const MCP_PROTOCOL_VERSION: &str = "2024-11-05";
const MAX_JSON_DEPTH: usize = 64;

/// Minimal JSON value representation with zero external dependencies.
#[derive(Debug, Clone, PartialEq)]
pub enum JsonValue {
    Null,
    Bool(bool),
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
        Self::Number(n as f64)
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

    pub fn as_f64(&self) -> Option<f64> {
        match self {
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
            Self::Number(n) => {
                if !n.is_finite() {
                    out.push_str("null");
                } else if n.fract() == 0.0 && n.abs() < (1i64 << 53) as f64 {
                    let i = *n as i64;
                    out.push_str(&i.to_string());
                } else {
                    out.push_str(&n.to_string());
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
        return Err(format!("unexpected trailing character at byte {}", parser.pos));
    }
    Ok(value)
}

struct JsonParser<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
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
                "expected '{}' at byte {}, found '{}'",
                expected as char, self.pos, b as char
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
            Some(b) => Err(format!("unexpected character '{}' at byte {}", b as char, self.pos)),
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
        if self.peek() == Some(b'.') {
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
                            return Err(format!("invalid escape '\\{}'", other as char));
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
        let end = self.pos + 4;
        if end > self.bytes.len() {
            return Err("incomplete \\uXXXX escape".to_string());
        }
        let hex = &self.src[self.pos..end];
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
            entries.push((key, val));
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
}

impl McpServer {
    pub fn new(config_path: PathBuf, demo: bool) -> Self {
        Self {
            config_path,
            collector: TelemetryCollector::new(demo),
            demo,
        }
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
        let has_id = msg.get("id").is_some();
        let id = msg.get("id").cloned().unwrap_or(JsonValue::Null);

        if !matches!(msg, JsonValue::Object(_)) {
            return Some(jsonrpc_error(JsonValue::Null, -32600, "Invalid Request"));
        }
        if let Some(ver) = msg.get("jsonrpc") {
            if ver.as_str() != Some("2.0") {
                return has_id.then(|| jsonrpc_error(id, -32600, "Invalid Request: expected jsonrpc 2.0"));
            }
        }
        let Some(method) = msg.get("method").and_then(JsonValue::as_str) else {
            return has_id.then(|| jsonrpc_error(id, -32600, "Invalid Request: missing method"));
        };

        // Notifications have no `id` and MUST NOT produce a response.
        if !has_id {
            return None;
        }

        let params = msg.get("params");
        let resp = match method {
            "initialize" => jsonrpc_result(
                id,
                JsonValue::obj(vec![
                    ("protocolVersion", JsonValue::str(MCP_PROTOCOL_VERSION)),
                    ("capabilities", JsonValue::obj(vec![("tools", JsonValue::obj(vec![]))])),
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
            "notifications/initialized" => return None,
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
        let args = params.get("arguments").unwrap_or(&empty);
        if !matches!(args, JsonValue::Object(_)) {
            return tool_error("tool arguments must be an object");
        }

        match name {
            "list_devices" => self.tool_list_devices(),
            "get_status" => self.tool_get_status(),
            "get_config" => self.tool_get_config(),
            "set_mode" => self.tool_set_mode(args),
            "set_power" => self.tool_set_power(args),
            "get_log" => self.tool_get_log(args),
            "get_specs" => self.tool_get_specs(),
            other => tool_error(&format!("unknown tool: {other}")),
        }
    }

    fn tool_list_devices(&self) -> JsonValue {
        let devices = list_devices();
        let arr: Vec<JsonValue> = devices.iter().map(device_to_json).collect();
        tool_text(&JsonValue::Array(arr).to_json_string())
    }

    fn tool_get_status(&mut self) -> JsonValue {
        let cfg = Config::load_or_default(&self.config_path);
        let devices = list_devices();
        let proto = devices
            .first()
            .map(|d| d.protocol)
            .unwrap_or(ProtocolFamily::ChDigital06);

        let mut snap = self.collector.sample();
        snap.apply_psu_rating(cfg.psu_rated_w);

        let round1 = |v: f32| ((v as f64) * 10.0).round() / 10.0;

        let fans: Vec<JsonValue> = snap
            .fans
            .iter()
            .map(|f| {
                JsonValue::obj(vec![
                    ("id", JsonValue::str(&f.id)),
                    ("label", JsonValue::str(&f.label)),
                    ("rpm", JsonValue::int(f.rpm as i64)),
                ])
            })
            .collect();

        let gpus: Vec<JsonValue> = snap
            .gpus
            .iter()
            .map(|g| {
                JsonValue::obj(vec![
                    ("name", JsonValue::str(&g.name)),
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
                    ("label", JsonValue::str(&d.label)),
                    ("mount", JsonValue::str(&d.mount)),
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
            ("source", JsonValue::str(snap.source_note)),
            (
                "psu_source",
                JsonValue::str(if snap.psu_source.is_empty() {
                    "estimated"
                } else {
                    snap.psu_source
                }),
            ),
            ("needs_admin", JsonValue::Bool(snap.needs_admin)),
            ("cpu_name", JsonValue::str(&snap.cpu_name)),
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
            ("disk_read_mb_s", JsonValue::Number(round1(snap.disk_read_mb_s))),
            ("disk_write_mb_s", JsonValue::Number(round1(snap.disk_write_mb_s))),
            ("net_up_kb_s", JsonValue::Number(round1(snap.net_up_kb_s))),
            ("net_down_kb_s", JsonValue::Number(round1(snap.net_down_kb_s))),
            ("fans", JsonValue::Array(fans)),
            (
                "config",
                JsonValue::obj(vec![
                    ("screen_on", JsonValue::Bool(cfg.screen_on)),
                    ("mode", JsonValue::str(active_mode)),
                    ("base_mode", JsonValue::str(cfg.mode.as_str())),
                    ("auto_cycle", JsonValue::Bool(cfg.auto_cycle)),
                    ("unit", JsonValue::str(cfg.unit.as_str())),
                    ("rotate_secs", JsonValue::int(cfg.rotate_interval.secs() as i64)),
                    ("poll_ms", JsonValue::int(cfg.poll_ms as i64)),
                ]),
            ),
            (
                "device",
                devices.first().map(device_to_json).unwrap_or(JsonValue::Null),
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
            return tool_error("missing or invalid string argument 'mode' (expected cpu, gpu, psu, or auto)");
        };
        let mut cfg = Config::load_or_default(&self.config_path);
        let ipc_cmd = if raw_mode.trim().eq_ignore_ascii_case("auto") {
            cfg.auto_cycle = true;
            "SET auto_cycle=1".to_string()
        } else if let Some(m) = DisplayMode::parse(raw_mode) {
            cfg.mode = m;
            cfg.auto_cycle = false;
            format!("SET auto_cycle=0 mode={}", m.as_str())
        } else {
            return tool_error(&format!(
                "invalid mode '{raw_mode}' (expected cpu, gpu, psu, or auto)"
            ));
        };

        if let Err(e) = cfg.save(&self.config_path) {
            return tool_error(&format!("failed to save config: {e}"));
        }
        let ipc_reply = ipc::send_command(&ipc_cmd);
        logger::log_info(&format!(
            "MCP set_mode: mode={} auto_cycle={} ipc={}",
            cfg.mode.as_str(),
            cfg.auto_cycle,
            ipc_reply.is_some()
        ));

        let payload = JsonValue::obj(vec![
            ("ok", JsonValue::Bool(true)),
            ("ipc_sent", JsonValue::Bool(ipc_reply.is_some())),
            ("config", config_to_json(&cfg)),
        ]);
        tool_text(&payload.to_json_string())
    }

    fn tool_set_power(&self, args: &JsonValue) -> JsonValue {
        let Some(screen_on) = args.get("screen_on").and_then(JsonValue::as_bool) else {
            return tool_error("missing or invalid boolean argument 'screen_on'");
        };
        let mut cfg = Config::load_or_default(&self.config_path);
        cfg.screen_on = screen_on;

        if let Err(e) = cfg.save(&self.config_path) {
            return tool_error(&format!("failed to save config: {e}"));
        }
        let ipc_cmd = format!("SET screen_on={}", u8::from(screen_on));
        let ipc_reply = ipc::send_command(&ipc_cmd);
        logger::log_info(&format!(
            "MCP set_power: screen_on={} ipc={}",
            cfg.screen_on,
            ipc_reply.is_some()
        ));

        let payload = JsonValue::obj(vec![
            ("ok", JsonValue::Bool(true)),
            ("ipc_sent", JsonValue::Bool(ipc_reply.is_some())),
            ("config", config_to_json(&cfg)),
        ]);
        tool_text(&payload.to_json_string())
    }

    fn tool_get_log(&mut self, args: &JsonValue) -> JsonValue {
        let lines = match args.get("lines") {
            None | Some(JsonValue::Null) => 50usize,
            Some(v) => match v.as_f64() {
                Some(n) => n.round().clamp(1.0, 500.0) as usize,
                None => return tool_error("argument 'lines' must be a number (1..=500)"),
            },
        };

        let cfg = Config::load_or_default(&self.config_path);
        let devices = list_devices();
        let proto = devices
            .first()
            .map(|d| d.protocol)
            .unwrap_or(ProtocolFamily::ChDigital06);
        let mut snap = self.collector.sample();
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
        let tail = logger::read_tail(lines);

        let payload = JsonValue::obj(vec![
            ("log_path", JsonValue::str(logger::log_path().display().to_string())),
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
            ("device_name", JsonValue::str(&specs.device_name)),
            ("os_name", JsonValue::str(&specs.os_name)),
            ("cpu_name", JsonValue::str(&specs.cpu_name)),
            (
                "gpus",
                JsonValue::Array(specs.gpus.iter().map(JsonValue::str).collect()),
            ),
            ("motherboard", JsonValue::str(&specs.motherboard)),
            (
                "memory_modules",
                JsonValue::Array(specs.memory_modules.iter().map(JsonValue::str).collect()),
            ),
            (
                "storage_drives",
                JsonValue::Array(specs.storage_drives.iter().map(JsonValue::str).collect()),
            ),
        ]);
        tool_text(&payload.to_json_string())
    }
}

/// Run the blocking newline-delimited JSON-RPC 2.0 MCP loop on stdin/stdout.
pub fn run_stdio_mcp(config_path: PathBuf, demo: bool) {
    let mut server = McpServer::new(config_path, demo);
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut in_lock = stdin.lock();
    let mut out_lock = stdout.lock();
    let mut line = String::new();

    loop {
        line.clear();
        match in_lock.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {
                if let Some(resp) = server.handle_line(&line) {
                    if out_lock.write_all(resp.as_bytes()).is_err()
                        || out_lock.write_all(b"\n").is_err()
                        || out_lock.flush().is_err()
                    {
                        break;
                    }
                }
            }
            Err(_) => break,
        }
    }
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
        ("name", JsonValue::str(d.display_name())),
        ("vid", JsonValue::str(format!("{:04x}", d.vid))),
        ("pid", JsonValue::str(format!("{:04x}", d.pid))),
        ("protocol", JsonValue::str(d.protocol.as_str())),
        ("serial", JsonValue::str(&d.serial)),
        ("path", JsonValue::str(&d.path)),
    ])
}

fn config_to_json(cfg: &Config) -> JsonValue {
    JsonValue::obj(vec![
        ("screen_on", JsonValue::Bool(cfg.screen_on)),
        ("mode", JsonValue::str(cfg.mode.as_str())),
        ("auto_cycle", JsonValue::Bool(cfg.auto_cycle)),
        ("unit", JsonValue::str(cfg.unit.as_str())),
        ("rotate_secs", JsonValue::int(cfg.rotate_interval.secs() as i64)),
        ("poll_ms", JsonValue::int(cfg.poll_ms as i64)),
        ("fan_sensor", JsonValue::str(&cfg.fan_sensor)),
        ("device_serial", JsonValue::str(&cfg.device_serial)),
        ("psu_rated_w", JsonValue::int(cfg.psu_rated_w as i64)),
        ("hide_to_tray", JsonValue::Bool(cfg.hide_to_tray)),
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
        assert_eq!(err.get("error").and_then(|e| e.get("code")).and_then(JsonValue::as_f64), Some(-32700.0));
        assert_eq!(err.get("id"), Some(&JsonValue::Null));

        // Unknown method -> -32601.
        let unk = call_and_parse(&mut server, r#"{"jsonrpc":"2.0","id":9,"method":"nope"}"#);
        assert_eq!(unk.get("error").and_then(|e| e.get("code")).and_then(JsonValue::as_f64), Some(-32601.0));

        // initialize.
        let init = call_and_parse(
            &mut server,
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
        );
        let res = init.get("result").expect("initialize result");
        assert_eq!(res.get("protocolVersion").and_then(JsonValue::as_str), Some("2024-11-05"));
        assert!(res.get("capabilities").and_then(|c| c.get("tools")).is_some());
        assert_eq!(
            res.get("serverInfo").and_then(|s| s.get("name")).and_then(JsonValue::as_str),
            Some("deeprustd")
        );
        assert_eq!(
            res.get("serverInfo").and_then(|s| s.get("version")).and_then(JsonValue::as_str),
            Some(env!("CARGO_PKG_VERSION"))
        );

        // ping.
        let ping = call_and_parse(&mut server, r#"{"jsonrpc":"2.0","id":"p1","method":"ping"}"#);
        assert_eq!(ping.get("id").and_then(JsonValue::as_str), Some("p1"));
        assert_eq!(ping.get("result"), Some(&JsonValue::obj(vec![])));

        // tools/list.
        let list = call_and_parse(&mut server, r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#);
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
                "get_specs"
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
        assert_eq!(cfg_json.get("mode").and_then(JsonValue::as_str), Some("cpu"));
        assert_eq!(cfg_json.get("auto_cycle").and_then(JsonValue::as_bool), Some(true));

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
        assert_eq!(log_json.get("lines").and_then(JsonValue::as_f64), Some(500.0));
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
        assert!(status.get("disk_read_mb_s").and_then(JsonValue::as_f64).is_some());
        assert!(status.get("disk_write_mb_s").and_then(JsonValue::as_f64).is_some());
        assert!(status.get("net_up_kb_s").and_then(JsonValue::as_f64).is_some());
        assert!(status.get("net_down_kb_s").and_then(JsonValue::as_f64).is_some());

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
        assert_eq!(disks[0].get("label").and_then(JsonValue::as_str), Some("Disk 1"));
        assert!(disks[0].get("mount").and_then(JsonValue::as_str).is_some());
        assert!(disks[0].get("used_gb").and_then(JsonValue::as_f64).is_some());
        assert!(disks[0].get("total_gb").and_then(JsonValue::as_f64).is_some());
        assert!(disks[0].get("usage_pct").and_then(JsonValue::as_f64).is_some());

        // get_specs (demo mode).
        let r = call_and_parse(
            &mut server,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"get_specs","arguments":{}}}"#,
        );
        let (text, is_err) = extract_text(&r);
        assert!(!is_err);
        let specs = parse_json(&text).expect("valid specs JSON");
        assert_eq!(specs.get("device_name").and_then(JsonValue::as_str), Some("PC"));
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
}
