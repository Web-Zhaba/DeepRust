//! Lightweight native system telemetry collectors.
//!
//! - **Linux**: pre-opened file handles / cached paths for `/proc/stat`, `/proc/meminfo`,
//!   `/sys/class/hwmon/*` (CPU temp, motherboard/cooler fans, AMD/Intel GPU temp & power),
//!   `/sys/class/powercap/intel-rapl:0/energy_uj` (CPU package watts),
//!   `/sys/devices/system/cpu/cpu*/cpufreq/scaling_cur_freq`, and `/sys/class/drm/card*/device/*`.
//!   Optional lazy `nvidia-smi` fallback runs only if an NVIDIA GPU is detected via PCI vendor
//!   ID `0x10de` and `nvidia-smi` exists in `PATH`.
//! - **Windows**: direct Win32 `GetSystemTimes`, `GlobalMemoryStatusEx`, and
//!   `CallNtPowerInformation` (no WMI, no PowerShell spawns).

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
use std::time::Instant;

/// Single fan RPM reading from hardware monitoring (`hwmon` on Linux).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FanReading {
    /// Stable identifier (e.g. `nct6799/fan1`).
    pub id: String,
    /// Human-friendly label (e.g. `nct6799 CPU Fan` or `nct6799/fan1`).
    pub label: String,
    pub rpm: u32,
}

/// Complete telemetry snapshot used by both the HID protocol encoder and the GUI.
#[derive(Debug, Clone, Default)]
pub struct TelemetrySnapshot {
    pub cpu_temp_c: f32,
    pub cpu_usage_pct: f32,
    pub cpu_power_w: f32,
    pub cpu_clock_mhz: f32,
    pub gpu_temp_c: f32,
    pub gpu_usage_pct: f32,
    pub gpu_power_w: f32,
    pub gpu_clock_mhz: f32,
    pub psu_power_w: f32,
    pub psu_temp_c: f32,
    pub psu_usage_pct: f32,
    pub psu_fan_rpm: u32,
    pub psu_source: &'static str,
    pub ram_usage_pct: f32,
    pub ram_used_mb: u64,
    pub ram_total_mb: u64,
    pub fans: Vec<FanReading>,
    pub source_note: &'static str,
}

impl TelemetrySnapshot {
    /// Select RPM for the requested fan sensor id, or fall back to the first non-zero fan.
    pub fn fan_rpm(&self, preferred_id: &str) -> u16 {
        if !preferred_id.is_empty() {
            if let Some(f) = self
                .fans
                .iter()
                .find(|f| f.id == preferred_id || f.label == preferred_id)
            {
                return f.rpm.min(u16::MAX as u32) as u16;
            }
        }
        self.fans
            .iter()
            .find(|f| f.rpm > 0)
            .map(|f| f.rpm.min(u16::MAX as u32) as u16)
            .unwrap_or(0)
    }

    /// Populate `psu_usage_pct` from `psu_power_w` when the user configured a rated PSU wattage.
    pub fn apply_psu_rating(&mut self, rated_w: u16) {
        if self.psu_power_w <= 0.0 && (self.cpu_power_w > 0.0 || self.gpu_power_w > 0.0) {
            self.psu_power_w = (self.cpu_power_w + self.gpu_power_w).max(0.0);
        }
        if rated_w > 0 && self.psu_power_w > 0.0 {
            self.psu_usage_pct = ((self.psu_power_w / rated_w as f32) * 100.0).clamp(0.0, 100.0);
        }
    }

