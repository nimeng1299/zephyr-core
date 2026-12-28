//! 用 [`DownloadPool`] 管理下载队列，将响应保存到内存或文件，并逐项校验结果。
//!
//! # 在同一队列中下载到不同位置
//!
//! [`DownloadPool::add_memory_task`] 和 [`DownloadPool::add_file_task`] 将任务加入队列，
//! 返回池内唯一的 [`DownloadTaskId`]。下面先添加两个任务，再调用 [`DownloadPool::download`]
//! 执行下载。文件任务会自动创建父目录，开始写入时会清空已有的同名文件。
//!
//! ```no_run
//! use zephyr_core::api::download::{DownloadError, DownloadOutput, DownloadPool};
//!
//! fn main() -> Result<(), DownloadError> {
//!     let pool = DownloadPool::new();
//!     let url = "https://piston-meta.mojang.com/mc/game/version_manifest.json";
//!     pool.add_memory_task(url, |result| result.bytes_downloaded > 0);
//!     pool.add_file_task("https://example.org/", "downloads/index.html", |page| {
//!         page.bytes_downloaded > 0
//!     });
//!
//!     for result in pool.download()? {
//!         match result.output {
//!             DownloadOutput::Memory(bytes) => println!("版本清单共 {} 字节", bytes.len()),
//!             DownloadOutput::File(path) => println!("网页已保存到 {}", path.display()),
//!         }
//!     }
//!     Ok(())
//! }
//! ```
//!
//! 下载池默认按顺序执行任务，可以用 [`DownloadSettings::with_parallelism`] 设置并发数。
//! 即使并发执行，[`DownloadPool::download_results`] 也会在整批结束后按入队顺序
//! 返回每个任务的 ID 和结果。[`DownloadPool::download`] 在整批成功时返回所有结果，
//! 有失败时只返回入队顺序中的第一个错误。
//!
//! # 下载期间可以做什么
//!
//! - **查看进度**。用 [`DownloadPool::with_progress`] 注册 [`steppe::Progress`]，
//!   每写入一块数据就能收到该任务的字节进度。
//! - **校验内容**。每个任务写完后立即调用校验函数。可以用 [`DownloadResult::as_bytes`]
//!   借用内存中的数据，或用 [`DownloadResult::path`] 获取文件路径。返回 `false` 或
//!   `Err` 表示校验失败。需要自定义错误信息时可以返回 `Result<(), String>`。
//! - **追加任务**。克隆下载池会共享同一队列。校验回调通过克隆的池追加的任务也会在本批执行。
//!   [`DownloadPool::pending_tasks`] 只统计尚未出队的任务，返回零时仍可能有任务正在下载。
//!
//! # 单独下载
//!
//! [`download_to_memory`] 和 [`download_to_file`] 各自创建独立的下载池。
//! 如果调用已有池的同名方法，空闲的池会一并执行等待中的任务，但只返回本次请求的结果。
//! [`DownloadPool::download_with_progress`] 会单独启动后台线程，直接返回 [`DownloadHandle`]，
//! 无需调用 `download()`。

use std::borrow::Cow;
use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;

use steppe::{NoProgress, Progress, Step};

use super::error::DownloadError;
use super::progress::{DownloadHandle, ProgressTracker};
use super::settings::DownloadSettings;

/// Identifier assigned to a download within its pool.
pub type DownloadTaskId = u64;

/// Where a response body should be stored.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DownloadDestination {
    /// Keep the complete response in memory.
    Memory,
    /// Stream the response to this path on disk.
    File(PathBuf),
}

/// Short alias for [`DownloadDestination`].
pub type DownloadTarget = DownloadDestination;

/// Backwards-compatible name for the download queue.
pub type DownloadManager<P = NoProgress> = DownloadPool<P>;

impl DownloadDestination {
    pub fn memory() -> Self {
        Self::Memory
    }

    pub fn file(path: impl Into<PathBuf>) -> Self {
        Self::File(path.into())
    }
}

impl From<PathBuf> for DownloadDestination {
    fn from(path: PathBuf) -> Self {
        Self::File(path)
    }
}
impl From<&Path> for DownloadDestination {
    fn from(path: &Path) -> Self {
        Self::File(path.to_path_buf())
    }
}
impl From<&PathBuf> for DownloadDestination {
    fn from(path: &PathBuf) -> Self {
        Self::File(path.clone())
    }
}
impl From<String> for DownloadDestination {
    fn from(path: String) -> Self {
        Self::File(PathBuf::from(path))
    }
}
impl From<&str> for DownloadDestination {
    fn from(path: &str) -> Self {
        Self::File(PathBuf::from(path))
    }
}

/// The result made available to a task validator after the body is complete.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DownloadOutput {
    Memory(Vec<u8>),
    File(PathBuf),
}

