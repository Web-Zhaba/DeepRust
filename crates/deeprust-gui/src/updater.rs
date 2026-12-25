//! Zero-dependency GitHub Releases auto-updater for `deeprust-gui`.
//!
//! Fetches the latest release metadata from GitHub Releases API, validates semver
//! ordering and download URLs, downloads the platform archive and its `.sha256`
//! checksum into a temp directory, verifies SHA-256, extracts allowlisted binaries,
//! and applies the update safely on restart or clean exit.
//!
//! Uses zero extra Cargo dependencies:
//! - Pure-Rust SHA-256 checksum verification
//! - Windows: `powershell.exe` from `System32` (TLS 1.2+ + `Get-FileHash` + `ZipFile`)
//! - Linux: `curl` + `tar`

use deeprust_core::logger;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const GITHUB_LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/Web-Zhaba/DeepRust/releases/latest";
pub const GITHUB_RELEASES_URL: &str = "https://github.com/Web-Zhaba/DeepRust/releases";
pub const GITHUB_DOWNLOAD_PREFIX: &str = "https://github.com/Web-Zhaba/DeepRust/releases/download/";
pub const GITHUB_RELEASE_PAGE_PREFIX: &str = "https://github.com/Web-Zhaba/DeepRust/releases/";

pub const STARTUP_CHECK_DELAY: Duration = Duration::from_secs(5);
pub const AUTO_CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
const MAX_RELEASE_JSON_BYTES: usize = 2 * 1024 * 1024;
const MAX_ARCHIVE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_JSON_DEPTH: usize = 16;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Parsed GitHub release asset metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseAsset {
    pub name: String,
    pub download_url: String,
    pub size: u64,
}

/// Parsed subset of GitHub's `/releases/latest` JSON payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub tag_name: String,
    pub html_url: String,
    pub draft: bool,
    pub prerelease: bool,
    pub assets: Vec<ReleaseAsset>,
}

/// Staged, SHA-256-verified update ready to replace the running binary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedUpdate {
    pub version: String,
    pub staged_dir: PathBuf,
    pub gui_bin: PathBuf,
    pub gui_sha256: String,
    pub daemon_bin: Option<PathBuf>,
    pub daemon_sha256: Option<String>,
    pub release_url: String,
}

/// Current observable updater state rendered in Settings and the footer strip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateStatus {
    Idle,
    Checking,
    UpToDate,
    Downloading {
        version: String,
    },
    Ready(StagedUpdate),
    AvailableManual {
        version: String,
        release_url: String,
    },
    Error(String),
}

enum UpdateEvent {
    UpToDate,
    Downloading {
        version: String,
    },
    Ready(StagedUpdate),
    AvailableManual {
        version: String,
        release_url: String,
    },
    Error(String),
}

/// Non-blocking background updater coordinator owned by `App`.
pub struct UpdateManager {
    status: UpdateStatus,
    rx: Option<Receiver<UpdateEvent>>,
    last_check: Option<Instant>,
    started_at: Instant,
    handed_off: bool,
}

impl UpdateManager {
    pub fn new() -> Self {
        Self {
            status: UpdateStatus::Idle,
            rx: None,
            last_check: None,
            started_at: Instant::now(),
            handed_off: false,
        }
    }

    pub fn status(&self) -> &UpdateStatus {
        &self.status
    }

    pub fn is_busy(&self) -> bool {
        self.rx.is_some()
            || matches!(
                self.status,
                UpdateStatus::Checking | UpdateStatus::Downloading { .. }
            )
    }

    pub fn staged_update(&self) -> Option<&StagedUpdate> {
        match &self.status {
            UpdateStatus::Ready(st) => Some(st),
            _ => None,
        }
    }

    pub fn available_release_url(&self) -> Option<&str> {
        match &self.status {
            UpdateStatus::Ready(st) => Some(&st.release_url),
            UpdateStatus::AvailableManual { release_url, .. } => Some(release_url),
            _ => None,
        }
    }

    /// Return `true` when enough time has passed to start an automatic background check.
    pub fn should_auto_check(&self, now: Instant) -> bool {
        if self.is_busy() || matches!(self.status, UpdateStatus::Ready(_)) {
            return false;
        }
        match self.last_check {
            None => now.saturating_duration_since(self.started_at) >= STARTUP_CHECK_DELAY,
            Some(prev) => now.saturating_duration_since(prev) >= AUTO_CHECK_INTERVAL,
        }
    }

    /// Poll completed background events. Returns `true` if `status` changed.
    pub fn poll(&mut self) -> bool {
        let Some(rx) = self.rx.take() else {
            return false;
        };
        let mut changed = false;
        let mut disconnected = false;
        loop {
            match rx.try_recv() {
                Ok(UpdateEvent::UpToDate) => {
                    self.status = UpdateStatus::UpToDate;
                    changed = true;
                }
                Ok(UpdateEvent::Downloading { version }) => {
                    self.status = UpdateStatus::Downloading { version };
                    changed = true;
                }
                Ok(UpdateEvent::Ready(staged)) => {
                    self.cleanup_replaced_stage(&staged.staged_dir);
                    self.handed_off = false;
                    logger::log_info(&format!(
                        "updater: v{} downloaded, verified, and ready to install",
                        staged.version
                    ));
                    self.status = UpdateStatus::Ready(staged);
                    changed = true;
                }
                Ok(UpdateEvent::AvailableManual {
                    version,
                    release_url,
                }) => {
                    logger::log_info(&format!(
                        "updater: v{version} available (manual download: {release_url})"
                    ));
                    self.status = UpdateStatus::AvailableManual {
                        version,
                        release_url,
                    };
                    changed = true;
                }
                Ok(UpdateEvent::Error(msg)) => {
                    logger::log_warn(&format!("updater: {msg}"));
                    self.status = UpdateStatus::Error(msg);
                    changed = true;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }
        if !disconnected {
            self.rx = Some(rx);
        } else if matches!(
            self.status,
            UpdateStatus::Checking | UpdateStatus::Downloading { .. }
        ) {
            self.status = UpdateStatus::Error("update worker stopped unexpectedly".to_string());
            changed = true;
        }
        changed
    }

    /// Start checking GitHub Releases on a background thread.
    pub fn start_check(&mut self, current_version: &'static str, auto_download: bool) {
        if self.is_busy() {
            return;
        }
        let now = Instant::now();
        self.last_check = Some(now);
        self.status = UpdateStatus::Checking;
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);

        thread::spawn(move || {
            run_update_worker(current_version, auto_download, tx);
        });
    }

    /// Apply the currently staged update (if any).
    /// When `relaunch` is `true`, the updated `deeprust-gui` will be started after replacement.
    pub fn apply_staged(&mut self, relaunch: bool, start_minimized: bool) -> io::Result<()> {
        let Some(staged) = self.staged_update().cloned() else {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "no staged update available",
            ));
        };
        apply_staged_update(&staged, relaunch, start_minimized)?;
        self.handed_off = true;
        Ok(())
    }

    /// Reset next check timer when the user re-enables auto-update.
    pub fn schedule_soon(&mut self) {
        if matches!(self.status, UpdateStatus::Idle | UpdateStatus::Error(_)) {
            self.last_check = None;
            self.started_at = Instant::now()
                .checked_sub(STARTUP_CHECK_DELAY)
                .unwrap_or_else(Instant::now);
        }
    }

    fn cleanup_replaced_stage(&self, keep_dir: &Path) {
        if let UpdateStatus::Ready(ref old) = self.status {
            if old.staged_dir != keep_dir {
                let _ = fs::remove_dir_all(&old.staged_dir);
            }
        }
    }
}

