//! Playback backend that drives a Bose SoundTouch through its STS source protocol.
//!
//! The speaker downloads the FLAC itself: we only hand it a signed Qobuz URL
//! (`track/getFileUrl`, CD quality) through AUDIO_SET_URL and follow its
//! AUDIO_STATUS events to report position / end of track back to Qobuz Connect.

use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, Result, anyhow};
use async_trait::async_trait;
use serde_json::json;
use tokio::sync::{Mutex, mpsc};

use crate::app_types::{PLAYING_STATE_PAUSED, PLAYING_STATE_PLAYING, PLAYING_STATE_STOPPED};
use crate::models::Quality;
use crate::qconnect::{
    ClientOptions, MprisCommand, PlaybackBackend, PlaybackSnapshot, PlaybackState, Printer,
};
use crate::qobuz::QobuzClient;
use crate::sts::{SpeakerCommand, StsEvent, StsLink, id, pb};
use crate::transport::QueueItem;

/// Defaults; override with SOUNDTOUCH_SOURCE_NAME / SOUNDTOUCH_ACCOUNT_NAME (e.g. one
/// instance per family member's Qobuz account on the same speaker).
const SOURCE_NAME: &str = "QOBUZ";
const ACCOUNT_NAME: &str = "QobuzConnect";

fn env_or(name: &str, default: &str) -> String
{
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| default.to_string())
}

// AudioStatus.state
const AS_STOPPED: i32 = 2;
const AS_BUFFERING: i32 = 3;
const AS_PLAYING: i32 = 4;
const AS_PAUSED: i32 = 5;
const AS_CONNECTING: i32 = 6;
// AudioStatus.reason
const REASON_ENDOFTRACK: i32 = 2;
// NowPlaying.play_status
const NP_PLAY: i32 = 0;
const NP_PAUSE: i32 = 1;
const NP_STOP: i32 = 2;
const NP_BUFFERING: i32 = 3;

#[derive(Default)]
struct TrackMeta
{
    title: String,
    artist: String,
    album: String,
    art: Option<String>,
    duration_s: u64,
}

struct St
{
    active: bool,
    url_id: u32,
    current: Option<QueueItem>,
    meta: Option<Arc<TrackMeta>>,
    playing_state: i32,
    position_ms: u64,
    position_at: Instant,
    /// APServer is actually rendering audio for the current url_id
    rendering: bool,
    finished: bool,
    stream_error: bool,
    loading: bool,
    cloud_volume: Option<u32>,
    muted: bool,
}

impl Default for St
{
    fn default() -> Self
    {
        Self {
            active: false,
            url_id: 0,
            current: None,
            meta: None,
            playing_state: PLAYING_STATE_STOPPED,
            position_ms: 0,
            position_at: Instant::now(),
            rendering: false,
            finished: false,
            stream_error: false,
            loading: false,
            cloud_volume: None,
            muted: false,
        }
    }
}

impl St
{
    fn position_now(&self) -> u64
    {
        if self.playing_state == PLAYING_STATE_PLAYING && self.rendering
        {
            self.position_ms + self.position_at.elapsed().as_millis() as u64
        }
        else
        {
            self.position_ms
        }
    }

    fn set_position(&mut self, ms: u64)
    {
        self.position_ms = ms;
        self.position_at = Instant::now();
    }
}

pub(crate) struct StsPlayback
{
    link: Arc<StsLink>,
    client: QobuzClient,
    printer: Printer,
    local: mpsc::UnboundedSender<MprisCommand>,
    st: Mutex<St>,
    /// Serialises track loads (getFileUrl + AUDIO_SET_URL).
    load_lock: Mutex<()>,
    max_volume: u32,
}

