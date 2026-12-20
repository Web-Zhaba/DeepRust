//! Wire-protocol packet encoders for DeepCool Digital HID displays.
//!
//! All HID reports are fixed-size 64-byte stack arrays (`[u8; 64]`) with Report ID `0x10`,
//! zero allocations, and wrapping byte-sum checksums (`sum(bytes[1..len-2]) & 0xFF`)
//! followed by frame trailer `0x16`.

use crate::config::{DisplayMode, TempUnit};
use crate::devices::ProtocolFamily;
use crate::telemetry::TelemetrySnapshot;

/// USB HID output report length reported by CH270-DIGITAL (`HidP_GetCaps`).
pub const HID_REPORT_SIZE: usize = 64;

/// Common HID Report ID used across DeepCool Digital segment displays.
pub const REPORT_ID: u8 = 0x10;

/// Start-of-frame marker for the `0x68` framed protocol family.
pub const FRAME_START: u8 = 0x68;

/// Protocol version byte in `0x68` frames.
pub const FRAME_VERSION: u8 = 0x01;

/// End-of-frame trailer byte in `0x68` frames.
pub const FRAME_END: u8 = 0x16;

/// Subcommand byte for telemetry/display updates.
pub const SUBCMD_DATA: u8 = 0x01;

/// Compute the 8-bit wrapping checksum over `frame_body` (`bytes[1..checksum_index]`).
#[inline]
pub fn checksum_mod256(frame_body: &[u8]) -> u8 {
    let mut sum: u8 = 0;
    for &b in frame_body {
        sum = sum.wrapping_add(b);
    }
    sum
}

/// Convert Celsius temperature to Fahrenheit (`floor(32 + 1.8 * c)`).
#[inline]
pub fn celsius_to_fahrenheit(c: f32) -> f32 {
    (32.0 + 1.8 * c).floor()
}

/// Convert a temperature to the selected unit.
#[inline]
pub fn convert_temp(temp_c: f32, unit: TempUnit) -> f32 {
    match unit {
        TempUnit::Celsius => temp_c,
        TempUnit::Fahrenheit => celsius_to_fahrenheit(temp_c),
    }
}

/// Sanitize a Celsius temperature and convert to `unit`, mapping non-finite and `<= 0.0`
/// values to `0.0` and clamping positive readings to `999.0`.
#[inline]
fn sanitize_temp(c: f32, unit: TempUnit) -> f32 {
    if !c.is_finite() || c <= 0.0 {
        return 0.0;
    }
    let t = convert_temp(c.min(999.0), unit);
    if !t.is_finite() || t <= 0.0 {
        0.0
    } else {
        t.min(999.0)
    }
}

/// Clamp and round a percentage to `0..=100`.
#[inline]
fn clamp_pct(v: f32) -> u8 {
    if !v.is_finite() || v <= 0.0 {
        0
    } else if v >= 100.0 {
        100
    } else {
        v.round() as u8
    }
}

/// Clamp and round a non-negative metric to `u16`.
#[inline]
fn clamp_u16(v: f32) -> u16 {
    if !v.is_finite() || v <= 0.0 {
        0
    } else if v >= u16::MAX as f32 {
        u16::MAX
    } else {
        v.round() as u16
    }
}

/// Build a zero-padded 64-byte `0x68` frame from `cmd_type`, `payload_len`, and a payload slice.
#[inline]
fn finish_68_frame(out: &mut [u8; HID_REPORT_SIZE], total_len: usize) {
    debug_assert!((8..=HID_REPORT_SIZE).contains(&total_len));
    let chk = checksum_mod256(&out[1..total_len - 2]);
    out[total_len - 2] = chk;
    out[total_len - 1] = FRAME_END;
}

