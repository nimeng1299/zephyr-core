//! 配置下载池的并发数、缓冲区大小、请求超时和 `User-Agent`。
//!
//! 从 [`DownloadSettings::new`] 的默认配置开始，只需设置想调整的选项。
//!
//! | 选项 | 默认值 | 作用 |
//! | --- | --- | --- |
//! | `parallelism` | `1` | 队列中同时执行的任务数上限，默认串行下载 |
//! | `chunk_size` | 64 KiB | 每个下载任务读取响应体时使用的缓冲区大小，单位为字节 |
//! | `timeout` | `None` | 单次 HTTP 请求的总超时，包含读取响应体的时间，默认不设置 |
//! | `user_agent` | `None` | 自定义请求头，默认使用 `ureq` 的设置 |
//!
//! 创建下载池时，值为 `0` 的 `parallelism` 或 `chunk_size` 会恢复为各自的默认值。
//! [`DownloadPool::download_with_progress`](super::pool::DownloadPool::download_with_progress)
//! 启动的独立下载沿用池的请求和缓冲区设置，但不受队列并发数限制。
//!
//! # 创建最多同时下载 4 个文件的下载池
//!
//! ```
//! use std::time::Duration;
//! use zephyr_core::api::download::{DownloadPool, DownloadSettings};
//!
//! let settings = DownloadSettings::new()
//!     .with_parallelism(4)
//!     .with_chunk_size(128 * 1024)
//!     .with_timeout(Duration::from_secs(30))
//!     .with_user_agent("zephyr-example/1.0");
//!
//! let pool = DownloadPool::with_settings(settings);
//! assert_eq!(pool.pending_tasks(), 0);
//! ```

use std::time::Duration;

/// Configuration shared by all tasks in a [`DownloadPool`](super::pool::DownloadPool).
///
/// The pool itself remains blocking, while queued tasks can be downloaded in
/// parallel. The settings control the worker count, HTTP agent, and the size
/// of the buffer used while copying a response body.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DownloadSettings {
    /// Maximum number of queued downloads that may run at the same time.
    ///
    /// A value of zero is replaced by one when a pool is created. The default
    /// is one, which preserves the sequential behaviour of the pool.
    pub parallelism: usize,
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
            parallelism: 1,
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

    /// Set the maximum number of downloads that may run concurrently.
    pub fn with_parallelism(mut self, parallelism: usize) -> Self {
        self.parallelism = parallelism;
        self
    }

    /// Set the maximum number of downloads that may run concurrently.
    ///
    /// This is an alias for [`DownloadSettings::with_parallelism`].
    pub fn with_concurrency(self, concurrency: usize) -> Self {
        self.with_parallelism(concurrency)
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