impl Default for UpdateManager {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for UpdateManager {
    fn drop(&mut self) {
        if !self.handed_off {
            if let UpdateStatus::Ready(ref staged) = self.status {
                let _ = fs::remove_dir_all(&staged.staged_dir);
            }
        }
    }
}

/// Return the expected GitHub release archive asset name for the current platform/arch.
pub fn platform_asset_name() -> Option<&'static str> {
    if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        Some("deeprust-windows-x86_64.zip")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("deeprust-linux-x86_64.tar.gz")
    } else {
        None
    }
}

/// Parse a `vMAJOR.MINOR.PATCH` (or `MAJOR.MINOR.PATCH[-pre][+build]`) string into `(major, minor, patch)`.
pub fn parse_version(raw: &str) -> Option<(u64, u64, u64)> {
    let s = raw.trim();
    let s = s
        .strip_prefix('v')
        .or_else(|| s.strip_prefix('V'))
        .unwrap_or(s);
    let core = s.split(['-', '+']).next()?.trim();
    if core.is_empty() {
        return None;
    }
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = match parts.next() {
        Some(p) => p.parse::<u64>().ok()?,
        None => 0,
    };
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

/// Return `true` iff `latest` is strictly newer than `current` by numeric `(major, minor, patch)`.
pub fn is_newer_version(current: &str, latest: &str) -> bool {
    match (parse_version(current), parse_version(latest)) {
        (Some(cur), Some(lat)) => lat > cur,
        _ => false,
    }
}

/// Normalize a version string by stripping an optional leading `v`/`V`.
pub fn display_version(raw: &str) -> String {
    let s = raw.trim();
    s.strip_prefix('v')
        .or_else(|| s.strip_prefix('V'))
        .unwrap_or(s)
        .to_string()
}

fn has_unsafe_url_chars(url: &str) -> bool {
    url.chars().any(|c| {
        c.is_control()
            || c.is_whitespace()
            || matches!(c, '"' | '\'' | '\\' | '?' | '#' | '@' | '%')
    })
}

/// Reject any release asset download URL outside this repository's GitHub Releases downloads.
/// Requires the suffix after [`GITHUB_DOWNLOAD_PREFIX`] to be strictly `<tag>/<asset>`.
pub fn validate_download_url(url: &str) -> bool {
    let Some(suffix) = url.strip_prefix(GITHUB_DOWNLOAD_PREFIX) else {
        return false;
    };
    if has_unsafe_url_chars(url) {
        return false;
    }
    let mut parts = suffix.split('/');
    let (Some(tag), Some(asset), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    !tag.is_empty()
        && tag != "."
        && tag != ".."
        && !asset.is_empty()
        && asset != "."
        && asset != ".."
}

/// Reject any release page URL outside this repository's GitHub Releases pages.
pub fn validate_release_page_url(url: &str) -> bool {
    if has_unsafe_url_chars(url) {
        return false;
    }
    if url == GITHUB_RELEASES_URL {
        return true;
    }
    let Some(suffix) = url.strip_prefix(GITHUB_RELEASE_PAGE_PREFIX) else {
        return false;
    };
    !suffix.is_empty()
        && suffix
            .split('/')
            .all(|seg| !seg.is_empty() && seg != "." && seg != "..")
}

fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

// ---------------------------------------------------------------------------
// Minimal zero-dependency SHA-256 (FIPS 180-4)
// ---------------------------------------------------------------------------

struct Sha256 {
    state: [u32; 8],
    block: [u8; 64],
    block_len: usize,
    total_len: u64,
}

impl Sha256 {
    const K: [u32; 64] = [
        0x428a_2f98,
        0x7137_4491,
        0xb5c0_fbcf,
        0xe9b5_dba5,
        0x3956_c25b,
        0x59f1_11f1,
        0x923f_82a4,
        0xab1c_5ed5,
        0xd807_aa98,
        0x1283_5b01,
        0x2431_85be,
        0x550c_7dc3,
        0x72be_5d74,
        0x80de_b1fe,
        0x9bdc_06a7,
        0xc19b_f174,
        0xe49b_69c1,
        0xefbe_4786,
        0x0fc1_9dc6,
        0x240c_a1cc,
        0x2de9_2c6f,
        0x4a74_84aa,
        0x5cb0_a9dc,
        0x76f9_88da,
        0x983e_5152,
        0xa831_c66d,
        0xb003_27c8,
        0xbf59_7fc7,
        0xc6e0_0bf3,
        0xd5a7_9147,
        0x06ca_6351,
        0x1429_2967,
        0x27b7_0a85,
        0x2e1b_2138,
        0x4d2c_6dfc,
        0x5338_0d13,
        0x650a_7354,
        0x766a_0abb,
        0x81c2_c92e,
        0x9272_2c85,
        0xa2bf_e8a1,
        0xa81a_664b,
        0xc24b_8b70,
        0xc76c_51a3,
        0xd192_e819,
        0xd699_0624,
        0xf40e_3585,
        0x106a_a070,
        0x19a4_c116,
        0x1e37_6c08,
        0x2748_774c,
        0x34b0_bcb5,
        0x391c_0cb3,
        0x4ed8_aa4a,
        0x5b9c_ca4f,
        0x682e_6ff3,
        0x748f_82ee,
        0x78a5_636f,
        0x84c8_7814,
        0x8cc7_0208,
        0x90be_fffa,
        0xa450_6ceb,
        0xbef9_a3f7,
        0xc671_78f2,
    ];

    fn new() -> Self {
        Self {
            state: [
                0x6a09_e667,
                0xbb67_ae85,
                0x3c6e_f372,
                0xa54f_f53a,
                0x510e_527f,
                0x9b05_688c,
                0x1f83_d9ab,
                0x5be0_cd19,
            ],
            block: [0u8; 64],
            block_len: 0,
            total_len: 0,
        }
    }

    fn compress(&mut self, chunk: &[u8; 64]) {
        let mut w = [0u32; 64];
        for (i, dst) in w[..16].iter_mut().enumerate() {
            let j = i * 4;
            *dst = u32::from_be_bytes([chunk[j], chunk[j + 1], chunk[j + 2], chunk[j + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for (&k, &wi) in Self::K.iter().zip(&w) {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(k)
                .wrapping_add(wi);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        for (dst, add) in self.state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *dst = dst.wrapping_add(add);
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total_len = self.total_len.wrapping_add(data.len() as u64);
        if self.block_len > 0 {
            let take = (64 - self.block_len).min(data.len());
            self.block[self.block_len..self.block_len + take].copy_from_slice(&data[..take]);
            self.block_len += take;
            data = &data[take..];
            if self.block_len == 64 {
                let chunk = self.block;
                self.compress(&chunk);
                self.block_len = 0;
            }
        }
        while data.len() >= 64 {
            let mut chunk = [0u8; 64];
            chunk.copy_from_slice(&data[..64]);
            self.compress(&chunk);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.block[..data.len()].copy_from_slice(data);
            self.block_len = data.len();
        }
    }

    fn finalize_hex(mut self) -> String {
        let bit_len = self.total_len.wrapping_mul(8);
        let mut pad = [0u8; 128];
        pad[0] = 0x80;
        let pad_len = if self.block_len < 56 {
            56 - self.block_len
        } else {
            120 - self.block_len
        };
        pad[pad_len..pad_len + 8].copy_from_slice(&bit_len.to_be_bytes());
        self.update(&pad[..pad_len + 8]);

        let mut out = String::with_capacity(64);
        const HEX: &[u8; 16] = b"0123456789abcdef";
        for word in self.state {
            for b in word.to_be_bytes() {
                out.push(HEX[(b >> 4) as usize] as char);
                out.push(HEX[(b & 0x0f) as usize] as char);
            }
        }
        out
    }
}

#[cfg(test)]
fn sha256_bytes(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    h.finalize_hex()
}

fn sha256_file(path: &Path) -> io::Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize_hex())
}

fn ensure_regular_file(path: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "staged file is a reparse point",
            ));
        }
    }
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "staged entry is not a regular file",
        ));
    }
    Ok(())
}

