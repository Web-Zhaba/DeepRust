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
| `get_status` | *(none)* | Sample current CPU/GPU/PSU/RAM telemetry, fan RPMs, active config, source/backend, and connected device/protocol. |
| `get_config` | *(none)* | Read all configuration fields from `config_path`. |
| `set_mode` | `mode`: `"cpu" \| "gpu" \| "psu" \| "auto"` | Update display mode, persist config, and notify a running Linux daemon via IPC if available. |
| `set_power` | `screen_on`: `boolean` | Turn the digital display on or off, persist config, and notify a running Linux daemon via IPC if available. |
| `get_log` | `lines` *(optional)*: integer `1..=500` (default `50`) | Return the tail of `deeprust.log` plus the current outgoing HID TX packet hex. |

All tool calls return standard MCP content blocks (`{"content":[{"type":"text","text":"..."}]}`), with `isError: true` on invalid arguments or unknown tool names.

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
