#!/usr/bin/env bash
# DeepRust Linux installer
#
# Usage:
#   ./packaging/install.sh            # from a git clone (builds with cargo)
#   ./install.sh                      # from an extracted release tarball
#   curl -fsSL https://raw.githubusercontent.com/Web-Zhaba/DeepRust/main/packaging/install.sh | bash
#   ./packaging/install.sh --uninstall
#
# Env:
#   DEEPRUST_VERSION=v0.7.0   # download a specific release instead of latest

set -euo pipefail

REPO="Web-Zhaba/DeepRust"
UNIT_DIR="$HOME/.config/systemd/user"
BIN_DIR="$HOME/.local/bin"
APP_DIR="$HOME/.local/share/applications"
ICON_DIR="$HOME/.local/share/icons/hicolor/256x256/apps"
UDEV_DEST="/etc/udev/rules.d/70-deeprust.rules"
TMPFILES_DEST="/etc/tmpfiles.d/deeprust.conf"

say()  { printf '==> %s\n' "$*"; }
warn() { printf 'warning: %s\n' "$*" >&2; }
die()  { printf 'error: %s\n' "$*" >&2; exit 1; }

usage() {
    cat <<'EOF'
DeepRust Linux installer

  ./packaging/install.sh            # from a git clone (builds with cargo)
  ./install.sh                      # from an extracted release tarball
  curl -fsSL https://raw.githubusercontent.com/Web-Zhaba/DeepRust/main/packaging/install.sh | bash
  ./packaging/install.sh --uninstall

Env:
  DEEPRUST_VERSION=v0.7.0           # download a specific release instead of latest
EOF
}

SELF="${BASH_SOURCE[0]:-$0}"
SCRIPT_DIR=""
if [[ -n "$SELF" && -f "$SELF" ]]; then
    SCRIPT_DIR="$(cd -- "$(dirname -- "$SELF")" && pwd)"
fi

require_sudo() {
    command -v sudo >/dev/null 2>&1 || die "sudo is required to install udev/tmpfiles rules ($UDEV_DEST, $TMPFILES_DEST)"
    say "Requesting sudo for udev and tmpfiles rules"
    sudo -v || die "sudo authentication failed"
}

reload_udev() {
    sudo udevadm control --reload-rules
    # Re-apply permissions/ACLs to existing devices (hidraw + RAPL powercap + hwmon).
    sudo udevadm trigger --action=change --subsystem-match=hidraw || true
    sudo udevadm trigger --action=change --subsystem-match=powercap || true
    sudo udevadm trigger --action=change --subsystem-match=hwmon || true
}

# ---------------------------------------------------------------------------
# Post-install hardware hints (informational only; never fails the install).
# ---------------------------------------------------------------------------
module_loaded() {
    [[ -d "/sys/module/$1" ]] && return 0
    [[ -r /proc/modules ]] && grep -q "^$1 " /proc/modules 2>/dev/null
}

