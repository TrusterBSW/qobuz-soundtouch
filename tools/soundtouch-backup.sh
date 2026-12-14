#!/bin/bash
# Full READ-ONLY backup of a SoundTouch (root SSH needed) before touching anything.
# usage: tools/soundtouch-backup.sh SPEAKER_IP [OUT_DIR]   (~460 MB for a SoundTouch 20)
# Raw NAND partitions (nanddump, no OOB, bad blocks padded), UBI volumes, file tarballs.
# Each image is checked: size = partition size, md5 local = md5 on the speaker.
# The backup contains secrets (Wi-Fi key, account tokens): it is made mode 700/600.
set -u
HOST=${1:?speaker IP}
D=${2:-soundtouch-backup-$(date +%F)}
mkdir -p "$D"/mtd "$D"/ubi "$D"/files && cd "$D" || exit 1
st() { ssh -oBatchMode=yes -oConnectTimeout=5 -oLogLevel=ERROR -oHostKeyAlgorithms=+ssh-rsa \
          -oPubkeyAcceptedAlgorithms=+ssh-rsa root@"$HOST" "cd /tmp && $*"; }
fail=0
st 'cat /proc/mtd; cat /proc/cmdline; uname -a' > info.txt
st 'curl -s http://127.0.0.1:8090/info; echo; curl -s http://127.0.0.1:8090/sources; echo; curl -s http://127.0.0.1:8090/presets' > api-8090.txt
st 'cd / && tar cf - bin boot etc home lib opt sbin share srv usr var' 2>/dev/null | gzip > files/rootfs.tar.gz
st 'cd /mnt && tar cf - nv update' | gzip > files/mnt-nv-update.tar.gz
: > verify.txt
for i in $(st "ls /sys/class/mtd | grep -E '^mtd[0-9]+$' | sed s/mtd//" | sort -n); do
  n=$(st "cat /sys/class/mtd/mtd$i/name"); sz=$(st "cat /sys/class/mtd/mtd$i/size")
  f=mtd/mtd$i-$n.bin
  st "nanddump -q --bb=padbad /dev/mtd$i" > "$f" 2>/dev/null
  r=$(st "nanddump -q --bb=padbad /dev/mtd$i 2>/dev/null | md5sum" | cut -d' ' -f1)
  l=$(md5sum "$f" | cut -d' ' -f1); s=$(stat -c %s "$f")
  ok=MISMATCH; [ "$r" = "$l" ] && [ "$s" = "$sz" ] && [ "$s" -gt 0 ] && ok=OK
  [ $ok = OK ] || fail=1
  echo "mtd$i $n size=$s/$sz md5=$l $ok" | tee -a verify.txt
done
for v in 0 1 2; do
  f=ubi/ubi${v}_0.img; st "cat /dev/ubi${v}_0" > "$f"
  r=$(st "md5sum /dev/ubi${v}_0" | cut -d' ' -f1); l=$(md5sum "$f" | cut -d' ' -f1); s=$(stat -c %s "$f")
  ok=MISMATCH; [ "$r" = "$l" ] && [ "$s" -gt 0 ] && ok=OK; [ $ok = OK ] || fail=1
  echo "ubi${v}_0 size=$s md5=$l $ok" | tee -a verify.txt
done
sha256sum -b mtd/* ubi/* files/* > SHA256SUMS
chmod -R go-rwx .
[ $fail = 0 ] && echo "BACKUP OK: $D" || { echo "BACKUP HAS ERRORS"; exit 1; }
