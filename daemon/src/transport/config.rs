use std::sync::Arc;
use async_trait::async_trait;

#[async_trait]
pub trait TokenProvider: Send + Sync + std::fmt::Debug
{
    async fn get_jwt(&self) -> Result<String, String>;
}

#[derive(Clone)]
pub struct WsTransportConfig
{
    pub endpoint_url: String,
    pub jwt_qws: Option<String>,
    pub jwt_provider: Option<Arc<dyn TokenProvider>>,
    pub reconnect_backoff_ms: u64,
    pub reconnect_backoff_max_ms: u64,
    /// Maximum number of consecutive reconnect attempts before the transport
    /// gives up and shuts down. The counter resets only when a session-level
    /// join is confirmed (cloud emits MESSAGE_TYPE_SRVR_CTRL_SESSION_STATE),
    /// not when the WS / TCP connection succeeds — Qobuz cloud accepts the WS
    /// connection before rejecting the session join, so a TCP-level reset
    /// would mask the failure mode behind issue #358.
    ///
    /// `None` means unlimited (legacy behavior, retained for tests).
    pub reconnect_max_attempts: Option<u32>,
    pub connect_timeout_ms: u64,
    pub keepalive_interval_ms: u64,
    pub auto_subscribe: bool,
    pub subscribe_channels: Vec<Vec<u8>>,
    pub qcloud_proto: u32,
}

impl std::fmt::Debug for WsTransportConfig
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result
    {
        f.debug_struct("WsTransportConfig")
            .field("endpoint_url", &self.endpoint_url)
            .field("jwt_qws", &self.jwt_qws)
            .field("jwt_provider", &self.jwt_provider.as_ref().map(|_| "Some(TokenProvider)"))
            .field("reconnect_backoff_ms", &self.reconnect_backoff_ms)
            .field("reconnect_backoff_max_ms", &self.reconnect_backoff_max_ms)
            .field("reconnect_max_attempts", &self.reconnect_max_attempts)
            .field("connect_timeout_ms", &self.connect_timeout_ms)
            .field("keepalive_interval_ms", &self.keepalive_interval_ms)
            .field("auto_subscribe", &self.auto_subscribe)
            .field("subscribe_channels", &self.subscribe_channels)
            .field("qcloud_proto", &self.qcloud_proto)
            .finish()
    }
}

impl Default for WsTransportConfig
{
    fn default() -> Self
    {
        Self {
            endpoint_url: String::new(),
            jwt_qws: None,
            jwt_provider: None,
            reconnect_backoff_ms: 2_000,
            reconnect_backoff_max_ms: 30_000,
            reconnect_max_attempts: Some(10),
            connect_timeout_ms: 10_000,
            keepalive_interval_ms: 30_000,
            auto_subscribe: true,
            subscribe_channels: Vec::new(),
            qcloud_proto: 1,
        }
    }
}
