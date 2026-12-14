mod app_logic;
mod app_types;
mod cmaf;
mod models;
#[cfg(feature = "local-audio")]
mod player;
mod qconnect;
mod qobuz;
mod sts;
mod sts_playback;
mod transport;
mod web_login;

use crate::app_types::QueueCommandType;
use std::sync::OnceLock;
use std::{fmt, sync::Arc, time::Duration};

use crate::models::Quality;
use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use qconnect::{ClientOptions, QconnectClient};
use serde_json::json;
use tokio::time::sleep;
use uuid::Uuid;

/// Custom logger that detects EIO errors and signals the player to recover
struct EioDetectLogger
{
    logger: env_logger::Logger,
    eio_signal: Arc<std::sync::Mutex<Option<tokio::sync::mpsc::Sender<()>>>>,
}

impl log::Log for EioDetectLogger
{
    fn enabled(&self, metadata: &log::Metadata) -> bool
    {
        self.logger.enabled(metadata)
    }

    fn log(&self, record: &log::Record)
    {
        // Check for EIO error patterns before logging
        let msg = record.args().to_string();
        if msg.contains("snd_pcm_poll_descriptors_revents")
            || msg.contains("Unknown errno")
            || (msg.contains("(-5)") && msg.contains("output stream"))
            || (msg.contains("EIO") && msg.contains("ALSA"))
            || (msg.contains("backend-specific") && msg.contains("output stream"))
        {
            log::error!("Detected EIO error in log, triggering recovery: {}", msg);
            if let Some(ref tx) = *self.eio_signal.lock().unwrap()
            {
                let _ = tx.try_send(());
            }
        }

        // Then log normally
        self.logger.log(record);
    }

    fn flush(&self)
    {
        self.logger.flush();
    }
}

/// Static storage for the EIO signal sender (using OnceLock for safe static initialization)
static EIO_SIGNAL: OnceLock<Arc<std::sync::Mutex<Option<tokio::sync::mpsc::Sender<()>>>>> =
    OnceLock::new();

/// Get the EIO signal storage
fn eio_signal_storage() -> Arc<std::sync::Mutex<Option<tokio::sync::mpsc::Sender<()>>>>
{
    EIO_SIGNAL
        .get_or_init(|| Arc::new(std::sync::Mutex::new(None)))
        .clone()
}

/// Initialize the custom EIO-detecting logger
fn init_logger()
{
    let logger =
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).build();

    // Without this the global max level stays Off and nothing is ever logged.
    log::set_max_level(logger.filter());

    // Wrap with our EIO detector (will get the sender later)
    let eio_logger = EioDetectLogger {
        logger,
        eio_signal: eio_signal_storage(),
    };

    log::set_boxed_logger(Box::new(eio_logger)).expect("Failed to set logger");
    // Don't override the log level - let RUST_LOG environment variable control it
    // log::set_max_level(log::LevelFilter::Warn);
}

/// Update the logger with the EIO signal sender after player is created
fn update_logger_with_eio_signal(tx: tokio::sync::mpsc::Sender<()>)
{
    *eio_signal_storage().lock().unwrap() = Some(tx);
    log::info!("EIO signal sender registered with logger");
}

#[derive(Debug, Parser)]
#[command(
    author,
    version,
    about = "Standalone Qobuz Connect command-line client"
)]
struct Cli
{
    /// Qobuz Connect websocket endpoint. If omitted, qws/createToken is used.
    #[arg(long, env = "QBZ_QCONNECT_WS_ENDPOINT")]
    endpoint: Option<String>,

    /// Qobuz Connect JWT. If omitted, qws/createToken is used.
    #[arg(long, env = "QBZ_QCONNECT_JWT_QWS", alias = "jwt")]
    jwt_qws: Option<String>,

    /// Qobuz API app id used for qws/createToken.
    #[arg(long, env = "QOBUZ_APP_ID")]
    app_id: Option<String>,

