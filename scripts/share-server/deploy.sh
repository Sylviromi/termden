#!/bin/sh
# Install share-upload and share-sweep on the share server (ssh alias, root).
# The Caddyfile route is in AGENTS.md; this does not touch Caddy.
set -eu
host=${1:-rivy-heart}
dir=$(dirname "$0")
scp -q "$dir/share-upload.py" "$host:/usr/local/bin/share-upload"
scp -q "$dir/share-sweep" "$host:/usr/local/bin/share-sweep"
scp -q "$dir/share-upload.service" "$host:/etc/systemd/system/share-upload.service"
ssh "$host" '
  set -e
  chmod 755 /usr/local/bin/share-upload /usr/local/bin/share-sweep
  id share >/dev/null 2>&1 || useradd --system --no-create-home --shell /usr/sbin/nologin share
  mkdir -p /var/lib/share/.tmp
  chown share:share /var/lib/share /var/lib/share/.tmp
  chmod 755 /var/lib/share
  chmod 700 /var/lib/share/.tmp
  systemctl daemon-reload
  systemctl enable share-upload >/dev/null 2>&1
  systemctl restart share-upload
  systemctl is-active share-upload
'
