//! Multi-vendor USB HID motherboard RGB protocol constants, matchers, and encoders.
//!
//! Pure `std`, zero-allocation packet encoders verified against OpenRGB protocol layouts:
//! - **MSI Mystic Light USB** (`VID 0x1462`): 185-byte HID Feature Report (`0x52`).
//! - **Gigabyte RGB Fusion 2.0 USB** (`VID 0x048D`): 64-byte HID Feature Report (`0xCC`, BGR).
//! - **ASRock Polychrome USB** (`VID 0x26CE`): 64-byte HID payload (65-byte report with leading `0x00`).

use crate::rgb::{scale_brightness, RgbMode, CHANNEL_ALL, MAX_CONFIG_LEDS};

/// Supported motherboard RGB controller vendor / protocol families.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RgbVendor {
    AsusAura,
    MsiMysticLight,
    GigabyteRgbFusion2,
    AsrockPolychrome,
    Demo,
}

impl RgbVendor {
    /// All physical USB HID controller vendors in default detection priority order.
    pub const ALL: [Self; 4] = [
        Self::AsusAura,
        Self::MsiMysticLight,
        Self::GigabyteRgbFusion2,
        Self::AsrockPolychrome,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AsusAura => "asus_aura",
            Self::MsiMysticLight => "msi_mystic_light",
            Self::GigabyteRgbFusion2 => "gigabyte_rgb_fusion2",
            Self::AsrockPolychrome => "asrock_polychrome",
            Self::Demo => "demo",
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::AsusAura => "ASUS Aura USB",
            Self::MsiMysticLight => "MSI Mystic Light",
            Self::GigabyteRgbFusion2 => "Gigabyte RGB Fusion 2.0",
            Self::AsrockPolychrome => "ASRock Polychrome",
            Self::Demo => "Demo Simulator",
        }
    }

    pub const fn default_device_name(self) -> &'static str {
        match self {
            Self::AsusAura => "ASUS AURA LED Controller",
            Self::MsiMysticLight => "MSI Mystic Light Controller",
            Self::GigabyteRgbFusion2 => "Gigabyte RGB Fusion 2.0 Controller",
            Self::AsrockPolychrome => "ASRock Polychrome LED Controller",
            Self::Demo => "Demo ARGB Controller",
        }
    }

    pub(crate) const fn priority(self) -> u8 {
        match self {
            Self::AsusAura => 0,
            Self::MsiMysticLight => 1,
            Self::GigabyteRgbFusion2 => 2,
            Self::AsrockPolychrome => 3,
            Self::Demo => 4,
        }
    }
}

// ---------------------------------------------------------------------------
// MSI Mystic Light USB (VID 0x1462, 185-byte HID Feature Report 0x52)
// ---------------------------------------------------------------------------

/// Official USB Vendor ID for Micro-Star International (MSI).
pub const MSI_VID: u16 = 0x1462;
pub const MSI_MYSTIC_185_REPORT_ID: u8 = 0x52;
pub const MSI_MYSTIC_185_REPORT_SIZE: usize = 185;

