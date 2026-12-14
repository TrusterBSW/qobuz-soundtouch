# The SoundTouch "STS" source protocol

How a music service plugs into a Bose SoundTouch as a native source (like Spotify, Deezer,
Amazon, TuneIn, the DLNA renderer…). Reverse-engineered on a SoundTouch 20, firmware
27.0.6 (2022), from the protobuf descriptors embedded in the Bose binaries and from loopback
captures of the stock Spotify source. Everything below was observed on real hardware.

## Processes involved

| Process | Role |
|---|---|
| `BoseApp` | the brain: sources, presets, buttons, display, web API on `:8090`, STS server on `:30030` |
| `STSCertified` | hosts the stock "certified" sources (Spotify eSDK, Deezer, Amazon, iHeart, SiriusXM, LocalMusic/DLNA renderer on `:8091`, QPlay, radios…) |
| `APServer` | audio engine: HTTP(S) client, demuxers, decoders (MP3, AAC/HE-AAC, FLAC, ALAC, Vorbis, WMA, PCM), ASRC to 46 875 Hz, DSP over SPI. There is **no ALSA**: the codec/DSP devices (`/dev/snd/snd_shelby`, `snd_aic3256`) are private to APServer |
| `shepherdd` | supervisor that starts/restarts every daemon (see SPEAKER-RESOURCES.md) |

A source never touches audio samples itself: it hands BoseApp a URL (or a local stream)
and APServer downloads and decodes it.

## Framing

TCP, both directions, each message:

```
uint32 big-endian length | IPCMessageEnvelopeBase (protobuf)
```

```proto
message IPCMessageEnvelopeBase {
  required int32  msg_type      = 1;  // 1 EVENT, 2 REQUEST, 3 RESPONSE
  required int32  msg_module_id = 2;  // always 0
  required int32  msg_id        = 3;  // see table
  required bytes  msg_contents  = 6;  // the payload message
  optional uint32 sequence      = 7;  // per-sender counter; a RESPONSE reuses the request's
  optional string msg_typename  = 8;  // short payload type name, e.g. "AudioSetURL"
}
```

Payload structs used by this project are in `daemon/src/sts.rs` (hand-written prost structs).

## Message ids

| id | name | direction | payload |
|---|---|---|---|
| 2 / 3 / 4 / 5 | PLAY / PAUSE / STOP / PLAYTOGGLE | both (source → Bose: state notification; Bose → source: button) | Void |
| 15 / 16 / 26 | SKIP_NEXT / SKIP_PREVIOUS / SKIP_PREVIOUS_FORCE | Bose → source (buttons) | Void |
| 17 | AUDIO_STATUS | Bose → source, ~1/s while playing | AudioStatus |
| 18 / 20 | VOLUME_STATUS / MUTE_STATUS | Bose → source (not sent to proxy accounts, see quirks) | Volume / Mute |
| 19 | NETWORK_STATUS | Bose → source | NetworkStatus |
| 27 | POWER_OFF | Bose → source | Void |
| 28 | SEEK_TO_TIME | Bose → source | SeekToTime{startSecond} |
| 65 | NOW_PLAYING_CHANGE | source → Bose | NowPlayingChange{nowPlaying} |
| 66 | ERRORS | source → Bose | AsyncError |
| 67 / 68 | SELECT / DESELECT | source → Bose | SourceSelect{resume} / SourceDeselect{error} |
| 69 | AUDIO_SET_URL | source → Bose | AudioSetURL |
| 70 / 71 / 72 | AUDIO_PLAY / AUDIO_PAUSE / AUDIO_STOP | source → Bose | Void |
| 73 / 75 | VOLUME_CONTROL / MUTE_CONTROL | source → Bose (REQUEST) | Volume / Mute |
| 74 | RECENT | source → Bose | ContentItem |
| 76 | STATUS | source → Bose | Status{status: 1 READY} |
| 79 | ENABLE_VOLUME_STATUS | source → Bose | Void |
| 129 | NOW_PLAYING | Bose → source (REQUEST, every ~2-10 s while active) | → NowPlayingResponse |
| 133 / 134 | ACTIVATE / DEACTIVATE | Bose → source (REQUEST) | Void / DeactivateRequest → Void |
| 192 | CREATE_ACCOUNT_PROXY | source → Bose (REQUEST) | {user, canPersistAsCurrentSource} → {port} |
| 193 | PROTOCOL_VERSION | both (REQUEST) | Void → {major: 4, minor: 1} |
| 194 | REGISTER_SERVICE | source → Bose (REQUEST) | {source, multiRoomAllowed} → Void |
| 196 | FLEX_UI | Bose → source (REQUEST) | Void → FlexUIResponse |
| 199 | RECREATE_ACCOUNT | Bose → source (REQUEST) | stored account {user, secret, port} |
| 203 | ZEROCONF_REGISTER_SERVICE | source → Bose (REQUEST) | BoseApp publishes an mDNS service for the source |
| 210 | GET_SERVICE_SETTINGS | source → Bose (REQUEST) | → e.g. STREAMING_QUALITY |

## Registering a source

