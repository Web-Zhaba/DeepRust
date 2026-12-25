//! Shared private Win32, Registry, SMBIOS, DisplayDevice, and PawnIO helpers.
//!
//! Security notes:
//! - System/driver DLLs (`pdh.dll`, `iphlpapi.dll`, `nvml.dll`, `amdadlx64.dll`) are loaded
//!   strictly from `System32` via `LoadLibraryExW(..., LOAD_LIBRARY_SEARCH_SYSTEM32)`.
//! - `PawnIOLib.dll` and PawnIO `.bin` modules are loaded strictly from `%ProgramFiles%\PawnIO`
//!   (resolved via `SHGetKnownFolderPath(FOLDERID_ProgramFiles)` with absolute-path fallback)
//!   with no relative-path or user-writable directory lookup.
//! - Hardware bus access (`Global\Access_ISABUS.HTP.Method`, `Global\Access_PCI`) is refused
//!   when the named mutex cannot be created or acquired.

use std::ffi::{c_char, c_void};
use std::mem;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

pub const LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR: u32 = 0x0000_0100;
pub const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0000_0800;

pub const HKEY_LOCAL_MACHINE: isize = 0x8000_0002u32 as isize;
pub const KEY_READ: u32 = 0x0002_0019;
pub const REG_SZ: u32 = 1;
pub const REG_EXPAND_SZ: u32 = 2;
pub const REG_DWORD: u32 = 4;
pub const MAX_REG_BYTES: u32 = 1024 * 1024;

pub const RSMB_PROVIDER: u32 = 0x5253_4D42; // 'RSMB'
pub const DISPLAY_DEVICE_MIRRORING_DRIVER: u32 = 0x0000_0008;

pub const WAIT_OBJECT_0: u32 = 0;
pub const WAIT_ABANDONED: u32 = 0x80;
pub const WAIT_TIMEOUT: u32 = 0x102;
pub const ERROR_ACCESS_DENIED: u32 = 5;
pub const E_ACCESSDENIED: i32 = 0x8007_0005u32 as i32;

pub const ISA_MUTEX_NAME: &str = r"Global\Access_ISABUS.HTP.Method";
pub const MAX_NUVOTON_FANS: usize = crate::fan_control::MAX_SUPERIO_FANS;

pub(crate) use crate::fan_control::SuperIoKind;

#[repr(C)]
struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

// {905E63B6-C1BF-494E-B29C-65B732D3D21A}
const FOLDERID_PROGRAM_FILES: Guid = Guid {
    data1: 0x905E_63B6,
    data2: 0xC1BF,
    data3: 0x494E,
    data4: [0xB2, 0x9C, 0x65, 0xB7, 0x32, 0xD3, 0xD2, 0x1A],
};

#[repr(C)]
pub struct DisplayDeviceW {
    pub cb: u32,
    pub device_name: [u16; 32],
    pub device_string: [u16; 128],
    pub state_flags: u32,
    pub device_id: [u16; 128],
    pub device_key: [u16; 128],
}

#[link(name = "kernel32")]
extern "system" {
    pub fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
    pub fn FreeLibrary(module: *mut c_void) -> i32;
    pub fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *mut c_void;
    pub fn CreateMutexW(attrs: *mut c_void, initial_owner: i32, name: *const u16) -> *mut c_void;
    pub fn WaitForSingleObject(handle: *mut c_void, ms: u32) -> u32;
    pub fn ReleaseMutex(handle: *mut c_void) -> i32;
    pub fn CloseHandle(handle: isize) -> i32;
    pub fn GetLastError() -> u32;
    pub fn GetSystemFirmwareTable(provider: u32, id: u32, buf: *mut c_void, buf_size: u32) -> u32;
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

#[link(name = "user32")]
extern "system" {
    fn EnumDisplayDevicesW(
        device: *const u16,
        dev_num: u32,
        display_device: *mut DisplayDeviceW,
        flags: u32,
    ) -> i32;
}

#[link(name = "shell32")]
extern "system" {
    fn SHGetKnownFolderPath(
        rfid: *const Guid,
        flags: u32,
        token: *mut c_void,
        path: *mut *mut u16,
    ) -> i32;
}

#[link(name = "ole32")]
extern "system" {
    fn CoTaskMemFree(pv: *mut c_void);
}

pub fn wide_z(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn utf16_trimmed(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end]).trim().to_string()
}

/// Load a system or driver DLL strictly from `%SystemRoot%\System32`.
pub unsafe fn load_system_lib(name: &str) -> *mut c_void {
    let w = wide_z(name);
    LoadLibraryExW(w.as_ptr(), ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32)
}

pub unsafe fn load_sym<T: Copy>(lib: *mut c_void, name: &[u8]) -> Option<T> {
    debug_assert_eq!(name.last().copied(), Some(0));
    let ptr = GetProcAddress(lib, name.as_ptr() as *const c_char);
    if ptr.is_null() {
        return None;
    }
    Some(mem::transmute_copy::<*mut c_void, T>(&ptr))
}

