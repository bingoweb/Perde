#!/bin/bash
# Fetches the free city database of DB-IP (CC BY 4.0, https://db-ip.com), which comes out
# once a month. The relay takes the new file by itself. Runs as the user perde.
set -euo pipefail
TARGET=/var/lib/perde/places.mmdb
WORK=$(mktemp -d /var/lib/perde/places.XXXXXX)
trap 'rm -rf "$WORK"' EXIT

# In the first days of a month the new file may not be out yet.
FIRST=$(date -u +%Y-%m-01)
for MONTH in "$(date -u +%Y-%m)" "$(date -u -d "$FIRST -1 month" +%Y-%m)"; do
  URL="https://download.db-ip.com/free/dbip-city-lite-$MONTH.mmdb.gz"
  curl -fsS --proto '=https' --max-time 300 --max-filesize 200M --retry 3 -o "$WORK/new.gz" "$URL" || continue
  gunzip -c "$WORK/new.gz" > "$WORK/new"
  # A whole database: not a small one, and with the mark near its end.
  if [ "$(stat -c %s "$WORK/new")" -gt 50000000 ] && tail -c 131072 "$WORK/new" | grep -qa 'MaxMind\.com'; then
    chmod 0640 "$WORK/new"
    mv -f "$WORK/new" "$TARGET"
    echo "places: $MONTH"
    exit 0
  fi
done
echo "places: no usable file" >&2
exit 1
