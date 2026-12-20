//! Zero-dependency USB HID transport.
//!
//! - **Linux**: scans `/sys/class/hidraw/hidraw*/device/uevent` and writes directly to
//!   `/dev/hidrawX` using `std::fs::File` (no `libhidapi`, no `libudev`, no `libusb`).
//! - **Windows**: enumerates HID interfaces using built-in `setupapi.dll`, `hid.dll`,
//!   and `kernel32.dll` (`WriteFile` with 64-byte output report).

use crate::devices::DeviceInfo;
use crate::protocol::HID_REPORT_SIZE;
use std::fmt;
use std::io;

#[derive(Debug)]
pub enum HidError {
    NotFound,
    PermissionDenied(String),
    Io(io::Error),
    UnsupportedOs,
}

impl fmt::Display for HidError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => write!(f, "no DeepCool Digital HID device found (VID 0x3633)"),
            Self::PermissionDenied(path) => write!(
                f,
                "permission denied opening {path} — install packaging/99-deeprust.rules and reload udev (or run as root)"
            ),
            Self::Io(e) => write!(f, "HID I/O error: {e}"),
            Self::UnsupportedOs => write!(f, "HID backend is not supported on this OS"),
        }
    }
}

impl std::error::Error for HidError {}

impl From<io::Error> for HidError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// Enumerate all connected DeepCool Digital HID devices.
pub fn list_devices() -> Vec<DeviceInfo> {
    #[cfg(target_os = "linux")]
    {
        linux::list_devices()
    }
    #[cfg(target_os = "windows")]
    {
        windows::list_devices()
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        Vec::new()
    }
}

/// Open handle to a DeepCool HID device for writing 64-byte output reports.
pub struct HidDeviceHandle {
    pub info: DeviceInfo,
    #[cfg(target_os = "linux")]
    file: std::fs::File,
    #[cfg(target_os = "windows")]
    handle: windows::OwnedHandle,
}

