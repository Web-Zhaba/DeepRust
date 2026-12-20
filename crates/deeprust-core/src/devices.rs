//! DeepCool USB VID/PID catalog and protocol-family routing.
//!
//! Vendor ID `0x3633` (Beijing DeepCool Industries Co., Ltd.).
//! Device-family mappings are derived from clean-room/static inspection of DeepCool 1.2.18
//! (`WorkerService.updateDeviceParams` routing and renderer capability tables).

/// Official USB Vendor ID for DeepCool digital displays.
pub const DEEPCOOL_VID: u16 = 0x3633;

/// Wire-protocol family used by a given DeepCool Digital HID device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtocolFamily {
    /// Classic AK400/AK500/AK620 Digital (`0x10`, `0x13` temp / `0x4c` usage / `0xaa` init).
    AkClassic,
    /// AK400 Digital Pro (`0x68 0x01 0x01 0x0b`, 18-byte frame).
    AkPro01,
    /// AK500 Digital Pro (`0x68 0x01 0x02 0x0b`, 18-byte frame).
    AkPro02,
    /// AK620 Digital Pro / 0x03 variant (`0x68 0x01 0x03 0x0d`, 20-byte frame).
    AkPro03,
    /// AK620 Digital Pro / 0x04 variant (`0x68 0x01 0x04 0x0d`, 20-byte frame).
    AkPro04,
    /// CH170 / CH270 / CH160 / CH690 / CH760 Digital (`0x68 0x01 0x06 0x23`, 42-byte frame).
    ChDigital06,
    /// LQ-Series 0x07 variant (`0x68 0x01 0x07 0x0c`, 19-byte frame).
    LqSeries07,
    /// LQ-Series 0x08 variant (`0x68 0x01 0x08 0x0c`, 19-byte frame).
    LqSeries08,
}

impl ProtocolFamily {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AkClassic => "ak-classic",
            Self::AkPro01 => "ak-pro-01",
            Self::AkPro02 => "ak-pro-02",
            Self::AkPro03 => "ak-pro-03",
            Self::AkPro04 => "ak-pro-04",
            Self::ChDigital06 => "ch-digital-06",
            Self::LqSeries07 => "lq-07",
            Self::LqSeries08 => "lq-08",
        }
    }

    pub const fn supports_gpu_mode(self) -> bool {
        matches!(self, Self::ChDigital06)
    }

    pub const fn supports_psu_mode(self) -> bool {
        matches!(self, Self::ChDigital06)
    }

    pub const fn supports_fan_rotation(self) -> bool {
        matches!(self, Self::ChDigital06)
    }
}

/// Static specification of a known DeepCool Digital USB PID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceSpec {
    pub vid: u16,
    pub pid: u16,
    pub name: &'static str,
    pub category: &'static str,
    pub protocol: ProtocolFamily,
}

