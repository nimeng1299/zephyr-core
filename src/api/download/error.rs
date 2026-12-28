use std::io;

use thiserror::Error;

/// Errors that can occur while downloading a task.
#[derive(Debug, Error)]
pub enum DownloadError {
    /// The task did not contain a usable URL.
    #[error("download URL cannot be empty")]
    EmptyUrl,

    /// The HTTP request could not be completed.
    #[error("download request failed: {0}")]
    Request(#[source] ureq::Error),

    /// The server returned a response outside the successful 2xx range.
    #[error("download request returned HTTP status {0}")]
    HttpStatus(u16),

    /// Reading the response or writing a file failed.
    #[error("download I/O failed: {0}")]
    Io(#[from] io::Error),

    /// A task or its validator panicked during the download.
    #[error("download task panicked")]
    WorkerPanic,

    /// The task's custom validator rejected the downloaded content.
    #[error("download validation failed: {0}")]
    Validation(String),
}

impl DownloadError {
    pub(crate) fn validation(message: impl Into<String>) -> Self {
        Self::Validation(message.into())
    }
}