/// Parse a `.sha256` checksum file line (`<64-hex>  <filename>`) and return lowercase hex.
pub fn parse_sha256_file(contents: &str, expected_asset_name: &str) -> Option<String> {
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut iter = trimmed.split_whitespace();
        let hash = iter.next()?;
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        if let Some(name) = iter.next() {
            let clean_name = name.strip_prefix('*').unwrap_or(name);
            let base = clean_name.rsplit(['/', '\\']).next().unwrap_or(clean_name);
            if !base.eq_ignore_ascii_case(expected_asset_name) {
                continue;
            }
        }
        return Some(hash.to_ascii_lowercase());
    }
    None
}

/// Return `true` if `exe_path` looks like a Cargo debug build (`.../target/debug/...`).
pub fn is_dev_build_path(exe_path: &Path) -> bool {
    let norm = exe_path
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    norm.contains("/target/debug/")
}

#[cfg(unix)]
fn current_euid() -> u32 {
    extern "C" {
        fn geteuid() -> u32;
    }
    unsafe { geteuid() }
}

#[cfg(unix)]
fn ensure_private_unix_dir(dir: &Path) -> io::Result<()> {
    use std::fs::DirBuilder;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};

    let meta = match fs::symlink_metadata(dir) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            match DirBuilder::new().mode(0o700).create(dir) {
                Ok(()) => {}
                Err(ce) if ce.kind() == io::ErrorKind::AlreadyExists => {}
                Err(ce) => return Err(ce),
            }
            fs::symlink_metadata(dir)?
        }
        Err(e) => return Err(e),
    };
    if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "staging base path is not a regular directory",
        ));
    }
    if meta.uid() != current_euid() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "staging base directory is not owned by current user",
        ));
    }
    if meta.mode() & 0o077 != 0 {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

#[cfg(unix)]
fn unix_stage_base_dir() -> io::Result<PathBuf> {
    use std::os::unix::fs::MetadataExt;

    if let Some(rt) = std::env::var_os("XDG_RUNTIME_DIR") {
        let p = PathBuf::from(rt);
        if !p.as_os_str().is_empty() && p.is_absolute() {
            if let Ok(meta) = fs::symlink_metadata(&p) {
                if !meta.file_type().is_symlink()
                    && meta.file_type().is_dir()
                    && meta.uid() == current_euid()
                {
                    return Ok(p);
                }
            }
        }
    }
    let fallback = std::env::temp_dir().join(format!("deeprust-upd-{}", current_euid()));
    ensure_private_unix_dir(&fallback)?;
    Ok(fallback)
}

fn create_unique_stage_dir() -> io::Result<(PathBuf, PathBuf)> {
    let pid = std::process::id();
    #[cfg(unix)]
    let base = unix_stage_base_dir()?;
    #[cfg(not(unix))]
    let base = std::env::temp_dir();

    for _ in 0..32 {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let staged_dir = base.join(format!("deeprust-update-{pid}-{seq}-{nanos}"));
        #[cfg(unix)]
        let create_res = {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new().mode(0o700).create(&staged_dir)
        };
        #[cfg(not(unix))]
        let create_res = fs::create_dir(&staged_dir);

        match create_res {
            Ok(()) => {
                let extract_dir = staged_dir.join("extract");
                #[cfg(unix)]
                let ext_res = {
                    use std::os::unix::fs::DirBuilderExt;
                    fs::DirBuilder::new().mode(0o700).create(&extract_dir)
                };
                #[cfg(not(unix))]
                let ext_res = fs::create_dir(&extract_dir);
                if let Err(e) = ext_res {
                    let _ = fs::remove_dir_all(&staged_dir);
                    return Err(e);
                }
                return Ok((staged_dir, extract_dir));
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate unique update staging directory",
    ))
}

fn run_update_worker(
    current_version: &'static str,
    auto_download: bool,
    tx: mpsc::Sender<UpdateEvent>,
) {
    let json = match fetch_latest_release_json() {
        Ok(body) => body,
        Err(e) => {
            let _ = tx.send(UpdateEvent::Error(format!("release check failed: {e}")));
            return;
        }
    };
    let Some(release) = parse_release_json(&json) else {
        let _ = tx.send(UpdateEvent::Error(
            "failed to parse GitHub release metadata".to_string(),
        ));
        return;
    };
    if release.draft || release.prerelease {
        let _ = tx.send(UpdateEvent::UpToDate);
        return;
    }
    if !is_newer_version(current_version, &release.tag_name) {
        let _ = tx.send(UpdateEvent::UpToDate);
        return;
    }
    let version = display_version(&release.tag_name);
    let release_url = if validate_release_page_url(&release.html_url) {
        release.html_url.clone()
    } else {
        GITHUB_RELEASES_URL.to_string()
    };

    let Some(asset_name) = platform_asset_name() else {
        let _ = tx.send(UpdateEvent::AvailableManual {
            version,
            release_url,
        });
        return;
    };
    let sha_asset_name = format!("{asset_name}.sha256");
    let archive_asset = release.assets.iter().find(|a| a.name == asset_name);
    let sha_asset = release.assets.iter().find(|a| a.name == sha_asset_name);

    let (Some(archive_asset), Some(sha_asset)) = (archive_asset, sha_asset) else {
        let _ = tx.send(UpdateEvent::AvailableManual {
            version,
            release_url,
        });
        return;
    };
    if !auto_download
        || !validate_download_url(&archive_asset.download_url)
        || !validate_download_url(&sha_asset.download_url)
        || archive_asset.size > MAX_ARCHIVE_BYTES
    {
        let _ = tx.send(UpdateEvent::AvailableManual {
            version,
            release_url,
        });
        return;
    }

    let _ = tx.send(UpdateEvent::Downloading {
        version: version.clone(),
    });

    match download_verify_and_stage(
        &version,
        asset_name,
        &archive_asset.download_url,
        &sha_asset.download_url,
        release_url,
    ) {
        Ok(staged) => {
            if let Err(e) = tx.send(UpdateEvent::Ready(staged)) {
                if let UpdateEvent::Ready(staged) = e.0 {
                    let _ = fs::remove_dir_all(&staged.staged_dir);
                }
            }
        }
        Err(e) => {
            let _ = tx.send(UpdateEvent::Error(format!("download failed: {e}")));
        }
    }
}

fn dir_is_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".deeprust-write-test-{}", std::process::id()));
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(f) => {
            drop(f);
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

// ---------------------------------------------------------------------------
// Minimal zero-dependency JSON parser for GitHub Releases API response
// ---------------------------------------------------------------------------

enum JsonVal {
    Obj(Vec<(String, JsonVal)>),
    Arr(Vec<JsonVal>),
    Str(String),
    Num(Option<u64>),
    Bool(bool),
    Null,
}

impl JsonVal {
    fn get(&self, key: &str) -> Option<&JsonVal> {
        match self {
            JsonVal::Obj(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            JsonVal::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    fn as_bool(&self) -> Option<bool> {
        match self {
            JsonVal::Bool(b) => Some(*b),
            _ => None,
        }
    }

    fn as_u64(&self) -> Option<u64> {
        match self {
            JsonVal::Num(n) => *n,
            _ => None,
        }
    }

    fn as_arr(&self) -> Option<&[JsonVal]> {
        match self {
            JsonVal::Arr(a) => Some(a.as_slice()),
            _ => None,
        }
    }
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            bytes: input.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len()
            && matches!(self.bytes[self.pos], b' ' | b'\t' | b'\r' | b'\n')
        {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn parse_val(&mut self, depth: usize) -> Option<JsonVal> {
        if depth > MAX_JSON_DEPTH {
            return None;
        }
        self.skip_ws();
        match self.peek()? {
            b'{' => self.parse_obj(depth + 1),
            b'[' => self.parse_arr(depth + 1),
            b'"' => self.parse_str().map(JsonVal::Str),
            b't' => self.expect_lit(b"true").then_some(JsonVal::Bool(true)),
            b'f' => self.expect_lit(b"false").then_some(JsonVal::Bool(false)),
            b'n' => self.expect_lit(b"null").then_some(JsonVal::Null),
            b'-' | b'0'..=b'9' => self.parse_num().map(JsonVal::Num),
            _ => None,
        }
    }

    fn expect_lit(&mut self, lit: &[u8]) -> bool {
        if self.bytes[self.pos..].starts_with(lit) {
            self.pos += lit.len();
            true
        } else {
            false
        }
    }

    fn parse_obj(&mut self, depth: usize) -> Option<JsonVal> {
        self.pos += 1; // '{'
        let mut entries = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Some(JsonVal::Obj(entries));
        }
        loop {
            self.skip_ws();
            let key = self.parse_str()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return None;
            }
            self.pos += 1;
            let val = self.parse_val(depth)?;
            // Only keep fields we care about at top level / asset level to stay tiny.
            if depth <= 3 {
                entries.push((key, val));
            }
            self.skip_ws();
            match self.peek()? {
                b',' => self.pos += 1,
                b'}' => {
                    self.pos += 1;
                    return Some(JsonVal::Obj(entries));
                }
                _ => return None,
            }
        }
    }

    fn parse_arr(&mut self, depth: usize) -> Option<JsonVal> {
        self.pos += 1; // '['
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Some(JsonVal::Arr(items));
        }
        loop {
            let val = self.parse_val(depth)?;
            if depth <= 3 {
                items.push(val);
            }
            self.skip_ws();
            match self.peek()? {
                b',' => self.pos += 1,
                b']' => {
                    self.pos += 1;
                    return Some(JsonVal::Arr(items));
                }
                _ => return None,
            }
        }
    }

    fn parse_str(&mut self) -> Option<String> {
        if self.peek() != Some(b'"') {
            return None;
        }
        self.pos += 1;
        let mut out = Vec::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            self.pos += 1;
            match b {
                b'"' => return String::from_utf8(out).ok(),
                b'\\' => {
                    let esc = *self.bytes.get(self.pos)?;
                    self.pos += 1;
                    match esc {
                        b'"' => out.push(b'"'),
                        b'\\' => out.push(b'\\'),
                        b'/' => out.push(b'/'),
                        b'b' => out.push(0x08),
                        b'f' => out.push(0x0c),
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'u' => {
                            let code = self.parse_hex4()?;
                            let ch = if (0xD800..=0xDBFF).contains(&code)
                                && self.bytes[self.pos..].starts_with(b"\\u")
                            {
                                self.pos += 2;
                                let lo = self.parse_hex4()?;
                                if (0xDC00..=0xDFFF).contains(&lo) {
                                    let combined = 0x10000
                                        + (((code - 0xD800) as u32) << 10)
                                        + ((lo - 0xDC00) as u32);
                                    char::from_u32(combined).unwrap_or('\u{FFFD}')
                                } else {
                                    '\u{FFFD}'
                                }
                            } else {
                                char::from_u32(code as u32).unwrap_or('\u{FFFD}')
                            };
                            let mut buf = [0u8; 4];
                            out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                        }
                        _ => return None,
                    }
                }
                c if c < 0x20 => return None,
                c => out.push(c),
            }
        }
        None
    }

    fn parse_hex4(&mut self) -> Option<u16> {
        if self.pos + 4 > self.bytes.len() {
            return None;
        }
        let s = std::str::from_utf8(&self.bytes[self.pos..self.pos + 4]).ok()?;
        let v = u16::from_str_radix(s, 16).ok()?;
        self.pos += 4;
        Some(v)
    }

    fn parse_num(&mut self) -> Option<Option<u64>> {
        let neg = if self.peek() == Some(b'-') {
            self.pos += 1;
            true
        } else {
            false
        };
        let int_start = self.pos;
        match self.peek()? {
            b'0' => {
                self.pos += 1;
                if matches!(self.peek(), Some(b'0'..=b'9')) {
                    return None;
                }
            }
            b'1'..=b'9' => {
                self.pos += 1;
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return None,
        }
        let int_end = self.pos;
        let mut is_float = false;
        if self.peek() == Some(b'.') {
            is_float = true;
            self.pos += 1;
            let frac_start = self.pos;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
            if self.pos == frac_start {
                return None;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            is_float = true;
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            let exp_start = self.pos;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
            if self.pos == exp_start {
                return None;
            }
        }
        if neg || is_float {
            return Some(None);
        }
        let int_str = std::str::from_utf8(&self.bytes[int_start..int_end]).ok()?;
        Some(int_str.parse::<u64>().ok())
    }
}

/// Parse the GitHub `/releases/latest` JSON payload into [`ReleaseInfo`].
pub fn parse_release_json(input: &str) -> Option<ReleaseInfo> {
    if input.len() > MAX_RELEASE_JSON_BYTES {
        return None;
    }
    let trimmed = input.trim_start_matches('\u{FEFF}');
    let mut parser = JsonParser::new(trimmed);
    let root = parser.parse_val(0)?;
    parser.skip_ws();
    if parser.pos != parser.bytes.len() {
        return None;
    }
    let tag_name = root.get("tag_name")?.as_str()?.to_string();
    let html_url = root
        .get("html_url")
        .and_then(JsonVal::as_str)
        .unwrap_or(GITHUB_RELEASES_URL)
        .to_string();
    let draft = root
        .get("draft")
        .and_then(JsonVal::as_bool)
        .unwrap_or(false);
    let prerelease = root
        .get("prerelease")
        .and_then(JsonVal::as_bool)
        .unwrap_or(false);
    let mut assets = Vec::new();
    if let Some(arr) = root.get("assets").and_then(JsonVal::as_arr) {
        for item in arr {
            let (Some(name), Some(url)) = (
                item.get("name").and_then(JsonVal::as_str),
                item.get("browser_download_url").and_then(JsonVal::as_str),
            ) else {
                continue;
            };
            let size = item.get("size").and_then(JsonVal::as_u64).unwrap_or(0);
            assets.push(ReleaseAsset {
                name: name.to_string(),
                download_url: url.to_string(),
                size,
            });
        }
    }
    Some(ReleaseInfo {
        tag_name,
        html_url,
        draft,
        prerelease,
        assets,
    })
}

// ---------------------------------------------------------------------------
// Platform transport: Windows (PowerShell from System32)
// ---------------------------------------------------------------------------

#[cfg(target_os = "windows")]
fn ps_single_quote(s: &str) -> Option<String> {
    if s.contains(['\r', '\n', '\0']) {
        return None;
    }
    Some(format!("'{}'", s.replace('\'', "''")))
}

#[cfg(target_os = "windows")]
fn fetch_latest_release_json() -> io::Result<String> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let ps = crate::platform::powershell_path().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "powershell.exe not found in System32",
        )
    })?;
    let script = "\
        $ErrorActionPreference='Stop';\
        $ProgressPreference='SilentlyContinue';\
        [Console]::OutputEncoding=[Text.Encoding]::UTF8;\
        [Net.ServicePointManager]::SecurityProtocol=[Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12;\
        $r=Invoke-WebRequest -Uri $env:DEEPRUST_UPD_URL -Headers @{'User-Agent'='DeepRust';'Accept'='application/vnd.github+json'} -TimeoutSec 15 -UseBasicParsing;\
        [Console]::Out.Write($r.Content)";
    let out = Command::new(ps)
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("DEEPRUST_UPD_URL", GITHUB_LATEST_RELEASE_API)
        .creation_flags(CREATE_NO_WINDOW)
        .output()?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(io::Error::other(if err.is_empty() {
            format!("HTTP fetch exited with {}", out.status)
        } else {
            err
        }));
    }
    if out.stdout.len() > MAX_RELEASE_JSON_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "release metadata exceeded size limit",
        ));
    }
    String::from_utf8(out.stdout)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))
}

