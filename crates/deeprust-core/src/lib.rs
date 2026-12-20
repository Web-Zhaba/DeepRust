//! Zero-bloat core library for DeepCool Digital displays.
//!
//! Designed for minimal memory footprint, instant startup, and near-zero CPU usage
//! on native Linux (`/dev/hidraw*`, `/proc/*`, `/sys/class/hwmon/*`, `/sys/class/drm/*`),
//! with direct Win32 support for development and testing on Windows.

pub mod config;
pub mod devices;
pub mod hid;
pub mod ipc;
pub mod protocol;
pub mod telemetry;

pub use config::{Config, DisplayMode, RotateInterval, TempUnit};
pub use devices::{DeviceInfo, DeviceSpec, ProtocolFamily, DEEPCOOL_VID};
pub use hid::{HidDeviceHandle, HidError};
pub use protocol::{build_close_report, build_init_report, build_update_report, HID_REPORT_SIZE};
pub use telemetry::{FanReading, TelemetryCollector, TelemetrySnapshot};