/// Sub-mode byte encoded at index `[6]` of the CH270/CH170/CH160/CH690/CH760 `0x06` packet.
///
/// Verified directly against physical **CH270-DIGITAL** (`0x3633:0x0016`) hardware via webcam:
/// - `0x02` = CPU (top indicator), Slot 4 displays `cpu_clock` (`[15..16]`).
/// - `0x03` = CPU (top indicator), Slot 4 displays `cpu_fan` (`[17..18]`).
/// - `0x04` = GPU (middle indicator), displays `[19..27]`.
/// - `0x05` = PSU (bottom indicator), Slot 4 displays `[37..38]`.
/// - `0x06` = PSU (bottom indicator), Slot 4 displays `[35..36]`.
#[inline]
pub fn ch_digital_submode(mode: DisplayMode, alt_phase: bool) -> u8 {
    match mode {
        DisplayMode::Cpu => {
            if alt_phase {
                0x03
            } else {
                0x02
            }
        }
        DisplayMode::Gpu => 0x04,
        DisplayMode::Psu => {
            if alt_phase {
                0x06
            } else {
                0x05
            }
        }
    }
}

/// Build the 64-byte HID output report for **CH270-DIGITAL** (and CH170/CH160/CH690/CH760).
///
/// Frame layout (42 bytes active, zero-padded to 64 bytes), **verified byte-for-byte on live
/// physical CH270-DIGITAL (`3633:0x0016`) hardware**:
/// ```text
/// [0]      0x10       HID Report ID
/// [1]      0x68       Frame start
/// [2]      0x01       Protocol version
/// [3]      0x06       Device family (CH170/CH270/CH160/CH690/CH760)
/// [4]      0x23       Payload length (35 bytes: [5..=39])
/// [5]      0x01       Subcommand (display telemetry)
/// [6]      submode    0x02=CPU(GHz), 0x03=CPU(RPM), 0x04=GPU, 0x05=PSU(alt), 0x06=PSU(main)
/// [7..8]   cpu_power  u16 BE (watts)               — Slot 2 in CPU mode
/// [9]      unit       0x00=Celsius, 0x01=Fahrenheit (icon only; temps pre-converted)
/// [10..13] cpu_temp   f32 BE (degrees C or F)      — Slot 1 in CPU mode
/// [14]     cpu_usage  u8 (0..=100)                 — Slot 3 in CPU mode
/// [15..16] cpu_clock  u16 BE (MHz)                 — Slot 4 in 0x02
/// [17..18] cpu_fan    u16 BE (RPM)                 — Slot 4 in 0x03
/// [19..20] gpu_power  u16 BE (watts)               — Slot 2 in GPU mode
/// [21..24] gpu_temp   f32 BE (degrees C or F)      — Slot 1 in GPU mode
/// [25]     gpu_usage  u8 (0..=100)                 — Slot 3 in GPU mode
/// [26..27] gpu_clock  u16 BE (MHz)                 — Slot 4 in GPU mode
/// [28..29] psu_power  u16 BE (watts)               — Slot 2 in PSU mode
/// [30..33] psu_temp   f32 BE (degrees C or F)      — Slot 1 in PSU mode
/// [34]     psu_usage  u8 (0..=100)                 — Slot 3 in PSU mode
/// [35..36] psu_alt_a  u16 BE                       — Slot 4 in 0x06
/// [37..38] psu_alt_b  u16 BE (e.g. PSU fan RPM)    — Slot 4 in 0x05
/// [39]     0x00       Reserved
/// [40]     checksum   sum(bytes[1..40]) & 0xFF
/// [41]     0x16       Frame trailer
/// [42..63] 0x00       HID report padding
/// ```
pub fn build_ch_digital_06_report(
    snap: &TelemetrySnapshot,
    mode: DisplayMode,
    unit: TempUnit,
    alt_phase: bool,
    selected_fan_rpm: u16,
) -> [u8; HID_REPORT_SIZE] {
    let mut out = [0u8; HID_REPORT_SIZE];
    out[0] = REPORT_ID;
    out[1] = FRAME_START;
    out[2] = FRAME_VERSION;
    out[3] = 0x06;
    out[4] = 0x23;
    out[5] = SUBCMD_DATA;
    out[6] = ch_digital_submode(mode, alt_phase);

    let unit_byte: u8 = match unit {
        TempUnit::Celsius => 0x00,
        TempUnit::Fahrenheit => 0x01,
    };

    let cpu_power = clamp_u16(snap.cpu_power_w).to_be_bytes();
    let cpu_temp = sanitize_temp(snap.cpu_temp_c, unit).to_be_bytes();
    let cpu_usage = clamp_pct(snap.cpu_usage_pct);
    let cpu_clock = clamp_u16(snap.cpu_clock_mhz).to_be_bytes();
    let fan_rpm = selected_fan_rpm.to_be_bytes();

    let gpu_power = clamp_u16(snap.gpu_power_w).to_be_bytes();
    let gpu_temp = sanitize_temp(snap.gpu_temp_c, unit).to_be_bytes();
    let gpu_usage = clamp_pct(snap.gpu_usage_pct);
    let gpu_clock = clamp_u16(snap.gpu_clock_mhz).to_be_bytes();

    let psu_w = if snap.psu_power_w.is_finite() && snap.psu_power_w > 0.0 {
        snap.psu_power_w
    } else {
        let cpu = if snap.cpu_power_w.is_finite() && snap.cpu_power_w > 0.0 {
            snap.cpu_power_w
        } else {
            0.0
        };
        let gpu = if snap.gpu_power_w.is_finite() && snap.gpu_power_w > 0.0 {
            snap.gpu_power_w
        } else {
            0.0
        };
        cpu + gpu
    };
    let psu_power = clamp_u16(psu_w).to_be_bytes();
    let psu_temp = sanitize_temp(snap.psu_temp_c, unit).to_be_bytes();
    let psu_usage = clamp_pct(snap.psu_usage_pct);
    let psu_fan = snap.psu_fan_rpm.min(u16::MAX as u32) as u16;
    let psu_fan = psu_fan.to_be_bytes();

    // CPU block [7..19]
    out[7..9].copy_from_slice(&cpu_power);
    out[9] = unit_byte;
    out[10..14].copy_from_slice(&cpu_temp);
    out[14] = cpu_usage;
    out[15..17].copy_from_slice(&cpu_clock);
    out[17..19].copy_from_slice(&fan_rpm);

    // GPU block [19..28]
    out[19..21].copy_from_slice(&gpu_power);
    out[21..25].copy_from_slice(&gpu_temp);
    out[25] = gpu_usage;
    out[26..28].copy_from_slice(&gpu_clock);

    // PSU block [28..39]
    out[28..30].copy_from_slice(&psu_power);
    out[30..34].copy_from_slice(&psu_temp);
    out[34] = psu_usage;
    out[35..37].copy_from_slice(&psu_fan);
    out[37..39].copy_from_slice(&psu_fan);

    finish_68_frame(&mut out, 42);
    out
}

