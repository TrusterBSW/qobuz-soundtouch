# Architecture

```
 Qobuz app (iPhone, Android, desktop, web)
        │  "play on Living room"
        ▼
 Qobuz Connect cloud (websocket + protobuf)
        ▲
        │ renderer "Living room" (JOIN_SESSION, SET_STATE, STATE_UPDATED…)
 ┌──────┴──────────────────────────────┐
 │ qobuz-soundtouch                    │  VM / any Linux host in the speaker's subnet,
 │  ├ Connect engine (from qconnect)   │  or the speaker itself (standalone, 127.0.0.1)
 │  ├ Qobuz API client: track/get,     │
 │  │  track/getFileUrl (FLAC 16/44.1) │
 │  └ STS source "QOBUZ"               │
 └──────┬──────────────────────────────┘
        │ STS (TCP :30030 + account port), see STS-PROTOCOL.md
        ▼
 BoseApp ──► APServer ──► downloads the signed FLAC URL from the Qobuz CDN (HTTPS) ──► DSP
```

The speaker fetches the audio itself; the daemon only carries control messages (a few KB).

## Daemon layout (`daemon/`)

Fork of [ahcm/qconnect](https://github.com/ahcm/qconnect) (EUPL-1.2), itself based on the
qconnect crates of the former QBZ project.

| File | Role |
|---|---|
| `src/transport/`, `src/app_logic.rs`, `src/app_types.rs` | Qobuz Connect websocket protocol and session/queue state (upstream) |
| `src/qobuz/` | Qobuz web API client (upstream) |
| `src/qconnect.rs` | renderer glue: applies `SetState` / volume commands, reports state every 2 s, advances to the next track; `PlaybackBackend` trait added here |
| `src/sts.rs` | **new**: STS client (framing, registration, auto-answers, reconnection) |
| `src/sts_playback.rs` | **new**: `PlaybackBackend` that drives the speaker (AUDIO_SET_URL, pause/resume, seek by reloading with `seekTimeMs`, volume, NOW_PLAYING with title/artist/cover, speaker buttons → Connect) |
| `src/player.rs`, `src/cmaf/` | upstream local ALSA player and CMAF decryption, only built with `--features local-audio` |

### Mapping

| Connect (cloud → renderer) | STS (daemon → speaker) |
|---|---|
| SetState PLAYING, new track (+ position) | `getFileUrl` (format 6, MP3 fallback) → SELECT if needed → AUDIO_STOP, AUDIO_SET_URL{seekTimeMs}, NOW_PLAYING_CHANGE, PLAY, AUDIO_PLAY |
| SetState PAUSED / PLAYING (same track) | PAUSE + AUDIO_PAUSE / PLAY + AUDIO_PLAY |
| position only | new AUDIO_SET_URL with seekTimeMs |
| SetVolume / Mute | VOLUME_CONTROL / MUTE_CONTROL (capped by SOUNDTOUCH_MAX_VOLUME) |

| STS (speaker → daemon) | Connect (renderer → cloud) |
|---|---|
| AUDIO_STATUS (state, timeIntoTrack, ENDOFTRACK) | state reports; end of track → play next queue item |
| buttons PLAY / PAUSE / PLAYTOGGLE / NEXT / PREVIOUS | player-state commands to the cloud |
| volume changed on the speaker (polled from `:8090/volume`) | VOLUME_CHANGED |
| DEACTIVATE (another source picked) | report PAUSED |

## Two ways to run it

| | VM / host | Standalone (on the speaker) |
|---|---|---|
| Binary | static x86_64 (4.8 MB) or native | static ARMv7 (3.9 MB) |
| Memory | ~6 MB on the host | ~5 MB on the speaker (of ~52 MB available) |
| Supervisor | systemd (`qobuz-soundtouch@.service`) | Bose `shepherdd` via `/mnt/nv/shepherd/` |
| Network | must be in the speaker's /24 (speaker firewall) | none: talks to 127.0.0.1 |
| Token stored | on the host, root 600 | on the speaker, which usually has passwordless root SSH: protect SSH |
| Logs | journald | speaker syslog (RAM, minutes) |
| Speaker works when the host is down | no | yes |
| Install | `deploy/vm/install.sh` | `deploy/speaker/install.sh` (from a PC, over SSH) |