    /// Generate a realistic animated snapshot for `--demo` mode (testing without sensors).
    pub fn demo(tick: u64) -> Self {
        let phase = (tick as f32) * 0.15;
        let s = phase.sin();
        let c = phase.cos();
        Self {
            cpu_temp_c: (52.0 + 8.0 * s).round(),
            cpu_usage_pct: (34.0 + 18.0 * c.abs()).round(),
            cpu_power_w: (68.0 + 22.0 * s.abs()).round(),
            cpu_clock_mhz: (4650.0 + 350.0 * s).round(),
            gpu_temp_c: (48.0 + 10.0 * c).round(),
            gpu_usage_pct: (58.0 + 24.0 * s.abs()).round(),
            gpu_power_w: (145.0 + 55.0 * c.abs()).round(),
            gpu_clock_mhz: (2420.0 + 180.0 * c).round(),
            psu_power_w: (245.0 + 75.0 * s.abs()).round(),
            psu_temp_c: (38.0 + 4.0 * c).round(),
            psu_usage_pct: (36.0 + 12.0 * s.abs()).round(),
            psu_fan_rpm: (720.0 + 180.0 * s.abs()) as u32,
            psu_source: "demo",
            ram_usage_pct: (46.0 + 6.0 * s).round(),
            ram_used_mb: 14_800,
            ram_total_mb: 32_768,
            fans: vec![
                FanReading {
                    id: "demo/cpu_fan".to_string(),
                    label: "CPU Fan".to_string(),
                    rpm: (1280.0 + 220.0 * s.abs()) as u32,
                },
                FanReading {
                    id: "demo/case_fan".to_string(),
                    label: "Case Fan".to_string(),
                    rpm: (960.0 + 120.0 * c.abs()) as u32,
                },
            ],
            source_note: "demo",
        }
    }
}

/// Cross-platform lightweight telemetry collector.
pub struct TelemetryCollector {
    demo: bool,
    tick: u64,
    #[cfg(target_os = "linux")]
    inner: linux::LinuxCollector,
    #[cfg(target_os = "windows")]
    inner: windows::WindowsCollector,
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    _last: Instant,
}

impl TelemetryCollector {
    pub fn new(demo: bool) -> Self {
        Self {
            demo,
            tick: 0,
            #[cfg(target_os = "linux")]
            inner: linux::LinuxCollector::new(),
            #[cfg(target_os = "windows")]
            inner: windows::WindowsCollector::new(),
            #[cfg(not(any(target_os = "linux", target_os = "windows")))]
            _last: Instant::now(),
        }
    }

