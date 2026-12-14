//! Port for the per-account recovery export state (see
//! [`crate::model::recovery_export`]).

use async_trait::async_trait;
use uuid::Uuid;

use crate::model::{base::AppResult, recovery_export::RecoveryExportState};

/// Loads and saves one account's recovery export state.
///
/// Contract: `load` returns the default (empty) state when nothing was saved
/// yet, and also when the saved data cannot be read (logged by the
/// implementation): a damaged state file must never block an export, the next
/// export just rewrites. `save` replaces the account's state atomically and
/// never touches another account's.
#[async_trait]
pub trait RecoveryExportStateStore: Send + Sync {
    async fn load(&self, user_id: Uuid) -> AppResult<RecoveryExportState>;
    async fn save(&self, user_id: Uuid, state: &RecoveryExportState) -> AppResult<()>;
}
