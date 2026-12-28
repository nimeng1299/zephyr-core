//! 用 [`DownloadError`] 区分地址、网络请求、文件读写和内容校验等环节的错误。
//!
//! # 按错误类型处理
//!
//! 如果调用方需要针对特定错误给出提示，可以直接匹配枚举变体。下面传入只含空格的
//! 地址，下载器会在发起网络请求前返回 [`DownloadError::EmptyUrl`]。
//!
//! ```
//! use zephyr_core::api::download::{DownloadError, download_to_memory};
//!
//! fn main() -> Result<(), DownloadError> {
//!     match download_to_memory("  ") {
//!         Ok(bytes) => println!("收到 {} 字节", bytes.len()),
//!         Err(DownloadError::EmptyUrl) => eprintln!("请填写下载地址"),
//!         Err(DownloadError::HttpStatus(404)) => eprintln!("找不到该资源"),
//!         Err(error) => return Err(error),
//!     }
//!     Ok(())
//! }
//! ```
//!
//! # 判断失败原因
//!
//! | 错误 | 何时返回 |
//! | --- | --- |
//! | [`EmptyUrl`](DownloadError::EmptyUrl) | 地址为空或只含空白字符。 |
//! | [`Request`](DownloadError::Request) | HTTP 客户端未能完成请求，例如连接失败。 |
//! | [`HttpStatus`](DownloadError::HttpStatus) | 收到非 2xx 响应，变体中包含状态码。 |
//! | [`Io`](DownloadError::Io) | 读取响应、创建目录、写入文件或启动后台线程时发生 I/O 错误。 |
//! | [`Validation`](DownloadError::Validation) | 校验函数返回 `false` 或 `Err`，变体中包含失败原因。 |
//! | [`WorkerPanic`](DownloadError::WorkerPanic) | 执行任务或回调时捕获到 panic。 |
//!
//! 批量下载时，用 [`DownloadPool::download_results`](super::DownloadPool::download_results)
//! 可以同时保留成功结果和每个失败任务的错误。文件写完后才会执行校验，
//! **校验失败时下载池会保留该文件**，调用方可以自行检查或删除它。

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
