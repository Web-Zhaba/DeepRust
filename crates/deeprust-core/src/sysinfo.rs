//! Zero-dependency system hardware specification collector.
//!
//! - **Windows**: Registry (`advapi32`), SMBIOS (`GetSystemFirmwareTable('RSMB')`),
//!   `GetComputerNameExW`, `EnumDisplayDevicesW`, and `GlobalMemoryStatusEx`.
//!   Never spawns WMI or PowerShell.
//! - **Linux**: `/etc/hostname`, `/etc/os-release`, `/proc/cpuinfo`,
//!   `/sys/class/dmi/id/*`, `/sys/class/drm/*`, `/sys/firmware/dmi/tables/DMI`,
//!   and `/sys/block/*/device/{vendor,model}`.

/// Static hardware & OS summary for the System Specs panel.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SystemSpecs {
    pub device_name: String,
    pub os_name: String,
    pub cpu_name: String,
    pub gpus: Vec<String>,
    pub motherboard: String,
    pub memory_modules: Vec<String>,
    pub storage_drives: Vec<String>,
}

/// Parsed SMBIOS Type 17 (Memory Device) entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryModuleInfo {
    pub manufacturer: String,
    pub mem_type: &'static str,
    pub size_mb: u32,
    pub size_gb: u32,
    pub speed_mhz: u32,
}

impl MemoryModuleInfo {
    /// Format a human-friendly module summary string.
    pub fn display_string(&self) -> String {
        let mut parts = Vec::new();
        if !self.manufacturer.is_empty() {
            parts.push(self.manufacturer.as_str());
        }
        parts.push(self.mem_type);
        let size_s = format!("{} GB", self.size_gb);
        parts.push(size_s.as_str());
        let mut out = parts.join(" ");
        if self.speed_mhz > 0 {
            out.push_str(&format!(" ({} MHz)", self.speed_mhz));
        }
        out
    }
}

impl SystemSpecs {
    /// Collect system specifications (or realistic sample data in demo mode).
    pub fn collect(demo: bool) -> Self {
        if demo {
            return Self {
                device_name: "PC".to_string(),
                os_name: "Microsoft Windows 11 Professional (x64) Build 26300.10251".to_string(),
                cpu_name: "AMD Ryzen 5 7600X3D".to_string(),
                gpus: vec![
                    "AMD Radeon RX 9070 XT".to_string(),
                    "AMD Radeon Graphics".to_string(),
                ],
                motherboard: "ASUS TUF GAMING A620M-PLUS WIFI".to_string(),
                memory_modules: vec![
                    "Team Group DDR5 SDRAM 16 GB (6000 MHz)".to_string(),
                    "Team Group DDR5 SDRAM 16 GB (6000 MHz)".to_string(),
                ],
                storage_drives: vec![
                    "SAMSUNG MZVL21T0HCLR-00B00 (1000 GB NVMe)".to_string(),
                    "CT250MX500SSD1 (250 GB SATA)".to_string(),
                ],
            };
        }

        #[cfg(target_os = "windows")]
        {
            windows::collect()
        }
        #[cfg(target_os = "linux")]
        {
            linux::collect()
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        {
            Self::default()
        }
    }
}

// ---------------------------------------------------------------------------
// Cross-platform SMBIOS Type 2 & Type 17 parsers (DMTF DSP0134)
// ---------------------------------------------------------------------------

/// Return the raw SMBIOS structure table slice from a Windows `RawSMBIOSData` buffer.
pub fn strip_windows_smbios_header(raw: &[u8]) -> &[u8] {
    if raw.len() < 8 {
        return &[];
    }
    let table_len = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]) as usize;
    let end = 8usize.saturating_add(table_len).min(raw.len());
    &raw[8..end]
}

fn is_placeholder_string(s: &str) -> bool {
    let t = s.trim();
    if t.is_empty() {
        return true;
    }
    let lc = t.to_ascii_lowercase();
    matches!(
        lc.as_str(),
        "unknown"
            | "none"
            | "n/a"
            | "default string"
            | "to be filled by o.e.m."
            | "not specified"
            | "system manufacturer"
            | "system product name"
            | "base board product name"
            | "0000"
            | "00000000"
    )
}

