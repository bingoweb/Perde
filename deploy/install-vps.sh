#!/bin/bash
# Installs or updates perde-relay on the VPS. Run as root; expects the binary in /root/perde-relay.
# Usage: bash install-vps.sh /root/perde-relay
set -euo pipefail
BIN="${1:-/root/perde-relay}"
test -f "$BIN"
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"

id -u perde >/dev/null 2>&1 || useradd --system --no-create-home --home-dir /var/lib/perde --shell /usr/sbin/nologin perde
install -d -o perde -g perde -m 0750 /etc/perde
install -d -o perde -g perde -m 0750 /var/lib/perde
install -o root -g root -m 0755 "$BIN" /usr/local/bin/perde-relay

if [ ! -f /etc/perde/token ]; then
  openssl rand -hex 32 > /etc/perde/token
  chown perde:perde /etc/perde/token
  chmod 0600 /etc/perde/token
fi
if [ ! -f /etc/perde/perde.env ]; then
  cat > /etc/perde/perde.env <<'EOF'
PERDE_BIND=127.0.0.1:18100
PERDE_TOKEN_FILE=/etc/perde/token
PERDE_ALLOWED_PORTS=80,443,53
PERDE_DNS_UPSTREAM=1.1.1.1:53
EOF
  chown perde:perde /etc/perde/perde.env
  chmod 0600 /etc/perde/perde.env
else
  # Migrate older installations: TCP DNS (port 53) must be allowed through the relay.
  if grep -q '^PERDE_ALLOWED_PORTS=' /etc/perde/perde.env; then
    if ! grep -qE '^PERDE_ALLOWED_PORTS=(.*,)?53(,|$)' /etc/perde/perde.env; then
      sed -i -E 's/^PERDE_ALLOWED_PORTS=(.*)$/PERDE_ALLOWED_PORTS=\1,53/' /etc/perde/perde.env
    fi
  else
    echo "PERDE_ALLOWED_PORTS=80,443,53" >> /etc/perde/perde.env
  fi
  chown perde:perde /etc/perde/perde.env
  chmod 0600 /etc/perde/perde.env
fi

# Use the resolver of install-dns.sh once it is there and both parts run. An address set
# by hand stays as it is.
if [ -f /etc/unbound/unbound.conf.d/perde.conf ] \
  && systemctl is-active -q unbound.service && systemctl is-active -q perde-dns-yedek.service \
  && grep -q '^PERDE_DNS_UPSTREAM=1\.1\.1\.1:53$' /etc/perde/perde.env; then
  sed -i 's/^PERDE_DNS_UPSTREAM=.*/PERDE_DNS_UPSTREAM=127.0.0.1:5335/' /etc/perde/perde.env
  grep -q '^PERDE_DNS_FALLBACK=' /etc/perde/perde.env || echo "PERDE_DNS_FALLBACK=127.0.0.1:5336" >> /etc/perde/perde.env
fi

install -o root -g root -m 0644 "$SCRIPT_DIR/perde-relay.service" /etc/systemd/system/perde-relay.service
install -d -o root -g root -m 0755 /usr/local/lib/perde
install -o root -g root -m 0755 "$SCRIPT_DIR/perde-places.sh" /usr/local/lib/perde/perde-places.sh
for UNIT in perde-places.service perde-places.timer; do
  install -o root -g root -m 0644 "$SCRIPT_DIR/$UNIT" "/etc/systemd/system/$UNIT"
done
systemctl daemon-reload
systemctl enable --now perde-places.timer
# The relay runs without the places; nobody has to wait for the first file.
[ -f /var/lib/perde/places.mmdb ] || systemctl start --no-block perde-places.service
systemctl enable --now perde-relay.service
systemctl restart perde-relay.service

install -d -o root -g root -m 0700 /etc/cloudflared/perde
if [ ! -f /etc/cloudflared/perde/config.yml ]; then
  echo "WARNING: /etc/cloudflared/perde/config.yml is missing (tunnel credentials + ingress)" >&2
fi
if [ -f /etc/cloudflared/perde/config.yml ] && systemctl list-unit-files perde-tunnel.service >/dev/null 2>&1; then
  systemctl enable --now perde-tunnel.service
  systemctl restart perde-tunnel.service
fi
systemctl --no-pager status perde-relay.service | head -5

