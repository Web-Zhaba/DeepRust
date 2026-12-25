//! Lightweight native system telemetry collectors.
//!
//! - **Linux**: pre-opened file handles / cached paths for `/proc/stat`, `/proc/meminfo`,
//!   `/sys/class/hwmon/*` (CPU temp, motherboard/cooler fans, AMD/Intel GPU temp & power),
//!   `/sys/class/powercap/intel-rapl:0/energy_uj` (CPU package watts),
//!   `/sys/devices/system/cpu/cpu*/cpufreq/scaling_cur_freq`, and `/sys/class/drm/card*/device/*`.
//!   Optional lazy `nvidia-smi` fallback runs only if an NVIDIA GPU is detected via PCI vendor
//!   ID `0x10de` and `nvidia-smi` exists in `PATH`.
//! - **Windows** (`telemetry_win.rs`): Win32 `GetSystemTimes`, `GlobalMemoryStatusEx`,
//!   `CallNtPowerInformation`, PDH English counters (`PdhAddEnglishCounterW` for live boost
//!   CPU MHz and fallback GPU 3D usage), runtime `amdadlx64.dll` (AMD ADLX) / `nvml.dll`
//!   (NVIDIA NVML), optional `PawnIOLib.dll` + user-installed CPU module, and optional
//!   `Global\HWiNFO_SENS_SM2` shared memory.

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

/// Single GPU reading (supports multi-GPU systems such as discrete + integrated GPUs).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GpuReading {
    pub name: String,
    pub temp_c: f32,
    pub usage_pct: f32,
    pub power_w: f32,
    pub clock_mhz: f32,
    pub vram_used_mb: u64,
    pub vram_total_mb: u64,
    pub fan_rpm: u32,
    pub discrete: bool,
}

/// Logical disk / mount capacity reading.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DiskReading {
    pub label: String,
    pub mount: String,
    pub used_gb: f32,
    pub total_gb: f32,
    pub usage_pct: f32,
}

/// Complete telemetry snapshot used by both the HID protocol encoder and the GUI.
#[derive(Debug, Clone, Default)]
pub struct TelemetrySnapshot {
    pub cpu_name: String,
    pub cpu_temp_c: f32,
    pub cpu_usage_pct: f32,
    pub cpu_power_w: f32,
    pub cpu_clock_mhz: f32,
    pub gpu_temp_c: f32,
    pub gpu_usage_pct: f32,
    pub gpu_power_w: f32,
    pub gpu_clock_mhz: f32,
    pub gpu_vram_used_mb: u64,
    pub gpu_vram_total_mb: u64,
    pub gpus: Vec<GpuReading>,
    pub psu_power_w: f32,
    pub psu_temp_c: f32,
    pub psu_usage_pct: f32,
    pub psu_fan_rpm: u32,
    pub psu_source: &'static str,
    pub ram_usage_pct: f32,
    pub ram_used_mb: u64,
    pub ram_total_mb: u64,
    pub ram_speed_mhz: u32,
    pub disks: Vec<DiskReading>,
    pub disk_read_mb_s: f32,
    pub disk_write_mb_s: f32,
    pub net_up_kb_s: f32,
    pub net_down_kb_s: f32,
    pub fans: Vec<FanReading>,
    pub source_note: &'static str,
    /// True on Windows when PawnIO + module are installed, but Administrator rights are required.
    pub needs_admin: bool,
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
            let sum = self.cpu_power_w + self.gpu_power_w;
            if sum.is_finite() {
                self.psu_power_w = sum.max(0.0);
            }
        }
        if rated_w > 0 && self.psu_power_w.is_finite() && self.psu_power_w > 0.0 {
            self.psu_usage_pct = ((self.psu_power_w / rated_w as f32) * 100.0).clamp(0.0, 100.0);
        } else {
            self.psu_usage_pct = 0.0;
        }
    }

    /// Generate a realistic animated snapshot for `--demo` mode (testing without sensors).
    pub fn demo(tick: u64) -> Self {
        let phase = (tick as f32) * 0.15;
        let s = phase.sin();
        let c = phase.cos();
        let gpu_temp_c = (48.0 + 10.0 * c).round();
        let gpu_usage_pct = (58.0 + 24.0 * s.abs()).round();
        let gpu_power_w = (145.0 + 55.0 * c.abs()).round();
        let gpu_clock_mhz = (2420.0 + 180.0 * c).round();
        let gpu_vram_used_mb = (4096.0 + 640.0 * s.abs()).round() as u64;
        let gpu_vram_total_mb = 16_384;
        let gpu_fan_rpm = (1080.0 + 260.0 * s.abs()) as u32;
        let gpus = vec![
            GpuReading {
                name: "AMD Radeon RX 9070 XT".to_string(),
                temp_c: gpu_temp_c,
                usage_pct: gpu_usage_pct,
                power_w: gpu_power_w,
                clock_mhz: gpu_clock_mhz,
                vram_used_mb: gpu_vram_used_mb,
                vram_total_mb: gpu_vram_total_mb,
                fan_rpm: gpu_fan_rpm,
                discrete: true,
            },
            GpuReading {
                name: "AMD Radeon Graphics".to_string(),
                temp_c: (38.0 + 3.0 * s).round(),
                usage_pct: (4.0 + 6.0 * c.abs()).round(),
                power_w: (12.0 + 5.0 * s.abs()).round(),
                clock_mhz: (600.0 + 180.0 * s.abs()).round(),
                vram_used_mb: (512.0 + 64.0 * c.abs()).round() as u64,
                vram_total_mb: 2_048,
                fan_rpm: 0,
                discrete: false,
            },
        ];
        let disks = vec![
            DiskReading {
                label: "Disk 1".to_string(),
                mount: "C:\\".to_string(),
                used_gb: 447.0,
                total_gb: 932.0,
                usage_pct: 48.0,
            },
            DiskReading {
                label: "Disk 2".to_string(),
                mount: "D:\\".to_string(),
                used_gb: 234.0,
                total_gb: 239.0,
                usage_pct: 98.0,
            },
        ];
        Self {
            cpu_name: "AMD Ryzen 5 7600X3D".to_string(),
            cpu_temp_c: (52.0 + 8.0 * s).round(),
            cpu_usage_pct: (34.0 + 18.0 * c.abs()).round(),
            cpu_power_w: (68.0 + 22.0 * s.abs()).round(),
            cpu_clock_mhz: (4650.0 + 350.0 * s).round(),
            gpu_temp_c,
            gpu_usage_pct,
            gpu_power_w,
            gpu_clock_mhz,
            gpu_vram_used_mb,
            gpu_vram_total_mb,
            gpus,
            psu_power_w: (245.0 + 75.0 * s.abs()).round(),
            psu_temp_c: (38.0 + 4.0 * c).round(),
            psu_usage_pct: (36.0 + 12.0 * s.abs()).round(),
            psu_fan_rpm: (720.0 + 180.0 * s.abs()) as u32,
            psu_source: "demo",
            ram_usage_pct: (46.0 + 6.0 * s).round(),
            ram_used_mb: 14_800,
            ram_total_mb: 32_768,
            ram_speed_mhz: 6000,
            disks,
            disk_read_mb_s: ((12.4 * s.abs()) * 10.0).round() / 10.0,
            disk_write_mb_s: ((4.8 * c.abs()) * 10.0).round() / 10.0,
            net_up_kb_s: ((1.2 + 12.4 * c.abs()) * 10.0).round() / 10.0,
            net_down_kb_s: ((8.6 + 39.4 * s.abs()) * 10.0).round() / 10.0,
            fans: vec![
                FanReading {
                    id: "demo/fan1".to_string(),
                    label: "Fan #1".to_string(),
                    rpm: (1180.0 + 160.0 * s.abs()) as u32,
                },
                FanReading {
                    id: "demo/fan2".to_string(),
                    label: "Fan #2".to_string(),
                    rpm: (920.0 + 110.0 * c.abs()) as u32,
                },
                FanReading {
                    id: "demo/fan3".to_string(),
                    label: "Fan #3".to_string(),
                    rpm: 0,
                },
                FanReading {
                    id: "demo/fan4".to_string(),
                    label: "Fan #4".to_string(),
                    rpm: 0,
                },
                FanReading {
                    id: "demo/fan5".to_string(),
                    label: "Fan #5".to_string(),
                    rpm: 0,
                },
            ],
            source_note: "demo",
            needs_admin: false,
        }
    }
}