/// Resolve `%ProgramFiles%` via `SHGetKnownFolderPath`, falling back to a validated
/// absolute `ProgramFiles` environment variable.
pub fn program_files_dir() -> Option<PathBuf> {
    unsafe {
        let mut ppsz: *mut u16 = ptr::null_mut();
        if SHGetKnownFolderPath(&FOLDERID_PROGRAM_FILES, 0, ptr::null_mut(), &mut ppsz) == 0
            && !ppsz.is_null()
        {
            let mut len = 0usize;
            while len < 32_768 && *ppsz.add(len) != 0 {
                len += 1;
            }
            let path = PathBuf::from(String::from_utf16_lossy(std::slice::from_raw_parts(
                ppsz, len,
            )));
            CoTaskMemFree(ppsz.cast::<c_void>());
            if path.is_absolute() {
                return Some(path);
            }
        }
    }
    std::env::var_os("ProgramFiles")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

/// Load `PawnIOLib.dll` strictly from `%ProgramFiles%\PawnIO\PawnIOLib.dll` with restricted
/// search directories (`LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32`).
pub unsafe fn load_pawnio_lib() -> *mut c_void {
    let Some(pf) = program_files_dir() else {
        return ptr::null_mut();
    };
    let dll_path = pf.join("PawnIO").join("PawnIOLib.dll");
    if !dll_path.is_absolute() || !dll_path.is_file() {
        return ptr::null_mut();
    }
    let Some(s) = dll_path.to_str() else {
        return ptr::null_mut();
    };
    let w = wide_z(s);
    LoadLibraryExW(
        w.as_ptr(),
        ptr::null_mut(),
        LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
    )
}

/// Locate a PawnIO module strictly inside `%ProgramFiles%\PawnIO\modules` or `%ProgramFiles%\PawnIO`.
pub fn find_pawnio_module(name: &str) -> Option<PathBuf> {
    if name.is_empty() || name.contains('/') || name.contains('\\') || name.contains("..") {
        return None;
    }
    let base = program_files_dir()?.join("PawnIO");
    [base.join("modules"), base]
        .into_iter()
        .map(|d| d.join(name))
        .find(|p| p.is_absolute() && p.is_file())
}

/// Official signed PawnIO module names used by DeepRust.
pub const PAWNIO_MODULES: &[&str] = &["AMDFamily17.bin", "IntelMSR.bin", "LpcIO.bin"];
const MAX_PAWNIO_MODULE_BYTES: u64 = 1024 * 1024;

/// Directories used by DeepRust <= v0.3.x for PawnIO modules.
/// Never loaded from directly; inspected only to offer explicit user-initiated migration.
fn legacy_pawnio_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(pd) = std::env::var_os("ProgramData")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        dirs.push(pd.join("deeprust").join("pawnio"));
    }
    if let Some(ad) = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        dirs.push(ad.join("DeepRust").join("pawnio"));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(p) = exe.parent().filter(|p| p.is_absolute()) {
            dirs.push(p.join("pawnio"));
        }
    }
    dirs
}

fn is_valid_legacy_module(path: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    !meta.file_type().is_symlink()
        && meta.is_file()
        && meta.len() > 0
        && meta.len() <= MAX_PAWNIO_MODULE_BYTES
}

fn host_cpu_pawnio_module() -> Option<&'static str> {
    #[cfg(target_arch = "x86_64")]
    {
        let res = core::arch::x86_64::__cpuid(0);
        let mut vendor = [0u8; 12];
        vendor[0..4].copy_from_slice(&res.ebx.to_le_bytes());
        vendor[4..8].copy_from_slice(&res.edx.to_le_bytes());
        vendor[8..12].copy_from_slice(&res.ecx.to_le_bytes());
        if &vendor == b"AuthenticAMD" {
            Some("AMDFamily17.bin")
        } else if &vendor == b"GenuineIntel" {
            Some("IntelMSR.bin")
        } else {
            None
        }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        None
    }
}

pub fn detect_pawnio_setup_for_cpu_in(
    pawnio_dir: &Path,
    legacy_dirs: &[PathBuf],
    required_cpu_module: Option<&str>,
) -> crate::fan_control::PawnIoSetupState {
    use crate::fan_control::PawnIoSetupState;

    if !pawnio_dir.join("PawnIOLib.dll").is_file() {
        return PawnIoSetupState::DllMissing;
    }
    let mod_dir = pawnio_dir.join("modules");
    let has_module = |name: &str| mod_dir.join(name).is_file() || pawnio_dir.join(name).is_file();
    let has_lpc = has_module("LpcIO.bin");
    let has_cpu = required_cpu_module.is_none_or(has_module);
    if has_lpc && has_cpu {
        return PawnIoSetupState::Ready;
    }
    let missing_lpc = !has_lpc;
    let missing_cpu = required_cpu_module.filter(|m| !has_module(m));
    for dir in legacy_dirs {
        let Ok(dmeta) = std::fs::symlink_metadata(dir) else {
            continue;
        };
        if dmeta.file_type().is_symlink() || !dmeta.is_dir() {
            continue;
        }
        let mut files = Vec::new();
        for &name in PAWNIO_MODULES {
            if !has_module(name) && is_valid_legacy_module(&dir.join(name)) {
                files.push(name.to_string());
            }
        }
        let provides_lpc = missing_lpc && files.iter().any(|f| f == "LpcIO.bin");
        let provides_cpu = missing_cpu.is_some_and(|m| files.iter().any(|f| f == m));
        if provides_lpc || provides_cpu {
            return PawnIoSetupState::LegacyModulesFound {
                from: dir.clone(),
                files,
            };
        }
    }
    PawnIoSetupState::ModulesMissing
}

