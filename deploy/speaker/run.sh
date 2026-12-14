#!/bin/sh
# Start qobuz-soundtouch on the SoundTouch itself (launched by Bose's shepherdd).
# usage: run.sh [ENV_FILE]   (default: <dir>/qobuz-soundtouch.env)
# Logs go to the speaker syslog: `logread | grep qobuz`.
D=$(dirname "$0")
ENV=${1:-$D/qobuz-soundtouch.env}
[ -r "$ENV" ] || { echo "qobuz-soundtouch: missing $ENV" | logger -t qobuz-soundtouch; exit 1; }
set -a
. "$ENV"
set +a
# Token saved by the optional login page (QOBUZ_LOGIN_PORT); it wins over the .env token.
export QOBUZ_TOKEN_FILE="${QOBUZ_TOKEN_FILE:-${ENV%.env}.token}"
TAG=${LOG_TAG:-qobuz-soundtouch}
# Nothing is written to flash at runtime: HOME/config/cache live in RAM (tmpfs).
export HOME=/tmp/$TAG
mkdir -p "$HOME"
FIFO=/tmp/$TAG.log
rm -f "$FIFO"
mkfifo "$FIFO"
logger -t "$TAG" < "$FIFO" &
# At boot shepherdd starts us before Wi-Fi/DNS are up: the daemon would exit and be relaunched
# a few times. Wait (up to 3 min) for DNS, then let the link settle a little.
n=0
until nslookup www.qobuz.com >/dev/null 2>&1; do
  [ $n -eq 0 ] && echo "waiting for the network" | logger -t "$TAG"
  n=$((n + 1)); [ $n -ge 60 ] && break
  sleep 3
done
[ $n -gt 0 ] && sleep 10
# exec: shepherdd supervises the daemon itself (same PID).
exec "$D/qobuz-soundtouch" serve > "$FIFO" 2>&1
