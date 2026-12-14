//! Client for the Bose SoundTouch "STS" source protocol (BoseApp's source SDK).
//!
//! Wire format (reverse-engineered, see analysis/ in the project):
//! every message is a 4-byte big-endian length followed by a protobuf
//! `IPCMessageEnvelopeBase { msg_type, msg_module_id, msg_id, msg_contents, sequence, msg_typename }`.
//!
//! A source opens a "main" connection to BoseApp on port 30030, exchanges
//! PROTOCOL_VERSION, registers its source name, creates a proxy account and then
//! opens a second connection to the per-account port returned by BoseApp. All
//! playback traffic (SELECT, AUDIO_SET_URL, NOW_PLAYING…) goes over that account
//! connection.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use prost::Message;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::{Mutex, broadcast, oneshot};

pub mod pb
{
    //! Hand-written prost structs mirroring the protos extracted from the Bose binaries.
    //! Enum fields are kept as plain i32 (wire compatible).

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Envelope
    {
        #[prost(int32, required, tag = "1")]
        pub msg_type: i32,
        #[prost(int32, required, tag = "2")]
        pub msg_module_id: i32,
        #[prost(int32, required, tag = "3")]
        pub msg_id: i32,
        #[prost(bytes = "vec", required, tag = "6")]
        pub msg_contents: Vec<u8>,
        #[prost(uint32, optional, tag = "7")]
        pub sequence: Option<u32>,
        #[prost(string, optional, tag = "8")]
        pub msg_typename: Option<String>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Void {}

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct ProtocolVersionResponse
    {
        #[prost(uint32, optional, tag = "1")]
        pub major: Option<u32>,
        #[prost(uint32, optional, tag = "2")]
        pub minor: Option<u32>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct RegisterServiceRequest
    {
        #[prost(string, optional, tag = "1")]
        pub source: Option<String>,
        #[prost(bool, optional, tag = "2")]
        pub multi_room_allowed: Option<bool>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct CreateAccountProxyRequest
    {
        #[prost(string, optional, tag = "1")]
        pub user: Option<String>,
        #[prost(bool, optional, tag = "2")]
        pub can_persist_as_current_source: Option<bool>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct CreateAccountProxyResponse
    {
        #[prost(uint32, optional, tag = "1")]
        pub port: Option<u32>,
        #[prost(string, optional, tag = "2")]
        pub user: Option<String>,
    }

    /// STS.Status: 0 = UNAVAILABLE, 1 = READY
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Status
    {
        #[prost(int32, required, tag = "1")]
        pub status: i32,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct SourceSelect
    {
        #[prost(bool, optional, tag = "1")]
        pub resume: Option<bool>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct SourceDeselect
    {
        #[prost(bool, optional, tag = "1")]
        pub error: Option<bool>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct AudioSetUrl
    {
        #[prost(string, optional, tag = "1")]
        pub url: Option<String>,
        #[prost(string, optional, tag = "2")]
        pub track_offset: Option<String>,
        #[prost(uint32, required, tag = "3")]
        pub url_id: u32,
        #[prost(bool, optional, tag = "4")]
        pub resume_stream: Option<bool>,
        #[prost(uint64, optional, tag = "10")]
        pub seek_time_ms: Option<u64>,
        #[prost(uint32, optional, tag = "11")]
        pub start_offset_ms: Option<u32>,
        #[prost(uint32, optional, tag = "12")]
        pub connection_timeout: Option<u32>,
        #[prost(uint32, optional, tag = "13")]
        pub buffering_timeout: Option<u32>,
    }

    /// state: 0 UNKNOWN 1 WAITING 2 STOPPED 3 BUFFERING 4 PLAYING 5 PAUSED 6 CONNECTING
    /// error: 0 NONE 1 UNKNOWN 2 BAD_URL 3 DECODER 4 TIMEOUT 5 BAD_MEDIA_PLAYLIST
    /// reason: 0 NOTAPPLICABLE 1 INTERRUPTED 2 ENDOFTRACK
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct AudioStatus
    {
        #[prost(uint32, optional, tag = "1")]
        pub urlid: Option<u32>,
        #[prost(int32, optional, tag = "2")]
        pub error: Option<i32>,
        #[prost(int32, optional, tag = "3")]
        pub state: Option<i32>,
        #[prost(int32, optional, tag = "4")]
        pub reason: Option<i32>,
        #[prost(bool, optional, tag = "5")]
        pub is_end_of_track: Option<bool>,
        #[prost(uint32, optional, tag = "6")]
        pub time_into_track: Option<u32>,
        #[prost(uint32, optional, tag = "7")]
        pub bytes_into_track: Option<u32>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct ContentItem
    {
        #[prost(string, optional, tag = "1")]
        pub r#type: Option<String>,
        #[prost(string, optional, tag = "2")]
        pub location: Option<String>,
        #[prost(string, optional, tag = "3")]
        pub name: Option<String>,
        #[prost(bool, optional, tag = "4")]
        pub is_presetable: Option<bool>,
        #[prost(string, optional, tag = "5")]
        pub container_art: Option<String>,
    }

    /// play_status: 0 PLAY 1 PAUSE 2 STOP 3 BUFFERING 4 INVALID; stream_type 0 TRACK_ONDEMAND
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct NowPlaying
    {
        #[prost(message, optional, tag = "1")]
        pub content_item: Option<ContentItem>,
        #[prost(string, optional, tag = "2")]
        pub track_name: Option<String>,
        #[prost(string, optional, tag = "3")]
        pub artist_name: Option<String>,
        #[prost(string, optional, tag = "4")]
        pub album_name: Option<String>,
        #[prost(string, optional, tag = "6")]
        pub art_url: Option<String>,
        #[prost(uint64, optional, tag = "7")]
        pub timetotal: Option<u64>,
        #[prost(uint64, optional, tag = "8")]
        pub time_offset: Option<u64>,
        #[prost(bool, optional, tag = "10")]
        pub skip_enabled: Option<bool>,
        #[prost(int32, optional, tag = "12")]
        pub play_status: Option<i32>,
        #[prost(int32, optional, tag = "15")]
        pub stream_type: Option<i32>,
        #[prost(bool, optional, tag = "16")]
        pub skip_previous_enabled: Option<bool>,
        #[prost(string, optional, tag = "27")]
        pub track_id: Option<String>,
        #[prost(bool, optional, tag = "30")]
        pub skip_previous_supported: Option<bool>,
        #[prost(bool, optional, tag = "31")]
        pub seek_supported: Option<bool>,
        #[prost(bool, optional, tag = "33")]
        pub resume_supported: Option<bool>,
        #[prost(string, optional, tag = "34")]
        pub source_display_name: Option<String>,
        #[prost(bool, optional, tag = "35")]
        pub can_pause: Option<bool>,
        #[prost(bool, optional, tag = "36")]
        pub can_stop: Option<bool>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct NowPlayingWrapper
    {
        #[prost(message, optional, tag = "1")]
        pub now_playing: Option<NowPlaying>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Volume
    {
        #[prost(uint32, optional, tag = "1")]
        pub volume: Option<u32>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Mute
    {
        #[prost(bool, optional, tag = "1")]
        pub mute_enabled: Option<bool>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct SeekToTime
    {
        #[prost(uint32, required, tag = "1")]
        pub start_second: u32,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct OledUi
    {
        #[prost(string, optional, tag = "1")]
        pub oled_icon_url: Option<String>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct ControllerUi
    {
        #[prost(uint32, optional, tag = "1")]
        pub capabilities: Option<u32>,
        #[prost(string, optional, tag = "2")]
        pub ctlr_icon_url: Option<String>,
    }

    /// Every on-demand source (Spotify, Deezer, UPnP…) answers with
    /// controllerUI.capabilities = 192; radios leave it out.
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct FlexUiResponse
    {
        #[prost(message, optional, tag = "2")]
        pub oled_ui: Option<OledUi>,
        #[prost(message, optional, tag = "3")]
        pub controller_ui: Option<ControllerUi>,
    }
}

pub const MSG_EVENT: i32 = 1;
pub const MSG_REQUEST: i32 = 2;
pub const MSG_RESPONSE: i32 = 3;

pub mod id
{
    pub const PLAY: i32 = 2;
    pub const PAUSE: i32 = 3;
    pub const STOP: i32 = 4;
    pub const PLAYTOGGLE: i32 = 5;
    pub const SKIP_NEXT: i32 = 15;
    pub const SKIP_PREVIOUS: i32 = 16;
    pub const AUDIO_STATUS: i32 = 17;
    pub const VOLUME_STATUS: i32 = 18;
    pub const NETWORK_STATUS: i32 = 19;
    pub const MUTE_STATUS: i32 = 20;
    pub const SKIP_PREVIOUS_FORCE: i32 = 26;
    pub const POWER_OFF: i32 = 27;
    pub const SEEK_TO_TIME: i32 = 28;
    pub const NOW_PLAYING_CHANGE: i32 = 65;
    pub const SELECT: i32 = 67;
    pub const DESELECT: i32 = 68;
    pub const AUDIO_SET_URL: i32 = 69;
    pub const AUDIO_PLAY: i32 = 70;
    pub const AUDIO_PAUSE: i32 = 71;
    pub const AUDIO_STOP: i32 = 72;
    pub const VOLUME_CONTROL: i32 = 73;
    pub const MUTE_CONTROL: i32 = 75;
    pub const STATUS: i32 = 76;
    pub const ENABLE_VOLUME_STATUS: i32 = 79;
    pub const NOW_PLAYING: i32 = 129;
    pub const ACTIVATE: i32 = 133;
    pub const DEACTIVATE: i32 = 134;
    pub const CREATE_ACCOUNT_PROXY: i32 = 192;
    pub const PROTOCOL_VERSION: i32 = 193;
    pub const REGISTER_SERVICE: i32 = 194;
    pub const FLEX_UI: i32 = 196;
}

/// Commands coming from the speaker itself (buttons, Bose app, IR remote).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpeakerCommand
{
    Play,
    Pause,
    Toggle,
    Stop,
    Next,
    Previous,
    SeekTo(u32),
    PowerOff,
}

#[derive(Debug, Clone)]
pub enum StsEvent
{
    /// Both connections are up and the source is registered.
    Ready,
    /// The link to BoseApp was lost (will reconnect).
    Lost,
    /// BoseApp activated our source (answer to SELECT, or user picked QOBUZ).
    Activated,
    /// BoseApp deactivated our source (another source took over).
    Deactivated,
    AudioStatus(pb::AudioStatus),
    Volume(u32),
    Mute(bool),
    Command(SpeakerCommand),
}

type Pending = Arc<Mutex<HashMap<(i32, u32), oneshot::Sender<pb::Envelope>>>>;

struct Conn
{
    name: &'static str,
    writer: Mutex<OwnedWriteHalf>,
    seq: AtomicU32,
    pending: Pending,
}

impl Conn
{
    fn new(name: &'static str, writer: OwnedWriteHalf) -> Self
    {
        Self {
            name,
            writer: Mutex::new(writer),
            seq: AtomicU32::new(0),
            pending: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    async fn send_raw(
        &self,
        msg_type: i32,
        msg_id: i32,
        contents: Vec<u8>,
        typename: &str,
        seq: Option<u32>,
    ) -> Result<u32>
    {
        let seq = seq.unwrap_or_else(|| self.seq.fetch_add(1, Ordering::SeqCst) + 1);
        let env = pb::Envelope {
            msg_type,
            msg_module_id: 0,
            msg_id,
            msg_contents: contents,
            sequence: Some(seq),
            msg_typename: Some(typename.to_string()),
        };
        let raw = env.encode_to_vec();
        let mut frame = Vec::with_capacity(raw.len() + 4);
        frame.extend_from_slice(&(raw.len() as u32).to_be_bytes());
        frame.extend_from_slice(&raw);
        self.writer
            .lock()
            .await
            .write_all(&frame)
            .await
            .with_context(|| format!("sts {} write", self.name))?;
        log::debug!("sts {} >> type={} id={} seq={} {}", self.name, msg_type, msg_id, seq, typename);
        Ok(seq)
    }

    async fn request<M: Message>(
        &self,
        msg_id: i32,
        msg: &M,
        typename: &str,
        timeout: Duration,
    ) -> Result<pb::Envelope>
    {
        let seq = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert((msg_id, seq), tx);
        self.send_raw(MSG_REQUEST, msg_id, msg.encode_to_vec(), typename, Some(seq))
            .await?;
        match tokio::time::timeout(timeout, rx).await
        {
            Ok(Ok(env)) => Ok(env),
            Ok(Err(_)) => bail!("sts {}: connection closed while waiting for {}", self.name, typename),
            Err(_) =>
            {
                self.pending.lock().await.remove(&(msg_id, seq));
                bail!("sts {}: timeout waiting for {} response", self.name, typename)
            }
        }
    }
}

async fn read_frame(reader: &mut OwnedReadHalf) -> Result<pb::Envelope>
{
    let mut len = [0u8; 4];
    reader.read_exact(&mut len).await?;
    let len = u32::from_be_bytes(len) as usize;
    if len > 4 * 1024 * 1024
    {
        bail!("sts frame too large: {len}");
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf).await?;
    Ok(pb::Envelope::decode(buf.as_slice())?)
}

/// Long-lived link to BoseApp, reconnecting automatically.
pub struct StsLink
{
    host: String,
    source: String,
    account: String,
    account_conn: Mutex<Option<Arc<Conn>>>,
    events: broadcast::Sender<StsEvent>,
    now_playing: std::sync::Mutex<pb::NowPlaying>,
}

impl StsLink
{
    pub fn new(host: &str, source: &str, account: &str) -> Arc<Self>
    {
        let (events, _) = broadcast::channel(256);
        Arc::new(Self {
            host: host.to_string(),
            source: source.to_string(),
            account: account.to_string(),
            account_conn: Mutex::new(None),
            events,
            now_playing: std::sync::Mutex::new(pb::NowPlaying::default()),
        })
    }

    pub fn host(&self) -> &str
    {
        &self.host
    }

    pub fn source(&self) -> &str
    {
        &self.source
    }

    pub fn subscribe(&self) -> broadcast::Receiver<StsEvent>
    {
        self.events.subscribe()
    }

    /// Start the connect/reconnect supervisor.
    pub fn spawn(self: &Arc<Self>)
    {
        let link = Arc::clone(self);
        tokio::spawn(async move {
            let mut delay = Duration::from_secs(2);
            loop
            {
                match link.session().await
                {
                    Ok(()) => log::warn!("sts: session ended"),
                    Err(err) => log::warn!("sts: session error: {err:#}"),
                }
                *link.account_conn.lock().await = None;
                let _ = link.events.send(StsEvent::Lost);
                tokio::time::sleep(delay).await;
                delay = (delay * 2).min(Duration::from_secs(30));
            }
        });
    }

    async fn session(self: &Arc<Self>) -> Result<()>
    {
        let stream = TcpStream::connect((self.host.as_str(), 30030))
            .await
            .with_context(|| format!("connect {}:30030", self.host))?;
        stream.set_nodelay(true).ok();
        let (rd, wr) = stream.into_split();
        let main = Arc::new(Conn::new("main", wr));
        let main_task = tokio::spawn(Self::reader(Arc::clone(self), Arc::clone(&main), rd));

        let t = Duration::from_secs(5);
        main.request(id::PROTOCOL_VERSION, &pb::Void {}, "Void", t).await?;
        main.request(
            id::REGISTER_SERVICE,
            &pb::RegisterServiceRequest {
                source: Some(self.source.clone()),
                multi_room_allowed: Some(true),
            },
            "RegisterServiceRequest",
            t,
        )
        .await?;
        let rsp = main
            .request(
                id::CREATE_ACCOUNT_PROXY,
                &pb::CreateAccountProxyRequest {
                    user: Some(self.account.clone()),
                    can_persist_as_current_source: Some(false),
                },
                "CreateAccountProxyRequest",
                t,
            )
            .await?;
        let port = pb::CreateAccountProxyResponse::decode(rsp.msg_contents.as_slice())?
            .port
            .ok_or_else(|| anyhow!("CreateAccountProxyResponse without port"))?;

        let stream = TcpStream::connect((self.host.as_str(), port as u16))
            .await
            .with_context(|| format!("connect account port {port}"))?;
        stream.set_nodelay(true).ok();
        let (rd, wr) = stream.into_split();
        let acct = Arc::new(Conn::new("acct", wr));
        let acct_task = tokio::spawn(Self::reader(Arc::clone(self), Arc::clone(&acct), rd));
        acct.send_raw(MSG_EVENT, id::STATUS, pb::Status { status: 1 }.encode_to_vec(), "Status", None)
            .await?;
        acct.send_raw(MSG_EVENT, id::ENABLE_VOLUME_STATUS, Vec::new(), "Void", None)
            .await?;
        *self.account_conn.lock().await = Some(Arc::clone(&acct));
        log::info!("sts: source {} registered on {} (account port {port})", self.source, self.host);
        let _ = self.events.send(StsEvent::Ready);

        tokio::select! {
            r = main_task => log::warn!("sts: main connection ended: {:?}", r),
            r = acct_task => log::warn!("sts: account connection ended: {:?}", r),
        }
        Ok(())
    }

    async fn reader(self: Arc<Self>, conn: Arc<Conn>, mut rd: OwnedReadHalf)
    {
        loop
        {
            let env = match read_frame(&mut rd).await
            {
                Ok(env) => env,
                Err(err) =>
                {
                    log::warn!("sts {}: read ended: {err}", conn.name);
                    conn.pending.lock().await.clear();
                    return;
                }
            };
            let seq = env.sequence.unwrap_or(0);
            log::debug!(
                "sts {} << type={} id={} seq={} {}",
                conn.name,
                env.msg_type,
                env.msg_id,
                seq,
                env.msg_typename.as_deref().unwrap_or("")
            );
            if env.msg_type == MSG_RESPONSE
            {
                if let Some(tx) = conn.pending.lock().await.remove(&(env.msg_id, seq))
                {
                    let _ = tx.send(env);
                }
                continue;
            }
            if let Err(err) = self.handle(&conn, env).await
            {
                log::warn!("sts {}: handling failed: {err:#}", conn.name);
            }
        }
    }

    async fn handle(&self, conn: &Conn, env: pb::Envelope) -> Result<()>
    {
        let seq = env.sequence;
        let body = env.msg_contents.as_slice();
        let is_req = env.msg_type == MSG_REQUEST;
        match env.msg_id
        {
            id::PROTOCOL_VERSION if is_req =>
            {
                let rsp = pb::ProtocolVersionResponse { major: Some(4), minor: Some(1) };
                conn.send_raw(MSG_RESPONSE, id::PROTOCOL_VERSION, rsp.encode_to_vec(), "ProtocolVersionResponse", seq)
                    .await?;
            }
            id::FLEX_UI if is_req =>
            {
                let rsp = pb::FlexUiResponse {
                    oled_ui: Some(pb::OledUi {
                        oled_icon_url: Some(
                            std::env::var("SOUNDTOUCH_ICON_URL")
                                .unwrap_or_else(|_| "file:///mnt/nv/qobuz/qobuz-oled.png".into()),
                        ),
                    }),
                    controller_ui: Some(pb::ControllerUi { capabilities: Some(192), ctlr_icon_url: None }),
                };
                conn.send_raw(MSG_RESPONSE, id::FLEX_UI, rsp.encode_to_vec(), "FlexUIResponse", seq)
                    .await?;
            }
            id::NOW_PLAYING if is_req =>
            {
                let np = self.now_playing.lock().unwrap().clone();
                let rsp = pb::NowPlayingWrapper { now_playing: Some(np) };
                conn.send_raw(MSG_RESPONSE, id::NOW_PLAYING, rsp.encode_to_vec(), "NowPlayingResponse", seq)
                    .await?;
            }
            id::ACTIVATE if is_req =>
            {
                conn.send_raw(MSG_RESPONSE, id::ACTIVATE, Vec::new(), "Void", seq).await?;
                let _ = self.events.send(StsEvent::Activated);
            }
            id::DEACTIVATE if is_req =>
            {
                conn.send_raw(MSG_RESPONSE, id::DEACTIVATE, Vec::new(), "Void", seq).await?;
                let _ = self.events.send(StsEvent::Deactivated);
            }
            id::AUDIO_STATUS =>
            {
                let _ = self
                    .events
                    .send(StsEvent::AudioStatus(pb::AudioStatus::decode(body)?));
            }
            id::VOLUME_STATUS =>
            {
                if let Some(v) = pb::Volume::decode(body)?.volume
                {
                    let _ = self.events.send(StsEvent::Volume(v));
                }
            }
            id::MUTE_STATUS =>
            {
                let _ = self
                    .events
                    .send(StsEvent::Mute(pb::Mute::decode(body)?.mute_enabled.unwrap_or(false)));
            }
            id::NETWORK_STATUS => {}
            other =>
            {
                let cmd = match other
                {
                    id::PLAY => Some(SpeakerCommand::Play),
                    id::PAUSE => Some(SpeakerCommand::Pause),
                    id::STOP => Some(SpeakerCommand::Stop),
                    id::PLAYTOGGLE => Some(SpeakerCommand::Toggle),
                    id::SKIP_NEXT => Some(SpeakerCommand::Next),
                    id::SKIP_PREVIOUS | id::SKIP_PREVIOUS_FORCE => Some(SpeakerCommand::Previous),
                    id::POWER_OFF => Some(SpeakerCommand::PowerOff),
                    id::SEEK_TO_TIME => Some(SpeakerCommand::SeekTo(pb::SeekToTime::decode(body)?.start_second)),
                    _ => None,
                };
                if is_req
                {
                    // Never leave BoseApp waiting: acknowledge with an empty response.
                    conn.send_raw(MSG_RESPONSE, other, Vec::new(), "Void", seq).await?;
                }
                match cmd
                {
                    Some(cmd) =>
                    {
                        log::info!("sts: speaker command {cmd:?}");
                        let _ = self.events.send(StsEvent::Command(cmd));
                    }
                    None => log::info!(
                        "sts {}: unhandled {} id={} {}",
                        conn.name,
                        if is_req { "request" } else { "event" },
                        other,
                        env.msg_typename.as_deref().unwrap_or("")
                    ),
                }
            }
        }
        Ok(())
    }

    async fn acct(&self) -> Result<Arc<Conn>>
    {
        self.account_conn
            .lock()
            .await
            .clone()
            .ok_or_else(|| anyhow!("sts: not connected to the speaker"))
    }

    pub async fn is_ready(&self) -> bool
    {
        self.account_conn.lock().await.is_some()
    }

    pub async fn event<M: Message>(&self, msg_id: i32, msg: &M, typename: &str) -> Result<()>
    {
        self.acct()
            .await?
            .send_raw(MSG_EVENT, msg_id, msg.encode_to_vec(), typename, None)
            .await?;
        Ok(())
    }

    pub async fn void_event(&self, msg_id: i32) -> Result<()>
    {
        self.event(msg_id, &pb::Void {}, "Void").await
    }

    pub async fn request<M: Message>(&self, msg_id: i32, msg: &M, typename: &str) -> Result<pb::Envelope>
    {
        self.acct()
            .await?
            .request(msg_id, msg, typename, Duration::from_secs(3))
            .await
    }

    /// Ask BoseApp to switch the speaker to our source and wait for ACTIVATE.
    pub async fn select(&self) -> Result<()>
    {
        let mut rx = self.subscribe();
        self.event(id::SELECT, &pb::SourceSelect { resume: Some(false) }, "SourceSelect")
            .await?;
        let wait = async {
            loop
            {
                match rx.recv().await
                {
                    Ok(StsEvent::Activated) => return Ok(()),
                    Ok(StsEvent::Lost) => bail!("sts link lost while selecting"),
                    Ok(_) => continue,
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(e) => bail!("sts events closed: {e}"),
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(10), wait)
            .await
            .map_err(|_| anyhow!("speaker did not activate the source within 10 s"))?
    }

    pub async fn deselect(&self) -> Result<()>
    {
        self.event(id::DESELECT, &pb::SourceDeselect { error: Some(false) }, "SourceDeselect")
            .await
    }

    /// Store the now-playing info (served on BoseApp polls) and push it.
    pub async fn set_now_playing(&self, np: pb::NowPlaying, push: bool) -> Result<()>
    {
        *self.now_playing.lock().unwrap() = np.clone();
        if push
        {
            self.event(
                id::NOW_PLAYING_CHANGE,
                &pb::NowPlayingWrapper { now_playing: Some(np) },
                "NowPlayingChange",
            )
            .await?;
        }
        Ok(())
    }

    pub fn now_playing(&self) -> pb::NowPlaying
    {
        self.now_playing.lock().unwrap().clone()
    }

    pub fn update_now_playing(&self, f: impl FnOnce(&mut pb::NowPlaying))
    {
        f(&mut self.now_playing.lock().unwrap());
    }
}
