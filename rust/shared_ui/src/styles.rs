/// Text input style. The focus ring is the solid primary colour on
/// `focus-visible` (UX-A11Y-07): the old 20%-alpha `ring-primary-ring` next to
/// `focus:outline-none` left keyboard users with almost no visible focus.
pub const INPUT_CLASS: &str = "w-full bg-input border border-border rounded-[var(--radius-base)] px-4 py-3 text-text-primary focus:outline-none focus:border-primary focus-visible:ring-2 focus-visible:ring-primary transition-all";

pub const LABEL_CLASS: &str = "block text-sm font-medium text-text-secondary mb-2";

pub const LABEL_COMPACT_CLASS: &str = "block text-sm font-medium text-text-secondary mb-1.5";

pub const BTN_PRIMARY_CLASS: &str = "w-full btn-gradient text-white py-3 rounded-[var(--radius-base)] font-semibold text-lg shadow-lg shadow-primary-glow hover:shadow-xl hover:shadow-primary-glow hover:-translate-y-0.5 active:translate-y-0 transition-all disabled:opacity-50 disabled:cursor-not-allowed disabled:transform-none";

// ── Elevation Card Classes ─────────────────────────────────────────
// Level 1: Primary controls (backup jobs, security summary, auto-backup)
pub const CARD_LEVEL_1: &str =
    "glass bg-elevation-1 border border-elevation-1-border shadow-elevation-1 rounded-2xl";
// Level 2: Infrastructure (devices, storage, stats)
pub const CARD_LEVEL_2: &str =
    "glass bg-elevation-2 border border-elevation-2-border shadow-elevation-2 rounded-2xl";
// Level 3: Informational (appearance, metadata, device info)
pub const CARD_LEVEL_3: &str =
    "glass bg-elevation-3 border border-elevation-3-border shadow-elevation-3 rounded-2xl";

#[cfg(test)]
mod tests {
    use super::*;

    /// UX-A11Y-07: inputs show a solid, visible focus ring for keyboard users
    /// and no longer use the faint 20%-alpha ring colour.
    #[test]
    fn input_focus_ring_is_visible() {
        assert!(INPUT_CLASS.contains("focus-visible:ring-2"));
        assert!(INPUT_CLASS.contains("focus-visible:ring-primary"));
        assert!(!INPUT_CLASS.contains("ring-primary-ring"));
        assert!(!INPUT_CLASS.contains("ring-primary-tint"));
    }
}
