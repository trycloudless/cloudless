#![recursion_limit = "256"]

pub mod backup_eta;
pub mod components;
pub mod markdown;
#[cfg(feature = "mobile")]
pub mod mobile;
pub mod state;

#[cfg(test)]
mod load_error_lint_tests;
#[cfg(test)]
mod native_controls_tests;
#[cfg(test)]
mod ux_lint_tests;

pub use components::app::App;