#[cfg(test)]
pub fn detect_pawnio_setup_in(
    pawnio_dir: &Path,
    legacy_dirs: &[PathBuf],
) -> crate::fan_control::PawnIoSetupState {
    detect_pawnio_setup_for_cpu_in(pawnio_dir, legacy_dirs, None)
}

pub fn detect_pawnio_setup() -> crate::fan_control::PawnIoSetupState {
    let Some(pf) = program_files_dir() else {
        return crate::fan_control::PawnIoSetupState::DllMissing;
    };
    detect_pawnio_setup_for_cpu_in(
        &pf.join("PawnIO"),
        &legacy_pawnio_dirs(),
        host_cpu_pawnio_module(),
    )
}

pub fn migrate_legacy_pawnio_modules_in(
    pawnio_dir: &Path,
    legacy_dirs: &[PathBuf],
) -> Result<usize, String> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

    let mod_dir = pawnio_dir.join("modules");
    std::fs::create_dir_all(&mod_dir)
        .map_err(|e| format!("failed to create {}: {e}", mod_dir.display()))?;

    let mut copied = 0usize;
    let mut last_err: Option<String> = None;
    for dir in legacy_dirs {
        let Ok(dmeta) = std::fs::symlink_metadata(dir) else {
            continue;
        };
        if dmeta.file_type().is_symlink() || !dmeta.is_dir() {
            continue;
        }
        for &name in PAWNIO_MODULES {
            let dest = mod_dir.join(name);
            if dest.is_file() || pawnio_dir.join(name).is_file() {
                continue;
            }
            let src = dir.join(name);
            if !is_valid_legacy_module(&src) {
                continue;
            }
            let data = match std::fs::read(&src) {
                Ok(b) if !b.is_empty() && (b.len() as u64) <= MAX_PAWNIO_MODULE_BYTES => b,
                Ok(_) => continue,
                Err(e) => {
                    last_err = Some(format!("failed to read {}: {e}", src.display()));
                    continue;
                }
            };
            let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let tmp = mod_dir.join(format!(".{name}.{}.{seq}.tmp", std::process::id()));
            let write_res = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp)
                .and_then(|mut f| {
                    f.write_all(&data)?;
                    f.sync_all()
                });
            if let Err(e) = write_res {
                let _ = std::fs::remove_file(&tmp);
                return Err(format!("failed to write {}: {e}", dest.display()));
            }
            if let Err(e) = std::fs::rename(&tmp, &dest) {
                let _ = std::fs::remove_file(&tmp);
                return Err(format!("failed to install {}: {e}", dest.display()));
            }
            copied += 1;
        }
    }

    if copied == 0 {
        if let Some(err) = last_err {
            return Err(err);
        }
    }
    Ok(copied)
}

pub fn migrate_legacy_pawnio_modules() -> Result<usize, String> {
    let pf = program_files_dir().ok_or_else(|| "ProgramFiles path unavailable".to_string())?;
    migrate_legacy_pawnio_modules_in(&pf.join("PawnIO"), &legacy_pawnio_dirs())
}

// ---------------------------------------------------------------------------
// Strict named Win32 mutex guard
// ---------------------------------------------------------------------------

pub struct ScopedMutex(*mut c_void, bool);

impl ScopedMutex {
    pub fn lock(handle: *mut c_void, timeout_ms: u32) -> Self {
        if handle.is_null() {
            return Self(ptr::null_mut(), false);
        }
        let rc = unsafe { WaitForSingleObject(handle, timeout_ms) };
        let acquired = rc == WAIT_OBJECT_0 || rc == WAIT_ABANDONED;
        Self(handle, acquired)
    }

    pub fn try_lock(handle: *mut c_void) -> Self {
        Self::lock(handle, 0)
    }

    pub fn lock_with_deadline(handle: *mut c_void, total_ms: u32, step_ms: u32) -> Self {
        if handle.is_null() {
            return Self(ptr::null_mut(), false);
        }
        let step = step_ms.max(1);
        let deadline = Instant::now() + Duration::from_millis(u64::from(total_ms));
        loop {
            let now = Instant::now();
            let remain_ms = deadline
                .saturating_duration_since(now)
                .as_millis()
                .min(u128::from(step)) as u32;
            let rc = unsafe { WaitForSingleObject(handle, remain_ms) };
            if rc == WAIT_OBJECT_0 || rc == WAIT_ABANDONED {
                return Self(handle, true);
            }
            if rc != WAIT_TIMEOUT || Instant::now() >= deadline {
                return Self(handle, false);
            }
        }
    }

    /// Returns `true` only when the mutex handle is valid and ownership was actually acquired.
    pub fn is_acquired(&self) -> bool {
        !self.0.is_null() && self.1
    }
}