impl StsPlayback
{
    pub(crate) async fn new(
        options: &ClientOptions,
        host: &str,
        printer: Printer,
        local: mpsc::UnboundedSender<MprisCommand>,
    ) -> Result<Arc<Self>>
    {
        let token = options
            .user_auth_token
            .as_deref()
            .ok_or_else(|| anyhow!("SoundTouch mode requires QOBUZ_USER_AUTH_TOKEN"))?;
        let client = QobuzClient::new().context("create Qobuz API client")?;
        client.init().await.context("extract Qobuz web credentials")?;
        let session = client
            .login_with_token(token)
            .await
            .context("restore Qobuz session")?;
        crate::web_login::set_account(&session);

        // Announce the speaker's real volume when joining, never the default 100.
        match read_speaker_volume(host).await
        {
            Ok(v) => crate::qconnect::set_initial_volume(v.min(options.max_volume) as i32),
            Err(err) =>
            {
                log::warn!("cannot read speaker volume: {err:#}");
                crate::qconnect::set_initial_volume(options.max_volume.min(20) as i32);
            }
        }
        let source = env_or("SOUNDTOUCH_SOURCE_NAME", SOURCE_NAME);
        let account = env_or("SOUNDTOUCH_ACCOUNT_NAME", ACCOUNT_NAME);
        let link = StsLink::new(host, &source, &account);
        let this = Arc::new(Self {
            link: Arc::clone(&link),
            client,
            printer,
            local,
            st: Mutex::new(St::default()),
            load_lock: Mutex::new(()),
            max_volume: options.max_volume.min(100),
        });
        let rx = link.subscribe();
        link.spawn();
        tokio::spawn(Arc::clone(&this).event_loop(rx));
        tokio::spawn(Arc::clone(&this).volume_watch(host.to_string()));
        this.printer
            .event("soundtouch_ready", json!({ "host": host, "source": source }));
        Ok(this)
    }

