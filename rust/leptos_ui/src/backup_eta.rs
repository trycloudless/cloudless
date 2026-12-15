//! Time-left estimate and rate of a running backup (POLISH-1), as a pure
//! reducer so it can be tested on replayed series without a browser.
//!
//! Time is passed in as data (milliseconds since any fixed origin, e.g.
//! `js_sys::Date::now()`): wasm has no `std::time::Instant`, and tests replay
//! exact series.
//!
//! **Unit: bytes, not files.** A folder mixes a few big files with many small
//! ones, so files per second swings wildly (a 4 GB video holds the count still
//! for minutes, then a burst of thumbnails races ahead). Source bytes processed
//! is the same base as the overall progress bar, moves while a big file is
//! read, and the remaining work in bytes is known up front (`total_bytes`).
//!
//! **Smoothing:** a time-weighted exponential moving average of the byte rate
//! with a 20 s time constant, so work older than 60 s weighs under 5 %
//! (e^-3). Each sample's weight follows the real time since the previous one,
//! so uneven tick spacing does not bias the rate.
//!
//! **When it shows:** only after [`MIN_ELAPSED_MS`] of running and
//! [`MIN_FILES_DONE`] finished files; never when the rate is 0, the total is
//! unknown, or the run is finishing (every byte or every file processed). The
//! shown text changes at most every [`UPDATE_EVERY_MS`]; hiding is immediate.

/// Running time before an estimate is shown (the first seconds are dominated by
/// counting files and warming up).
pub const MIN_ELAPSED_MS: f64 = 20_000.0;
/// Finished files before an estimate is shown.
pub const MIN_FILES_DONE: usize = 5;
/// The shown text changes at most this often, so it does not flicker.
pub const UPDATE_EVERY_MS: f64 = 5_000.0;
/// Time constant of the moving average: samples 60 s old weigh e^-3 (< 5 %).
pub const EMA_TAU_MS: f64 = 20_000.0;
/// Estimates above this read "more than 24 hours left".
pub const MAX_ETA_SECS: f64 = 24.0 * 3600.0;
/// A smoothed rate below this (bytes per second) counts as stalled (0).
const MIN_RATE_BYTES_PER_SEC: f64 = 1.0;

/// One observation of the running backup.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EtaSample {
    /// Milliseconds since a fixed origin; must not go backwards (a sample that
    /// does is ignored).
    pub now_ms: f64,
    /// Source bytes processed so far (`BackupProgress::processed_bytes`).
    pub processed_bytes: u64,
    /// Source bytes of the whole run (`BackupProgress::total_bytes`); 0 = unknown.
    pub total_bytes: u64,
    /// Finished files (completed + failed).
    pub files_done: usize,
    /// Files of the whole run; 0 = still counting.
    pub total_files: usize,
}

/// What the card shows: the time-left and rate texts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EtaDisplay {
    /// "about 3 min left", "less than a minute left", "more than 24 hours left".
    pub time_left: String,
    /// "12.4 MB/s".
    pub rate: String,
}

/// State of the estimator for one run. Reset it (or make a new one) when a new
/// run starts; [`EtaEstimator::observe`] also resets itself when the processed
/// bytes go down, which only happens on a new run.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EtaEstimator {
    /// Time of the first sample of the run.
    started_ms: Option<f64>,
    /// Previous sample (time, processed bytes).
    last: Option<(f64, u64)>,
    /// Smoothed rate in bytes per second; `None` until two samples were seen.
    rate: Option<f64>,
    /// What is shown now and when it was last changed.
    shown: Option<EtaDisplay>,
    shown_at_ms: Option<f64>,
}

impl EtaEstimator {
    /// A fresh estimator (nothing seen yet).
    pub fn new() -> Self {
        Self::default()
    }

    /// The smoothed rate in bytes per second, if known (for tests and logs).
    pub fn rate_bytes_per_sec(&self) -> Option<f64> {
        self.rate
    }