/// Build the 64-byte display-off report for **CH270-DIGITAL** (`0x68 0x01 0x06 0x23`).
///
/// Matches the exact checksum `0x93` observed in `updateSensorsParam` (`index.jsc` @259544..259630).
pub fn build_ch_digital_06_close_report() -> [u8; HID_REPORT_SIZE] {
    let mut out = [0u8; HID_REPORT_SIZE];
    out[0] = REPORT_ID;
    out[1] = FRAME_START;
    out[2] = FRAME_VERSION;
    out[3] = 0x06;
    out[4] = 0x23;
    out[5] = SUBCMD_DATA;
    finish_68_frame(&mut out, 42);
    out
}

/// Build an AK-Pro (`0x01` / `0x02`, 18-byte) telemetry report.
pub fn build_ak_pro_short_report(
    dev_type: u8,
    snap: &TelemetrySnapshot,
    unit: TempUnit,
    submode: u8,
) -> [u8; HID_REPORT_SIZE] {
    let mut out = [0u8; HID_REPORT_SIZE];
    out[0] = REPORT_ID;
    out[1] = FRAME_START;
    out[2] = FRAME_VERSION;
    out[3] = dev_type;
    out[4] = 0x0b;
    out[5] = SUBCMD_DATA;
    out[6] = 0x02;
    out[7] = submode;
    let power = clamp_u16(snap.cpu_power_w).to_be_bytes();
    out[8..10].copy_from_slice(&power);
    out[10] = if unit == TempUnit::Fahrenheit {
        0x01
    } else {
        0x00
    };
    let temp = sanitize_temp(snap.cpu_temp_c, unit).to_be_bytes();
    out[11..15].copy_from_slice(&temp);
    out[15] = clamp_pct(snap.cpu_usage_pct);
    finish_68_frame(&mut out, 18);
    out
}

