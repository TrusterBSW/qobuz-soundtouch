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
`--user-auth-token` / `QOBUZ_USER_AUTH_TOKEN`, `--login-port` / `QOBUZ_LOGIN_PORT` (web page to
(re)connect the account, `src/web_login.rs`), `--token-file` / `QOBUZ_TOKEN_FILE` (token saved
by that page, wins over the env token); environment only: `SOUNDTOUCH_SOURCE_NAME`,
`SOUNDTOUCH_ACCOUNT_NAME`, `SOUNDTOUCH_ICON_URL`, `RUST_LOG`.

Note: upstream's unit tests do not compile (a missing `queue_command_proto` test module in the
upstream tree); this fork does not change that yet.