    /// Feeds one sample and returns what to show (`None` = show nothing).
    /// Pure apart from `self`: the same series always gives the same output.
    pub fn observe(&mut self, s: EtaSample) -> Option<EtaDisplay> {
        // A new run (bytes went down) starts the estimate over.
        if let Some((_, last_bytes)) = self.last
            && s.processed_bytes < last_bytes
        {
            *self = Self::default();
        }
        // Time must move forward; a backwards or repeated time only refreshes
        // the visibility checks below with the old rate.
        match self.last {
            None => {
                self.started_ms = Some(s.now_ms);
                self.last = Some((s.now_ms, s.processed_bytes));
            }
            Some((last_ms, last_bytes)) if s.now_ms > last_ms => {
                let dt_ms = s.now_ms - last_ms;
                let instant = (s.processed_bytes - last_bytes) as f64 / (dt_ms / 1000.0);
                let alpha = 1.0 - (-dt_ms / EMA_TAU_MS).exp();
                self.rate = Some(match self.rate {
                    None => instant,
                    Some(prev) => prev + alpha * (instant - prev),
                });
                self.last = Some((s.now_ms, s.processed_bytes));
            }
            Some(_) => {}
        }

        let Some(target) = self.target(&s) else {
            // Hiding is immediate (finishing, stalled, too early).
            self.shown = None;
            self.shown_at_ms = None;
            return None;
        };
        let due = match self.shown_at_ms {
            None => true,
            Some(at) => s.now_ms - at >= UPDATE_EVERY_MS,
        };
        if due || self.shown.is_none() {
            self.shown = Some(target);
            self.shown_at_ms = Some(s.now_ms);
        }
        self.shown.clone()
    }

    /// What would be shown for `s` with the current rate, ignoring the update
    /// throttle. `None` when the estimate must stay hidden.
    fn target(&self, s: &EtaSample) -> Option<EtaDisplay> {
        let started = self.started_ms?;
        if s.now_ms - started < MIN_ELAPSED_MS || s.files_done < MIN_FILES_DONE {
            return None;
        }
        // Unknown totals or a run that is finishing: no estimate.
        if s.total_bytes == 0 || s.total_files == 0 {
            return None;
        }
        if s.processed_bytes >= s.total_bytes || s.files_done >= s.total_files {
            return None;
        }
        let rate = self.rate.filter(|r| r.is_finite())?;
        if rate < MIN_RATE_BYTES_PER_SEC {
            return None;
        }
        let remaining = (s.total_bytes - s.processed_bytes) as f64;
        let secs = remaining / rate;
        Some(EtaDisplay {
            time_left: time_left_label(secs),
            rate: rate_label(rate),
        })
    }
}

/// Honest, rounded time left for `secs` seconds:
/// - under 60 s: "less than a minute left";
/// - under 1 hour: "about N min left" (nearest minute, at least 1);
/// - 1 to 3 hours: nearest 15 minutes, "about 1 hour 15 min left";
/// - 3 to 24 hours: nearest hour, "about 5 hours left";
/// - above 24 hours (or not a finite number): "more than 24 hours left".
///
/// Never negative: a negative input reads "less than a minute left".
pub fn time_left_label(secs: f64) -> String {
    if !secs.is_finite() || secs > MAX_ETA_SECS {
        return "more than 24 hours left".to_string();
    }
    if secs < 60.0 {
        return "less than a minute left".to_string();
    }
    let minutes = (secs / 60.0).round().max(1.0) as u64;
    if minutes < 60 {
        return format!("about {minutes} min left");
    }
    if secs < 3.0 * 3600.0 {
        let quarters = (secs / 900.0).round() as u64;
        let hours = quarters / 4;
        let rest_min = (quarters % 4) * 15;
        let hour_word = if hours == 1 { "hour" } else { "hours" };
        return if rest_min == 0 {
            format!("about {hours} {hour_word} left")
        } else {
            format!("about {hours} {hour_word} {rest_min} min left")
        };
    }
    let hours = (secs / 3600.0).round() as u64;
    if hours >= 24 {
        return "about 24 hours left".to_string();
    }
    format!("about {hours} hours left")
}