/// Known MSI Mystic Light MS-7xxx motherboard controller PIDs (185-byte Feature Report `0x52`).
///
/// Detection additionally verifies the 185-byte feature report length (`HidP_GetCaps` on Windows,
/// descriptor / `HIDIOCGFEATURE` on Linux) and `buf[0] == 0x52` before any write is permitted.
pub const KNOWN_MSI_PIDS: &[u16] = &[
    // X470 / B450 / X570 / B550 / A520 / Z490
    0x7B85, 0x7C34, 0x7C35, 0x7C36, 0x7C37, 0x7C56, 0x7C70, 0x7C71, 0x7C73, 0x7C75, 0x7C80, 0x7C84,
    0x7C87, 0x7C90, 0x7C91, 0x7C92, 0x7C94, 0x7C95, 0x7C96,
    // Z590 / B560 / Z690 / B660 / X670 / B650 / Z790 / B760 / A620
    0x7D01, 0x7D06, 0x7D07, 0x7D08, 0x7D09, 0x7D13, 0x7D15, 0x7D17, 0x7D18, 0x7D25, 0x7D27, 0x7D28,
    0x7D30, 0x7D31, 0x7D32, 0x7D36, 0x7D41, 0x7D42, 0x7D43, 0x7D48, 0x7D52, 0x7D54, 0x7D59, 0x7D67,
    0x7D69, 0x7D70, 0x7D71, 0x7D73, 0x7D74, 0x7D75, 0x7D76, 0x7D77, 0x7D78, 0x7D86, 0x7D88, 0x7D89,
    0x7D90, 0x7D91, 0x7D93, 0x7D94, 0x7D95, 0x7D96, 0x7D98, 0x7D99, 0x7E01, 0x7E02, 0x7E06, 0x7E07,
    0x7E12, 0x7E16, 0x7E24, 0x7E26, 0x7E27, 0x7E28,
];

// Byte offsets inside OpenRGB `FeaturePacket_185`:
//   0:       report_id (0x52)
//   1..11:   j_rgb_1 (10B)
//   11..21:  j_pipe_1 (10B)
//   21..31:  j_pipe_2 (10B)
//   31..42:  j_rainbow_1 (10B + led_num at 41)
//   42..53:  j_rainbow_2 (10B + led_num at 52)
//   53..63:  j_corsair (10B)
//   63..74:  j_corsair_outerll120 (10B + count/pad at 73)
//   74..174: on_board_led[0..10] (10 * 10B)
//   174..184: j_rgb_2 (10B)
//   184:     save_data (0 = RAM only, 1 = persist)
pub const MSI_OFF_J_RGB_1: usize = 1;
pub const MSI_OFF_J_RAINBOW_1: usize = 31;
pub const MSI_OFF_J_RAINBOW_1_COUNT: usize = 41;
pub const MSI_OFF_J_RAINBOW_2: usize = 42;
pub const MSI_OFF_J_RAINBOW_2_COUNT: usize = 52;
pub const MSI_OFF_J_RGB_2: usize = 174;
pub const MSI_OFF_SAVE_DATA: usize = 184;

pub const MSI_MODE_OFF: u8 = 0x00;
pub const MSI_MODE_STATIC: u8 = 0x01;
pub const MSI_MODE_BREATHING: u8 = 0x02;
pub const MSI_MODE_FLASHING: u8 = 0x03;
pub const MSI_MODE_METEOR: u8 = 0x07;
pub const MSI_MODE_COLOR_SHIFT: u8 = 0x16;
pub const MSI_MODE_RAINBOW_WAVE: u8 = 0x19;

pub fn is_msi_mystic_light_pid(vid: u16, pid: u16) -> bool {
    vid == MSI_VID && (KNOWN_MSI_PIDS.contains(&pid) || (0x7A00..=0x7EFF).contains(&pid))
}

/// Map a [`RgbMode`] to the nearest MSI Mystic Light 185-byte hardware effect opcode.
pub const fn msi_mode_opcode(mode: RgbMode) -> u8 {
    match mode {
        RgbMode::Off => MSI_MODE_OFF,
        RgbMode::Static | RgbMode::TempReactive => MSI_MODE_STATIC,
        RgbMode::Breathing | RgbMode::HwBreathing | RgbMode::DualGradient => MSI_MODE_BREATHING,
        RgbMode::Pulse | RgbMode::HwFlashing => MSI_MODE_FLASHING,
        RgbMode::Comet | RgbMode::HwChaseFade => MSI_MODE_METEOR,
        RgbMode::ColorCycle | RgbMode::HwColorCycle => MSI_MODE_COLOR_SHIFT,
        RgbMode::RainbowWave | RgbMode::HwRainbow => MSI_MODE_RAINBOW_WAVE,
    }
}

