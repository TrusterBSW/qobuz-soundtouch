# qobuz-soundtouch

**Qobuz Connect for Bose SoundTouch speakers.** Pick music in the official Qobuz app
(iPhone, Android, desktop) and play it on a SoundTouch, which streams the FLAC from Qobuz
itself — like Spotify Connect used to work, but with Qobuz.

*En français : [README.fr.md](README.fr.md).*

- Shows up in the Qobuz apps as a normal Qobuz Connect device ("Living room").
- Appears on the speaker as a native source: title, artist and cover on the display, the
  speaker's buttons (play/pause/next/previous) and volume work in both directions.
- The speaker downloads the audio itself (FLAC 16/44.1 from the Qobuz CDN); the daemon only
  exchanges control messages.
- Runs either on any small Linux host in the speaker's network (VM, NAS, Raspberry Pi), or
  **directly on the speaker** (standalone: ~4 MB binary, ~5 MB of RAM).

> **Unofficial.** Not affiliated with Qobuz or Bose. It relies on Qobuz's private Connect
> protocol/web API and on a reverse-engineered internal Bose protocol. Either may change, and
> unofficial clients may breach Qobuz's terms of use (a previous open-source Qobuz client was
> taken down at Qobuz's request). Use at your own risk, with your own subscription.

## Status

Tested on a **SoundTouch 20, firmware 27.0.6**, after the May 2026 Bose cloud shutdown, with
[AfterTouch](https://github.com/gesellix/Bose-SoundTouch) replacing the Bose cloud:
play, pause/resume, seek, next/previous, volume, speaker buttons, metadata and artwork, from
the Qobuz iPhone app. Other SoundTouch models with the same software (10, 30, Portable…) are
likely to work but are untested.

Known limits: CD quality max (the speaker cannot decode 24-bit / > 48 kHz), ~2 s gap between
tracks, no SoundTouch multi-room grouping.

## How it works

```
Qobuz app ──► Qobuz Connect cloud ──► qobuz-soundtouch ──(Bose "STS" source protocol)──► BoseApp
                                                                                           │
                                         Qobuz CDN ◄── HTTPS FLAC download ── APServer ◄───┘
```

The daemon is a fork of [qconnect](https://github.com/ahcm/qconnect) (a Qobuz Connect
renderer) whose local audio player is replaced by a client for the SoundTouch's internal
source protocol ("STS", reverse-engineered from the stock Spotify source). Details:
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md), [docs/STS-PROTOCOL.md](docs/STS-PROTOCOL.md).

## Requirements

- A SoundTouch on your network, and a Qobuz subscription (a trial works).
- To build: Rust ≥ 1.85. For static builds, `cargo-zigbuild` + zig (see `tools/build.sh`).
- To get the token: Python 3 and a browser on the same machine.
- **Standalone mode**, daemon tuning and backups: root SSH on the speaker
  (see [docs/TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md#getting-root-ssh-on-the-speaker)).
  **Take a backup first**: `tools/soundtouch-backup.sh <speaker-ip>`.

## Quick start

### 1. Build

```bash
tools/build.sh all       # daemon/target/x86_64-unknown-linux-musl/speaker/qobuz-soundtouch  (VM)
                         # daemon/target/armv7-unknown-linux-musleabihf/speaker/qobuz-soundtouch (speaker)
```

### 2. Connect your Qobuz account

```bash
python3 tools/qobuz_auth.py login        # sign in on qobuz.com in your browser
python3 tools/qobuz_auth.py env --host <speaker-ip> --name "Living room" > living-room.env
chmod 600 living-room.env                # contains your token
```

Use `--host 127.0.0.1` for standalone mode. Optional: `--login-port 8001` adds a page at
`http://<speaker-ip>:8001/` with a **Sign in to Qobuz** button, to (re)connect the account from
any browser on the LAN (token expired, family member…). Setting up somebody else's account: use a separate
session directory (`--conf DIR`), and `login --paste` if they are not at your computer. See
[docs/QOBUZ-ACCOUNT.md](docs/QOBUZ-ACCOUNT.md) (token renewal, **family use**: one daemon serves
several Qobuz accounts, whoever plays last gets the speaker; several speakers).

### 3a. Run it on a Linux host (VM, NAS, Pi)

The host **must be in the same /24 subnet as the speaker** (the speaker firewall drops other
subnets).

```bash
scp daemon/target/x86_64-unknown-linux-musl/speaker/qobuz-soundtouch living-room.env deploy/vm/* host:
ssh host sudo ./install.sh qobuz-soundtouch living-room.env main
# → systemd service qobuz-soundtouch@main, logs: journalctl -u qobuz-soundtouch@main
```

### 3b. Or run it on the speaker itself (standalone)

```bash
deploy/speaker/install.sh <speaker-ip> living-room.env
# → /mnt/nv/qobuz/, started and supervised by Bose's shepherdd, logs: logread | grep qobuz
```

Never run both modes with the same `.env` (same device UUID / source name) at the same time.

### 4. Play

In the Qobuz app, open the device picker and choose "Living room".

## Freeing resources on the speaker

Measured RAM/flash, which stock Bose daemons can be switched off (Alexa, IoT, BLE setup,
updates…) and how, reversibly: [docs/SPEAKER-RESOURCES.md](docs/SPEAKER-RESOURCES.md).

```bash
deploy/speaker/disable-daemons.sh <speaker-ip>          TPDA IoT BTLESetup SoftwareUpdate  # dry run
deploy/speaker/disable-daemons.sh <speaker-ip> --apply  TPDA IoT BTLESetup SoftwareUpdate
```

## Repository

| Path | |
|---|---|
| `daemon/` | the Rust daemon (fork of qconnect) |
| `deploy/vm/` | systemd template unit + installer |
| `deploy/speaker/` | standalone installer/uninstaller, launcher, `disable-daemons.sh` |
| `deploy/qobuz-soundtouch.env.example` | every setting, commented |
| `tools/` | `qobuz_auth.py` (account/token), `build.sh`, `make-oled-icon.py`, `soundtouch-backup.sh`, `aftertouch-qobuz-link.py` (optional link on AfterTouch's page) |
| `docs/` | architecture, STS protocol, speaker resources, account & family, troubleshooting |
| `assets/` | display icon (46×32) |

The display icon shipped here is an original "Q" glyph. `tools/make-oled-icon.py official`
renders the official Qobuz wordmark from play.qobuz.com on your machine if you prefer it (it
is a Qobuz trademark, so it is not redistributed here).

## Credits and license

- [qconnect](https://github.com/ahcm/qconnect) by Andreas Hauser (EUPL-1.2), built on the
  qconnect crates of the QBZ project by vicrodh.
- [AfterTouch / Bose-SoundTouch](https://github.com/gesellix/Bose-SoundTouch) by gesellix, for
  keeping SoundTouch speakers alive and documenting how to get into them.

Licensed under the **EUPL-1.2** (see `LICENSE`), like the code it derives from.