    async fn event_loop(self: Arc<Self>, mut rx: tokio::sync::broadcast::Receiver<StsEvent>)
    {
        loop
        {
            let ev = match rx.recv().await
            {
                Ok(ev) => ev,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) =>
                {
                    log::warn!("sts events lagged by {n}");
                    continue;
                }
                Err(_) => return,
            };
            match ev
            {
                StsEvent::Ready => self.printer.event("soundtouch_link", json!({ "state": "ready" })),
                StsEvent::Lost =>
                {
                    let mut st = self.st.lock().await;
                    st.active = false;
                    st.rendering = false;
                    drop(st);
                    self.printer.event("soundtouch_link", json!({ "state": "lost" }));
                }
                StsEvent::Activated =>
                {
                    self.st.lock().await.active = true;
                    self.printer.event("soundtouch_source", json!({ "active": true }));
                    // The speaker may wake up at its own default volume: enforce the cap.
                    self.enforce_cap_from_api().await;
                }
                StsEvent::Deactivated =>
                {
                    let mut st = self.st.lock().await;
                    let was_playing = st.active && st.playing_state == PLAYING_STATE_PLAYING;
                    st.active = false;
                    st.rendering = false;
                    if st.playing_state == PLAYING_STATE_PLAYING
                    {
                        let pos = st.position_now();
                        st.set_position(pos);
                        st.playing_state = PLAYING_STATE_PAUSED;
                    }
                    drop(st);
                    self.printer.event("soundtouch_source", json!({ "active": false }));
                    if was_playing
                    {
                        // Another source took the speaker: tell the controllers we paused.
                        let _ = self.local.send(MprisCommand::Pause);
                    }
                }
                StsEvent::AudioStatus(status) => self.on_audio_status(status).await,
                StsEvent::Volume(volume) if volume > self.max_volume =>
                {
                    log::warn!("speaker volume {volume} above cap {}, lowering", self.max_volume);
                    self.apply_volume(self.max_volume).await;
                }
                StsEvent::Volume(volume) =>
                {
                    let cloud = self.st.lock().await.cloud_volume;
                    if cloud != Some(volume)
                    {
                        self.st.lock().await.cloud_volume = Some(volume);
                        let _ = self.local.send(MprisCommand::ReportVolume(volume));
                    }
                }
                StsEvent::Mute(_) => {}
                StsEvent::Command(cmd) => self.on_speaker_command(cmd).await,
            }
        }
    }

    /// BoseApp does not send VOLUME_STATUS to proxy sources: poll the web API to
    /// report volume changes made on the speaker (buttons, remote, Bose app).
    async fn volume_watch(self: Arc<Self>, host: String)
    {
        let mut last: Option<u32> = None;
        loop
        {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            let Ok(volume) = read_speaker_volume(&host).await
            else
            {
                continue;
            };
            if last == Some(volume)
            {
                continue;
            }
            last = Some(volume);
            let (active, cloud) = {
                let st = self.st.lock().await;
                (st.active, st.cloud_volume)
            };
            if !active
            {
                continue;
            }
            if volume > self.max_volume
            {
                log::warn!("speaker volume {volume} above cap {}, lowering", self.max_volume);
                self.apply_volume(self.max_volume).await;
                continue;
            }
            if cloud != Some(volume)
            {
                self.st.lock().await.cloud_volume = Some(volume);
                self.printer.event("speaker_volume", json!({ "volume": volume }));
                let _ = self.local.send(MprisCommand::ReportVolume(volume));
            }
        }
    }

    async fn on_audio_status(&self, s: pb::AudioStatus)
    {
        let mut st = self.st.lock().await;
        if s.urlid != Some(st.url_id)
        {
            return; // status of a URL we already replaced
        }
        let state = s.state.unwrap_or(0);
        let error = s.error.unwrap_or(0);
        let pos_ms = u64::from(s.time_into_track.unwrap_or(0)) * 1000;
        let mut np_status = None;
        if error != 0
        {
            log::warn!("speaker audio error {error} on url {}", st.url_id);
            st.stream_error = true;
            st.rendering = false;
            self.printer
                .event("audio_error", json!({ "speaker_error": error, "url_id": st.url_id }));
        }
        match state
        {
            AS_PLAYING =>
            {
                if !st.rendering || pos_ms.abs_diff(st.position_now()) > 1500
                {
                    st.set_position(pos_ms);
                }
                if !st.rendering
                {
                    np_status = Some(NP_PLAY);
                    self.printer
                        .event("audio_started", json!({ "url_id": st.url_id, "position_ms": pos_ms }));
                }
                st.rendering = true;
                st.stream_error = false;
            }
            AS_PAUSED =>
            {
                st.rendering = false;
                st.set_position(pos_ms);
            }
            AS_BUFFERING | AS_CONNECTING =>
            {
                if st.rendering
                {
                    st.set_position(pos_ms);
                }
                st.rendering = false;
            }
            AS_STOPPED =>
            {
                st.rendering = false;
                if s.reason == Some(REASON_ENDOFTRACK) && error == 0
                {
                    st.finished = true;
                    self.printer.event("audio_finished", json!({ "url_id": st.url_id }));
                }
            }
            _ => {}
        }
        let pos_s = st.position_now() / 1000;
        drop(st);
        self.link.update_now_playing(|np| {
            np.time_offset = Some(pos_s);
            if let Some(status) = np_status
            {
                np.play_status = Some(status);
            }
        });
        if np_status.is_some()
        {
            let np = self.link.now_playing();
            let _ = self.link.set_now_playing(np, true).await;
        }
    }

    async fn on_speaker_command(&self, cmd: SpeakerCommand)
    {
        let mapped = match cmd
        {
            SpeakerCommand::Play => Some(MprisCommand::Play),
            SpeakerCommand::Pause | SpeakerCommand::PowerOff => Some(MprisCommand::Pause),
            SpeakerCommand::Toggle => Some(MprisCommand::Toggle),
            SpeakerCommand::Stop => Some(MprisCommand::Stop),
            SpeakerCommand::Next => Some(MprisCommand::Next),
            SpeakerCommand::Previous => Some(MprisCommand::Previous),
            SpeakerCommand::SeekTo(sec) =>
            {
                PlaybackBackend::seek(self, u64::from(sec) * 1000).await;
                None
            }
        };
        if let Some(command) = mapped
        {
            self.printer
                .event("speaker_command", json!({ "command": format!("{command:?}") }));
            let _ = self.local.send(command);
        }
    }

    /// Fire-and-forget: a missing answer from BoseApp must never stall the renderer.
    async fn apply_volume(&self, volume: u32)
    {
        let link = Arc::clone(&self.link);
        tokio::spawn(async move {
            match link
                .request(id::VOLUME_CONTROL, &pb::Volume { volume: Some(volume) }, "VolumeControl")
                .await
            {
                // BoseApp applies (and displays) the volume but does not answer the request.
                Ok(_) => log::debug!("speaker volume set to {volume}"),
                Err(err) => log::debug!("volume control {volume}: {err:#}"),
            }
        });
    }

    async fn enforce_cap_from_api(&self)
    {
        let host = self.link.host().to_string();
        for _ in 0..3
        {
            match read_speaker_volume(&host).await
            {
                Ok(v) if v > self.max_volume =>
                {
                    log::warn!("speaker woke at volume {v}, capping to {}", self.max_volume);
                    self.apply_volume(self.max_volume).await;
                }
                Ok(_) => return,
                Err(err) => log::debug!("volume read failed: {err:#}"),
            }
            tokio::time::sleep(std::time::Duration::from_millis(700)).await;
        }
    }

    async fn ensure_active(&self) -> Result<()>
    {
        if !self.link.is_ready().await
        {
            return Err(anyhow!("speaker link not ready"));
        }
        if !self.st.lock().await.active
        {
            self.link.select().await?;
        }
        Ok(())
    }

    async fn fetch_meta(&self, track_id: u64) -> TrackMeta
    {
        match self.client.get_track(track_id).await
        {
            Ok(t) => TrackMeta {
                title: match &t.version
                {
                    Some(v) if !v.is_empty() => format!("{} ({v})", t.title),
                    _ => t.title.clone(),
                },
                artist: t.performer.as_ref().map(|a| a.name.clone()).unwrap_or_default(),
                album: t.album.as_ref().map(|a| a.title.clone()).unwrap_or_default(),
                art: t
                    .album
                    .as_ref()
                    .and_then(|a| a.image.large.clone().or_else(|| a.image.small.clone())),
                duration_s: u64::from(t.duration),
            },
            Err(err) =>
            {
                log::warn!("track/get {track_id} failed: {err}");
                TrackMeta::default()
            }
        }
    }

    fn build_now_playing(track: &QueueItem, meta: &TrackMeta, offset_s: u64, status: i32) -> pb::NowPlaying
    {
        pb::NowPlaying {
            content_item: Some(pb::ContentItem {
                r#type: Some("track".into()),
                location: Some(format!("/qobuz/track/{}", track.track_id)),
                name: Some(meta.title.clone()),
                is_presetable: Some(false),
                container_art: None,
            }),
            track_name: Some(meta.title.clone()),
            artist_name: Some(meta.artist.clone()),
            album_name: Some(meta.album.clone()),
            art_url: meta.art.clone(),
            timetotal: Some(meta.duration_s),
            time_offset: Some(offset_s),
            skip_enabled: Some(true),
            play_status: Some(status),
            stream_type: Some(0),
            skip_previous_enabled: Some(true),
            track_id: Some(format!("qobuz:track:{}", track.track_id)),
            skip_previous_supported: Some(true),
            seek_supported: Some(true),
            resume_supported: Some(true),
            source_display_name: Some("Qobuz".into()),
            can_pause: Some(true),
            can_stop: Some(true),
        }
    }

    /// Load `track` on the speaker starting at `position_ms`.
    async fn load(&self, track: QueueItem, position_ms: u64, max_audio_quality: i32) -> Result<()>
    {
        let _guard = self.load_lock.lock().await;
        self.st.lock().await.loading = true;
        let result = self.load_inner(&track, position_ms, max_audio_quality).await;
        let mut st = self.st.lock().await;
        st.loading = false;
        if result.is_err()
        {
            st.stream_error = true;
        }
        result
    }

    async fn load_inner(&self, track: &QueueItem, position_ms: u64, max_audio_quality: i32) -> Result<()>
    {
        // The speaker decodes 16-bit / <=48 kHz only: CD quality, MP3 as fallback.
        let quality = if max_audio_quality == 1 { Quality::Mp3 } else { Quality::Lossless };
        let url = self
            .client
            .get_stream_url_with_fallback(track.track_id, quality)
            .await
            .with_context(|| format!("getFileUrl for track {}", track.track_id))?;
        let meta = Arc::new(self.fetch_meta(track.track_id).await);
        self.ensure_active().await.context("select QOBUZ source")?;

        let url_id = {
            let mut st = self.st.lock().await;
            st.url_id = st.url_id.wrapping_add(1).max(1);
            st.current = Some(track.clone());
            st.meta = Some(Arc::clone(&meta));
            st.playing_state = PLAYING_STATE_PLAYING;
            st.set_position(position_ms);
            st.rendering = false;
            st.finished = false;
            st.stream_error = false;
            st.url_id
        };
        self.printer.event(
            "audio_loading",
            json!({
                "track_id": track.track_id,
                "queue_item_id": track.queue_item_id,
                "title": meta.title,
                "artist": meta.artist,
                "format_id": url.format_id,
                "position_ms": position_ms,
                "url_id": url_id
            }),
        );
        self.link.void_event(id::AUDIO_STOP).await?;
        self.link
            .event(
                id::AUDIO_SET_URL,
                &pb::AudioSetUrl {
                    url: Some(url.url.clone()),
                    url_id,
                    resume_stream: Some(false),
                    seek_time_ms: (position_ms > 0).then_some(position_ms),
                    connection_timeout: Some(10_000),
                    buffering_timeout: Some(20_000),
                    ..Default::default()
                },
                "AudioSetURL",
            )
            .await?;
        self.link
            .set_now_playing(Self::build_now_playing(track, &meta, position_ms / 1000, NP_BUFFERING), true)
            .await?;
        self.link.void_event(id::PLAY).await?;
        self.link.void_event(id::AUDIO_PLAY).await?;
        Ok(())
    }

    async fn push_status(&self, status: i32)
    {
        let pos_s = self.st.lock().await.position_now() / 1000;
        self.link.update_now_playing(|np| {
            np.play_status = Some(status);
            np.time_offset = Some(pos_s);
        });
        let np = self.link.now_playing();
        if let Err(err) = self.link.set_now_playing(np, true).await
        {
            log::warn!("now playing push failed: {err}");
        }
    }
}

