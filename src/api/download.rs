//! 通过 HTTP 下载数据，支持读入内存、保存到文件和批量下载。
//!
//! 可按需查阅[下载队列与校验](mod@pool)、[进度与状态](mod@progress)、
//! [下载配置](mod@settings)和[错误处理](mod@error)。
//!
//! # 下载到内存或文件
//!
//! 小文件可以用 [`download_to_memory`] 一次读入 `Vec<u8>`。大文件建议用
//! [`download_to_file`] 边下载边写入磁盘。两者都会阻塞当前线程，直到下载成功或失败。
//!
//! 写入文件时会自动创建缺失的父目录。**如果目标文件已存在，开始写入时会清空原内容。**
//!
//! ```no_run
//! use zephyr_core::api::download::{DownloadError, download_to_file, download_to_memory};
//!
//! fn main() -> Result<(), DownloadError> {
//!     let url = "https://piston-meta.mojang.com/mc/game/version_manifest.json";
//!     let manifest = download_to_memory(url)?;
//!     println!("版本清单共 {} 字节", manifest.len());
//!
//!     let path = download_to_file("https://example.org/", "downloads/index.html")?;
//!     println!("网页已保存到 {}", path.display());
//!     Ok(())
//! }
//! ```
//!
//! # 在后台下载并查看进度
//!
//! [`download_with_progress`] 立即返回 [`DownloadHandle`]。总大小未知时，
//! [`DownloadProgress::percent`] 返回 `None`，仍可显示已下载的字节数。
//! 下载成功和失败都会使 [`DownloadHandle::is_finished`] 返回 `true`，
//! 请调用 [`DownloadHandle::wait`] 获取最终结果。
//!
//! ```no_run
//! use std::{thread, time::Duration};
//! use zephyr_core::api::download::{DownloadError, download_with_progress};
//!
//! fn main() -> Result<(), DownloadError> {
//!     let url = "https://devlab.itlibra.com/files/zip/zip-1mb.zip";
//!     let handle = download_with_progress(url, "downloads/example.zip");
//!     while !handle.is_finished() {
//!         let progress = handle.progress();
//!         match progress.percent() {
//!             Some(percent) => println!("已下载 {percent:.1}%"),
//!             None => println!("已下载 {} 字节", progress.bytes_downloaded),
//!         }
//!         thread::sleep(Duration::from_millis(200));
//!     }
//!     let result = handle.wait()?;
//!     println!("下载完成，共 {} 字节", result.bytes_downloaded);
//!     Ok(())
//! }
//! ```
//!
//! # 批量下载时逐个查看和校验结果
//!
//! [`DownloadPool`] 默认串行处理任务。下面将并发数设为 2。每个任务写完响应后，
//! 下载池就会调用它的校验函数，传入该任务的 [`DownloadResult`]，无需等其他任务结束。
//! 并发下载时，回调顺序可能与入队顺序不同。
//!
//! ```no_run
//! use zephyr_core::api::download::{DownloadPool, DownloadSettings};
//!
//! fn main() {
//!     let settings = DownloadSettings::new().with_parallelism(2);
//!     let pool = DownloadPool::with_settings(settings);
//!     for url in ["https://example.com/", "https://example.org/"] {
//!         pool.add_memory_task(url, |page| {
//!             println!("任务 {} 已收到 {} 字节，开始校验", page.id, page.bytes_downloaded);
//!             page.bytes_downloaded > 0
//!         });
//!     }
//!
//!     // 整批处理完毕后，按入队顺序汇总成功和失败的任务。
//!     for (id, result) in pool.download_results() {
//!         match result {
//!             Ok(_) => println!("任务 {id} 校验通过"),
//!             Err(error) => eprintln!("任务 {id} 失败，{error}"),
//!         }
//!     }
//! }
//! ```
//!
//! 校验函数返回 `false` 会产生 [`DownloadError::Validation`]。如果请求或写入失败，
//! 该任务会跳过校验。用 [`DownloadPool::download_results`] 可以在整批结束后查看每项结果。
//! [`DownloadPool::download`] 也会等整批结束，随后返回全部成功结果或入队顺序中的第一个错误。
//!
//! # 批量下载时查看每个任务的传输进度
//!
//! 想在文件还没写完时查看进度，可以用 [`DownloadPool::with_progress`] 注册
//! [`steppe::Progress`]，也可以像下面这样用 [`DownloadPool::with_settings_and_progress`]
//! 同时设置并发数。每写入一块数据，下载池就会调用 `update`。`step.name()` 包含任务 ID，
//! `step.current()` 是该任务累计写入的字节数。
//!
//! ```no_run
//! use steppe::{Progress, Step};
//! use zephyr_core::api::download::{DownloadError, DownloadPool, DownloadSettings};
//!
//! struct PrintProgress;
//!
//! impl Progress for PrintProgress {
//!     fn update(&self, step: impl Step) {
//!         println!("{} 已写入 {} 字节", step.name(), step.current());
//!     }
//! }
//!
//! fn main() -> Result<(), DownloadError> {
//!     let settings = DownloadSettings::new().with_parallelism(2);
//!     let pool = DownloadPool::with_settings_and_progress(settings, PrintProgress);
//!     for size in [1, 10] {
//!         let url = format!("https://devlab.itlibra.com/files/zip/zip-{size}mb.zip");
//!         pool.add_task_without_validation(url, format!("downloads/{size}mb.zip"));
//!     }
//!     pool.download()?;
//!     Ok(())
//! }
//! ```
//!
//! 总大小未知时，`step.total()` 是临时值。即使进度达到 100%，校验也可能失败。
//! 下载池目前无法在执行途中逐项取回最终的成功或失败结果。在同一批任务运行时
//! 再次调用 `download_results()` 会得到空列表。如需单独跟踪某个任务的成败，
//! 可用 [`DownloadPool::download_with_progress`] 启动独立下载。它不进入队列，也不受队列并发数限制。

pub mod error;
pub mod pool;
pub mod progress;
pub mod settings;

pub use error::DownloadError;
pub use pool::{
    DownloadDestination, DownloadManager, DownloadOutput, DownloadPool, DownloadResult,
    DownloadTarget, DownloadTaskId, IntoDownloadValidation, download_to_file, download_to_memory,
    download_with_progress,
};
pub use progress::{DownloadHandle, DownloadProgress, DownloadStatus};
pub use settings::DownloadSettings;
