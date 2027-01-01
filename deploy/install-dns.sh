#!/bin/bash
# Installs the resolver that perde-relay asks: Unbound on 127.0.0.1:5335, and a fallback
# on 127.0.0.1:5336 that asks Quad9 over TLS. Run as root on the VPS, from this folder.
# The system's own DNS settings stay as they are. Undo: rollback-dns.sh.
set -euo pipefail
cd "$(dirname "$0")"
export DEBIAN_FRONTEND=noninteractive

if ! dpkg -s unbound dns-root-data >/dev/null 2>&1; then
  # Masked, so that the package does not start with its own settings first.
  systemctl mask unbound.service unbound-resolvconf.service
  apt-get update -qq
  apt-get install -y -qq --no-install-recommends unbound unbound-anchor dns-root-data bind9-dnsutils
  systemctl unmask unbound.service
fi
[ -s /var/lib/unbound/root.key ] || /usr/libexec/unbound-helper root_trust_anchor_update

if [ ! -e /etc/unbound/perde-izin.rpz ]; then
  # Names that must stay reachable although the blocklist has them.
  printf '%s\n' '$TTL 3600' '@ SOA localhost. root.localhost. 1 3600 600 86400 3600' '@ NS localhost.' \
    > /etc/unbound/perde-izin.rpz
fi
install -m 0644 unbound-perde.conf /etc/unbound/unbound.conf.d/perde.conf
install -m 0644 perde-dns-yedek.conf /etc/unbound/perde-yedek.conf
install -m 0644 perde-dns-yedek.service /etc/systemd/system/perde-dns-yedek.service
install -d /etc/systemd/system/unbound.service.d
install -m 0644 unbound-perde.service.conf /etc/systemd/system/unbound.service.d/perde.conf
install -m 0644 perde-isit.txt /etc/unbound/perde-isit.txt
install -m 0644 perde-dns-isit.service perde-dns-isit.timer /etc/systemd/system/
unbound-checkconf
unbound-checkconf /etc/unbound/perde-yedek.conf

systemctl daemon-reload
systemctl enable unbound.service perde-dns-yedek.service perde-dns-isit.timer
systemctl restart perde-dns-yedek.service
systemctl restart unbound.service
systemctl restart perde-dns-isit.timer
sleep 2
rm -f /var/lib/unbound/izleyici.rpz # the list of 0.1.21
for port in 5335 5336; do
  dig +time=5 +tries=2 @127.0.0.1 -p "$port" example.com | grep -q 'status: NOERROR'
done
echo "The resolvers answer on 127.0.0.1:5335 and 127.0.0.1:5336."
