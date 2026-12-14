# qobuz-soundtouch daemon

Fork of [qconnect](https://github.com/ahcm/qconnect) (see `UPSTREAM-README.md`) with a
Bose SoundTouch backend. See the repository root README and `docs/`.

```bash
cargo build --release                         # native, without local audio (default)
cargo build --release --features local-audio  # upstream behaviour: play through ALSA
../tools/build.sh vm|speaker|all              # static x86_64 / ARMv7 binaries (profile "speaker")
```

Run against a speaker:

```bash
set -a; . ../living-room.env; set +a
./target/release/qobuz-soundtouch serve        # SOUNDTOUCH_HOST etc. come from the env file
```

Main options (CLI flag / environment variable): `--soundtouch-host` / `SOUNDTOUCH_HOST`,
`--max-volume` / `SOUNDTOUCH_MAX_VOLUME`, `--device-name` / `QCONNECT_DEVICE_NAME`,
`--device-model` / `QCONNECT_DEVICE_MODEL`, `--device-brand` / `QCONNECT_DEVICE_BRAND`,
`--device-uuid` / `QCONNECT_DEVICE_UUID`, `--app-id` / `QOBUZ_APP_ID`,
`--user-auth-token` / `QOBUZ_USER_AUTH_TOKEN`, `--login-port` / `QOBUZ_LOGIN_PORT` (web page listing
the Qobuz accounts, add / change / remove, `src/web_login.rs`), `--token-file` / `QOBUZ_TOKEN_FILE`
(account 1's token saved by that page, wins over the env token), `--accounts-dir` /
`QOBUZ_ACCOUNTS_DIR` (tokens of accounts 2…, `<n>.token`), `--max-accounts` / `QOBUZ_MAX_ACCOUNTS`
(default 6); environment only: `SOUNDTOUCH_SOURCE_NAME`,
`SOUNDTOUCH_ACCOUNT_NAME`, `SOUNDTOUCH_ICON_URL`, `RUST_LOG`.

Several accounts, one speaker (`src/sts_playback.rs`): a shared `Speaker` holds the single STS
link (one Bose source); each account's `StsPlayback` is a Qobuz Connect renderer of its own.
Starting or resuming playback makes an account the owner of the speaker; the previous owner is
paused (`MprisCommand::Pause` to its controllers). URL ids are unique across accounts so stale
`AUDIO_STATUS` events are ignored.

Note: upstream's unit tests do not compile (a missing `queue_command_proto` test module in the
upstream tree); this fork does not change that yet.