    /// Qobuz user auth token used for qws/createToken.
    #[arg(long, env = "QOBUZ_USER_AUTH_TOKEN")]
    user_auth_token: Option<String>,

    /// Friendly name shown to other Qobuz Connect controllers.
    #[arg(long, env = "QCONNECT_DEVICE_NAME")]
    device_name: Option<String>,

    /// Play through a Bose SoundTouch (STS source protocol) at this host/IP instead of locally.
    #[arg(long, env = "SOUNDTOUCH_HOST")]
    soundtouch_host: Option<String>,

    /// Maximum volume (0-100) ever applied to the SoundTouch.
    #[arg(long, env = "SOUNDTOUCH_MAX_VOLUME", default_value_t = 100)]
    max_volume: u32,

    /// Brand announced to Qobuz Connect controllers.
    #[arg(long, env = "QCONNECT_DEVICE_BRAND")]
    device_brand: Option<String>,

    /// Model announced to Qobuz Connect controllers.
    #[arg(long, env = "QCONNECT_DEVICE_MODEL")]
    device_model: Option<String>,

    /// Persistent device UUID. Defaults to one stored under the user config dir.
    #[arg(long, env = "QCONNECT_DEVICE_UUID")]
    device_uuid: Option<String>,

    /// Serve a web page on this port to (re)connect the Qobuz account from a browser (serve only).
    #[arg(long, env = "QOBUZ_LOGIN_PORT")]
    login_port: Option<u16>,

    /// File holding the token obtained through the login page; takes precedence over
    /// QOBUZ_USER_AUTH_TOKEN when present.
    #[arg(long, env = "QOBUZ_TOKEN_FILE")]
    token_file: Option<std::path::PathBuf>,

    /// Directory holding the tokens of the extra Qobuz accounts (2, 3…) added through the
    /// login page (default: the token file's path with the extension "accounts").
    #[arg(long, env = "QOBUZ_ACCOUNTS_DIR")]
    accounts_dir: Option<std::path::PathBuf>,

    /// Maximum number of Qobuz accounts served by this process (SoundTouch mode; 1 disables
    /// extra accounts).
    #[arg(long, env = "QOBUZ_MAX_ACCOUNTS", default_value_t = 6)]
    max_accounts: usize,

