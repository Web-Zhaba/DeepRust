# DeepRust MCP Server & IPC Guide

`deeprustd` includes a built-in, zero-dependency stdio **Model Context Protocol (MCP)** server (`protocolVersion: "2024-11-05"`) speaking newline-delimited JSON-RPC 2.0 over stdin/stdout.

When running with `--mcp`, `deeprustd` never writes non-JSON text to stdout.

## MCP Client Configuration

### Claude Desktop / Generic MCP Client

Add `deeprustd` to your MCP client configuration (for example, `claude_desktop_config.json`):

```json
{
  "mcpServers": {
    "deeprust": {
      "command": "deeprustd",
      "args": ["--mcp"]
    }
  }
}
```

### OpenCode (V2)

Add the server under `mcp.servers` in `~/.config/opencode/opencode.json` (use the absolute path to `deeprustd` so it works regardless of `PATH`):

```json
{
  "$schema": "https://opencode.ai/config.json",
  "mcp": {
    "servers": {
      "deeprust": {
        "type": "local",
        "command": ["/home/you/.local/bin/deeprustd", "--mcp"]
      }
    }
  }
}
```

Then verify the connection:

```sh
opencode mcp list
```

### Demo Mode (No Sensors / No Hardware Required)

To test integration without physical DeepCool hardware or sensor permissions:

```json
{
  "mcpServers": {
    "deeprust": {
      "command": "deeprustd",
      "args": ["--mcp", "--demo"]
    }
  }
}
```

You can also pass `--config /path/to/config.toml` if you use a non-default configuration file. When `--config` includes a directory component (for example, `/path/to/config.toml`), `rgb.toml` is resolved alongside it (`/path/to/rgb.toml`); otherwise the default `rgb.toml` path is used.

## Tool Reference

| Tool | Arguments | Description |
| --- | --- | --- |
| `list_devices` | *(none)* | List connected DeepCool Digital USB HID devices (`VID 0x3633`). |
| `get_status` | *(none)* | Sample current telemetry (`cpu_name`, `cpu`, `gpu`, `gpus[]`, `psu`, `ram`, `ram_speed_mhz`, `disks[]`, `disk_read_mb_s`, `disk_write_mb_s`, `net_up_kb_s`, `net_down_kb_s`, `fans[]`), active `config`, `source`/`psu_source`, and connected `device`/`protocol`. |
| `get_config` | *(none)* | Read all configuration fields from `config_path`. |
| `set_mode` | `mode`: `"cpu" \| "gpu" \| "psu" \| "auto"` | Update display mode, persist config, and notify a running Linux daemon via IPC if available. |
| `set_power` | `screen_on`: `boolean` | Turn the digital display on or off, persist config, and notify a running Linux daemon via IPC if available. |
| `get_log` | `lines` *(optional)*: integer `1..=500` (default `50`) | Return the tail of `deeprust.log` plus the current outgoing HID TX packet hex. |
| `get_specs` | *(none)* | Collect static hardware and OS specifications (`device_name`, `os_name`, `cpu_name`, `gpus[]`, `motherboard`, `memory_modules[]`, `storage_drives[]`) without WMI or PowerShell. |
| `get_rgb_status` | *(none)* | Read current motherboard/fan RGB lighting config (`rgb.toml`) and connected multi-vendor RGB controller info (`ASUS Aura`, `MSI Mystic Light`, `Gigabyte RGB Fusion 2.0`, `ASRock Polychrome`). |
| `set_rgb_lighting` | *(all optional)*: `enabled`, `mode`, `primary_color`, `secondary_color`, `brightness`, `speed`, `reverse`, `scene`, `target_channel` | Update motherboard/fan RGB lighting settings across supported controllers, save `rgb.toml` (skipped in `--demo` mode), and apply immediately. |

All tool calls return standard MCP content blocks (`{"content":[{"type":"text","text":"..."}]}`), with `isError: true` on invalid arguments, wrong JSON types, or unknown tool names. All tools enforce `additionalProperties: false`.

On Linux `get_specs`/`get_status` resolve GPU names from the local `pci.ids` database (`hwdata`/`pciutils`). If `/sys/firmware/dmi/tables/DMI` is root-only, the installer adds `/etc/tmpfiles.d/deeprust.conf` to make it world-readable; without that rule `memory_modules` falls back to total RAM from `/proc/meminfo`.

### `get_status` Fields

In addition to the summary objects (`cpu`, `gpu`, `psu`, `ram`, `config`, `device`, `fans`), `get_status` returns:

- `cpu_name` (`string`): Detected CPU model name (empty if unavailable).
- `gpus` (`array`): Per-GPU telemetry entries with `name`, `temp_c`, `usage_pct`, `power_w`, `clock_mhz`, `vram_used_mb`, `vram_total_mb`, and `discrete` (`boolean`).
- `ram_speed_mhz` (`integer`): Reported memory speed in MHz from SMBIOS (`0` if unavailable).
- `disks` (`array`): Logical disk / mount capacity entries with `label`, `mount`, `used_gb`, `total_gb`, and `usage_pct`.
- `disk_read_mb_s`, `disk_write_mb_s` (`number`): Aggregate disk read/write throughput in MB/s.
- `net_up_kb_s`, `net_down_kb_s` (`number`): Aggregate network transmit/receive throughput in KB/s.

### `get_specs` Fields

Calls `deeprust_core::sysinfo::SystemSpecs::collect(demo)` (respecting `--demo`) and returns:

- `device_name` (`string`): Host / computer name.
- `os_name` (`string`): Operating system name, architecture, and build/version.
- `cpu_name` (`string`): CPU model name.
- `gpus` (`string[]`): Detected display adapters.
- `motherboard` (`string`): Baseboard manufacturer and product name.
- `memory_modules` (`string[]`): Populated memory DIMMs from SMBIOS Type 17 (or total memory fallback).
- `storage_drives` (`string[]`): Detected physical storage drives.

### `get_rgb_status` Fields

Reads `rgb.toml` (resolved alongside `--config` when it has a parent directory and filename, or from the default `rgb.toml` path otherwise) and queries the first detected USB RGB controller across ASUS Aura (`0x0B05`), MSI Mystic Light (`0x1462`), Gigabyte RGB Fusion 2.0 (`0x048D`), and ASRock Polychrome (`0x26CE`) (`--demo` returns the simulated controller):

- `connected` (`boolean`): Whether a compatible RGB controller is connected.
- `vendor` (`string`): Controller vendor identifier (`"asus_aura"`, `"msi_mystic_light"`, `"gigabyte_rgb_fusion2"`, `"asrock_polychrome"`, `"demo"`, or `"none"` when disconnected).
- `device_name` (`string`): Controller name (empty if disconnected; `"Demo ARGB Controller"` in `--demo`).
- `firmware` (`string`): Controller firmware string (empty if unavailable; `"SIM-1.0"` in `--demo`).
- `enabled` (`boolean`): Master RGB lighting enabled flag.
- `mode` (`string`): Configured lighting mode.
- `primary_color`, `secondary_color` (`string`): Hex colors in `#RRGGBB` format.
- `brightness` (`integer`): Brightness percentage (`0..=100`).
- `speed` (`integer`): Animation speed (`1..=10`).
- `reverse` (`boolean`): Whether ring animation direction is reversed.
- `target_channel` (`string | integer`): `"all"` or header index `0..=3`.
- `scene` (`string`): Active scene (`"work"`, `"game"`, `"night"`, or `"none"`).
- `night_enabled` (`boolean`): Whether scheduled night dimming is enabled.

### `set_rgb_lighting` Schema & Behavior

Every argument is optional, strictly type-checked, and rejected with `isError: true` on wrong JSON type or out-of-range value:

| Parameter | JSON Schema Type | Constraints / Values |
| --- | --- | --- |
| `enabled` | `boolean` | Applied after `scene` and `mode`, so `{"mode": "static", "enabled": false}` stays disabled. |
| `mode` | `string` | `off`, `static`, `breathing`, `rainbow_wave`, `color_cycle`, `comet`, `dual_gradient`, `pulse`, `temp_reactive`, `hw_breathing`, `hw_flashing`, `hw_color_cycle`, `hw_rainbow`, `hw_chase_fade` (aliases accepted by `RgbMode::parse`). Clears `scene` and sets `enabled = (mode != "off")` before applying any explicit `enabled`. |
| `primary_color` | `string` | `#RRGGBB` hex color. Clears `scene`. |
| `secondary_color` | `string` | `#RRGGBB` hex color. Clears `scene`. |
| `brightness` | `integer` | `0..=100` (floats, strings, booleans, and out-of-range integers are rejected). |
| `speed` | `integer` | `1..=10` (floats, strings, booleans, and out-of-range integers are rejected). |
| `reverse` | `boolean` | Reverse ring animation direction. |
| `scene` | `string` | `work`, `game`, or `night` (applied first, before `mode` and `enabled`). |
| `target_channel` | `["string", "integer"]` | `"all"`, `"0"`..`"3"`, or integer `0..=3`. Any other value or type is rejected. |

