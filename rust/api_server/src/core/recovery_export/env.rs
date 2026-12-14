use crate::core::ports::recovery_export::RecoveryExportRepo;

/// Dependencies of the recovery export use cases.
pub trait RecoveryExportEnv {
    type Repo: RecoveryExportRepo;

    fn recovery_export_repo(&self) -> &Self::Repo;
}
