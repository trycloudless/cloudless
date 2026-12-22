//! The phone shell: what the Android and iOS apps show once the user is signed in.
//!
//! Compiled only with the `mobile` feature, which the phone frontend build
//! (`dist-mobile`, see `index.mobile.html`) turns on. The desktop build never
//! enables it, so nothing here can change the desktop app.
//!
//! The shell replaces the desktop sidebar layout (`MainLayout`) with four bottom
//! tabs. Sign-in, setup and the other pre-main phases are shared with the
//! desktop for now; later slices give them phone layouts.

pub mod shell;

pub use shell::MobileShell;
