# Qobuz account, token and family use

## What the daemon needs

Two values, stored in the daemon's `.env` file:

- `QOBUZ_APP_ID`: the public id of Qobuz's web player (read from play.qobuz.com).
- `QOBUZ_USER_AUTH_TOKEN`: a user token for **your** account. It gives access to your
  account: treat it like a password (file mode 600, never commit it).

Any Qobuz subscription with streaming works (a free trial too). The speaker plays CD quality
(FLAC 16/44.1); Hi-Res tracks are requested in CD quality automatically, because the
SoundTouch decoder cannot play 24-bit or > 48 kHz.

## Getting the token

Qobuz no longer accepts password logins from third-party clients, so the helper uses the same
sign-in page as the official web player:

```bash
python3 tools/qobuz_auth.py login      # opens qobuz.com in your browser; sign in there
python3 tools/qobuz_auth.py whoami     # check: account, country, offer
python3 tools/qobuz_auth.py env --host <speaker-ip> --name "Living room" > living-room.env
chmod 600 living-room.env
```

`login` must run on a machine with a browser: Qobuz redirects the browser to
`http://127.0.0.1:53682/callback` (a tiny server started by the tool) with a one-time code,
which is exchanged for the token. Your password only goes to qobuz.com. The session is saved
in `~/.config/qobuz-soundtouch/session.json` (mode 600). Copy the generated `.env` to the
VM / speaker; you do not need Python there.

## Renewing or revoking

- Tokens are long-lived. If the speaker disappears from the Qobuz apps and the logs show
  authentication errors, run `qobuz_auth.py whoami`; if it fails, `login` again, regenerate
  the `.env` keeping the same UUID (`--uuid <old value>`), copy it and restart the service.
- Changing your Qobuz password or signing out of all devices may revoke the token.
- To cut access, revoke the token (sign out everywhere / change password) and delete the `.env`.

## Where the speaker shows up

Qobuz Connect devices are **per account**: the renderer appears in the device list of every
Qobuz app (iOS, Android, desktop, web) signed in with the account whose token the daemon
uses, and only there. Discovery goes through Qobuz's servers, not the local network: phone
and speaker do not even need to be on the same network.

## Family use

How many people can use it depends on whose account the daemon runs with.

### One shared account (simplest)

Everybody signs in to the Qobuz app with the same account. Everyone sees the speaker. Like
most streaming services, Qobuz normally allows one active playback at a time per account: if
two people listen at once on different devices, one of them gets interrupted.

### One account per person (Qobuz Family plan)

Run **one daemon instance per account**. Each instance appears under the device name you
give it, in that person's app only. On the same speaker, each instance needs:

| setting | why |
|---|---|
| its own token (`login` with that person's account, then `env`) | which account it serves |
| `QCONNECT_DEVICE_UUID` | unique per instance |
| `QCONNECT_DEVICE_NAME` | e.g. "Living room (Alice)" |
| `SOUNDTOUCH_SOURCE_NAME` / `SOUNDTOUCH_ACCOUNT_NAME` | **must differ** (e.g. `QOBUZ_ALICE` / `QobuzAlice`): two instances sharing these names knock each other off the speaker |

```bash
python3 tools/qobuz_auth.py env --host <speaker-ip> --name "Living room (Alice)" \
        --source QOBUZ_ALICE --account QobuzAlice > alice.env
# VM:      sudo deploy/vm/install.sh qobuz-soundtouch-x86_64 alice.env alice
# speaker: deploy/speaker/install.sh <speaker-ip> alice.env alice
```

The speaker only plays one source at a time: whoever presses play last takes the speaker over,
as with Spotify Connect. Each instance costs ~5 MB of RAM on the speaker, ~6 MB on a VM.
Running several instances was tested for registration side by side; switching between
several real accounts has not been tested.

### Several speakers

One instance per speaker (different `SOUNDTOUCH_HOST`, name, UUID). There is no grouping:
SoundTouch multi-room zones are not driven by this project.

## Behaviour worth knowing

- When an instance starts (boot, restart), it announces itself as the account's active
  renderer, like upstream qconnect does. If you were listening on another device of the same
  account at that moment, the Qobuz apps switch to the speaker (playback stays paused).
- Volume: the daemon announces the speaker's real volume when it joins, so the apps never push
  a stale 100 % to it. `SOUNDTOUCH_MAX_VOLUME` caps every volume sent to the speaker.
- Unofficial: this uses Qobuz's private Connect protocol and web API. Qobuz may change them at
  any time, and using unofficial clients may breach their terms of use. A previous open-source
  client (QBZ) was taken down at Qobuz's request. Use at your own risk.
