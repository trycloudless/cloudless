//! Test-only capture of tracing output, for tests that check what the app log
//! would contain (how many lines per file, at which level, with which fields).
//!
//! Records every event and every span creation. In the app, tracing reaches
//! the log file through the `log` bridge, which writes one line per event and
//! one line per span creation at the span's level, so both count as lines.
//!
//! Install with [`LogCapture::install`] inside a current-thread `#[tokio::test]`:
//! the guard routes the thread's tracing output to this capture, so tasks
//! spawned on that runtime are captured too.
//!
//! # Why one process-wide dispatcher, not `set_default` per test
//!
//! tracing caches each callsite's interest globally, the first time any thread
//! hits it. While at most one dispatcher is registered, tracing-core computes
//! that interest from the *hitting thread's* default dispatcher, without a
//! lock. With a per-test `set_default`, a test that captures is often the only
//! dispatcher alive, so another test thread (with no subscriber) that hits
//! `backup_file`'s span first caches it as "never", and the capturing test
//! then loses the span. That made the log-volume tests fail at random. Here a
//! single global router dispatcher is installed once, so every thread has the
//! same subscriber, every callsite is cached as "always", and the router sends
//! each line to the capture installed on the current thread (if any).

use std::{
    cell::RefCell,
    fmt::Write as _,
    marker::PhantomData,
    sync::{Arc, Mutex, OnceLock},
};

use tracing::{
    Level, Metadata, Subscriber,
    field::{Field, Visit},
    level_filters::LevelFilter,
    span,
    subscriber::Interest,
};
use tracing_subscriber::{
    layer::{Context, Layer, SubscriberExt},
    registry::Registry,
};

/// One captured event or span creation.
#[derive(Debug, Clone)]
pub(crate) struct CapturedLine {
    pub level: Level,
    pub target: String,
    /// The event's message, or the span's name.
    pub message: String,
    /// Every other field as `name=value`, space separated.
    pub fields: String,
    pub is_span: bool,
}

impl CapturedLine {
    /// True for INFO, WARN and ERROR (tracing orders levels by verbosity,
    /// so "at least as severe as INFO" is `<= INFO`).
    pub fn is_info_or_above(&self) -> bool {
        self.level <= Level::INFO
    }

    /// True for DEBUG and every more severe level (not TRACE).
    pub fn is_debug_or_above(&self) -> bool {
        self.level <= Level::DEBUG
    }
}

/// The lines one test captured. Cheap to clone; clones share the same lines.
#[derive(Clone, Default)]
pub(crate) struct LogCapture {
    lines: Arc<Mutex<Vec<CapturedLine>>>,
}

thread_local! {
    /// The capture that receives this thread's tracing output, if any.
    static ACTIVE: RefCell<Option<LogCapture>> = const { RefCell::new(None) };
}

/// Set once the router is the process-wide default dispatcher.
static ROUTER_INSTALLED: OnceLock<()> = OnceLock::new();

/// Makes the [`CaptureRouter`] the global default dispatcher, once per process.
///
/// Panics if another global subscriber was set first: captures would then be
/// silently empty, and the tests must fail loudly instead.
fn install_router_once() {
    ROUTER_INSTALLED.get_or_init(|| {
        tracing::subscriber::set_global_default(Registry::default().with(CaptureRouter))
            .expect("test_log_capture must own the global tracing subscriber in this test binary");
    });
}

/// Restores the thread's previous capture when dropped. Not `Send`: the
/// capture is per thread, so the guard must drop on the thread that made it.
pub(crate) struct CaptureGuard {
    previous: Option<LogCapture>,
    _not_send: PhantomData<*const ()>,
}

impl Drop for CaptureGuard {
    fn drop(&mut self) {
        let previous = self.previous.take();
        ACTIVE.with(|active| *active.borrow_mut() = previous);
    }
}

impl LogCapture {
    /// Routes this thread's tracing output to this capture until the guard drops.
    ///
    /// Installs the process-wide router on first use, then rebuilds the
    /// callsite interest cache, so a callsite cached as "never" before the
    /// router existed (hit by another test with no subscriber) is enabled again.
    pub fn install(&self) -> CaptureGuard {
        install_router_once();
        tracing::callsite::rebuild_interest_cache();
        let previous = ACTIVE.with(|active| active.borrow_mut().replace(self.clone()));
        CaptureGuard {
            previous,
            _not_send: PhantomData,
        }
    }

    /// Everything captured so far, in order.
    pub fn lines(&self) -> Vec<CapturedLine> {
        self.lines
            .lock()
            .map(|lines| lines.clone())
            .unwrap_or_default()
    }

    /// Captured lines from this crate only (not sqlx, tokio, ...): the app's
    /// log filter sets this crate's level separately.
    pub fn core_lines(&self) -> Vec<CapturedLine> {
        self.lines()
            .into_iter()
            .filter(|l| l.target.starts_with("cloudless_core"))
            .collect()
    }

    fn push(&self, line: CapturedLine) {
        if let Ok(mut lines) = self.lines.lock() {
            lines.push(line);
        }
    }
}

/// Calls `f` with the current thread's capture, if one is installed.
fn with_active(f: impl FnOnce(&LogCapture)) {
    // `try_with`: during thread teardown the thread-local may already be gone;
    // nothing can be captured then, and panicking inside tracing would abort.
    let _ = ACTIVE.try_with(|active| {
        if let Some(capture) = active.borrow().as_ref() {
            f(capture);
        }
    });
}

