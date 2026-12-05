pub mod application;
pub mod env;

/// User-facing message for every write the server refuses because the device was
/// replaced by another computer (DEV-1). Shown verbatim by old and new clients
/// (it travels as `ApiError::Conflict { message }`), so it must explain both what
/// happened and that nothing was lost.
pub const RETIRED_DEVICE_MESSAGE: &str = "This computer was replaced by another computer, so it can't back up any more. \
     Its backups are kept and can still be restored.";