#[async_trait]
impl PlaybackBackend for StsPlayback
{
    async fn play(
        &self,
        track: QueueItem,
        _next_track: Option<QueueItem>,
        position_ms: Option<u64>,
        max_audio_quality: i32,
    )
    {
        let same = {
            let st = self.st.lock().await;
            st.current.as_ref().map(|t| t.queue_item_id) == Some(track.queue_item_id)
                && !st.finished
                && !st.stream_error
                && st.active
        };
        if same
        {
            let current_pos = self.st.lock().await.position_now();
            match position_ms
            {
                Some(pos) if pos.abs_diff(current_pos) > 3000 => PlaybackBackend::seek(self, pos).await,
                _ => PlaybackBackend::resume(self).await,
            }
            return;
        }
        if let Err(err) = self.load(track.clone(), position_ms.unwrap_or(0), max_audio_quality).await
        {
            log::error!("load track {} failed: {err:#}", track.track_id);
            self.printer
                .event("audio_error", json!({ "error": format!("{err:#}"), "track_id": track.track_id }));
        }
    }

    async fn pause(&self)
    {
        {
            let mut st = self.st.lock().await;
            if st.current.is_none()
            {
                return;
            }
            let pos = st.position_now();
            st.set_position(pos);
            st.playing_state = PLAYING_STATE_PAUSED;
        }
        if self.st.lock().await.active
        {
            let _ = self.link.void_event(id::PAUSE).await;
            let _ = self.link.void_event(id::AUDIO_PAUSE).await;
        }
        self.push_status(NP_PAUSE).await;
    }