# Print "<vid>:<pid> <label>" for every attached motherboard RGB USB controller.
detect_rgb_controllers() {
    local d vid pid
    for d in /sys/bus/usb/devices/*; do
        [[ -r "$d/idVendor" && -r "$d/idProduct" ]] || continue
        vid="$(cat "$d/idVendor" 2>/dev/null || true)"
        pid="$(cat "$d/idProduct" 2>/dev/null || true)"
        case "$vid:$pid" in
            0b05:19af|0b05:18f3|0b05:1939|0b05:18a3|0b05:1a52|0b05:1b08|0b05:1b2d|0b05:1b62|\
            0b05:1867|0b05:1872|0b05:18a5|0b05:1aa6|0b05:1b11|0b05:1b4c)
                printf '%s:%s ASUS Aura\n' "$vid" "$pid" ;;
            1462:7[a-e]??)
                printf '%s:%s MSI Mystic Light\n' "$vid" "$pid" ;;
            048d:8297|048d:5702|048d:5711)
                printf '%s:%s Gigabyte RGB Fusion 2.0\n' "$vid" "$pid" ;;
            26ce:01a2)
                printf '%s:%s ASRock Polychrome\n' "$vid" "$pid" ;;
        esac
    done
}

hardware_hints() {
    local line found_rgb=0 board_vendor="" chip name pwm_chips="" superio_loaded=""
    local m

    say "Checking hardware support"

    # --- RGB udev coverage -------------------------------------------------
    if grep -q '"1462"' "$UDEV_DEST" 2>/dev/null \
        && grep -q '"048d"' "$UDEV_DEST" 2>/dev/null \
        && grep -q '"26ce"' "$UDEV_DEST" 2>/dev/null \
        && grep -q '"0b05"' "$UDEV_DEST" 2>/dev/null; then
        say "RGB udev rules installed: ASUS Aura, MSI Mystic Light, Gigabyte RGB Fusion 2.0, ASRock Polychrome"
    else
        warn "installed udev rules lack multi-vendor RGB entries (older release archive?); re-run the installer from a newer release"
    fi
    while IFS= read -r line; do
        [[ -n "$line" ]] || continue
        found_rgb=1
        say "Detected RGB controller: $line"
    done < <(detect_rgb_controllers)
    if [[ "$found_rgb" -eq 0 ]]; then
        say "No supported motherboard RGB USB controller detected (fine if your board has none)"
    else
        say "If RGB is not available right away, log out/in (or replug) so the new hidraw ACL applies"
    fi

    # --- Super I/O / fan sensor drivers ------------------------------------
    for m in nct6775 nct6683 nct6687 it87 f71882fg w83627ehf asus_ec_sensors asus_wmi_sensors; do
        if module_loaded "$m"; then
            superio_loaded="$superio_loaded $m"
        fi
    done
    for chip in /sys/class/hwmon/hwmon*; do
        [[ -r "$chip/name" ]] || continue
        name="$(cat "$chip/name" 2>/dev/null || true)"
        case "$name" in
            amdgpu|i915|nouveau|xe|radeon) continue ;;
        esac
        if compgen -G "$chip/pwm[0-9]*" > /dev/null; then
            pwm_chips="$pwm_chips $name"
        fi
    done
    if [[ -n "$pwm_chips" ]]; then
        say "hwmon chips with PWM fan control:$pwm_chips"
    elif [[ -n "$superio_loaded" ]]; then
        say "Sensor drivers loaded:$superio_loaded (no PWM headers exposed; check BIOS fan control mode)"
    else
        [[ -r /sys/class/dmi/id/board_vendor ]] && board_vendor="$(cat /sys/class/dmi/id/board_vendor 2>/dev/null || true)"
        say "No motherboard fan (PWM) hwmon driver is loaded; fan RPM/control stays unavailable until one is"
        say "  Detect your Super I/O chip with: sudo sensors-detect, then load the suggested module"
        case "$board_vendor" in
            *[Gg]igabyte*)
                say "  Gigabyte boards usually use an ITE chip:  sudo modprobe it87 (newer chips may need the out-of-tree it87 driver)" ;;
            *[Mm]icro-Star*|*MSI*)
                say "  MSI boards use Nuvoton chips: try  sudo modprobe nct6775  (NCT6687D: nct6687 out-of-tree driver or nct6683 with force=1)" ;;
            *ASUS*|*ASRock*|*[Aa]s[Rr]ock*)
                say "  ASUS/ASRock boards usually use Nuvoton chips:  sudo modprobe nct6775  (ASUS EC boards: asus_ec_sensors / asus_wmi_sensors)" ;;
            *)
                say "  Common drivers: nct6775 (Nuvoton), it87 (ITE), nct6683/nct6687 (Nuvoton NCT668x), f71882fg (Fintek)" ;;
        esac
        say "  To load at boot, add the module name to /etc/modules-load.d/deeprust.conf"
    fi
    return 0
}
do_uninstall() {
    say "Stopping and disabling deeprustd.service"
    if command -v systemctl >/dev/null 2>&1; then
        systemctl --user disable --now deeprustd.service >/dev/null 2>&1 || true
    fi
    rm -f "$BIN_DIR/deeprustd" "$BIN_DIR/deeprust-gui" \
          "$UNIT_DIR/deeprustd.service" \
          "$APP_DIR/deeprust.desktop" \
          "$ICON_DIR/deeprust.png"
    if command -v systemctl >/dev/null 2>&1; then
        systemctl --user daemon-reload >/dev/null 2>&1 || true
    fi
    if [[ -f "$UDEV_DEST" || -f /etc/udev/rules.d/99-deeprust.rules || -f "$TMPFILES_DEST" ]]; then
        require_sudo
        sudo rm -f "$UDEV_DEST" /etc/udev/rules.d/99-deeprust.rules "$TMPFILES_DEST"
        reload_udev
    fi
    say "DeepRust uninstalled. Config and logs in ~/.config/deeprust were kept."
}

MODE="install"
case "${1:-}" in
    --uninstall|uninstall) MODE="uninstall" ;;
    -h|--help|help) usage; exit 0 ;;
    "") ;;
    *) die "unknown option: $1 (try --help)" ;;
esac

if [[ $EUID -eq 0 ]]; then
    die "run as your normal user, not root (the script calls sudo only for udev)"
fi

if [[ "$MODE" == "uninstall" ]]; then
    do_uninstall
    exit 0
fi

[[ "$(uname -s)" == "Linux" ]] || die "this installer is for Linux only"
command -v install >/dev/null 2>&1 || die "coreutils 'install' not found"
command -v udevadm >/dev/null 2>&1 || die "udevadm not found (systemd/udev required)"

# ---------------------------------------------------------------------------
# Locate (or fetch) binaries and packaging files.
# Layouts: repo (packaging/install.sh + Cargo.toml), release tarball (flat),
# or download the latest release when piped through curl | bash.
# ---------------------------------------------------------------------------
SRC_KIND=""
BIN_SRC=""
PKG_SRC=""
ICON_SRC=""
TMP_DIR=""

if [[ -n "$SCRIPT_DIR" && -x "$SCRIPT_DIR/deeprustd" && -x "$SCRIPT_DIR/deeprust-gui" ]]; then
    SRC_KIND="release tarball"
    BIN_SRC="$SCRIPT_DIR"
    PKG_SRC="$SCRIPT_DIR"
    ICON_SRC="$SCRIPT_DIR/deeprust.png"
elif [[ -n "$SCRIPT_DIR" && -f "$SCRIPT_DIR/../Cargo.toml" && -d "$SCRIPT_DIR/../crates" ]]; then
    REPO_ROOT="$(cd -- "$SCRIPT_DIR/.." && pwd)"
    SRC_KIND="source"
    if command -v cargo >/dev/null 2>&1; then
        say "Building release binaries with cargo (incremental)"
        (cd "$REPO_ROOT" && cargo build --workspace --release)
    elif [[ -x "$REPO_ROOT/target/release/deeprustd" && -x "$REPO_ROOT/target/release/deeprust-gui" ]]; then
        warn "cargo not found; using existing target/release binaries"
    else
        die "cargo not found and no prebuilt binaries in target/release"
    fi
    BIN_SRC="$REPO_ROOT/target/release"
    PKG_SRC="$REPO_ROOT/packaging"
    ICON_SRC="$REPO_ROOT/assets/deeprust.png"
else
    SRC_KIND="release download"
    command -v curl >/dev/null 2>&1 || die "curl is required to download the release tarball"
    command -v tar >/dev/null 2>&1 || die "tar is required to extract the release tarball"
    TMP_DIR="$(mktemp -d)"
    trap 'rm -rf "$TMP_DIR"' EXIT
    if [[ -n "${DEEPRUST_VERSION:-}" ]]; then
        BASE="https://github.com/$REPO/releases/download/$DEEPRUST_VERSION"
    else
        BASE="https://github.com/$REPO/releases/latest/download"
    fi
    TARBALL_NAME="deeprust-linux-x86_64.tar.gz"
    TARBALL="$TMP_DIR/$TARBALL_NAME"
    SHAFILE="$TARBALL.sha256"
    say "Downloading $TARBALL_NAME"
    curl -fsSL --retry 3 -o "$TARBALL" "$BASE/$TARBALL_NAME"
    if curl -fsSL --retry 3 -o "$SHAFILE" "$BASE/$TARBALL_NAME.sha256"; then
        say "Verifying SHA-256"
        expected="$(awk 'NR==1 {print $1}' "$SHAFILE" | tr -d '\r')"
        actual="$(sha256sum "$TARBALL" | awk '{print $1}')"
        [[ -n "$expected" && "$expected" == "$actual" ]] \
            || die "SHA-256 verification failed"
    else
        warn "checksum file not available; skipping verification"
    fi
    tar -xzf "$TARBALL" -C "$TMP_DIR"
    BIN_SRC="$TMP_DIR/deeprust-linux-x86_64"
    PKG_SRC="$BIN_SRC"
    ICON_SRC="$BIN_SRC/deeprust.png"
fi

RULE_SRC="$PKG_SRC/70-deeprust.rules"
# Compatibility with release tarballs cut before the 70- rename.
[[ -f "$RULE_SRC" ]] || RULE_SRC="$PKG_SRC/99-deeprust.rules"
TMPFILES_SRC="$PKG_SRC/deeprust.conf"
UNIT_SRC="$PKG_SRC/deeprustd.service"
DESKTOP_SRC="$PKG_SRC/deeprust.desktop"
for f in "$BIN_SRC/deeprustd" "$BIN_SRC/deeprust-gui" "$RULE_SRC" "$UNIT_SRC" "$DESKTOP_SRC"; do
    [[ -f "$f" ]] || die "missing required file: $f"
done

say "Installing DeepRust ($SRC_KIND)"

# ---------------------------------------------------------------------------
# udev rules (hidraw access + readable RAPL CPU power counter)
# ---------------------------------------------------------------------------
require_sudo
say "Installing udev rules -> $UDEV_DEST"
RULE_TMP="$(mktemp)"
cat "$RULE_SRC" > "$RULE_TMP"
# Older release tarballs predate the RAPL permission rule; make sure the
# installed rule always unlocks the CPU package energy counter.
if ! grep -q 'SUBSYSTEM=="powercap"' "$RULE_TMP"; then
    cat >> "$RULE_TMP" <<'RULE'

# RAPL package energy counter is 0400 root-only by default on modern kernels.
SUBSYSTEM=="powercap", ACTION=="add|change", ATTR{name}=="package-0", RUN+="/bin/chmod 0644 /sys$devpath/energy_uj"
RULE
fi
sudo install -Dm644 "$RULE_TMP" "$UDEV_DEST"
rm -f "$RULE_TMP"
# Clean up the old pre-0.4.2 rule name if present.
if [[ -f /etc/udev/rules.d/99-deeprust.rules ]]; then
    sudo rm -f /etc/udev/rules.d/99-deeprust.rules
fi
reload_udev

# ---------------------------------------------------------------------------
# tmpfiles rule: make the SMBIOS/DMI table readable by the user daemon
# ---------------------------------------------------------------------------
say "Installing tmpfiles rule -> $TMPFILES_DEST"
TMPF_TMP="$(mktemp)"
if [[ -f "$TMPFILES_SRC" ]]; then
    cat "$TMPFILES_SRC" > "$TMPF_TMP"
fi
# Older release tarballs predate this rule; always include it.
if ! grep -q '/sys/firmware/dmi/tables/DMI' "$TMPF_TMP"; then
    cat >> "$TMPF_TMP" <<'TMPF'

# Allow unprivileged DeepRust processes to read SMBIOS Type 17 memory records.
z /sys/firmware/dmi/tables/DMI 0644 root root -
TMPF
fi
sudo install -Dm644 "$TMPF_TMP" "$TMPFILES_DEST"
rm -f "$TMPF_TMP"
if command -v systemd-tmpfiles >/dev/null 2>&1; then
    sudo systemd-tmpfiles --create "$TMPFILES_DEST" || true
fi
# Apply immediately even if tmpfiles skipped/changed nothing for the current boot.
if [[ -e /sys/firmware/dmi/tables/DMI ]]; then
    sudo chmod 0644 /sys/firmware/dmi/tables/DMI || true
fi

# ---------------------------------------------------------------------------
# User binaries, systemd user unit, desktop entry and icon
# ---------------------------------------------------------------------------
mkdir -p "$BIN_DIR" "$UNIT_DIR" "$APP_DIR" "$ICON_DIR"
say "Installing binaries -> $BIN_DIR"
install -Dm755 "$BIN_SRC/deeprustd" "$BIN_DIR/deeprustd"
install -Dm755 "$BIN_SRC/deeprust-gui" "$BIN_DIR/deeprust-gui"
install -Dm644 "$UNIT_SRC" "$UNIT_DIR/deeprustd.service"
install -Dm644 "$DESKTOP_SRC" "$APP_DIR/deeprust.desktop"
# Use the absolute GUI path so launchers work even if ~/.local/bin is not in
# the desktop environment's PATH.
sed -i "s|^Exec=deeprust-gui|Exec=$BIN_DIR/deeprust-gui|" "$APP_DIR/deeprust.desktop"
if [[ -f "$ICON_SRC" ]]; then
    install -Dm644 "$ICON_SRC" "$ICON_DIR/deeprust.png"
fi

if command -v systemctl >/dev/null 2>&1 && systemctl --user status >/dev/null 2>&1; then
    say "Enabling and restarting deeprustd.service"
    systemctl --user daemon-reload
    systemctl --user enable deeprustd.service >/dev/null
    systemctl --user restart deeprustd.service
    sleep 0.5
    if systemctl --user is-active --quiet deeprustd.service; then
        say "deeprustd.service is active"
    else
        warn "deeprustd.service is not active; check: journalctl --user -u deeprustd -n 30"
    fi
else
    warn "systemd user session not available; start deeprustd manually when ready"
fi

if [[ ":$PATH:" != *":$BIN_DIR:"* ]]; then
    warn "$BIN_DIR is not in your PATH; add it to run deeprustd/deeprust-gui directly"
fi

# Hardware guidance never aborts the install.
hardware_hints || true

if [[ -n "$SCRIPT_DIR" ]]; then
    UNINSTALL_HINT="$0 --uninstall"
else
    UNINSTALL_HINT="curl -fsSL https://raw.githubusercontent.com/Web-Zhaba/DeepRust/main/packaging/install.sh | bash -s -- --uninstall"
fi

cat <<EOF

DeepRust installed.

  deeprustd --status     # inspect telemetry and connected devices
  deeprust-gui           # launch the GUI (auto: daemon -> USB -> demo)
  deeprust-gui --demo    # synthetic telemetry, does not touch HID

Uninstall with: $UNINSTALL_HINT
EOF