/// Cross-platform lightweight telemetry collector.
pub struct TelemetryCollector {
    demo: bool,
    tick: u64,
    #[cfg(target_os = "linux")]
    inner: Option<linux::LinuxCollector>,
    #[cfg(target_os = "windows")]
    inner: Option<windows::WindowsCollector>,
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    _last: Instant,
}

impl TelemetryCollector {
    pub fn new(demo: bool) -> Self {
        Self {
            demo,
            tick: 0,
            #[cfg(target_os = "linux")]
            inner: (!demo).then(linux::LinuxCollector::new),
            #[cfg(target_os = "windows")]
            inner: (!demo).then(windows::WindowsCollector::new),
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
            self.inner
                .as_mut()
                .map(linux::LinuxCollector::sample)
                .unwrap_or_default()
        }
        #[cfg(target_os = "windows")]
        {
            self.inner
                .as_mut()
                .map(windows::WindowsCollector::sample)
                .unwrap_or_default()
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
                ("demo/fan1".to_string(), "Fan #1".to_string()),
                ("demo/fan2".to_string(), "Fan #2".to_string()),
                ("demo/fan3".to_string(), "Fan #3".to_string()),
                ("demo/fan4".to_string(), "Fan #4".to_string()),
                ("demo/fan5".to_string(), "Fan #5".to_string()),
            ];
        }
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        {
            self.inner
                .as_ref()
                .map(|c| c.fan_descriptors())
                .unwrap_or_default()
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        {
            Vec::new()
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{DiskReading, FanReading, GpuReading, TelemetrySnapshot};
    use std::collections::HashSet;
    use std::ffi::CString;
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

    struct DrmGpuSource {
        name: String,
        discrete: bool,
        vram_used_path: Option<PathBuf>,
        vram_total_path: Option<PathBuf>,
        busy_path: Option<PathBuf>,
        sclk_path: Option<PathBuf>,
        temp_path: Option<PathBuf>,
        power_path: Option<PathBuf>,
        freq_path: Option<PathBuf>,
        fan_path: Option<PathBuf>,
    }

    pub struct LinuxCollector {
        proc_stat: Option<File>,
        proc_meminfo: Option<File>,
        prev_total: u64,
        prev_idle: u64,
        cpu_name: String,
        ram_speed_mhz: u32,
        cpu_temp_path: Option<PathBuf>,
        cpu_freq_paths: Vec<PathBuf>,
        rapl_energy_path: Option<PathBuf>,
        rapl_max_range_uj: Option<u64>,
        prev_energy_uj: u64,
        prev_energy_time: Option<Instant>,
        drm_gpus: Vec<DrmGpuSource>,
        gpu_temp_path: Option<PathBuf>,
        gpu_power_path: Option<PathBuf>,
        gpu_freq_path: Option<PathBuf>,
        psu_power_path: Option<PathBuf>,
        psu_temp_path: Option<PathBuf>,
        psu_fan_path: Option<PathBuf>,
        has_nvidia: bool,
        last_nvidia_smi_fail: Option<Instant>,
        fans: Vec<FanSource>,
        cached_disks: Vec<DiskReading>,
        last_disk_refresh: Option<Instant>,
        prev_disk_read_sectors: u64,
        prev_disk_write_sectors: u64,
        prev_disk_time: Option<Instant>,
        prev_net_rx_bytes: u64,
        prev_net_tx_bytes: u64,
        prev_net_time: Option<Instant>,
        buf: [u8; 4096],
    }

    impl LinuxCollector {
        pub fn new() -> Self {
            let proc_stat = File::open("/proc/stat").ok();
            let proc_meminfo = File::open("/proc/meminfo").ok();
            let cpu_name = fs::read_to_string("/proc/cpuinfo")
                .ok()
                .and_then(|s| parse_cpuinfo_model(&s))
                .unwrap_or_default();
            let ram_speed_mhz = fs::read("/sys/firmware/dmi/tables/DMI")
                .ok()
                .map(|b| crate::sysinfo::smbios_ram_speed_mhz(&b))
                .unwrap_or(0);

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

                    // CPU temperature priority: k10temp/zenpower > coretemp/cpu > board/EC/Super I/O/acpitz
                    let temp_prio = linux_cpu_temp_priority(&name_lc);
                    if temp_prio > cpu_temp_prio {
                        if let Some(p) = find_best_temp_input(&dir, &name_lc) {
                            cpu_temp_path = Some(p);
                            cpu_temp_prio = temp_prio;
                        }
                    }

                    // GPU hwmon (exact driver match: amdgpu / nouveau / i915 / xe)
                    if gpu_temp_path.is_none()
                        && matches!(name_lc.as_str(), "amdgpu" | "nouveau" | "i915" | "xe")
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

                    // Optional digital PSU hwmon (e.g. corsairpsu, dr_power, power_supply)
                    if psu_power_path.is_none() && linux_is_psu_hwmon_chip(&name_lc) {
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
            let rapl_max_range_uj = rapl_energy_path
                .as_deref()
                .and_then(|p| p.parent())
                .and_then(|dir| read_u64_simple(&dir.join("max_energy_range_uj")))
                .filter(|&v| v > 0);

            // DRM GPU busy% / sclk / VRAM / NVIDIA detection
            let mut drm_gpus = Vec::new();
            let mut has_nvidia = false;
            if let Ok(cards) = fs::read_dir("/sys/class/drm") {
                let mut entries: Vec<_> = cards.flatten().collect();
                entries.sort_by_key(|e| e.file_name());
                for entry in entries {
                    let fname = entry.file_name();
                    let s = fname.to_string_lossy();
                    if !s.starts_with("card") || s.contains('-') {
                        continue;
                    }
                    let dev = entry.path().join("device");
                    let vendor = read_trimmed(&dev.join("vendor")).unwrap_or_default();
                    let device = read_trimmed(&dev.join("device")).unwrap_or_default();
                    if vendor.eq_ignore_ascii_case("0x10de") {
                        has_nvidia = true;
                    }
                    let busy_path = Some(dev.join("gpu_busy_percent")).filter(|p| p.exists());
                    let sclk_path = Some(dev.join("pp_dpm_sclk")).filter(|p| p.exists());
                    let vram_used_path =
                        Some(dev.join("mem_info_vram_used")).filter(|p| p.exists());
                    let vram_total_path =
                        Some(dev.join("mem_info_vram_total")).filter(|p| p.exists());

                    let mut temp_path = None;
                    let mut power_path = None;
                    let mut freq_path = None;
                    let mut fan_path = None;
                    if let Ok(hwmons) = fs::read_dir(dev.join("hwmon")) {
                        if let Some(hw) = hwmons.flatten().next() {
                            let hd = hw.path();
                            temp_path = Some(hd.join("temp1_input")).filter(|p| p.exists());
                            power_path = Some(hd.join("power1_average"))
                                .filter(|p| p.exists())
                                .or_else(|| Some(hd.join("power1_input")).filter(|p| p.exists()));
                            freq_path = Some(hd.join("freq1_input")).filter(|p| p.exists());
                            fan_path = Some(hd.join("fan1_input")).filter(|p| p.exists());
                        }
                    }

                    if !vendor.is_empty() || vram_total_path.is_some() || busy_path.is_some() {
                        let vram_total_mb = vram_total_path
                            .as_deref()
                            .and_then(read_u64_simple)
                            .map(|b| b / (1024 * 1024))
                            .unwrap_or(0);
                        let gpu_label = crate::sysinfo::pci_gpu_name(&vendor, &device)
                            .unwrap_or_else(|| match vendor.to_ascii_lowercase().as_str() {
                                "0x1002" => format!("AMD GPU ({s}, {device})"),
                                "0x10de" => format!("NVIDIA GPU ({s}, {device})"),
                                "0x8086" => format!("Intel GPU ({s}, {device})"),
                                _ => format!("GPU ({s})"),
                            });
                        let discrete =
                            vram_total_mb >= 2048 || vendor.eq_ignore_ascii_case("0x10de");
                        drm_gpus.push(DrmGpuSource {
                            name: gpu_label,
                            discrete,
                            vram_used_path,
                            vram_total_path,
                            busy_path,
                            sclk_path,
                            temp_path,
                            power_path,
                            freq_path,
                            fan_path,
                        });
                    }
                }
            }

            let mut c = Self {
                proc_stat,
                proc_meminfo,
                prev_total: 0,
                prev_idle: 0,
                cpu_name,
                ram_speed_mhz,
                cpu_temp_path,
                cpu_freq_paths,
                rapl_energy_path,
                rapl_max_range_uj,
                prev_energy_uj: 0,
                prev_energy_time: None,
                drm_gpus,
                gpu_temp_path,
                gpu_power_path,
                gpu_freq_path,
                psu_power_path,
                psu_temp_path,
                psu_fan_path,
                has_nvidia,
                last_nvidia_smi_fail: None,
                fans,
                cached_disks: Vec::new(),
                last_disk_refresh: None,
                prev_disk_read_sectors: 0,
                prev_disk_write_sectors: 0,
                prev_disk_time: None,
                prev_net_rx_bytes: 0,
                prev_net_tx_bytes: 0,
                prev_net_time: None,
                buf: [0u8; 4096],
            };
            // Prime CPU, RAPL, disk I/O, and network baselines so the first displayed tick is meaningful.
            let _ = c.read_cpu_usage();
            let _ = c.read_cpu_power();
            let _ = c.read_disk_io();
            let _ = c.read_net_io();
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

            let mut gpus = Vec::with_capacity(self.drm_gpus.len());
            for g in &self.drm_gpus {
                let temp_c = g
                    .temp_path
                    .as_deref()
                    .and_then(read_u64_simple)
                    .map(|m| (m as f32) / 1000.0)
                    .unwrap_or(0.0);
                let usage_pct = g
                    .busy_path
                    .as_deref()
                    .and_then(read_u64_simple)
                    .map(|v| (v as f32).clamp(0.0, 100.0))
                    .unwrap_or(0.0);
                let power_w = g
                    .power_path
                    .as_deref()
                    .and_then(read_u64_simple)
                    .map(|uw| (uw as f32) / 1_000_000.0)
                    .unwrap_or(0.0);
                let clock_mhz = g
                    .freq_path
                    .as_deref()
                    .and_then(read_u64_simple)
                    .map(|hz| (hz as f32) / 1_000_000.0)
                    .or_else(|| g.sclk_path.as_deref().and_then(parse_active_sclk_mhz))
                    .unwrap_or(0.0);
                let vram_used_mb = g
                    .vram_used_path
                    .as_deref()
                    .and_then(read_u64_simple)
                    .map(|b| b / (1024 * 1024))
                    .unwrap_or(0);
                let vram_total_mb = g
                    .vram_total_path
                    .as_deref()
                    .and_then(read_u64_simple)
                    .map(|b| b / (1024 * 1024))
                    .unwrap_or(0);
                let fan_rpm = g.fan_path.as_deref().and_then(read_u64_simple).unwrap_or(0) as u32;
                gpus.push(GpuReading {
                    name: g.name.clone(),
                    temp_c,
                    usage_pct,
                    power_w,
                    clock_mhz,
                    vram_used_mb,
                    vram_total_mb,
                    fan_rpm,
                    discrete: g.discrete,
                });
            }

            let need_nvidia_smi = self.has_nvidia
                && !gpus
                    .iter()
                    .any(|g| g.name.starts_with("NVIDIA") && g.temp_c > 0.0);
            if need_nvidia_smi
                && self
                    .last_nvidia_smi_fail
                    .is_none_or(|t| t.elapsed().as_secs() >= 15)
            {
                let nv_rows = query_nvidia_smi();
                if nv_rows.is_empty() {
                    self.last_nvidia_smi_fail = Some(Instant::now());
                } else {
                    self.last_nvidia_smi_fail = None;
                    let mut nv_indices: Vec<usize> = gpus
                        .iter()
                        .enumerate()
                        .filter(|(_, g)| g.name.starts_with("NVIDIA"))
                        .map(|(i, _)| i)
                        .collect();
                    for (idx, (t, u, p, clk, v_used, v_total)) in nv_rows.into_iter().enumerate() {
                        if let Some(&gpu_idx) = nv_indices.get(idx) {
                            let nv = &mut gpus[gpu_idx];
                            nv.temp_c = t;
                            nv.usage_pct = u;
                            nv.power_w = p;
                            nv.clock_mhz = clk;
                            nv.vram_used_mb = v_used;
                            nv.vram_total_mb = v_total;
                            nv.discrete = true;
                        } else {
                            gpus.push(GpuReading {
                                name: if idx == 0 {
                                    "NVIDIA GPU".to_string()
                                } else {
                                    format!("NVIDIA GPU #{idx}")
                                },
                                temp_c: t,
                                usage_pct: u,
                                power_w: p,
                                clock_mhz: clk,
                                vram_used_mb: v_used,
                                vram_total_mb: v_total,
                                fan_rpm: 0,
                                discrete: true,
                            });
                            nv_indices.push(gpus.len() - 1);
                        }
                    }
                }
            }

            let (
                gpu_temp_c,
                gpu_usage_pct,
                gpu_power_w,
                gpu_clock_mhz,
                gpu_vram_used_mb,
                gpu_vram_total_mb,
            ) = if let Some(primary) = gpus
                .iter()
                .find(|g| g.discrete && (g.temp_c > 0.0 || g.vram_total_mb > 0))
                .or_else(|| gpus.iter().find(|g| g.discrete))
                .or_else(|| gpus.first())
            {
                (
                    primary.temp_c,
                    primary.usage_pct,
                    primary.power_w,
                    primary.clock_mhz,
                    primary.vram_used_mb,
                    primary.vram_total_mb,
                )
            } else {
                // Fallback only when no DRM GPU entry exists (avoid reading GPU hwmon twice).
                let t = self
                    .gpu_temp_path
                    .as_deref()
                    .and_then(read_u64_simple)
                    .map(|milli| (milli as f32) / 1000.0)
                    .unwrap_or(0.0);
                let p = self
                    .gpu_power_path
                    .as_deref()
                    .and_then(read_u64_simple)
                    .map(|uw| (uw as f32) / 1_000_000.0)
                    .unwrap_or(0.0);
                let c = self
                    .gpu_freq_path
                    .as_deref()
                    .and_then(read_u64_simple)
                    .map(|hz| (hz as f32) / 1_000_000.0)
                    .unwrap_or(0.0);
                (t, 0.0, p, c, 0, 0)
            };

            if self
                .last_disk_refresh
                .is_none_or(|t| t.elapsed().as_secs() >= 5)
            {
                self.cached_disks = read_linux_disks();
                self.last_disk_refresh = Some(Instant::now());
            }
            let (disk_read_mb_s, disk_write_mb_s) = self.read_disk_io();
            let (net_up_kb_s, net_down_kb_s) = self.read_net_io();

            let mut fans = Vec::with_capacity(self.fans.len());
            for f in &self.fans {
                let rpm = read_u64_simple(&f.path).unwrap_or(0) as u32;
                fans.push(FanReading {
                    id: f.id.clone(),
                    label: f.label.clone(),
                    rpm,
                });
            }

            let (psu_power_w, psu_source) =
                match self.psu_power_path.as_deref().and_then(read_u64_simple) {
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
                cpu_name: self.cpu_name.clone(),
                cpu_temp_c,
                cpu_usage_pct,
                cpu_power_w,
                cpu_clock_mhz,
                gpu_temp_c,
                gpu_usage_pct,
                gpu_power_w,
                gpu_clock_mhz,
                gpu_vram_used_mb,
                gpu_vram_total_mb,
                gpus,
                psu_power_w,
                psu_temp_c,
                psu_usage_pct: 0.0,
                psu_fan_rpm,
                psu_source,
                ram_usage_pct,
                ram_used_mb,
                ram_total_mb,
                ram_speed_mhz: self.ram_speed_mhz,
                disks: self.cached_disks.clone(),
                disk_read_mb_s,
                disk_write_mb_s,
                net_up_kb_s,
                net_down_kb_s,
                fans,
                source_note: "linux-sysfs",
                needs_admin: false,
            }
        }

        fn read_disk_io(&mut self) -> (f32, f32) {
            let Ok(text) = fs::read_to_string("/proc/diskstats") else {
                return (0.0, 0.0);
            };
            let (read_sectors, write_sectors) = parse_diskstats_sectors(&text);
            let now = Instant::now();
            let mut update_baseline = true;
            let rates = if let Some(prev_t) = self.prev_disk_time {
                let dt = now.duration_since(prev_t).as_secs_f32();
                if dt > 0.05 {
                    let dr = read_sectors.saturating_sub(self.prev_disk_read_sectors);
                    let dw = write_sectors.saturating_sub(self.prev_disk_write_sectors);
                    let r_mb_s = (dr as f32 * 512.0) / (1024.0 * 1024.0) / dt;
                    let w_mb_s = (dw as f32 * 512.0) / (1024.0 * 1024.0) / dt;
                    (r_mb_s, w_mb_s)
                } else {
                    update_baseline = false;
                    (0.0, 0.0)
                }
            } else {
                (0.0, 0.0)
            };
            if update_baseline {
                self.prev_disk_read_sectors = read_sectors;
                self.prev_disk_write_sectors = write_sectors;
                self.prev_disk_time = Some(now);
            }
            rates
        }

        fn read_net_io(&mut self) -> (f32, f32) {
            let Ok(text) = fs::read_to_string("/proc/net/dev") else {
                return (0.0, 0.0);
            };
            let (rx_bytes, tx_bytes) = parse_net_dev_bytes(&text);
            let now = Instant::now();
            let mut update_baseline = true;
            let rates = if let Some(prev_t) = self.prev_net_time {
                let dt = now.duration_since(prev_t).as_secs_f32();
                if dt > 0.05 {
                    let drx = rx_bytes.saturating_sub(self.prev_net_rx_bytes);
                    let dtx = tx_bytes.saturating_sub(self.prev_net_tx_bytes);
                    let up_kb_s = (dtx as f32) / 1024.0 / dt;
                    let down_kb_s = (drx as f32) / 1024.0 / dt;
                    (up_kb_s, down_kb_s)
                } else {
                    update_baseline = false;
                    (0.0, 0.0)
                }
            } else {
                (0.0, 0.0)
            };
            if update_baseline {
                self.prev_net_rx_bytes = rx_bytes;
                self.prev_net_tx_bytes = tx_bytes;
                self.prev_net_time = Some(now);
            }
            rates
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
            let Some((total, idle)) = parse_proc_stat_totals(text) else {
                return 0.0;
            };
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
            let mut update_baseline = true;
            let watts = if let Some(prev_t) = self.prev_energy_time {
                let dt = now.duration_since(prev_t).as_secs_f32();
                if dt > 0.05 {
                    let de = if energy_uj >= self.prev_energy_uj {
                        Some(energy_uj - self.prev_energy_uj)
                    } else if let Some(max_range) = self.rapl_max_range_uj {
                        (max_range >= self.prev_energy_uj)
                            .then(|| (max_range - self.prev_energy_uj).saturating_add(energy_uj))
                    } else {
                        None
                    };
                    if let Some(delta_uj) = de {
                        let w = (delta_uj as f32) / 1_000_000.0 / dt;
                        if w.is_finite() && (0.0..=1000.0).contains(&w) {
                            w
                        } else {
                            0.0
                        }
                    } else {
                        0.0
                    }
                } else {
                    update_baseline = false;
                    0.0
                }
            } else {
                0.0
            };
            if update_baseline {
                self.prev_energy_uj = energy_uj;
                self.prev_energy_time = Some(now);
            }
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
        let mut best: Option<(u8, PathBuf)> = None;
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
            let prio = linux_temp_label_priority(name_lc, &label);
            if prio == 3 {
                return Some(e.path());
            }
            if best.as_ref().is_none_or(|(p, _)| prio > *p) {
                best = Some((prio, e.path()));
            }
        }
        best.map(|(_, p)| p)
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

    fn query_nvidia_smi() -> Vec<(f32, f32, f32, f32, u64, u64)> {
        let Ok(out) = Command::new("nvidia-smi")
            .args([
                "--query-gpu=temperature.gpu,utilization.gpu,power.draw,clocks.gr,memory.used,memory.total",
                "--format=csv,noheader,nounits",
            ])
            .output()
        else {
            return Vec::new();
        };
        if !out.status.success() {
            return Vec::new();
        }
        let Ok(text) = std::str::from_utf8(&out.stdout) else {
            return Vec::new();
        };
        parse_nvidia_smi_output(text)
    }

    #[cfg(target_pointer_width = "64")]
    fn statvfs_bytes(mount: &str) -> Option<(u64, u64)> {
        #[repr(C)]
        struct StatVfs {
            f_bsize: u64,
            f_frsize: u64,
            f_blocks: u64,
            f_bfree: u64,
            f_bavail: u64,
            f_files: u64,
            f_ffree: u64,
            f_favail: u64,
            f_fsid: u64,
            f_flag: u64,
            f_namemax: u64,
            #[cfg(target_env = "musl")]
            __reserved: [i32; 6],
            #[cfg(not(target_env = "musl"))]
            f_type: u32,
            #[cfg(not(target_env = "musl"))]
            __f_spare: [i32; 5],
        }
        extern "C" {
            fn statvfs(path: *const std::ffi::c_char, buf: *mut StatVfs) -> std::ffi::c_int;
        }
        let cpath = CString::new(mount).ok()?;
        let mut st = std::mem::MaybeUninit::<StatVfs>::zeroed();
        if unsafe { statvfs(cpath.as_ptr(), st.as_mut_ptr()) } != 0 {
            return None;
        }
        let st = unsafe { st.assume_init() };
        let frsize = if st.f_frsize > 0 {
            st.f_frsize
        } else {
            st.f_bsize
        };
        let total = st.f_blocks.saturating_mul(frsize);
        let free = st.f_bfree.saturating_mul(frsize);
        let used = total.saturating_sub(free);
        (total > 0).then_some((used, total))
    }

    #[cfg(not(target_pointer_width = "64"))]
    fn statvfs_bytes(_mount: &str) -> Option<(u64, u64)> {
        None
    }

    fn read_linux_disks() -> Vec<DiskReading> {
        let Ok(mounts) = fs::read_to_string("/proc/mounts") else {
            return Vec::new();
        };
        let mut seen = HashSet::new();
        let mut disks = Vec::new();
        for line in mounts.lines() {
            let mut parts = line.split_whitespace();
            let (Some(dev), Some(mount)) = (parts.next(), parts.next()) else {
                continue;
            };
            if !dev.starts_with("/dev/") || dev.starts_with("/dev/loop") {
                continue;
            }
            if !seen.insert(dev.to_string()) {
                continue;
            }
            let mount = unescape_mount_path(mount);
            if let Some((used_b, total_b)) = statvfs_bytes(&mount) {
                let gb = 1024.0 * 1024.0 * 1024.0;
                let total_gb = total_b as f32 / gb;
                let used_gb = used_b as f32 / gb;
                let usage_pct = (used_gb / total_gb * 100.0).clamp(0.0, 100.0);
                let idx = disks.len() + 1;
                disks.push(DiskReading {
                    label: format!("Disk {idx}"),
                    mount,
                    used_gb,
                    total_gb,
                    usage_pct,
                });
            }
        }
        disks
    }

    use super::{
        linux_cpu_temp_priority, linux_is_psu_hwmon_chip, linux_temp_label_priority,
        parse_cpuinfo_model, parse_diskstats_sectors, parse_net_dev_bytes, parse_nvidia_smi_output,
        parse_proc_stat_totals, unescape_mount_path,
    };
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn linux_cpu_temp_priority(name: &str) -> u8 {
    let norm = name.trim().to_ascii_lowercase().replace('-', "_");
    if norm.contains("k10temp") || norm.contains("zenpower") {
        3
    } else if norm.contains("coretemp") || norm.contains("cpu") {
        2
    } else if norm.contains("acpitz")
        || norm.starts_with("nct")
        || norm.starts_with("it8")
        || norm.starts_with("f718")
        || norm.starts_with("w836")
        || norm.contains("asus_ec_sensors")
        || norm.contains("asus_wmi_ec_sensors")
        || norm.contains("asus_wmi_sensors")
        || norm == "gigabyte_wmi"
        || norm == "msi_ec"
        || norm == "dell_smm"
        || norm == "thinkpad"
    {
        1
    } else {
        0
    }
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn linux_is_psu_hwmon_chip(name: &str) -> bool {
    let norm = name.trim().to_ascii_lowercase().replace('-', "_");
    matches!(
        norm.as_str(),
        "corsairpsu" | "corsair_psu" | "dr_power" | "power_supply"
    ) || norm.starts_with("psu")
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn linux_temp_label_priority(name: &str, label: &str) -> u8 {
    let norm = name.trim().to_ascii_lowercase().replace('-', "_");
    let label_lc = label.trim().to_ascii_lowercase();
    if ((norm.contains("k10temp") || norm.contains("zenpower"))
        && (label_lc.contains("tctl") || label_lc.contains("tdie")))
        || (norm.contains("coretemp") && label_lc.contains("package"))
    {
        return 3;
    }
    let is_board_or_ec = norm.starts_with("nct")
        || norm.starts_with("it8")
        || norm.starts_with("f718")
        || norm.starts_with("w836")
        || norm.contains("asus_ec_sensors")
        || norm.contains("asus_wmi_ec_sensors")
        || norm.contains("asus_wmi_sensors")
        || norm == "gigabyte_wmi"
        || norm == "msi_ec"
        || norm == "dell_smm"
        || norm == "thinkpad";
    if is_board_or_ec
        && (label_lc == "cpu"
            || label_lc.contains("cpu package")
            || label_lc.contains("tctl")
            || label_lc.contains("tdie")
            || label_lc.contains("cputin")
            || label_lc.contains("cpu temp"))
    {
        2
    } else if label_lc.contains("cpu") {
        1
    } else {
        0
    }
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn parse_proc_stat_totals(text: &str) -> Option<(u64, u64)> {
    let line = text.lines().next()?;
    let mut it = line.split_whitespace();
    if it.next() != Some("cpu") {
        return None;
    }
    let mut total = 0u64;
    let mut idle = 0u64;
    // Only take the first 8 columns (user..=steal); guest/guest_nice are already
    // accounted for inside user/nice by the Linux kernel.
    for (i, tok) in it.take(8).enumerate() {
        let v = tok.parse::<u64>().unwrap_or(0);
        total = total.saturating_add(v);
        if i == 3 || i == 4 {
            idle = idle.saturating_add(v);
        }
    }
    Some((total, idle))
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn unescape_mount_path(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 3 < bytes.len() {
            let oct = &bytes[i + 1..i + 4];
            if oct.iter().all(|b| (b'0'..=b'7').contains(b)) {
                let val = (oct[0] - b'0') * 64 + (oct[1] - b'0') * 8 + (oct[2] - b'0');
                out.push(val);
                i += 4;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn parse_nvidia_smi_output(text: &str) -> Vec<(f32, f32, f32, f32, u64, u64)> {
    let parse_f = |s: Option<&str>| -> f32 {
        match s.and_then(|v| v.parse::<f32>().ok()) {
            Some(v) if v.is_finite() && v >= 0.0 => v,
            _ => 0.0,
        }
    };
    let mut rows = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split(',').map(|s| s.trim());
        let Some(t_s) = parts.next() else {
            continue;
        };
        let t = parse_f(Some(t_s));
        let u = parse_f(parts.next()).clamp(0.0, 100.0);
        let p = parse_f(parts.next());
        let clk = parse_f(parts.next());
        let v_used = parts
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        let v_total = parts
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        rows.push((t, u, p, clk, v_used, v_total));
    }
    rows
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn parse_cpuinfo_model(text: &str) -> Option<String> {
    for line in text.lines() {
        let Some(rest) = line.strip_prefix("model name") else {
            continue;
        };
        if let Some(val) = rest.split_once(':').map(|(_, v)| v.trim()) {
            if !val.is_empty() {
                return Some(val.to_string());
            }
        }
    }
    None
}

#[cfg(any(target_os = "linux", test))]
fn is_whole_block_device(name: &str) -> bool {
    if name.starts_with("loop") || name.starts_with("ram") || name.starts_with("zram") {
        return false;
    }
    if name.starts_with("nvme") {
        // nvme0n1 is whole disk; nvme0n1p1 is partition
        return !name.rsplit_once('p').is_some_and(|(base, part)| {
            base.contains('n') && !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit())
        });
    }
    if name.starts_with("sd") || name.starts_with("vd") || name.starts_with("hd") {
        return !name.bytes().next_back().is_some_and(|b| b.is_ascii_digit());
    }
    if name.starts_with("mmcblk") {
        return !name.contains('p');
    }
    false
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn parse_diskstats_sectors(text: &str) -> (u64, u64) {
    let mut read_sectors = 0u64;
    let mut write_sectors = 0u64;
    for line in text.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 10 {
            continue;
        }
        if !is_whole_block_device(cols[2]) {
            continue;
        }
        // cols[5] = sectors read, cols[9] = sectors written (512B each)
        read_sectors = read_sectors.saturating_add(cols[5].parse::<u64>().unwrap_or(0));
        write_sectors = write_sectors.saturating_add(cols[9].parse::<u64>().unwrap_or(0));
    }
    (read_sectors, write_sectors)
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn parse_net_dev_bytes(text: &str) -> (u64, u64) {
    let mut rx = 0u64;
    let mut tx = 0u64;
    for line in text.lines().skip(2) {
        let Some((iface, rest)) = line.split_once(':') else {
            continue;
        };
        let iface = iface.trim();
        if iface.is_empty()
            || iface == "lo"
            || iface == "docker0"
            || iface.starts_with("docker")
            || iface.starts_with("veth")
        {
            continue;
        }
        let cols: Vec<&str> = rest.split_whitespace().collect();
        if cols.len() < 9 {
            continue;
        }
        rx = rx.saturating_add(cols[0].parse::<u64>().unwrap_or(0));
        tx = tx.saturating_add(cols[8].parse::<u64>().unwrap_or(0));
    }
    (rx, tx)
}

#[cfg(target_os = "windows")]
#[path = "telemetry_win.rs"]
mod windows;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_snapshot_populates_extended_fields() {
        let s = TelemetrySnapshot::demo(1);
        assert_eq!(s.cpu_name, "AMD Ryzen 5 7600X3D");
        assert_eq!(s.gpus.len(), 2);
        assert!(s.gpus[0].discrete);
        assert!(!s.gpus[1].discrete);
        assert_eq!(s.gpu_temp_c, s.gpus[0].temp_c);
        assert_eq!(s.gpu_usage_pct, s.gpus[0].usage_pct);
        assert_eq!(s.gpu_power_w, s.gpus[0].power_w);
        assert_eq!(s.gpu_clock_mhz, s.gpus[0].clock_mhz);
        assert_eq!(s.gpu_vram_used_mb, s.gpus[0].vram_used_mb);
        assert_eq!(s.gpu_vram_total_mb, s.gpus[0].vram_total_mb);
        assert!(s.gpu_vram_total_mb > s.gpu_vram_used_mb);
        assert_eq!(s.ram_speed_mhz, 6000);
        assert_eq!(s.disks.len(), 2);
        assert_eq!(s.disks[0].mount, "C:\\");
        assert_eq!(s.disks[1].mount, "D:\\");
        assert!(s.disk_read_mb_s >= 0.0);
        assert!(s.disk_write_mb_s >= 0.0);
        assert!(s.net_up_kb_s >= 1.2);
        assert!(s.net_down_kb_s >= 1.2);
        assert_eq!(s.fans.len(), 5);
        assert!(s.fans[0].rpm > 0);
        assert!(s.fans[1].rpm > 0);
        assert_eq!(s.fans[2].rpm, 0);
    }

    #[test]
    fn gpu_and_disk_reading_defaults() {
        let g = GpuReading::default();
        assert_eq!(g.vram_total_mb, 0);
        assert!(!g.discrete);
        let d = DiskReading::default();
        assert_eq!(d.usage_pct, 0.0);
        assert!(d.mount.is_empty());
    }

    #[test]
    fn linux_parsers_handle_sample_proc_data() {
        let cpuinfo =
            "processor\t: 0\nvendor_id\t: AuthenticAMD\nmodel name\t: AMD Ryzen 5 7600X3D\n";
        assert_eq!(
            parse_cpuinfo_model(cpuinfo).as_deref(),
            Some("AMD Ryzen 5 7600X3D")
        );

        let diskstats = "\
 259       0 nvme0n1 100 0 2000 0 50 0 4000 0 0 0 0
 259       1 nvme0n1p1 80 0 1500 0 40 0 3000 0 0 0 0
   8       0 sda 20 0 500 0 10 0 1000 0 0 0 0
   8       1 sda1 20 0 500 0 10 0 1000 0 0 0 0
   7       0 loop0 5 0 100 0 0 0 0 0 0 0 0
";
        assert_eq!(parse_diskstats_sectors(diskstats), (2500, 5000));

        let netdev = "\
Inter-|   Receive                                                |  Transmit
 face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed
    lo: 1000 10 0 0 0 0 0 0 1000 10 0 0 0 0 0 0
docker0: 9999 10 0 0 0 0 0 0 9999 10 0 0 0 0 0 0
veth12ab: 8888 10 0 0 0 0 0 0 8888 10 0 0 0 0 0 0
  eth0: 5000 50 0 0 0 0 0 0 2000 20 0 0 0 0 0 0
 wlan0: 3000 30 0 0 0 0 0 0 1000 10 0 0 0 0 0 0
";
        assert_eq!(parse_net_dev_bytes(netdev), (8000, 3000));
    }

    #[test]
    fn apply_psu_rating_zero_resets_usage_pct() {
        let mut snap = TelemetrySnapshot {
            psu_power_w: 300.0,
            psu_usage_pct: 50.0,
            ..Default::default()
        };
        snap.apply_psu_rating(600);
        assert!((snap.psu_usage_pct - 50.0).abs() < 1e-3);
        snap.apply_psu_rating(0);
        assert_eq!(snap.psu_usage_pct, 0.0);

        let mut nan_snap = TelemetrySnapshot {
            cpu_power_w: f32::NAN,
            gpu_power_w: 150.0,
            psu_usage_pct: 42.0,
            ..Default::default()
        };
        nan_snap.apply_psu_rating(750);
        assert_eq!(nan_snap.psu_power_w, 0.0);
        assert_eq!(nan_snap.psu_usage_pct, 0.0);
    }

    #[test]
    fn proc_stat_excludes_guest_and_guest_nice() {
        // user=100, nice=20, system=30, idle=400, iowait=50, irq=10, softirq=5, steal=15, guest=99, guest_nice=11
        let stat = "cpu  100 20 30 400 50 10 5 15 99 11\ncpu0 50 10 15 200 25 5 2 8 50 5\n";
        assert_eq!(parse_proc_stat_totals(stat), Some((630, 450)));
    }

    #[test]
    fn proc_mounts_unescapes_octal_sequences() {
        assert_eq!(
            unescape_mount_path(r"/mnt/My\040Drive\011Tab\012NL\134End"),
            "/mnt/My Drive\tTab\nNL\\End"
        );
    }

    #[test]
    fn nvidia_smi_parses_all_lines_and_sanitizes_floats() {
        let out = "62, 145, 210.5, 2500, 4096, 16384\nNaN, -5, [N/A], inf, 1024, 8192\n";
        let rows = parse_nvidia_smi_output(out);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0], (62.0, 100.0, 210.5, 2500.0, 4096, 16384));
        assert_eq!(rows[1], (0.0, 0.0, 0.0, 0.0, 1024, 8192));
    }

    #[test]
    fn linux_hwmon_sensor_classifiers_cover_board_ec_and_psu_drivers() {
        assert_eq!(linux_cpu_temp_priority("zenpower"), 3);
        assert_eq!(linux_cpu_temp_priority("k10temp"), 3);
        assert_eq!(linux_cpu_temp_priority("coretemp"), 2);
        assert_eq!(linux_cpu_temp_priority("asus-ec-sensors"), 1);
        assert_eq!(linux_cpu_temp_priority("asus_wmi_ec_sensors"), 1);
        assert_eq!(linux_cpu_temp_priority("nct6687"), 1);
        assert_eq!(linux_cpu_temp_priority("it87"), 1);
        assert_eq!(linux_cpu_temp_priority("gigabyte_wmi"), 1);
        assert_eq!(linux_cpu_temp_priority("msi-ec"), 1);
        assert_eq!(linux_cpu_temp_priority("dell_smm"), 1);
        assert_eq!(linux_cpu_temp_priority("thinkpad"), 1);
        assert_eq!(linux_cpu_temp_priority("amdgpu"), 0);

        assert_eq!(linux_temp_label_priority("zenpower", "Tdie"), 3);
        assert_eq!(linux_temp_label_priority("k10temp", "Tctl"), 3);
        assert_eq!(linux_temp_label_priority("coretemp", "Package id 0"), 3);
        assert_eq!(linux_temp_label_priority("asus-ec-sensors", "CPU"), 2);
        assert_eq!(
            linux_temp_label_priority("asus-ec-sensors", "CPU Package"),
            2
        );
        assert_eq!(linux_temp_label_priority("nct6687", "CPUTIN"), 2);
        assert_eq!(linux_temp_label_priority("it8689", "CPU Temp"), 2);
        assert_eq!(linux_temp_label_priority("dell_smm", "CPU"), 2);
        assert_eq!(linux_temp_label_priority("thinkpad", "CPU"), 2);
        assert_eq!(linux_temp_label_priority("asus-ec-sensors", "Chipset"), 0);

        assert!(linux_is_psu_hwmon_chip("corsairpsu"));
        assert!(linux_is_psu_hwmon_chip("corsair-psu"));
        assert!(linux_is_psu_hwmon_chip("dr_power"));
        assert!(linux_is_psu_hwmon_chip("power_supply"));
        assert!(linux_is_psu_hwmon_chip("psu_main"));
        assert!(!linux_is_psu_hwmon_chip("nct6798"));
    }
}