    async fn resume(&self)
    {
        let (has_track, active, error, track, pos) = {
            let st = self.st.lock().await;
            (st.current.is_some(), st.active, st.stream_error, st.current.clone(), st.position_now())
        };
        if !has_track
        {
            return;
        }
        if !active || error
        {
            // Source lost or stream dead (long pause, other source…): reload at the last position.
            if let Some(track) = track
            {
                if let Err(err) = self.load(track, pos, 2).await
                {
                    log::error!("resume reload failed: {err:#}");
                }
            }
            return;
        }
        self.st.lock().await.playing_state = PLAYING_STATE_PLAYING;
        let _ = self.link.void_event(id::PLAY).await;
        let _ = self.link.void_event(id::AUDIO_PLAY).await;
        self.push_status(NP_PLAY).await;
    }

    async fn stop(&self)
    {
        {
            let mut st = self.st.lock().await;
            st.playing_state = PLAYING_STATE_STOPPED;
            st.rendering = false;
        }
        if self.st.lock().await.active
        {
            let _ = self.link.void_event(id::AUDIO_STOP).await;
        }
        self.push_status(NP_STOP).await;
    }

    async fn seek(&self, position_ms: u64)
    {
        let (track, was_paused) = {
            let st = self.st.lock().await;
            (st.current.clone(), st.playing_state == PLAYING_STATE_PAUSED)
        };
        let Some(track) = track
        else
        {
            return;
        };
        // APServer has no seek command: reload the (fresh) URL with seekTimeMs.
        if let Err(err) = self.load(track, position_ms, 2).await
        {
            log::error!("seek reload failed: {err:#}");
            return;
        }
        if was_paused
        {
            PlaybackBackend::pause(self).await;
        }
    }

