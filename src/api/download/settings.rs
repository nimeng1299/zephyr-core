use std::time::Duration;

/// Configuration shared by all tasks in a [`DownloadPool`](super::pool::DownloadPool).
///
/// Downloads remain synchronous. The settings only control the HTTP agent and
/// the size of the buffer used while copying a response body.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DownloadSettings {
    /// Number of bytes read from the response in one iteration.
    pub chunk_size: usize,
    /// Optional overall timeout for one HTTP request and its response body.
    pub timeout: Option<Duration>,
    /// Optional `User-Agent` sent by the underlying `ureq` agent.
    pub user_agent: Option<String>,
}

impl Default for DownloadSettings {
    fn default() -> Self {
        Self {
            chunk_size: 64 * 1024,
            timeout: None,
            user_agent: None,
        }
    }
}

impl DownloadSettings {
    /// Create settings with the default buffer and timeout values.
    pub fn new() -> Self {
        Self::default()
    }

    /// Set the response-copy buffer size. A zero value is replaced by the
    /// default buffer size when the pool is created.
    pub fn with_chunk_size(mut self, chunk_size: usize) -> Self {
        self.chunk_size = chunk_size;
        self
    }

    /// Set the overall timeout for each request.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// Remove the overall timeout.
    pub fn without_timeout(mut self) -> Self {
        self.timeout = None;
        self
    }

    /// Set the `User-Agent` header used by the HTTP agent.
    pub fn with_user_agent(mut self, user_agent: impl Into<String>) -> Self {
        self.user_agent = Some(user_agent.into());
        self
    }
}