/// Build an AK-Pro (`0x03` / `0x04`, 20-byte) telemetry report with CPU clock frequency.
pub fn build_ak_pro_freq_report(
    dev_type: u8,
    snap: &TelemetrySnapshot,
    unit: TempUnit,
    submode: u8,
) -> [u8; HID_REPORT_SIZE] {
    let mut out = [0u8; HID_REPORT_SIZE];
    out[0] = REPORT_ID;
    out[1] = FRAME_START;
    out[2] = FRAME_VERSION;
    out[3] = dev_type;
    out[4] = 0x0d;
    out[5] = SUBCMD_DATA;
    out[6] = 0x02;
    out[7] = submode;
    let power = clamp_u16(snap.cpu_power_w).to_be_bytes();
    out[8..10].copy_from_slice(&power);
    out[10] = if unit == TempUnit::Fahrenheit {
        0x01
    } else {
        0x00
    };
    let temp = sanitize_temp(snap.cpu_temp_c, unit).to_be_bytes();
    out[11..15].copy_from_slice(&temp);
    out[15] = clamp_pct(snap.cpu_usage_pct);
    let clock = clamp_u16(snap.cpu_clock_mhz).to_be_bytes();
    out[16..18].copy_from_slice(&clock);
    finish_68_frame(&mut out, 20);
    out
}

/// Build an LQ-Series (`0x07` / `0x08`, 19-byte) telemetry report.
pub fn build_lq_report(
    dev_type: u8,
    snap: &TelemetrySnapshot,
    unit: TempUnit,
    display_on: bool,
) -> [u8; HID_REPORT_SIZE] {
    let mut out = [0u8; HID_REPORT_SIZE];
    out[0] = REPORT_ID;
    out[1] = FRAME_START;
    out[2] = FRAME_VERSION;
    out[3] = dev_type;
    out[4] = 0x0c;
    out[5] = SUBCMD_DATA;
    out[6] = if display_on { 0x02 } else { 0x00 };
    let power = clamp_u16(snap.cpu_power_w).to_be_bytes();
    out[7..9].copy_from_slice(&power);
    out[9] = if unit == TempUnit::Fahrenheit {
        0x01
    } else {
        0x00
    };
    let temp = sanitize_temp(snap.cpu_temp_c, unit).to_be_bytes();
    out[10..14].copy_from_slice(&temp);
    out[14] = clamp_pct(snap.cpu_usage_pct);
    let clock = clamp_u16(snap.cpu_clock_mhz).to_be_bytes();
    out[15..17].copy_from_slice(&clock);
    finish_68_frame(&mut out, 19);
    out
}

/// Build a classic AK400/AK500/AK500S/AK620 Digital packet (`0x10`, `0x13` temp or `0x4c` usage).
///
/// Verified against DeepCool 1.2.18 `tests/ak400-003b.test.cjs`:
/// byte `[2]` (bar graph `1..=10`) tracks CPU usage (`ceil(usage_pct / 10)`), not temperature,
/// and byte `[6]` (temperature alarm) stays `1` when CPU temp >= 90°C in both modes.
pub fn build_ak_classic_report(
    value: u32,
    bar_usage_pct: f32,
    is_usage: bool,
    unit: TempUnit,
    temp_alert: bool,
) -> [u8; HID_REPORT_SIZE] {
    let mut out = [0u8; HID_REPORT_SIZE];
    out[0] = REPORT_ID;
    out[1] = if is_usage { 0x4c } else { 0x13 };
    let bar = (bar_usage_pct.max(0.0) / 10.0).ceil().clamp(1.0, 10.0) as u8;
    let clamped = value.min(999);
    out[2] = bar;
    out[3] = ((clamped / 100) % 10) as u8;
    out[4] = ((clamped / 10) % 10) as u8;
    out[5] = (clamped % 10) as u8;
    let over_floor = !is_usage
        && match unit {
            TempUnit::Celsius => value >= 90,
            TempUnit::Fahrenheit => value >= 194,
        };
    out[6] = u8::from(temp_alert || over_floor);
    out
}