fn smbios_string(strings: &[u8], index: u8) -> Option<String> {
    if index == 0 {
        return None;
    }
    let mut cur = 1u8;
    let mut start = 0usize;
    while start < strings.len() {
        let rel_end = strings[start..].iter().position(|&b| b == 0)?;
        let end = start + rel_end;
        if end == start {
            // Double-null terminator reached.
            return None;
        }
        if cur == index {
            let s = String::from_utf8_lossy(&strings[start..end])
                .trim()
                .to_string();
            return (!is_placeholder_string(&s)).then_some(s);
        }
        cur = cur.saturating_add(1);
        start = end + 1;
    }
    None
}

/// Iterate over `(structure_type, formatted_bytes, string_section_bytes)` in an SMBIOS table.
fn iter_smbios_structures(table: &[u8]) -> Vec<(u8, &[u8], &[u8])> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos + 4 <= table.len() {
        let stype = table[pos];
        let slen = table[pos + 1] as usize;
        if slen < 4 || pos + slen > table.len() {
            break;
        }
        let formatted = &table[pos..pos + slen];
        let str_start = pos + slen;
        let mut cursor = str_start;
        // String table terminates with two consecutive NUL bytes.
        let str_end = if cursor + 1 < table.len() && table[cursor] == 0 && table[cursor + 1] == 0 {
            cursor += 2;
            cursor
        } else {
            let mut found = None;
            while cursor + 1 < table.len() {
                if table[cursor] == 0 && table[cursor + 1] == 0 {
                    found = Some(cursor + 2);
                    break;
                }
                cursor += 1;
            }
            match found {
                Some(end) => end,
                None => break,
            }
        };
        let strings = &table[str_start..str_end];
        out.push((stype, formatted, strings));
        pos = str_end;
        if stype == 127 {
            break;
        }
    }
    out
}

/// Parse SMBIOS Type 2 (Baseboard Information) into `"Manufacturer Product"`.
pub fn parse_smbios_type2(table: &[u8]) -> Option<String> {
    for (stype, fmt, strings) in iter_smbios_structures(table) {
        if stype != 2 || fmt.len() < 6 {
            continue;
        }
        let mfr = smbios_string(strings, fmt[4]).unwrap_or_default();
        let product = smbios_string(strings, fmt[5]).unwrap_or_default();
        if mfr.is_empty() && product.is_empty() {
            continue;
        }
        if mfr.is_empty() {
            return Some(product);
        }
        if product.is_empty() {
            return Some(mfr);
        }
        let mfr_lc = mfr.to_ascii_lowercase();
        let prod_lc = product.to_ascii_lowercase();
        if prod_lc.starts_with(&mfr_lc) || prod_lc.contains(&mfr_lc) {
            return Some(product);
        }
        let short_mfr = if mfr_lc.starts_with("asustek") {
            "ASUS"
        } else if mfr_lc.starts_with("micro-star") {
            "MSI"
        } else if mfr_lc.starts_with("gigabyte") {
            "Gigabyte"
        } else if mfr_lc.starts_with("asrock") {
            "ASRock"
        } else {
            mfr.as_str()
        };
        return Some(format!("{short_mfr} {product}"));
    }
    None
}

fn memory_type_name(code: u8) -> &'static str {
    match code {
        0x12 => "DDR",
        0x13 => "DDR2",
        0x14 => "DDR2 FB-DIMM",
        0x18 => "DDR3",
        0x1A => "DDR4",
        0x1B => "LPDDR",
        0x1C => "LPDDR2",
        0x1D => "LPDDR3",
        0x1E => "LPDDR4",
        0x20 => "HBM",
        0x21 => "HBM2",
        0x22 => "DDR5",
        0x23 => "LPDDR5",
        _ => "RAM",
    }
}