    async fn set_volume(&self, volume: i32, muted: bool)
    {
        let volume = (volume.clamp(0, 100) as u32).min(self.max_volume);
        let mute_changed = {
            let mut st = self.st.lock().await;
            st.cloud_volume = Some(volume);
            let changed = st.muted != muted;
            st.muted = muted;
            changed
        };
        self.apply_volume(volume).await;
        if mute_changed
        {
            let link = Arc::clone(&self.link);
            tokio::spawn(async move {
                if let Err(err) = link
                    .request(id::MUTE_CONTROL, &pb::Mute { mute_enabled: Some(muted) }, "MuteControl")
                    .await
                {
                    log::warn!("mute control failed: {err:#}");
                }
            });
        }
    }

    async fn snapshot(&self, fallback: &mut PlaybackState) -> PlaybackSnapshot
    {
        let st = self.st.lock().await;
        if st.current.is_none()
        {
            return fallback.snapshot();
        }
        let position = st.position_now();
        let duration_ms = st.meta.as_ref().map(|m| m.duration_s * 1000).unwrap_or(0);
        let snapshot = PlaybackSnapshot {
            playing_state: st.playing_state,
            current_position_ms: position.min(duration_ms.max(position)),
            duration_ms,
            finished: st.finished,
            stream_error: st.stream_error && !st.loading,
            track_id: st.current.as_ref().map(|t| t.track_id),
            queue_item_id: st.current.as_ref().map(|t| t.queue_item_id),
            is_active: fallback.is_active,
        };
        drop(st);
        self.link.update_now_playing(|np| np.time_offset = Some(position / 1000));
        snapshot
    }

    async fn is_loading(&self) -> bool
    {
        self.st.lock().await.loading
    }
}

/// Current speaker volume from the Bose web API (port 8090).
async fn read_speaker_volume(host: &str) -> Result<u32>
{
    let body = reqwest::Client::new()
        .get(format!("http://{host}:8090/volume"))
        .timeout(std::time::Duration::from_secs(3))
        .send()
        .await?
        .text()
        .await?;
    let start = body
        .find("<actualvolume>")
        .ok_or_else(|| anyhow!("no actualvolume in {body}"))?
        + "<actualvolume>".len();
    let end = body[start..].find('<').ok_or_else(|| anyhow!("bad volume xml"))? + start;
    Ok(body[start..end].trim().parse()?)
}