/// Collects the `message` field and every other field of an event or span.
#[derive(Default)]
struct FieldCollector {
    message: String,
    fields: String,
}

impl Visit for FieldCollector {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            let _ = write!(self.message, "{value:?}");
        } else {
            if !self.fields.is_empty() {
                self.fields.push(' ');
            }
            let _ = write!(self.fields, "{}={value:?}", field.name());
        }
    }
}

/// The layer of the global test dispatcher: forwards every event and span
/// creation to the capture installed on the current thread.
struct CaptureRouter;

impl<S: Subscriber> Layer<S> for CaptureRouter {
    /// Every callsite is always interesting: whether a line is kept depends on
    /// the thread, which a per-callsite cache can not express.
    fn register_callsite(&self, _metadata: &'static Metadata<'static>) -> Interest {
        Interest::always()
    }

    /// Captures see every level, so the global max level must stay at TRACE.
    fn max_level_hint(&self) -> Option<LevelFilter> {
        Some(LevelFilter::TRACE)
    }

    fn on_event(&self, event: &tracing::Event<'_>, _ctx: Context<'_, S>) {
        with_active(|capture| {
            let mut collector = FieldCollector::default();
            event.record(&mut collector);
            let meta = event.metadata();
            capture.push(CapturedLine {
                level: *meta.level(),
                target: meta.target().to_string(),
                message: collector.message,
                fields: collector.fields,
                is_span: false,
            });
        });
    }

    fn on_new_span(&self, attrs: &span::Attributes<'_>, _id: &span::Id, _ctx: Context<'_, S>) {
        with_active(|capture| {
            let mut collector = FieldCollector::default();
            attrs.record(&mut collector);
            let meta = attrs.metadata();
            capture.push(CapturedLine {
                level: *meta.level(),
                target: meta.target().to_string(),
                message: meta.name().to_string(),
                fields: collector.fields,
                is_span: true,
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One span callsite and one event callsite that only the regression test
    /// below hits, so the test controls which thread hits them first.
    fn hit_regression_callsites() {
        tracing::debug_span!("capture_regression_span")
            .in_scope(|| tracing::trace!("capture regression event"));
    }

    /// Regression for the random log-volume test failures: a callsite hit
    /// first on a thread without a capture must still be captured later on a
    /// thread with one. With the old per-test `set_default`, the other thread
    /// cached both callsites as "never" (when this was the only dispatcher)
    /// and this test failed every time it ran alone.
    #[test]
    fn callsite_first_hit_on_uncaptured_thread_is_still_captured() {
        let capture = LogCapture::default();
        let _guard = capture.install();

        // First hit, on a thread with no capture installed.
        std::thread::spawn(hit_regression_callsites)
            .join()
            .expect("helper thread must not panic");
        // Second hit, on this thread, which has the capture.
        hit_regression_callsites();

        let lines = capture.lines();
        assert!(
            lines
                .iter()
                .any(|l| l.is_span && l.message == "capture_regression_span"),
            "the span hit first on another thread must still be captured: {lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|l| !l.is_span && l.message == "capture regression event"),
            "the event hit first on another thread must still be captured: {lines:?}"
        );
    }

    /// Captures are per thread: a line written on a thread with no capture
    /// must not land in another thread's capture (tests run in parallel).
    #[test]
    fn lines_from_another_thread_are_not_captured() {
        let capture = LogCapture::default();
        let _guard = capture.install();

        std::thread::spawn(|| tracing::info!("line from an uncaptured thread"))
            .join()
            .expect("helper thread must not panic");
        tracing::info!("line from the capturing thread");

        let messages: Vec<_> = capture.lines().into_iter().map(|l| l.message).collect();
        assert_eq!(messages, vec!["line from the capturing thread".to_string()]);
    }

    /// Dropping the guard stops the capture, and a nested install restores
    /// the outer capture when its guard drops.
    #[test]
    fn guard_drop_stops_capture_and_restores_the_outer_one() {
        let outer = LogCapture::default();
        let inner = LogCapture::default();
        let outer_guard = outer.install();
        {
            let _inner_guard = inner.install();
            tracing::info!("inner line");
        }
        tracing::info!("outer line");
        drop(outer_guard);
        tracing::info!("line after both guards dropped");

        let outer_messages: Vec<_> = outer.lines().into_iter().map(|l| l.message).collect();
        let inner_messages: Vec<_> = inner.lines().into_iter().map(|l| l.message).collect();
        assert_eq!(inner_messages, vec!["inner line".to_string()]);
        assert_eq!(outer_messages, vec!["outer line".to_string()]);
    }

    /// Spans and events keep their level, target, message and other fields.
    #[test]
    fn records_level_target_message_and_fields() {
        let capture = LogCapture::default();
        let _guard = capture.install();

        tracing::debug_span!("field_span", size = 3_u64).in_scope(|| {
            tracing::trace!(count = 2_u32, "field event");
        });

        let lines = capture.core_lines();
        let span = lines
            .iter()
            .find(|l| l.is_span)
            .expect("span must be captured");
        assert_eq!(span.level, Level::DEBUG);
        assert_eq!(span.message, "field_span");
        assert_eq!(span.fields, "size=3");
        assert!(span.target.starts_with("cloudless_core"));
        let event = lines
            .iter()
            .find(|l| !l.is_span)
            .expect("event must be captured");
        assert_eq!(event.level, Level::TRACE);
        assert_eq!(event.message, "field event");
        assert_eq!(event.fields, "count=2");
        assert!(!event.is_debug_or_above() && span.is_debug_or_above());
    }
}
