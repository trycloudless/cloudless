//! Terminal styling and number formatting.
//!
//! Colour is used only when stdout is a terminal, so redirected output and
//! pipes get plain text.

/// Whether to add ANSI colour codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Style {
    color: bool,
}

impl Style {
    /// A style that colours only when `color` is true (stdout is a TTY).
    pub fn new(color: bool) -> Self {
        Self { color }
    }

    /// Plain text, no escape codes.
    pub fn plain() -> Self {
        Self { color: false }
    }

    /// Wraps `text` in an SGR code when colour is on.
    fn paint(&self, code: &str, text: &str) -> String {
        if self.color {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_string()
        }
    }

    /// Green, for successes.
    pub fn ok(&self, text: &str) -> String {
        self.paint("32", text)
    }

    /// Yellow, for warnings and skipped items.
    pub fn warn(&self, text: &str) -> String {
        self.paint("33", text)
    }

    /// Red, for failures.
    pub fn fail(&self, text: &str) -> String {
        self.paint("31", text)
    }

    /// Bold, for headings.
    pub fn heading(&self, text: &str) -> String {
        self.paint("1", text)
    }
}

/// Formats a byte count for people: `512 B`, `1.5 KB`, `12.3 MB` (powers of 1000).
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    // Precision loss above 2^53 bytes is irrelevant for a one-decimal display.
    let mut value = bytes as f64 / 1000.0;
    let mut unit = UNITS[0];
    for next in &UNITS[1..] {
        if value < 1000.0 {
            break;
        }
        value /= 1000.0;
        unit = next;
    }
    format!("{value:.1} {unit}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plain style never emits escape codes (pipes, files, CI logs).
    #[test]
    fn plain_style_has_no_escape_codes() {
        let style = Style::plain();
        assert_eq!(style.ok("done"), "done");
        assert_eq!(style.fail("x"), "x");
        assert!(!style.warn("w").contains('\x1b'));
    }

    /// Colour style wraps text and resets afterwards.
    #[test]
    fn color_style_wraps_and_resets() {
        let painted = Style::new(true).fail("bad");
        assert!(painted.starts_with("\x1b[31m"));
        assert!(painted.ends_with("\x1b[0m"));
    }

    /// Byte counts use decimal units with one decimal.
    #[test]
    fn formats_bytes() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(999), "999 B");
        assert_eq!(format_bytes(1500), "1.5 KB");
        assert_eq!(format_bytes(12_300_000), "12.3 MB");
        assert_eq!(format_bytes(2_000_000_000), "2.0 GB");
    }
}