#[cfg(target_os = "windows")]
fn download_verify_and_stage(
    version: &str,
    asset_name: &str,
    archive_url: &str,
    sha_url: &str,
    release_url: String,
) -> io::Result<StagedUpdate> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let ps = crate::platform::powershell_path().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "powershell.exe not found in System32",
        )
    })?;
    let (staged_dir, extract_dir) = create_unique_stage_dir()?;

    let cleanup = |dir: &Path| {
        let _ = fs::remove_dir_all(dir);
    };

    let sha_path = staged_dir.join("expected.sha256");
    let zip_path = staged_dir.join(asset_name);

    // 1. Download `.sha256` checksum text first.
    let dl_sha_script = "\
        $ErrorActionPreference='Stop';\
        $ProgressPreference='SilentlyContinue';\
        [Net.ServicePointManager]::SecurityProtocol=[Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12;\
        Invoke-WebRequest -Uri $env:DEEPRUST_UPD_URL -OutFile $env:DEEPRUST_UPD_OUT -Headers @{'User-Agent'='DeepRust'} -TimeoutSec 20 -UseBasicParsing";
    let sha_out = Command::new(&ps)
        .args(["-NoProfile", "-NonInteractive", "-Command", dl_sha_script])
        .env("DEEPRUST_UPD_URL", sha_url)
        .env("DEEPRUST_UPD_OUT", &sha_path)
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    if !sha_out.is_ok_and(|o| o.status.success()) {
        cleanup(&staged_dir);
        return Err(io::Error::other("failed to download SHA-256 checksum"));
    }
    let sha_txt = fs::read_to_string(&sha_path).inspect_err(|_| {
        cleanup(&staged_dir);
    })?;
    let Some(expected_hash) = parse_sha256_file(&sha_txt, asset_name) else {
        cleanup(&staged_dir);
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid SHA-256 checksum file",
        ));
    };

    // 2. Download zip, verify SHA-256, and extract allowlisted binaries only.
    let stage_script = "\
        $ErrorActionPreference='Stop';\
        $ProgressPreference='SilentlyContinue';\
        [Net.ServicePointManager]::SecurityProtocol=[Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12;\
        Invoke-WebRequest -Uri $env:DEEPRUST_UPD_URL -OutFile $env:DEEPRUST_UPD_ZIP -Headers @{'User-Agent'='DeepRust'} -TimeoutSec 120 -UseBasicParsing;\
        $fi=Get-Item -LiteralPath $env:DEEPRUST_UPD_ZIP;\
        if($fi.Length -le 0 -or $fi.Length -gt 67108864){throw 'Archive size out of bounds'};\
        $actual=(Get-FileHash -LiteralPath $env:DEEPRUST_UPD_ZIP -Algorithm SHA256).Hash.ToLowerInvariant();\
        if($actual -ne $env:DEEPRUST_UPD_HASH){throw 'SHA-256 mismatch'};\
        Add-Type -AssemblyName System.IO.Compression.FileSystem;\
        $zip=[IO.Compression.ZipFile]::OpenRead($env:DEEPRUST_UPD_ZIP);\
        try{\
            $allow=@('deeprust-gui.exe','deeprustd.exe');\
            $seen=@{};\
            foreach($e in $zip.Entries){\
                $segs=$e.FullName -split '[/\\\\]';\
                if($segs -contains '..'){throw 'Archive entry contains path traversal'};\
                if($allow -contains $e.Name){\
                    if($seen.ContainsKey($e.Name)){throw ('Duplicate archive entry: ' + $e.Name)};\
                    $seen[$e.Name]=$true;\
                    if($e.Length -le 0 -or $e.Length -gt 67108864){throw ('Archive entry size out of bounds: ' + $e.Name)};\
                    $dst=Join-Path $env:DEEPRUST_UPD_DIR $e.Name;\
                    $s=$e.Open();\
                    try{$fs=[IO.File]::Create($dst);try{$s.CopyTo($fs)}finally{$fs.Dispose()}}finally{$s.Dispose()}\
                }\
            }\
        }finally{$zip.Dispose()}";
    let stage_out = Command::new(&ps)
        .args(["-NoProfile", "-NonInteractive", "-Command", stage_script])
        .env("DEEPRUST_UPD_URL", archive_url)
        .env("DEEPRUST_UPD_ZIP", &zip_path)
        .env("DEEPRUST_UPD_HASH", &expected_hash)
        .env("DEEPRUST_UPD_DIR", &extract_dir)
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    let _ = fs::remove_file(&zip_path);
    let _ = fs::remove_file(&sha_path);
    match stage_out {
        Ok(o) if o.status.success() => {}
        Ok(o) => {
            cleanup(&staged_dir);
            let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
            return Err(io::Error::other(if err.is_empty() {
                "download or checksum verification failed".to_string()
            } else {
                err
            }));
        }
        Err(e) => {
            cleanup(&staged_dir);
            return Err(e);
        }
    }

    let gui_bin = extract_dir.join("deeprust-gui.exe");
    if let Err(e) = ensure_regular_file(&gui_bin) {
        cleanup(&staged_dir);
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("release archive did not contain valid deeprust-gui.exe: {e}"),
        ));
    }
    let gui_sha256 = sha256_file(&gui_bin).inspect_err(|_| {
        cleanup(&staged_dir);
    })?;
    let daemon_candidate = extract_dir.join("deeprustd.exe");
    let (daemon_bin, daemon_sha256) = if daemon_candidate.exists() {
        if let Err(e) = ensure_regular_file(&daemon_candidate) {
            cleanup(&staged_dir);
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("release archive contained invalid deeprustd.exe: {e}"),
            ));
        }
        let h = sha256_file(&daemon_candidate).inspect_err(|_| {
            cleanup(&staged_dir);
        })?;
        (Some(daemon_candidate), Some(h))
    } else {
        (None, None)
    };

    Ok(StagedUpdate {
        version: version.to_string(),
        staged_dir,
        gui_bin,
        gui_sha256,
        daemon_bin,
        daemon_sha256,
        release_url,
    })
}