impl Drop for ScopedMutex {
    fn drop(&mut self) {
        if self.1 && !self.0.is_null() {
            unsafe {
                ReleaseMutex(self.0);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Registry, SMBIOS, and fallback GPU helpers
// ---------------------------------------------------------------------------

pub fn reg_read_string(sub_key: &str, value_name: &str) -> Option<String> {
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
        if rc != 0 || len == 0 || len > MAX_REG_BYTES || (vtype != REG_SZ && vtype != REG_EXPAND_SZ)
        {
            RegCloseKey(key);
            return None;
        }
        let mut raw = vec![0u8; len as usize];
        let mut vtype2 = 0u32;
        let rc2 = RegQueryValueExW(
            key,
            vn.as_ptr(),
            ptr::null_mut(),
            &mut vtype2,
            raw.as_mut_ptr(),
            &mut len,
        );
        RegCloseKey(key);
        if rc2 != 0 || (vtype2 != REG_SZ && vtype2 != REG_EXPAND_SZ) || (len as usize) > raw.len() {
            return None;
        }
        let byte_len = (len as usize).min(raw.len());
        let u16_len = byte_len / 2;
        let mut w = Vec::with_capacity(u16_len);
        for &[lo, hi] in raw[..u16_len * 2].as_chunks::<2>().0 {
            w.push(u16::from_le_bytes([lo, hi]));
        }
        let s = utf16_trimmed(&w);
        (!s.is_empty()).then_some(s)
    }
}

pub fn reg_read_dword(sub_key: &str, value_name: &str) -> Option<u32> {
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

pub fn read_smbios_raw() -> Vec<u8> {
    unsafe {
        let needed = GetSystemFirmwareTable(RSMB_PROVIDER, 0, ptr::null_mut(), 0);
        if !(8..=16 * 1024 * 1024).contains(&needed) {
            return Vec::new();
        }
        let mut buf = vec![0u8; needed as usize];
        let got =
            GetSystemFirmwareTable(RSMB_PROVIDER, 0, buf.as_mut_ptr().cast::<c_void>(), needed);
        if got < 8 || got as usize > buf.len() {
            return Vec::new();
        }
        buf.truncate(got as usize);
        buf
    }
}

pub fn read_cpu_name() -> String {
    reg_read_string(
        r"HARDWARE\DESCRIPTION\System\CentralProcessor\0",
        "ProcessorNameString",
    )
    .unwrap_or_default()
}

pub fn read_ram_speed_mhz() -> u32 {
    let raw = read_smbios_raw();
    let table = crate::sysinfo::strip_windows_smbios_header(&raw);
    crate::sysinfo::smbios_ram_speed_mhz(table)
}

pub fn enum_gpu_names() -> Vec<String> {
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
            if !names
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(&name))
            {
                names.push(name);
            }
        }
    }
    names
}

// ---------------------------------------------------------------------------
// PawnIO types & shared LpcIO Super I/O session
// ---------------------------------------------------------------------------

pub type PawnOpenFn = unsafe extern "system" fn(*mut *mut c_void) -> i32;
pub type PawnLoadFn = unsafe extern "system" fn(*mut c_void, *const u8, usize) -> i32;
pub type PawnExecFn = unsafe extern "system" fn(
    *mut c_void,
    *const c_char,
    *const u64,
    usize,
    *mut u64,
    usize,
    *mut usize,
) -> i32;
pub type PawnCloseFn = unsafe extern "system" fn(*mut c_void) -> i32;

pub struct SharedLpcIo {
    lock: Mutex<LpcIoInner>,
    pub hwm_base: u16,
    pub chip_kind: SuperIoKind,
    pub chip_id_full: u16,
    pub chip_name: &'static str,
    pub fan_count: usize,
    pub pwm_count: usize,
}

struct LpcIoInner {
    lib: *mut c_void,
    handle: *mut c_void,
    isa_mutex: *mut c_void,
    exec: PawnExecFn,
    close: PawnCloseFn,
}

// SAFETY: `lib`, `handle`, and `isa_mutex` are protected by `SharedLpcIo::lock`, and all
// Super I/O accesses acquire the named `Global\Access_ISABUS.HTP.Method` mutex.
unsafe impl Send for LpcIoInner {}

impl Drop for LpcIoInner {
    fn drop(&mut self) {
        unsafe {
            if !self.isa_mutex.is_null() {
                CloseHandle(self.isa_mutex as isize);
            }
            if !self.handle.is_null() {
                let _ = (self.close)(self.handle);
            }
            if !self.lib.is_null() {
                FreeLibrary(self.lib);
            }
        }
    }
}

impl LpcIoInner {
    unsafe fn exec_n(&self, fn_name: &[u8], args: &[u64], want_out: bool) -> Option<u64> {
        let mut out = 0u64;
        let mut ret = 0usize;
        let in_ptr = if args.is_empty() {
            ptr::null()
        } else {
            args.as_ptr()
        };
        let out_ptr = if want_out { &mut out } else { ptr::null_mut() };
        let rc = (self.exec)(
            self.handle,
            fn_name.as_ptr() as *const c_char,
            in_ptr,
            args.len(),
            out_ptr,
            usize::from(want_out),
            &mut ret,
        );
        if rc == 0 {
            Some(out)
        } else {
            None
        }
    }