/// Build the optional initialization packet sent once on device open.
pub fn build_init_report(protocol: ProtocolFamily) -> Option<[u8; HID_REPORT_SIZE]> {
    let mut out = [0u8; HID_REPORT_SIZE];
    match protocol {
        ProtocolFamily::AkClassic => {
            out[0] = REPORT_ID;
            out[1] = 0xaa;
            Some(out)
        }
        ProtocolFamily::AkPro01 => {
            let init = [0x10, 0x68, 0x01, 0x01, 0x02, 0x03, 0x01, 0x70, 0x16];
            out[..init.len()].copy_from_slice(&init);
            Some(out)
        }
        ProtocolFamily::LqSeries07 => {
            let init = [0x10, 0x68, 0x01, 0x07, 0x02, 0x02, 0x00, 0x00, 0x16];
            out[..init.len()].copy_from_slice(&init);
            finish_68_frame(&mut out, init.len());
            Some(out)
        }
        ProtocolFamily::ChDigital06
        | ProtocolFamily::AkPro02
        | ProtocolFamily::AkPro03
        | ProtocolFamily::AkPro04
        | ProtocolFamily::LqSeries08 => None,
    }
}

/// Build a telemetry update report for any supported device family using a custom
/// critical temperature threshold (in °C) for protocols with an alert flag (`AkClassic`).
pub fn build_update_report_with_alert(
    protocol: ProtocolFamily,
    snap: &TelemetrySnapshot,
    mode: DisplayMode,
    unit: TempUnit,
    alt_phase: bool,
    selected_fan_rpm: u16,
    crit_temp_c: f32,
) -> [u8; HID_REPORT_SIZE] {
    match protocol {
        ProtocolFamily::ChDigital06 => {
            build_ch_digital_06_report(snap, mode, unit, alt_phase, selected_fan_rpm)
        }
        ProtocolFamily::AkPro01 => build_ak_pro_short_report(0x01, snap, unit, 0x05),
        ProtocolFamily::AkPro02 => build_ak_pro_short_report(0x02, snap, unit, 0x05),
        ProtocolFamily::AkPro03 => build_ak_pro_freq_report(0x03, snap, unit, 0x08),
        ProtocolFamily::AkPro04 => build_ak_pro_freq_report(0x04, snap, unit, 0x08),
        ProtocolFamily::LqSeries07 => build_lq_report(0x07, snap, unit, true),
        ProtocolFamily::LqSeries08 => build_lq_report(0x08, snap, unit, true),
        ProtocolFamily::AkClassic => {
            let show_usage = alt_phase && mode != DisplayMode::Cpu;
            let alert = snap.cpu_temp_c >= crit_temp_c;
            let mut out = if show_usage {
                build_ak_classic_report(
                    clamp_pct(snap.cpu_usage_pct) as u32,
                    snap.cpu_usage_pct,
                    true,
                    unit,
                    alert,
                )
            } else {
                let t = sanitize_temp(snap.cpu_temp_c, unit).round() as u32;
                build_ak_classic_report(t, snap.cpu_usage_pct, false, unit, alert)
            };
            // Honor custom crit_temp_c directly instead of build_ak_classic_report's hardcoded 90°C floor.
            out[6] = u8::from(alert);
            out
        }
    }
}

/// Build a telemetry update report for any supported device family.
pub fn build_update_report(
    protocol: ProtocolFamily,
    snap: &TelemetrySnapshot,
    mode: DisplayMode,
    unit: TempUnit,
    alt_phase: bool,
    selected_fan_rpm: u16,
) -> [u8; HID_REPORT_SIZE] {
    build_update_report_with_alert(
        protocol,
        snap,
        mode,
        unit,
        alt_phase,
        selected_fan_rpm,
        90.0,
    )
}