/// Parse SMBIOS Type 17 (Memory Device) entries, skipping empty/unknown slots.
pub fn parse_smbios_type17(table: &[u8]) -> Vec<MemoryModuleInfo> {
    let mut modules = Vec::new();
    for (stype, fmt, strings) in iter_smbios_structures(table) {
        if stype != 17 || fmt.len() < 0x15 {
            continue;
        }
        let size_raw = u16::from_le_bytes([fmt[0x0C], fmt[0x0D]]);
        let size_mb = if size_raw == 0 || size_raw == 0xFFFF {
            continue;
        } else if size_raw == 0x7FFF {
            if fmt.len() >= 0x20 {
                u32::from_le_bytes([fmt[0x1C], fmt[0x1D], fmt[0x1E], fmt[0x1F]]) & 0x7FFF_FFFF
            } else {
                continue;
            }
        } else if (size_raw & 0x8000) != 0 {
            u32::from(size_raw & 0x7FFF) / 1024
        } else {
            u32::from(size_raw)
        };
        if size_mb == 0 {
            continue;
        }

        let mem_type = memory_type_name(fmt[0x12]);

        let rated_speed = if fmt.len() >= 0x17 {
            let v = u16::from_le_bytes([fmt[0x15], fmt[0x16]]);
            if v == 0 || v == 0xFFFF {
                0
            } else {
                u32::from(v)
            }
        } else {
            0
        };
        let configured_speed = if fmt.len() >= 0x22 {
            let v = u16::from_le_bytes([fmt[0x20], fmt[0x21]]);
            if v == 0 || v == 0xFFFF {
                0
            } else {
                u32::from(v)
            }
        } else {
            0
        };
        let speed_mhz = if configured_speed > 0 {
            configured_speed
        } else {
            rated_speed
        };

        let manufacturer = if fmt.len() >= 0x18 {
            smbios_string(strings, fmt[0x17]).unwrap_or_default()
        } else {
            String::new()
        };

        let size_gb = (size_mb + 512) / 1024;
        modules.push(MemoryModuleInfo {
            manufacturer,
            mem_type,
            size_mb,
            size_gb: size_gb.max(1),
            speed_mhz,
        });
    }
    modules
}

/// Return the highest reported memory speed (MHz) from SMBIOS Type 17 records.
pub fn smbios_ram_speed_mhz(table: &[u8]) -> u32 {
    parse_smbios_type17(table)
        .into_iter()
        .map(|m| m.speed_mhz)
        .max()
        .unwrap_or(0)
}

/// Clean a Windows `Services\disk\Enum` PnP instance ID into a readable drive model.
#[cfg(any(target_os = "windows", test))]
pub(crate) fn clean_disk_enum_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    // Format examples:
    //   SCSI\Disk&Ven_NVMe&Prod_SAMSUNG_MZVL21T0\5&1234&0&000000
    //   SCSI\Disk&Ven_CT250MX5&Prod_00SSD1\4&...
    //   IDE\DiskCT250MX500SSD1______________________M3CR023_\...
    let middle = trimmed.split('\\').nth(1).unwrap_or(trimmed);
    let mut vendor = String::new();
    let mut product = String::new();
    for part in middle.split('&') {
        if let Some(v) = part.strip_prefix("Ven_") {
            vendor = v.replace('_', " ").trim().to_string();
        } else if let Some(p) = part.strip_prefix("Prod_") {
            product = p.replace('_', " ").trim().to_string();
        }
    }
    if !product.is_empty() {
        if vendor.is_empty()
            || vendor.eq_ignore_ascii_case("nvme")
            || product
                .to_ascii_lowercase()
                .starts_with(&vendor.to_ascii_lowercase())
        {
            return collapse_spaces(&product);
        }
        return collapse_spaces(&format!("{vendor} {product}"));
    }
    let stripped = middle
        .strip_prefix("Disk")
        .unwrap_or(middle)
        .replace('_', " ");
    collapse_spaces(&stripped)
}