/// Encode MSI `speedAndBrightnessFlags` byte with hardware-enable bit 7 (`0x80`) set.
///
/// Brightness `0..=100%` maps to `0..=10` in bits `2..=6`; speed `1..=10` maps to `0..=2` in bits `0..=1`.
pub fn msi_speed_brightness_flags(brightness_pct: u8, speed: u8) -> u8 {
    let bright_lvl = ((brightness_pct.min(100) as u16 + 5) / 10).min(10) as u8;
    let speed_lvl = match speed.clamp(1, 10) {
        1..=3 => 0,
        4..=7 => 1,
        _ => 2,
    };
    ((bright_lvl << 2) | (speed_lvl & 0x03)) | 0x80
}

fn write_msi_zone(
    report: &mut [u8; MSI_MYSTIC_185_REPORT_SIZE],
    offset: usize,
    mode_byte: u8,
    primary: [u8; 3],
    secondary: [u8; 3],
    flags: u8,
    color_flags: u8,
) {
    report[offset] = mode_byte;
    report[offset + 1] = primary[0];
    report[offset + 2] = primary[1];
    report[offset + 3] = primary[2];
    report[offset + 4] = flags;
    report[offset + 5] = secondary[0];
    report[offset + 6] = secondary[1];
    report[offset + 7] = secondary[2];
    report[offset + 8] = color_flags;
    // Byte offset + 9 (padding) is preserved from the device's existing feature report.
}

/// Mutate an existing 185-byte MSI Mystic Light feature report in place.
///
/// Unrelated zones (`j_pipe_*`, `j_corsair*`, `on_board_led*`) and per-zone padding bytes
/// are preserved untouched. Channel mapping:
/// - `0`: `JRGB1`
/// - `1`: `JRAINBOW1`
/// - `2`: `JRAINBOW2`
/// - `3`: `JRGB2`
/// - `CHANNEL_ALL`: all four headers above
#[allow(clippy::too_many_arguments)]
pub fn apply_msi_zone_update(
    report: &mut [u8; MSI_MYSTIC_185_REPORT_SIZE],
    target_channel: u8,
    mode: RgbMode,
    primary: [u8; 3],
    secondary: [u8; 3],
    brightness_pct: u8,
    speed: u8,
    led_count: u8,
    save_to_flash: bool,
) {
    report[0] = MSI_MYSTIC_185_REPORT_ID;
    let mode_byte = msi_mode_opcode(mode);
    let (c1, c2, flags, color_flags) = if mode == RgbMode::Off {
        ([0, 0, 0], [0, 0, 0], 0x00, 0x00)
    } else {
        let uses_color = !matches!(
            mode,
            RgbMode::RainbowWave | RgbMode::HwRainbow | RgbMode::ColorCycle | RgbMode::HwColorCycle
        );
        let cflags = if uses_color { 0x80 } else { 0x00 };
        let c2 = if mode == RgbMode::DualGradient {
            secondary
        } else {
            [0, 0, 0]
        };
        (
            primary,
            c2,
            msi_speed_brightness_flags(brightness_pct, speed),
            cflags,
        )
    };
    let clamped_leds = led_count.clamp(1, MAX_CONFIG_LEDS);
    let all = target_channel == CHANNEL_ALL;
    let ch = target_channel.min(3);

    if all || ch == 0 {
        write_msi_zone(
            report,
            MSI_OFF_J_RGB_1,
            mode_byte,
            c1,
            c2,
            flags,
            color_flags,
        );
    }
    if all || ch == 1 {
        write_msi_zone(
            report,
            MSI_OFF_J_RAINBOW_1,
            mode_byte,
            c1,
            c2,
            flags,
            color_flags,
        );
        report[MSI_OFF_J_RAINBOW_1_COUNT] = clamped_leds;
    }
    if all || ch == 2 {
        write_msi_zone(
            report,
            MSI_OFF_J_RAINBOW_2,
            mode_byte,
            c1,
            c2,
            flags,
            color_flags,
        );
        report[MSI_OFF_J_RAINBOW_2_COUNT] = clamped_leds;
    }
    if all || ch == 3 {
        write_msi_zone(
            report,
            MSI_OFF_J_RGB_2,
            mode_byte,
            c1,
            c2,
            flags,
            color_flags,
        );
    }
    report[MSI_OFF_SAVE_DATA] = u8::from(save_to_flash);
}

