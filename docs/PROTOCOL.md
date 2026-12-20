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

| PID | Model | Protocol Family |
|---|---|---|
| `0x0016` | CH270-DIGITAL | `0x68 0x01 0x06 0x23` (42B active, 64B report) |
| `0x0013` | CH170-DIGITAL | `0x68 0x01 0x06 0x23` |
| `0x001b` | CH160-DIGITAL | `0x68 0x01 0x06 0x23` |
| `0x001c` | CH760-DIGITAL | `0x68 0x01 0x06 0x23` |
| `0x0020` | CH690-DIGITAL | `0x68 0x01 0x06 0x23` |
| `0x0010` | AK400-DIGITAL-PRO | `0x68 0x01 0x01 0x0b` (18B active) |
| `0x0011` | AK500-DIGITAL-PRO | `0x68 0x01 0x02 0x0b` (18B active) |
| `0x0012` | AK620-DIGITAL-PRO | `0x68 0x01 0x04 0x0d` (20B active) |
| `0x0001`, `0x003b` | AK400-DIGITAL | Classic `0x10 0x13` / `0x10 0x4c` / `0x10 0xaa` |
| `0x003f` | Nebula AK400 DIGITAL SE | Classic `0x10 0x13` / `0x10 0x4c` / `0x10 0xaa` |
| `0x000d` | LQ-Series | `0x68 0x01 0x08 0x0c` (19B active) |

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

## CH270-DIGITAL (`0x06`, 42-byte active frame)

### Telemetry Update

| Offset | Size | Field | Encoding |
|---|---|---|---|
| `0` | 1 | Report ID | `0x10` |
| `1` | 1 | Start | `0x68` |
| `2` | 1 | Version | `0x01` |
| `3` | 1 | Device type | `0x06` |
| `4` | 1 | Payload length | `0x23` (35 bytes: `[5..=39]`) |
| `5` | 1 | Subcommand | `0x01` |
| `6` | 1 | Submode | `0x02`/`0x03` CPU, `0x05`/`0x06` GPU, `0x04` PSU |
| `7..8` | 2 | CPU Power | `u16` BE (Watts) |
| `9` | 1 | Unit | `0x00` = °C, `0x01` = °F |
| `10..13` | 4 | CPU Temp | `f32` BE (IEEE 754) |
| `14` | 1 | CPU Usage | `u8` (0–100) |
| `15..16` | 2 | CPU Clock | `u16` BE (MHz) |
| `17..18` | 2 | CPU Fan RPM | `u16` BE |
| `19..20` | 2 | GPU Power | `u16` BE (Watts) |
| `21..24` | 4 | GPU Temp | `f32` BE (IEEE 754) |
| `25` | 1 | GPU Usage | `u8` (0–100) |
| `26..27` | 2 | GPU Clock | `u16` BE (MHz) |
| `28..29` | 2 | Reserved | `0x00, 0x00` |
| `30..33` | 4 | Unit offset | `f32` BE (`0.0` for °C, `32.0` for °F) |
| `34..39` | 6 | Padding | `0x00 * 6` |
| `40` | 1 | Checksum | `sum(bytes[1..40]) & 0xFF` |
| `41` | 1 | Trailer | `0x16` |

### Display Off (Blank)

```text
10 68 01 06 23 01 [34 zero bytes] 93 16 [22 zero bytes]
```

Checksum verification: `(0x68 + 0x01 + 0x06 + 0x23 + 0x01) & 0xFF == 0x93`.

## Verification Status

- Checksum math and framing match DeepCool 1.2.18 static bytecode for `0x01`, `0x04`, `0x06` (close), `0x07`, and `0x08` (`LQ-Series`), plus classic `0x13`/`0x4c`.
- **Open live check**: on the author's Windows host during initial analysis, `DeepCool.exe` held exclusive access to `0x3633:0x0016`, so live visual confirmation of offsets `[6..39]` (especially submode `0x02..0x06`, fan RPM vs clock slot order, and °F offset behavior) on the physical CH270-DIGITAL display should be run once official software is closed.
