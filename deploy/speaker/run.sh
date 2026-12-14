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
TAG=${LOG_TAG:-qobuz-soundtouch}
# Nothing is written to flash at runtime: HOME/config/cache live in RAM (tmpfs).
export HOME=/tmp/$TAG
mkdir -p "$HOME"
FIFO=/tmp/$TAG.log
rm -f "$FIFO"
mkfifo "$FIFO"
logger -t "$TAG" < "$FIFO" &
# exec: shepherdd supervises the daemon itself (same PID).
exec "$D/qobuz-soundtouch" serve > "$FIFO" 2>&1
