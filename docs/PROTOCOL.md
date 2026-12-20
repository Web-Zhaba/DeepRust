# DeepCool Digital HID Protocol Notes (`0x3633`)

These notes document the wire protocol derived from static analysis of DeepCool 1.2.18 (`C:\DeepCool\resources\app.asar`) and read-only HID descriptor inspection of an attached **CH270-DIGITAL** chassis.

> No proprietary code, binaries, fonts, or media assets are included in this repository. All code in DeepRust is written from scratch under the MIT License.

## USB Identification

| Field | CH270-DIGITAL (Observed Live) |
|---|---|
| Vendor ID | `0x3633` |
| Product ID | `0x0016` |
| Product String | `CH270-DIGITAL` |
| Manufacturer | `DC` |
| Usage Page / Usage | `0x00FF` / `0x0001` |
| Input / Output / Feature Report Size | `64` / `64` / `64` bytes |

### Known PID Routing (from DeepCool 1.2.18 `WorkerService.updateDeviceParams`)

| PID | Model | Protocol Family | Hardware Status |
|---|---|---|---|
| `0x0016` | **CH270-DIGITAL** | `0x68 0x01 0x06 0x23` (42B active, 64B report) | **Confirmed working** |
| `0x0013` | CH170-DIGITAL | `0x68 0x01 0x06 0x23` | Unconfirmed (untested) |
| `0x001b` | CH160-DIGITAL | `0x68 0x01 0x06 0x23` | Unconfirmed (untested) |
| `0x001c` | CH760-DIGITAL | `0x68 0x01 0x06 0x23` | Unconfirmed (untested) |
| `0x0020` | CH690-DIGITAL | `0x68 0x01 0x06 0x23` | Unconfirmed (untested) |
| `0x0010` | AK400-DIGITAL-PRO | `0x68 0x01 0x01 0x0b` (18B active) | Unconfirmed (untested) |
| `0x0011` | AK500-DIGITAL-PRO | `0x68 0x01 0x02 0x0b` (18B active) | Unconfirmed (untested) |
| `0x0012` | AK620-DIGITAL-PRO | `0x68 0x01 0x04 0x0d` (20B active) | Unconfirmed (untested) |
| `0x0001`, `0x003b` | AK400-DIGITAL | Classic `0x10 0x13` / `0x10 0x4c` / `0x10 0xaa` | Unconfirmed (untested) |
| `0x003f` | Nebula AK400 DIGITAL SE | Classic `0x10 0x13` / `0x10 0x4c` / `0x10 0xaa` | Unconfirmed (untested) |
| `0x000d` | LQ-Series | `0x68 0x01 0x08 0x0c` (19B active) | Unconfirmed (untested) |
| `0x0002` | AK620-DIGITAL | Classic `0x10 0x13` / `0x10 0x4c` / `0x10 0xaa` | Experimental (untested) |
| `0x0003` | AK500-DIGITAL | Classic `0x10 0x13` / `0x10 0x4c` / `0x10 0xaa` | Experimental (untested) |
| `0x0004` | AK500S-DIGITAL | Classic `0x10 0x13` / `0x10 0x4c` / `0x10 0xaa` | Experimental (untested) |
| `0x0005` | LD-Series | Classic `0x10 0x13` / `0x10 0x4c` / `0x10 0xaa` | Experimental (untested) |
| `0x0006` | CH560-DIGITAL | Classic `0x10 0x13` / `0x10 0x4c` / `0x10 0xaa` | Experimental (untested) |
| `0x0007` | CH360-DIGITAL | Classic `0x10 0x13` / `0x10 0x4c` / `0x10 0xaa` | Experimental (untested) |
| `0x0008` | MORPHEUS-DIGITAL | Classic `0x10 0x13` / `0x10 0x4c` / `0x10 0xaa` | Experimental (untested) |
| `0x000a` | LS-SE-DIGITAL | Classic `0x10 0x13` / `0x10 0x4c` / `0x10 0xaa` | Experimental (untested) |

## `0x68` Framed Protocol Structure

Every frame is sent as a 64-byte HID Output Report starting with Report ID `0x10`:

```text
[0]         0x10        HID Report ID
[1]         0x68        Frame start
[2]         0x01        Version
[3]         dev_type    Protocol family (0x01..0x08)
[4]         length      Payload byte count ([5 .. 5+length-1])
[5..]       payload     Command and big-endian telemetry fields
[len-2]     checksum    sum(bytes[1 .. len-2]) & 0xFF
[len-1]     0x16        Frame trailer
[len..63]   0x00        Zero padding to 64 bytes
```

## CH270-DIGITAL (`0x06`, 42-byte active frame — Hardware Verified)

Verified byte-for-byte directly against a live **CH270-DIGITAL** (`0x3633:0x0016`) display via webcam pixel-diff sweeps across every single field and submode:

### Submodes (`byte[6]`)

| Submode | Bezel Indicator | Active Block | Slot 4 (Rightmost) |
|---|---|---|---|
| `0x02` | Top (`CPU`) | CPU (`[7..18]`) | `cpu_clock` (`[15..16]`, GHz) |
| `0x03` | Top (`CPU`) | CPU (`[7..18]`) | `cpu_fan` (`[17..18]`, RPM) |
| `0x04` | Middle (`GPU`) | GPU (`[19..27]`) | `gpu_clock` (`[26..27]`, GHz/MHz) |
| `0x05` | Bottom (`PSU`) | PSU (`[28..38]`) | `psu_alt_b` (`[37..38]`, e.g. PSU fan RPM) |
| `0x06` | Bottom (`PSU`) | PSU (`[28..38]`) | `psu_alt_a` (`[35..36]`) |

