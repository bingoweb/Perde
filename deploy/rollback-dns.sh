#!/bin/bash
# Makes perde-relay ask 1.1.1.1 again and removes Perde's resolvers. Run as root.
set -euo pipefail
sed -i -E 's/^PERDE_DNS_UPSTREAM=.*/PERDE_DNS_UPSTREAM=1.1.1.1:53/; /^PERDE_DNS_FALLBACK=/d' /etc/perde/perde.env
systemctl restart perde-relay.service
systemctl disable --now perde-dns-isit.timer perde-dns-yedek.service unbound.service || true
rm -f /etc/systemd/system/perde-dns-yedek.service /etc/unbound/perde-yedek.conf \
  /etc/unbound/unbound.conf.d/perde.conf /etc/systemd/system/unbound.service.d/perde.conf \
  /etc/systemd/system/perde-dns-isit.service /etc/systemd/system/perde-dns-isit.timer /etc/unbound/perde-isit.txt
rm -rf /run/perde-dns
systemctl daemon-reload
echo "perde-relay asks 1.1.1.1 again. The unbound package itself is still installed."
