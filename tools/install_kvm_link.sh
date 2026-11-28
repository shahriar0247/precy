#!/usr/bin/env bash
# Set up the dedicated PrecisionKVM wire to the Mac:
#
#   this PC  -> 192.168.50.1/24 on enp8s0f3u1 (NetworkManager profile "kvm-mac-link")
#   the Mac  -> 192.168.50.2 via DHCP
#
# The link is isolated on purpose: dnsmasq advertises NO default gateway and
# NO DNS server, so the Mac keeps its own internet path and the wire carries
# KVM input/clipboard/discovery traffic only.
#
# Usage: sudo bash tools/install_kvm_link.sh
set -euo pipefail

IFACE=enp8s0f3u1
PROFILE=kvm-mac-link
SELF_IP=192.168.50.1/24
MAC_IP=192.168.50.2
UNIT=/etc/systemd/system/precision-kvm-link.service
LEASES=/var/lib/misc/kvm-link.leases

[[ $EUID -eq 0 ]] || { echo "Run with sudo: sudo bash $0" >&2; exit 1; }
command -v dnsmasq >/dev/null || { echo "dnsmasq not installed (pacman -S dnsmasq)" >&2; exit 1; }

# 1. Static address for this end. Idempotent: creates the profile if missing.
if ! nmcli -t -f NAME connection show "$PROFILE" >/dev/null 2>&1; then
    nmcli connection add type ethernet con-name "$PROFILE" ifname "$IFACE"
fi
nmcli connection modify "$PROFILE" \
    connection.interface-name "$IFACE" \
    connection.autoconnect yes \
    ipv4.method manual ipv4.addresses "$SELF_IP" \
    ipv4.never-default yes \
    ipv6.method link-local
nmcli connection up "$PROFILE" || true

# 2. DHCP for the far end only. --port=0 disables DNS entirely; the range is a
# single address so the Mac is always $MAC_IP; empty options 3/6 suppress the
# router and DNS advertisements. --bind-dynamic tolerates the interface
# appearing after the service starts (USB adapter, NM restart).
cat >"$UNIT" <<EOF
[Unit]
Description=PrecisionKVM link DHCP on $IFACE (hands out $MAC_IP)
After=network.target

[Service]
ExecStart=/usr/bin/dnsmasq --conf-file=/dev/null --no-daemon --port=0 \\
    --interface=$IFACE --bind-dynamic \\
    --dhcp-authoritative --log-dhcp \\
    --dhcp-range=$MAC_IP,$MAC_IP,12h \\
    --dhcp-option=3 --dhcp-option=6 \\
    --dhcp-leasefile=$LEASES
Restart=on-failure
RestartSec=5

[Install]
WantedBy=multi-user.target
EOF

systemctl daemon-reload
systemctl enable --now precision-kvm-link.service

echo
echo "Done. Plug/re-plug the Mac's cable (or renew its DHCP lease), then check:"
echo "  cat $LEASES            # should list $MAC_IP"
echo "  journalctl -u precision-kvm-link -f   # live DHCP log"