Input schema:

```json
{
  "type": "object",
  "properties": {
    "enabled": { "type": "boolean" },
    "mode": {
      "type": "string",
      "description": "RGB mode (off, static, breathing, rainbow_wave, color_cycle, comet, dual_gradient, pulse, temp_reactive, hw_breathing, hw_flashing, hw_color_cycle, hw_rainbow, hw_chase_fade)."
    },
    "primary_color": {
      "type": "string",
      "description": "Primary color in #RRGGBB format."
    },
    "secondary_color": {
      "type": "string",
      "description": "Secondary color in #RRGGBB format."
    },
    "brightness": { "type": "integer", "minimum": 0, "maximum": 100 },
    "speed": { "type": "integer", "minimum": 1, "maximum": 10 },
    "reverse": { "type": "boolean" },
    "scene": {
      "type": "string",
      "description": "Scene preset: work, game, or night."
    },
    "target_channel": {
      "type": ["string", "integer"],
      "description": "Target ARGB header: \"all\", \"0\"..\"3\", or integer 0..3."
    }
  },
  "additionalProperties": false
}
```

When `effective_mode()` is `temp_reactive`, the server samples the real CPU or GPU temperature (matching `temp_source` in `rgb.toml`) and uses `crit_temp_c` from `config.toml` when applying to the controller. In non-demo mode, `rgb.toml` is saved so a running GUI can hot-reload even if no hardware controller is currently attached; check `connected` and `controller_error` in the response:

- `ok` (`boolean`)
- `mode` (`string`)
- `enabled` (`boolean`)
- `primary_color`, `secondary_color` (`string`)
- `brightness` (`integer`)
- `speed` (`integer`)
- `reverse` (`boolean`)
- `target_channel` (`string | integer`)
- `scene` (`string`)
- `connected` (`boolean`)
- `vendor` (`string`, `"none"` when disconnected)
- `controller_error` (`string`, empty if none)

Example call:

```json
{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"set_rgb_lighting","arguments":{"scene":"game","mode":"dual_gradient","primary_color":"#00D2FF","secondary_color":"#FF288C","brightness":85,"speed":6,"reverse":false,"target_channel":"all"}}}
```

Example disabling lighting while updating mode (stays off):

```json
{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"set_rgb_lighting","arguments":{"mode":"static","enabled":false,"target_channel":1}}}
```

## Linux Global Hotkeys via Daemon IPC

On Linux, a running `deeprustd` daemon listens on `$XDG_RUNTIME_DIR/deeprust.sock` (fallback: `/tmp/deeprust.sock`). Bind these lightweight CLI commands to your desktop environment or window manager hotkeys:

- `deeprustd --toggle-power` — toggle display on/off (`TOGGLE_POWER`)
- `deeprustd --next-mode` — cycle `CPU -> GPU -> PSU -> AUTO` (`NEXT_MODE`)

Each command prints the daemon's `OK ...` reply on stdout and exits `0`, or prints an error to stderr and exits `1` if the daemon IPC socket is unavailable.

### Example Bindings

**Hyprland (`~/.config/hypr/hyprland.conf`)**

```ini
bind = CTRL ALT, D, exec, deeprustd --toggle-power
bind = CTRL ALT, M, exec, deeprustd --next-mode
```

**i3 / Sway (`~/.config/i3/config` or `~/.config/sway/config`)**

```ini
bindsym Ctrl+Mod1+d exec --no-startup-id deeprustd --toggle-power
bindsym Ctrl+Mod1+m exec --no-startup-id deeprustd --next-mode
```

**GNOME**

Open **Settings → Keyboard → View and Customize Shortcuts → Custom Shortcuts** and add:

- Name: `DeepRust Toggle Display` — Command: `deeprustd --toggle-power` — Shortcut: `Ctrl+Alt+D`
- Name: `DeepRust Next Mode` — Command: `deeprustd --next-mode` — Shortcut: `Ctrl+Alt+M`

**KDE Plasma**

Open **System Settings → Shortcuts → Add Command** and add:

- `deeprustd --toggle-power` → `Ctrl+Alt+D`
- `deeprustd --next-mode` → `Ctrl+Alt+M`

## Bug Reports (`--dump-log`)

To collect a single copy-pasteable diagnostic report (version, OS/arch, active config, detected USB `0x3633:*` devices, telemetry snapshot, last TX packet hex, and the last 80 lines of `deeprust.log`):

```sh
deeprustd --dump-log
```

Add `--demo` if you want to inspect the output format using synthetic telemetry without waiting on physical sensors.