    pub fn sample(&mut self) -> TelemetrySnapshot {
        let t = self.tick;
        self.tick = self.tick.wrapping_add(1);
        if self.demo {
            return TelemetrySnapshot::demo(t);
        }
        #[cfg(target_os = "linux")]
        {
            self.inner.sample()
        }
        #[cfg(target_os = "windows")]
        {
            self.inner.sample()
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        {
            TelemetrySnapshot {
                source_note: "unsupported-os",
                ..Default::default()
            }
        }
    }

    pub fn discovered_fans(&self) -> Vec<(String, String)> {
        if self.demo {
            return vec![
                ("demo/cpu_fan".to_string(), "CPU Fan".to_string()),
                ("demo/case_fan".to_string(), "Case Fan".to_string()),
            ];
        }
        #[cfg(target_os = "linux")]
        {
            self.inner.fan_descriptors()
        }
        #[cfg(not(target_os = "linux"))]
        {
            Vec::new()
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{FanReading, TelemetrySnapshot};
    use std::fs::{self, File};
    use std::io::{Read, Seek, SeekFrom};
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::Instant;

    struct FanSource {
        id: String,
        label: String,
        path: PathBuf,
    }

    pub struct LinuxCollector {
        proc_stat: Option<File>,
        proc_meminfo: Option<File>,
        prev_total: u64,
        prev_idle: u64,
        cpu_temp_path: Option<PathBuf>,
        cpu_freq_paths: Vec<PathBuf>,
        rapl_energy_path: Option<PathBuf>,
        prev_energy_uj: u64,
        prev_energy_time: Option<Instant>,
        gpu_temp_path: Option<PathBuf>,
        gpu_busy_path: Option<PathBuf>,
        gpu_power_path: Option<PathBuf>,
        gpu_freq_path: Option<PathBuf>,
        gpu_sclk_path: Option<PathBuf>,
        psu_power_path: Option<PathBuf>,
        psu_temp_path: Option<PathBuf>,
        psu_fan_path: Option<PathBuf>,
        has_nvidia: bool,
        fans: Vec<FanSource>,
        buf: [u8; 4096],
    }

    impl LinuxCollector {
        pub fn new() -> Self {
            let proc_stat = File::open("/proc/stat").ok();
            let proc_meminfo = File::open("/proc/meminfo").ok();

            let mut cpu_temp_path = None;
            let mut cpu_temp_prio = 0u8;
            let mut gpu_temp_path = None;
            let mut gpu_power_path = None;
            let mut gpu_freq_path = None;
            let mut psu_power_path = None;
            let mut psu_temp_path = None;
            let mut psu_fan_path = None;
            let mut fans = Vec::new();

            if let Ok(entries) = fs::read_dir("/sys/class/hwmon") {
                for entry in entries.flatten() {
                    let dir = entry.path();
                    let name = read_trimmed(&dir.join("name")).unwrap_or_default();
                    let name_lc = name.to_ascii_lowercase();

                    // CPU temperature priority: k10temp/zenpower Tctl/Tdie > coretemp Package > acpitz
                    let temp_prio = if name_lc.contains("k10temp") || name_lc.contains("zenpower") {
                        3
                    } else if name_lc.contains("coretemp") || name_lc.contains("cpu") {
                        2
                    } else if name_lc.contains("acpitz") || name_lc.contains("nct") {
                        1
                    } else {
                        0
                    };
                    if temp_prio > cpu_temp_prio {
                        if let Some(p) = find_best_temp_input(&dir, &name_lc) {
                            cpu_temp_path = Some(p);
                            cpu_temp_prio = temp_prio;
                        }
                    }

                    // GPU hwmon (amdgpu / i915 / xe / nouveau)
                    if gpu_temp_path.is_none()
                        && (name_lc.contains("amdgpu")
                            || name_lc.contains("nouveau")
                            || name_lc.contains("i915")
                            || name_lc.contains("xe"))
                    {
                        let t1 = dir.join("temp1_input");
                        if t1.exists() {
                            gpu_temp_path = Some(t1);
                        }
                        let p_avg = dir.join("power1_average");
                        let p_inp = dir.join("power1_input");
                        if p_avg.exists() {
                            gpu_power_path = Some(p_avg);
                        } else if p_inp.exists() {
                            gpu_power_path = Some(p_inp);
                        }
                        let f1 = dir.join("freq1_input");
                        if f1.exists() {
                            gpu_freq_path = Some(f1);
                        }
                    }

                    // Optional digital PSU hwmon (e.g. corsairpsu, gigabyte/nzxt/dr_power PSU drivers)
                    if psu_power_path.is_none()
                        && (name_lc.contains("corsairpsu")
                            || name_lc.contains("corsair-psu")
                            || name_lc.contains("psu")
                            || name_lc.contains("dr_power")
                            || name_lc.contains("power_supply"))
                    {
                        let p1 = dir.join("power1_input");
                        let p_avg = dir.join("power1_average");
                        if p1.exists() {
                            psu_power_path = Some(p1);
                        } else if p_avg.exists() {
                            psu_power_path = Some(p_avg);
                        }
                        let pt = dir.join("temp1_input");
                        if pt.exists() {
                            psu_temp_path = Some(pt);
                        }
                        let pf = dir.join("fan1_input");
                        if pf.exists() {
                            psu_fan_path = Some(pf);
                        }
                    }

                    // Collect all fan*_input channels
                    if let Ok(files) = fs::read_dir(&dir) {
                        let mut fan_paths: Vec<(u32, PathBuf)> = Vec::new();
                        for f in files.flatten() {
                            let fname = f.file_name();
                            let s = fname.to_string_lossy();
                            let Some(rest) = s.strip_prefix("fan") else {
                                continue;
                            };
                            let Some(num_s) = rest.strip_suffix("_input") else {
                                continue;
                            };
                            if let Ok(idx) = num_s.parse::<u32>() {
                                fan_paths.push((idx, f.path()));
                            }
                        }
                        fan_paths.sort_by_key(|(idx, _)| *idx);
                        for (idx, path) in fan_paths {
                            let label_file = dir.join(format!("fan{idx}_label"));
                            let id = format!("{name}/fan{idx}");
                            let label = read_trimmed(&label_file)
                                .filter(|l| !l.is_empty())
                                .map(|l| format!("{name} {l}"))
                                .unwrap_or_else(|| id.clone());
                            fans.push(FanSource { id, label, path });
                        }
                    }
                }
            }

            // CPU frequency sysfs paths
            let mut cpu_freq_paths = Vec::new();
            if let Ok(cpus) = fs::read_dir("/sys/devices/system/cpu") {
                for entry in cpus.flatten() {
                    let fname = entry.file_name();
                    let s = fname.to_string_lossy();
                    if let Some(rest) = s.strip_prefix("cpu") {
                        if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) {
                            let p = entry.path().join("cpufreq/scaling_cur_freq");
                            if p.exists() {
                                cpu_freq_paths.push(p);
                            }
                        }
                    }
                }
            }

            // Intel/AMD RAPL energy counter (CPU package power)
            let rapl_candidates = [
                "/sys/class/powercap/intel-rapl:0/energy_uj",
                "/sys/class/powercap/intel-rapl/intel-rapl:0/energy_uj",
            ];
            let rapl_energy_path = rapl_candidates
                .iter()
                .map(PathBuf::from)
                .find(|p| File::open(p).is_ok());

            // DRM GPU busy% / sclk / NVIDIA detection
            let mut gpu_busy_path = None;
            let mut gpu_sclk_path = None;
            let mut has_nvidia = false;
            if let Ok(cards) = fs::read_dir("/sys/class/drm") {
                for entry in cards.flatten() {
                    let fname = entry.file_name();
                    let s = fname.to_string_lossy();
                    if !s.starts_with("card") || s.contains('-') {
                        continue;
                    }
                    let dev = entry.path().join("device");
                    let vendor = read_trimmed(&dev.join("vendor")).unwrap_or_default();
                    if vendor.eq_ignore_ascii_case("0x10de") {
                        has_nvidia = true;
                    }
                    if gpu_busy_path.is_none() {
                        let b = dev.join("gpu_busy_percent");
                        if b.exists() {
                            gpu_busy_path = Some(b);
                        }
                    }
                    if gpu_sclk_path.is_none() {
                        let sclk = dev.join("pp_dpm_sclk");
                        if sclk.exists() {
                            gpu_sclk_path = Some(sclk);
                        }
                    }
                }
            }

            let mut c = Self {
                proc_stat,
                proc_meminfo,
                prev_total: 0,
                prev_idle: 0,
                cpu_temp_path,
                cpu_freq_paths,
                rapl_energy_path,
                prev_energy_uj: 0,
                prev_energy_time: None,
                gpu_temp_path,
                gpu_busy_path,
                gpu_power_path,
                gpu_freq_path,
                gpu_sclk_path,
                psu_power_path,
                psu_temp_path,
                psu_fan_path,
                has_nvidia,
                fans,
                buf: [0u8; 4096],
            };
            // Prime CPU & RAPL baselines so the first displayed tick is meaningful.
            let _ = c.read_cpu_usage();
            let _ = c.read_cpu_power();
            c
        }

        pub fn fan_descriptors(&self) -> Vec<(String, String)> {
            self.fans
                .iter()
                .map(|f| (f.id.clone(), f.label.clone()))
                .collect()
        }

        pub fn sample(&mut self) -> TelemetrySnapshot {
            let cpu_usage_pct = self.read_cpu_usage();
            let (ram_usage_pct, ram_used_mb, ram_total_mb) = self.read_meminfo();
            let cpu_temp_c = self
                .cpu_temp_path
                .as_deref()
                .and_then(read_u64_simple)
                .map(|milli| (milli as f32) / 1000.0)
                .unwrap_or(0.0);
            let cpu_power_w = self.read_cpu_power();
            let cpu_clock_mhz = self.read_cpu_clock_mhz();

            let mut gpu_temp_c = self
                .gpu_temp_path
                .as_deref()
                .and_then(read_u64_simple)
                .map(|milli| (milli as f32) / 1000.0)
                .unwrap_or(0.0);
            let mut gpu_usage_pct = self
                .gpu_busy_path
                .as_deref()
                .and_then(read_u64_simple)
                .map(|v| (v as f32).clamp(0.0, 100.0))
                .unwrap_or(0.0);
            let mut gpu_power_w = self
                .gpu_power_path
                .as_deref()
                .and_then(read_u64_simple)
                .map(|uw| (uw as f32) / 1_000_000.0)
                .unwrap_or(0.0);
            let mut gpu_clock_mhz = self
                .gpu_freq_path
                .as_deref()
                .and_then(read_u64_simple)
                .map(|hz| (hz as f32) / 1_000_000.0)
                .or_else(|| self.gpu_sclk_path.as_deref().and_then(parse_active_sclk_mhz))
                .unwrap_or(0.0);

            if self.has_nvidia && gpu_temp_c == 0.0 {
                if let Some((t, u, p, clk)) = query_nvidia_smi() {
                    gpu_temp_c = t;
                    gpu_usage_pct = u;
                    gpu_power_w = p;
                    gpu_clock_mhz = clk;
                }
            }

            let mut fans = Vec::with_capacity(self.fans.len());
            for f in &self.fans {
                let rpm = read_u64_simple(&f.path).unwrap_or(0) as u32;
                fans.push(FanReading {
                    id: f.id.clone(),
                    label: f.label.clone(),
                    rpm,
                });
            }

            let (psu_power_w, psu_source) = match self
                .psu_power_path
                .as_deref()
                .and_then(read_u64_simple)
            {
                Some(uw) if uw > 0 => ((uw as f32) / 1_000_000.0, "hwmon-psu"),
                _ => ((cpu_power_w + gpu_power_w).max(0.0), "est(cpu+gpu)"),
            };
            let psu_temp_c = self
                .psu_temp_path
                .as_deref()
                .and_then(read_u64_simple)
                .map(|milli| (milli as f32) / 1000.0)
                .unwrap_or(0.0);
            let psu_fan_rpm = self
                .psu_fan_path
                .as_deref()
                .and_then(read_u64_simple)
                .unwrap_or(0) as u32;

            TelemetrySnapshot {
                cpu_temp_c,
                cpu_usage_pct,
                cpu_power_w,
                cpu_clock_mhz,
                gpu_temp_c,
                gpu_usage_pct,
                gpu_power_w,
                gpu_clock_mhz,
                psu_power_w,
                psu_temp_c,
                psu_usage_pct: 0.0,
                psu_fan_rpm,
                psu_source,
                ram_usage_pct,
                ram_used_mb,
                ram_total_mb,
                fans,
                source_note: "linux-sysfs",
            }
        }

        fn read_cpu_usage(&mut self) -> f32 {
            let Some(ref mut file) = self.proc_stat else {
                return 0.0;
            };
            if file.seek(SeekFrom::Start(0)).is_err() {
                return 0.0;
            }
            let Ok(n) = file.read(&mut self.buf) else {
                return 0.0;
            };
            let Ok(text) = std::str::from_utf8(&self.buf[..n]) else {
                return 0.0;
            };
            let Some(line) = text.lines().next() else {
                return 0.0;
            };
            let mut it = line.split_whitespace();
            if it.next() != Some("cpu") {
                return 0.0;
            }
            let mut total = 0u64;
            let mut idle = 0u64;
            for (i, tok) in it.enumerate() {
                let v = tok.parse::<u64>().unwrap_or(0);
                total = total.saturating_add(v);
                if i == 3 || i == 4 {
                    idle = idle.saturating_add(v);
                }
            }
            let dt = total.saturating_sub(self.prev_total);
            let di = idle.saturating_sub(self.prev_idle);
            self.prev_total = total;
            self.prev_idle = idle;
            if dt == 0 {
                return 0.0;
            }
            (((dt.saturating_sub(di)) as f32) / (dt as f32) * 100.0).clamp(0.0, 100.0)
        }

        fn read_meminfo(&mut self) -> (f32, u64, u64) {
            let Some(ref mut file) = self.proc_meminfo else {
                return (0.0, 0, 0);
            };
            if file.seek(SeekFrom::Start(0)).is_err() {
                return (0.0, 0, 0);
            }
            let Ok(n) = file.read(&mut self.buf) else {
                return (0.0, 0, 0);
            };
            let Ok(text) = std::str::from_utf8(&self.buf[..n]) else {
                return (0.0, 0, 0);
            };
            let mut total_kb = 0u64;
            let mut avail_kb = 0u64;
            for line in text.lines() {
                if let Some(rest) = line.strip_prefix("MemTotal:") {
                    total_kb = rest
                        .split_whitespace()
                        .next()
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(0);
                } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
                    avail_kb = rest
                        .split_whitespace()
                        .next()
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(0);
                }
                if total_kb > 0 && avail_kb > 0 {
                    break;
                }
            }
            if total_kb == 0 {
                return (0.0, 0, 0);
            }
            let used_kb = total_kb.saturating_sub(avail_kb);
            let pct = ((used_kb as f32) / (total_kb as f32) * 100.0).clamp(0.0, 100.0);
            (pct, used_kb / 1024, total_kb / 1024)
        }

        fn read_cpu_power(&mut self) -> f32 {
            let Some(ref path) = self.rapl_energy_path else {
                return 0.0;
            };
            let Some(energy_uj) = read_u64_simple(path) else {
                return 0.0;
            };
            let now = Instant::now();
            let watts = if let Some(prev_t) = self.prev_energy_time {
                let dt = now.duration_since(prev_t).as_secs_f32();
                if dt > 0.05 && energy_uj >= self.prev_energy_uj {
                    ((energy_uj - self.prev_energy_uj) as f32) / 1_000_000.0 / dt
                } else {
                    0.0
                }
            } else {
                0.0
            };
            self.prev_energy_uj = energy_uj;
            self.prev_energy_time = Some(now);
            watts
        }

        fn read_cpu_clock_mhz(&mut self) -> f32 {
            if self.cpu_freq_paths.is_empty() {
                return 0.0;
            }
            let mut max_khz = 0u64;
            for p in &self.cpu_freq_paths {
                if let Some(khz) = read_u64_simple(p) {
                    if khz > max_khz {
                        max_khz = khz;
                    }
                }
            }
            (max_khz as f32) / 1000.0
        }
    }

    fn read_trimmed(path: &Path) -> Option<String> {
        fs::read_to_string(path).ok().map(|s| s.trim().to_string())
    }

    fn read_u64_simple(path: &Path) -> Option<u64> {
        let mut f = File::open(path).ok()?;
        let mut buf = [0u8; 64];
        let n = f.read(&mut buf).ok()?;
        std::str::from_utf8(&buf[..n]).ok()?.trim().parse().ok()
    }

    fn find_best_temp_input(dir: &Path, name_lc: &str) -> Option<PathBuf> {
        let mut fallback = None;
        let entries = fs::read_dir(dir).ok()?;
        for e in entries.flatten() {
            let fname = e.file_name();
            let s = fname.to_string_lossy();
            if !s.starts_with("temp") || !s.ends_with("_input") {
                continue;
            }
            let idx = &s[4..s.len() - 6];
            let label = read_trimmed(&dir.join(format!("temp{idx}_label")))
                .unwrap_or_default()
                .to_ascii_lowercase();
            if ((name_lc.contains("k10temp") || name_lc.contains("zenpower"))
                && (label.contains("tctl") || label.contains("tdie")))
                || (name_lc.contains("coretemp") && label.contains("package"))
            {
                return Some(e.path());
            }
            if fallback.is_none() {
                fallback = Some(e.path());
            }
        }
        fallback
    }

    fn parse_active_sclk_mhz(path: &Path) -> Option<f32> {
        let txt = fs::read_to_string(path).ok()?;
        for line in txt.lines() {
            if line.contains('*') {
                for tok in line.split_whitespace() {
                    if let Some(mhz) = tok.strip_suffix("Mhz").or_else(|| tok.strip_suffix("MHz")) {
                        return mhz.parse::<f32>().ok();
                    }
                }
            }
        }
        None
    }

    fn query_nvidia_smi() -> Option<(f32, f32, f32, f32)> {
        let out = Command::new("nvidia-smi")
            .args([
                "--query-gpu=temperature.gpu,utilization.gpu,power.draw,clocks.gr",
                "--format=csv,noheader,nounits",
            ])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let line = std::str::from_utf8(&out.stdout).ok()?.lines().next()?;
        let mut parts = line.split(',').map(|s| s.trim().parse::<f32>().unwrap_or(0.0));
        Some((
            parts.next()?,
            parts.next()?,
            parts.next()?,
            parts.next()?,
        ))
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use super::TelemetrySnapshot;
    use std::ffi::c_void;

    #[repr(C)]
    #[derive(Default, Copy, Clone)]
    struct FileTime {
        low: u32,
        high: u32,
    }

    impl FileTime {
        fn to_u64(self) -> u64 {
            ((self.high as u64) << 32) | (self.low as u64)
        }
    }

    #[repr(C)]
    struct MemoryStatusEx {
        dw_length: u32,
        dw_memory_load: u32,
        ull_total_phys: u64,
        ull_avail_phys: u64,
        ull_total_page_file: u64,
        ull_avail_page_file: u64,
        ull_total_virtual: u64,
        ull_avail_virtual: u64,
        ull_avail_extended_virtual: u64,
    }

    #[repr(C)]
    #[derive(Default, Copy, Clone)]
    struct ProcessorPowerInformation {
        number: u32,
        max_mhz: u32,
        current_mhz: u32,
        mhz_limit: u32,
        max_idle_state: u32,
        current_idle_state: u32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetSystemTimes(
            idle: *mut FileTime,
            kernel: *mut FileTime,
            user: *mut FileTime,
        ) -> i32;
        fn GlobalMemoryStatusEx(buf: *mut MemoryStatusEx) -> i32;
    }

    #[link(name = "powrprof")]
    extern "system" {
        fn CallNtPowerInformation(
            information_level: u32,
            input_buffer: *const c_void,
            input_buffer_length: u32,
            output_buffer: *mut c_void,
            output_buffer_length: u32,
        ) -> i32;
    }

    pub struct WindowsCollector {
        prev_idle: u64,
        prev_total: u64,
        ppi_buf: Vec<ProcessorPowerInformation>,
    }

    impl WindowsCollector {
        pub fn new() -> Self {
            let ncpu = std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1);
            let mut c = Self {
                prev_idle: 0,
                prev_total: 0,
                ppi_buf: vec![ProcessorPowerInformation::default(); ncpu],
            };
            let _ = c.read_cpu_usage();
            c
        }

        pub fn sample(&mut self) -> TelemetrySnapshot {
            let cpu_usage_pct = self.read_cpu_usage();
            let (ram_usage_pct, ram_used_mb, ram_total_mb) = read_memory();
            let cpu_clock_mhz = self.read_cpu_mhz();
            TelemetrySnapshot {
                cpu_usage_pct,
                cpu_clock_mhz,
                psu_power_w: 0.0,
                psu_source: "est(cpu+gpu)",
                ram_usage_pct,
                ram_used_mb,
                ram_total_mb,
                source_note: "win32-basic",
                ..Default::default()
            }
        }

        fn read_cpu_usage(&mut self) -> f32 {
            let (mut idle, mut kernel, mut user) =
                (FileTime::default(), FileTime::default(), FileTime::default());
            let ok = unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) };
            if ok == 0 {
                return 0.0;
            }
            let idle_v = idle.to_u64();
            let total_v = kernel.to_u64().saturating_add(user.to_u64());
            let dt = total_v.saturating_sub(self.prev_total);
            let di = idle_v.saturating_sub(self.prev_idle);
            self.prev_idle = idle_v;
            self.prev_total = total_v;
            if dt == 0 {
                return 0.0;
            }
            (((dt.saturating_sub(di)) as f32) / (dt as f32) * 100.0).clamp(0.0, 100.0)
        }