// ---------------------------------------------------------------------------
// Gigabyte RGB Fusion 2.0 USB (VID 0x048D, 64-byte HID Feature Report 0xCC)
// ---------------------------------------------------------------------------

/// Official USB Vendor ID for Integrated Technology Express (ITE) used by Gigabyte RGB Fusion 2.0.
pub const GIGABYTE_VID: u16 = 0x048D;
pub const KNOWN_GIGABYTE_PIDS: &[u16] = &[0x8297, 0x5702, 0x5711];

pub const FUSION2_REPORT_ID: u8 = 0xCC;
pub const FUSION2_REPORT_SIZE: usize = 64;
pub const FUSION2_ZONE_COUNT: u8 = 8;
pub const FUSION2_CMD_ZONE_BASE: u8 = 0x20;
pub const FUSION2_CMD_COMMIT: u8 = 0x28;

pub const FUSION2_EFFECT_STATIC: u8 = 0x01;
pub const FUSION2_EFFECT_PULSE: u8 = 0x02;
pub const FUSION2_EFFECT_FLASH: u8 = 0x03;
pub const FUSION2_EFFECT_COLOR_CYCLE: u8 = 0x04;
pub const FUSION2_EFFECT_DOUBLE_FLASH: u8 = 0x05;

pub fn is_gigabyte_fusion2_device(vid: u16, pid: u16) -> bool {
    vid == GIGABYTE_VID && KNOWN_GIGABYTE_PIDS.contains(&pid)
}

/// Convert speed (`1..=10`) to a Gigabyte RGB Fusion 2.0 hardware period in milliseconds.
pub const fn fusion2_period_ms(speed: u8) -> u16 {
    match speed {
        0 | 1 => 3000,
        2 => 2500,
        3 => 2000,
        4 => 1600,
        5 => 1200,
        6 => 950,
        7 => 750,
        8 => 550,
        9 => 400,
        _ => 250,
    }
}

/// Map a [`RgbMode`] to `(effect_type, color_rgb, max_brightness_0_100, period_ms)`.
pub fn fusion2_mode_params(
    mode: RgbMode,
    color: [u8; 3],
    brightness_pct: u8,
    speed: u8,
) -> (u8, [u8; 3], u8, u16) {
    let bright = brightness_pct.min(100);
    let period = fusion2_period_ms(speed);
    match mode {
        RgbMode::Off => (FUSION2_EFFECT_STATIC, [0, 0, 0], 0, 0),
        RgbMode::Static | RgbMode::TempReactive => (
            FUSION2_EFFECT_STATIC,
            scale_brightness(color, bright),
            if bright == 0 { 0 } else { 100 },
            0,
        ),
        RgbMode::Breathing | RgbMode::HwBreathing | RgbMode::DualGradient => {
            (FUSION2_EFFECT_PULSE, color, bright, period)
        }
        RgbMode::Pulse | RgbMode::HwFlashing => (FUSION2_EFFECT_FLASH, color, bright, period),
        RgbMode::ColorCycle | RgbMode::HwColorCycle | RgbMode::RainbowWave | RgbMode::HwRainbow => {
            (FUSION2_EFFECT_COLOR_CYCLE, [0, 0, 0], bright, period)
        }
        RgbMode::Comet | RgbMode::HwChaseFade => {
            (FUSION2_EFFECT_DOUBLE_FLASH, color, bright, period)
        }
    }
}

