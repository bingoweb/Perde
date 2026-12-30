#!/bin/bash
# Removes perde-relay and its tunnel from the VPS. Run as root.
set -euo pipefail
systemctl disable --now perde-relay.service 2>/dev/null || true
systemctl disable --now perde-tunnel.service 2>/dev/null || true
rm -f /etc/systemd/system/perde-relay.service /etc/systemd/system/perde-tunnel.service
systemctl daemon-reload
rm -f /usr/local/bin/perde-relay
rm -rf /etc/perde
rm -rf /etc/cloudflared/perde
echo "perde-relay removed. DNS record perde.taylansoylu.tech still points to the tunnel; delete it in Cloudflare if needed."