    unsafe fn pio_inb(&self, port: u16) -> Option<u8> {
        self.exec_n(b"ioctl_pio_inb\0", &[port as u64], true)
            .map(|v| (v & 0xFF) as u8)
    }

    unsafe fn pio_outb(&self, port: u16, val: u8) -> bool {
        self.exec_n(b"ioctl_pio_outb\0", &[port as u64, val as u64], false)
            .is_some()
    }

    unsafe fn sio_inb(&self, reg: u8) -> Option<u8> {
        self.exec_n(b"ioctl_superio_inb\0", &[reg as u64], true)
            .map(|v| (v & 0xFF) as u8)
    }

    unsafe fn sio_outb(&self, reg: u8, val: u8) {
        let _ = self.exec_n(b"ioctl_superio_outb\0", &[reg as u64, val as u64], false);
    }

    unsafe fn select_bank(&self, addr: u16, data: u16, bank: u8) -> bool {
        self.pio_outb(addr, 0x4E) && self.pio_outb(data, bank)
    }

    unsafe fn read_reg(&self, addr: u16, data: u16, reg: u8) -> Option<u8> {
        if !self.pio_outb(addr, reg) {
            return None;
        }
        self.pio_inb(data)
    }

    unsafe fn write_reg(&self, addr: u16, data: u16, reg: u8, val: u8) -> bool {
        self.pio_outb(addr, reg) && self.pio_outb(data, val)
    }

    unsafe fn read_ec_byte(&self, hwm_base: u16, reg: u16) -> Option<u8> {
        let page_port = hwm_base + 4;
        let idx_port = hwm_base + 5;
        let data_port = hwm_base + 6;
        // NCT6683/6686/6687 EC access protocol (`drivers/hwmon/nct6683.c`).
        if !self.pio_outb(page_port, 0xFF)
            || !self.pio_outb(page_port, (reg >> 8) as u8)
            || !self.pio_outb(idx_port, (reg & 0xFF) as u8)
        {
            return None;
        }
        self.pio_inb(data_port)
    }

    unsafe fn probe_superio(&self) -> Option<(u16, crate::fan_control::SuperIoChipInfo)> {
        self.probe_nuvoton().or_else(|| self.probe_ite())
    }

    unsafe fn probe_nuvoton(&self) -> Option<(u16, crate::fan_control::SuperIoChipInfo)> {
        for (slot, port) in [(0u64, 0x2Eu16), (1u64, 0x4Eu16)] {
            if self
                .exec_n(b"ioctl_select_slot\0", &[slot], false)
                .is_none()
            {
                continue;
            }
            // Nuvoton/Winbond extended function entry sequence.
            if !self.pio_outb(port, 0x87) || !self.pio_outb(port, 0x87) {
                continue;
            }
            let hi = self.sio_inb(0x20).unwrap_or(0);
            let lo = self.sio_inb(0x21).unwrap_or(0);
            if let Some(info) = crate::fan_control::classify_nuvoton_chip(hi, lo) {
                let bar = if self.exec_n(b"ioctl_find_bars\0", &[], false).is_some() {
                    self.sio_outb(0x07, 0x0B); // LDN 0x0B = Hardware Monitor / EC
                    let b_hi = self.sio_inb(0x60).unwrap_or(0) as u16;
                    let b_lo = self.sio_inb(0x61).unwrap_or(0) as u16;
                    ((b_hi << 8) | b_lo) & 0xFFF8
                } else {
                    0
                };
                let _ = self.pio_outb(port, 0xAA);
                if bar >= 0x100 {
                    return Some((bar, info));
                }
                continue;
            }
            let _ = self.pio_outb(port, 0xAA);
        }
        None
    }

    unsafe fn probe_ite(&self) -> Option<(u16, crate::fan_control::SuperIoChipInfo)> {
        for (slot, port, seq) in [
            (0u64, 0x2Eu16, [0x87u8, 0x01, 0x55, 0x55]),
            (1u64, 0x4Eu16, [0x87u8, 0x01, 0x55, 0xAA]),
        ] {
            if self
                .exec_n(b"ioctl_select_slot\0", &[slot], false)
                .is_none()
            {
                continue;
            }
            // ITE MB PnP entry sequence (`drivers/hwmon/it87.c` / LibreHardwareMonitor).
            if seq.iter().any(|&b| !self.pio_outb(port, b)) {
                continue;
            }
            let hi = self.sio_inb(0x20).unwrap_or(0);
            let lo = self.sio_inb(0x21).unwrap_or(0);
            if let Some(info) = crate::fan_control::classify_ite_chip(hi, lo) {
                let bar = if self.exec_n(b"ioctl_find_bars\0", &[], false).is_some() {
                    self.sio_outb(0x07, 0x04); // LDN 0x04 = Environment Controller
                    let b_hi = self.sio_inb(0x60).unwrap_or(0) as u16;
                    let b_lo = self.sio_inb(0x61).unwrap_or(0) as u16;
                    ((b_hi << 8) | b_lo) & 0xFFF8
                } else {
                    0
                };
                self.sio_outb(0x02, 0x02); // Exit ITE MB PnP config mode.
                if bar >= 0x100 {
                    return Some((bar, info));
                }
                continue;
            }
            if hi != 0x00 && hi != 0xFF {
                self.sio_outb(0x02, 0x02);
            }
        }
        None
    }
}

/// Safe synchronous accessor passed into `SharedLpcIo::with_locked` closures while both the
/// intra-process mutex and `Global\Access_ISABUS.HTP.Method` are held.
pub struct LpcIoAccess<'a> {
    inner: &'a LpcIoInner,
    pub hwm_base: u16,
    pub addr: u16,
    pub data: u16,
}