/// "12.4 MB/s" for a rate in bytes per second (rounded down to whole bytes).
pub fn rate_label(bytes_per_sec: f64) -> String {
    let whole = if bytes_per_sec.is_finite() && bytes_per_sec > 0.0 {
        bytes_per_sec as u64
    } else {
        0
    };
    format!("{}/s", shared_ui::utils::format_bytes(whole))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One MiB, the unit `format_bytes` calls "MB".
    const MB: u64 = 1024 * 1024;

    /// Replays `(seconds, processed bytes, files done)` points of one run with
    /// the given totals and returns what was shown after each point.
    fn replay(
        points: &[(f64, u64, usize)],
        total_bytes: u64,
        total_files: usize,
    ) -> Vec<Option<EtaDisplay>> {
        let mut est = EtaEstimator::new();
        points
            .iter()
            .map(|&(t, bytes, files)| {
                est.observe(EtaSample {
                    now_ms: t * 1000.0,
                    processed_bytes: bytes,
                    total_bytes,
                    files_done: files,
                    total_files,
                })
            })
            .collect()
    }

    /// A steady 1 MB/s run: one point per second, one file per second.
    fn steady(until_s: u64) -> Vec<(f64, u64, usize)> {
        (0..=until_s)
            .map(|t| (t as f64, t * MB, t as usize))
            .collect()
    }

    /// No shown text may ever contain NaN, inf or a minus sign.
    fn assert_sane(out: &[Option<EtaDisplay>]) {
        for d in out.iter().flatten() {
            for text in [&d.time_left, &d.rate] {
                let lower = text.to_lowercase();
                assert!(!lower.contains("nan"), "{text}");
                assert!(!lower.contains("inf"), "{text}");
                assert!(!text.contains('-'), "{text}");
            }
        }
    }

    /// Steady 1 MB/s with 600 MB to do: after 120 s, 480 MB are left, so about
    /// 8 min; the rate reads 1.0 MB/s.
    #[test]
    fn steady_rate_gives_a_steady_estimate() {
        let out = replay(&steady(120), 600 * MB, 600);
        assert_sane(&out);
        let last = out.last().cloned().flatten().expect("shown after 120 s");
        assert_eq!(last.time_left, "about 8 min left");
        assert_eq!(last.rate, "1.0 MB/s");
    }

    /// The start of the job is hidden: before 20 s, and before 5 files, even
    /// when the rate is known.
    #[test]
    fn hidden_at_the_start_of_the_job() {
        let out = replay(&steady(19), 600 * MB, 600);
        assert!(out.iter().all(Option::is_none), "nothing before 20 s");

        // 30 s of bytes but only 4 files finished (one big file): still hidden.
        let points: Vec<_> = (0..=30).map(|t| (t as f64, t * MB, 4)).collect();
        let out = replay(&points, 600 * MB, 600);
        assert!(out.iter().all(Option::is_none), "nothing before 5 files");

        // Unknown total (still counting): hidden.
        let out = replay(&steady(60), 0, 0);
        assert!(out.iter().all(Option::is_none), "nothing while counting");
    }

    /// The end of the job is hidden: once every byte or every file is
    /// processed, the estimate goes away at once (no 5 s delay).
    #[test]
    fn hidden_at_the_end_of_the_job() {
        let mut points = steady(99);
        points.push((100.0, 100 * MB, 99)); // every byte processed
        let out = replay(&points, 100 * MB, 100);
        assert!(out[98].is_some(), "shown just before the end");
        assert!(out[100].is_none(), "hidden when all bytes are processed");

        let mut points = steady(50);
        points.push((50.5, 51 * MB, 100)); // every file finished
        let out = replay(&points, 1000 * MB, 100);
        assert!(out.last().cloned().flatten().is_none());
    }

    /// A big file in the middle (bytes still move, no file finishes for a
    /// minute) keeps the estimate, because the unit is bytes.
    #[test]
    fn big_file_in_the_middle_keeps_the_estimate() {
        let mut points = steady(60);
        // 60..120 s: one 60 MB file read at the same 1 MB/s, files stay at 60.
        for t in 61..=120u64 {
            points.push((t as f64, t * MB, 60));
        }
        let out = replay(&points, 600 * MB, 300);
        assert_sane(&out);
        let last = out.last().cloned().flatten().expect("still shown");
        assert_eq!(last.time_left, "about 8 min left");
    }

    /// A stall: no bytes for two minutes. The smoothed rate decays, the
    /// estimate grows, and it finally reads "more than 24 hours left" or hides
    /// (rate 0); it never shows a negative, NaN or infinite value.
    #[test]
    fn a_stall_grows_the_estimate_and_never_goes_wild() {
        let mut points = steady(60);
        for t in 61..=600u64 {
            points.push((t as f64, 60 * MB, 60));
        }
        let out = replay(&points, 600 * MB, 600);
        assert_sane(&out);
        let at_60 = out[60].clone().expect("shown before the stall");
        assert_eq!(at_60.time_left, "about 9 min left");
        let at_120 = out[120].clone().expect("shown 60 s into the stall");
        assert_ne!(at_120.time_left, at_60.time_left, "estimate grew");
        // After nine minutes of stall the rate has decayed to almost nothing.
        let end = out.last().cloned().flatten();
        assert!(
            end.as_ref()
                .is_none_or(|d| d.time_left == "more than 24 hours left"),
            "{end:?}"
        );
    }

    /// The text changes at most every 5 s even when the rate moves.
    #[test]
    fn updates_at_most_every_five_seconds() {
        // Speeding up: the rate rises every second.
        let points: Vec<_> = (0..=60u64)
            .map(|t| (t as f64, t * t * MB / 10, t as usize))
            .collect();
        let out = replay(&points, 10_000 * MB, 1000);
        let mut last_change: Option<(usize, EtaDisplay)> = None;
        for (i, d) in out.iter().enumerate() {
            if let Some(d) = d {
                match &last_change {
                    Some((at, prev)) if prev != d => {
                        assert!(i - at >= 5, "changed after {} s", i - at);
                        last_change = Some((i, d.clone()));
                    }
                    None => last_change = Some((i, d.clone())),
                    _ => {}
                }
            }
        }
        assert!(last_change.is_some());
    }

    /// Bytes going down means a new run: the estimator starts over (hidden for
    /// the first 20 s of the new run).
    #[test]
    fn a_new_run_starts_over() {
        let mut est = EtaEstimator::new();
        for &(t, b, f) in &steady(60) {
            est.observe(EtaSample {
                now_ms: t * 1000.0,
                processed_bytes: b,
                total_bytes: 600 * MB,
                files_done: f,
                total_files: 600,
            });
        }
        let shown = est.observe(EtaSample {
            now_ms: 61_000.0,
            processed_bytes: 0,
            total_bytes: 600 * MB,
            files_done: 0,
            total_files: 600,
        });
        assert!(shown.is_none());
        assert!(est.rate_bytes_per_sec().is_none());
    }

    /// A sample whose time goes backwards does not produce a negative or
    /// infinite rate.
    #[test]
    fn time_going_backwards_is_ignored() {
        let mut points = steady(40);
        points.push((39.0, 41 * MB, 41));
        points.push((39.0, 41 * MB, 41));
        let out = replay(&points, 600 * MB, 600);
        assert_sane(&out);
    }

    /// Rounding of the time-left label at every boundary.
    #[test]
    fn time_left_rounding() {
        assert_eq!(time_left_label(-5.0), "less than a minute left");
        assert_eq!(time_left_label(0.0), "less than a minute left");
        assert_eq!(time_left_label(59.0), "less than a minute left");
        assert_eq!(time_left_label(60.0), "about 1 min left");
        assert_eq!(time_left_label(89.0), "about 1 min left");
        assert_eq!(time_left_label(150.0), "about 3 min left");
        assert_eq!(time_left_label(59.0 * 60.0), "about 59 min left");
        assert_eq!(time_left_label(3570.0), "about 1 hour left");
        assert_eq!(
            time_left_label(3600.0 + 20.0 * 60.0),
            "about 1 hour 15 min left"
        );
        assert_eq!(time_left_label(2.5 * 3600.0), "about 2 hours 30 min left");
        assert_eq!(time_left_label(5.4 * 3600.0), "about 5 hours left");
        assert_eq!(time_left_label(23.9 * 3600.0), "about 24 hours left");
        assert_eq!(
            time_left_label(MAX_ETA_SECS + 1.0),
            "more than 24 hours left"
        );
        assert_eq!(time_left_label(f64::INFINITY), "more than 24 hours left");
        assert_eq!(time_left_label(f64::NAN), "more than 24 hours left");
    }

    /// The rate label uses the shared byte format and never shows NaN.
    #[test]
    fn rate_label_formats() {
        assert_eq!(rate_label(f64::NAN), rate_label(0.0));
        assert!(rate_label(1_500_000.0).ends_with("/s"));
        assert!(!rate_label(-3.0).contains('-'));
    }
}