/// Build a 64-byte Gigabyte RGB Fusion 2.0 zone effect Feature Report (`0xCC`, `0x20..=0x27`).
///
/// Color payload uses **BGR** byte order at offsets `14..=16`.
pub fn build_fusion2_zone_packet(
    zone_idx: u8,
    effect: u8,
    color: [u8; 3],
    max_brightness: u8,
    period_ms: u16,
) -> [u8; FUSION2_REPORT_SIZE] {
    let z = zone_idx.min(FUSION2_ZONE_COUNT - 1);
    let mut pkt = [0u8; FUSION2_REPORT_SIZE];
    pkt[0] = FUSION2_REPORT_ID;
    pkt[1] = FUSION2_CMD_ZONE_BASE + z;
    pkt[2] = 1u8 << z;
    pkt[11] = effect;
    pkt[12] = max_brightness.min(100);
    pkt[13] = 0x00; // min_brightness
                    // Hardware expects BGR byte order at offsets 14..=16.
    pkt[14] = color[2];
    pkt[15] = color[1];
    pkt[16] = color[0];
    let p = period_ms.to_le_bytes();
    pkt[22..24].copy_from_slice(&p);
    pkt[24..26].copy_from_slice(&p);
    pkt[26..28].copy_from_slice(&p);
    pkt[28..30].copy_from_slice(&p);
    pkt
}

/// Build the 64-byte Gigabyte RGB Fusion 2.0 commit packet (`[0xCC, 0x28, 0xFF, ...]`).
pub fn build_fusion2_commit_packet() -> [u8; FUSION2_REPORT_SIZE] {
    let mut pkt = [0u8; FUSION2_REPORT_SIZE];
    pkt[0] = FUSION2_REPORT_ID;
    pkt[1] = FUSION2_CMD_COMMIT;
    pkt[2] = 0xFF;
    pkt
}

// ---------------------------------------------------------------------------
// ASRock Polychrome USB (VID 0x26CE, PID 0x01A2, 64-byte payload / 65-byte report)
// ---------------------------------------------------------------------------

/// Official USB Vendor ID for ASRock Incorporation.
pub const ASROCK_VID: u16 = 0x26CE;
pub const KNOWN_ASROCK_PIDS: &[u16] = &[0x01A2];

pub const POLYCHROME_PAYLOAD_SIZE: usize = 64;
pub const POLYCHROME_REPORT_SIZE: usize = 65; // Leading 0x00 HID report ID + 64-byte payload
pub const POLYCHROME_CMD_SET_ZONE: u8 = 0x10;

pub const POLYCHROME_MODE_OFF: u8 = 0x00;
pub const POLYCHROME_MODE_STATIC: u8 = 0x01;
pub const POLYCHROME_MODE_BREATHING: u8 = 0x02;
pub const POLYCHROME_MODE_STROBE: u8 = 0x03;
pub const POLYCHROME_MODE_SPECTRUM_CYCLE: u8 = 0x04;
pub const POLYCHROME_MODE_WAVE: u8 = 0x07;
pub const POLYCHROME_MODE_RAINBOW: u8 = 0x0E;

pub fn is_asrock_polychrome_device(vid: u16, pid: u16) -> bool {
    vid == ASROCK_VID && KNOWN_ASROCK_PIDS.contains(&pid)
}

/// Map a [`RgbMode`] to the ASRock Polychrome USB mode byte.
pub const fn polychrome_mode_byte(mode: RgbMode) -> u8 {
    match mode {
        RgbMode::Off => POLYCHROME_MODE_OFF,
        RgbMode::Static | RgbMode::TempReactive => POLYCHROME_MODE_STATIC,
        RgbMode::Breathing | RgbMode::HwBreathing | RgbMode::DualGradient => {
            POLYCHROME_MODE_BREATHING
        }
        RgbMode::Pulse | RgbMode::HwFlashing => POLYCHROME_MODE_STROBE,
        RgbMode::ColorCycle | RgbMode::HwColorCycle => POLYCHROME_MODE_SPECTRUM_CYCLE,
        RgbMode::Comet | RgbMode::HwChaseFade => POLYCHROME_MODE_WAVE,
        RgbMode::RainbowWave | RgbMode::HwRainbow => POLYCHROME_MODE_RAINBOW,
    }
}