impl<'a> LpcIoAccess<'a> {
    pub fn select_bank(&self, bank: u8) -> bool {
        unsafe { self.inner.select_bank(self.addr, self.data, bank) }
    }

    pub fn read_reg(&self, reg: u8) -> Option<u8> {
        unsafe { self.inner.read_reg(self.addr, self.data, reg) }
    }

    pub fn write_reg(&self, reg: u8, val: u8) -> bool {
        unsafe { self.inner.write_reg(self.addr, self.data, reg, val) }
    }

    pub fn read_ec_byte(&self, reg: u16) -> Option<u8> {
        unsafe { self.inner.read_ec_byte(self.hwm_base, reg) }
    }
}

pub enum LpcIoOpenError {
    ModuleNotFound,
    ModuleReadFailed(PathBuf),
    ModuleEmpty,
    DllNotFound,
    MissingExports,
    AccessDenied,
    OpenFailed(i32),
    ModuleLoadFailed,
    MutexUnavailable(bool),
    NoSupportedChip,
}

static SHARED_LPCIO: Mutex<Option<Weak<SharedLpcIo>>> = Mutex::new(None);

impl SharedLpcIo {
    /// Open or reuse the single shared `LpcIO.bin` Super I/O session in this process.
    pub fn open_shared() -> Result<Arc<Self>, LpcIoOpenError> {
        let mut slot = SHARED_LPCIO.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = slot.as_ref().and_then(Weak::upgrade) {
            return Ok(existing);
        }

        let mod_path = find_pawnio_module("LpcIO.bin").ok_or(LpcIoOpenError::ModuleNotFound)?;
        let blob = std::fs::read(&mod_path)
            .map_err(|_| LpcIoOpenError::ModuleReadFailed(mod_path.clone()))?;
        if blob.is_empty() {
            return Err(LpcIoOpenError::ModuleEmpty);
        }

        unsafe {
            let lib = load_pawnio_lib();
            if lib.is_null() {
                return Err(LpcIoOpenError::DllNotFound);
            }

            let (Some(open), Some(load), Some(exec), Some(close)) = (
                load_sym::<PawnOpenFn>(lib, b"pawnio_open\0"),
                load_sym::<PawnLoadFn>(lib, b"pawnio_load\0"),
                load_sym::<PawnExecFn>(lib, b"pawnio_execute\0"),
                load_sym::<PawnCloseFn>(lib, b"pawnio_close\0"),
            ) else {
                FreeLibrary(lib);
                return Err(LpcIoOpenError::MissingExports);
            };

            let mut handle: *mut c_void = ptr::null_mut();
            let hr = open(&mut handle);
            if hr != 0 || handle.is_null() {
                FreeLibrary(lib);
                if hr == E_ACCESSDENIED {
                    return Err(LpcIoOpenError::AccessDenied);
                }
                return Err(LpcIoOpenError::OpenFailed(hr));
            }

            if load(handle, blob.as_ptr(), blob.len()) != 0 {
                let _ = close(handle);
                FreeLibrary(lib);
                return Err(LpcIoOpenError::ModuleLoadFailed);
            }

            let mtx_name = wide_z(ISA_MUTEX_NAME);
            let isa_mutex = CreateMutexW(ptr::null_mut(), 0, mtx_name.as_ptr());
            if isa_mutex.is_null() {
                let needs_admin = GetLastError() == ERROR_ACCESS_DENIED;
                let _ = close(handle);
                FreeLibrary(lib);
                return Err(LpcIoOpenError::MutexUnavailable(needs_admin));
            }

            let inner = LpcIoInner {
                lib,
                handle,
                isa_mutex,
                exec,
                close,
            };

            let probe = {
                let guard = ScopedMutex::lock(inner.isa_mutex, 150);
                if !guard.is_acquired() {
                    None
                } else {
                    inner.probe_superio()
                }
            };
            let Some((hwm_base, info)) = probe else {
                drop(inner);
                return Err(LpcIoOpenError::NoSupportedChip);
            };

            let shared = Arc::new(Self {
                lock: Mutex::new(inner),
                hwm_base,
                chip_kind: info.kind,
                chip_id_full: info.chip_id,
                chip_name: info.name,
                fan_count: info.fan_count,
                pwm_count: info.pwm_count,
            });
            *slot = Some(Arc::downgrade(&shared));
            Ok(shared)
        }
    }

