//! Serde helper: a byte string as a standard base64 string with padding.
//!
//! Use it with `#[serde(with = "crate::base64_bytes")]` (or
//! `api_types::base64_bytes` from another crate) on a `Vec<u8>` field. It is the
//! one encoding shared by the recovery export API and the recovery index body
//! (`cloudless_core::domain::recovery_index::body`), so the client copies the
//! bytes from one to the other without re-encoding.
//!
//! Reading is strict: only the standard alphabet with canonical padding is
//! accepted. Anything else (URL-safe alphabet, missing padding, stray characters,
//! a JSON number array) is a serde error. The error does not echo the input,
//! which may be ciphertext.

use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Deserializer, Serializer, de::Error};

/// The message of the serde error for a string that is not valid base64.
pub const INVALID_BASE64: &str = "invalid base64: expected standard base64 with padding";

/// Writes the bytes as a standard, padded base64 string.
pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&STANDARD.encode(bytes))
}

/// Reads a standard, padded base64 string into bytes.
pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
    let text = String::deserialize(deserializer)?;
    STANDARD
        .decode(text.as_bytes())
        .map_err(|_| D::Error::custom(INVALID_BASE64))
}

#[cfg(test)]
mod tests {
    use serde::{Deserialize, Serialize};

    /// A minimal struct using the helper, as the DTOs do.
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Holder {
        #[serde(with = "super")]
        bytes: Vec<u8>,
    }

    fn parse(json: &str) -> Result<Holder, serde_json::Error> {
        serde_json::from_str(json)
    }

    /// Bytes are written as a standard, padded base64 string and read back
    /// unchanged; empty bytes are the empty string.
    #[test]
    fn writes_standard_padded_base64_and_reads_it_back() {
        let holder = Holder {
            bytes: vec![0xFB, 0xFF, 0x01],
        };
        let json = serde_json::to_string(&holder).expect("ser");
        // 0xFB 0xFF use the '+' and '/' characters of the standard alphabet.
        assert_eq!(json, r#"{"bytes":"+/8B"}"#);
        assert_eq!(parse(&json).expect("parses"), holder);

        let two = Holder { bytes: vec![1, 2] };
        assert_eq!(
            serde_json::to_string(&two).expect("ser"),
            r#"{"bytes":"AQI="}"#,
            "padding is written"
        );
        let empty = Holder { bytes: vec![] };
        assert_eq!(
            serde_json::to_string(&empty).expect("ser"),
            r#"{"bytes":""}"#
        );
        assert_eq!(parse(r#"{"bytes":""}"#).expect("parses"), empty);
    }

    /// Invalid characters, the URL-safe alphabet and missing padding are all
    /// refused with the clear message, which does not repeat the input.
    #[test]
    fn rejects_invalid_base64_with_a_clear_error() {
        for bad in ["not base64!", "-_8B", "AQI", "AQI=="] {
            let err = parse(&format!(r#"{{"bytes":"{bad}"}}"#)).expect_err(bad);
            let text = err.to_string();
            assert!(text.contains(super::INVALID_BASE64), "{bad}: {text}");
            assert!(!text.contains(bad), "error echoes the input: {text}");
        }
    }

    /// The old wire shape, a JSON array of numbers, is refused (it is not a
    /// string), so a client and server can never silently disagree.
    #[test]
    fn rejects_a_number_array() {
        let err = parse(r#"{"bytes":[1,2,3]}"#).expect_err("array refused");
        assert!(err.to_string().contains("expected a string"), "{err}");
    }
}
