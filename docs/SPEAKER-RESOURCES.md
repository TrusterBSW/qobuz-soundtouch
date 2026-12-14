# Speaker resources: RAM, flash, what can be switched off

Measured on a SoundTouch 20 (firmware 27.0.6, "spotty" variant) in December 2026, idle,
with the Bose cloud replaced by AfterTouch and Alexa (`TPDA`) already disabled.

## Hardware

| | |
|---|---|
| SoC | TI AM335x, 1 × Cortex-A8 ~600 MHz (ARMv7, NEON) |
| RAM | 120 MB usable, **no swap**; ~52 MB "available" at idle |
| Kernel / libc | Linux 3.14, glibc 2.15, OpenSSL 1.0.2, BusyBox 1.19 |
| NAND | 256 MB, ping/pong layout (see below) |

qobuz-soundtouch is built as a **static musl binary** with rustls, so none of the old system
libraries matter.

## qobuz-soundtouch footprint

| Where | Binary | Memory |
|---|---|---|
| On the speaker (ARMv7, `tools/build.sh speaker`) | 3.9 MB | **5.1 MB private**, 2 threads, ~0 % CPU when idle |
| On a VM (x86_64 static, `tools/build.sh vm`) | 4.8 MB | ~6 MB RSS |
| Each extra Qobuz account in the same daemon (family) | — | **~1.8 MB private** (measured: 2.8 MB → 4.5 MB for two accounts) |

The speaker itself decodes the audio; the daemon only exchanges small control messages.

## Memory per stock process

Private memory (what is really freed if the process stops), from `/proc/<pid>/smaps`:

| Process | Private | What it does | Can it go? |
|---|---|---|---|
| APServer | 16.9 MB | audio engine | ❌ never |
| BoseApp | 15.2 MB | sources, buttons, display, `:8090` API, STS server | ❌ never |
| STSCertified | 13.5 MB | stock sources (Spotify, radios, presets, DLNA renderer…) | ❌ (needed for presets, radios, DLNA) |
| UpnpSource | 3.1 MB | browse a DLNA/UPnP **media server** ("Stored Music") | ⚠️ yes if you have no NAS music |
| IoT | 2.9 MB | Bose IoT cloud link (dead since the 2026 shutdown) | ✅ yes |
| TPDA | ~2 MB | Alexa voice; retries a dead service 10×/s and floods the log | ✅ yes (recommended) |
| Bluetooth + SS1BTPM | 2.3 MB | Bluetooth audio from a phone | ⚠️ yes if you never use Bluetooth |
| BTLESetup | 1.8 MB | first-time setup over Bluetooth LE | ✅ yes |
| LegacyProduct | 1.4 MB | unclear, BoseApp talks to it | ❌ keep |
| SoftwareUpdate | 1.3 MB | Bose firmware updates (there will be none) | ✅ yes |
| WebServer | 1.3 MB | websocket notifications on `:8080` | ❌ keep |
| NetManager | 1.1 MB | Wi-Fi / network | ❌ never |
| CLIServer | 0.7 MB | Bose CLI on `:17000` (recovery path for SSH) | ❌ keep |
| scmmond, scm_finalize, avahi-daemon, Firewall, PtsServer | < 1 MB each | amp monitor, boot, mDNS, firewall, setup page | ❌ keep |

**Safe set** (TPDA, IoT, BTLESetup, SoftwareUpdate): ~6 MB more free memory and much less log
noise. Adding UpnpSource and Bluetooth: ~11 MB. Disabling TPDA dropped the load average from
1.1 to 0.15 on our speaker.

### How to switch daemons off (reversible)

Bose's supervisor `shepherdd` reads its daemon lists from `/var/run/shepherd/*.xml` (links to
`/opt/Bose/etc/Shepherd-*.xml`) — **unless `/mnt/nv/shepherd/` exists**, in which case
`/etc/init.d/SoundTouch` uses that directory at boot instead. It is on the writable, persistent
partition, so nothing in the read-only system is modified.
`pkill -HUP shepherdd` makes it re-read its directory and start/stop daemons immediately.

