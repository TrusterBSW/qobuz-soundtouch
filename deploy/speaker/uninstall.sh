#!/bin/bash
# Remove a standalone qobuz-soundtouch instance from the speaker.
# usage: deploy/speaker/uninstall.sh SPEAKER_IP [INSTANCE] [--purge]
#   --purge  also delete /mnt/nv/qobuz (binary, icon, every env file)
# /mnt/nv/shepherd itself is kept (it may hold other changes, e.g. disabled daemons);
# remove it by hand to return to the stock daemon list: `rm -r /mnt/nv/shepherd` + reboot.
set -euo pipefail
HOST=${1:?speaker IP}
INSTANCE=${2:-qobuz}
PURGE=${3:-}
st() { ssh -oBatchMode=yes -oConnectTimeout=8 -oHostKeyAlgorithms=+ssh-rsa \
          -oPubkeyAcceptedAlgorithms=+ssh-rsa "root@$HOST" "$@"; }
st "rundir=\$(tr '\0' ' ' < /proc/\$(pidof shepherdd)/cmdline | awk '{print \$NF}')
rm -f \$rundir/Shepherd-$INSTANCE.xml /mnt/nv/shepherd/Shepherd-$INSTANCE.xml /mnt/nv/qobuz/$INSTANCE.env
pkill -HUP shepherdd; sleep 3; sync
echo \"remaining qobuz processes: \$(pidof qobuz-soundtouch || echo none)\""
if [ "$PURGE" = "--purge" ]; then st 'rm -rf /mnt/nv/qobuz; sync; echo purged /mnt/nv/qobuz'; fi