    /// Acquire the intra-process lock and `Global\Access_ISABUS.HTP.Method`, run `f`, and
    /// restore the previously selected bank before unlocking. Returns `None` if either lock
    /// could not be acquired within `timeout_ms`.
    pub fn with_locked<R>(
        &self,
        timeout_ms: u32,
        step_ms: u32,
        f: impl FnOnce(&LpcIoAccess<'_>) -> R,
    ) -> Option<R> {
        let inner = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let guard = if step_ms == 0 {
            ScopedMutex::lock(inner.isa_mutex, timeout_ms)
        } else {
            ScopedMutex::lock_with_deadline(inner.isa_mutex, timeout_ms, step_ms)
        };
        if !guard.is_acquired() {
            return None;
        }
        let access = LpcIoAccess {
            inner: &inner,
            hwm_base: self.hwm_base,
            addr: self.hwm_base + 5,
            data: self.hwm_base + 6,
        };
        // Only Nuvoton NCT677x/NCT679x use register 0x4E for bank selection.
        // On ITE chips, 0x4E is FAN6_MIN_LO — never touch it!
        let old_bank = (self.chip_kind == SuperIoKind::NuvotonNct677x)
            .then(|| access.read_reg(0x4E))
            .flatten();
        let result = f(&access);
        if let Some(b) = old_bank {
            let _ = access.select_bank(b);
        }
        Some(result)
    }

    /// Non-blocking variant for panic hooks (never deadlocks if a panic fired mid-transaction).
    pub fn try_with_locked<R>(&self, f: impl FnOnce(&LpcIoAccess<'_>) -> R) -> Option<R> {
        let inner = self.lock.try_lock().ok()?;
        let guard = ScopedMutex::try_lock(inner.isa_mutex);
        if !guard.is_acquired() {
            return None;
        }
        let access = LpcIoAccess {
            inner: &inner,
            hwm_base: self.hwm_base,
            addr: self.hwm_base + 5,
            data: self.hwm_base + 6,
        };
        let old_bank = (self.chip_kind == SuperIoKind::NuvotonNct677x)
            .then(|| access.read_reg(0x4E))
            .flatten();
        let result = f(&access);
        if let Some(b) = old_bank {
            let _ = access.select_bank(b);
        }
        Some(result)
    }

    /// Read live RPMs for the detected Super I/O chip (Nuvoton NCT677x/NCT679x, Nuvoton
    /// NCT6683D/6686D/6687D, or ITE IT86xx/IT87xx) using the shared mutex + handle.
    pub fn read_rpms(
        &self,
        timeout_ms: u32,
        last_good: &mut [u32; MAX_NUVOTON_FANS],
        miss_count: &mut [u8; MAX_NUVOTON_FANS],
    ) -> Option<[u32; MAX_NUVOTON_FANS]> {
        self.with_locked(timeout_ms, 0, |io| {
            let mut rpms = [0u32; MAX_NUVOTON_FANS];
            let count = self.fan_count.min(MAX_NUVOTON_FANS);
            match self.chip_kind {
                SuperIoKind::NuvotonNct677x => {
                    if !io.select_bank(4) {
                        return rpms;
                    }
                    for (i, slot) in rpms.iter_mut().enumerate().take(count) {
                        let reg_hi = 0xC0 + (i as u8) * 2;
                        let reg_lo = reg_hi + 1;
                        let hi = io.read_reg(reg_hi);
                        let lo = io.read_reg(reg_lo);
                        *slot = match (hi, lo) {
                            (Some(0xFF), Some(0xFF)) | (None, _) | (_, None) => {
                                miss_count[i] = miss_count[i].saturating_add(1);
                                if miss_count[i] <= 2 {
                                    last_good[i]
                                } else {
                                    0
                                }
                            }
                            (Some(h), Some(l)) => {
                                let raw = crate::fan_control::nuvoton_rpm_raw(h, l);
                                last_good[i] = raw;
                                miss_count[i] = 0;
                                raw
                            }
                        };
                    }
                }
                SuperIoKind::NuvotonNct668x => {
                    // Sequential read from 0x140 upward avoids NCT6687D isolated-read zeros.
                    let mut raw_bytes = [None; MAX_NUVOTON_FANS * 2];
                    for (idx, b) in raw_bytes.iter_mut().enumerate().take(count * 2) {
                        *b = io.read_ec_byte(
                            crate::fan_control::NCT668X_REG_FAN_RPM_BASE + idx as u16,
                        );
                    }
                    for (i, slot) in rpms.iter_mut().enumerate().take(count) {
                        *slot = match (raw_bytes[i * 2], raw_bytes[i * 2 + 1]) {
                            (Some(0xFF), Some(0xFF)) | (None, _) | (_, None) => {
                                miss_count[i] = miss_count[i].saturating_add(1);
                                if miss_count[i] <= 2 {
                                    last_good[i]
                                } else {
                                    0
                                }
                            }
                            (Some(h), Some(l)) => {
                                let raw = crate::fan_control::nuvoton_rpm_raw(h, l);
                                last_good[i] = raw;
                                miss_count[i] = 0;
                                raw
                            }
                        };
                    }
                }
                SuperIoKind::Ite => {
                    let ite_count = count.min(crate::fan_control::MAX_ITE_FANS);
                    for (i, slot) in rpms.iter_mut().enumerate().take(ite_count) {
                        let lo = io.read_reg(crate::fan_control::ITE_REG_FAN[i]);
                        let hi = io.read_reg(crate::fan_control::ITE_REG_FANX[i]);
                        *slot = match (lo, hi) {
                            (None, _) | (_, None) => {
                                miss_count[i] = miss_count[i].saturating_add(1);
                                if miss_count[i] <= 2 {
                                    last_good[i]
                                } else {
                                    0
                                }
                            }
                            (Some(l), Some(h)) => {
                                let raw = crate::fan_control::ite_fan16_rpm(l, h);
                                last_good[i] = raw;
                                miss_count[i] = 0;
                                raw
                            }
                        };
                    }
                }
            }
            rpms
        })
    }
}

#[cfg(test)]
mod pawnio_setup_tests {
    use super::*;
    use crate::fan_control::PawnIoSetupState;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn detect_and_migrate_allowlisted_modules_only() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "deeprust_pawnio_test_{}_{}",
            std::process::id(),
            nanos
        ));
        let pf_pawnio = root.join("pf_pawnio");
        let legacy = root.join("legacy");
        let _ = std::fs::create_dir_all(&pf_pawnio);
        let _ = std::fs::create_dir_all(&legacy);

