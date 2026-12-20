//! Native zero-dependency Windows telemetry collector.
//!
//! Combines only documented public APIs via runtime `LoadLibraryW`/`GetProcAddress` FFI
//! (no external crates, no WMI/PowerShell spawns, no proprietary DeepCool dependencies):
//!
//! - **Win32 baseline** (`kernel32.dll`, `powrprof.dll`): CPU usage (`GetSystemTimes`),
//!   RAM usage (`GlobalMemoryStatusEx`), base CPU MHz (`CallNtPowerInformation`).
//! - **PDH** (`pdh.dll`, English counter names via `PdhAddEnglishCounterW`):
//!   real boost CPU frequency (`% Processor Performance` * `Processor Frequency / 100`)
//!   and optional 3D GPU utilization fallback when neither ADLX nor NVML is active.
//! - **AMD ADLX** (`amdadlx64.dll`): prefers discrete GPUs (`GPUTYPE_DISCRETE`), reads
//!   temperature, usage %, total board power (or GPU power), core clock MHz, and fan RPM.
//!   Prefer `ADLXInitializeWithIncompatibleDriver` directly (falling back to
//!   `ADLXInitialize` if absent) because `amdadlx64.dll` can return 0 GPUs on newer
//!   Adrenalin drivers under strict init and crashes on re-init after `ADLXTerminate`.
//! - **NVIDIA NVML** (`nvml.dll`): fallback when no discrete AMD GPU is available.
//! - **PawnIO** (optional runtime loader for `%ProgramFiles%\PawnIO\PawnIOLib.dll` plus
//!   user-installed `AMDFamily17.bin` or `IntelMSR.bin` — never bundled in DeepRust):
//!   reads Ryzen `Tctl/Tdie` (SMN `0x00059800`) + RAPL package power (`0xC0010299`/`0xC001029B`),
//!   or Intel DTS temperature (`0x1A2`/`0x1B1`) + RAPL package power (`0x606`/`0x611`).
//! - **HWiNFO Shared Memory v2** (`Global\HWiNFO_SENS_SM2`, optional): fills missing CPU
//!   temp/power, GPU metrics, motherboard/case fan RPMs, and digital PSU readings when
//!   HWiNFO is running with Shared Memory enabled.

use super::{DiskReading, FanReading, GpuReading, TelemetrySnapshot};
use std::ffi::{c_char, c_void};
use std::fs;
use std::mem::{self, MaybeUninit};
use std::path::PathBuf;
use std::ptr;
use std::time::Instant;

// ---------------------------------------------------------------------------
// Win32 FFI bindings
// ---------------------------------------------------------------------------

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

#[repr(C)]
struct MemoryBasicInformation {
    base_address: *mut c_void,
    allocation_base: *mut c_void,
    allocation_protect: u32,
    #[cfg(target_arch = "x86_64")]
    partition_id: u16,
    region_size: usize,
    state: u32,
    protect: u32,
    mem_type: u32,
}

const FILE_MAP_READ: u32 = 0x0004;
const SYNCHRONIZE: u32 = 0x0010_0000;
const WAIT_OBJECT_0: u32 = 0;
const WAIT_ABANDONED: u32 = 0x80;

