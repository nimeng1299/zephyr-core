use std::io;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use steppe::{Progress, Step};

use super::error::DownloadError;
use super::pool::{DownloadResult, DownloadTaskId, catch_worker_panic};

/// A background download. Dropping the handle detaches the worker, so the
/// transfer continues but its result is discarded.
#[must_use = "use progress() to monitor the download or wait() to get its result"]
pub struct DownloadHandle {
    tracker: Arc<ProgressTracker>,
    worker: io::Result<JoinHandle<Result<DownloadResult, DownloadError>>>,
}

impl DownloadHandle {
    pub(super) fn start(
        id: DownloadTaskId,
        run: impl FnOnce(&ProgressTracker) -> Result<DownloadResult, DownloadError> + Send + 'static,
    ) -> Self {
        let tracker = Arc::new(ProgressTracker::new(id));
        let progress = Arc::clone(&tracker);
        let worker = thread::Builder::new().spawn(move || {
            let result = catch_worker_panic(|| run(&progress));
            progress.finish(result.is_ok());
            result
        });
        if worker.is_err() {
            tracker.finish(false);
        }
        Self { tracker, worker }
    }

    /// Read the latest snapshot without waiting for the next network read.
    pub fn progress(&self) -> DownloadProgress {
        self.tracker.lock().snapshot()
    }

    /// True after either success or failure.
    pub fn is_finished(&self) -> bool {
        self.tracker.lock().progress.status.is_finished()
    }

    /// Wait for the worker and take its output or error, including any
    /// error starting the worker thread.
    pub fn wait(self) -> Result<DownloadResult, DownloadError> {
        self.worker?
            .join()
            .unwrap_or(Err(DownloadError::WorkerPanic))
    }
}

/// Current phase of a background download.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DownloadStatus {
    Connecting,
    Downloading,
    Completed,
    Failed,
}

impl DownloadStatus {
    pub fn is_finished(self) -> bool {
        matches!(self, Self::Completed | Self::Failed)
    }
}

/// A snapshot of one response body as it is written to memory or a file.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DownloadProgress {
    /// Matches the ID of the returned [`DownloadResult`].
    pub id: DownloadTaskId,
    /// Number of bytes successfully written to the destination.
    pub bytes_downloaded: u64,
    /// Decoded body length, if known. Stays `None` for chunked responses.
    pub total_bytes: Option<u64>,
    /// Recent transfer rate in bytes per second, initially zero.
    pub bytes_per_second: f64,
    /// Time since the download started, frozen when the worker finishes.
    pub elapsed: Duration,
    pub status: DownloadStatus,
}

impl DownloadProgress {
    /// Percentage from 0 to 100, or `None` when the total size is unknown.
    pub fn percent(&self) -> Option<f64> {
        let total = self.total_bytes?;
        if total == 0 {
            return Some(if self.status == DownloadStatus::Completed {
                100.0
            } else {
                0.0
            });
        }
        Some(self.bytes_downloaded.min(total) as f64 / total as f64 * 100.0)
    }

    /// Estimated remaining time when both size and speed are available.
    pub fn eta(&self) -> Option<Duration> {
        match self.status {
            DownloadStatus::Completed => return Some(Duration::ZERO),
            DownloadStatus::Downloading if self.bytes_per_second > 0.0 => {}
            _ => return None,
        }
        let remaining = self.total_bytes?.saturating_sub(self.bytes_downloaded);
        Duration::try_from_secs_f64(remaining as f64 / self.bytes_per_second).ok()
    }
}

pub(super) struct ProgressTracker(Mutex<Transfer>);

struct Transfer {
    started: Instant,
    progress: DownloadProgress,
    speed: TransferSpeed,
}

impl Transfer {
    fn snapshot(&self) -> DownloadProgress {
        let mut p = self.progress;
        if !p.status.is_finished() {
            p.elapsed = self.started.elapsed();
            p.bytes_per_second = self.speed.rate(p.elapsed, p.bytes_downloaded);
        }
        p
    }
}

impl ProgressTracker {
    fn new(id: DownloadTaskId) -> Self {
        Self(Mutex::new(Transfer {
            started: Instant::now(),
            progress: DownloadProgress {
                id,
                total_bytes: None,
                bytes_downloaded: 0,
                bytes_per_second: 0.0,
                elapsed: Duration::ZERO,
                status: DownloadStatus::Connecting,
            },
            speed: TransferSpeed::default(),
        }))
    }

    fn lock(&self) -> MutexGuard<'_, Transfer> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    // Step::total must be numeric even when the response length is unknown.
    pub(super) fn begin_body(&self, total_bytes: Option<u64>) {
        let mut transfer = self.lock();
        transfer.progress.total_bytes = total_bytes;
        transfer.progress.status = DownloadStatus::Downloading;
    }

    fn finish(&self, success: bool) {
        let mut transfer = self.lock();
        transfer.progress = transfer.snapshot();
        transfer.progress.status = if success {
            DownloadStatus::Completed
        } else {
            DownloadStatus::Failed
        };
    }
}

impl Progress for ProgressTracker {
    fn update(&self, step: impl Step) {
        let bytes = step.current();
        let mut transfer = self.lock();
        let elapsed = transfer.started.elapsed();
        transfer.speed.record(elapsed, bytes);
        transfer.progress.bytes_downloaded = bytes;
    }
}

// Keep two half-second checkpoints so a new sample never resets the
// measurement interval to zero, even when chunks arrive in bursts.
#[derive(Default)]
struct TransferSpeed {
    start: (Duration, u64),
    checkpoint: (Duration, u64),
}

impl TransferSpeed {
    fn record(&mut self, elapsed: Duration, bytes: u64) {
        if elapsed - self.checkpoint.0 >= Duration::from_millis(500) {
            self.start = self.checkpoint;
            self.checkpoint = (elapsed, bytes);
        }
    }

    fn rate(&self, elapsed: Duration, bytes: u64) -> f64 {
        let (start, previous) = self.start;
        if elapsed == start {
            return 0.0;
        }
        (bytes - previous) as f64 / (elapsed - start).as_secs_f64()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_follows_recent_transfers_and_handles_zero_elapsed_time() {
        let mut speed = TransferSpeed::default();
        assert_eq!(speed.rate(Duration::ZERO, 1), 0.0);
        speed.record(Duration::from_millis(500), 100);
        assert_eq!(speed.rate(Duration::from_millis(500), 100), 200.0);
        speed.record(Duration::from_secs(1), 120);
        assert_eq!(speed.rate(Duration::from_secs(1), 120), 40.0);
        speed.record(Duration::from_secs(3), 130);
        assert_eq!(speed.rate(Duration::from_secs(3), 130), 5.0);
    }

    #[test]
    fn partial_progress_uses_the_remaining_bytes_for_eta() {
        let mut progress = DownloadProgress {
            id: 0,
            bytes_downloaded: 25,
            total_bytes: Some(100),
            bytes_per_second: 50.0,
            elapsed: Duration::from_millis(500),
            status: DownloadStatus::Downloading,
        };
        assert_eq!(progress.percent(), Some(25.0));
        assert_eq!(progress.eta(), Some(Duration::from_millis(1500)));
        progress.total_bytes = None;
        assert_eq!(progress.percent(), None);
        assert_eq!(progress.eta(), None);
    }
}