#[cfg(target_os = "windows")]
fn apply_staged_update(
    staged: &StagedUpdate,
    relaunch: bool,
    start_minimized: bool,
) -> io::Result<()> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const DETACHED_PROCESS: u32 = 0x0000_0008;

    if !is_sha256_hex(&staged.gui_sha256) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid staged GUI checksum",
        ));
    }
    let daemon_hash = match (&staged.daemon_bin, &staged.daemon_sha256) {
        (Some(_), Some(h)) if is_sha256_hex(h) => h.to_ascii_lowercase(),
        (None, None) => String::new(),
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid staged daemon checksum",
            ));
        }
    };
    let gui_hash = staged.gui_sha256.to_ascii_lowercase();

    let current_exe = std::env::current_exe()?;
    let exe_dir = current_exe.parent().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "executable has no parent dir")
    })?;
    let writable = dir_is_writable(exe_dir);
    let pid = std::process::id();

    if writable {
        let ps = crate::platform::powershell_path().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "powershell.exe not found in System32",
            )
        })?;
        let script = "\
            $ErrorActionPreference='Stop';\
            function Assert-NotReparse($p){$it=Get-Item -LiteralPath $p -Force -ErrorAction Stop;if($it.Attributes -band [IO.FileAttributes]::ReparsePoint){throw ('Reparse point: '+$p)}};\
            function Invoke-SafeSwap($src,$dst,$tries){\
                $old=$dst+'.old';\
                $moved=$false;\
                if(Test-Path -LiteralPath $old){Remove-Item -LiteralPath $old -Force -ErrorAction SilentlyContinue};\
                for($i=0;$i -lt $tries;$i++){\
                    try{\
                        if(Test-Path -LiteralPath $dst){Move-Item -LiteralPath $dst -Destination $old -Force -ErrorAction Stop;$moved=$true};\
                        Copy-Item -LiteralPath $src -Destination $dst -Force -ErrorAction Stop;\
                        if($moved){Remove-Item -LiteralPath $old -Force -ErrorAction SilentlyContinue};\
                        return $true\
                    }catch{\
                        if($moved -and !(Test-Path -LiteralPath $dst) -and (Test-Path -LiteralPath $old)){try{Move-Item -LiteralPath $old -Destination $dst -Force -ErrorAction Stop}catch{};$moved=$false};\
                        Start-Sleep -Milliseconds 300\
                    }\
                };\
                return $false\
            };\
            $stageDir=$env:DEEPRUST_UPD_STAGE;\
            $stageSafe=$false;\
            try{\
                $pidToWait=[int]$env:DEEPRUST_UPD_PID;\
                try{Wait-Process -Id $pidToWait -Timeout 15 -ErrorAction SilentlyContinue}catch{};\
                $dstGui=$env:DEEPRUST_UPD_EXE;\
                $srcGui=$env:DEEPRUST_UPD_SRC_GUI;\
                $srcD=$env:DEEPRUST_UPD_SRC_DAEMON;\
                $expGui=$env:DEEPRUST_UPD_GUI_HASH.ToLowerInvariant();\
                $expD=$env:DEEPRUST_UPD_DAEMON_HASH.ToLowerInvariant();\
                Assert-NotReparse $stageDir;\
                $stageSafe=$true;\
                Assert-NotReparse (Split-Path -Parent $srcGui);\
                Assert-NotReparse $srcGui;\
                $actualGui=(Get-FileHash -LiteralPath $srcGui -Algorithm SHA256).Hash.ToLowerInvariant();\
                if($actualGui -ne $expGui){throw 'Staged GUI SHA-256 mismatch'};\
                $dstD=Join-Path (Split-Path -Parent $dstGui) 'deeprustd.exe';\
                $haveDaemon=$false;\
                if($srcD -and $expD){\
                    Assert-NotReparse $srcD;\
                    $actualD=(Get-FileHash -LiteralPath $srcD -Algorithm SHA256).Hash.ToLowerInvariant();\
                    if($actualD -ne $expD){throw 'Staged daemon SHA-256 mismatch'};\
                    $haveDaemon=$true\
                };\
                $replaced=Invoke-SafeSwap $srcGui $dstGui 20;\
                if($replaced -and $haveDaemon -and (Test-Path -LiteralPath $dstD)){\
                    [void](Invoke-SafeSwap $srcD $dstD 10)\
                };\
                if($replaced -and $env:DEEPRUST_UPD_RELAUNCH -eq '1'){\
                    $argList=@('--wait-instance');\
                    if($env:DEEPRUST_UPD_MINIMIZED -eq '1'){$argList+='--minimized'};\
                    Start-Process -FilePath $dstGui -ArgumentList $argList\
                }\
            }finally{\
                if($stageSafe){Start-Sleep -Milliseconds 400;Remove-Item -LiteralPath $stageDir -Recurse -Force -ErrorAction SilentlyContinue}\
            }";
        let mut cmd = Command::new(ps);
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", script])
            .env("DEEPRUST_UPD_PID", pid.to_string())
            .env("DEEPRUST_UPD_EXE", &current_exe)
            .env("DEEPRUST_UPD_SRC_GUI", &staged.gui_bin)
            .env("DEEPRUST_UPD_GUI_HASH", &gui_hash)
            .env(
                "DEEPRUST_UPD_SRC_DAEMON",
                staged
                    .daemon_bin
                    .as_ref()
                    .map(|p| p.as_os_str())
                    .unwrap_or_default(),
            )
            .env("DEEPRUST_UPD_DAEMON_HASH", &daemon_hash)
            .env("DEEPRUST_UPD_STAGE", &staged.staged_dir)
            .env("DEEPRUST_UPD_RELAUNCH", if relaunch { "1" } else { "0" })
            .env(
                "DEEPRUST_UPD_MINIMIZED",
                if start_minimized { "1" } else { "0" },
            )
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS);
        cmd.spawn()?;
        return Ok(());
    }

    if !relaunch {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "install directory is not writable",
        ));
    }

    // Elevated fallback for non-writable install dirs (e.g. Program Files) on explicit click.
    let q_exe = ps_single_quote(&current_exe.to_string_lossy())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid exe path"))?;
    let q_gui = ps_single_quote(&staged.gui_bin.to_string_lossy())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid staged gui path"))?;
    let q_daemon = match &staged.daemon_bin {
        Some(p) => ps_single_quote(&p.to_string_lossy()).unwrap_or_else(|| "''".to_string()),
        None => "''".to_string(),
    };
    let q_stage = ps_single_quote(&staged.staged_dir.to_string_lossy())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid stage dir path"))?;
    let min_flag = if start_minimized { "1" } else { "0" };
    let script = format!(
        "$ErrorActionPreference='Stop';\
         function Assert-NotReparse($p){{$it=Get-Item -LiteralPath $p -Force -ErrorAction Stop;if($it.Attributes -band [IO.FileAttributes]::ReparsePoint){{throw ('Reparse point: '+$p)}}}};\
         function Invoke-SafeSwap($src,$dst,$tries){{$old=$dst+'.old';$moved=$false;if(Test-Path -LiteralPath $old){{Remove-Item -LiteralPath $old -Force -ErrorAction SilentlyContinue}};for($i=0;$i -lt $tries;$i++){{try{{if(Test-Path -LiteralPath $dst){{Move-Item -LiteralPath $dst -Destination $old -Force -ErrorAction Stop;$moved=$true}};Copy-Item -LiteralPath $src -Destination $dst -Force -ErrorAction Stop;if($moved){{Remove-Item -LiteralPath $old -Force -ErrorAction SilentlyContinue}};return $true}}catch{{if($moved -and !(Test-Path -LiteralPath $dst) -and (Test-Path -LiteralPath $old)){{try{{Move-Item -LiteralPath $old -Destination $dst -Force -ErrorAction Stop}}catch{{}};$moved=$false}};Start-Sleep -Milliseconds 300}}}};return $false}};\
         $stageDir={q_stage};$stageSafe=$false;\
         try{{\
           try{{Wait-Process -Id {pid} -Timeout 15 -ErrorAction SilentlyContinue}}catch{{}};\
           $dstGui={q_exe};$srcGui={q_gui};$srcD={q_daemon};$expGui='{gui_hash}';$expD='{daemon_hash}';\
           Assert-NotReparse $stageDir;$stageSafe=$true;\
           Assert-NotReparse (Split-Path -Parent $srcGui);Assert-NotReparse $srcGui;\
           $actualGui=(Get-FileHash -LiteralPath $srcGui -Algorithm SHA256).Hash.ToLowerInvariant();\
           if($actualGui -ne $expGui){{throw 'Staged GUI SHA-256 mismatch'}};\
           $dstD=Join-Path (Split-Path -Parent $dstGui) 'deeprustd.exe';$haveDaemon=$false;\
           if($srcD -and $expD){{Assert-NotReparse $srcD;$actualD=(Get-FileHash -LiteralPath $srcD -Algorithm SHA256).Hash.ToLowerInvariant();if($actualD -ne $expD){{throw 'Staged daemon SHA-256 mismatch'}};$haveDaemon=$true}};\
           $replaced=Invoke-SafeSwap $srcGui $dstGui 20;\
           if($replaced -and $haveDaemon -and (Test-Path -LiteralPath $dstD)){{[void](Invoke-SafeSwap $srcD $dstD 10)}};\
           if($replaced){{$argList=@('--wait-instance');if('{min_flag}' -eq '1'){{$argList+='--minimized'}};Start-Process -FilePath $dstGui -ArgumentList $argList}}\
         }}finally{{if($stageSafe){{Start-Sleep -Milliseconds 400;Remove-Item -LiteralPath $stageDir -Recurse -Force -ErrorAction SilentlyContinue}}}}"
    );
    let args = format!("-NoProfile -NonInteractive -WindowStyle Hidden -Command \"{script}\"");
    if crate::platform::run_powershell_elevated(&args) {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "elevation cancelled or failed",
        ))
    }
}