### Telemetry Update

| Offset | Size | Field | Encoding | Physical Slot |
|---|---|---|---|---|
| `0` | 1 | Report ID | `0x10` | — |
| `1` | 1 | Start | `0x68` | — |
| `2` | 1 | Version | `0x01` | — |
| `3` | 1 | Device type | `0x06` | — |
| `4` | 1 | Payload length | `0x23` (35 bytes: `[5..=39]`) | — |
| `5` | 1 | Subcommand | `0x01` | — |
| `6` | 1 | Submode | `0x02..=0x06` | Left mode LED |
| `7..8` | 2 | CPU Power | `u16` BE (Watts) | Slot 2 (CPU) |
| `9` | 1 | Unit | `0x00` = °C, `0x01` = °F (icon only!) | Unit icon |
| `10..13` | 4 | CPU Temp | `f32` BE (pre-converted °C or °F) | Slot 1 (CPU) |
| `14` | 1 | CPU Usage | `u8` (0–100) | Slot 3 (CPU) |
| `15..16` | 2 | CPU Clock | `u16` BE (MHz) | Slot 4 (`0x02`) |
| `17..18` | 2 | CPU Fan RPM | `u16` BE | Slot 4 (`0x03`) |
| `19..20` | 2 | GPU Power | `u16` BE (Watts) | Slot 2 (GPU) |
| `21..24` | 4 | GPU Temp | `f32` BE (pre-converted °C or °F) | Slot 1 (GPU) |
| `25` | 1 | GPU Usage | `u8` (0–100) | Slot 3 (GPU) |
| `26..27` | 2 | GPU Clock | `u16` BE (MHz) | Slot 4 (`0x04`) |
| `28..29` | 2 | PSU Power | `u16` BE (Watts) | Slot 2 (PSU) |
| `30..33` | 4 | PSU Temp | `f32` BE (pre-converted °C or °F) | Slot 1 (PSU) |
| `34` | 1 | PSU Usage | `u8` (0–100) | Slot 3 (PSU) |
| `35..36` | 2 | PSU Alt A | `u16` BE | Slot 4 (`0x06`) |
| `37..38` | 2 | PSU Alt B | `u16` BE (e.g. PSU Fan RPM) | Slot 4 (`0x05`) |
| `39` | 1 | Reserved | `0x00` | — |
| `40` | 1 | Checksum | `sum(bytes[1..40]) & 0xFF` | — |
| `41` | 1 | Trailer | `0x16` | — |

### Hardware Keepalive & Unit Behavior

- **Auto-sleep timeout:** CH270-DIGITAL automatically blanks its digits (leaving only the teal DeepCool accent LED lit) if no HID report arrives for several seconds. `deeprustd` sends a keepalive report every `2s` even when telemetry is unchanged.
- **Temperature unit (`[9]`):** `byte[9]` only toggles the `°C`/`°F` indicator icon — the firmware renders the raw `f32` value supplied in `[10..13]`, `[21..24]`, and `[30..33]`, so DeepRust pre-converts °C to °F before encoding.

### Display Off (Blank)

```text
10 68 01 06 23 01 [34 zero bytes] 93 16 [22 zero bytes]
```

Checksum verification: `(0x68 + 0x01 + 0x06 + 0x23 + 0x01) & 0xFF == 0x93`. Verified on physical hardware (turns all numeric segments off).

## Classic `0x10 0x13` / `0x10 0x4c` Bar-Graph Rule

Verified from DeepCool 1.2.18 `tests/ak400-003b.test.cjs`:
- Init packet: `[0x10, 0xaa, 0, 0, 0, 0, 0, 0, 0, 0, 0]` (zero-padded to 64B on HID write).
- Temp packet: `[0x10, 0x13, bar, d2, d1, d0, alert]`.
- Usage packet: `[0x10, 0x4c, bar, d2, d1, d0, alert]`.
- `bar = clamp(ceil(cpu_usage_pct / 10), 1, 10)` in **both** temperature and usage modes (e.g., `temp=95, usage=37` produces `bar=4`, `alert=1`).

## Verification Status

- **Confirmed working on physical hardware:** **CH270-DIGITAL (`3633:0016`, protocol `0x06`)** only — verified live across `CPU` (`0x02`/`0x03`), `GPU` (`0x04`), `PSU` (`0x05`/`0x06`), `°C`/`°F`, keepalive, and display-off (`0x93`).
- **PSU block (`[28..38]`)**: CH270-DIGITAL supports PSU power (`[28..29]`), temp (`[30..33]`), load % (`[34]`), and two secondary slots (`[35..36]`, `[37..38]`) for **any** PSU. DeepRust populates these from Linux `hwmon` PSU drivers (`corsairpsu`, `dr_power`, etc.) or Windows HWiNFO64 Shared Memory when available, and otherwise estimates watts from `cpu_power + gpu_power` plus load % from configured `psu_rated_w`.
- **Unconfirmed (static analysis only):** Checksum math and framing match DeepCool 1.2.18 static bytecode for `0x01`, `0x02`, `0x04`, `0x07`, and `0x08` (`LQ-Series`), plus classic `0x13`/`0x4c` (`tests/ak400-003b.test.cjs`), but none of those devices have been confirmed on physical hardware yet.
- **Experimental (unconfirmed):** Classic PIDs `0x0002..0x000a` are mapped from `WorkerService` constructor/dispatch order and have not been tested on physical hardware.
