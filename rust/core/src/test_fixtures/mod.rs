//! Golden fixtures: fixed inputs and the exact bytes the app produces from them.
//!
//! Tests across the crate compare against these constants so that any change to
//! an on-disk or on-the-wire format fails a test instead of silently making
//! existing backups unreadable. Do not edit a value to make a test pass: fix the
//! code instead.

pub(crate) mod legacy;
pub(crate) mod recovery_v1;
pub(crate) mod short_reads;
// Only the non-e2e tests use these (the key needs the real Argon2id settings).
#[cfg(not(feature = "e2e"))]
pub(crate) mod v070;
pub(crate) mod v2;
