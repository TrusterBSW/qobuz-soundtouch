# Troubleshooting

## Where are the logs?

| Mode | Command |
|---|---|
| VM / host | `journalctl -u qobuz-soundtouch@<instance> -f` |
| Standalone (on the speaker) | `ssh root@<speaker> 'logread \| grep qobuz'` (RAM buffer: last few minutes only) |

More detail: `RUST_LOG=info,qobuz_soundtouch=debug` in the `.env`, then restart. At debug level
every STS message to/from the speaker is logged (`sts acct >> type=… id=…`).

Speaker side, Bose's own very verbose log is in `logread` too (BoseApp, APServer, STSCertified).

## Quick health check

```bash
curl -s http://<speaker>:8090/sources | grep QOBUZ      # → status="READY"
curl -s http://<speaker>:8090/now_playing               # source, track, time
curl -s http://<speaker>:8090/volume
python3 tools/qobuz_auth.py whoami                        # token still valid?
```

## Symptoms

**The speaker does not appear in the Qobuz app**
- The app must be signed in with the account whose token the daemon uses (see QOBUZ-ACCOUNT.md).
- Check the daemon is running and logs `transport_authenticated` / `source … registered`.
- Token expired: `whoami` fails → `login` again, update the `.env`, restart.

**Source missing or `UNAVAILABLE` in `/sources`**
- The daemon cannot reach BoseApp. From a VM: it must be in the **same /24 subnet** as the
  speaker; the speaker firewall drops everything else (no ping, no TCP 8090/30030).
- Two instances with the same `SOUNDTOUCH_SOURCE_NAME` / `SOUNDTOUCH_ACCOUNT_NAME` on one
  speaker: when one stops, the other one is knocked out. Give each instance unique names;
  restarting the remaining instance fixes it.
- BoseApp restarted (speaker reboot): the daemon reconnects by itself within ~30 s.

**Plays, but pause / next from the app do nothing**
- Usually means the app and the server disagree about the current track. Start a fresh album
  or playlist from the app. (A bug where the first track of a queue was "unknown" is fixed.)

**Volume does not change**
- `SOUNDTOUCH_MAX_VOLUME` caps it. The speaker shows its volume overlay even when the value is
  capped.

**Starts at 0:00 instead of where I was**
- Fixed: a pause used to be misread as "restart the track". Update the daemon.

**~2 s of silence between tracks**
- Expected: the speaker downloads each track as a new URL (even Spotify has ~0.7 s on this
  hardware). Gapless albums are not gapless.

**A Hi-Res album plays in CD quality**
- Expected: the SoundTouch cannot decode 24-bit or > 48 kHz; the daemon asks Qobuz for 16/44.1.

**Playback stops after ~60 s of buffering**
- APServer gave up on the stream (network, CDN). Press play again; the daemon reloads the
  track at the last position.

**Speaker log flooded with `Failed connect call for 127.0.0.1:30034`**
- That is Alexa (`TPDA`) after the Bose cloud shutdown, not this project. Disable it with
  `deploy/speaker/disable-daemons.sh` (see SPEAKER-RESOURCES.md).

**After a restart the app jumped to the speaker**
- A (re)starting instance declares itself the account's active renderer (upstream behaviour).

**Play (▶) does nothing on the speaker, the log shows `SET_STATE … Current: None`**
- Qobuz asked to play a queue without a current track (e.g. a queue left by another client).
  Start a track from an album or playlist in the app instead of the mini-player's play button.

**`Renderer removed by server. Attempting to re-join...` in the log**
- Printed whenever any device of the account leaves the session (a phone app closing, a CLI
  controller disconnecting). Harmless (upstream message).

**Several accounts: the speaker switched to someone else's music**
- Expected: with several Qobuz accounts on one daemon, whoever starts playback last gets the
  speaker; the previous account is paused in its apps. Start again to take it back.

## Getting root SSH on the speaker

Standalone mode, `disable-daemons.sh` and the backup script need root SSH on the speaker. The
[AfterTouch](https://github.com/gesellix/Bose-SoundTouch) project documents how to enable it
(`soundtouch-cli setup enable-ssh`, or the classic USB-stick `remote_services` method). The
speaker only offers legacy host keys: use
`ssh -oHostKeyAlgorithms=+ssh-rsa -oPubkeyAcceptedAlgorithms=+ssh-rsa root@<speaker>`
(the scripts already do).