// ---------------------------------------------------------------------------
// Platform transport: Linux (`curl` + `sha256sum` + `tar`)
// ---------------------------------------------------------------------------

#[cfg(not(target_os = "windows"))]
fn fetch_latest_release_json() -> io::Result<String> {
    use std::process::Command;

    let out = Command::new("curl")
        .args([
            "-fsSL",
            "--max-time",
            "15",
            "-H",
            "User-Agent: DeepRust",
            "-H",
            "Accept: application/vnd.github+json",
            GITHUB_LATEST_RELEASE_API,
        ])
        .output()?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(io::Error::other(if err.is_empty() {
            format!("curl exited with {}", out.status)
        } else {
            err
        }));
    }
    if out.stdout.len() > MAX_RELEASE_JSON_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "release metadata exceeded size limit",
        ));
    }
    String::from_utf8(out.stdout)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))
}

#[cfg(not(target_os = "windows"))]
fn download_verify_and_stage(
    version: &str,
    asset_name: &str,
    archive_url: &str,
    sha_url: &str,
    release_url: String,
) -> io::Result<StagedUpdate> {
    use std::process::Command;

    let (staged_dir, extract_dir) = create_unique_stage_dir()?;

    let cleanup = |dir: &Path| {
        let _ = fs::remove_dir_all(dir);
    };

    let sha_path = staged_dir.join("expected.sha256");
    let tar_path = staged_dir.join(asset_name);

    let sha_ok = Command::new("curl")
        .args([
            "-fsSL",
            "--max-time",
            "20",
            "-H",
            "User-Agent: DeepRust",
            "-o",
        ])
        .arg(&sha_path)
        .arg(sha_url)
        .status()
        .is_ok_and(|s| s.success());
    if !sha_ok {
        cleanup(&staged_dir);
        return Err(io::Error::other("failed to download SHA-256 checksum"));
    }
    let sha_txt = fs::read_to_string(&sha_path).inspect_err(|_| {
        cleanup(&staged_dir);
    })?;
    let Some(expected_hash) = parse_sha256_file(&sha_txt, asset_name) else {
        cleanup(&staged_dir);
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid SHA-256 checksum file",
        ));
    };

    let dl_ok = Command::new("curl")
        .args([
            "-fsSL",
            "--max-time",
            "120",
            "-H",
            "User-Agent: DeepRust",
            "-o",
        ])
        .arg(&tar_path)
        .arg(archive_url)
        .status()
        .is_ok_and(|s| s.success());
    if !dl_ok {
        cleanup(&staged_dir);
        return Err(io::Error::other("failed to download release archive"));
    }

    let size = fs::metadata(&tar_path).map(|m| m.len()).unwrap_or(0);
    if size == 0 || size > MAX_ARCHIVE_BYTES {
        cleanup(&staged_dir);
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "archive size out of bounds",
        ));
    }

    let actual_hash = sha256_file(&tar_path).inspect_err(|_| {
        cleanup(&staged_dir);
    })?;
    if actual_hash != expected_hash {
        cleanup(&staged_dir);
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "SHA-256 mismatch",
        ));
    }

    let tar_ok = Command::new("tar")
        .arg("-xzf")
        .arg(&tar_path)
        .arg("-C")
        .arg(&extract_dir)
        .args([
            "--no-same-owner",
            "--strip-components=1",
            "deeprust-linux-x86_64/deeprust-gui",
            "deeprust-linux-x86_64/deeprustd",
        ])
        .status()
        .is_ok_and(|s| s.success());
    let _ = fs::remove_file(&tar_path);
    let _ = fs::remove_file(&sha_path);
    if !tar_ok {
        cleanup(&staged_dir);
        return Err(io::Error::other("failed to extract release archive"));
    }

    let gui_bin = extract_dir.join("deeprust-gui");
    if let Err(e) = ensure_regular_file(&gui_bin) {
        cleanup(&staged_dir);
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("release archive did not contain valid deeprust-gui: {e}"),
        ));
    }
    let gui_sha256 = sha256_file(&gui_bin).inspect_err(|_| {
        cleanup(&staged_dir);
    })?;
    let daemon_candidate = extract_dir.join("deeprustd");
    let (daemon_bin, daemon_sha256) = if daemon_candidate.exists() {
        if let Err(e) = ensure_regular_file(&daemon_candidate) {
            cleanup(&staged_dir);
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("release archive contained invalid deeprustd: {e}"),
            ));
        }
        let h = sha256_file(&daemon_candidate).inspect_err(|_| {
            cleanup(&staged_dir);
        })?;
        (Some(daemon_candidate), Some(h))
    } else {
        (None, None)
    };

    Ok(StagedUpdate {
        version: version.to_string(),
        staged_dir,
        gui_bin,
        gui_sha256,
        daemon_bin,
        daemon_sha256,
        release_url,
    })
}

