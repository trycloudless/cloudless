//! Test-only capture of tracing output, for tests that check what the app log
//! would contain (how many lines per file, at which level, with which fields).
//!
//! Records every event and every span creation. In the app, tracing reaches
//! the log file through the `log` bridge, which writes one line per event and
//! one line per span creation at the span's level, so both count as lines.
//!
//! Install with [`LogCapture::install`] inside a current-thread `#[tokio::test]`:
//! the guard sets a thread-local default, so tasks spawned on that runtime
//! are captured too.

use std::{
    fmt::Write as _,
    sync::{Arc, Mutex},
};

use tracing::{
    Level, Subscriber,
    field::{Field, Visit},
    span,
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

/// A `tracing_subscriber` layer that stores what it sees.
#[derive(Clone, Default)]
pub(crate) struct LogCapture {
    lines: Arc<Mutex<Vec<CapturedLine>>>,
}

impl LogCapture {
    /// Makes this capture the thread's default subscriber until the guard drops.
    pub fn install(&self) -> tracing::subscriber::DefaultGuard {
        tracing::subscriber::set_default(Registry::default().with(self.clone()))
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

impl<S: Subscriber> Layer<S> for LogCapture {
    fn on_event(&self, event: &tracing::Event<'_>, _ctx: Context<'_, S>) {
        let mut collector = FieldCollector::default();
        event.record(&mut collector);
        let meta = event.metadata();
        self.push(CapturedLine {
            level: *meta.level(),
            target: meta.target().to_string(),
            message: collector.message,
            fields: collector.fields,
            is_span: false,
        });
    }

    fn on_new_span(&self, attrs: &span::Attributes<'_>, _id: &span::Id, _ctx: Context<'_, S>) {
        let mut collector = FieldCollector::default();
        attrs.record(&mut collector);
        let meta = attrs.metadata();
        self.push(CapturedLine {
            level: *meta.level(),
            target: meta.target().to_string(),
            message: meta.name().to_string(),
            fields: collector.fields,
            is_span: true,
        });
    }
}