```
source → BoseApp:30030 (one TCP connection per source; the LAN works too, see firewall note)
  ⇄ PROTOCOL_VERSION                         both sides ask, both answer {4, 1}
  → REGISTER_SERVICE {source:"QOBUZ"}        ← Void          (any name is accepted)
  ← FLEX_UI                                  → FlexUIResponse (icon + capabilities, see quirks)
  ← NETWORK_STATUS
  → CREATE_ACCOUNT_PROXY {user:"QobuzConnect", canPersistAsCurrentSource:false}  ← {port: N}
source → BoseApp:N (second connection = the account session)
  → STATUS {READY}                           the source now shows READY in :8090/sources
  → ENABLE_VOLUME_STATUS
```

Stock sources that have a Bose account get `RECREATE_ACCOUNT` instead of creating a proxy;
"Connect"-style sources (Spotify Connect, QPlay, UPnP) create proxy accounts like above.
When the account connection closes, BoseApp removes the account, its recents and the source
from its registry: nothing persists.

## Playing

All on the account connection:

```
→ SELECT {resume:false}            the source asks to become the active source (speaker wakes up)
← ACTIVATE (request)               → Void
→ AUDIO_STOP
→ AUDIO_SET_URL {url, urlId, seekTimeMs?, connectionTimeout?, bufferingTimeout?}
→ NOW_PLAYING_CHANGE {title, artist, album, artUrl, timetotal, timeOffset, playStatus…}
→ PLAY + AUDIO_PLAY
← AUDIO_STATUS urlid CONNECTING → BUFFERING → PLAYING (timeIntoTrack in seconds)
...
← AUDIO_STATUS STOPPED reason ENDOFTRACK      → next track: AUDIO_STOP + new AUDIO_SET_URL
```

- **Pause / resume**: `PAUSE` + `AUDIO_PAUSE`, then `PLAY` + `AUDIO_PLAY`: the same stream resumes.
- **Seek**: there is no seek message from the source side: send a new `AUDIO_SET_URL` with
  `seekTimeMs` (APServer uses HTTP range requests). Works with Qobuz FLAC URLs.
- **Next track**: new `AUDIO_SET_URL` with a new `urlId`; statuses carry `urlid`, so late
  statuses of the previous URL can be ignored. One URL per track: even Spotify is not gapless
  (≈0.7 s gap from a local stream, ≈1.8 s from an HTTPS URL).
- **Errors**: `AUDIO_STATUS` with `error` (DECODER, TIMEOUT, BAD_URL…). APServer gives up after
  `bufferingTimeout` (default 60 s); the stock Spotify source then sends `ERRORS` + `DESELECT`.
- **Being replaced**: when the user picks another source, BoseApp sends `DEACTIVATE`.
- **Buttons**: while the source is active, BoseApp forwards PLAY / PAUSE / PLAYTOGGLE /
  SKIP_NEXT / SKIP_PREVIOUS to it as events (the source decides what to do).

Spotify's own path: the Spotify eSDK delivers compressed Ogg Vorbis, STSCertified serves it on
`/tmp/spotifyaudio.uds` and the URL is `stream:spotifyaudio?nonblocking&id=N`. The start
position of a "Connect" transfer is inside that stream; BoseApp only learns it through
`NowPlaying.timeOffset`.

## What APServer can play

Tested through DLNA, the STS URL path and `LOCAL_INTERNET_RADIO` presets:

| Format | Result |
|---|---|
| FLAC 16 bit / 44.1 and 48 kHz | ✅ |
| MP3, AAC / HE-AAC, HLS (`.m3u8`) | ✅ |
| FLAC 24 bit (any rate), anything > 48 kHz | ❌ stuck in buffering → ask Qobuz for format 6 (CD) |
| HTTPS | ✅ (OpenSSL 1.0.2, 2022 CA bundle: Qobuz/Akamai CDN validates fine) |

## Quirks found the hard way

1. **Declare capabilities in FLEX_UI.** Every on-demand source answers
   `controllerUI.capabilities = 192` (+ `oledUi.oledIconUrl`); radios leave it out.
2. **VOLUME_CONTROL is applied (the speaker shows its volume overlay) but never answered.**
   Do not wait for the response.
3. **Proxy accounts never receive VOLUME_STATUS.** Poll `GET :8090/volume` to see volume
   changes made on the speaker.
4. **Two instances must not share a source + account name**: when one disconnects, BoseApp
   removes the account the other one is using (its source turns UNAVAILABLE until it registers
   again).
5. **The speaker firewall** (`/etc/init.d/Firewalls/update_iptables`) only accepts inbound Wi-Fi
   traffic from its own /24: a remote source must live in the same subnet.
6. Queue item ids start at **0** on the Qobuz side: never treat 0 as "none" (upstream qconnect did).

## The DLNA renderer (for comparison)

`STSCertified` also exposes a UPnP MediaRenderer on `:8091` (`/AVTransport/Control`). It works
for HTTP FLAC/MP3 but **rejects `https://` URLs** ("No URI supplied"; an `http://` URL that
302-redirects to HTTPS works), and `SetNextAVTransportURI` answers "Invalid Action". The STS
path has neither limitation, shows metadata/artwork natively and receives the buttons.
