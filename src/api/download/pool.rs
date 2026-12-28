use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use steppe::{NoProgress, Progress, VariableNameStep};

use super::error::DownloadError;
use super::settings::DownloadSettings;

/// Identifier assigned to a task when it is queued.
pub type DownloadTaskId = u64;

/// Where a queued response body should be stored.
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

struct DownloadTask {
    id: DownloadTaskId,
    url: String,
    destination: DownloadDestination,
    validator: Validator,
}

struct PoolInner<P> {
    agent: ureq::Agent,
    progress: P,
    settings: DownloadSettings,
    next_id: std::sync::atomic::AtomicU64,
    tasks: Mutex<VecDeque<DownloadTask>>,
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
                next_id: std::sync::atomic::AtomicU64::new(0),
                tasks: Mutex::new(VecDeque::new()),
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
        let id = self
            .inner
            .next_id
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let task = DownloadTask {
            id,
            url: url.into(),
            destination: destination.into(),
            validator: Box::new(move |result| validator(result).into_download_validation()),
        };
        self.inner
            .tasks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push_back(task);
        id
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
        self.inner
            .tasks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }

    pub fn clear(&self) {
        self.inner
            .tasks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
    }

    /// Run the queue synchronously. Tasks appended by a clone before the queue
    /// becomes empty are picked up by this call.
    pub fn download(&self) -> Result<Vec<DownloadResult>, DownloadError> {
        let mut completed = Vec::new();
        loop {
            let task = self
                .inner
                .tasks
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .pop_front();
            let Some(task) = task else { break };
            completed.push(self.download_task(task)?);
        }
        Ok(completed)
    }

    pub fn download_all(&self) -> Result<Vec<DownloadResult>, DownloadError> {
        self.download()
    }

    pub fn download_to_memory(&self, url: impl Into<String>) -> Result<Vec<u8>, DownloadError> {
        let id = self.add_task_without_validation(url, DownloadDestination::Memory);
        self.download()?
            .into_iter()
            .find(|result| result.id == id)
            .and_then(DownloadResult::into_bytes)
            .ok_or_else(|| DownloadError::validation("memory task produced no bytes"))
    }

    pub fn download_to_file(
        &self,
        url: impl Into<String>,
        path: impl Into<PathBuf>,
    ) -> Result<PathBuf, DownloadError> {
        let id = self.add_task_without_validation(url, path.into());
        self.download()?
            .into_iter()
            .find(|result| result.id == id)
            .and_then(|result| result.path().map(Path::to_path_buf))
            .ok_or_else(|| DownloadError::validation("file task produced no path"))
    }

    fn download_task(&self, task: DownloadTask) -> Result<DownloadResult, DownloadError> {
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
        let result = match task.destination {
            DownloadDestination::Memory => {
                let capacity = expected
                    .and_then(|length| usize::try_from(length).ok())
                    .unwrap_or(0);
                let mut bytes = Vec::with_capacity(capacity);
                let mut reader = response.body_mut().as_reader();
                let copied = copy_body(&mut reader, &mut bytes, self, task.id, expected)?;
                DownloadResult {
                    id: task.id,
                    url: task.url,
                    output: DownloadOutput::Memory(bytes),
                    bytes_downloaded: copied,
                }
            }
            DownloadDestination::File(path) => {
                if let Some(parent) = path
                    .parent()
                    .filter(|parent| !parent.as_os_str().is_empty())
                {
                    fs::create_dir_all(parent)?;
                }
                let mut file = File::create(&path)?;
                let copy_result = {
                    let mut reader = response.body_mut().as_reader();
                    copy_body(&mut reader, &mut file, self, task.id, expected)
                };
                if let Err(error) = copy_result {
                    let _ = fs::remove_file(&path);
                    return Err(error);
                }
                file.flush()?;
                DownloadResult {
                    id: task.id,
                    url: task.url,
                    output: DownloadOutput::File(path),
                    bytes_downloaded: copy_result.expect("copy result was checked above"),
                }
            }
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

fn normalize_settings(mut settings: DownloadSettings) -> DownloadSettings {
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

fn copy_body<R, W, P>(
    reader: &mut R,
    writer: &mut W,
    pool: &DownloadPool<P>,
    task_id: DownloadTaskId,
    expected: Option<u64>,
) -> Result<u64, DownloadError>
where
    R: Read,
    W: Write,
    P: Progress,
{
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
        pool.inner
            .progress
            .update(VariableNameStep::<DownloadProgressStep>::new(
                format!("download {task_id}"),
                copied,
                total,
            ));
    }
    if let Some(total) = expected {
        pool.inner
            .progress
            .update(VariableNameStep::<DownloadProgressStep>::new(
                format!("download {task_id}"),
                copied.min(total),
                total,
            ));
    }
    Ok(copied)
}

enum DownloadProgressStep {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    fn test_server(requests: usize) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind test server");
        let address = listener.local_addr().expect("read test server address");
        let thread = thread::spawn(move || {
            for _ in 0..requests {
                let (mut stream, _) = listener.accept().expect("accept request");
                let mut request = [0_u8; 1024];
                let _ = stream.read(&mut request).expect("read request");
                let request = String::from_utf8_lossy(&request);
                let body = if request.contains("/second") {
                    b"second".as_slice()
                } else {
                    b"first".as_slice()
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                stream
                    .write_all(response.as_bytes())
                    .expect("write headers");
                stream.write_all(body).expect("write body");
            }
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
}