/// Metadata and output of one completed download.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DownloadResult {
    pub id: DownloadTaskId,
    pub url: String,
    pub output: DownloadOutput,
    pub bytes_downloaded: u64,
}

impl DownloadResult {
    pub fn as_bytes(&self) -> Option<&[u8]> {
        match &self.output {
            DownloadOutput::Memory(bytes) => Some(bytes),
            DownloadOutput::File(_) => None,
        }
    }

    pub fn path(&self) -> Option<&Path> {
        match &self.output {
            DownloadOutput::Memory(_) => None,
            DownloadOutput::File(path) => Some(path),
        }
    }

    pub fn read_bytes(&self) -> io::Result<Vec<u8>> {
        match &self.output {
            DownloadOutput::Memory(bytes) => Ok(bytes.clone()),
            DownloadOutput::File(path) => fs::read(path),
        }
    }

    pub fn into_bytes(self) -> Option<Vec<u8>> {
        match self.output {
            DownloadOutput::Memory(bytes) => Some(bytes),
            DownloadOutput::File(_) => None,
        }
    }
}

/// Converts common validator return values into a download result.
pub trait IntoDownloadValidation {
    fn into_download_validation(self) -> Result<(), DownloadError>;
}
impl IntoDownloadValidation for () {
    fn into_download_validation(self) -> Result<(), DownloadError> {
        Ok(())
    }
}
impl IntoDownloadValidation for bool {
    fn into_download_validation(self) -> Result<(), DownloadError> {
        self.then_some(())
            .ok_or_else(|| DownloadError::validation("validator returned false"))
    }
}
impl<E: std::fmt::Display> IntoDownloadValidation for Result<(), E> {
    fn into_download_validation(self) -> Result<(), DownloadError> {
        self.map_err(|error| DownloadError::validation(error.to_string()))
    }
}
impl<E: std::fmt::Display> IntoDownloadValidation for Result<bool, E> {
    fn into_download_validation(self) -> Result<(), DownloadError> {
        self.map_err(|error| DownloadError::validation(error.to_string()))?
            .into_download_validation()
    }
}

type Validator = Box<dyn FnOnce(&DownloadResult) -> Result<(), DownloadError> + Send + 'static>;
type TaskResults = Vec<(DownloadTaskId, Result<DownloadResult, DownloadError>)>;

struct DownloadTask {
    id: DownloadTaskId,
    url: String,
    destination: DownloadDestination,
    validator: Validator,
}

impl DownloadTask {
    fn unvalidated(id: DownloadTaskId, url: String, destination: DownloadDestination) -> Self {
        Self {
            id,
            url,
            destination,
            validator: Box::new(|_| Ok(())),
        }
    }
}

#[derive(Default)]
struct DownloadQueue {
    next_id: DownloadTaskId,
    tasks: VecDeque<DownloadTask>,
    running: bool,
}

impl DownloadQueue {
    fn next_id(&mut self) -> DownloadTaskId {
        let id = self.next_id;
        self.next_id += 1;
        id
    }
}

struct PoolInner<P> {
    agent: ureq::Agent,
    progress: P,
    settings: DownloadSettings,
    queue: Mutex<DownloadQueue>,
}

/// A synchronous queue of downloads. Clones share the queue, so a task can be
/// added while another task is being read.
pub struct DownloadPool<P = NoProgress>
where
    P: Progress,
{
    inner: Arc<PoolInner<P>>,
}

impl<P: Progress> Clone for DownloadPool<P> {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl DownloadPool<NoProgress> {
    pub fn new() -> Self {
        Self::with_settings_and_progress(DownloadSettings::default(), NoProgress)
    }

    pub fn with_settings(settings: DownloadSettings) -> Self {
        Self::with_settings_and_progress(settings, NoProgress)
    }

    pub fn with_progress<P: Progress>(progress: P) -> DownloadPool<P> {
        DownloadPool::<P>::with_settings_and_progress(DownloadSettings::default(), progress)
    }
}

impl Default for DownloadPool<NoProgress> {
    fn default() -> Self {
        Self::new()
    }
}

impl<P: Progress> DownloadPool<P> {
    pub fn with_settings_and_progress(settings: DownloadSettings, progress: P) -> Self {
        let settings = normalize_settings(settings);
        Self {
            inner: Arc::new(PoolInner {
                agent: build_agent(&settings),
                progress,
                settings,
                queue: Mutex::default(),
            }),
        }
    }