/// Build a display-off (blank screen) report for any supported device family.
pub fn build_close_report(protocol: ProtocolFamily) -> [u8; HID_REPORT_SIZE] {
    let mut out = [0u8; HID_REPORT_SIZE];
    match protocol {
        ProtocolFamily::ChDigital06 => build_ch_digital_06_close_report(),
        ProtocolFamily::AkPro01 => {
            out[0] = REPORT_ID;
            out[1] = FRAME_START;
            out[2] = FRAME_VERSION;
            out[3] = 0x01;
            out[4] = 0x0b;
            out[5] = SUBCMD_DATA;
            out[6] = 0x00;
            out[7] = 0x05;
            finish_68_frame(&mut out, 18);
            out
        }
        ProtocolFamily::AkPro02 => {
            out[0] = REPORT_ID;
            out[1] = FRAME_START;
            out[2] = FRAME_VERSION;
            out[3] = 0x02;
            out[4] = 0x0b;
            out[5] = SUBCMD_DATA;
            out[6] = 0x00;
            out[7] = 0x05;
            finish_68_frame(&mut out, 18);
            out
        }
        ProtocolFamily::AkPro03 => {
            out[0] = REPORT_ID;
            out[1] = FRAME_START;
            out[2] = FRAME_VERSION;
            out[3] = 0x03;
            out[4] = 0x0d;
            out[5] = SUBCMD_DATA;
            out[6] = 0x00;
            out[7] = 0x05;
            finish_68_frame(&mut out, 20);
            out
        }
        ProtocolFamily::AkPro04 => {
            out[0] = REPORT_ID;
            out[1] = FRAME_START;
            out[2] = FRAME_VERSION;
            out[3] = 0x04;
            out[4] = 0x0d;
            out[5] = SUBCMD_DATA;
            out[6] = 0x00;
            out[7] = 0x05;
            finish_68_frame(&mut out, 20);
            out
        }
        ProtocolFamily::LqSeries07 => {
            let close = [
                0x10, 0x68, 0x01, 0x07, 0x0c, 0x01, 0x00, 0x00, 0x3c, 0x00, 0x42, 0x70, 0x00, 0x00,
                0x3c, 0x02, 0x58, 0x01, 0x16,
            ];
            out[..close.len()].copy_from_slice(&close);
            out
        }
        ProtocolFamily::LqSeries08 => {
            let close = [
                0x10, 0x68, 0x01, 0x08, 0x0c, 0x01, 0x00, 0x00, 0x3c, 0x00, 0x42, 0x70, 0x00, 0x00,
                0x3c, 0x02, 0x58, 0x02, 0x16,
            ];
            out[..close.len()].copy_from_slice(&close);
            out
        }
        ProtocolFamily::AkClassic => {
            out[0] = REPORT_ID;
            out[1] = 0x13;
            out
        }
    }
}

/// Active wire length (before zero padding to 64 bytes) for human-readable hex dumps.
pub const fn active_frame_len(protocol: ProtocolFamily) -> usize {
    match protocol {
        ProtocolFamily::ChDigital06 => 42,
        ProtocolFamily::AkPro01 | ProtocolFamily::AkPro02 => 18,
        ProtocolFamily::AkPro03 | ProtocolFamily::AkPro04 => 20,
        ProtocolFamily::LqSeries07 | ProtocolFamily::LqSeries08 => 19,
        ProtocolFamily::AkClassic => 11,
    }
}

