//! Zero-bloat core library for DeepCool Digital displays.
//!
//! Designed for minimal memory footprint, instant startup, and near-zero CPU usage
//! on native Linux (`/dev/hidraw*`, `/proc/*`, `/sys/class/hwmon/*`, `/sys/class/drm/*`),
//! with direct Win32 support for development and testing on Windows.

pub mod config;
pub mod devices;
pub mod fan_control;
pub mod hid;
pub mod ipc;
pub mod logger;
pub mod protocol;
pub mod rgb;
pub mod rgb_vendors;
pub mod sysinfo;
pub mod telemetry;
#[cfg(target_os = "windows")]
mod win_util;

pub use config::{Config, DisplayMode, Language, RotateInterval, TempUnit, Theme};
pub use devices::{DeviceInfo, DeviceSpec, ProtocolFamily, DEEPCOOL_VID};
pub use fan_control::{
    apply_smoothness, evaluate_curve, CurvePoint, FanChannelConfig, FanChannelState,
    FanControlConfig, FanController, FanControllerStatus, FanPreset,
};
pub use hid::{HidDeviceHandle, HidError};
pub use protocol::{
    build_close_report, build_init_report, build_update_report, build_update_report_with_alert,
    HID_REPORT_SIZE,
};
pub use rgb::{
    list_rgb_devices, RgbConfig, RgbController, RgbDeviceInfo, RgbMode, RgbScene, RgbSceneId,
    RgbStatus, RgbTempSource, RgbVendor, CHANNEL_ALL, FAVORITE_COUNT,
};
pub use sysinfo::SystemSpecs;
pub use telemetry::{DiskReading, FanReading, GpuReading, TelemetryCollector, TelemetrySnapshot};