    /// Queue a task. The validator runs after the response body has been fully
    /// copied to its destination.
    pub fn add_task<D, F, V>(
        &self,
        url: impl Into<String>,
        destination: D,
        validator: F,
    ) -> DownloadTaskId
    where
        D: Into<DownloadDestination>,
        F: FnOnce(&DownloadResult) -> V + Send + 'static,
        V: IntoDownloadValidation + 'static,
    {
        let url = url.into();
        let destination = destination.into();
        // Assign the ID under the queue lock so it also records insertion order.
        let mut queue = self.queue();
        let id = queue.next_id();
        queue.tasks.push_back(DownloadTask {
            id,
            url,
            destination,
            validator: Box::new(move |result| validator(result).into_download_validation()),
        });
        id
    }

    fn queue(&self) -> MutexGuard<'_, DownloadQueue> {
        self.inner
            .queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Queue a task whose validator receives bytes for both destination types.
    pub fn add_task_with_bytes_validator<D, F, V>(
        &self,
        url: impl Into<String>,
        destination: D,
        validator: F,
    ) -> DownloadTaskId
    where
        D: Into<DownloadDestination>,
        F: FnOnce(&[u8]) -> V + Send + 'static,
        V: IntoDownloadValidation + 'static,
    {
        self.add_task(url, destination, move |result| {
            result
                .read_bytes()
                .map_err(DownloadError::from)
                .and_then(|bytes| validator(&bytes).into_download_validation())
        })
    }

    pub fn add_task_without_validation<D>(
        &self,
        url: impl Into<String>,
        destination: D,
    ) -> DownloadTaskId
    where
        D: Into<DownloadDestination>,
    {
        self.add_task(url, destination, |_| ())
    }

    /// Queue an in-memory task with a custom validator.
    pub fn add_memory_task<F, V>(&self, url: impl Into<String>, validator: F) -> DownloadTaskId
    where
        F: FnOnce(&DownloadResult) -> V + Send + 'static,
        V: IntoDownloadValidation + 'static,
    {
        self.add_task(url, DownloadDestination::Memory, validator)
    }

    /// Queue a file task with a custom validator.
    pub fn add_file_task<F, V>(
        &self,
        url: impl Into<String>,
        path: impl Into<PathBuf>,
        validator: F,
    ) -> DownloadTaskId
    where
        F: FnOnce(&DownloadResult) -> V + Send + 'static,
        V: IntoDownloadValidation + 'static,
    {
        self.add_task(url, path.into(), validator)
    }

    pub fn queue_task<D, F, V>(
        &self,
        url: impl Into<String>,
        destination: D,
        validator: F,
    ) -> DownloadTaskId
    where
        D: Into<DownloadDestination>,
        F: FnOnce(&DownloadResult) -> V + Send + 'static,
        V: IntoDownloadValidation + 'static,
    {
        self.add_task(url, destination, validator)
    }

    pub fn pending_tasks(&self) -> usize {
        self.queue().tasks.len()
    }

    pub fn clear(&self) {
        self.queue().tasks.clear();
    }

    /// Drain the queue, then return all successes or the first error in queue order.
    /// Use [`Self::download_results`] to keep each success and failure separately.
    pub fn download(&self) -> Result<Vec<DownloadResult>, DownloadError> {
        self.download_results()
            .into_iter()
            .map(|(_, result)| result)
            .collect()
    }

    pub fn download_all(&self) -> Result<Vec<DownloadResult>, DownloadError> {
        self.download()
    }

    /// Run every queued task and return its ID and result in queue order.
    ///
    /// A failure only affects its own entry. Tasks added by a clone or a
    /// validator before the queue is drained are included in this call.
    /// If another call is already draining this pool, that call owns the
    /// queued results and this call returns an empty vector.
    pub fn download_results(&self) -> Vec<(DownloadTaskId, Result<DownloadResult, DownloadError>)> {
        let queue = self.queue();
        if queue.running {
            return Vec::new();
        }
        self.drain(queue)
    }

    fn drain<'a>(&'a self, mut queue: MutexGuard<'a, DownloadQueue>) -> TaskResults {
        queue.running = true;
        let mut results = Vec::new();
        while !queue.tasks.is_empty() {
            let count = self.inner.settings.parallelism.min(queue.tasks.len());
            if count == 1 {
                let task = queue.tasks.pop_front().unwrap();
                drop(queue);
                results.push((task.id, self.run_task(task)));
            } else {
                drop(queue);
                results.extend(self.run_parallel(count));
            }
            queue = self.queue();
        }
        queue.running = false;
        drop(queue);
        results.sort_unstable_by_key(|(id, _)| *id);
        results
    }

    fn run_parallel(&self, count: usize) -> TaskResults {
        thread::scope(|scope| {
            let mut workers = Vec::new();
            for _ in 1..count {
                // The caller can still drain the queue if the OS cannot
                // allocate another worker.
                let worker = thread::Builder::new().spawn_scoped(scope, || self.run_worker());
                let Ok(worker) = worker else { break };
                workers.push(worker);
            }
            let mut results = self.run_worker();
            for worker in workers {
                results.extend(worker.join().expect("worker panicked outside a download"));
            }
            results
        })
    }