#[link(name = "kernel32")]
extern "system" {
    fn GetSystemTimes(
        idle: *mut FileTime,
        kernel: *mut FileTime,
        user: *mut FileTime,
    ) -> i32;
    fn GlobalMemoryStatusEx(buf: *mut MemoryStatusEx) -> i32;
    fn LoadLibraryW(name: *const u16) -> *mut c_void;
    fn FreeLibrary(module: *mut c_void) -> i32;
    fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *mut c_void;
    fn OpenFileMappingW(desired_access: u32, inherit: i32, name: *const u16) -> *mut c_void;
    fn MapViewOfFile(
        mapping: *mut c_void,
        desired_access: u32,
        offset_high: u32,
        offset_low: u32,
        bytes: usize,
    ) -> *const c_void;
    fn UnmapViewOfFile(addr: *const c_void) -> i32;
    fn VirtualQuery(
        addr: *const c_void,
        buf: *mut MemoryBasicInformation,
        len: usize,
    ) -> usize;
    fn CreateMutexW(attrs: *mut c_void, initial_owner: i32, name: *const u16) -> *mut c_void;
    fn OpenMutexW(desired_access: u32, inherit: i32, name: *const u16) -> *mut c_void;
    fn WaitForSingleObject(handle: *mut c_void, ms: u32) -> u32;
    fn ReleaseMutex(handle: *mut c_void) -> i32;
    fn CloseHandle(handle: isize) -> i32;
    fn GetLogicalDrives() -> u32;
    fn GetDriveTypeW(root_path: *const u16) -> u32;
    fn GetDiskFreeSpaceExW(
        dir_name: *const u16,
        free_bytes_available: *mut u64,
        total_number_of_bytes: *mut u64,
        total_number_of_free_bytes: *mut u64,
    ) -> i32;
    fn GetSystemFirmwareTable(
        provider: u32,
        id: u32,
        buf: *mut c_void,
        buf_size: u32,
    ) -> u32;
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

#[repr(C)]
struct DisplayDeviceW {
    cb: u32,
    device_name: [u16; 32],
    device_string: [u16; 128],
    state_flags: u32,
    device_id: [u16; 128],
    device_key: [u16; 128],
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

fn wide_z(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn load_lib(name: &str) -> *mut c_void {
    let w = wide_z(name);
    LoadLibraryW(w.as_ptr())
}

unsafe fn load_sym<T: Copy>(lib: *mut c_void, name: &[u8]) -> Option<T> {
    debug_assert_eq!(name.last().copied(), Some(0));
    let ptr = GetProcAddress(lib, name.as_ptr() as *const c_char);
    if ptr.is_null() {
        return None;
    }
    Some(mem::transmute_copy::<*mut c_void, T>(&ptr))
}

struct ScopedMutex(*mut c_void, bool);

impl ScopedMutex {
    fn lock(handle: *mut c_void, timeout_ms: u32) -> Self {
        if handle.is_null() {
            return Self(ptr::null_mut(), false);
        }
        let rc = unsafe { WaitForSingleObject(handle, timeout_ms) };
        let acquired = rc == WAIT_OBJECT_0 || rc == WAIT_ABANDONED;
        Self(handle, acquired)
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
// PDH (boost CPU MHz + optional 3D GPU usage fallback)
// ---------------------------------------------------------------------------

const PDH_FMT_DOUBLE: u32 = 0x0000_0200;
const PDH_MORE_DATA: u32 = 0x8000_07D2;

#[repr(C)]
struct PdhFmtCounterValue {
    c_status: u32,
    double_value: f64,
}

#[repr(C)]
struct PdhFmtCounterValueItemW {
    sz_name: *const u16,
    fmt_value: PdhFmtCounterValue,
}

type PdhOpenQueryWFn =
    unsafe extern "system" fn(*const u16, usize, *mut *mut c_void) -> u32;
type PdhAddEnglishCounterWFn =
    unsafe extern "system" fn(*mut c_void, *const u16, usize, *mut *mut c_void) -> u32;
type PdhCollectQueryDataFn = unsafe extern "system" fn(*mut c_void) -> u32;
type PdhGetFormattedCounterValueFn =
    unsafe extern "system" fn(*mut c_void, u32, *mut u32, *mut PdhFmtCounterValue) -> u32;
type PdhGetFormattedCounterArrayWFn =
    unsafe extern "system" fn(*mut c_void, u32, *mut u32, *mut u32, *mut c_void) -> u32;
type PdhCloseQueryFn = unsafe extern "system" fn(*mut c_void) -> u32;

struct PdhReader {
    lib: *mut c_void,
    query: *mut c_void,
    perf_counter: *mut c_void,
    freq_counter: *mut c_void,
    gpu_counter: *mut c_void,
    disk_read_counter: *mut c_void,
    disk_write_counter: *mut c_void,
    collect: PdhCollectQueryDataFn,
    get_val: PdhGetFormattedCounterValueFn,
    get_arr: Option<PdhGetFormattedCounterArrayWFn>,
    close: PdhCloseQueryFn,
    arr_buf: Vec<u8>,
}

struct PdhSample {
    cpu_mhz: Option<f32>,
    gpu_usage: Option<f32>,
    disk_read_mb_s: f32,
    disk_write_mb_s: f32,
}

impl PdhReader {
    fn new(want_gpu_usage: bool) -> Option<Self> {
        unsafe {
            let lib = load_lib("pdh.dll");
            if lib.is_null() {
                return None;
            }
            let (Some(open), Some(add), Some(collect), Some(get_val), Some(close)) = (
                load_sym::<PdhOpenQueryWFn>(lib, b"PdhOpenQueryW\0"),
                load_sym::<PdhAddEnglishCounterWFn>(lib, b"PdhAddEnglishCounterW\0"),
                load_sym::<PdhCollectQueryDataFn>(lib, b"PdhCollectQueryData\0"),
                load_sym::<PdhGetFormattedCounterValueFn>(lib, b"PdhGetFormattedCounterValue\0"),
                load_sym::<PdhCloseQueryFn>(lib, b"PdhCloseQuery\0"),
            ) else {
                FreeLibrary(lib);
                return None;
            };
            let get_arr =
                load_sym::<PdhGetFormattedCounterArrayWFn>(lib, b"PdhGetFormattedCounterArrayW\0");

            let mut query: *mut c_void = ptr::null_mut();
            if open(ptr::null(), 0, &mut query) != 0 || query.is_null() {
                FreeLibrary(lib);
                return None;
            }

            let mut perf_counter: *mut c_void = ptr::null_mut();
            let perf_path = wide_z(r"\Processor Information(_Total)\% Processor Performance");
            if add(query, perf_path.as_ptr(), 0, &mut perf_counter) != 0 {
                perf_counter = ptr::null_mut();
            }

            let mut freq_counter: *mut c_void = ptr::null_mut();
            let freq_path = wide_z(r"\Processor Information(_Total)\Processor Frequency");
            if add(query, freq_path.as_ptr(), 0, &mut freq_counter) != 0 {
                freq_counter = ptr::null_mut();
            }

            let mut gpu_counter: *mut c_void = ptr::null_mut();
            if want_gpu_usage && get_arr.is_some() {
                let gpu_path = wide_z(r"\GPU Engine(*)\Utilization Percentage");
                if add(query, gpu_path.as_ptr(), 0, &mut gpu_counter) != 0 {
                    gpu_counter = ptr::null_mut();
                }
            }

            let mut disk_read_counter: *mut c_void = ptr::null_mut();
            let dr_path = wide_z(r"\PhysicalDisk(_Total)\Disk Read Bytes/sec");
            if add(query, dr_path.as_ptr(), 0, &mut disk_read_counter) != 0 {
                disk_read_counter = ptr::null_mut();
            }

            let mut disk_write_counter: *mut c_void = ptr::null_mut();
            let dw_path = wide_z(r"\PhysicalDisk(_Total)\Disk Write Bytes/sec");
            if add(query, dw_path.as_ptr(), 0, &mut disk_write_counter) != 0 {
                disk_write_counter = ptr::null_mut();
            }

            if perf_counter.is_null()
                && freq_counter.is_null()
                && gpu_counter.is_null()
                && disk_read_counter.is_null()
                && disk_write_counter.is_null()
            {
                close(query);
                FreeLibrary(lib);
                return None;
            }

            // Prime first baseline sample (rate counters need two samples).
            let _ = collect(query);

            Some(Self {
                lib,
                query,
                perf_counter,
                freq_counter,
                gpu_counter,
                disk_read_counter,
                disk_write_counter,
                collect,
                get_val,
                get_arr,
                close,
                arr_buf: Vec::new(),
            })
        }
    }

    fn sample(&mut self, fallback_base_mhz: f32) -> PdhSample {
        unsafe {
            if (self.collect)(self.query) != 0 {
                return PdhSample {
                    cpu_mhz: None,
                    gpu_usage: None,
                    disk_read_mb_s: 0.0,
                    disk_write_mb_s: 0.0,
                };
            }

            let freq = self
                .read_scalar(self.freq_counter)
                .unwrap_or(fallback_base_mhz as f64);
            let perf = self.read_scalar(self.perf_counter);
            let cpu_mhz = match perf {
                Some(p) if p > 0.0 && freq > 0.0 => {
                    Some((freq * (p / 100.0)).clamp(100.0, 12_000.0) as f32)
                }
                _ => None,
            };

            let gpu_usage = self.read_gpu_3d_usage();
            let disk_read_mb_s = self
                .read_scalar(self.disk_read_counter)
                .map(|b| (b.max(0.0) / (1024.0 * 1024.0)) as f32)
                .unwrap_or(0.0);
            let disk_write_mb_s = self
                .read_scalar(self.disk_write_counter)
                .map(|b| (b.max(0.0) / (1024.0 * 1024.0)) as f32)
                .unwrap_or(0.0);
            PdhSample {
                cpu_mhz,
                gpu_usage,
                disk_read_mb_s,
                disk_write_mb_s,
            }
        }
    }

    unsafe fn read_scalar(&self, counter: *mut c_void) -> Option<f64> {
        if counter.is_null() {
            return None;
        }
        let mut ctype = 0u32;
        let mut val = PdhFmtCounterValue {
            c_status: 0,
            double_value: 0.0,
        };
        if (self.get_val)(counter, PDH_FMT_DOUBLE, &mut ctype, &mut val) != 0 {
            return None;
        }
        // PDH_CSTATUS_VALID_DATA (0) or PDH_CSTATUS_NEW_DATA (1)
        if val.c_status <= 1 && val.double_value.is_finite() {
            Some(val.double_value)
        } else {
            None
        }
    }

    unsafe fn read_gpu_3d_usage(&mut self) -> Option<f32> {
        if self.gpu_counter.is_null() {
            return None;
        }
        let get_arr = self.get_arr?;
        let mut buf_sz = 0u32;
        let mut count = 0u32;
        let rc = get_arr(
            self.gpu_counter,
            PDH_FMT_DOUBLE,
            &mut buf_sz,
            &mut count,
            ptr::null_mut(),
        );
        if rc != PDH_MORE_DATA || buf_sz == 0 || count == 0 {
            return None;
        }
        let need = buf_sz as usize;
        if self.arr_buf.len() < need {
            self.arr_buf.resize(need, 0);
        }
        let rc = get_arr(
            self.gpu_counter,
            PDH_FMT_DOUBLE,
            &mut buf_sz,
            &mut count,
            self.arr_buf.as_mut_ptr() as *mut c_void,
        );
        if rc != 0 {
            return None;
        }
        let items = self.arr_buf.as_ptr() as *const PdhFmtCounterValueItemW;
        // Sum 3D utilization across PIDs per GPU LUID using a tiny linear table (typically 1-4 GPUs).
        let mut luids: [(u64, f64); 8] = [(0, 0.0); 8];
        let mut n_luids = 0usize;
        for i in 0..(count as usize) {
            let item = &*items.add(i);
            if item.sz_name.is_null() || item.fmt_value.c_status > 1 {
                continue;
            }
            if !item.fmt_value.double_value.is_finite() || item.fmt_value.double_value <= 0.0 {
                continue;
            }
            if let Some(luid) = parse_engtype_3d_luid(item.sz_name) {
                if let Some(slot) = luids[..n_luids].iter_mut().find(|(k, _)| *k == luid) {
                    slot.1 += item.fmt_value.double_value;
                } else if n_luids < luids.len() {
                    luids[n_luids] = (luid, item.fmt_value.double_value);
                    n_luids += 1;
                }
            }
        }
        if n_luids == 0 {
            return Some(0.0);
        }
        let max_pct = luids[..n_luids]
            .iter()
            .map(|(_, v)| *v)
            .fold(0.0_f64, f64::max);
        Some(max_pct.clamp(0.0, 100.0) as f32)
    }
}

impl Drop for PdhReader {
    fn drop(&mut self) {
        unsafe {
            if !self.query.is_null() {
                (self.close)(self.query);
            }
            if !self.lib.is_null() {
                FreeLibrary(self.lib);
            }
        }
    }
}

unsafe fn parse_engtype_3d_luid(wide_name: *const u16) -> Option<u64> {
    let mut len = 0usize;
    while *wide_name.add(len) != 0 && len < 512 {
        len += 1;
    }
    let slice = std::slice::from_raw_parts(wide_name, len);
    let s = String::from_utf16_lossy(slice);
    if !s.contains("engtype_3D") {
        return None;
    }
    let after = s.split("luid_").nth(1)?;
    let mut parts = after.split('_');
    let hi = u64::from_str_radix(parts.next()?.trim_start_matches("0x"), 16).ok()?;
    let lo = u64::from_str_radix(parts.next()?.trim_start_matches("0x"), 16).ok()?;
    Some((hi << 32) | (lo & 0xFFFF_FFFF))
}

// ---------------------------------------------------------------------------
// AMD ADLX (`amdadlx64.dll`, verified against GPUOpen ADLX C vtable headers)
// ---------------------------------------------------------------------------

#[repr(C)]
struct IAdlxBase {
    vtbl: *const *const c_void,
}

type AdlxQueryFullVersionFn = unsafe extern "C" fn(*mut u64) -> i32;
type AdlxInitializeFn = unsafe extern "C" fn(u64, *mut *mut IAdlxBase) -> i32;
type AdlxTerminateFn = unsafe extern "C" fn() -> i32;

type AdlxReleaseFn = unsafe extern "system" fn(*mut IAdlxBase) -> i32;
type AdlxGetPtrFn = unsafe extern "system" fn(*mut IAdlxBase, *mut *mut IAdlxBase) -> i32;
type AdlxListSizeFn = unsafe extern "system" fn(*mut IAdlxBase) -> u32;
type AdlxListAtGpuFn = unsafe extern "system" fn(*mut IAdlxBase, u32, *mut *mut IAdlxBase) -> i32;
type AdlxGpuTypeFn = unsafe extern "system" fn(*mut IAdlxBase, *mut i32) -> i32;
type AdlxGpuNameFn = unsafe extern "system" fn(*mut IAdlxBase, *mut *const c_char) -> i32;
type AdlxGpuTotalVramFn = unsafe extern "system" fn(*mut IAdlxBase, *mut u32) -> i32;
type AdlxGetCurGpuMetricsFn =
    unsafe extern "system" fn(*mut IAdlxBase, *mut IAdlxBase, *mut *mut IAdlxBase) -> i32;
type AdlxMetricF64Fn = unsafe extern "system" fn(*mut IAdlxBase, *mut f64) -> i32;
type AdlxMetricI32Fn = unsafe extern "system" fn(*mut IAdlxBase, *mut i32) -> i32;

unsafe fn adlx_slot<T: Copy>(obj: *mut IAdlxBase, idx: usize) -> T {
    let fptr = *(*obj).vtbl.add(idx);
    mem::transmute_copy::<*const c_void, T>(&fptr)
}

unsafe fn adlx_slot_checked<T: Copy>(obj: *mut IAdlxBase, idx: usize) -> Option<T> {
    if obj.is_null() || (*obj).vtbl.is_null() {
        return None;
    }
    let fptr = *(*obj).vtbl.add(idx);
    if fptr.is_null() {
        return None;
    }
    Some(mem::transmute_copy::<*const c_void, T>(&fptr))
}

unsafe fn adlx_cstr_to_string(ptr: *const c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while len < 256 && *ptr.add(len) != 0 {
        len += 1;
    }
    let bytes = std::slice::from_raw_parts(ptr.cast::<u8>(), len);
    String::from_utf8_lossy(bytes).trim().to_string()
}

unsafe fn adlx_release(obj: *mut IAdlxBase) {
    if !obj.is_null() {
        let f: AdlxReleaseFn = adlx_slot(obj, 1);
        let _ = f(obj);
    }
}

struct AdlxGpuEntry {
    gpu: *mut IAdlxBase,
    name: String,
    vram_total_mb: u64,
    discrete: bool,
}

struct AdlxReader {
    lib: *mut c_void,
    terminate: AdlxTerminateFn,
    perf: *mut IAdlxBase,
    gpus: Vec<AdlxGpuEntry>,
    primary_idx: usize,
    is_discrete: bool,
}

impl AdlxReader {
    fn new() -> Option<Self> {
        unsafe {
            let lib = load_lib("amdadlx64.dll");
            if lib.is_null() {
                return None;
            }
            let (Some(query_ver), Some(terminate)) = (
                load_sym::<AdlxQueryFullVersionFn>(lib, b"ADLXQueryFullVersion\0"),
                load_sym::<AdlxTerminateFn>(lib, b"ADLXTerminate\0"),
            ) else {
                FreeLibrary(lib);
                return None;
            };
            // Prefer ADLXInitializeWithIncompatibleDriver directly: AMD's amdadlx64.dll
            // can return 0 GPUs on newer Adrenalin builds under strict ADLXInitialize and
            // crashes on re-init after ADLXTerminate in the same process.
            let init_fn =
                load_sym::<AdlxInitializeFn>(lib, b"ADLXInitializeWithIncompatibleDriver\0")
                    .or_else(|| load_sym::<AdlxInitializeFn>(lib, b"ADLXInitialize\0"));
            let Some(init_fn) = init_fn else {
                FreeLibrary(lib);
                return None;
            };

            let mut ver = 0u64;
            if query_ver(&mut ver) != 0 {
                FreeLibrary(lib);
                return None;
            }

            if let Some(reader) = Self::try_init(lib, init_fn, terminate, ver) {
                return Some(reader);
            }
            FreeLibrary(lib);
            None
        }
    }

    unsafe fn try_init(
        lib: *mut c_void,
        init_fn: AdlxInitializeFn,
        terminate: AdlxTerminateFn,
        ver: u64,
    ) -> Option<Self> {
        let mut sys: *mut IAdlxBase = ptr::null_mut();
        if init_fn(ver, &mut sys) != 0 || sys.is_null() {
            return None;
        }

        // IADLXSystemVtbl: slot 1 = GetGPUs, slot 9 = GetPerformanceMonitoringServices
        let get_gpus: AdlxGetPtrFn = adlx_slot(sys, 1);
        let get_perf: AdlxGetPtrFn = adlx_slot(sys, 9);

        let mut gpu_list: *mut IAdlxBase = ptr::null_mut();
        if get_gpus(sys, &mut gpu_list) != 0 || gpu_list.is_null() {
            let _ = terminate();
            return None;
        }
        let size_fn: AdlxListSizeFn = adlx_slot(gpu_list, 3);
        let at_fn: AdlxListAtGpuFn = adlx_slot(gpu_list, 11);
        let count = size_fn(gpu_list).min(16);
        if count == 0 {
            adlx_release(gpu_list);
            let _ = terminate();
            return None;
        }

        let mut gpus: Vec<AdlxGpuEntry> = Vec::with_capacity(count as usize);
        let mut primary_idx = 0usize;
        let mut primary_discrete = false;

        for i in 0..count {
            let mut g: *mut IAdlxBase = ptr::null_mut();
            if at_fn(gpu_list, i, &mut g) != 0 || g.is_null() {
                continue;
            }
            // IADLXGPUVtbl:
            //   slot 5  = Type (1=Integrated, 2=Discrete)
            //   slot 7  = Name (const char**)
            //   slot 11 = TotalVRAM (adlx_uint* MB)
            let mut gtype = 0i32;
            if let Some(type_fn) = adlx_slot_checked::<AdlxGpuTypeFn>(g, 5) {
                let _ = type_fn(g, &mut gtype);
            }
            let discrete = gtype == 2;

            let mut name = String::new();
            if let Some(name_fn) = adlx_slot_checked::<AdlxGpuNameFn>(g, 7) {
                let mut nptr: *const c_char = ptr::null();
                if name_fn(g, &mut nptr) == 0 && !nptr.is_null() {
                    name = adlx_cstr_to_string(nptr);
                }
            }
            if name.is_empty() {
                name = if discrete {
                    "AMD Radeon GPU".to_string()
                } else {
                    "AMD Radeon Graphics".to_string()
                };
            }

            let mut vram_total_mb = 0u64;
            if let Some(vram_fn) = adlx_slot_checked::<AdlxGpuTotalVramFn>(g, 11) {
                let mut mb = 0u32;
                if vram_fn(g, &mut mb) == 0 && mb > 0 && mb < 1_000_000 {
                    vram_total_mb = u64::from(mb);
                }
            }

            let idx = gpus.len();
            if idx == 0 || (discrete && !primary_discrete) {
                primary_idx = idx;
                primary_discrete = discrete;
            }
            gpus.push(AdlxGpuEntry {
                gpu: g,
                name,
                vram_total_mb,
                discrete,
            });
        }
        adlx_release(gpu_list);

        if gpus.is_empty() {
            let _ = terminate();
            return None;
        }

        let mut perf: *mut IAdlxBase = ptr::null_mut();
        if get_perf(sys, &mut perf) != 0 || perf.is_null() {
            for entry in gpus {
                adlx_release(entry.gpu);
            }
            let _ = terminate();
            return None;
        }

        Some(Self {
            lib,
            terminate,
            perf,
            gpus,
            primary_idx,
            is_discrete: primary_discrete,
        })
    }

    fn sample_all(&self) -> (Vec<GpuReading>, usize) {
        let mut out = Vec::with_capacity(self.gpus.len());
        unsafe {
            // IADLXPerformanceMonitoringServicesVtbl: slot 18 = GetCurrentGPUMetrics
            let Some(get_metrics) =
                adlx_slot_checked::<AdlxGetCurGpuMetricsFn>(self.perf, 18)
            else {
                return (out, 0);
            };
            for entry in &self.gpus {
                let mut met: *mut IAdlxBase = ptr::null_mut();
                if get_metrics(self.perf, entry.gpu, &mut met) != 0 || met.is_null() {
                    out.push(GpuReading {
                        name: entry.name.clone(),
                        vram_total_mb: entry.vram_total_mb,
                        discrete: entry.discrete,
                        ..Default::default()
                    });
                    continue;
                }

                // IADLXGPUMetricsVtbl:
                // 4=GPUUsage(d), 5=GPUClockSpeed(i), 7=GPUTemperature(d), 8=GPUHotspotTemperature(d),
                // 9=GPUPower(d), 10=GPUTotalBoardPower(d), 11=GPUFanSpeed(i), 12=GPUVRAM(i, MB)
                let read_d = |slot: usize| -> Option<f64> {
                    let f = adlx_slot_checked::<AdlxMetricF64Fn>(met, slot)?;
                    let mut v = 0.0f64;
                    if f(met, &mut v) == 0 && v.is_finite() {
                        Some(v)
                    } else {
                        None
                    }
                };
                let read_i = |slot: usize| -> Option<i32> {
                    let f = adlx_slot_checked::<AdlxMetricI32Fn>(met, slot)?;
                    let mut v = 0i32;
                    if f(met, &mut v) == 0 {
                        Some(v)
                    } else {
                        None
                    }
                };

                let usage_pct = read_d(4).unwrap_or(0.0).clamp(0.0, 100.0) as f32;
                let clock_mhz = read_i(5).unwrap_or(0).max(0) as f32;
                let temp_c = read_d(7)
                    .filter(|&v| v > 0.0 && v < 150.0)
                    .or_else(|| read_d(8).filter(|&v| v > 0.0 && v < 150.0))
                    .unwrap_or(0.0) as f32;
                let power_w = read_d(10)
                    .filter(|&v| v > 0.0)
                    .or_else(|| read_d(9).filter(|&v| v > 0.0))
                    .unwrap_or(0.0) as f32;
                let fan_rpm = read_i(11).filter(|&v| v >= 0).unwrap_or(0) as u32;
                let vram_used_mb = read_i(12)
                    .filter(|&v| v >= 0 && (v as u64) < 1_000_000)
                    .map(|v| {
                        let mb = v as u64;
                        if entry.vram_total_mb > 0 {
                            mb.min(entry.vram_total_mb)
                        } else {
                            mb
                        }
                    })
                    .unwrap_or(0);

                adlx_release(met);
                out.push(GpuReading {
                    name: entry.name.clone(),
                    temp_c,
                    usage_pct,
                    power_w,
                    clock_mhz,
                    vram_used_mb,
                    vram_total_mb: entry.vram_total_mb,
                    fan_rpm,
                    discrete: entry.discrete,
                });
            }
        }
        (out, self.primary_idx)
    }
}

impl Drop for AdlxReader {
    fn drop(&mut self) {
        unsafe {
            for entry in &self.gpus {
                adlx_release(entry.gpu);
            }
            adlx_release(self.perf);
            let _ = (self.terminate)();
            if !self.lib.is_null() {
                FreeLibrary(self.lib);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// NVIDIA NVML (`nvml.dll`, optional fallback for NVIDIA GPUs on Windows)
// ---------------------------------------------------------------------------

#[repr(C)]
struct NvmlUtilization {
    gpu: u32,
    memory: u32,
}

#[repr(C)]
struct NvmlMemory {
    total: u64,
    free: u64,
    used: u64,
}

type NvmlInitFn = unsafe extern "C" fn() -> i32;
type NvmlShutdownFn = unsafe extern "C" fn() -> i32;
type NvmlGetCountFn = unsafe extern "C" fn(*mut u32) -> i32;
type NvmlGetHandleFn = unsafe extern "C" fn(u32, *mut *mut c_void) -> i32;
type NvmlGetNameFn = unsafe extern "C" fn(*mut c_void, *mut c_char, u32) -> i32;
type NvmlGetMemInfoFn = unsafe extern "C" fn(*mut c_void, *mut NvmlMemory) -> i32;
type NvmlGetTempFn = unsafe extern "C" fn(*mut c_void, u32, *mut u32) -> i32;
type NvmlGetUtilFn = unsafe extern "C" fn(*mut c_void, *mut NvmlUtilization) -> i32;
type NvmlGetPowerFn = unsafe extern "C" fn(*mut c_void, *mut u32) -> i32;
type NvmlGetClockFn = unsafe extern "C" fn(*mut c_void, u32, *mut u32) -> i32;

struct NvmlDevice {
    handle: *mut c_void,
    name: String,
}

struct NvmlReader {
    lib: *mut c_void,
    devices: Vec<NvmlDevice>,
    shutdown: NvmlShutdownFn,
    get_temp: Option<NvmlGetTempFn>,
    get_util: Option<NvmlGetUtilFn>,
    get_power: Option<NvmlGetPowerFn>,
    get_clock: Option<NvmlGetClockFn>,
    get_mem: Option<NvmlGetMemInfoFn>,
}

impl NvmlReader {
    fn new() -> Option<Self> {
        unsafe {
            let lib = load_lib("nvml.dll");
            if lib.is_null() {
                return None;
            }
            let (Some(init), Some(shutdown), Some(get_handle)) = (
                load_sym::<NvmlInitFn>(lib, b"nvmlInit_v2\0")
                    .or_else(|| load_sym::<NvmlInitFn>(lib, b"nvmlInit\0")),
                load_sym::<NvmlShutdownFn>(lib, b"nvmlShutdown\0"),
                load_sym::<NvmlGetHandleFn>(lib, b"nvmlDeviceGetHandleByIndex_v2\0")
                    .or_else(|| load_sym::<NvmlGetHandleFn>(lib, b"nvmlDeviceGetHandleByIndex\0")),
            ) else {
                FreeLibrary(lib);
                return None;
            };
            if init() != 0 {
                FreeLibrary(lib);
                return None;
            }
            let get_count = load_sym::<NvmlGetCountFn>(lib, b"nvmlDeviceGetCount_v2\0")
                .or_else(|| load_sym::<NvmlGetCountFn>(lib, b"nvmlDeviceGetCount\0"));
            let get_name = load_sym::<NvmlGetNameFn>(lib, b"nvmlDeviceGetName\0");

            let count = match get_count {
                Some(f) => {
                    let mut n = 0u32;
                    if f(&mut n) == 0 { n.min(16) } else { 1 }
                }
                None => 1,
            };

            let mut devices = Vec::new();
            for idx in 0..count {
                let mut dev: *mut c_void = ptr::null_mut();
                if get_handle(idx, &mut dev) != 0 || dev.is_null() {
                    continue;
                }
                let mut name = String::new();
                if let Some(f) = get_name {
                    let mut buf = [0u8; 96];
                    if f(dev, buf.as_mut_ptr().cast::<c_char>(), buf.len() as u32) == 0 {
                        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
                        name = String::from_utf8_lossy(&buf[..end]).trim().to_string();
                    }
                }
                if name.is_empty() {
                    name = format!("NVIDIA GPU #{idx}");
                }
                devices.push(NvmlDevice { handle: dev, name });
            }

            if devices.is_empty() {
                let _ = shutdown();
                FreeLibrary(lib);
                return None;
            }

            Some(Self {
                lib,
                devices,
                shutdown,
                get_temp: load_sym(lib, b"nvmlDeviceGetTemperature\0"),
                get_util: load_sym(lib, b"nvmlDeviceGetUtilizationRates\0"),
                get_power: load_sym(lib, b"nvmlDeviceGetPowerUsage\0"),
                get_clock: load_sym(lib, b"nvmlDeviceGetClockInfo\0"),
                get_mem: load_sym(lib, b"nvmlDeviceGetMemoryInfo\0"),
            })
        }
    }

    fn sample_all(&self) -> Vec<GpuReading> {
        let mut out = Vec::with_capacity(self.devices.len());
        unsafe {
            for dev in &self.devices {
                let mut temp = 0u32;
                let temp_c = match self.get_temp {
                    Some(f) if f(dev.handle, 0, &mut temp) == 0 => temp as f32,
                    _ => 0.0,
                };
                let mut util = NvmlUtilization { gpu: 0, memory: 0 };
                let usage_pct = match self.get_util {
                    Some(f) if f(dev.handle, &mut util) == 0 => {
                        (util.gpu as f32).clamp(0.0, 100.0)
                    }
                    _ => 0.0,
                };
                let mut mw = 0u32;
                let power_w = match self.get_power {
                    Some(f) if f(dev.handle, &mut mw) == 0 => (mw as f32) / 1000.0,
                    _ => 0.0,
                };
                let mut mhz = 0u32;
                let clock_mhz = match self.get_clock {
                    Some(f) if f(dev.handle, 0, &mut mhz) == 0 => mhz as f32,
                    _ => 0.0,
                };
                let mut mem_info = NvmlMemory {
                    total: 0,
                    free: 0,
                    used: 0,
                };
                let (vram_used_mb, vram_total_mb) = match self.get_mem {
                    Some(f) if f(dev.handle, &mut mem_info) == 0 => (
                        mem_info.used / (1024 * 1024),
                        mem_info.total / (1024 * 1024),
                    ),
                    _ => (0, 0),
                };
                out.push(GpuReading {
                    name: dev.name.clone(),
                    temp_c,
                    usage_pct,
                    power_w,
                    clock_mhz,
                    vram_used_mb,
                    vram_total_mb,
                    fan_rpm: 0,
                    discrete: true,
                });
            }
        }
        out
    }
}

impl Drop for NvmlReader {
    fn drop(&mut self) {
        unsafe {
            let _ = (self.shutdown)();
            if !self.lib.is_null() {
                FreeLibrary(self.lib);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// PawnIO optional dynamic loader (uses user-installed PawnIOLib.dll + module)
// ---------------------------------------------------------------------------

type PawnOpenFn = unsafe extern "system" fn(*mut *mut c_void) -> i32;
type PawnLoadFn = unsafe extern "system" fn(*mut c_void, *const u8, usize) -> i32;
type PawnExecFn = unsafe extern "system" fn(
    *mut c_void,
    *const c_char,
    *const u64,
    usize,
    *mut u64,
    usize,
    *mut usize,
) -> i32;
type PawnCloseFn = unsafe extern "system" fn(*mut c_void) -> i32;

#[derive(Copy, Clone, PartialEq, Eq)]
enum CpuVendor {
    Amd,
    Intel,
    Other,
}

fn detect_cpu_vendor() -> CpuVendor {
    #[cfg(target_arch = "x86_64")]
    {
        let res = core::arch::x86_64::__cpuid(0);
        let mut vendor = [0u8; 12];
        vendor[0..4].copy_from_slice(&res.ebx.to_le_bytes());
        vendor[4..8].copy_from_slice(&res.edx.to_le_bytes());
        vendor[8..12].copy_from_slice(&res.ecx.to_le_bytes());
        if &vendor == b"AuthenticAMD" {
            CpuVendor::Amd
        } else if &vendor == b"GenuineIntel" {
            CpuVendor::Intel
        } else {
            CpuVendor::Other
        }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        CpuVendor::Other
    }
}

fn find_pawnio_module(name: &str) -> Option<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(p) = exe.parent() {
            dirs.push(p.join("pawnio"));
        }
    }
    if let Ok(pd) = std::env::var("ProgramData") {
        dirs.push(PathBuf::from(pd).join("deeprust").join("pawnio"));
    }
    if let Ok(ad) = std::env::var("APPDATA") {
        dirs.push(PathBuf::from(ad).join("DeepRust").join("pawnio"));
    }
    if let Ok(pf) = std::env::var("ProgramFiles") {
        let base = PathBuf::from(pf).join("PawnIO");
        dirs.push(base.join("modules"));
        dirs.push(base);
    }
    dirs.into_iter().map(|d| d.join(name)).find(|p| p.is_file())
}

struct PawnIoReader {
    lib: *mut c_void,
    handle: *mut c_void,
    pci_mutex: *mut c_void,
    exec: PawnExecFn,
    close: PawnCloseFn,
    vendor: CpuVendor,
    energy_unit_j: f64,
    tj_max_c: f32,
    prev_energy: u32,
    prev_time: Option<Instant>,
}

const E_ACCESSDENIED: i32 = 0x8007_0005u32 as i32;

impl PawnIoReader {
    fn new() -> (Option<Self>, bool) {
        let vendor = detect_cpu_vendor();
        let mod_name = match vendor {
            CpuVendor::Amd => "AMDFamily17.bin",
            CpuVendor::Intel => "IntelMSR.bin",
            CpuVendor::Other => return (None, false),
        };
        let Some(mod_path) = find_pawnio_module(mod_name) else {
            return (None, false);
        };
        let Ok(blob) = fs::read(&mod_path) else {
            return (None, false);
        };
        if blob.is_empty() {
            return (None, false);
        }

        let dll_candidates = [
            std::env::var("ProgramFiles")
                .ok()
                .map(|pf| format!(r"{pf}\PawnIO\PawnIOLib.dll")),
            Some("PawnIOLib.dll".to_string()),
        ];

        unsafe {
            let mut lib: *mut c_void = ptr::null_mut();
            for cand in dll_candidates.into_iter().flatten() {
                let h = load_lib(&cand);
                if !h.is_null() {
                    lib = h;
                    break;
                }
            }
            if lib.is_null() {
                return (None, false);
            }
            let (Some(open), Some(load), Some(exec), Some(close)) = (
                load_sym::<PawnOpenFn>(lib, b"pawnio_open\0"),
                load_sym::<PawnLoadFn>(lib, b"pawnio_load\0"),
                load_sym::<PawnExecFn>(lib, b"pawnio_execute\0"),
                load_sym::<PawnCloseFn>(lib, b"pawnio_close\0"),
            ) else {
                FreeLibrary(lib);
                return (None, false);
            };

            let mut handle: *mut c_void = ptr::null_mut();
            let hr = open(&mut handle);
            if hr != 0 || handle.is_null() {
                FreeLibrary(lib);
                return (None, hr == E_ACCESSDENIED);
            }
            if load(handle, blob.as_ptr(), blob.len()) != 0 {
                let _ = close(handle);
                FreeLibrary(lib);
                return (None, false);
            }

            let pci_name = wide_z(r"Global\Access_PCI");
            let pci_mutex = if vendor == CpuVendor::Amd {
                CreateMutexW(ptr::null_mut(), 0, pci_name.as_ptr())
            } else {
                ptr::null_mut()
            };

            let mut reader = Self {
                lib,
                handle,
                pci_mutex,
                exec,
                close,
                vendor,
                energy_unit_j: 0.0,
                tj_max_c: 100.0,
                prev_energy: 0,
                prev_time: None,
            };

            match vendor {
                CpuVendor::Amd => {
                    if let Some(unit) = reader.exec1(b"ioctl_read_msr\0", 0xC001_0299) {
                        let esu = ((unit >> 8) & 0x1F) as i32;
                        reader.energy_unit_j = 0.5_f64.powi(esu);
                    }
                }
                CpuVendor::Intel => {
                    if let Some(unit) = reader.exec1(b"ioctl_read_msr\0", 0x606) {
                        let esu = ((unit >> 8) & 0x1F) as i32;
                        reader.energy_unit_j = 0.5_f64.powi(esu);
                    }
                    if let Some(tgt) = reader.exec1(b"ioctl_read_msr\0", 0x1A2) {
                        let t = ((tgt >> 16) & 0xFF) as f32;
                        if (50.0..=125.0).contains(&t) {
                            reader.tj_max_c = t;
                        }
                    }
                }
                CpuVendor::Other => {}
            }

            // Prime energy counter baseline.
            let _ = reader.read_power_w();
            (Some(reader), false)
        }
    }

    unsafe fn exec1(&self, fn_name: &[u8], arg: u64) -> Option<u64> {
        let mut out = 0u64;
        let mut ret = 0usize;
        let rc = (self.exec)(
            self.handle,
            fn_name.as_ptr() as *const c_char,
            &arg,
            1,
            &mut out,
            1,
            &mut ret,
        );
        if rc == 0 && ret >= 1 {
            Some(out)
        } else {
            None
        }
    }

    fn sample(&mut self) -> (f32, f32) {
        let temp_c = self.read_temp_c();
        let power_w = self.read_power_w();
        (temp_c, power_w)
    }

    fn read_temp_c(&self) -> f32 {
        unsafe {
            match self.vendor {
                CpuVendor::Amd => {
                    let _guard = ScopedMutex::lock(self.pci_mutex, 50);
                    let Some(val) = self.exec1(b"ioctl_read_smn\0", 0x0005_9800) else {
                        return 0.0;
                    };
                    let raw = (val & 0xFFFF_FFFF) as u32;
                    let mut temp = (((raw >> 21) & 0x7FF) as f32) * 0.125;
                    if (raw & (1 << 19)) != 0 {
                        temp -= 49.0;
                    }
                    if (0.0..=150.0).contains(&temp) {
                        temp
                    } else {
                        0.0
                    }
                }
                CpuVendor::Intel => {
                    let Some(val) = self.exec1(b"ioctl_read_msr\0", 0x1B1) else {
                        return 0.0;
                    };
                    if (val & (1 << 31)) == 0 {
                        return 0.0;
                    }
                    let offset = ((val >> 16) & 0x7F) as f32;
                    (self.tj_max_c - offset).clamp(0.0, 150.0)
                }
                CpuVendor::Other => 0.0,
            }
        }
    }

    fn read_power_w(&mut self) -> f32 {
        if self.energy_unit_j <= 0.0 {
            return 0.0;
        }
        let msr = match self.vendor {
            CpuVendor::Amd => 0xC001_029B,
            CpuVendor::Intel => 0x611,
            CpuVendor::Other => return 0.0,
        };
        let Some(raw) = (unsafe { self.exec1(b"ioctl_read_msr\0", msr) }) else {
            return 0.0;
        };
        let cur = (raw & 0xFFFF_FFFF) as u32;
        let now = Instant::now();
        let watts = if let Some(prev_t) = self.prev_time {
            let dt = now.duration_since(prev_t).as_secs_f64();
            if dt > 0.05 {
                let de = cur.wrapping_sub(self.prev_energy) as f64;
                let w = de * self.energy_unit_j / dt;
                if w.is_finite() && (0.0..=1000.0).contains(&w) {
                    w as f32
                } else {
                    0.0
                }
            } else {
                0.0
            }
        } else {
            0.0
        };
        self.prev_energy = cur;
        self.prev_time = Some(now);
        watts
    }
}

impl Drop for PawnIoReader {
    fn drop(&mut self) {
        unsafe {
            if !self.pci_mutex.is_null() {
                CloseHandle(self.pci_mutex as isize);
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

// ---------------------------------------------------------------------------
// PawnIO LpcIO reader (read-only Nuvoton NCT677x/679x motherboard fan RPMs)
// ---------------------------------------------------------------------------

struct LpcIoReader {
    lib: *mut c_void,
    handle: *mut c_void,
    isa_mutex: *mut c_void,
    exec: PawnExecFn,
    close: PawnCloseFn,
    hwm_base: u16,
    fan_count: usize,
    last_good: [u32; 7],
    miss_count: [u8; 7],
}

impl LpcIoReader {
    fn new() -> Option<Self> {
        let mod_path = find_pawnio_module("LpcIO.bin")?;
        let blob = fs::read(&mod_path).ok()?;
        if blob.is_empty() {
            return None;
        }
        let dll_candidates = [
            std::env::var("ProgramFiles")
                .ok()
                .map(|pf| format!(r"{pf}\PawnIO\PawnIOLib.dll")),
            Some("PawnIOLib.dll".to_string()),
        ];

        unsafe {
            let mut lib: *mut c_void = ptr::null_mut();
            for cand in dll_candidates.into_iter().flatten() {
                let h = load_lib(&cand);
                if !h.is_null() {
                    lib = h;
                    break;
                }
            }
            if lib.is_null() {
                return None;
            }
            let (Some(open), Some(load), Some(exec), Some(close)) = (
                load_sym::<PawnOpenFn>(lib, b"pawnio_open\0"),
                load_sym::<PawnLoadFn>(lib, b"pawnio_load\0"),
                load_sym::<PawnExecFn>(lib, b"pawnio_execute\0"),
                load_sym::<PawnCloseFn>(lib, b"pawnio_close\0"),
            ) else {
                FreeLibrary(lib);
                return None;
            };

            let mut handle: *mut c_void = ptr::null_mut();
            if open(&mut handle) != 0 || handle.is_null() {
                FreeLibrary(lib);
                return None;
            }
            if load(handle, blob.as_ptr(), blob.len()) != 0 {
                let _ = close(handle);
                FreeLibrary(lib);
                return None;
            }

            let mtx_name = wide_z(r"Global\Access_ISABUS.HTP.Method");
            let isa_mutex = CreateMutexW(ptr::null_mut(), 0, mtx_name.as_ptr());

            let mut reader = Self {
                lib,
                handle,
                isa_mutex,
                exec,
                close,
                hwm_base: 0,
                fan_count: 0,
                last_good: [0; 7],
                miss_count: [0; 7],
            };

            let found = {
                let _guard = ScopedMutex::lock(reader.isa_mutex, 150);
                reader.probe_nuvoton()
            };
            if found {
                Some(reader)
            } else {
                None
            }
        }
    }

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

    unsafe fn pio_outb(&self, port: u16, val: u8) {
        let _ = self.exec_n(b"ioctl_pio_outb\0", &[port as u64, val as u64], false);
    }

    unsafe fn sio_inb(&self, reg: u8) -> Option<u8> {
        self.exec_n(b"ioctl_superio_inb\0", &[reg as u64], true)
            .map(|v| (v & 0xFF) as u8)
    }

    unsafe fn sio_outb(&self, reg: u8, val: u8) {
        let _ = self.exec_n(b"ioctl_superio_outb\0", &[reg as u64, val as u64], false);
    }

    unsafe fn probe_nuvoton(&mut self) -> bool {
        for (slot, port) in [(0u64, 0x2Eu16), (1u64, 0x4Eu16)] {
            if self.exec_n(b"ioctl_select_slot\0", &[slot], false).is_none() {
                continue;
            }
            // Nuvoton/Winbond extended function entry sequence.
            self.pio_outb(port, 0x87);
            self.pio_outb(port, 0x87);
            let hi = self.sio_inb(0x20).unwrap_or(0);
            let lo = self.sio_inb(0x21).unwrap_or(0);
            let supported = matches!(
                hi,
                0xC3 | 0xC5 | 0xC8 | 0xC9 | 0xD1 | 0xD3 | 0xD4 | 0xD5 | 0xD8
            );
            if supported
                && lo != 0xFF
                && self.exec_n(b"ioctl_find_bars\0", &[], false).is_some()
            {
                self.sio_outb(0x07, 0x0B); // LDN 0x0B = Hardware Monitor
                let b_hi = self.sio_inb(0x60).unwrap_or(0) as u16;
                let b_lo = self.sio_inb(0x61).unwrap_or(0) as u16;
                let bar = ((b_hi << 8) | b_lo) & 0xFFF8;
                self.pio_outb(port, 0xAA);
                if bar >= 0x100 {
                    self.hwm_base = bar;
                    self.fan_count = if matches!(hi, 0xD1 | 0xD3 | 0xD4 | 0xD5 | 0xD8) {
                        7
                    } else {
                        5
                    };
                    return true;
                }
                continue;
            }
            self.pio_outb(port, 0xAA);
        }
        false
    }

    fn read_fans(&mut self) -> Vec<FanReading> {
        let mut out = Vec::new();
        if self.hwm_base < 0x100 || self.fan_count == 0 {
            return out;
        }
        unsafe {
            let _guard = ScopedMutex::lock(self.isa_mutex, 80);
            let addr = self.hwm_base + 5;
            let data = self.hwm_base + 6;
            self.pio_outb(addr, 0x4E);
            let old_bank = self.pio_inb(data);
            self.pio_outb(addr, 0x4E);
            self.pio_outb(data, 4);

            for i in 0..self.fan_count {
                let reg_hi = 0xC0 + (i as u8) * 2;
                let reg_lo = reg_hi + 1;
                self.pio_outb(addr, reg_hi);
                let hi = self.pio_inb(data);
                self.pio_outb(addr, reg_lo);
                let lo = self.pio_inb(data);

                let rpm = match (hi, lo) {
                    (Some(0xFF), Some(0xFF)) | (None, _) | (_, None) => {
                        self.miss_count[i] = self.miss_count[i].saturating_add(1);
                        if self.miss_count[i] <= 2 {
                            self.last_good[i]
                        } else {
                            0
                        }
                    }
                    (Some(h), Some(l)) => {
                        let raw = ((h as u32) << 8) | (l as u32);
                        if (1..=15_000).contains(&raw) {
                            self.last_good[i] = raw;
                            self.miss_count[i] = 0;
                            raw
                        } else {
                            self.last_good[i] = 0;
                            self.miss_count[i] = 0;
                            0
                        }
                    }
                };
                if rpm > 0 {
                    let ch = i + 1;
                    out.push(FanReading {
                        id: format!("lpcio/fan{ch}"),
                        label: format!("Fan #{ch}"),
                        rpm,
                    });
                }
            }

            if let Some(b) = old_bank {
                self.pio_outb(addr, 0x4E);
                self.pio_outb(data, b);
            }
        }
        out
    }
}

impl Drop for LpcIoReader {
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

// ---------------------------------------------------------------------------
// HWiNFO Shared Memory v2 (`Global\HWiNFO_SENS_SM2`, optional)
// ---------------------------------------------------------------------------

const HWINFO_MAGIC: u32 = u32::from_le_bytes(*b"SiWH");

#[repr(C, packed)]
#[derive(Copy, Clone)]
struct HwInfoHeader {
    magic: u32,
    version: u32,
    version2: u32,
    last_update: i64,
    sensor_section_offset: u32,
    sensor_element_size: u32,
    sensor_element_count: u32,
    entry_section_offset: u32,
    entry_element_size: u32,
    entry_element_count: u32,
}

#[repr(C, packed)]
#[derive(Copy, Clone)]
struct HwInfoSensor {
    id: u32,
    instance: u32,
    name_original: [u8; 128],
    name_user: [u8; 128],
}

#[repr(C, packed)]
#[derive(Copy, Clone)]
struct HwInfoEntry {
    sensor_type: u32,
    sensor_index: u32,
    id: u32,
    name_original: [u8; 128],
    name_user: [u8; 128],
    unit: [u8; 16],
    value: f64,
    value_min: f64,
    value_max: f64,
    value_avg: f64,
}

fn cstr_trim(bytes: &[u8]) -> &str {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    std::str::from_utf8(&bytes[..end]).unwrap_or("").trim()
}

#[derive(Default)]
struct HwInfoSample {
    cpu_temp_c: f32,
    cpu_power_w: f32,
    gpu_temp_c: f32,
    gpu_usage_pct: f32,
    gpu_power_w: f32,
    gpu_clock_mhz: f32,
    psu_temp_c: f32,
    psu_power_w: f32,
    psu_fan_rpm: u32,
    fans: Vec<FanReading>,
}

fn read_hwinfo_sm2() -> Option<HwInfoSample> {
    unsafe {
        let map_name = wide_z(r"Global\HWiNFO_SENS_SM2");
        let mapping = OpenFileMappingW(FILE_MAP_READ, 0, map_name.as_ptr());
        if mapping.is_null() {
            return None;
        }
        let view = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, 0);
        if view.is_null() {
            CloseHandle(mapping as isize);
            return None;
        }

        let mtx_name = wide_z(r"Global\HWiNFO_SM2_MUTEX");
        let mtx = OpenMutexW(SYNCHRONIZE, 0, mtx_name.as_ptr());
        let _guard = ScopedMutex::lock(mtx, 50);

        let mut mbi = MaybeUninit::<MemoryBasicInformation>::zeroed();
        let region_len = if VirtualQuery(view, mbi.as_mut_ptr(), mem::size_of::<MemoryBasicInformation>()) != 0 {
            mbi.assume_init().region_size
        } else {
            0
        };

        let result = parse_hwinfo_view(view as *const u8, region_len);

        drop(_guard);
        if !mtx.is_null() {
            CloseHandle(mtx as isize);
        }
        UnmapViewOfFile(view);
        CloseHandle(mapping as isize);
        result
    }
}

unsafe fn parse_hwinfo_view(base: *const u8, region_len: usize) -> Option<HwInfoSample> {
    let hdr_sz = mem::size_of::<HwInfoHeader>();
    if region_len < hdr_sz {
        return None;
    }
    let hdr = ptr::read_unaligned(base as *const HwInfoHeader);
    if hdr.magic != HWINFO_MAGIC {
        return None;
    }
    let s_off = hdr.sensor_section_offset as usize;
    let s_sz = hdr.sensor_element_size as usize;
    let s_cnt = hdr.sensor_element_count as usize;
    let e_off = hdr.entry_section_offset as usize;
    let e_sz = hdr.entry_element_size as usize;
    let e_cnt = hdr.entry_element_count as usize;

    if s_sz < mem::size_of::<HwInfoSensor>() || e_sz < mem::size_of::<HwInfoEntry>() {
        return None;
    }
    let s_end = s_off.checked_add(s_sz.checked_mul(s_cnt)?)?;
    let e_end = e_off.checked_add(e_sz.checked_mul(e_cnt)?)?;
    if s_end > region_len || e_end > region_len || s_cnt > 1024 || e_cnt > 8192 {
        return None;
    }

    let mut sensor_names = Vec::with_capacity(s_cnt);
    for i in 0..s_cnt {
        let s = ptr::read_unaligned(base.add(s_off + i * s_sz) as *const HwInfoSensor);
        let name = cstr_trim(&s.name_original).to_ascii_lowercase();
        sensor_names.push(name);
    }

    let mut out = HwInfoSample::default();
    let mut cpu_temp_prio = 0u8;
    let mut cpu_pwr_prio = 0u8;
    let mut gpu_temp_prio = 0u8;
    let mut gpu_pwr_prio = 0u8;

    for i in 0..e_cnt {
        let e = ptr::read_unaligned(base.add(e_off + i * e_sz) as *const HwInfoEntry);
        if !e.value.is_finite() {
            continue;
        }
        let val = e.value as f32;
        let orig = cstr_trim(&e.name_original);
        let orig_lc = orig.to_ascii_lowercase();
        let parent = sensor_names
            .get(e.sensor_index as usize)
            .map(String::as_str)
            .unwrap_or("");
        let is_cpu = parent.contains("cpu") || parent.contains("ryzen") || parent.contains("intel");
        let is_gpu = parent.contains("gpu") || parent.contains("radeon") || parent.contains("geforce") || parent.contains("rtx");
        let is_psu = parent.contains("psu")
            || (parent.contains("corsair")
                && (parent.contains("ax") || parent.contains("hx") || parent.contains("rm")));

        match e.sensor_type {
            1 => {
                // Temperature
                if is_cpu {
                    let prio = if orig_lc.contains("tctl/tdie") || orig_lc.contains("tdie") {
                        3
                    } else if orig_lc.contains("package") {
                        2
                    } else if orig_lc.contains("tctl") || orig_lc == "cpu" {
                        1
                    } else {
                        0
                    };
                    if prio > cpu_temp_prio && val > 0.0 && val < 150.0 {
                        out.cpu_temp_c = val;
                        cpu_temp_prio = prio;
                    }
                } else if is_gpu && !parent.contains("radeon(tm) graphics") {
                    let prio = if orig_lc == "gpu temperature" { 2 } else if orig_lc.contains("gpu hot spot") { 1 } else { 0 };
                    if prio > gpu_temp_prio && val > 0.0 && val < 150.0 {
                        out.gpu_temp_c = val;
                        gpu_temp_prio = prio;
                    }
                } else if is_psu && out.psu_temp_c == 0.0 && val > 0.0 && val < 150.0 {
                    out.psu_temp_c = val;
                }
            }
            3 => {
                // Fan RPM
                let rpm = val.max(0.0).round() as u32;
                if is_psu && out.psu_fan_rpm == 0 {
                    out.psu_fan_rpm = rpm;
                } else {
                    out.fans.push(FanReading {
                        id: format!("hwinfo/{orig}"),
                        label: orig.to_string(),
                        rpm,
                    });
                }
            }
            5 => {
                // Power (W)
                if is_cpu {
                    let prio = if orig_lc.contains("cpu package power") {
                        3
                    } else if orig_lc.contains("cpu ppt") {
                        2
                    } else if orig_lc.contains("core power") {
                        1
                    } else {
                        0
                    };
                    if prio > cpu_pwr_prio && (0.0..1000.0).contains(&val) {
                        out.cpu_power_w = val;
                        cpu_pwr_prio = prio;
                    }
                } else if is_gpu && !parent.contains("radeon(tm) graphics") {
                    let prio = if orig_lc.contains("total board power") || orig_lc == "gpu power" {
                        2
                    } else if orig_lc.contains("gpu core power") {
                        1
                    } else {
                        0
                    };
                    if prio > gpu_pwr_prio && (0.0..2000.0).contains(&val) {
                        out.gpu_power_w = val;
                        gpu_pwr_prio = prio;
                    }
                } else if is_psu
                    && out.psu_power_w == 0.0
                    && (orig_lc.contains("power") || orig_lc.contains("output"))
                    && val > 0.0
                {
                    out.psu_power_w = val;
                }
            }
            6 => {
                // Clock (MHz)
                if is_gpu
                    && !parent.contains("radeon(tm) graphics")
                    && out.gpu_clock_mhz == 0.0
                    && (orig_lc == "gpu clock" || orig_lc == "gpu core clock")
                {
                    out.gpu_clock_mhz = val.max(0.0);
                }
            }
            7 => {
                // Usage (%)
                if is_gpu
                    && !parent.contains("radeon(tm) graphics")
                    && out.gpu_usage_pct == 0.0
                    && (orig_lc == "gpu core load" || orig_lc == "gpu utilization")
                {
                    out.gpu_usage_pct = val.clamp(0.0, 100.0);
                }
            }
            _ => {}
        }
    }

    Some(out)
}

// ---------------------------------------------------------------------------
// Network I/O via dynamically loaded `iphlpapi.dll` `GetIfTable`
// ---------------------------------------------------------------------------

const IF_TYPE_SOFTWARE_LOOPBACK: u32 = 24;
const IF_OPER_STATUS_CONNECTED: u32 = 4;
const IF_OPER_STATUS_OPERATIONAL: u32 = 5;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;

#[repr(C)]
#[derive(Copy, Clone)]
struct MibIfRow {
    wsz_name: [u16; 256],
    dw_index: u32,
    dw_type: u32,
    dw_mtu: u32,
    dw_speed: u32,
    dw_phys_addr_len: u32,
    b_phys_addr: [u8; 8],
    dw_admin_status: u32,
    dw_oper_status: u32,
    dw_last_change: u32,
    dw_in_octets: u32,
    dw_in_ucast_pkts: u32,
    dw_in_nucast_pkts: u32,
    dw_in_discards: u32,
    dw_in_errors: u32,
    dw_in_unknown_protos: u32,
    dw_out_octets: u32,
    dw_out_ucast_pkts: u32,
    dw_out_nucast_pkts: u32,
    dw_out_discards: u32,
    dw_out_errors: u32,
    dw_out_qlen: u32,
    dw_descr_len: u32,
    b_descr: [u8; 256],
}

type GetIfTableFn = unsafe extern "system" fn(*mut c_void, *mut u32, i32) -> u32;

struct NetIoReader {
    lib: *mut c_void,
    get_if_table: GetIfTableFn,
    buf: Vec<u8>,
    prev_ifaces: Vec<(u32, u32, u32)>,
    prev_time: Option<Instant>,
}

impl NetIoReader {
    fn new() -> Option<Self> {
        unsafe {
            let lib = load_lib("iphlpapi.dll");
            if lib.is_null() {
                return None;
            }
            let Some(get_if_table) = load_sym::<GetIfTableFn>(lib, b"GetIfTable\0") else {
                FreeLibrary(lib);
                return None;
            };
            let mut reader = Self {
                lib,
                get_if_table,
                buf: vec![0u8; 4096],
                prev_ifaces: Vec::new(),
                prev_time: None,
            };
            // Prime baseline so first displayed sample has realistic deltas.
            let _ = reader.sample();
            Some(reader)
        }
    }

    fn sample(&mut self) -> (f32, f32) {
        let mut size = self.buf.len() as u32;
        let rc = unsafe { (self.get_if_table)(self.buf.as_mut_ptr().cast(), &mut size, 0) };
        let rc = if rc == ERROR_INSUFFICIENT_BUFFER && size > 4 && size <= 16 * 1024 * 1024 {
            self.buf.resize(size as usize, 0);
            unsafe { (self.get_if_table)(self.buf.as_mut_ptr().cast(), &mut size, 0) }
        } else {
            rc
        };
        if rc != 0 || self.buf.len() < 4 {
            return (0.0, 0.0);
        }
        let count = u32::from_ne_bytes([self.buf[0], self.buf[1], self.buf[2], self.buf[3]]) as usize;
        let row_size = mem::size_of::<MibIfRow>();
        if count > 4096 || 4usize.saturating_add(count.saturating_mul(row_size)) > self.buf.len() {
            return (0.0, 0.0);
        }

        let mut cur_ifaces = Vec::with_capacity(count);
        let mut rx_delta = 0u64;
        let mut tx_delta = 0u64;

        for i in 0..count {
            let row = unsafe {
                ptr::read_unaligned(self.buf.as_ptr().add(4 + i * row_size).cast::<MibIfRow>())
            };
            if row.dw_type == IF_TYPE_SOFTWARE_LOOPBACK {
                continue;
            }
            if row.dw_oper_status != IF_OPER_STATUS_OPERATIONAL
                && row.dw_oper_status != IF_OPER_STATUS_CONNECTED
            {
                continue;
            }
            if let Some(&(_, prev_in, prev_out)) =
                self.prev_ifaces.iter().find(|(idx, _, _)| *idx == row.dw_index)
            {
                rx_delta = rx_delta.saturating_add(u64::from(row.dw_in_octets.wrapping_sub(prev_in)));
                tx_delta = tx_delta.saturating_add(u64::from(row.dw_out_octets.wrapping_sub(prev_out)));
            }
            cur_ifaces.push((row.dw_index, row.dw_in_octets, row.dw_out_octets));
        }

        let now = Instant::now();
        let rates = if let Some(prev_t) = self.prev_time {
            let dt = now.duration_since(prev_t).as_secs_f32();
            if dt > 0.05 {
                let up_kb_s = (tx_delta as f32) / 1024.0 / dt;
                let down_kb_s = (rx_delta as f32) / 1024.0 / dt;
                (up_kb_s, down_kb_s)
            } else {
                (0.0, 0.0)
            }
        } else {
            (0.0, 0.0)
        };
        self.prev_ifaces = cur_ifaces;
        self.prev_time = Some(now);
        rates
    }
}

impl Drop for NetIoReader {
    fn drop(&mut self) {
        unsafe {
            if !self.lib.is_null() {
                FreeLibrary(self.lib);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Unified WindowsCollector
// ---------------------------------------------------------------------------

pub struct WindowsCollector {
    prev_idle: u64,
    prev_total: u64,
    ppi_buf: Vec<ProcessorPowerInformation>,
    cpu_name: String,
    ram_speed_mhz: u32,
    fallback_gpu_names: Vec<String>,
    adlx: Option<AdlxReader>,
    nvml: Option<NvmlReader>,
    pawnio: Option<PawnIoReader>,
    lpcio: Option<LpcIoReader>,
    pawnio_needs_admin: bool,
    pdh: Option<PdhReader>,
    net_io: Option<NetIoReader>,
    cached_disks: Vec<DiskReading>,
    last_disk_refresh: Option<Instant>,
    last_hwinfo_probe: Option<Instant>,
    cached_fans: Vec<(String, String)>,
}

impl WindowsCollector {
    pub fn new() -> Self {
        let ncpu = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1);
        let cpu_name = read_cpu_name();
        let ram_speed_mhz = read_ram_speed_mhz();
        let fallback_gpu_names = enum_fallback_gpu_names();
        let adlx = AdlxReader::new();
        let has_discrete_amd = adlx.as_ref().is_some_and(|a| a.is_discrete);
        let nvml = if has_discrete_amd {
            None
        } else {
            NvmlReader::new()
        };
        let want_pdh_gpu = adlx.is_none() && nvml.is_none();
        let pdh = PdhReader::new(want_pdh_gpu);
        let net_io = NetIoReader::new();
        let (pawnio, pawnio_needs_admin) = PawnIoReader::new();
        let lpcio = if pawnio_needs_admin {
            None
        } else {
            LpcIoReader::new()
        };

        let mut c = Self {
            prev_idle: 0,
            prev_total: 0,
            ppi_buf: vec![ProcessorPowerInformation::default(); ncpu],
            cpu_name,
            ram_speed_mhz,
            fallback_gpu_names,
            adlx,
            nvml,
            pawnio,
            lpcio,
            pawnio_needs_admin,
            pdh,
            net_io,
            cached_disks: Vec::new(),
            last_disk_refresh: None,
            last_hwinfo_probe: None,
            cached_fans: Vec::new(),
        };
        let _ = c.read_cpu_usage();
        c
    }

    pub fn fan_descriptors(&self) -> Vec<(String, String)> {
        self.cached_fans.clone()
    }

    pub fn sample(&mut self) -> TelemetrySnapshot {
        let cpu_usage_pct = self.read_cpu_usage();
        let (ram_usage_pct, ram_used_mb, ram_total_mb) = read_memory();
        let base_mhz = self.read_cpu_base_mhz();

        let pdh_sample = self
            .pdh
            .as_mut()
            .map(|p| p.sample(base_mhz))
            .unwrap_or(PdhSample {
                cpu_mhz: None,
                gpu_usage: None,
                disk_read_mb_s: 0.0,
                disk_write_mb_s: 0.0,
            });
        let cpu_clock_mhz = pdh_sample.cpu_mhz.unwrap_or(base_mhz);
        let disk_read_mb_s = pdh_sample.disk_read_mb_s;
        let disk_write_mb_s = pdh_sample.disk_write_mb_s;

        if self
            .last_disk_refresh
            .is_none_or(|t| t.elapsed().as_secs() >= 5)
        {
            self.cached_disks = read_logical_disks();
            self.last_disk_refresh = Some(Instant::now());
        }
        let (net_up_kb_s, net_down_kb_s) = self
            .net_io
            .as_mut()
            .map(NetIoReader::sample)
            .unwrap_or((0.0, 0.0));

        let (mut cpu_temp_c, mut cpu_power_w) = self
            .pawnio
            .as_mut()
            .map(|p| p.sample())
            .unwrap_or((0.0, 0.0));

        let mut gpu_temp_c = 0.0f32;
        let mut gpu_usage_pct = pdh_sample.gpu_usage.unwrap_or(0.0);
        let mut gpu_power_w = 0.0f32;
        let mut gpu_clock_mhz = 0.0f32;
        let mut gpu_vram_used_mb = 0u64;
        let mut gpu_vram_total_mb = 0u64;
        let mut gpus: Vec<GpuReading> = Vec::new();
        let mut fans = self
            .lpcio
            .as_mut()
            .map(LpcIoReader::read_fans)
            .unwrap_or_default();

        if let Some(ref adlx) = self.adlx {
            let (adlx_gpus, primary_idx) = adlx.sample_all();
            if !adlx_gpus.is_empty() {
                if let Some(primary) = adlx_gpus.get(primary_idx).or_else(|| adlx_gpus.first()) {
                    gpu_temp_c = primary.temp_c;
                    gpu_usage_pct = primary.usage_pct;
                    gpu_power_w = primary.power_w;
                    gpu_clock_mhz = primary.clock_mhz;
                    gpu_vram_used_mb = primary.vram_used_mb;
                    gpu_vram_total_mb = primary.vram_total_mb;
                    if primary.fan_rpm > 0 {
                        fans.push(FanReading {
                            id: "adlx/gpu_fan".to_string(),
                            label: "GPU Fan".to_string(),
                            rpm: primary.fan_rpm,
                        });
                    }
                }
                gpus = adlx_gpus;
            }
        } else if let Some(ref nvml) = self.nvml {
            let nv_gpus = nvml.sample_all();
            if let Some(primary) = nv_gpus.first() {
                gpu_temp_c = primary.temp_c;
                gpu_usage_pct = primary.usage_pct;
                gpu_power_w = primary.power_w;
                gpu_clock_mhz = primary.clock_mhz;
                gpu_vram_used_mb = primary.vram_used_mb;
                gpu_vram_total_mb = primary.vram_total_mb;
            }
            gpus = nv_gpus;
        }

        if gpus.is_empty() && !self.fallback_gpu_names.is_empty() {
            for (i, name) in self.fallback_gpu_names.iter().enumerate() {
                gpus.push(GpuReading {
                    name: name.clone(),
                    usage_pct: if i == 0 { gpu_usage_pct } else { 0.0 },
                    discrete: i == 0,
                    ..Default::default()
                });
            }
        }

        let mut psu_temp_c = 0.0f32;
        let mut psu_power_w = 0.0f32;
        let mut psu_fan_rpm = 0u32;
        let mut psu_source = "est(cpu+gpu)";
        let mut used_hwinfo = false;

        // Probe HWiNFO shared memory if any primary metric or mobo fan is missing.
        // Throttle failed checks to once every 5s to keep idle overhead near zero.
        let need_hwinfo =
            cpu_temp_c <= 0.0 || cpu_power_w <= 0.0 || gpu_temp_c <= 0.0 || fans.len() <= 1;
        if need_hwinfo
            && self
                .last_hwinfo_probe
                .is_none_or(|t| t.elapsed().as_secs() >= 5)
        {
            if let Some(hw) = read_hwinfo_sm2() {
                used_hwinfo = true;
                self.last_hwinfo_probe = None;
                if cpu_temp_c <= 0.0 && hw.cpu_temp_c > 0.0 {
                    cpu_temp_c = hw.cpu_temp_c;
                }
                if cpu_power_w <= 0.0 && hw.cpu_power_w > 0.0 {
                    cpu_power_w = hw.cpu_power_w;
                }
                if gpu_temp_c <= 0.0 && hw.gpu_temp_c > 0.0 {
                    gpu_temp_c = hw.gpu_temp_c;
                }
                if gpu_usage_pct <= 0.0 && hw.gpu_usage_pct > 0.0 {
                    gpu_usage_pct = hw.gpu_usage_pct;
                }
                if gpu_power_w <= 0.0 && hw.gpu_power_w > 0.0 {
                    gpu_power_w = hw.gpu_power_w;
                }
                if gpu_clock_mhz <= 0.0 && hw.gpu_clock_mhz > 0.0 {
                    gpu_clock_mhz = hw.gpu_clock_mhz;
                }
                if hw.psu_power_w > 0.0 {
                    psu_power_w = hw.psu_power_w;
                    psu_source = "hwinfo-psu";
                }
                if hw.psu_temp_c > 0.0 {
                    psu_temp_c = hw.psu_temp_c;
                }
                if hw.psu_fan_rpm > 0 {
                    psu_fan_rpm = hw.psu_fan_rpm;
                }
                fans.extend(hw.fans);
            } else {
                self.last_hwinfo_probe = Some(Instant::now());
            }
        }

        // Sync any HWiNFO-filled primary GPU metrics back into the primary GPU entry if present.
        let primary_idx = gpus.iter().position(|g| g.discrete).unwrap_or(0);
        if let Some(primary) = gpus.get_mut(primary_idx) {
            if primary.temp_c <= 0.0 && gpu_temp_c > 0.0 {
                primary.temp_c = gpu_temp_c;
            }
            if primary.usage_pct <= 0.0 && gpu_usage_pct > 0.0 {
                primary.usage_pct = gpu_usage_pct;
            }
            if primary.power_w <= 0.0 && gpu_power_w > 0.0 {
                primary.power_w = gpu_power_w;
            }
            if primary.clock_mhz <= 0.0 && gpu_clock_mhz > 0.0 {
                primary.clock_mhz = gpu_clock_mhz;
            }
        }

        self.cached_fans = fans
            .iter()
            .map(|f| (f.id.clone(), f.label.clone()))
            .collect();

        let source_note = source_label(
            self.adlx.is_some(),
            self.nvml.is_some(),
            self.pawnio.is_some(),
            used_hwinfo,
            self.pdh.is_some(),
        );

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
            source_note,
            needs_admin: self.pawnio_needs_admin && !used_hwinfo,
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

    fn read_cpu_base_mhz(&mut self) -> f32 {
        const PROCESSOR_INFORMATION: u32 = 11;
        let bytes =
            (self.ppi_buf.len() * mem::size_of::<ProcessorPowerInformation>()) as u32;
        let status = unsafe {
            CallNtPowerInformation(
                PROCESSOR_INFORMATION,
                ptr::null(),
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

fn source_label(
    adlx: bool,
    nvml: bool,
    pawnio: bool,
    hwinfo: bool,
    pdh: bool,
) -> &'static str {
    match (adlx, nvml, pawnio, hwinfo) {
        (true, _, true, true) => "win32+adlx+pawnio+hwinfo",
        (true, _, true, false) => "win32+adlx+pawnio",
        (true, _, false, true) => "win32+adlx+hwinfo",
        (true, _, false, false) => "win32+adlx",
        (false, true, true, true) => "win32+nvml+pawnio+hwinfo",
        (false, true, true, false) => "win32+nvml+pawnio",
        (false, true, false, true) => "win32+nvml+hwinfo",
        (false, true, false, false) => "win32+nvml",
        (false, false, true, true) => "win32+pawnio+hwinfo",
        (false, false, true, false) => "win32+pawnio",
        (false, false, false, true) => "win32+hwinfo",
        (false, false, false, false) if pdh => "win32+pdh",
        _ => "win32-basic",
    }
}

fn read_memory() -> (f32, u64, u64) {
    let mut st = MemoryStatusEx {
        dw_length: mem::size_of::<MemoryStatusEx>() as u32,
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

fn read_cpu_name() -> String {
    const HKEY_LOCAL_MACHINE: isize = 0x8000_0002u32 as isize;
    const KEY_READ: u32 = 0x0002_0019;
    const REG_SZ: u32 = 1;
    const REG_EXPAND_SZ: u32 = 2;
    unsafe {
        let mut key: isize = 0;
        let sub = wide_z(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0");
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, sub.as_ptr(), 0, KEY_READ, &mut key) != 0 {
            return String::new();
        }
        let val_name = wide_z("ProcessorNameString");
        let mut vtype = 0u32;
        let mut len = 0u32;
        let rc = RegQueryValueExW(
            key,
            val_name.as_ptr(),
            ptr::null_mut(),
            &mut vtype,
            ptr::null_mut(),
            &mut len,
        );
        if rc != 0 || len == 0 || (vtype != REG_SZ && vtype != REG_EXPAND_SZ) {
            RegCloseKey(key);
            return String::new();
        }
        let mut raw = vec![0u8; len as usize];
        let rc2 = RegQueryValueExW(
            key,
            val_name.as_ptr(),
            ptr::null_mut(),
            &mut vtype,
            raw.as_mut_ptr(),
            &mut len,
        );
        RegCloseKey(key);
        if rc2 != 0 {
            return String::new();
        }
        let u16_len = (len as usize) / 2;
        let w: Vec<u16> = raw[..u16_len * 2]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[lo, hi]| u16::from_le_bytes([lo, hi]))
            .collect();
        let end = w.iter().position(|&c| c == 0).unwrap_or(w.len());
        String::from_utf16_lossy(&w[..end]).trim().to_string()
    }
}

fn read_ram_speed_mhz() -> u32 {
    const RSMB_PROVIDER: u32 = 0x5253_4D42; // 'RSMB'
    unsafe {
        let needed = GetSystemFirmwareTable(RSMB_PROVIDER, 0, ptr::null_mut(), 0);
        if !(8..=16 * 1024 * 1024).contains(&needed) {
            return 0;
        }
        let mut buf = vec![0u8; needed as usize];
        let got = GetSystemFirmwareTable(RSMB_PROVIDER, 0, buf.as_mut_ptr().cast(), needed);
        if got < 8 || got as usize > buf.len() {
            return 0;
        }
        buf.truncate(got as usize);
        let table = crate::sysinfo::strip_windows_smbios_header(&buf);
        crate::sysinfo::smbios_ram_speed_mhz(table)
    }
}

fn enum_fallback_gpu_names() -> Vec<String> {
    const DISPLAY_DEVICE_MIRRORING_DRIVER: u32 = 0x0000_0008;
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
            let end = dd
                .device_string
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(dd.device_string.len());
            let name = String::from_utf16_lossy(&dd.device_string[..end])
                .trim()
                .to_string();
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

fn read_logical_disks() -> Vec<DiskReading> {
    const DRIVE_FIXED: u32 = 3;
    let mask = unsafe { GetLogicalDrives() };
    let mut disks = Vec::new();
    for bit in 0..26u8 {
        if (mask & (1u32 << bit)) == 0 {
            continue;
        }
        let letter = (b'A' + bit) as char;
        let mount = format!("{letter}:\\");
        let w = wide_z(&mount);
        if unsafe { GetDriveTypeW(w.as_ptr()) } != DRIVE_FIXED {
            continue;
        }
        let (mut free_avail, mut total_bytes, mut total_free) = (0u64, 0u64, 0u64);
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                w.as_ptr(),
                &mut free_avail,
                &mut total_bytes,
                &mut total_free,
            )
        };
        if ok == 0 || total_bytes == 0 {
            continue;
        }
        let gb = 1024.0 * 1024.0 * 1024.0;
        let used_bytes = total_bytes.saturating_sub(total_free);
        let total_gb = total_bytes as f32 / gb;
        let used_gb = used_bytes as f32 / gb;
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
    disks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mib_if_row_layout_matches_windows_sdk() {
        assert_eq!(mem::size_of::<MibIfRow>(), 860);
        assert_eq!(mem::align_of::<MibIfRow>(), 4);
    }

    #[test]
    fn live_windows_helpers_do_not_panic() {
        let _ = read_cpu_name();
        let _ = read_ram_speed_mhz();
        let _ = read_logical_disks();
        let _ = enum_fallback_gpu_names();
    }
}