/// Convert speed (`1..=10`) to Polychrome's inverted speed byte (`0xFF` slowest .. `0x00` fastest).
pub fn polychrome_speed_byte(speed: u8) -> u8 {
    let s = speed.clamp(1, 10) as u16;
    (((10 - s) * 255) / 9) as u8
}

/// Build an ASRock Polychrome USB `0x10` zone/all command report (`0x00` report ID + 64B payload).
pub fn build_polychrome_zone_packet(
    target_channel: u8,
    mode_byte: u8,
    color: [u8; 3],
    speed: u8,
    brightness_pct: u8,
) -> [u8; POLYCHROME_REPORT_SIZE] {
    let all = target_channel == CHANNEL_ALL;
    let mut pkt = [0u8; POLYCHROME_REPORT_SIZE];
    pkt[0] = 0x00; // HID report ID
    pkt[1] = POLYCHROME_CMD_SET_ZONE;
    pkt[2] = 0x00;
    pkt[3] = if all { 0x00 } else { target_channel.min(7) };
    pkt[4] = mode_byte;
    pkt[5] = color[0];
    pkt[6] = color[1];
    pkt[7] = color[2];
    pkt[8] = polychrome_speed_byte(speed);
    pkt[9] = ((brightness_pct.min(100) as u16) * 255 / 100) as u8;
    pkt[10] = u8::from(all);
    pkt
}

// ---------------------------------------------------------------------------
// Cross-Vendor Classification & HID Report Descriptor Scorers
// ---------------------------------------------------------------------------

/// Classify a USB `(vid, pid)` pair as a supported motherboard RGB controller vendor.
///
/// For MSI (`0x1462`), callers must additionally confirm the 185-byte `0x52` feature report
/// capability before opening or writing.
pub fn classify_rgb_vendor(vid: u16, pid: u16) -> Option<RgbVendor> {
    if crate::rgb::is_aura_device(vid, pid) {
        Some(RgbVendor::AsusAura)
    } else if is_msi_mystic_light_pid(vid, pid) {
        Some(RgbVendor::MsiMysticLight)
    } else if is_gigabyte_fusion2_device(vid, pid) {
        Some(RgbVendor::GigabyteRgbFusion2)
    } else if is_asrock_polychrome_device(vid, pid) {
        Some(RgbVendor::AsrockPolychrome)
    } else {
        None
    }
}