        fn read_cpu_mhz(&mut self) -> f32 {
            const PROCESSOR_INFORMATION: u32 = 11;
            let bytes = (self.ppi_buf.len()
                * std::mem::size_of::<ProcessorPowerInformation>()) as u32;
            let status = unsafe {
                CallNtPowerInformation(
                    PROCESSOR_INFORMATION,
                    std::ptr::null(),
                    0,
                    self.ppi_buf.as_mut_ptr() as *mut c_void,
                    bytes,
                )
            };
            if status != 0 {
                return 0.0;
            }
            self.ppi_buf
                .iter()
                .map(|p| p.current_mhz)
                .max()
                .unwrap_or(0) as f32
        }
    }

    fn read_memory() -> (f32, u64, u64) {
        let mut st = MemoryStatusEx {
            dw_length: std::mem::size_of::<MemoryStatusEx>() as u32,
            dw_memory_load: 0,
            ull_total_phys: 0,
            ull_avail_phys: 0,
            ull_total_page_file: 0,
            ull_avail_page_file: 0,
            ull_total_virtual: 0,
            ull_avail_virtual: 0,
            ull_avail_extended_virtual: 0,
        };
        let ok = unsafe { GlobalMemoryStatusEx(&mut st) };
        if ok == 0 || st.ull_total_phys == 0 {
            return (0.0, 0, 0);
        }
        let used = st.ull_total_phys.saturating_sub(st.ull_avail_phys);
        let pct = ((used as f32) / (st.ull_total_phys as f32) * 100.0).clamp(0.0, 100.0);
        (pct, used / (1024 * 1024), st.ull_total_phys / (1024 * 1024))
    }
}