    fn run_worker(&self) -> TaskResults {
        let mut results = Vec::new();
        loop {
            let task = self.queue().tasks.pop_front();
            let Some(task) = task else { return results };
            results.push((task.id, self.run_task(task)));
        }
    }

    fn run_task(&self, task: DownloadTask) -> Result<DownloadResult, DownloadError> {
        // No queue lock is held while a task or its validator runs.
        catch_worker_panic(|| self.download_task(task, None))
    }

    fn download_one(
        &self,
        url: String,
        destination: DownloadDestination,
    ) -> Result<DownloadResult, DownloadError> {
        let mut queue = self.queue();
        let id = queue.next_id();
        let task = DownloadTask::unvalidated(id, url, destination);
        // A nested request must not take results from the caller's queue.
        if queue.running {
            drop(queue);
            return self.run_task(task);
        }
        queue.tasks.push_back(task);
        self.drain(queue)
            .into_iter()
            .find_map(|(task_id, result)| (task_id == id).then_some(result))
            .ok_or_else(|| DownloadError::validation("task cleared before download"))?
    }

    /// Return only this request's bytes or error. Also drain the queue if idle.
    pub fn download_to_memory(&self, url: impl Into<String>) -> Result<Vec<u8>, DownloadError> {
        self.download_one(url.into(), DownloadDestination::Memory)?
            .into_bytes()
            .ok_or_else(|| DownloadError::validation("memory task produced no bytes"))
    }

    /// Return only this request's path or error. Also drain the queue if idle.
    pub fn download_to_file(
        &self,
        url: impl Into<String>,
        path: impl Into<PathBuf>,
    ) -> Result<PathBuf, DownloadError> {
        self.download_one(url.into(), DownloadDestination::File(path.into()))?
            .path()
            .map(Path::to_path_buf)
            .ok_or_else(|| DownloadError::validation("file task produced no path"))
    }

    /// Start one background download without draining the queue.
    ///
    /// Uses this pool's HTTP agent, settings and steppe progress sink. The
    /// returned handle tracks only this transfer. It runs on a dedicated
    /// thread outside the queue's worker limit.
    pub fn download_with_progress(
        &self,
        url: impl Into<String>,
        destination: impl Into<DownloadDestination>,
    ) -> DownloadHandle {
        let id = self.queue().next_id();
        let task = DownloadTask::unvalidated(id, url.into(), destination.into());
        let pool = self.clone();
        DownloadHandle::start(id, move |tracker| pool.download_task(task, Some(tracker)))
    }

    fn download_task(
        &self,
        task: DownloadTask,
        tracker: Option<&ProgressTracker>,
    ) -> Result<DownloadResult, DownloadError> {
        if task.url.trim().is_empty() {
            return Err(DownloadError::EmptyUrl);
        }
        let mut response = self
            .inner
            .agent
            .get(&task.url)
            .call()
            .map_err(DownloadError::Request)?;
        let status = response.status();
        if !status.is_success() {
            return Err(DownloadError::HttpStatus(status.as_u16()));
        }
        let expected = response.body().content_length();
        if let Some(tracker) = tracker {
            // ureq treats Content-Length: 0 as no body. Keep an explicit
            // zero distinct from an unknown decoded length.
            let total = expected.or_else(|| {
                let headers = response.headers();
                (!headers.contains_key("transfer-encoding")
                    && headers.get("content-length").is_some_and(|v| v == "0"))
                .then_some(0)
            });
            tracker.begin_body(total);
        }
        let mut copy = |writer: &mut dyn Write| {
            copy_body(
                &mut response.body_mut().as_reader(),
                writer,
                self,
                task.id,
                expected,
                tracker,
            )
        };
        let (output, bytes_downloaded) = match task.destination {
            DownloadDestination::Memory => {
                let capacity = expected
                    .and_then(|length| usize::try_from(length).ok())
                    .unwrap_or(0);
                let mut bytes = Vec::with_capacity(capacity);
                let copied = copy(&mut bytes)?;
                (DownloadOutput::Memory(bytes), copied)
            }
            DownloadDestination::File(path) => {
                if let Some(parent) = path
                    .parent()
                    .filter(|parent| !parent.as_os_str().is_empty())
                {
                    fs::create_dir_all(parent)?;
                }
                let mut file = File::create(&path)?;
                // A pool's progress sink can panic after a partial write.
                let copied = catch_worker_panic(|| copy(&mut file));
                drop(file);
                let copied = copied.inspect_err(|_| {
                    let _ = fs::remove_file(&path);
                })?;
                (DownloadOutput::File(path), copied)
            }
        };
        let result = DownloadResult {
            id: task.id,
            url: task.url,
            output,
            bytes_downloaded,
        };
        (task.validator)(&result)?;
        Ok(result)
    }
}