/// Score a HID report descriptor for MSI Mystic Light 185-byte Feature Report `0x52`.
///
/// Returns:
/// - `3`: Report ID `0x52` with a Feature payload of 184 or 185 bytes.
/// - `2`: Report ID `0x52` with any Feature item (caller still verifies live `HIDIOCGFEATURE`).
/// - `0`: No matching `0x52` Feature report.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn msi_descriptor_score(desc: &[u8]) -> u8 {
    let mut report_id: u8 = 0;
    let mut report_size: u32 = 0;
    let mut report_count: u32 = 0;
    let mut stack: Vec<(u8, u32, u32)> = Vec::new();
    let mut has_rid_52_feature = false;
    let mut rid_52_feature_bits: u32 = 0;

    let mut i = 0usize;
    while i < desc.len() {
        let prefix = desc[i];
        if prefix == 0xFE {
            if i + 2 >= desc.len() {
                break;
            }
            let data_len = desc[i + 1] as usize;
            i = i.saturating_add(3 + data_len);
            continue;
        }
        let size = match prefix & 0x03 {
            3 => 4,
            s => s as usize,
        };
        let tag_type = prefix & 0xFC;
        if i + 1 + size > desc.len() {
            break;
        }
        let data = &desc[i + 1..i + 1 + size];
        let val = match size {
            1 => data[0] as u32,
            2 => u16::from_le_bytes([data[0], data[1]]) as u32,
            4 => u32::from_le_bytes([data[0], data[1], data[2], data[3]]),
            _ => 0,
        };
        match tag_type {
            0x84 => report_id = val as u8, // Report ID
            0x74 => report_size = val,     // Report Size (bits)
            0x94 => report_count = val,    // Report Count
            0xA4 => stack.push((report_id, report_size, report_count)), // Push
            0xB4 => {
                // Pop
                if let Some((rid, rsz, rcnt)) = stack.pop() {
                    report_id = rid;
                    report_size = rsz;
                    report_count = rcnt;
                }
            }
            0xB0 if report_id == MSI_MYSTIC_185_REPORT_ID => {
                // Feature main item
                has_rid_52_feature = true;
                rid_52_feature_bits =
                    rid_52_feature_bits.saturating_add(report_size.saturating_mul(report_count));
            }
            _ => {}
        }
        i += 1 + size;
    }

    if !has_rid_52_feature {
        return 0;
    }
    let feature_bytes = rid_52_feature_bits / 8;
    if rid_52_feature_bits.is_multiple_of(8) && (feature_bytes == 184 || feature_bytes == 185) {
        3
    } else {
        2
    }
}

/// Score a HID report descriptor for Gigabyte RGB Fusion 2.0 (`UP 0xFF89` / `RID 0xCC`).
#[cfg(any(target_os = "linux", test))]
pub(crate) fn fusion2_descriptor_score(desc: &[u8]) -> u8 {
    let mut has_usage_page_ff89 = false;
    let mut has_report_id_cc = false;
    let mut i = 0usize;
    while i < desc.len() {
        let prefix = desc[i];
        if prefix == 0xFE {
            if i + 2 >= desc.len() {
                break;
            }
            let data_len = desc[i + 1] as usize;
            i = i.saturating_add(3 + data_len);
            continue;
        }
        let size = match prefix & 0x03 {
            3 => 4,
            s => s as usize,
        };
        let tag_type = prefix & 0xFC;
        if i + 1 + size > desc.len() {
            break;
        }
        let data = &desc[i + 1..i + 1 + size];
        if tag_type == 0x04 && size == 2 && data == [0x89, 0xFF] {
            has_usage_page_ff89 = true;
        } else if tag_type == 0x84 && size == 1 && data == [FUSION2_REPORT_ID] {
            has_report_id_cc = true;
        }
        i += 1 + size;
    }
    match (has_usage_page_ff89, has_report_id_cc) {
        (true, true) => 3,
        (true, false) | (false, true) => 2,
        (false, false) => 0,
    }
}

/// Score a HID report descriptor for ASRock Polychrome USB (prefer vendor usage page `>= 0xFF00`).
#[cfg(any(target_os = "linux", test))]
pub(crate) fn polychrome_descriptor_score(desc: &[u8]) -> u8 {
    let mut has_vendor_up = false;
    let mut i = 0usize;
    while i < desc.len() {
        let prefix = desc[i];
        if prefix == 0xFE {
            if i + 2 >= desc.len() {
                break;
            }
            let data_len = desc[i + 1] as usize;
            i = i.saturating_add(3 + data_len);
            continue;
        }
        let size = match prefix & 0x03 {
            3 => 4,
            s => s as usize,
        };
        let tag_type = prefix & 0xFC;
        if i + 1 + size > desc.len() {
            break;
        }
        let data = &desc[i + 1..i + 1 + size];
        if tag_type == 0x04 && size == 2 && data[1] == 0xFF {
            has_vendor_up = true;
        }
        i += 1 + size;
    }
    // 26CE:01A2 often advertises only one interface with joystick-like descriptors on Linux,
    // so never discard a readable Polychrome interface; just prefer vendor usage pages.
    if has_vendor_up {
        3
    } else {
        2
    }
}
