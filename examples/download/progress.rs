use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use indicatif::{MultiProgress, ProgressBar, ProgressDrawTarget, ProgressStyle};
use steppe::{Progress, Step};
use zephyr_core::api::download::{DownloadError, DownloadResult, DownloadTaskId};

#[derive(Clone)]
pub(super) struct DownloadBars {
    multi: MultiProgress,
    style: ProgressStyle,
    tasks: Arc<Mutex<HashMap<DownloadTaskId, ProgressBar>>>,
}

impl DownloadBars {
    pub(super) fn new() -> Self {
        Self {
            multi: MultiProgress::with_draw_target(ProgressDrawTarget::stdout()),
            style: ProgressStyle::with_template(
                "{prefix} [{wide_bar:.cyan/blue}] {percent:>3}% {binary_bytes}/{binary_total_bytes} \
                 {binary_bytes_per_sec} 剩余 {eta} {msg}",
            )
            .unwrap(),
            tasks: Arc::default(),
        }
    }

    fn bar(&self, id: DownloadTaskId, current: u64, total: u64) -> ProgressBar {
        let mut tasks = self.tasks.lock().unwrap();
        tasks
            .entry(id)
            .or_insert_with(|| {
                // 首块数据到达时才开始计时，避免把它计入瞬时速度。
                let bar = ProgressBar::with_draw_target(Some(total), ProgressDrawTarget::hidden());
                bar.set_position(current);
                bar.reset_eta();
                self.multi
                    .add(bar)
                    .with_style(self.style.clone())
                    .with_prefix(format!("任务 {:02}", id + 1))
            })
            .clone()
    }

    pub(super) fn println(&self, message: String) {
        self.multi.suspend(|| println!("{message}"));
    }

    pub(super) fn finish(
        &self,
        results: &[(DownloadTaskId, Result<DownloadResult, DownloadError>)],
    ) {
        let tasks = self.tasks.lock().unwrap();
        for (id, result) in results {
            let Some(bar) = tasks.get(id) else { continue };
            match result {
                // 没有 Content-Length 时，下载池不会上报最后一次完成进度。
                Ok(file) if !bar.is_finished() => {
                    bar.set_length(file.bytes_downloaded);
                    bar.finish();
                }
                Err(_) => bar.abandon_with_message("失败"),
                _ => {}
            }
        }
    }
}

impl Progress for DownloadBars {
    fn update(&self, step: impl Step) {
        let Some(id) = step
            .name()
            .strip_prefix("download ")
            .and_then(|s| s.parse().ok())
        else {
            return;
        };

        let current = step.current();
        let total = step.total();
        let bar = self.bar(id, current, total);

        // 最后一块数据和读取结束都可能上报 100%。
        if bar.is_finished() {
            return;
        }
        if bar.length() != Some(total) {
            bar.set_length(total);
        }
        if current == total {
            bar.finish();
        } else {
            bar.set_position(current);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use steppe::VariableNameStep;
    use zephyr_core::api::download::DownloadOutput;

    fn hidden_bars() -> DownloadBars {
        let bars = DownloadBars::new();
        bars.multi.set_draw_target(ProgressDrawTarget::hidden());
        bars
    }

    #[test]
    fn interleaved_updates_keep_independent_progress() {
        let bars = hidden_bars();
        let worker = bars.clone();
        worker.update(VariableNameStep::<()>::new("download 1", 2, 10));
        bars.update(VariableNameStep::<()>::new("download 0", 4, 10));
        for _ in 0..2 {
            worker.update(VariableNameStep::<()>::new("download 1", 10, 10));
        }

        let tasks = bars.tasks.lock().unwrap();
        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[&0].prefix(), "任务 01");
        assert_eq!(tasks[&0].position(), 4);
        assert_eq!(tasks[&0].per_sec(), 0.0);
        assert!(!tasks[&0].is_finished());
        assert_eq!(tasks[&1].prefix(), "任务 02");
        assert_eq!(tasks[&1].position(), 10);
        assert!(tasks[&1].is_finished());
    }

    #[test]
    fn results_finish_unknown_lengths_and_preserve_partial_progress_on_error() {
        let bars = hidden_bars();
        bars.update(VariableNameStep::<()>::new("download 0", 2, 3));
        bars.update(VariableNameStep::<()>::new("download 0", 5, 6));
        bars.update(VariableNameStep::<()>::new("download 1", 3, 10));
        let file = DownloadResult {
            id: 0,
            url: crate::SMALL_URL.into(),
            output: DownloadOutput::Memory(vec![0; 5]),
            bytes_downloaded: 5,
        };
        bars.finish(&[(0, Ok(file)), (1, Err(DownloadError::WorkerPanic))]);

        let tasks = bars.tasks.lock().unwrap();
        assert_eq!(tasks[&0].length(), Some(5));
        assert_eq!(tasks[&0].position(), 5);
        assert!(tasks[&0].is_finished());
        assert_eq!(tasks[&1].position(), 3);
        assert_eq!(tasks[&1].message(), "失败");
        assert!(tasks[&1].is_finished());
    }
}