pub fn download_to_memory(url: impl Into<String>) -> Result<Vec<u8>, DownloadError> {
    DownloadPool::<NoProgress>::new().download_to_memory(url)
}

pub fn download_to_file(
    url: impl Into<String>,
    path: impl Into<PathBuf>,
) -> Result<PathBuf, DownloadError> {
    DownloadPool::<NoProgress>::new().download_to_file(url, path)
}

/// Start a background download to a path or [`DownloadDestination::Memory`].
///
/// Returns immediately. Each successful write reports a steppe update to
/// the handle. Use [`DownloadHandle::wait`] to obtain the output or error.
/// An existing destination file is truncated when the body transfer starts.
///
/// ```no_run
/// use std::{thread, time::Duration};
/// use zephyr_core::api::download::{DownloadError, download_with_progress};
///
/// # fn main() -> Result<(), DownloadError> {
/// let download = download_with_progress("https://example.org/file.zip", "file.zip");
/// while !download.is_finished() {
///     let p = download.progress();
///     let total = p.total_bytes.map_or_else(|| "?".to_owned(), |n| n.to_string());
///     println!("{}/{total} bytes, {:.1} KiB/s", p.bytes_downloaded, p.bytes_per_second / 1024.0);
///     thread::sleep(Duration::from_millis(200));
/// }
/// let result = download.wait()?;
/// println!("Saved {} bytes", result.bytes_downloaded);
/// # Ok(())
/// # }
/// ```
pub fn download_with_progress(
    url: impl Into<String>,
    destination: impl Into<DownloadDestination>,
) -> DownloadHandle {
    DownloadPool::new().download_with_progress(url, destination)
}

fn normalize_settings(mut settings: DownloadSettings) -> DownloadSettings {
    if settings.parallelism == 0 {
        settings.parallelism = DownloadSettings::default().parallelism;
    }
    if settings.chunk_size == 0 {
        settings.chunk_size = DownloadSettings::default().chunk_size;
    }
    settings
}

fn build_agent(settings: &DownloadSettings) -> ureq::Agent {
    let mut builder = ureq::Agent::config_builder().http_status_as_error(false);
    if let Some(timeout) = settings.timeout {
        builder = builder.timeout_global(Some(timeout));
    }
    if let Some(user_agent) = &settings.user_agent {
        builder = builder.user_agent(user_agent.clone());
    }
    ureq::Agent::new_with_config(builder.build())
}

pub(super) fn catch_worker_panic<T>(
    run: impl FnOnce() -> Result<T, DownloadError>,
) -> Result<T, DownloadError> {
    catch_unwind(AssertUnwindSafe(run)).unwrap_or(Err(DownloadError::WorkerPanic))
}

fn copy_body<P: Progress>(
    reader: &mut impl Read,
    writer: &mut dyn Write,
    pool: &DownloadPool<P>,
    task_id: DownloadTaskId,
    expected: Option<u64>,
    tracker: Option<&ProgressTracker>,
) -> Result<u64, DownloadError> {
    let report = |current, total| {
        let step = DownloadProgressStep {
            task_id,
            current,
            total,
        };
        if let Some(tracker) = tracker {
            tracker.update(step);
        }
        pool.inner.progress.update(step);
    };
    let mut buffer = vec![0_u8; pool.inner.settings.chunk_size];
    let mut copied = 0_u64;
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        writer.write_all(&buffer[..read])?;
        copied = copied.saturating_add(read as u64);
        let total = expected
            .unwrap_or_else(|| copied.saturating_add(1))
            .max(copied);
        report(copied, total);
    }
    writer.flush()?;
    if let Some(total) = expected {
        report(copied.min(total), total);
    }
    Ok(copied)
}

#[derive(Clone, Copy)]
struct DownloadProgressStep {
    task_id: DownloadTaskId,
    current: u64,
    total: u64,
}