/// Known DeepCool Digital HID devices.
///
/// CH270-DIGITAL (`0x3633:0x0016`) is verified directly against attached hardware
/// and DeepCool 1.2.18 `WorkerService` dispatch. Other PIDs come from the same
/// dispatch table (`0x01/0x3b/0x3f`, `0x10..0x12`, `0x13/0x16/0x1b/0x1c/0x20`, `0x0d`).
pub const KNOWN_DEVICES: &[DeviceSpec] = &[
    // Priority target: Digital cases (CH170/CH270/CH160/CH690/CH760 family)
    DeviceSpec {
        vid: DEEPCOOL_VID,
        pid: 0x0016,
        name: "CH270-DIGITAL",
        category: "Digital Smart Case",
        protocol: ProtocolFamily::ChDigital06,
    },
    DeviceSpec {
        vid: DEEPCOOL_VID,
        pid: 0x0013,
        name: "CH170-DIGITAL",
        category: "Digital Smart Case",
        protocol: ProtocolFamily::ChDigital06,
    },
    DeviceSpec {
        vid: DEEPCOOL_VID,
        pid: 0x001b,
        name: "CH160-DIGITAL",
        category: "Digital Smart Case",
        protocol: ProtocolFamily::ChDigital06,
    },
    DeviceSpec {
        vid: DEEPCOOL_VID,
        pid: 0x001c,
        name: "CH760-DIGITAL",
        category: "Digital Smart Case",
        protocol: ProtocolFamily::ChDigital06,
    },
    DeviceSpec {
        vid: DEEPCOOL_VID,
        pid: 0x0020,
        name: "CH690-DIGITAL",
        category: "Digital Smart Case",
        protocol: ProtocolFamily::ChDigital06,
    },
    // AK Digital Pro coolers
    DeviceSpec {
        vid: DEEPCOOL_VID,
        pid: 0x0010,
        name: "AK400-DIGITAL-PRO",
        category: "Digital Air Cooler",
        protocol: ProtocolFamily::AkPro01,
    },
    DeviceSpec {
        vid: DEEPCOOL_VID,
        pid: 0x0011,
        name: "AK500-DIGITAL-PRO",
        category: "Digital Air Cooler",
        protocol: ProtocolFamily::AkPro02,
    },
    DeviceSpec {
        vid: DEEPCOOL_VID,
        pid: 0x0012,
        name: "AK620-DIGITAL-PRO",
        category: "Digital Air Cooler",
        protocol: ProtocolFamily::AkPro04,
    },
    // Classic AK / CH / LD / LS-SE / MORPHEUS Digital series (0x10 0x13/0x4c, init 0x10 0xaa)
    // PIDs 0x0001/0x003b/0x003f verified directly by tests/ak400-003b.test.cjs.
    // PIDs 0x0002..0x000a are mapped from WorkerService dispatch & constructor slot order in
    // DeepCool 1.2.18 (experimental until tested on physical units).
    DeviceSpec {
        vid: DEEPCOOL_VID,
        pid: 0x0001,
        name: "AK400-DIGITAL",
        category: "Digital Air Cooler",
        protocol: ProtocolFamily::AkClassic,
    },
    DeviceSpec {
        vid: DEEPCOOL_VID,
        pid: 0x003b,
        name: "AK400-DIGITAL",
        category: "Digital Air Cooler",
        protocol: ProtocolFamily::AkClassic,
    },
    DeviceSpec {
        vid: DEEPCOOL_VID,
        pid: 0x003f,
        name: "Nebula AK400 DIGITAL SE",
        category: "Digital Air Cooler",
        protocol: ProtocolFamily::AkClassic,
    },
    DeviceSpec {
        vid: DEEPCOOL_VID,
        pid: 0x0002,
        name: "AK620-DIGITAL",
        category: "Digital Air Cooler (experimental)",
        protocol: ProtocolFamily::AkClassic,
    },
    DeviceSpec {
        vid: DEEPCOOL_VID,
        pid: 0x0003,
        name: "AK500-DIGITAL",
        category: "Digital Air Cooler (experimental)",
        protocol: ProtocolFamily::AkClassic,
    },
    DeviceSpec {
        vid: DEEPCOOL_VID,
        pid: 0x0004,
        name: "AK500S-DIGITAL",
        category: "Digital Air Cooler (experimental)",
        protocol: ProtocolFamily::AkClassic,
    },
    DeviceSpec {
        vid: DEEPCOOL_VID,
        pid: 0x0005,
        name: "LD-Series",
        category: "Digital Liquid Cooler (experimental)",
        protocol: ProtocolFamily::AkClassic,
    },
    DeviceSpec {
        vid: DEEPCOOL_VID,
        pid: 0x0006,
        name: "CH560-DIGITAL",
        category: "Digital Smart Case (experimental)",
        protocol: ProtocolFamily::AkClassic,
    },
    DeviceSpec {
        vid: DEEPCOOL_VID,
        pid: 0x0007,
        name: "CH360-DIGITAL",
        category: "Digital Smart Case (experimental)",
        protocol: ProtocolFamily::AkClassic,
    },
    DeviceSpec {
        vid: DEEPCOOL_VID,
        pid: 0x0008,
        name: "MORPHEUS-DIGITAL",
        category: "Digital Smart Case (experimental)",
        protocol: ProtocolFamily::AkClassic,
    },
    DeviceSpec {
        vid: DEEPCOOL_VID,
        pid: 0x000a,
        name: "LS-SE-DIGITAL",
        category: "Digital Liquid Cooler (experimental)",
        protocol: ProtocolFamily::AkClassic,
    },
    // LQ-Series liquid coolers
    DeviceSpec {
        vid: DEEPCOOL_VID,
        pid: 0x000d,
        name: "LQ-Series",
        category: "Digital Liquid Cooler",
        protocol: ProtocolFamily::LqSeries08,
    },
];

/// Runtime-discovered DeepCool HID device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    pub path: String,
    pub vid: u16,
    pub pid: u16,
    pub product: String,
    pub manufacturer: String,
    pub serial: String,
    pub protocol: ProtocolFamily,
}

impl DeviceInfo {
    pub fn display_name(&self) -> &str {
        if !self.product.is_empty() {
            &self.product
        } else if let Some(spec) = lookup_device(self.vid, self.pid) {
            spec.name
        } else {
            "DeepCool Digital Device"
        }
    }
}

/// Look up a known device specification by USB VID/PID.
pub fn lookup_device(vid: u16, pid: u16) -> Option<&'static DeviceSpec> {
    KNOWN_DEVICES.iter().find(|d| d.vid == vid && d.pid == pid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ch270_is_mapped_to_protocol_06() {
        let spec = lookup_device(DEEPCOOL_VID, 0x0016).expect("CH270 must exist");
        assert_eq!(spec.name, "CH270-DIGITAL");
        assert_eq!(spec.protocol, ProtocolFamily::ChDigital06);
        assert!(spec.protocol.supports_gpu_mode());
        assert!(spec.protocol.supports_psu_mode());
    }

    #[test]
    fn expanded_catalog_contains_expected_pids() {
        assert_eq!(
            lookup_device(DEEPCOOL_VID, 0x0001).map(|s| s.protocol),
            Some(ProtocolFamily::AkClassic)
        );
        assert_eq!(
            lookup_device(DEEPCOOL_VID, 0x003b).map(|s| s.protocol),
            Some(ProtocolFamily::AkClassic)
        );
        assert_eq!(
            lookup_device(DEEPCOOL_VID, 0x0006).map(|s| s.name),
            Some("CH560-DIGITAL")
        );
        assert_eq!(
            lookup_device(DEEPCOOL_VID, 0x000d).map(|s| s.protocol),
            Some(ProtocolFamily::LqSeries08)
        );
        assert_eq!(
            lookup_device(DEEPCOOL_VID, 0x0012).map(|s| s.protocol),
            Some(ProtocolFamily::AkPro04)
        );
    }
}