impl HidDeviceHandle {
    /// Open a specific discovered device.
    pub fn open(info: DeviceInfo) -> Result<Self, HidError> {
        #[cfg(target_os = "linux")]
        {
            let file = linux::open_hidraw(&info.path)?;
            Ok(Self { info, file })
        }
        #[cfg(target_os = "windows")]
        {
            let handle = windows::open_write(&info.path)?;
            Ok(Self { info, handle })
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        {
            let _ = info;
            Err(HidError::UnsupportedOs)
        }
    }

    /// Find and open the first matching DeepCool Digital device (optionally filtered by serial/PID).
    pub fn open_matching(serial: &str, pid: Option<u16>) -> Result<Self, HidError> {
        let devs = list_devices();
        let chosen = devs
            .into_iter()
            .find(|d| {
                let sn_ok = serial.is_empty() || d.serial.eq_ignore_ascii_case(serial);
                let pid_ok = pid.is_none_or(|p| d.pid == p);
                sn_ok && pid_ok
            })
            .ok_or(HidError::NotFound)?;
        Self::open(chosen)
    }

    /// Write a fixed 64-byte HID output report.
    pub fn write_report(&mut self, report: &[u8; HID_REPORT_SIZE]) -> Result<(), HidError> {
        #[cfg(target_os = "linux")]
        {
            use std::io::Write;
            self.file.write_all(report)?;
            self.file.flush()?;
            Ok(())
        }
        #[cfg(target_os = "windows")]
        {
            windows::write_report(&self.handle, report)
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        {
            let _ = report;
            Err(HidError::UnsupportedOs)
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::HidError;
    use crate::devices::{lookup_device, DeviceInfo, ProtocolFamily, DEEPCOOL_VID};
    use std::fs::{self, File, OpenOptions};
    use std::io;

    pub fn list_devices() -> Vec<DeviceInfo> {
        let mut out = Vec::new();
        let Ok(entries) = fs::read_dir("/sys/class/hidraw") else {
            return out;
        };
        let mut nodes: Vec<_> = entries.flatten().collect();
        nodes.sort_by_key(|e| e.file_name());

        for entry in nodes {
            let name = entry.file_name();
            let name_s = name.to_string_lossy();
            let uevent_path = entry.path().join("device/uevent");
            let Ok(uevent) = fs::read_to_string(&uevent_path) else {
                continue;
            };
            let mut vid: u16 = 0;
            let mut pid: u16 = 0;
            let mut product = String::new();
            let mut serial = String::new();

            for line in uevent.lines() {
                if let Some(id_val) = line.strip_prefix("HID_ID=") {
                    // Format: BUS:VID:PID (hex, e.g. 0003:00003633:00000016)
                    let mut parts = id_val.split(':');
                    let _bus = parts.next();
                    if let (Some(v), Some(p)) = (parts.next(), parts.next()) {
                        vid = u16::from_str_radix(v.trim_start_matches('0'), 16).unwrap_or(0);
                        pid = u16::from_str_radix(p.trim_start_matches('0'), 16).unwrap_or(0);
                        if v.chars().all(|c| c == '0') {
                            vid = 0;
                        }
                        if p.chars().all(|c| c == '0') {
                            pid = 0;
                        }
                    }
                } else if let Some(n) = line.strip_prefix("HID_NAME=") {
                    product = n.trim().to_string();
                } else if let Some(u) = line.strip_prefix("HID_UNIQ=") {
                    serial = u.trim().to_string();
                }
            }

            if vid != DEEPCOOL_VID {
                continue;
            }
            let protocol = lookup_device(vid, pid)
                .map(|s| s.protocol)
                .unwrap_or(ProtocolFamily::ChDigital06);
            out.push(DeviceInfo {
                path: format!("/dev/{name_s}"),
                vid,
                pid,
                product,
                manufacturer: "DC".to_string(),
                serial,
                protocol,
            });
        }
        out
    }

    pub fn open_hidraw(path: &str) -> Result<File, HidError> {
        match OpenOptions::new().write(true).open(path) {
            Ok(f) => Ok(f),
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                Err(HidError::PermissionDenied(path.to_string()))
            }
            Err(e) => Err(HidError::Io(e)),
        }
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use super::HidError;
    use crate::devices::{lookup_device, DeviceInfo, ProtocolFamily, DEEPCOOL_VID};
    use crate::protocol::HID_REPORT_SIZE;
    use std::ffi::c_void;
    use std::io;
    use std::ptr;

    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    #[repr(C)]
    struct SpDeviceInterfaceData {
        cb_size: u32,
        interface_class_guid: Guid,
        flags: u32,
        reserved: usize,
    }

    #[repr(C)]
    struct HiddAttributes {
        size: u32,
        vendor_id: u16,
        product_id: u16,
        version_number: u16,
    }

    const DIGCF_PRESENT: u32 = 0x02;
    const DIGCF_DEVICEINTERFACE: u32 = 0x10;
    const INVALID_HANDLE_VALUE: isize = -1;
    const OPEN_EXISTING: u32 = 3;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const FILE_SHARE_READ: u32 = 0x01;
    const FILE_SHARE_WRITE: u32 = 0x02;

    #[link(name = "hid")]
    extern "system" {
        fn HidD_GetHidGuid(hid_guid: *mut Guid);
        fn HidD_GetAttributes(handle: isize, attrs: *mut HiddAttributes) -> u8;
        fn HidD_GetProductString(handle: isize, buf: *mut u16, buf_len: u32) -> u8;
        fn HidD_GetManufacturerString(handle: isize, buf: *mut u16, buf_len: u32) -> u8;
        fn HidD_GetSerialNumberString(handle: isize, buf: *mut u16, buf_len: u32) -> u8;
    }

    #[link(name = "setupapi")]
    extern "system" {
        fn SetupDiGetClassDevsW(
            class_guid: *const Guid,
            enumerator: *const u16,
            hwnd_parent: isize,
            flags: u32,
        ) -> isize;
        fn SetupDiEnumDeviceInterfaces(
            dev_info_set: isize,
            dev_info_data: *const c_void,
            interface_class_guid: *const Guid,
            member_index: u32,
            interface_data: *mut SpDeviceInterfaceData,
        ) -> i32;
        fn SetupDiGetDeviceInterfaceDetailW(
            dev_info_set: isize,
            interface_data: *const SpDeviceInterfaceData,
            detail_data: *mut c_void,
            detail_size: u32,
            required_size: *mut u32,
            dev_info_data: *mut c_void,
        ) -> i32;
        fn SetupDiDestroyDeviceInfoList(dev_info_set: isize) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateFileW(
            name: *const u16,
            desired_access: u32,
            share_mode: u32,
            security_attrs: *const c_void,
            creation_disposition: u32,
            flags_and_attrs: u32,
            template_file: isize,
        ) -> isize;
        fn WriteFile(
            file: isize,
            buf: *const u8,
            len: u32,
            written: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
        fn CloseHandle(handle: isize) -> i32;
    }

    pub struct OwnedHandle(isize);

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if self.0 != INVALID_HANDLE_VALUE && self.0 != 0 {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    pub fn list_devices() -> Vec<DeviceInfo> {
        let mut out = Vec::new();
        let mut guid = Guid {
            data1: 0,
            data2: 0,
            data3: 0,
            data4: [0; 8],
        };
        unsafe { HidD_GetHidGuid(&mut guid) };

        let set = unsafe {
            SetupDiGetClassDevsW(&guid, ptr::null(), 0, DIGCF_PRESENT | DIGCF_DEVICEINTERFACE)
        };
        if set == INVALID_HANDLE_VALUE || set == 0 {
            return out;
        }

        let mut idx = 0u32;
        loop {
            let mut iface = SpDeviceInterfaceData {
                cb_size: std::mem::size_of::<SpDeviceInterfaceData>() as u32,
                interface_class_guid: Guid {
                    data1: 0,
                    data2: 0,
                    data3: 0,
                    data4: [0; 8],
                },
                flags: 0,
                reserved: 0,
            };
            let ok = unsafe {
                SetupDiEnumDeviceInterfaces(set, ptr::null(), &guid, idx, &mut iface)
            };
            idx += 1;
            if ok == 0 {
                break;
            }

            let mut required = 0u32;
            unsafe {
                SetupDiGetDeviceInterfaceDetailW(
                    set,
                    &iface,
                    ptr::null_mut(),
                    0,
                    &mut required,
                    ptr::null_mut(),
                );
            }
            if required < 6 {
                continue;
            }
            let mut buf = vec![0u8; required as usize];
            // SP_DEVICE_INTERFACE_DETAIL_DATA_W.cbSize is 8 on 64-bit Windows, 6 on 32-bit
            let cb_size: u32 = if cfg!(target_pointer_width = "64") { 8 } else { 6 };
            buf[..4].copy_from_slice(&cb_size.to_le_bytes());

            let ok = unsafe {
                SetupDiGetDeviceInterfaceDetailW(
                    set,
                    &iface,
                    buf.as_mut_ptr() as *mut c_void,
                    required,
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            };
            if ok == 0 {
                continue;
            }

            let path_u16: &[u16] = unsafe {
                std::slice::from_raw_parts(
                    buf.as_ptr().add(4) as *const u16,
                    (buf.len() - 4) / 2,
                )
            };
            let end = path_u16.iter().position(|&c| c == 0).unwrap_or(path_u16.len());
            let path = String::from_utf16_lossy(&path_u16[..end]);

            // Zero-access query handle reads VID/PID/strings without fighting DeepCool.exe
            let h = unsafe {
                CreateFileW(
                    path_u16.as_ptr(),
                    0,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    ptr::null(),
                    OPEN_EXISTING,
                    0,
                    0,
                )
            };
            if h == INVALID_HANDLE_VALUE || h == 0 {
                continue;
            }
            let owned = OwnedHandle(h);
            let mut attrs = HiddAttributes {
                size: std::mem::size_of::<HiddAttributes>() as u32,
                vendor_id: 0,
                product_id: 0,
                version_number: 0,
            };
            if unsafe { HidD_GetAttributes(owned.0, &mut attrs) } == 0 {
                continue;
            }
            if attrs.vendor_id != DEEPCOOL_VID {
                continue;
            }
            let product = read_hid_string(owned.0, HidD_GetProductString);
            let manufacturer = read_hid_string(owned.0, HidD_GetManufacturerString);
            let serial = read_hid_string(owned.0, HidD_GetSerialNumberString);
            let protocol = lookup_device(attrs.vendor_id, attrs.product_id)
                .map(|s| s.protocol)
                .unwrap_or(ProtocolFamily::ChDigital06);

            out.push(DeviceInfo {
                path,
                vid: attrs.vendor_id,
                pid: attrs.product_id,
                product,
                manufacturer,
                serial,
                protocol,
            });
        }

        unsafe {
            SetupDiDestroyDeviceInfoList(set);
        }
        out
    }

    pub fn open_write(path: &str) -> Result<OwnedHandle, HidError> {
        let mut wide: Vec<u16> = path.encode_utf16().collect();
        wide.push(0);
        let h = unsafe {
            CreateFileW(
                wide.as_ptr(),
                GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                ptr::null(),
                OPEN_EXISTING,
                0,
                0,
            )
        };
        if h == INVALID_HANDLE_VALUE || h == 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(5) || err.raw_os_error() == Some(32) {
                return Err(HidError::PermissionDenied(path.to_string()));
            }
            return Err(HidError::Io(err));
        }
        Ok(OwnedHandle(h))
    }

    pub fn write_report(handle: &OwnedHandle, report: &[u8; HID_REPORT_SIZE]) -> Result<(), HidError> {
        let mut written = 0u32;
        let ok = unsafe {
            WriteFile(
                handle.0,
                report.as_ptr(),
                report.len() as u32,
                &mut written,
                ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(HidError::Io(io::Error::last_os_error()));
        }
        Ok(())
    }

    fn read_hid_string(
        handle: isize,
        getter: unsafe extern "system" fn(isize, *mut u16, u32) -> u8,
    ) -> String {
        let mut buf = [0u16; 128];
        let ok = unsafe { getter(handle, buf.as_mut_ptr(), (buf.len() * 2) as u32) };
        if ok == 0 {
            return String::new();
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end])
    }
}