        assert_eq!(
            detect_pawnio_setup_in(&pf_pawnio, std::slice::from_ref(&legacy)),
            PawnIoSetupState::DllMissing
        );

        std::fs::write(pf_pawnio.join("PawnIOLib.dll"), b"dll").unwrap();
        assert_eq!(
            detect_pawnio_setup_in(&pf_pawnio, std::slice::from_ref(&legacy)),
            PawnIoSetupState::ModulesMissing
        );

        std::fs::write(legacy.join("LpcIO.bin"), b"lpc").unwrap();
        std::fs::write(legacy.join("AMDFamily17.bin"), b"amd").unwrap();
        std::fs::write(legacy.join("evil.bin"), b"nope").unwrap();
        std::fs::write(legacy.join("COPYING"), b"gpl").unwrap();

        match detect_pawnio_setup_in(&pf_pawnio, std::slice::from_ref(&legacy)) {
            PawnIoSetupState::LegacyModulesFound { from, files } => {
                assert_eq!(from, legacy);
                assert!(files.contains(&"LpcIO.bin".to_string()));
                assert!(files.contains(&"AMDFamily17.bin".to_string()));
                assert!(!files.contains(&"evil.bin".to_string()));
            }
            other => panic!("unexpected state: {other:?}"),
        }

        let count = migrate_legacy_pawnio_modules_in(&pf_pawnio, std::slice::from_ref(&legacy))
            .expect("migrate");
        assert_eq!(count, 2);
        assert!(pf_pawnio.join("modules").join("LpcIO.bin").is_file());
        assert!(pf_pawnio.join("modules").join("AMDFamily17.bin").is_file());
        assert!(!pf_pawnio.join("modules").join("evil.bin").exists());
        assert!(!pf_pawnio.join("modules").join("COPYING").exists());
        assert_eq!(
            detect_pawnio_setup_in(&pf_pawnio, std::slice::from_ref(&legacy)),
            PawnIoSetupState::Ready
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn detect_requires_host_cpu_module_when_specified() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "deeprust_pawnio_cpu_test_{}_{}",
            std::process::id(),
            nanos
        ));
        let pf_pawnio = root.join("pf_pawnio");
        let mod_dir = pf_pawnio.join("modules");
        let legacy = root.join("legacy");
        std::fs::create_dir_all(&mod_dir).unwrap();
        std::fs::create_dir_all(&legacy).unwrap();

        std::fs::write(pf_pawnio.join("PawnIOLib.dll"), b"dll").unwrap();
        std::fs::write(mod_dir.join("LpcIO.bin"), b"lpc").unwrap();

        // Missing CPU module and not present in legacy dir -> ModulesMissing.
        assert_eq!(
            detect_pawnio_setup_for_cpu_in(
                &pf_pawnio,
                std::slice::from_ref(&legacy),
                Some("IntelMSR.bin"),
            ),
            PawnIoSetupState::ModulesMissing
        );

        // Present in legacy dir -> LegacyModulesFound with only missing allowlisted modules.
        std::fs::write(legacy.join("IntelMSR.bin"), b"msr").unwrap();
        match detect_pawnio_setup_for_cpu_in(
            &pf_pawnio,
            std::slice::from_ref(&legacy),
            Some("IntelMSR.bin"),
        ) {
            PawnIoSetupState::LegacyModulesFound { from, files } => {
                assert_eq!(from, legacy);
                assert_eq!(files, vec!["IntelMSR.bin".to_string()]);
            }
            other => panic!("unexpected state: {other:?}"),
        }

        // Installed in modules dir -> Ready.
        std::fs::write(mod_dir.join("IntelMSR.bin"), b"msr").unwrap();
        assert_eq!(
            detect_pawnio_setup_for_cpu_in(
                &pf_pawnio,
                std::slice::from_ref(&legacy),
                Some("IntelMSR.bin"),
            ),
            PawnIoSetupState::Ready
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