impl Step for DownloadProgressStep {
    fn name(&self) -> Cow<'static, str> {
        format!("download {}", self.task_id).into()
    }

    fn current(&self) -> u64 {
        self.current
    }

    fn total(&self) -> u64 {
        self.total
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    fn test_server(requests: usize) -> (String, thread::JoinHandle<()>) {
        test_server_with(requests, |_| {})
    }

    fn test_server_with(
        requests: usize,
        before_response: impl Fn(&str) + Send + Sync + 'static,
    ) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind test server");
        let address = listener.local_addr().expect("read test server address");
        let thread = thread::spawn(move || {
            thread::scope(|scope| {
                let before_response = &before_response;
                for _ in 0..requests {
                    let (mut stream, _) = listener.accept().expect("accept request");
                    scope.spawn(move || {
                        use std::io::{BufRead, BufReader};
                        let mut lines = BufReader::new(&stream).lines();
                        let request = lines.next().unwrap().unwrap();
                        for line in lines {
                            if line.unwrap().is_empty() {
                                break;
                            }
                        }
                        let path = request.split_whitespace().nth(1).unwrap();
                        before_response(path);
                        let (status, body) = match path {
                            "/missing" => ("404 Not Found", ""),
                            "/second" => ("200 OK", "second"),
                            "/third" => ("200 OK", "third"),
                            _ => ("200 OK", "first"),
                        };
                        write!(
                            stream,
                            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        ).expect("write response");
                    });
                }
            });
        });
        (format!("http://{address}"), thread)
    }

    #[test]
    fn downloads_to_memory_and_runs_validation() {
        let (base_url, server) = test_server(1);
        let pool = DownloadPool::new();
        let id = pool.add_task(
            format!("{base_url}/first"),
            DownloadDestination::Memory,
            |result| result.as_bytes() == Some(b"first"),
        );
        let results = pool.download().expect("download should succeed");
        server.join().expect("server should finish");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].id, id);
        assert_eq!(results[0].as_bytes(), Some(b"first".as_slice()));
    }

    #[test]
    fn downloads_to_file_and_can_validate_file_bytes() {
        let (base_url, server) = test_server(1);
        let path = std::env::temp_dir().join(format!(
            "zephyr-download-test-{}-{}.bin",
            std::process::id(),
            std::sync::atomic::AtomicU64::new(0).fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let pool = DownloadPool::with_settings(DownloadSettings::default().with_chunk_size(2));
        pool.add_task_with_bytes_validator(format!("{base_url}/first"), &path, |bytes| {
            bytes == b"first"
        });
        let results = pool.download().expect("download should succeed");
        server.join().expect("server should finish");
        assert_eq!(results[0].path(), Some(path.as_path()));
        assert_eq!(
            fs::read(&path).expect("downloaded file should exist"),
            b"first"
        );
        let _ = fs::remove_file(path);
    }

    #[test]
    fn a_validator_can_enqueue_another_task() {
        let (base_url, server) = test_server(2);
        let pool = DownloadPool::new();
        let second_url = format!("{base_url}/second");
        let pool_for_validator = pool.clone();
        pool.add_task(
            format!("{base_url}/first"),
            DownloadDestination::Memory,
            move |_| {
                pool_for_validator
                    .add_task_without_validation(&second_url, DownloadDestination::Memory);
                true
            },
        );
        let results = pool.download().expect("both downloads should succeed");
        server.join().expect("server should finish");
        assert_eq!(results.len(), 2);
        assert_eq!(results[1].as_bytes(), Some(b"second".as_slice()));
    }

    #[test]
    fn download_drains_the_queue_before_reporting_the_first_error() {
        for parallelism in [1, 2] {
            let (base_url, server) = test_server(2);
            let pool =
                DownloadPool::with_settings(DownloadSettings::new().with_parallelism(parallelism));
            let completed = Arc::new(AtomicUsize::new(0));
            pool.add_memory_task(format!("{base_url}/missing"), |_| true);
            pool.add_memory_task("", |_| true);
            let count = Arc::clone(&completed);
            pool.add_memory_task(format!("{base_url}/first"), move |_| {
                count.fetch_add(1, Ordering::SeqCst);
            });

            assert!(matches!(
                pool.download(),
                Err(DownloadError::HttpStatus(404))
            ));
            assert_eq!(completed.load(Ordering::SeqCst), 1);
            assert_eq!(pool.pending_tasks(), 0);
            server.join().expect("server should finish");
        }
    }

    #[test]
    fn results_keep_successes_and_tasks_added_by_a_failing_validator() {
        let (base_url, server) = test_server(4);
        let pool = DownloadPool::with_settings(DownloadSettings::new().with_parallelism(2));
        let first = pool.add_memory_task(format!("{base_url}/first"), |_| true);
        let missing = pool.add_memory_task(format!("{base_url}/missing"), |_| true);
        let queue = pool.clone();
        let rejected = pool.add_memory_task(format!("{base_url}/first"), move |_| {
            queue.add_memory_task(format!("{base_url}/second"), |_| true);
            false
        });

        let results = pool.download_results();
        assert_eq!(results.len(), 4);
        assert_eq!(results[0].0, first);
        assert_eq!(
            results[0].1.as_ref().unwrap().as_bytes(),
            Some(b"first".as_slice())
        );
        assert_eq!(results[1].0, missing);
        assert!(matches!(results[1].1, Err(DownloadError::HttpStatus(404))));
        assert_eq!(results[2].0, rejected);
        assert!(matches!(results[2].1, Err(DownloadError::Validation(_))));
        assert_eq!(
            results[3].1.as_ref().unwrap().as_bytes(),
            Some(b"second".as_slice())
        );
        assert_eq!(pool.pending_tasks(), 0);
        server.join().expect("server should finish");
    }

    #[test]
    fn a_panicking_validator_only_fails_its_own_task() {
        for parallelism in [1, 2] {
            let (base_url, server) = test_server(3);
            let pool =
                DownloadPool::with_settings(DownloadSettings::new().with_parallelism(parallelism));
            pool.add_memory_task(format!("{base_url}/first"), |_| -> () {
                panic!("validator panicked");
            });
            pool.add_memory_task(format!("{base_url}/second"), |_| true);
            pool.add_memory_task(format!("{base_url}/first"), |_| true);

            let results = pool.download_results();
            assert_eq!(results.len(), 3);
            assert!(matches!(results[0].1, Err(DownloadError::WorkerPanic)));
            assert!(results[1].1.is_ok());
            assert!(results[2].1.is_ok());
            server.join().expect("server should finish");
        }
    }

    #[test]
    fn live_progress_is_scoped_to_one_download_and_leaves_the_queue_alone() {
        #[derive(Clone, Default)]
        struct Steps(Arc<Mutex<Vec<(String, u64, u64)>>>);
        impl Progress for Steps {
            fn update(&self, step: impl Step) {
                self.0.lock().unwrap().push((
                    step.name().into_owned(),
                    step.current(),
                    step.total(),
                ));
            }
        }

        let (base_url, server) = test_server(2);
        let steps = Steps::default();
        let pool = DownloadPool::with_settings_and_progress(
            DownloadSettings::new().with_chunk_size(2),
            steps.clone(),
        );
        let queued = pool.add_memory_task(format!("{base_url}/second"), |_| true);
        let handle =
            pool.download_with_progress(format!("{base_url}/first"), DownloadDestination::Memory);
        let id = handle.progress().id;
        let result = handle.wait().unwrap();

        assert_eq!(result.as_bytes(), Some(b"first".as_slice()));
        assert_eq!(result.id, id);
        assert_ne!(queued, result.id);
        assert_eq!(pool.pending_tasks(), 1);
        let updates = steps.0.lock().unwrap().clone();
        let name = format!("download {id}");
        assert!(updates.len() >= 3);
        assert!(
            updates
                .iter()
                .all(|(n, _, total)| n == &name && *total == 5)
        );
        assert!(updates[0].1 <= 2);
        assert_eq!(updates.last().unwrap().1, result.bytes_downloaded);
        assert_eq!(pool.download().unwrap()[0].id, queued);
        server.join().unwrap();
    }

    #[test]
    fn background_download_returns_request_errors_from_wait() {
        let (base_url, server) = test_server(1);
        let missing =
            download_with_progress(format!("{base_url}/missing"), DownloadDestination::Memory);
        let empty = download_with_progress("", DownloadDestination::Memory);
        assert!(matches!(
            missing.wait(),
            Err(DownloadError::HttpStatus(404))
        ));
        assert!(matches!(empty.wait(), Err(DownloadError::EmptyUrl)));
        server.join().unwrap();
    }

    #[test]
    fn progress_panic_does_not_leave_a_partial_file() {
        struct BrokenProgress;
        impl Progress for BrokenProgress {
            fn update(&self, _: impl Step) {
                panic!("progress receiver dropped");
            }
        }

        let (base_url, server) = test_server(1);
        let pool = DownloadPool::with_settings_and_progress(
            DownloadSettings::new().with_chunk_size(2),
            BrokenProgress,
        );
        let path = std::env::temp_dir().join(format!("zephyr-panic-{}.bin", std::process::id()));
        let result = pool
            .download_with_progress(format!("{base_url}/first"), &path)
            .wait();
        server.join().unwrap();
        assert!(matches!(result, Err(DownloadError::WorkerPanic)));
        assert!(!path.exists());
    }

    #[test]
    fn single_downloads_only_report_their_own_errors() {
        let (base_url, server) = test_server(3);
        let pool = DownloadPool::with_settings(DownloadSettings::new().with_parallelism(2));
        pool.add_memory_task("", |_| true);
        let bytes = pool
            .download_to_memory(format!("{base_url}/first"))
            .unwrap();
        assert_eq!(bytes, b"first");
        assert_eq!(pool.pending_tasks(), 0);

        let path =
            std::env::temp_dir().join(format!("zephyr-isolation-{}.bin", std::process::id()));
        pool.add_memory_task("", |_| true);
        let saved = pool
            .download_to_file(format!("{base_url}/second"), &path)
            .unwrap();
        assert_eq!(saved, path);
        assert_eq!(fs::read(&saved).unwrap(), b"second");
        fs::remove_file(saved).unwrap();

        pool.add_memory_task("", |_| true);
        assert!(matches!(
            pool.download_to_memory(format!("{base_url}/missing")),
            Err(DownloadError::HttpStatus(404))
        ));
        assert_eq!(pool.pending_tasks(), 0);
        server.join().expect("server should finish");
    }

    #[test]
    fn a_nested_download_cannot_consume_another_callers_result() {
        let (base_url, server) = test_server(3);
        let pool = DownloadPool::new();
        let nested = pool.clone();
        let missing = format!("{base_url}/missing");
        pool.add_memory_task(format!("{base_url}/first"), move |_| {
            matches!(
                nested.download_to_memory(missing),
                Err(DownloadError::HttpStatus(404))
            ) && nested.download_results().is_empty()
        });
        let second = pool.add_memory_task(format!("{base_url}/second"), |_| true);
        let results = pool.download().unwrap();
        assert_eq!(results.len(), 2);
        assert_eq!(results[1].id, second);
        assert_eq!(results[1].as_bytes(), Some(b"second".as_slice()));
        server.join().expect("server should finish");
    }

    #[test]
    fn a_file_creation_error_does_not_lose_the_next_response() {
        let (base_url, server) = test_server(2);
        let pool = DownloadPool::with_settings(DownloadSettings::new().with_parallelism(2));
        pool.add_file_task(format!("{base_url}/first"), std::env::temp_dir(), |_| true);
        pool.add_memory_task(format!("{base_url}/second"), |_| true);
        let results = pool.download_results();
        assert!(matches!(results[0].1, Err(DownloadError::Io(_))));
        assert_eq!(
            results[1].1.as_ref().unwrap().as_bytes(),
            Some(b"second".as_slice())
        );
        server.join().expect("server should finish");
    }

    #[test]
    fn a_slow_failure_does_not_hold_up_free_workers() {
        let (tx, rx) = std::sync::mpsc::channel();
        let rx = Mutex::new(rx);
        let (base_url, server) = test_server_with(3, move |path| match path {
            "/missing" => rx
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(3))
                .expect("third request should arrive before the first finishes"),
            "/third" => tx.send(()).unwrap(),
            _ => (),
        });
        let pool = DownloadPool::with_settings(DownloadSettings::new().with_parallelism(2));
        pool.add_memory_task(format!("{base_url}/missing"), |_| true);
        pool.add_memory_task(format!("{base_url}/second"), |_| true);
        pool.add_memory_task(format!("{base_url}/third"), |_| true);

        let results = pool.download_results();
        assert!(matches!(results[0].1, Err(DownloadError::HttpStatus(404))));
        assert!(results[1].1.is_ok());
        assert!(results[2].1.is_ok());
        server.join().expect("server should finish");
    }

    #[test]
    fn parallel_downloads_respect_worker_limit_and_keep_queue_order() {
        let peak = Arc::new(AtomicUsize::new(0));
        let server_peak = Arc::clone(&peak);
        let active = AtomicUsize::new(0);
        let (base_url, server) = test_server_with(3, move |_| {
            let current = active.fetch_add(1, Ordering::SeqCst) + 1;
            server_peak.fetch_max(current, Ordering::SeqCst);
            thread::sleep(Duration::from_millis(100));
            active.fetch_sub(1, Ordering::SeqCst);
        });
        let settings = DownloadSettings::default().with_parallelism(2);
        let pool = DownloadPool::with_settings(settings);
        let first = pool.add_memory_task(format!("{base_url}/first"), |_| true);
        let second = pool.add_memory_task(format!("{base_url}/second"), |_| true);
        let third = pool.add_memory_task(format!("{base_url}/third"), |_| true);

        let results = pool.download().expect("parallel downloads should succeed");
        server.join().expect("server should finish");

        assert_eq!(peak.load(Ordering::SeqCst), 2);
        assert_eq!(
            results.iter().map(|result| result.id).collect::<Vec<_>>(),
            vec![first, second, third]
        );
        assert_eq!(results[0].as_bytes(), Some(b"first".as_slice()));
        assert_eq!(results[1].as_bytes(), Some(b"second".as_slice()));
        assert_eq!(results[2].as_bytes(), Some(b"third".as_slice()));
    }

    #[test]
    fn zero_parallelism_is_normalized_to_one() {
        let (base_url, server) = test_server(1);
        let settings = DownloadSettings::default().with_parallelism(0);
        let pool = DownloadPool::with_settings(settings);

        assert_eq!(pool.inner.settings.parallelism, 1);
        pool.add_memory_task(format!("{base_url}/first"), |_| true);
        let results = pool.download().expect("zero parallelism should still work");
        server.join().expect("server should finish");
        assert_eq!(results.len(), 1);
    }
}
