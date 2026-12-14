//! Recovery export (server-free recovery): the read-only, owner-scoped, paged
//! export a desktop app turns into the encrypted recovery index in the user's
//! storage, plus the account-wide on/off setting for writing that index.

pub mod application;
pub mod env;
