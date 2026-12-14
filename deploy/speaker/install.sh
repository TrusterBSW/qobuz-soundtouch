#!/bin/bash
# Install (or upgrade) qobuz-soundtouch ON the SoundTouch speaker ("standalone" mode).
# Run from a Linux machine that has root SSH access to the speaker.
#
# usage: deploy/speaker/install.sh SPEAKER_IP ENV_FILE [INSTANCE]
#   ENV_FILE  settings + Qobuz token (see qobuz-soundtouch.env.example); copied with mode 600
#   INSTANCE  name of this instance (default: qobuz). One instance serves several Qobuz
#             accounts (family use: add them on the login page); separate instances on one
#             speaker each need their own SOUNDTOUCH_SOURCE_NAME / ACCOUNT_NAME / UUID.
# env: BINARY (default: daemon/target/armv7-unknown-linux-musleabihf/speaker/qobuz-soundtouch)
#      ICON   (default: assets/qobuz-oled-generic.png, or your own 46x32 PNG)
#
# What it does (all under /mnt/nv, the speaker's persistent partition; the read-only
# root file system is never modified):
#   /mnt/nv/qobuz/qobuz-soundtouch          static ARMv7 binary (~4 MB)
#   /mnt/nv/qobuz/run.sh                    launcher (logs to syslog, nothing written to flash)
#   /mnt/nv/qobuz/<instance>.env            settings + token (600)
#   /mnt/nv/qobuz/qobuz-oled.png            source icon shown on the speaker display
#   /mnt/nv/shepherd/Shepherd-<instance>.xml  makes Bose's supervisor (shepherdd) start it at
#                                           boot and restart it if it dies
set -euo pipefail
HOST=${1:?speaker IP}
ENVF=${2:?env file}
INSTANCE=${3:-qobuz}
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
BINARY=${BINARY:-$ROOT/daemon/target/armv7-unknown-linux-musleabihf/speaker/qobuz-soundtouch}
ICON_SET=${ICON:-}
ICON=${ICON:-$ROOT/assets/qobuz-oled-generic.png}
[ -f "$BINARY" ] || { echo "binary not found: $BINARY (run tools/build.sh speaker)"; exit 1; }
[ -f "$ENVF" ] || { echo "env file not found: $ENVF"; exit 1; }
case "$INSTANCE" in *[!a-zA-Z0-9_-]*|"") echo "bad instance name"; exit 1;; esac

st() { ssh -oBatchMode=yes -oConnectTimeout=8 -oHostKeyAlgorithms=+ssh-rsa \
          -oPubkeyAcceptedAlgorithms=+ssh-rsa "root@$HOST" "$@"; }

echo "== checking speaker"
st 'cat /proc/variant 2>/dev/null; df -k /mnt/nv | tail -1; grep MemAvailable /proc/meminfo'
free_kb=$(st "df -k /mnt/nv | tail -1" | awk '{print $(NF-2)}')
[ "$free_kb" -gt 6000 ] || { echo "not enough space in /mnt/nv ($free_kb KB free)"; exit 1; }

echo "== copying files"
st 'mkdir -p /mnt/nv/qobuz'
st 'cat > /mnt/nv/qobuz/qobuz-soundtouch.new && chmod 755 /mnt/nv/qobuz/qobuz-soundtouch.new' < "$BINARY"
st 'cat > /mnt/nv/qobuz/run.sh && chmod 755 /mnt/nv/qobuz/run.sh' < "$ROOT/deploy/speaker/run.sh"
st "umask 077; cat > /mnt/nv/qobuz/$INSTANCE.env" < "$ENVF"
if st "test -s /mnt/nv/qobuz/$INSTANCE.token"; then
  echo "note: /mnt/nv/qobuz/$INSTANCE.token (account chosen on the login page) is kept and wins over"
  echo "      the token of $ENVF; delete it to use the .env token: ssh root@$HOST rm /mnt/nv/qobuz/$INSTANCE.token"
fi
# Keep an existing icon unless ICON was given explicitly.
if [ -n "${ICON_SET:-}" ] || ! st 'test -s /mnt/nv/qobuz/qobuz-oled.png'; then
  st 'cat > /mnt/nv/qobuz/qobuz-oled.png' < "$ICON"
fi

echo "== shepherd configuration"
# If /mnt/nv/shepherd exists, /etc/init.d/SoundTouch uses it INSTEAD of the stock list at boot:
# create it with links to every stock file first.
st 'set -e
if [ ! -d /mnt/nv/shepherd ]; then
  mkdir -p /mnt/nv/shepherd
  read variant < /proc/variant
  for i in core noncore product $variant hsp; do
    [ -e /opt/Bose/etc/Shepherd-$i.xml ] && ln -s /opt/Bose/etc/Shepherd-$i.xml /mnt/nv/shepherd/
  done
  echo "created /mnt/nv/shepherd with links to the stock files"
fi'
st "cat > /mnt/nv/shepherd/Shepherd-$INSTANCE.xml" <<EOF
<!-- qobuz-soundtouch instance "$INSTANCE" (installed $(date +%F)) -->
<ShepherdConfig>
  <daemon name="$INSTANCE" exe="/mnt/nv/qobuz/run.sh">
    <arg>/mnt/nv/qobuz/$INSTANCE.env</arg>
  </daemon>
</ShepherdConfig>
EOF

echo "== (re)starting"
# Stop the old process (if any) by removing its config from the live directory, swap the
# binary, then load the config again. shepherdd keeps the directory it was started with
# (/var/run/shepherd until the first reboot after /mnt/nv/shepherd was created).
st "set -e
rundir=\$(tr '\0' ' ' < /proc/\$(pidof shepherdd)/cmdline | awk '{print \$NF}')
rm -f \$rundir/Shepherd-$INSTANCE.xml; pkill -HUP shepherdd; sleep 3
mv /mnt/nv/qobuz/qobuz-soundtouch.new /mnt/nv/qobuz/qobuz-soundtouch; sync
[ \$rundir = /mnt/nv/shepherd ] || cp /mnt/nv/shepherd/Shepherd-$INSTANCE.xml \$rundir/
pkill -HUP shepherdd; sleep 10
echo \"shepherd dir: \$rundir\"
echo \"pids: \$(pidof qobuz-soundtouch)\"
logread | grep -E 'qobuz|Shepherd' | tail -5
curl -s http://127.0.0.1:8090/sources | grep -oE '<sourceItem source=\"[A-Z_]*QOBUZ[A-Z_]*\"[^>]*status=\"[A-Z]+\"' || true"
echo "done. Logs: ssh root@$HOST 'logread | grep qobuz'"
