use std::io::{self, IsTerminal, Write};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use steppe::{Progress, Step};

use super::MIB;

// 这个同步队列一次只下载一个文件，每次切换任务时重新计时。
pub(super) struct DownloadBars {
    terminal: bool,
    bar: Mutex<Bar>,
}

impl DownloadBars {
    pub(super) fn new() -> Self {
        Self {
            terminal: io::stdout().is_terminal(),
            bar: Mutex::default(),
        }
    }
}

#[derive(Default)]
struct Bar {
    completed: usize,
    first_chunk: Option<(Instant, u64)>,
    next_draw: Option<(Instant, u64)>,
    last_finished: String,
}

impl Progress for DownloadBars {
    fn update(&self, step: impl Step) {
        let mut bar = self.bar.lock().unwrap();
        let interval = if self.terminal {
            Duration::from_millis(50)
        } else {
            Duration::from_millis(500)
        };
        let Some(line) = bar.update(&step, Instant::now(), interval) else {
            return;
        };

        let mut out = io::stdout().lock();
        let prefix = if self.terminal { "\r" } else { "" };
        if self.terminal && step.current() < step.total() {
            let _ = write!(out, "{prefix}{line}").and_then(|_| out.flush());
        } else {
            let _ = writeln!(out, "{prefix}{line}");
        }
    }
}

impl Bar {
    fn update(&mut self, step: &impl Step, now: Instant, interval: Duration) -> Option<String> {
        let current = step.current();
        let total = step.total();
        let done = current == total;
        // 最后一块数据和读取结束都可能上报 100%，只保留一次。
        if done {
            let name = step.name();
            if self.last_finished == name {
                return None;
            }
            self.last_finished = name.into_owned();
        } else if let Some((deadline, bytes)) = self.next_draw
            && now < deadline
            && current < bytes
        {
            return None;
        }

        // 从首块数据开始计算本文件的平均速度，排除建立连接的耗时。
        let (start, initial) = *self.first_chunk.get_or_insert((now, current));
        let elapsed = now.duration_since(start).as_secs_f64();
        let rate = if elapsed > 0.0 {
            (current - initial) as f64 / elapsed
        } else {
            0.0
        };
        let line = progress_line(self.completed + 1, current, total, rate);
        if done {
            self.completed += 1;
            self.first_chunk = None;
            self.next_draw = None;
        } else {
            // 小文件可能在一个刷新周期内传完，进度每增加 25% 也刷新一次。
            self.next_draw = Some((now + interval, current + total / 4));
        }
        Some(line)
    }
}

fn progress_line(number: usize, current: u64, total: u64, rate: f64) -> String {
    let ratio = current as f64 / total.max(1) as f64;
    let filled = (ratio * 16.0) as usize;
    let bar = "#".repeat(filled);
    let percent = (ratio * 100.0) as u64;
    let downloaded = current as f64 / MIB as f64;
    let size = total as f64 / MIB as f64;
    let speed = if rate > 0.0 {
        format!("{:.2}", rate / MIB as f64)
    } else {
        "--".to_owned()
    };
    let remaining = if current == total {
        "0.00s".to_owned()
    } else if rate > 0.0 {
        let seconds = (total - current) as f64 / rate;
        if seconds < 0.01 {
            "<0.01s".to_owned()
        } else {
            format!("{seconds:.2}s")
        }
    } else {
        "--".to_owned()
    };
    format!(
        "任务 {number:02} [{bar:<16}] {percent:3}% {downloaded:5.2}/{size:5.2} MiB  {speed:>7} MiB/s  剩余 {remaining:>8}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use steppe::VariableNameStep;

    #[test]
    fn measures_from_first_chunk_and_resets_for_next_file() {
        let mut bar = Bar::default();
        let start = Instant::now();
        let mut draw = |name, mib, ms| {
            let step = VariableNameStep::<()>::new(name, mib * MIB, 10 * MIB);
            bar.update(
                &step,
                start + Duration::from_millis(ms),
                Duration::from_millis(50),
            )
        };

        let first = draw("first", 1, 0).unwrap();
        assert!(first.contains("-- MiB/s"));
        assert!(draw("first", 2, 10).is_none());
        let half = draw("first", 5, 2000).unwrap();
        assert!(half.contains("[########        ]  50%"));
        assert!(half.contains("5.00/10.00 MiB"));
        assert!(half.contains("2.00 MiB/s"));
        assert!(half.ends_with("2.50s"));

        let last = draw("first", 10, 2010).unwrap();
        assert!(last.contains("100%"));
        assert!(last.ends_with("0.00s"));
        assert!(draw("first", 10, 2011).is_none());
        let next = draw("second", 1, 2012).unwrap();
        assert!(next.starts_with("任务 02"));
        assert!(next.contains("-- MiB/s"));
        let fast = draw("second", 6, 2017).unwrap();
        assert!(fast.contains("60%"));
        assert!(fast.ends_with("<0.01s"));
    }
}