/// Format bytes as compact lowercase hex into a stack-friendly `String`.
pub fn format_hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len().saturating_mul(3));
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 {
            s.push(' ');
        }
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ch270_close_packet_matches_reference_checksum() {
        let p = build_ch_digital_06_close_report();
        assert_eq!(&p[..6], &[0x10, 0x68, 0x01, 0x06, 0x23, 0x01]);
        assert!(p[6..40].iter().all(|&b| b == 0));
        assert_eq!(p[40], 0x93);
        assert_eq!(p[41], 0x16);
        assert!(p[42..].iter().all(|&b| b == 0));
    }

    #[test]
    fn ak_pro_04_close_packet_matches_reference() {
        let p = build_close_report(ProtocolFamily::AkPro04);
        assert_eq!(
            &p[..20],
            &[
                0x10, 0x68, 0x01, 0x04, 0x0d, 0x01, 0x00, 0x05, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x80,
                0x16
            ]
        );
    }

    #[test]
    fn lq_08_close_packet_matches_reference() {
        let p = build_close_report(ProtocolFamily::LqSeries08);
        assert_eq!(
            &p[..19],
            &[
                0x10, 0x68, 0x01, 0x08, 0x0c, 0x01, 0x00, 0x00, 0x3c, 0x00, 0x42, 0x70, 0x00, 0x00,
                0x3c, 0x02, 0x58, 0x02, 0x16
            ]
        );
    }

    #[test]
    fn ak_classic_temp_and_usage_packets_match_reference() {
        let p_temp = build_ak_classic_report(95, 37.0, false, TempUnit::Celsius, true);
        assert_eq!(&p_temp[..7], &[0x10, 0x13, 4, 0, 9, 5, 1]);
        let p_usage = build_ak_classic_report(37, 37.0, true, TempUnit::Celsius, true);
        assert_eq!(&p_usage[..7], &[0x10, 0x4c, 4, 0, 3, 7, 1]);
    }

    #[test]
    fn ch270_data_packet_fields_and_checksum() {
        let snap = TelemetrySnapshot {
            cpu_temp_c: 65.0,
            cpu_usage_pct: 42.4,
            cpu_power_w: 88.0,
            cpu_clock_mhz: 4650.0,
            gpu_temp_c: 54.0,
            gpu_usage_pct: 73.0,
            gpu_power_w: 195.0,
            gpu_clock_mhz: 2520.0,
            psu_power_w: 310.0,
            psu_temp_c: 39.0,
            psu_usage_pct: 41.0,
            psu_fan_rpm: 820,
            ram_usage_pct: 51.0,
            ..Default::default()
        };
        let p = build_ch_digital_06_report(&snap, DisplayMode::Cpu, TempUnit::Celsius, false, 1280);
        assert_eq!(p[0], 0x10);
        assert_eq!(p[1], 0x68);
        assert_eq!(p[2], 0x01);
        assert_eq!(p[3], 0x06);
        assert_eq!(p[4], 0x23);
        assert_eq!(p[5], 0x01);
        assert_eq!(p[6], 0x02); // CPU clock phase
        assert_eq!(u16::from_be_bytes([p[7], p[8]]), 88);
        assert_eq!(p[9], 0x00); // Celsius
        assert_eq!(f32::from_be_bytes([p[10], p[11], p[12], p[13]]), 65.0);
        assert_eq!(p[14], 42);
        assert_eq!(u16::from_be_bytes([p[15], p[16]]), 4650);
        assert_eq!(u16::from_be_bytes([p[17], p[18]]), 1280);
        assert_eq!(u16::from_be_bytes([p[19], p[20]]), 195);
        assert_eq!(f32::from_be_bytes([p[21], p[22], p[23], p[24]]), 54.0);
        assert_eq!(p[25], 73);
        assert_eq!(u16::from_be_bytes([p[26], p[27]]), 2520);
        assert_eq!(u16::from_be_bytes([p[28], p[29]]), 310);
        assert_eq!(f32::from_be_bytes([p[30], p[31], p[32], p[33]]), 39.0);
        assert_eq!(p[34], 41);
        assert_eq!(u16::from_be_bytes([p[35], p[36]]), 820);
        assert_eq!(u16::from_be_bytes([p[37], p[38]]), 820);
        assert_eq!(p[39], 0x00);
        assert_eq!(p[40], checksum_mod256(&p[1..40]));
        assert_eq!(p[41], 0x16);

        let p_gpu =
            build_ch_digital_06_report(&snap, DisplayMode::Gpu, TempUnit::Fahrenheit, false, 1280);
        assert_eq!(p_gpu[6], 0x04); // GPU mode (middle LED)
        assert_eq!(p_gpu[9], 0x01); // Fahrenheit
        assert_eq!(
            f32::from_be_bytes([p_gpu[10], p_gpu[11], p_gpu[12], p_gpu[13]]),
            celsius_to_fahrenheit(65.0)
        );
        assert_eq!(p_gpu[40], checksum_mod256(&p_gpu[1..40]));

        let p_psu =
            build_ch_digital_06_report(&snap, DisplayMode::Psu, TempUnit::Celsius, true, 1280);
        assert_eq!(p_psu[6], 0x06); // PSU alt phase (bottom LED)
        assert_eq!(p_psu[40], checksum_mod256(&p_psu[1..40]));
    }

    #[test]
    fn ak_classic_custom_crit_temp_alert() {
        let mut snap = TelemetrySnapshot {
            cpu_temp_c: 82.0,
            cpu_usage_pct: 50.0,
            ..Default::default()
        };

        let below = build_update_report_with_alert(
            ProtocolFamily::AkClassic,
            &snap,
            DisplayMode::Cpu,
            TempUnit::Celsius,
            false,
            0,
            85.0,
        );
        assert_eq!(below[6], 0);

        let at = build_update_report_with_alert(
            ProtocolFamily::AkClassic,
            &snap,
            DisplayMode::Cpu,
            TempUnit::Celsius,
            false,
            0,
            82.0,
        );
        assert_eq!(at[6], 1);

        // Above default 90°C, custom threshold 95°C must keep alert cleared.
        snap.cpu_temp_c = 92.0;
        let below_custom = build_update_report_with_alert(
            ProtocolFamily::AkClassic,
            &snap,
            DisplayMode::Cpu,
            TempUnit::Celsius,
            false,
            0,
            95.0,
        );
        assert_eq!(below_custom[6], 0);

        let above_custom = build_update_report_with_alert(
            ProtocolFamily::AkClassic,
            &snap,
            DisplayMode::Gpu,
            TempUnit::Celsius,
            true,
            0,
            92.0,
        );
        assert_eq!(above_custom[1], 0x4c);
        assert_eq!(above_custom[6], 1);
    }

    #[test]
    fn sanitize_temp_handles_non_finite_negative_and_clamp() {
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.0, -12.5] {
            assert_eq!(sanitize_temp(bad, TempUnit::Celsius), 0.0);
            assert_eq!(sanitize_temp(bad, TempUnit::Fahrenheit), 0.0);
        }
        assert_eq!(sanitize_temp(1200.0, TempUnit::Celsius), 999.0);
        assert_eq!(sanitize_temp(600.0, TempUnit::Fahrenheit), 999.0);
        assert_eq!(sanitize_temp(f32::MAX, TempUnit::Fahrenheit), 999.0);

        let snap = TelemetrySnapshot {
            cpu_temp_c: f32::NAN,
            gpu_temp_c: f32::INFINITY,
            psu_temp_c: -5.0,
            ..Default::default()
        };
        let ch =
            build_ch_digital_06_report(&snap, DisplayMode::Cpu, TempUnit::Fahrenheit, false, 0);
        assert_eq!(f32::from_be_bytes([ch[10], ch[11], ch[12], ch[13]]), 0.0);
        assert_eq!(f32::from_be_bytes([ch[21], ch[22], ch[23], ch[24]]), 0.0);
        assert_eq!(f32::from_be_bytes([ch[30], ch[31], ch[32], ch[33]]), 0.0);

        let pro_s = build_ak_pro_short_report(0x01, &snap, TempUnit::Celsius, 0x05);
        assert_eq!(
            f32::from_be_bytes([pro_s[11], pro_s[12], pro_s[13], pro_s[14]]),
            0.0
        );

        let pro_f = build_ak_pro_freq_report(0x04, &snap, TempUnit::Fahrenheit, 0x08);
        assert_eq!(
            f32::from_be_bytes([pro_f[11], pro_f[12], pro_f[13], pro_f[14]]),
            0.0
        );

        let lq = build_lq_report(0x08, &snap, TempUnit::Celsius, true);
        assert_eq!(f32::from_be_bytes([lq[10], lq[11], lq[12], lq[13]]), 0.0);
    }

    #[test]
    fn psu_power_fallback_guards_nan_and_negative() {
        let snap_nan = TelemetrySnapshot {
            psu_power_w: 0.0,
            cpu_power_w: f32::NAN,
            gpu_power_w: 180.0,
            ..Default::default()
        };
        let p =
            build_ch_digital_06_report(&snap_nan, DisplayMode::Psu, TempUnit::Celsius, false, 0);
        assert_eq!(u16::from_be_bytes([p[28], p[29]]), 180);

        let snap_neg = TelemetrySnapshot {
            psu_power_w: f32::INFINITY,
            cpu_power_w: -25.0,
            gpu_power_w: 200.0,
            ..Default::default()
        };
        let p2 =
            build_ch_digital_06_report(&snap_neg, DisplayMode::Psu, TempUnit::Celsius, false, 0);
        assert_eq!(u16::from_be_bytes([p2[28], p2[29]]), 200);
    }

    #[test]
    fn ak_classic_fahrenheit_alert_floor() {
        assert_eq!(
            build_ak_classic_report(193, 50.0, false, TempUnit::Fahrenheit, false)[6],
            0
        );
        assert_eq!(
            build_ak_classic_report(194, 50.0, false, TempUnit::Fahrenheit, false)[6],
            1
        );
        assert_eq!(
            build_ak_classic_report(200, 50.0, true, TempUnit::Fahrenheit, false)[6],
            0
        );
    }
}