#[cfg(any(target_os = "windows", test))]
fn collapse_spaces(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

// ---------------------------------------------------------------------------
// Windows implementation
// ---------------------------------------------------------------------------

#[cfg(target_os = "windows")]
mod windows {
    use super::{
        clean_disk_enum_name, parse_smbios_type17, parse_smbios_type2,
        strip_windows_smbios_header, SystemSpecs,
    };
    use std::ffi::c_void;
    use std::mem;
    use std::ptr;

    const HKEY_LOCAL_MACHINE: isize = 0x8000_0002u32 as isize;
    const KEY_READ: u32 = 0x0002_0019;
    const REG_SZ: u32 = 1;
    const REG_EXPAND_SZ: u32 = 2;
    const REG_DWORD: u32 = 4;
    const RSMB_PROVIDER: u32 = 0x5253_4D42; // 'RSMB'
    const DISPLAY_DEVICE_MIRRORING_DRIVER: u32 = 0x0000_0008;
    const COMPUTER_NAME_DNS_HOSTNAME: u32 = 1;

    #[repr(C)]
    struct DisplayDeviceW {
        cb: u32,
        device_name: [u16; 32],
        device_string: [u16; 128],
        state_flags: u32,
        device_id: [u16; 128],
        device_key: [u16; 128],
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

    #[link(name = "advapi32")]
    extern "system" {
        fn RegOpenKeyExW(
            hkey: isize,
            sub_key: *const u16,
            options: u32,
            sam_desired: u32,
            result: *mut isize,
        ) -> i32;
        fn RegQueryValueExW(
            hkey: isize,
            value_name: *const u16,
            reserved: *mut u32,
            val_type: *mut u32,
            data: *mut u8,
            data_len: *mut u32,
        ) -> i32;
        fn RegCloseKey(hkey: isize) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetComputerNameExW(name_type: u32, buf: *mut u16, size: *mut u32) -> i32;
        fn GetSystemFirmwareTable(
            provider: u32,
            id: u32,
            buf: *mut c_void,
            buf_size: u32,
        ) -> u32;
        fn GlobalMemoryStatusEx(buf: *mut MemoryStatusEx) -> i32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn EnumDisplayDevicesW(
            device: *const u16,
            dev_num: u32,
            display_device: *mut DisplayDeviceW,
            flags: u32,
        ) -> i32;
    }

    fn wide_z(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn utf16_trimmed(buf: &[u16]) -> String {
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end]).trim().to_string()
    }

    pub(crate) fn reg_read_string(sub_key: &str, value_name: &str) -> Option<String> {
        unsafe {
            let mut key: isize = 0;
            let sk = wide_z(sub_key);
            if RegOpenKeyExW(HKEY_LOCAL_MACHINE, sk.as_ptr(), 0, KEY_READ, &mut key) != 0 {
                return None;
            }
            let vn = wide_z(value_name);
            let mut vtype = 0u32;
            let mut len = 0u32;
            let rc = RegQueryValueExW(
                key,
                vn.as_ptr(),
                ptr::null_mut(),
                &mut vtype,
                ptr::null_mut(),
                &mut len,
            );
            if rc != 0 || len == 0 || (vtype != REG_SZ && vtype != REG_EXPAND_SZ) {
                RegCloseKey(key);
                return None;
            }
            let mut raw = vec![0u8; len as usize];
            let rc2 = RegQueryValueExW(
                key,
                vn.as_ptr(),
                ptr::null_mut(),
                &mut vtype,
                raw.as_mut_ptr(),
                &mut len,
            );
            RegCloseKey(key);
            if rc2 != 0 {
                return None;
            }
            let u16_len = (len as usize) / 2;
            let mut w = Vec::with_capacity(u16_len);
            for &[lo, hi] in raw[..u16_len * 2].as_chunks::<2>().0 {
                w.push(u16::from_le_bytes([lo, hi]));
            }
            let s = utf16_trimmed(&w);
            (!s.is_empty()).then_some(s)
        }
    }

    pub(crate) fn reg_read_dword(sub_key: &str, value_name: &str) -> Option<u32> {
        unsafe {
            let mut key: isize = 0;
            let sk = wide_z(sub_key);
            if RegOpenKeyExW(HKEY_LOCAL_MACHINE, sk.as_ptr(), 0, KEY_READ, &mut key) != 0 {
                return None;
            }
            let vn = wide_z(value_name);
            let mut vtype = 0u32;
            let mut val = 0u32;
            let mut len = mem::size_of::<u32>() as u32;
            let rc = RegQueryValueExW(
                key,
                vn.as_ptr(),
                ptr::null_mut(),
                &mut vtype,
                (&mut val as *mut u32).cast::<u8>(),
                &mut len,
            );
            RegCloseKey(key);
            if rc == 0 && vtype == REG_DWORD && len == 4 {
                Some(val)
            } else {
                None
            }
        }
    }

    pub(crate) fn read_smbios_raw() -> Vec<u8> {
        unsafe {
            let needed = GetSystemFirmwareTable(RSMB_PROVIDER, 0, ptr::null_mut(), 0);
            if !(8..=16 * 1024 * 1024).contains(&needed) {
                return Vec::new();
            }
            let mut buf = vec![0u8; needed as usize];
            let got = GetSystemFirmwareTable(
                RSMB_PROVIDER,
                0,
                buf.as_mut_ptr().cast::<c_void>(),
                needed,
            );
            if got < 8 || got as usize > buf.len() {
                return Vec::new();
            }
            buf.truncate(got as usize);
            buf
        }
    }

    pub(crate) fn read_cpu_name() -> String {
        reg_read_string(
            r"HARDWARE\DESCRIPTION\System\CentralProcessor\0",
            "ProcessorNameString",
        )
        .unwrap_or_default()
    }

    pub(crate) fn enum_gpu_names() -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        unsafe {
            let mut idx = 0u32;
            loop {
                let mut dd: DisplayDeviceW = mem::zeroed();
                dd.cb = mem::size_of::<DisplayDeviceW>() as u32;
                if EnumDisplayDevicesW(ptr::null(), idx, &mut dd, 0) == 0 {
                    break;
                }
                idx += 1;
                if (dd.state_flags & DISPLAY_DEVICE_MIRRORING_DRIVER) != 0 {
                    continue;
                }
                let name = utf16_trimmed(&dd.device_string);
                if name.is_empty() {
                    continue;
                }
                if !names.iter().any(|existing| existing.eq_ignore_ascii_case(&name)) {
                    names.push(name);
                }
            }
        }
        names
    }

    fn read_device_name() -> String {
        if let Ok(name) = std::env::var("COMPUTERNAME") {
            let t = name.trim().to_string();
            if !t.is_empty() {
                return t;
            }
        }
        unsafe {
            let mut buf = [0u16; 256];
            let mut size = buf.len() as u32;
            if GetComputerNameExW(COMPUTER_NAME_DNS_HOSTNAME, buf.as_mut_ptr(), &mut size) != 0 {
                return utf16_trimmed(&buf[..size.min(buf.len() as u32) as usize]);
            }
        }
        String::new()
    }

    fn read_os_name() -> String {
        const KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
        let mut product = reg_read_string(KEY, "ProductName")
            .unwrap_or_else(|| "Microsoft Windows".to_string());
        let build_str = reg_read_string(KEY, "CurrentBuildNumber")
            .or_else(|| reg_read_string(KEY, "CurrentBuild"))
            .unwrap_or_default();
        let build_num = build_str.parse::<u32>().unwrap_or(0);
        if build_num >= 22_000 && product.contains("Windows 10") {
            product = product.replace("Windows 10", "Windows 11");
        }
        let ubr = reg_read_dword(KEY, "UBR");
        let display_ver = reg_read_string(KEY, "DisplayVersion").unwrap_or_default();
        let arch = if cfg!(target_arch = "x86_64") {
            "x64"
        } else if cfg!(target_arch = "aarch64") {
            "ARM64"
        } else {
            "x86"
        };
        let mut out = if product.starts_with("Microsoft ") {
            format!("{product} ({arch})")
        } else {
            format!("Microsoft {product} ({arch})")
        };
        if !display_ver.is_empty() {
            out.push(' ');
            out.push_str(&display_ver);
        }
        if !build_str.is_empty() {
            match ubr {
                Some(u) => out.push_str(&format!(" Build {build_str}.{u}")),
                None => out.push_str(&format!(" Build {build_str}")),
            }
        }
        out
    }

    fn read_motherboard(smbios_table: &[u8]) -> String {
        if let Some(mb) = parse_smbios_type2(smbios_table) {
            return mb;
        }
        const BIOS_KEY: &str = r"HARDWARE\DESCRIPTION\System\BIOS";
        let mfr = reg_read_string(BIOS_KEY, "BaseBoardManufacturer").unwrap_or_default();
        let prod = reg_read_string(BIOS_KEY, "BaseBoardProduct").unwrap_or_default();
        match (mfr.is_empty(), prod.is_empty()) {
            (false, false) => format!("{mfr} {prod}"),
            (true, false) => prod,
            (false, true) => mfr,
            (true, true) => String::new(),
        }
    }

    fn read_memory_modules(smbios_table: &[u8]) -> Vec<String> {
        let parsed = parse_smbios_type17(smbios_table);
        if !parsed.is_empty() {
            return parsed.iter().map(|m| m.display_string()).collect();
        }
        let mut st: MemoryStatusEx = unsafe { mem::zeroed() };
        st.dw_length = mem::size_of::<MemoryStatusEx>() as u32;
        if unsafe { GlobalMemoryStatusEx(&mut st) } != 0 && st.ull_total_phys > 0 {
            let gb = (st.ull_total_phys / (1024 * 1024) + 512) / 1024;
            return vec![format!("System Memory {gb} GB")];
        }
        Vec::new()
    }

    fn read_storage_drives() -> Vec<String> {
        const ENUM_KEY: &str = r"SYSTEM\CurrentControlSet\Services\disk\Enum";
        let mut drives = Vec::new();
        let count = reg_read_dword(ENUM_KEY, "Count").unwrap_or(0).min(32);
        for i in 0..count {
            if let Some(raw) = reg_read_string(ENUM_KEY, &i.to_string()) {
                let clean = clean_disk_enum_name(&raw);
                if !clean.is_empty() {
                    drives.push(clean);
                }
            }
        }
        if !drives.is_empty() {
            return drives;
        }
        // Fallback: probe HARDWARE\DEVICEMAP\Scsi for DiskPeripheral identifiers.
        for port in 0..4u32 {
            for bus in 0..4u32 {
                for target in 0..8u32 {
                    let k = format!(
                        r"HARDWARE\DEVICEMAP\Scsi\Scsi Port {port}\Scsi Bus {bus}\Target Id {target}\Logical Unit Id 0"
                    );
                    let typ = reg_read_string(&k, "Type").unwrap_or_default();
                    if !typ.eq_ignore_ascii_case("DiskPeripheral") {
                        continue;
                    }
                    if let Some(id) = reg_read_string(&k, "Identifier") {
                        let clean = id.split_whitespace().collect::<Vec<_>>().join(" ");
                        if !clean.is_empty() {
                            drives.push(clean);
                        }
                    }
                }
            }
        }
        drives
    }

    pub fn collect() -> SystemSpecs {
        let raw_smbios = read_smbios_raw();
        let table = strip_windows_smbios_header(&raw_smbios);
        SystemSpecs {
            device_name: read_device_name(),
            os_name: read_os_name(),
            cpu_name: read_cpu_name(),
            gpus: enum_gpu_names(),
            motherboard: read_motherboard(table),
            memory_modules: read_memory_modules(table),
            storage_drives: read_storage_drives(),
        }
    }
}

