pub mod adapters;
pub mod app_env;
pub mod applications;
pub mod domain;
pub mod entities;
pub mod model;
pub mod ports;
pub mod services;
/// Fixed inputs and their exact expected outputs, shared by golden-file tests.
#[cfg(test)]
pub(crate) mod test_fixtures;
/// Captures tracing output in tests that check what the app log contains.
#[cfg(test)]
pub(crate) mod test_log_capture;
