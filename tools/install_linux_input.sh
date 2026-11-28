#!/usr/bin/env bash
# Grant PrecisionKVM the two permissions its Linux input backends need:
#
#   capture  -> read + EVIOCGRAB on /dev/input/event* (group 'input')
#   inject   -> open /dev/uinput (udev rule assigns it to group 'input')
#
# Usage: sudo bash tools/install_linux_input.sh
# Log out and back in afterwards so the group change reaches your session.
set -euo pipefail

[[ $EUID -eq 0 ]] || { echo "Run with sudo: sudo bash $0" >&2; exit 1; }
TARGET_USER="${SUDO_USER:-$USER}"
[[ "$TARGET_USER" != "root" ]] || { echo "Run from your normal user via sudo" >&2; exit 1; }

usermod -aG input "$TARGET_USER"

cat >/etc/udev/rules.d/99-precision-kvm.rules <<'EOF'
KERNEL=="uinput", MODE="0660", GROUP="input", OPTIONS+="static_node=uinput"
EOF

# uinput is built into some kernels (no .ko to load): only persist a
# modules-load entry when an actual module exists, and never let a
# modprobe failure abort the rest of the setup.
if modinfo uinput >/dev/null 2>&1; then
    echo uinput >/etc/modules-load.d/precision-kvm.conf
    modprobe uinput || true
else
    rm -f /etc/modules-load.d/precision-kvm.conf
fi
udevadm control --reload-rules
udevadm trigger --name-match=uinput || true

echo
echo "Done. '$TARGET_USER' is now in group 'input' and /dev/uinput is group-accessible."
echo "Log out and back in (or reboot) for the group change to apply, then check:"
echo "  precision-kvm doctor"