#[cfg(not(target_os = "windows"))]
fn atomic_replace_exec(src: &Path, dst: &Path) -> io::Result<()> {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    let dir = dst.parent().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "destination has no parent dir")
    })?;
    let file_name = dst
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("deeprust");
    let tmp = dir.join(format!(".{file_name}.update.{}", std::process::id()));
    let res = (|| -> io::Result<()> {
        fs::copy(src, &tmp)?;
        #[cfg(unix)]
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755))?;
        let f = fs::File::open(&tmp)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, dst)?;
        Ok(())
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

#[cfg(not(target_os = "windows"))]
fn apply_staged_update(
    staged: &StagedUpdate,
    relaunch: bool,
    start_minimized: bool,
) -> io::Result<()> {
    use std::process::{Command, Stdio};

    let current_exe = std::env::current_exe()?;
    let exe_dir = current_exe.parent().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "executable has no parent dir")
    })?;
    if !dir_is_writable(exe_dir) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "install directory is not writable",
        ));
    }

    ensure_regular_file(&staged.gui_bin)?;
    if !is_sha256_hex(&staged.gui_sha256)
        || sha256_file(&staged.gui_bin)? != staged.gui_sha256.to_ascii_lowercase()
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "staged GUI SHA-256 mismatch",
        ));
    }
    if let (Some(ref daemon_src), Some(ref exp)) = (&staged.daemon_bin, &staged.daemon_sha256) {
        ensure_regular_file(daemon_src)?;
        if !is_sha256_hex(exp) || sha256_file(daemon_src)? != exp.to_ascii_lowercase() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "staged daemon SHA-256 mismatch",
            ));
        }
    } else if staged.daemon_bin.is_some() != staged.daemon_sha256.is_some() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "missing staged daemon checksum",
        ));
    }

    atomic_replace_exec(&staged.gui_bin, &current_exe)?;
    if let Some(ref daemon_src) = staged.daemon_bin {
        let daemon_dst = exe_dir.join("deeprustd");
        if daemon_dst.is_file() {
            let _ = atomic_replace_exec(daemon_src, &daemon_dst);
        }
    }
    let _ = fs::remove_dir_all(&staged.staged_dir);

    if relaunch {
        let mut cmd = Command::new(&current_exe);
        cmd.arg("--wait-instance");
        if start_minimized {
            cmd.arg("--minimized");
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        cmd.spawn()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_parsing_and_comparison() {
        assert_eq!(parse_version("0.4.2"), Some((0, 4, 2)));
        assert_eq!(parse_version("v1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_version("V2.0"), Some((2, 0, 0)));
        assert_eq!(parse_version("v0.5.0-beta.1+build7"), Some((0, 5, 0)));
        assert_eq!(parse_version("invalid"), None);
        assert_eq!(parse_version("1.2.3.4"), None);

        assert!(is_newer_version("0.4.2", "v0.4.3"));
        assert!(is_newer_version("0.4.2", "0.5.0"));
        assert!(is_newer_version("0.4.2", "v1.0.0"));
        assert!(!is_newer_version("0.4.2", "v0.4.2"));
        assert!(!is_newer_version("0.4.2", "0.4.1"));
        assert!(!is_newer_version("0.4.2", "bad"));
    }

    #[test]
    fn url_validation_rejects_untrusted_or_malformed_urls() {
        assert!(validate_download_url(
            "https://github.com/Web-Zhaba/DeepRust/releases/download/v0.5.0/deeprust-windows-x86_64.zip"
        ));
        assert!(!validate_download_url(
            "https://evil.example/Web-Zhaba/DeepRust/releases/download/v0.5.0/a.zip"
        ));
        assert!(!validate_download_url(
            "https://github.com/Web-Zhaba/DeepRust/releases/download/v0.5.0/a.zip';rm"
        ));
        assert!(!validate_download_url(
            "https://github.com/Web-Zhaba/DeepRust/releases/download/../v0.5.0/a.zip"
        ));
        assert!(!validate_download_url(
            "https://github.com/Web-Zhaba/DeepRust/releases/download/v0.5.0/../a.zip"
        ));
        assert!(!validate_download_url(
            "https://github.com/Web-Zhaba/DeepRust/releases/download/v0.5.0/./a.zip"
        ));
        assert!(!validate_download_url(
            "https://github.com/Web-Zhaba/DeepRust/releases/download/v0.5.0/extra/a.zip"
        ));
        assert!(!validate_download_url(
            "https://github.com/Web-Zhaba/DeepRust/releases/download/v0.5.0"
        ));
        assert!(!validate_download_url(
            "https://github.com/Web-Zhaba/DeepRust/releases/download/v0.5.0/"
        ));
        assert!(!validate_download_url(
            "https://github.com/Web-Zhaba/DeepRust/releases/download/v0.5.0/a.zip?x=1"
        ));
        assert!(!validate_download_url(
            "https://github.com/Web-Zhaba/DeepRust/releases/download/v0.5.0/a.zip#frag"
        ));
        assert!(!validate_download_url(
            "https://github.com/Web-Zhaba/DeepRust/releases/download/v0.5.0/a@b.zip"
        ));
        assert!(!validate_download_url(
            "https://github.com/Web-Zhaba/DeepRust/releases/download/v0.5.0/%2e%2e"
        ));
        assert!(validate_release_page_url(
            "https://github.com/Web-Zhaba/DeepRust/releases/tag/v0.5.0"
        ));
        assert!(validate_release_page_url(GITHUB_RELEASES_URL));
        assert!(!validate_release_page_url("https://example.com/releases"));
        assert!(!validate_release_page_url(
            "https://github.com/Web-Zhaba/DeepRust/releases/tag/../other"
        ));
        assert!(!validate_release_page_url(
            "https://github.com/Web-Zhaba/DeepRust/releases/tag/v0.5.0?foo=bar"
        ));
        assert!(!validate_release_page_url(
            "https://github.com/Web-Zhaba/DeepRust/releases/tag/v0.5.0#top"
        ));
        assert!(!validate_release_page_url(
            "https://github.com/Web-Zhaba/DeepRust/releases/tag/v0.5.0@evil"
        ));
        assert!(!validate_release_page_url(
            "https://github.com/Web-Zhaba/DeepRust/releases/tag/%2e%2e"
        ));
        assert!(!validate_release_page_url(
            "https://github.com/Web-Zhaba/DeepRust/releases/tag/v0.5.0\\evil"
        ));
        assert!(!validate_release_page_url(
            "https://github.com/Web-Zhaba/DeepRust/releases/tag/v0.5.0 \"x\""
        ));
    }

    #[test]
    fn sha256_matches_nist_vectors() {
        assert_eq!(
            sha256_bytes(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_bytes(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_bytes(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn json_parser_rejects_malformed_numbers_and_trailing_garbage() {
        assert_eq!(
            JsonParser::new("0").parse_val(0).and_then(|v| v.as_u64()),
            Some(0)
        );
        assert_eq!(
            JsonParser::new("42").parse_val(0).and_then(|v| v.as_u64()),
            Some(42)
        );
        assert_eq!(
            JsonParser::new("-5").parse_val(0).and_then(|v| v.as_u64()),
            None
        );
        assert_eq!(
            JsonParser::new("1.5").parse_val(0).and_then(|v| v.as_u64()),
            None
        );
        assert_eq!(
            JsonParser::new("1e3").parse_val(0).and_then(|v| v.as_u64()),
            None
        );

        for bad in ["---", "-", "01", "-01", "1.", "1e", "1e+", "1e-", "+1"] {
            assert!(
                JsonParser::new(bad).parse_val(0).is_none(),
                "expected {bad:?} to be rejected"
            );
        }
        assert!(parse_release_json(r#"{"tag_name":"v1.0.0","assets":[{"name":"a","browser_download_url":"https://github.com/Web-Zhaba/DeepRust/releases/download/v1.0.0/a","size":1.2.3}]}"#).is_none());
        assert!(parse_release_json(r#"{"tag_name":"v1.0.0"} trailing"#).is_none());
        assert!(parse_release_json("{\"tag_name\":\"v1.0.0\"}   \r\n").is_some());
    }

    #[test]
    fn parse_sha256_matches_asset_and_validates_hex() {
        let hash = "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90";
        let content = format!(
            "{}  dist/deeprust-windows-x86_64.zip\n",
            hash.to_ascii_uppercase()
        );
        assert_eq!(
            parse_sha256_file(&content, "deeprust-windows-x86_64.zip"),
            Some(hash.to_string())
        );
        assert_eq!(
            parse_sha256_file(&content, "deeprust-linux-x86_64.tar.gz"),
            None
        );
        assert_eq!(
            parse_sha256_file(
                "notahash  deeprust-windows-x86_64.zip\n",
                "deeprust-windows-x86_64.zip"
            ),
            None
        );
    }

    #[test]
    fn parse_github_release_json_handles_escaped_body_and_assets() {
        let sample = r#"{
            "tag_name": "v0.5.0",
            "html_url": "https://github.com/Web-Zhaba/DeepRust/releases/tag/v0.5.0",
            "draft": false,
            "prerelease": false,
            "body": "Line 1 \"quoted\" [bracket] {brace} \u0041\nLine 2",
            "assets": [
                {
                    "name": "deeprust-windows-x86_64.zip",
                    "size": 1234567,
                    "browser_download_url": "https://github.com/Web-Zhaba/DeepRust/releases/download/v0.5.0/deeprust-windows-x86_64.zip",
                    "uploader": {"login": "github-actions[bot]"}
                },
                {
                    "name": "deeprust-windows-x86_64.zip.sha256",
                    "size": 96,
                    "browser_download_url": "https://github.com/Web-Zhaba/DeepRust/releases/download/v0.5.0/deeprust-windows-x86_64.zip.sha256"
                }
            ]
        }"#;
        let rel = parse_release_json(sample).expect("parse release JSON");
        assert_eq!(rel.tag_name, "v0.5.0");
        assert!(!rel.draft);
        assert!(!rel.prerelease);
        assert_eq!(rel.assets.len(), 2);
        assert_eq!(rel.assets[0].name, "deeprust-windows-x86_64.zip");
        assert_eq!(rel.assets[0].size, 1_234_567);
        assert_eq!(rel.assets[1].name, "deeprust-windows-x86_64.zip.sha256");
    }

    #[test]
    fn dev_build_path_detection() {
        assert!(is_dev_build_path(Path::new(
            r"F:\DeepRust\target\debug\deeprust-gui.exe"
        )));
        assert!(is_dev_build_path(Path::new(
            "/home/user/DeepRust/target/debug/deeprust-gui"
        )));
        assert!(!is_dev_build_path(Path::new(
            r"C:\Program Files\DeepRust\deeprust-gui.exe"
        )));
    }
}
