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

/// Known DeepCool Digital HID devices (20 entries).
///
/// CH270-DIGITAL (`0x3633:0x0016`) is verified directly against attached hardware
/// and DeepCool 1.2.18 `WorkerService` dispatch. Other PIDs come from the same
/// dispatch table (`0x01/0x3b/0x3f`, `0x10..0x12`, `0x13/0x16/0x1b/0x1c/0x20`, `0x0d`).
/// Note: `ProtocolFamily::AkPro03` and `ProtocolFamily::LqSeries07` are implemented
/// wire-protocol variants with no verified catalog PID assigned yet.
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
    use std::collections::HashSet;

    const ALL_PROTOCOLS: [ProtocolFamily; 8] = [
        ProtocolFamily::AkClassic,
        ProtocolFamily::AkPro01,
        ProtocolFamily::AkPro02,
        ProtocolFamily::AkPro03,
        ProtocolFamily::AkPro04,
        ProtocolFamily::ChDigital06,
        ProtocolFamily::LqSeries07,
        ProtocolFamily::LqSeries08,
    ];

    fn protocol_variant_index(p: ProtocolFamily) -> usize {
        // Exhaustive match guarantees every ProtocolFamily variant is accounted for.
        match p {
            ProtocolFamily::AkClassic => 0,
            ProtocolFamily::AkPro01 => 1,
            ProtocolFamily::AkPro02 => 2,
            ProtocolFamily::AkPro03 => 3,
            ProtocolFamily::AkPro04 => 4,
            ProtocolFamily::ChDigital06 => 5,
            ProtocolFamily::LqSeries07 => 6,
            ProtocolFamily::LqSeries08 => 7,
        }
    }

    #[test]
    fn ch270_is_mapped_to_protocol_06() {
        let spec = lookup_device(DEEPCOOL_VID, 0x0016).expect("CH270 must exist");
        assert_eq!(spec.name, "CH270-DIGITAL");
        assert_eq!(spec.protocol, ProtocolFamily::ChDigital06);
        assert!(spec.protocol.supports_gpu_mode());
        assert!(spec.protocol.supports_psu_mode());
        assert!(spec.protocol.supports_fan_rotation());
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
            lookup_device(DEEPCOOL_VID, 0x003f).map(|s| s.protocol),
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

    #[test]
    fn known_devices_have_no_duplicate_pids_and_valid_metadata() {
        let mut seen_vid_pid = HashSet::new();
        for spec in KNOWN_DEVICES {
            assert_eq!(spec.vid, DEEPCOOL_VID, "unexpected VID for {}", spec.name);
            assert!(
                seen_vid_pid.insert((spec.vid, spec.pid)),
                "duplicate VID/PID {:04x}:{:04x} ({})",
                spec.vid,
                spec.pid,
                spec.name
            );
            assert!(
                !spec.name.trim().is_empty(),
                "empty name for {:04x}",
                spec.pid
            );
            assert!(
                !spec.category.trim().is_empty(),
                "empty category for {:04x}",
                spec.pid
            );
            assert_eq!(
                lookup_device(spec.vid, spec.pid),
                Some(spec),
                "lookup mismatch for {:04x}:{:04x}",
                spec.vid,
                spec.pid
            );
        }
        assert_eq!(KNOWN_DEVICES.len(), 20);
    }

    #[test]
    fn all_protocol_families_covered_with_unique_names_and_flags() {
        let mut seen_indices = HashSet::new();
        let mut seen_names = HashSet::new();
        for proto in ALL_PROTOCOLS {
            assert!(seen_indices.insert(protocol_variant_index(proto)));
            let name = proto.as_str();
            assert!(!name.trim().is_empty());
            assert!(seen_names.insert(name), "duplicate protocol name {name}");

            let is_ch06 = proto == ProtocolFamily::ChDigital06;
            assert_eq!(proto.supports_gpu_mode(), is_ch06);
            assert_eq!(proto.supports_psu_mode(), is_ch06);
            assert_eq!(proto.supports_fan_rotation(), is_ch06);
        }

        // Every protocol assigned in KNOWN_DEVICES belongs to ALL_PROTOCOLS.
        let mut catalog_protocols = HashSet::new();
        for spec in KNOWN_DEVICES {
            catalog_protocols.insert(protocol_variant_index(spec.protocol));
        }
        assert!(catalog_protocols.contains(&protocol_variant_index(ProtocolFamily::AkClassic)));
        assert!(catalog_protocols.contains(&protocol_variant_index(ProtocolFamily::AkPro01)));
        assert!(catalog_protocols.contains(&protocol_variant_index(ProtocolFamily::AkPro02)));
        assert!(catalog_protocols.contains(&protocol_variant_index(ProtocolFamily::AkPro04)));
        assert!(catalog_protocols.contains(&protocol_variant_index(ProtocolFamily::ChDigital06)));
        assert!(catalog_protocols.contains(&protocol_variant_index(ProtocolFamily::LqSeries08)));
        // AkPro03 and LqSeries07 are implemented wire protocols without verified catalog PIDs yet.
        assert!(!catalog_protocols.contains(&protocol_variant_index(ProtocolFamily::AkPro03)));
        assert!(!catalog_protocols.contains(&protocol_variant_index(ProtocolFamily::LqSeries07)));
    }

    #[test]
    fn lookup_device_and_display_name_fallbacks() {
        assert_eq!(lookup_device(0x0000, 0x0016), None);
        assert_eq!(lookup_device(DEEPCOOL_VID, 0xFFFF), None);

        let with_product = DeviceInfo {
            path: "/dev/hidraw0".to_string(),
            vid: DEEPCOOL_VID,
            pid: 0x0016,
            product: "Custom CH270".to_string(),
            manufacturer: "DC".to_string(),
            serial: String::new(),
            protocol: ProtocolFamily::ChDigital06,
        };
        assert_eq!(with_product.display_name(), "Custom CH270");

        let from_catalog = DeviceInfo {
            product: String::new(),
            ..with_product.clone()
        };
        assert_eq!(from_catalog.display_name(), "CH270-DIGITAL");

        let unknown = DeviceInfo {
            pid: 0xFFFF,
            product: String::new(),
            ..with_product
        };
        assert_eq!(unknown.display_name(), "DeepCool Digital Device");
    }
}