```bash
# dry run: print the resulting lists
deploy/speaker/disable-daemons.sh <speaker-ip> TPDA IoT BTLESetup SoftwareUpdate
# apply (the list is the COMPLETE set you want off; run it again with another list to change)
deploy/speaker/disable-daemons.sh <speaker-ip> --apply TPDA IoT BTLESetup SoftwareUpdate
# turn everything back on
deploy/speaker/disable-daemons.sh <speaker-ip> --apply --none
```

Full revert by hand: `rm -r /mnt/nv/shepherd && reboot` (this also removes a standalone
qobuz-soundtouch install, whose entry lives there too).

Watch `logread` after disabling something: if BoseApp starts retrying the missing daemon in a
loop, turn it back on.

## Flash

| Area | Size | Use |
|---|---|---|
| `/mnt/nv` (UBI `persistent_volume`) | 31.6 MB, ~27 MB free | settings, Bose persistence; **standalone install goes here** (binary 3.9 MB + run.sh + icon + env) |
| `/mnt/update` (UBI `update_volume`) | 10.9 MB, ~6 MB free | Bose update staging (now only `SoftwareUpdateInstaller`, 1.8 MB) |
| root file system (Ping bank, `mtd8`) | 96 MB UBI, **read-only, 95 % full** | do not touch |
| Pong bank (`mtd9`, + kernel `mtd7`) | 96 MB + 5 MB | the second firmware copy. U-Boot's `bootcmd` only boots Ping; Pong was only used by the (dead) updater |

Running **AfterTouch on the speaker too** (its "on-device" mode, verified on SoundTouch 20 FW
27.0.6 by that project, see its *On-Device Install Walkthrough*): the armv7 binary is 17.3 MB
at v0.143.0 (UBIFS compresses it on `/mnt/nv`) plus a few MB of data, and it used ~19 MB RSS
(28 MB peak) on x86. Its installer writes a small init script to the root file system and, on
the ST20, exposes its admin UI on port 17008 (the Wi-Fi chip does not pass `:8000`). With qobuz-soundtouch (~4 MB flash, ~5 MB RAM) everything fits in `/mnt/nv`
and in memory, more comfortably once the safe set above is disabled. The local Piper TTS
some AfterTouch setups use cannot run on the speaker.

Measured on one SoundTouch 20 with everything on the speaker (AfterTouch v0.143.0 on-device +
qobuz-soundtouch, TPDA/IoT/SoftwareUpdate off): MemAvailable ~52-59 MB; RSS AfterTouch ~12 MB
(`GOMEMLIMIT=24MiB`), qobuz-soundtouch ~5 MB; `/mnt/nv` ~17 MB free.

**AfterTouch on port 80**: `AFTERTOUCH_LAN_PORT=80` in its `aftertouch.conf` makes its init script
redirect LAN port 80 to its `:8000` (`http://<speaker-ip>/`). Bose's own port-80 server (the
"Access Point Setup" page and the support log export) is then no longer reachable from the LAN.
Undo: `AFTERTOUCH_LAN_PORT=none`, then `/etc/init.d/aftertouch restart`.

**A "Compte Qobuz" link on AfterTouch's home page** (optional, unofficial):
`tools/aftertouch-qobuz-link.py IN OUT [PORT]` copies the AfterTouch binary with a link to
`http://<same host>:PORT/` (the login page, default 8001) added to the top bar of its landing
page. The page is stored uncompressed in the binary; the script overwrites a JavaScript comment
with a script of the same length, so nothing else moves. It refuses (exit 2) when the page does
not look as expected. Stop AfterTouch, copy the result over `/mnt/nv/aftertouch/aftertouch-service`
(the flash has no room for both: keep the original elsewhere), start it. An AfterTouch update
removes the link; run the script again on the new binary. Tested with v0.143.0.

## Logs and flash wear

The standalone launcher (`deploy/speaker/run.sh`) sends output to the speaker's syslog
(`logread`, a RAM ring buffer of 512 KB) and keeps its working directory in `/tmp` (RAM):
nothing is written to flash while it runs.

## Backup first

Before changing anything on a speaker, take a full raw backup (`tools/soundtouch-backup.sh`,
~460 MB, read-only on the speaker, every image verified). It contains your Wi-Fi key and
account tokens: keep it private.