// ---------------------------------------------------------------------------
// Linux implementation
// ---------------------------------------------------------------------------

#[cfg(target_os = "linux")]
mod linux {
    use super::{parse_smbios_type17, SystemSpecs};
    use std::fs;
    use std::path::Path;

    fn read_trimmed(path: &Path) -> Option<String> {
        fs::read_to_string(path)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }

    fn read_os_release() -> String {
        let Ok(text) = fs::read_to_string("/etc/os-release") else {
            return "Linux".to_string();
        };
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("PRETTY_NAME=") {
                return rest.trim().trim_matches('"').to_string();
            }
        }
        "Linux".to_string()
    }

    pub(crate) fn read_cpu_name() -> String {
        let Ok(text) = fs::read_to_string("/proc/cpuinfo") else {
            return String::new();
        };
        for line in text.lines() {
            let Some(rest) = line.strip_prefix("model name") else {
                continue;
            };
            if let Some(val) = rest.split_once(':').map(|(_, v)| v.trim()) {
                if !val.is_empty() {
                    return val.to_string();
                }
            }
        }
        String::new()
    }

    fn read_motherboard() -> String {
        let vendor = read_trimmed(Path::new("/sys/class/dmi/id/board_vendor")).unwrap_or_default();
        let name = read_trimmed(Path::new("/sys/class/dmi/id/board_name")).unwrap_or_default();
        match (vendor.is_empty(), name.is_empty()) {
            (false, false) => format!("{vendor} {name}"),
            (true, false) => name,
            (false, true) => vendor,
            (true, true) => String::new(),
        }
    }

    fn read_gpus() -> Vec<String> {
        let mut gpus = Vec::new();
        if let Ok(entries) = fs::read_dir("/sys/class/drm") {
            let mut names: Vec<_> = entries
                .flatten()
                .filter_map(|e| {
                    let s = e.file_name().to_string_lossy().into_owned();
                    if s.starts_with("card") && !s.contains('-') {
                        Some((s, e.path().join("device")))
                    } else {
                        None
                    }
                })
                .collect();
            names.sort_by(|a, b| a.0.cmp(&b.0));
            for (card, dev) in names {
                let vendor = read_trimmed(&dev.join("vendor")).unwrap_or_default();
                let device = read_trimmed(&dev.join("device")).unwrap_or_default();
                let label = match vendor.to_ascii_lowercase().as_str() {
                    "0x1002" => format!("AMD GPU ({card}, {device})"),
                    "0x10de" => format!("NVIDIA GPU ({card}, {device})"),
                    "0x8086" => format!("Intel GPU ({card}, {device})"),
                    _ if !vendor.is_empty() => format!("GPU ({card}, {vendor}:{device})"),
                    _ => continue,
                };
                gpus.push(label);
            }
        }
        gpus
    }

    fn read_memory_modules() -> Vec<String> {
        if let Ok(dmi) = fs::read("/sys/firmware/dmi/tables/DMI") {
            let parsed = parse_smbios_type17(&dmi);
            if !parsed.is_empty() {
                return parsed.iter().map(|m| m.display_string()).collect();
            }
        }
        Vec::new()
    }

    fn read_storage_drives() -> Vec<String> {
        let mut drives = Vec::new();
        if let Ok(entries) = fs::read_dir("/sys/block") {
            let mut items: Vec<_> = entries.flatten().collect();
            items.sort_by_key(|e| e.file_name());
            for entry in items {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with("loop") || name.starts_with("ram") || name.starts_with("zram") {
                    continue;
                }
                let dev = entry.path().join("device");
                let vendor = read_trimmed(&dev.join("vendor")).unwrap_or_default();
                let model = read_trimmed(&dev.join("model")).unwrap_or_default();
                if vendor.is_empty() && model.is_empty() {
                    continue;
                }
                let full = match (vendor.is_empty(), model.is_empty()) {
                    (false, false) => format!("{vendor} {model}"),
                    (true, false) => model,
                    (false, true) => vendor,
                    (true, true) => continue,
                };
                drives.push(full);
            }
        }
        drives
    }

    pub fn collect() -> SystemSpecs {
        SystemSpecs {
            device_name: read_trimmed(Path::new("/etc/hostname")).unwrap_or_default(),
            os_name: read_os_release(),
            cpu_name: read_cpu_name(),
            gpus: read_gpus(),
            motherboard: read_motherboard(),
            memory_modules: read_memory_modules(),
            storage_drives: read_storage_drives(),
        }
    }
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn build_smbios_struct(stype: u8, formatted: &[u8], strings: &[&str]) -> Vec<u8> {
        assert!(formatted.len() >= 2);
        let mut out = Vec::new();
        out.push(stype);
        out.push((formatted.len() + 2) as u8);
        out.extend_from_slice(formatted);
        if strings.is_empty() {
            out.push(0);
            out.push(0);
        } else {
            for s in strings {
                out.extend_from_slice(s.as_bytes());
                out.push(0);
            }
            out.push(0);
        }
        out
    }

    #[test]
    fn smbios_type2_parses_baseboard() {
        // formatted bytes after (type, len): handle(2) + mfr_idx(1) + product_idx(1)
        let mut table = build_smbios_struct(
            2,
            &[0x02, 0x00, 1, 2, 0, 0],
            &["ASUSTeK COMPUTER INC.", "TUF GAMING A620M-PLUS WIFI"],
        );
        table.extend(build_smbios_struct(127, &[0x7F, 0x00], &[]));

        assert_eq!(
            parse_smbios_type2(&table).as_deref(),
            Some("ASUS TUF GAMING A620M-PLUS WIFI")
        );
    }

    #[test]
    fn smbios_type2_skips_placeholders() {
        let mut table = build_smbios_struct(
            2,
            &[0x02, 0x00, 1, 2],
            &["To be filled by O.E.M.", "Default string"],
        );
        table.extend(build_smbios_struct(127, &[0x7F, 0x00], &[]));
        assert_eq!(parse_smbios_type2(&table), None);
    }

    #[test]
    fn smbios_type17_parses_ddr5_and_skips_empty() {
        // Build Type 17 formatted area (offsets 0x02..0x22 -> 32 bytes payload, total len 0x22 = 34).
        let mut empty = vec![0u8; 0x20];
        empty[0x0C - 2..0x0E - 2].copy_from_slice(&0u16.to_le_bytes()); // size = 0 (empty)

        let mut ddr5 = vec![0u8; 0x20];
        ddr5[0x0C - 2..0x0E - 2].copy_from_slice(&16_384u16.to_le_bytes()); // 16 GB in MB
        ddr5[0x12 - 2] = 0x22; // DDR5
        ddr5[0x15 - 2..0x17 - 2].copy_from_slice(&4800u16.to_le_bytes()); // JEDEC speed
        ddr5[0x17 - 2] = 1; // manufacturer string #1
        ddr5[0x20 - 2..0x22 - 2].copy_from_slice(&6000u16.to_le_bytes()); // configured speed (EXPO)

        let mut table = build_smbios_struct(17, &empty, &[]);
        table.extend(build_smbios_struct(17, &ddr5, &["Team Group"]));
        table.extend(build_smbios_struct(127, &[0x7F, 0x00], &[]));

        let mods = parse_smbios_type17(&table);
        assert_eq!(mods.len(), 1);
        assert_eq!(mods[0].manufacturer, "Team Group");
        assert_eq!(mods[0].mem_type, "DDR5");
        assert_eq!(mods[0].size_gb, 16);
        assert_eq!(mods[0].speed_mhz, 6000);
        assert_eq!(mods[0].display_string(), "Team Group DDR5 16 GB (6000 MHz)");
        assert_eq!(smbios_ram_speed_mhz(&table), 6000);
    }

    #[test]
    fn smbios_type17_handles_extended_size_and_windows_header() {
        let mut ext = vec![0u8; 0x20];
        ext[0x0C - 2..0x0E - 2].copy_from_slice(&0x7FFFu16.to_le_bytes());
        ext[0x12 - 2] = 0x1A; // DDR4
        ext[0x15 - 2..0x17 - 2].copy_from_slice(&3200u16.to_le_bytes());
        ext[0x17 - 2] = 1;
        ext[0x1C - 2..0x20 - 2].copy_from_slice(&65_536u32.to_le_bytes()); // 64 GB

        let table = build_smbios_struct(17, &ext, &["G.Skill"]);
        let mut raw = vec![0u8, 3, 4, 0];
        raw.extend_from_slice(&(table.len() as u32).to_le_bytes());
        raw.extend_from_slice(&table);

        let stripped = strip_windows_smbios_header(&raw);
        let mods = parse_smbios_type17(stripped);
        assert_eq!(mods.len(), 1);
        assert_eq!(mods[0].mem_type, "DDR4");
        assert_eq!(mods[0].size_gb, 64);
        assert_eq!(mods[0].speed_mhz, 3200);
    }

    #[test]
    fn clean_disk_enum_parses_scsi_and_ide() {
        assert_eq!(
            clean_disk_enum_name(r"SCSI\Disk&Ven_NVMe&Prod_SAMSUNG_MZVL21T0\5&1234&0&000000"),
            "SAMSUNG MZVL21T0"
        );
        assert_eq!(
            clean_disk_enum_name(r"SCSI\Disk&Ven_WDC&Prod_WD10EZEX-00BBHA0\4&1&0"),
            "WDC WD10EZEX-00BBHA0"
        );
        assert_eq!(
            clean_disk_enum_name(r"IDE\DiskCT250MX500SSD1____________\4&1&0"),
            "CT250MX500SSD1"
        );
    }

    #[test]
    fn demo_specs_populated() {
        let specs = SystemSpecs::collect(true);
        assert_eq!(specs.device_name, "PC");
        assert!(!specs.os_name.is_empty());
        assert_eq!(specs.cpu_name, "AMD Ryzen 5 7600X3D");
        assert_eq!(specs.gpus.len(), 2);
        assert!(!specs.motherboard.is_empty());
        assert_eq!(specs.memory_modules.len(), 2);
        assert_eq!(specs.storage_drives.len(), 2);
    }
}
