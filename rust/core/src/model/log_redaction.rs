//! Helpers that keep personal data out of log lines.
//!
//! App logs are sent to support, so log lines never carry a full email
//! address, token, key, path or file name. Used by the core user flows and by
//! the Tauri auth commands, so every masked email looks the same.

/// Masks an email address for the log: the first character of the local part,
/// `***`, and the domain (`alice@example.com` -> `a***@example.com`).
///
/// The domain is kept because it helps tell provider-specific problems apart.
/// A value without `@` is fully masked.
pub fn mask_email(email: &str) -> String {
    match email.trim().split_once('@') {
        Some((local, domain)) => match local.chars().next() {
            Some(first) => format!("{first}***@{domain}"),
            None => format!("***@{domain}"),
        },
        None => "***".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Normal addresses keep only the first character and the domain.
    #[test]
    fn mask_email_keeps_first_char_and_domain() {
        assert_eq!(mask_email("alice@example.com"), "a***@example.com");
        assert_eq!(mask_email("  bob@example.org "), "b***@example.org");
    }

    /// Unicode local parts are cut at a character, never inside one.
    #[test]
    fn mask_email_handles_multibyte_first_char() {
        assert_eq!(mask_email("éva@example.com"), "é***@example.com");
    }

    /// Malformed values never leak: no `@` masks everything, an empty local
    /// part keeps only the domain.
    #[test]
    fn mask_email_masks_malformed_values() {
        assert_eq!(mask_email("not-an-email"), "***");
        assert_eq!(mask_email(""), "***");
        assert_eq!(mask_email("@example.com"), "***@example.com");
    }

    /// The masked value never contains the rest of the local part.
    #[test]
    fn mask_email_hides_the_local_part() {
        let masked = mask_email("secretname@example.com");
        assert!(!masked.contains("secretname"));
        assert!(!masked.contains("ecretname"));
    }
}
