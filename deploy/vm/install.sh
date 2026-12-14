#!/bin/bash
# Install / upgrade qobuz-soundtouch on a Linux host (VM, NAS, Raspberry Pi…) with systemd.
# Run as root ON that host.
#
# usage: sudo deploy/vm/install.sh BINARY [ENV_FILE [INSTANCE]]
#   BINARY    e.g. qobuz-soundtouch-x86_64 (static, from tools/build.sh vm or a release)
#   ENV_FILE  settings + Qobuz token (see qobuz-soundtouch.env.example); only needed the
#             first time or to change settings. Installed as /etc/qobuz-soundtouch/<INSTANCE>.env
#   INSTANCE  default: main  -> service qobuz-soundtouch@main
# The host must be in the SAME IP subnet as the speaker: the SoundTouch firewall drops
# connections coming from other subnets (see docs/TROUBLESHOOTING.md).
set -euo pipefail
BIN=${1:?binary}
ENVF=${2:-}
INSTANCE=${3:-main}
HERE=$(dirname "$0")
case "$INSTANCE" in *[!a-zA-Z0-9_-]*|"") echo "bad instance name"; exit 1;; esac
id qobuz-soundtouch >/dev/null 2>&1 || \
  useradd --system --home-dir /var/lib/qobuz-soundtouch --shell /usr/sbin/nologin qobuz-soundtouch
install -d -m 755 /opt/qobuz-soundtouch
install -m 755 "$BIN" /opt/qobuz-soundtouch/qobuz-soundtouch.new
mv /opt/qobuz-soundtouch/qobuz-soundtouch.new /opt/qobuz-soundtouch/qobuz-soundtouch
install -d -m 750 /etc/qobuz-soundtouch
if [ -n "$ENVF" ]; then
  install -m 600 -o root -g root "$ENVF" "/etc/qobuz-soundtouch/$INSTANCE.env"
fi
[ -f "/etc/qobuz-soundtouch/$INSTANCE.env" ] || { echo "missing /etc/qobuz-soundtouch/$INSTANCE.env"; exit 1; }
if [ -s "/var/lib/qobuz-soundtouch/$INSTANCE/token" ]; then
  echo "note: /var/lib/qobuz-soundtouch/$INSTANCE/token (account chosen on the login page) wins over the"
  echo "      .env token; delete it to use the .env token."
fi
install -m 644 "$HERE/qobuz-soundtouch@.service" /etc/systemd/system/qobuz-soundtouch@.service
systemctl daemon-reload
systemctl enable "qobuz-soundtouch@$INSTANCE.service" >/dev/null
systemctl restart "qobuz-soundtouch@$INSTANCE.service"
sleep 5
systemctl --no-pager --lines=0 status "qobuz-soundtouch@$INSTANCE.service" | head -4
journalctl -u "qobuz-soundtouch@$INSTANCE" --since "-10s" --no-pager -o cat | grep -E "registered|WARN|ERROR" || true
