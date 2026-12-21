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

You can also pass `--config /path/to/config.toml` if you use a non-default configuration file.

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

All tool calls return standard MCP content blocks (`{"content":[{"type":"text","text":"..."}]}`), with `isError: true` on invalid arguments or unknown tool names.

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