    /// Subscribe channel hex values, comma-separated when read from env.
    #[arg(
        long = "subscribe-channel",
        env = "QBZ_QCONNECT_SUBSCRIBE_CHANNELS_HEX",
        value_delimiter = ','
    )]
    subscribe_channels_hex: Vec<String>,

    /// Emit machine-readable JSON events.
    #[arg(long)]
    json: bool,

    /// Websocket connect timeout in milliseconds.
    #[arg(long, default_value_t = 10_000)]
    connect_timeout_ms: u64,

    /// Initial reconnect backoff in milliseconds.
    #[arg(long, default_value_t = 2_000)]
    reconnect_backoff_ms: u64,

    /// Maximum reconnect backoff in milliseconds.
    #[arg(long, default_value_t = 30_000)]
    reconnect_backoff_max_ms: u64,

    /// Keepalive ping interval in milliseconds.
    #[arg(long, default_value_t = 30_000)]
    keepalive_interval_ms: u64,

    /// QCloud protocol version.
    #[arg(long, default_value_t = 1)]
    qcloud_proto: u32,

    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command
{
    /// Obtain or save Qobuz credentials.
    Login
    {
        /// Save pasted credentials instead of running browser OAuth.
        #[arg(long)]
        manual: bool,
        /// Qobuz API app id to save for this client.
        #[arg(long)]
        app_id: Option<String>,
        /// Qobuz user auth token to save for this client.
        #[arg(long)]
        user_auth_token: Option<String>,
        /// Bind address for the temporary OAuth callback listener.
        #[arg(long, default_value = "127.0.0.1")]
        bind: String,
        /// Seconds to wait for the browser callback.
        #[arg(long, default_value_t = 120)]
        timeout_secs: u64,
        /// Print the raw token after login.
        #[arg(long)]
        print_token: bool,
        /// Print the browser URL without attempting to open it.
        #[arg(long)]
        no_browser: bool,
    },
    /// List audio output devices.
    AudioDevices,
    /// Join Qobuz Connect and expose this process as a headless renderer.
    Serve
    {
        /// Periodic renderer state report interval.
        #[arg(long, default_value_t = 2)]
        report_interval_secs: u64,
        /// Disable local audio output while still advertising a renderer.
        #[arg(long)]
        no_audio: bool,
        /// Output device name for local audio playback.
        #[arg(long, env = "QCONNECT_AUDIO_DEVICE")]
        audio_device: Option<String>,
        /// Preferred Qobuz playback quality.
        #[arg(long, default_value_t = PlaybackQuality::UltraHiRes)]
        audio_quality: PlaybackQuality,
        /// Disable MPRIS/D-Bus media controls.
        #[arg(long)]
        no_mpris: bool,
    },
    /// Connect, request state, print events, and exit.
    Status
    {
        /// Seconds to wait for server events before exiting.
        #[arg(long, default_value_t = 5)]
        wait_secs: u64,
    },
    /// Request and print the remote queue.
    Queue
    {
        /// Seconds to wait for queue events before exiting.
        #[arg(long, default_value_t = 5)]
        wait_secs: u64,
    },
    /// Replace the remote queue with Qobuz track ids.
    Load
    {
        track_ids: Vec<u64>,
        #[arg(long, default_value_t = 0)]
        start_index: usize,
        #[arg(long)]
        shuffle: bool,
        #[arg(long, default_value_t = 5)]
        wait_secs: u64,
    },
    /// Append Qobuz track ids to the remote queue.
    Add
    {
        track_ids: Vec<u64>,
        #[arg(long, default_value_t = 5)]
        wait_secs: u64,
    },
    /// Insert Qobuz track ids after a queue item id, or at the front when omitted.
    Insert
    {
        track_ids: Vec<u64>,
        #[arg(long)]
        after_queue_item_id: Option<u64>,
        #[arg(long, default_value_t = 5)]
        wait_secs: u64,
    },
    /// Clear the remote queue.
    Clear
    {
        #[arg(long, default_value_t = 5)]
        wait_secs: u64,
    },
    /// Tell the active renderer to play.
    Play
    {
        #[arg(long, default_value_t = 5)]
        wait_secs: u64,
    },
    /// Tell the active renderer to pause.
    Pause
    {
        #[arg(long, default_value_t = 5)]
        wait_secs: u64,
    },
    /// Tell the active renderer to stop.
    Stop
    {
        #[arg(long, default_value_t = 5)]
        wait_secs: u64,
    },
    /// Set or adjust active renderer volume.
    Volume
    {
        #[arg(long)]
        set: Option<i32>,
        #[arg(long)]
        delta: Option<i32>,
        #[arg(long)]
        mute: Option<bool>,
        #[arg(long, default_value_t = 5)]
        wait_secs: u64,
    },
    /// Enable or disable shuffle.
    Shuffle
    {
        mode: Toggle,
        #[arg(long, default_value_t = 5)]
        wait_secs: u64,
    },
    /// Set repeat mode.
    Repeat
    {
        mode: RepeatMode,
        #[arg(long, default_value_t = 5)]
        wait_secs: u64,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum Toggle
{
    On,
    Off,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum RepeatMode
{
    Off,
    One,
    All,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum PlaybackQuality
{
    Mp3,
    Lossless,
    HiRes,
    UltraHiRes,
}

impl PlaybackQuality
{
    fn to_qobuz_quality(self) -> Quality
    {
        match self
        {
            PlaybackQuality::Mp3 => Quality::Mp3,
            PlaybackQuality::Lossless => Quality::Lossless,
            PlaybackQuality::HiRes => Quality::HiRes,
            PlaybackQuality::UltraHiRes => Quality::UltraHiRes,
        }
    }
}

impl fmt::Display for PlaybackQuality
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result
    {
        let value = match self
        {
            PlaybackQuality::Mp3 => "mp3",
            PlaybackQuality::Lossless => "lossless",
            PlaybackQuality::HiRes => "hi-res",
            PlaybackQuality::UltraHiRes => "ultra-hi-res",
        };
        f.write_str(value)
    }
}

#[tokio::main]
async fn main() -> Result<()>
{
    install_rustls_crypto_provider();
    init_logger();

    let cli = Cli::parse();
    let command = cli.command;

    if let Command::Login {
        manual,
        app_id,
        user_auth_token,
        bind,
        timeout_secs,
        print_token,
        no_browser,
    } = &command
    {
        let pasted_app_id = first_non_empty([
            app_id.clone(),
            cli.app_id.clone(),
            std::env::var("QBZ_QOBUZ_APP_ID").ok(),
            std::env::var("QOBUZ_APP_ID").ok(),
        ]);
        let pasted_user_auth_token = first_non_empty([
            user_auth_token.clone(),
            cli.user_auth_token.clone(),
            std::env::var("QBZ_QOBUZ_USER_AUTH_TOKEN").ok(),
            std::env::var("QOBUZ_USER_AUTH_TOKEN").ok(),
        ]);

        if *manual || pasted_app_id.is_some() || pasted_user_auth_token.is_some()
        {
            qconnect::manual_login(pasted_app_id, pasted_user_auth_token)
                .context("save pasted Qobuz credentials")?;
            return Ok(());
        }

        qconnect::browser_login(
            bind,
            Duration::from_secs(*timeout_secs),
            *print_token,
            *no_browser,
        )
        .await
        .context("Qobuz browser login")?;
        return Ok(());
    }

    if let Command::AudioDevices { .. } = &command
    {
        list_audio_devices()?;
        return Ok(());
    }

    let (enable_renderer, enable_audio, enable_mpris, audio_device, audio_quality) = match &command
    {
        Command::Serve {
            no_audio,
            no_mpris,
            audio_device,
            audio_quality,
            ..
        } => (
            true,
            !*no_audio,
            !*no_audio && !*no_mpris,
            audio_device.clone(),
            audio_quality.to_qobuz_quality(),
        ),
        _ => (false, false, false, None, Quality::Lossless),
    };
    let wait_after_connect = wait_secs_for(&command);

    let is_serve = matches!(command, Command::Serve { .. });
    let token_file = cli.token_file.clone().unwrap_or_else(|| {
        dirs::config_dir()
            .unwrap_or_else(|| std::path::PathBuf::from("."))
            .join("qobuz-soundtouch")
            .join("web-login-token")
    });
    let web_token = web_login::read_token_file(&token_file);
    if web_token.is_some()
    {
        log::warn!("using the Qobuz token saved by the login page ({})", token_file.display());
    }
    // Several accounts share one speaker (STS source) in SoundTouch serve mode only.
    let max_accounts = if is_serve && cli.soundtouch_host.is_some() { cli.max_accounts.clamp(1, 32) } else { 1 };
    let accounts_dir = cli
        .accounts_dir
        .clone()
        .unwrap_or_else(|| token_file.with_extension("accounts"));
    let login_page = match (is_serve, cli.login_port)
    {
        (true, Some(port)) => Some(web_login::LoginConfig {
            port,
            token_file: token_file.clone(),
            accounts_dir: accounts_dir.clone(),
            max_accounts,
            device_name: cli
                .device_name
                .clone()
                .unwrap_or_else(|| "Qobuz Connect".to_string()),
            app_id: first_non_empty([
                cli.app_id.clone(),
                std::env::var("QBZ_QOBUZ_APP_ID").ok(),
                std::env::var("QOBUZ_APP_ID").ok(),
            ]),
        }),
        _ => None,
    };
    if let Some(cfg) = &login_page
    {
        web_login::spawn(cfg.clone());
    }

    let options = ClientOptions {
        endpoint: first_non_empty([
            cli.endpoint,
            std::env::var("QCONNECT_ENDPOINT").ok(),
            std::env::var("QBZ_QCONNECT_WS_ENDPOINT").ok(),
        ]),
        jwt_qws: first_non_empty([
            cli.jwt_qws,
            std::env::var("QCONNECT_JWT_QWS").ok(),
            std::env::var("QBZ_QCONNECT_JWT").ok(),
            std::env::var("QBZ_QCONNECT_JWT_QWS").ok(),
        ]),
        app_id: first_non_empty([
            cli.app_id,
            std::env::var("QBZ_QOBUZ_APP_ID").ok(),
            std::env::var("QOBUZ_APP_ID").ok(),
            qconnect::load_saved_app_id().ok().flatten(),
        ]),
        user_auth_token: first_non_empty([
            web_token,
            cli.user_auth_token,
            std::env::var("QBZ_QOBUZ_USER_AUTH_TOKEN").ok(),
            std::env::var("QOBUZ_USER_AUTH_TOKEN").ok(),
            qconnect::load_saved_user_auth_token().ok().flatten(),
        ]),
        device_name: cli.device_name,
        device_uuid: cli.device_uuid,
        subscribe_channels_hex: cli.subscribe_channels_hex,
        connect_timeout_ms: cli.connect_timeout_ms,
        reconnect_backoff_ms: cli.reconnect_backoff_ms,
        reconnect_backoff_max_ms: cli.reconnect_backoff_max_ms,
        keepalive_interval_ms: cli.keepalive_interval_ms,
        qcloud_proto: cli.qcloud_proto,
        json: cli.json,
        audio_device,
        audio_quality,
        enable_mpris: enable_mpris && cli.soundtouch_host.is_none(),
        soundtouch_host: cli.soundtouch_host,
        device_brand: cli.device_brand,
        device_model: cli.device_model,
        max_volume: cli.max_volume.min(100),
        account_slot: 1,
    };

    // Account 1: login-page token file or the usual token settings; accounts 2..: one token
    // file each in the accounts directory. Each gets its own Qobuz Connect device UUID.
    let mut accounts = Vec::new();
    if options.user_auth_token.is_some()
    {
        accounts.push((1, options.clone()));
    }
    if max_accounts > 1
    {
        let base_uuid = qconnect::resolve_device_uuid(options.device_uuid.as_deref())?;
        if let Some((_, first)) = accounts.first_mut()
        {
            first.device_uuid = Some(base_uuid.clone());
        }
        for slot in 2..=max_accounts
        {
            let path = accounts_dir.join(format!("{slot}.token"));
            if let Some(token) = web_login::read_token_file(&path)
            {
                let mut opts = options.clone();
                if accounts.iter().any(|(_, o): &(usize, ClientOptions)| o.user_auth_token.as_deref() == Some(token.as_str()))
                {
                    // Same account twice (tests): tell the two devices apart in the Qobuz apps.
                    let name = opts.device_name.clone().unwrap_or_else(|| "Qobuz Connect".into());
                    opts.device_name = Some(format!("{name} ({slot})"));
                }
                opts.user_auth_token = Some(token);
                opts.device_uuid = Some(slot_uuid(&base_uuid, slot));
                opts.account_slot = slot;
                accounts.push((slot, opts));
            }
        }
    }

    let mut clients: Vec<Arc<QconnectClient>> = Vec::new();
    let mut last_err = None;
    for (slot, opts) in accounts
    {
        web_login::set_configured(slot);
        match QconnectClient::connect(opts, enable_renderer, enable_audio).await
        {
            Ok(client) => clients.push(Arc::new(client)),
            Err(err) =>
            {
                log::error!("qobuz account {slot}: connect to Qobuz Connect: {err:#}");
                web_login::set_slot_error(slot, &format!("{err:#}"));
                last_err = Some(err);
            }
        }
    }
    if clients.is_empty()
    {
        let err = last_err.unwrap_or_else(|| {
            anyhow::anyhow!("no Qobuz account: set QOBUZ_USER_AUTH_TOKEN or sign in on the login page")
        });
        if login_page.is_some()
        {
            // Keep the login page up for a while (e.g. expired token) before the supervisor
            // restarts us.
            log::error!("no Qobuz account could connect; login page stays up for 2 min");
            sleep(Duration::from_secs(120)).await;
        }
        return Err(err).context("connect to Qobuz Connect");
    }
    let client = Arc::clone(&clients[0]);

    // Wire up EIO signal sender to logger if audio is enabled
    if enable_audio
    {
        if let Some(eio_tx) = client.eio_signal_sender()
        {
            update_logger_with_eio_signal(eio_tx);
            log::info!("EIO error detection enabled for logger");
        }
    }

    match command
    {
        Command::Login { .. } => unreachable!("login is handled before Connect startup"),
        Command::AudioDevices { .. } =>
        {
            unreachable!("audio-devices is handled before Connect startup")
        }
        Command::Serve {
            report_interval_secs,
            ..
        } =>
        {
            for c in &clients
            {
                c.spawn_state_reporter(Duration::from_secs(report_interval_secs.max(1)));
                // Spawn position reporter to sync with Qobuz server every 5 seconds
                c.spawn_position_reporter(5);
            }
            tokio::signal::ctrl_c()
                .await
                .context("wait for Ctrl-C signal")?;
        }
        Command::Status { .. } =>
        {
            sleep(Duration::from_secs(wait_after_connect)).await;
        }
        Command::Queue { .. } =>
        {
            client.ask_queue_state().await?;
            sleep(Duration::from_secs(wait_after_connect)).await;
        }
        Command::Load {
            track_ids,
            start_index,
            shuffle,
            ..
        } =>
        {
            send_load(&client, track_ids, start_index, shuffle).await?;
            sleep(Duration::from_secs(wait_after_connect)).await;
        }
        Command::Add { track_ids, .. } =>
        {
            send_track_ids(&client, QueueCommandType::CtrlSrvrQueueAddTracks, track_ids).await?;
            sleep(Duration::from_secs(wait_after_connect)).await;
        }
        Command::Insert {
            track_ids,
            after_queue_item_id,
            ..
        } =>
        {
            send_insert(&client, track_ids, after_queue_item_id).await?;
            sleep(Duration::from_secs(wait_after_connect)).await;
        }
        Command::Clear { .. } =>
        {
            client
                .send_queue_command(QueueCommandType::CtrlSrvrClearQueue, json!({}))
                .await?;
            sleep(Duration::from_secs(wait_after_connect)).await;
        }
        Command::Play { .. } =>
        {
            send_player_state(&client, 2).await?;
            sleep(Duration::from_secs(wait_after_connect)).await;
        }
        Command::Pause { .. } =>
        {
            send_player_state(&client, 3).await?;
            sleep(Duration::from_secs(wait_after_connect)).await;
        }
        Command::Stop { .. } =>
        {
            send_player_state(&client, 1).await?;
            sleep(Duration::from_secs(wait_after_connect)).await;
        }
        Command::Volume {
            set, delta, mute, ..
        } =>
        {
            send_volume(&client, set, delta, mute).await?;
            sleep(Duration::from_secs(wait_after_connect)).await;
        }
        Command::Shuffle { mode, .. } =>
        {
            client
                .send_queue_command(
                    QueueCommandType::CtrlSrvrSetShuffleMode,
                    json!({
                        "shuffle_mode": matches!(mode, Toggle::On),
                        "shuffle_seed": random_u32(),
                        "autoplay_reset": false,
                        "autoplay_loading": false
                    }),
                )
                .await?;
            sleep(Duration::from_secs(wait_after_connect)).await;
        }
        Command::Repeat { mode, .. } =>
        {
            client
                .send_queue_command(
                    QueueCommandType::CtrlSrvrSetLoopMode,
                    json!({ "loop_mode": repeat_mode_value(mode) }),
                )
                .await?;
            sleep(Duration::from_secs(wait_after_connect)).await;
        }
    }

    for c in &clients
    {
        c.disconnect().await;
    }
    Ok(())
}

/// Stable, distinct Qobuz Connect device UUID for extra account `slot` (2, 3…).
fn slot_uuid(base: &str, slot: usize) -> String
{
    match uuid::Uuid::parse_str(base.trim())
    {
        Ok(u) =>
        {
            let mut bytes = *u.as_bytes();
            bytes[15] ^= slot as u8;
            uuid::Uuid::from_bytes(bytes).hyphenated().to_string()
        }
        Err(_) => format!("{base}-{slot}"),
    }
}

async fn send_load(
    client: &QconnectClient,
    track_ids: Vec<u64>,
    start_index: usize,
    shuffle: bool,
) -> Result<()>
{
    let ids = to_u32_track_ids(&track_ids)?;
    if ids.is_empty()
    {
        bail!("load requires at least one track id");
    }

    let normalized_start = start_index.min(ids.len().saturating_sub(1));
    client
        .send_queue_command(
            QueueCommandType::CtrlSrvrQueueLoadTracks,
            json!({
                "track_ids": ids,
                "queue_position": if shuffle { 0 } else { normalized_start },
                "shuffle_mode": shuffle,
                "shuffle_seed": if shuffle { Some(random_u32()) } else { None },
                "shuffle_pivot_index": normalized_start,
                "context_uuid": Uuid::new_v4().to_string(),
                "autoplay_reset": true,
                "autoplay_loading": false
            }),
        )
        .await?;
    Ok(())
}

async fn send_track_ids(
    client: &QconnectClient,
    command_type: QueueCommandType,
    track_ids: Vec<u64>,
) -> Result<()>
{
    let ids = to_u32_track_ids(&track_ids)?;
    if ids.is_empty()
    {
        bail!("command requires at least one track id");
    }
    client
        .send_queue_command(
            command_type,
            json!({
                "track_ids": ids,
                "context_uuid": Uuid::new_v4().to_string(),
                "autoplay_reset": false,
                "autoplay_loading": false
            }),
        )
        .await?;
    Ok(())
}

async fn send_insert(
    client: &QconnectClient,
    track_ids: Vec<u64>,
    after_queue_item_id: Option<u64>,
) -> Result<()>
{
    let ids = to_u32_track_ids(&track_ids)?;
    if ids.is_empty()
    {
        bail!("insert requires at least one track id");
    }
    client
        .send_queue_command(
            QueueCommandType::CtrlSrvrQueueInsertTracks,
            json!({
                "track_ids": ids,
                "insert_after": after_queue_item_id,
                "context_uuid": Uuid::new_v4().to_string(),
                "autoplay_reset": false,
                "autoplay_loading": false
            }),
        )
        .await?;
    Ok(())
}

async fn send_player_state(client: &QconnectClient, playing_state: i32) -> Result<()>
{
    let renderer = client.renderer_state().await;
    let queue = client.queue_state().await;
    let current_position = renderer
        .current_position_ms
        .and_then(|value| i32::try_from(value).ok());
    let current_queue_item = renderer.current_track.as_ref().map(|item| {
        json!({
            "queue_version": {
                "major": queue.version.major,
                "minor": queue.version.minor
            },
            "id": item.queue_item_id
        })
    });

    client
        .send_queue_command(
            QueueCommandType::CtrlSrvrSetPlayerState,
            json!({
                "playing_state": playing_state,
                "current_position": current_position,
                "current_queue_item": current_queue_item
            }),
        )
        .await?;
    Ok(())
}

async fn send_volume(
    client: &QconnectClient,
    set: Option<i32>,
    delta: Option<i32>,
    mute: Option<bool>,
) -> Result<()>
{
    if set.is_none() && delta.is_none() && mute.is_none()
    {
        bail!("volume requires --set, --delta, or --mute");
    }

    if let Some(value) = mute
    {
        client
            .send_queue_command(QueueCommandType::CtrlSrvrMuteVolume, json!({ "value": value }))
            .await?;
    }

    if set.is_some() || delta.is_some()
    {
        client
            .send_queue_command(
                QueueCommandType::CtrlSrvrSetVolume,
                json!({
                    "volume": set.map(|value| value.clamp(0, 100)),
                    "volume_delta": delta
                }),
            )
            .await?;
    }

    Ok(())
}

fn first_non_empty(values: impl IntoIterator<Item = Option<String>>) -> Option<String>
{
    values
        .into_iter()
        .flatten()
        .map(|value| value.trim().to_string())
        .find(|value| !value.is_empty())
}

#[cfg(feature = "local-audio")]
fn list_audio_devices() -> Result<()>
{
    use rodio::cpal::{
        SampleFormat,
        traits::{DeviceTrait, HostTrait},
    };

    let host = rodio::cpal::default_host();

    // Get default output device
    let default_device = host.default_output_device();

    // List all output devices
    let devices = match host.output_devices()
    {
        Ok(devices) => devices,
        Err(err) =>
        {
            bail!("Failed to list audio devices: {}", err);
        }
    };

    for device in devices
    {
        // Get device name
        let name = device
            .description()
            .map(|n| n.to_string())
            .unwrap_or_else(|_| "Unknown".to_string());

        // Check if this is the default device
        let is_default = default_device
            .as_ref()
            .map(|default| {
                let default_name = default
                    .description()
                    .map(|n| n.to_string())
                    .unwrap_or_else(|_| "".to_string());
                &name == &default_name
            })
            .unwrap_or(false);

        let default_marker = if is_default { " (default)" } else { "" };

        println!("{}{}", name, default_marker);

        // Try to get more info
        if let Ok(config) = device.default_output_config()
        {
            println!("  Sample format: {:?}", SampleFormat::from(config.sample_format()));
            println!("  Sample rate: {:?}", config.sample_rate());
            println!("  Channels: {:?}", config.channels());
        }
    }

    Ok(())
}

fn install_rustls_crypto_provider()
{
    let _ = rustls::crypto::ring::default_provider().install_default();
}

fn wait_secs_for(command: &Command) -> u64
{
    match command
    {
        Command::Login { .. } => 0,
        Command::AudioDevices { .. } => 0,
        Command::Serve { .. } => 0,
        Command::Status { wait_secs }
        | Command::Queue { wait_secs }
        | Command::Load { wait_secs, .. }
        | Command::Add { wait_secs, .. }
        | Command::Insert { wait_secs, .. }
        | Command::Clear { wait_secs }
        | Command::Play { wait_secs }
        | Command::Pause { wait_secs }
        | Command::Stop { wait_secs }
        | Command::Volume { wait_secs, .. }
        | Command::Shuffle { wait_secs, .. }
        | Command::Repeat { wait_secs, .. } => *wait_secs,
    }
}

fn to_u32_track_ids(track_ids: &[u64]) -> Result<Vec<u32>>
{
    track_ids
        .iter()
        .map(|id| u32::try_from(*id).with_context(|| format!("track id {id} exceeds u32 range")))
        .collect()
}

fn repeat_mode_value(mode: RepeatMode) -> i32
{
    match mode
    {
        RepeatMode::Off => 1,
        RepeatMode::One => 2,
        RepeatMode::All => 3,
    }
}

fn random_u32() -> u32
{
    let bytes = *Uuid::new_v4().as_bytes();
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

#[cfg(test)]
mod tests
{
    use super::*;

    #[test]
    fn installs_rustls_provider_for_reqwest()
    {
        install_rustls_crypto_provider();

        reqwest::Client::builder()
            .build()
            .expect("build reqwest client");
    }
}

#[cfg(not(feature = "local-audio"))]
fn list_audio_devices() -> Result<()>
{
    anyhow::bail!("this build has no local audio output (rebuild with --features local-audio)")
}
