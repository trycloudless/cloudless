use std::sync::Arc;

use crate::{
    core::{
        auth::{env::AuthEnv, jwt_service::JwtService},
        backup_config::env::BackupConfigEnv,
        backup_job::env::BackupJobEnv,
        blog::env::BlogEnv,
        capabilities::env::CapabilityEnv,
        chunks::env::ChunkEnv,
        dashboard::env::DashboardEnv,
        email_template::env::EmailTemplateEnv,
        email_verification::env::EmailVerificationEnv,
        encrypted_dek::env::EncryptedDekEnv,
        gc::env::GcEnv,
        local_device::env::LocalDeviceEnv,
        media::env::MediaEnv,
        password_reset::env::PasswordResetEnv,
        policy::env::PolicyEnv,
        ports::capabilities::CapabilityProvider,
        remote_file_version::env::RemoteFileVersionEnv,
        remote_storage::env::RemoteStorageEnv,
        restore_job::env::RestoreJobEnv,
        security_event::env::SecurityEventEnv,
        user::env::UserEnv,
    },
    infra::{
        capabilities::UnlimitedCapabilities,
        psql::{
            pg_auth_repo::PgAuthRepo, pg_backup_config_repo::PgBackupConfigRepo,
            pg_backup_job_repo::PgBackupJobRepo, pg_blog_repo::PgBlogPostRepo,
            pg_chunk_repo::PgChunkRepo, pg_dashboard_repo::PgDashboardRepo,
            pg_email_template_repo::PgEmailTemplateRepo, pg_encrypted_dek_repo::PgEncryptedDekRepo,
            pg_gc_repo::PgGcRepo, pg_local_device_repo::PgLocalDeviceRepo,
            pg_password_reset_token_repo::PgPasswordResetTokenRepo, pg_policy_repo::PgPolicyRepo,
            pg_refresh_token_repo::PgRefreshTokenRepo,
            pg_remote_file_version::PgRemoteFileVersionRepo,
            pg_remote_storage_repo::PgRemoteStorageRepo, pg_restore_job_repo::PgRestoreJobRepo,
            pg_security_event_repo::PgSecurityEventRepo, pg_user_repo::PgUserRepo,
            pg_verification_code_repo::PgVerificationCodeRepo,
        },
        ses::EmailAdapter,
    },
};

/// Concrete server environment wiring the Postgres repositories and adapters
/// to the core's Env traits.
///
/// `C` decides what each account may do. The public server runs with
/// [`UnlimitedCapabilities`] (or `ConfiguredCapabilities` from `LIMITS_MODE`);
/// a hosted deployment names its own provider explicitly.
#[derive(Clone)]
pub struct AppEnv<C: CapabilityProvider = UnlimitedCapabilities> {
    pub user_repo: PgUserRepo,
    pub auth_repo: PgAuthRepo,
    pub refresh_token_repo: PgRefreshTokenRepo,
    pub jwt_service: JwtService,
    pub remote_storage_repo: PgRemoteStorageRepo,
    pub remote_file_version_repo: PgRemoteFileVersionRepo,
    pub backup_config_repo: PgBackupConfigRepo,
    pub local_device_repo: PgLocalDeviceRepo,
    pub chunk_repo: PgChunkRepo,
    pub dashboard_repo: PgDashboardRepo,
    pub backup_job_repo: PgBackupJobRepo,
    pub encrypted_dek_repo: PgEncryptedDekRepo,
    pub gc_repo: PgGcRepo,
    pub security_event_repo: PgSecurityEventRepo,
    pub blog_repo: PgBlogPostRepo,
    pub email_template_repo: PgEmailTemplateRepo,
    pub password_reset_token_repo: PgPasswordResetTokenRepo,
    pub policy_repo: PgPolicyRepo,
    pub restore_job_repo: PgRestoreJobRepo,
    pub verification_code_repo: PgVerificationCodeRepo,
    pub email_adapter: EmailAdapter,
    pub frontend_base_url: String,
    pub media_storage: Arc<Box<dyn cloudless_core::ports::storage::StoragePort>>,
    /// True when a real email provider (ses/resend) is active; false in "log" dev mode.
    /// Controls whether signup triggers email verification or auto-verifies the user.
    pub email_sending_enabled: bool,
    /// Resolves what each account may do (device and backup-config caps,
    /// scheduling, history window, replace cooldown).
    pub capabilities: C,
}

impl<C: CapabilityProvider> UserEnv for AppEnv<C> {
    type Repo = PgUserRepo;
    fn user_repo(&self) -> &Self::Repo {
        &self.user_repo
    }
}

impl<C: CapabilityProvider> AuthEnv for AppEnv<C> {
    type AuthRepo = PgAuthRepo;

    type RefreshTokenRepo = PgRefreshTokenRepo;

    fn auth_repo(&self) -> &Self::AuthRepo {
        &self.auth_repo
    }

    fn refresh_token_repo(&self) -> &Self::RefreshTokenRepo {
        &self.refresh_token_repo
    }

    fn jwt_service(&self) -> &JwtService {
        &self.jwt_service
    }
}

impl<C: CapabilityProvider> RemoteStorageEnv for AppEnv<C> {
    type Repo = PgRemoteStorageRepo;

    fn remote_storage_repo(&self) -> &Self::Repo {
        &self.remote_storage_repo
    }
}

impl<C: CapabilityProvider> RemoteFileVersionEnv for AppEnv<C> {
    type Repo = PgRemoteFileVersionRepo;

    fn remote_file_version_repo(&self) -> &Self::Repo {
        &self.remote_file_version_repo
    }
}

impl<C: CapabilityProvider> BackupConfigEnv for AppEnv<C> {
    type Repo = PgBackupConfigRepo;

    fn backup_config_repo(&self) -> &Self::Repo {
        &self.backup_config_repo
    }
}

impl<C: CapabilityProvider> LocalDeviceEnv for AppEnv<C> {
    type LocalDeviceRepo = PgLocalDeviceRepo;

    fn local_device_repo(&self) -> &Self::LocalDeviceRepo {
        &self.local_device_repo
    }
}

impl<C: CapabilityProvider> ChunkEnv for AppEnv<C> {
    type Repo = PgChunkRepo;

    fn chunk_repo(&self) -> &Self::Repo {
        &self.chunk_repo
    }
}

impl<C: CapabilityProvider> DashboardEnv for AppEnv<C> {
    type Repo = PgDashboardRepo;

    fn dashboard_repo(&self) -> &Self::Repo {
        &self.dashboard_repo
    }
}

impl<C: CapabilityProvider> BackupJobEnv for AppEnv<C> {
    type Repo = PgBackupJobRepo;

    fn backup_job_repo(&self) -> &Self::Repo {
        &self.backup_job_repo
    }
}

impl<C: CapabilityProvider> EncryptedDekEnv for AppEnv<C> {
    type Repo = PgEncryptedDekRepo;

    fn encrypted_dek_repo(&self) -> &Self::Repo {
        &self.encrypted_dek_repo
    }
}

impl<C: CapabilityProvider> GcEnv for AppEnv<C> {
    type GcRepo = PgGcRepo;

    fn gc_repo(&self) -> &Self::GcRepo {
        &self.gc_repo
    }
}

impl<C: CapabilityProvider> SecurityEventEnv for AppEnv<C> {
    type Repo = PgSecurityEventRepo;

    fn security_event_repo(&self) -> &Self::Repo {
        &self.security_event_repo
    }
}

impl<C: CapabilityProvider> BlogEnv for AppEnv<C> {
    type Repo = PgBlogPostRepo;

    fn blog_repo(&self) -> &Self::Repo {
        &self.blog_repo
    }
}

impl<C: CapabilityProvider> MediaEnv for AppEnv<C> {
    type Storage = Box<dyn cloudless_core::ports::storage::StoragePort>;

    fn media_storage(&self) -> &Self::Storage {
        &self.media_storage
    }
}

impl<C: CapabilityProvider> EmailTemplateEnv for AppEnv<C> {
    type Repo = PgEmailTemplateRepo;

    fn email_template_repo(&self) -> &Self::Repo {
        &self.email_template_repo
    }
}

impl<C: CapabilityProvider> PasswordResetEnv for AppEnv<C> {
    type PasswordResetTokenRepo = PgPasswordResetTokenRepo;
    type AuthRepo = PgAuthRepo;
    type UserRepo = PgUserRepo;
    type EmailTemplateRepo = PgEmailTemplateRepo;
    type EmailAdapter = EmailAdapter;

    fn password_reset_token_repo(&self) -> &Self::PasswordResetTokenRepo {
        &self.password_reset_token_repo
    }

    fn auth_repo(&self) -> &Self::AuthRepo {
        &self.auth_repo
    }

    fn user_repo(&self) -> &Self::UserRepo {
        &self.user_repo
    }

    fn email_template_repo(&self) -> &Self::EmailTemplateRepo {
        &self.email_template_repo
    }

    fn email_adapter(&self) -> &Self::EmailAdapter {
        &self.email_adapter
    }

    fn frontend_base_url(&self) -> &str {
        &self.frontend_base_url
    }
}

impl<C: CapabilityProvider> PolicyEnv for AppEnv<C> {
    type Repo = PgPolicyRepo;

    fn policy_repo(&self) -> &Self::Repo {
        &self.policy_repo
    }
}

impl<C: CapabilityProvider> RestoreJobEnv for AppEnv<C> {
    type Repo = PgRestoreJobRepo;

    fn restore_job_repo(&self) -> &Self::Repo {
        &self.restore_job_repo
    }
}

impl<C: CapabilityProvider> EmailVerificationEnv for AppEnv<C> {
    type VerificationCodeRepo = PgVerificationCodeRepo;
    type AuthRepo = PgAuthRepo;
    type UserRepo = PgUserRepo;
    type EmailAdapter = EmailAdapter;

    fn verification_code_repo(&self) -> &Self::VerificationCodeRepo {
        &self.verification_code_repo
    }

    fn auth_repo(&self) -> &Self::AuthRepo {
        &self.auth_repo
    }

    fn user_repo(&self) -> &Self::UserRepo {
        &self.user_repo
    }

    fn email_adapter(&self) -> &Self::EmailAdapter {
        &self.email_adapter
    }
}

impl<C: CapabilityProvider> CapabilityEnv for AppEnv<C> {
    type Capabilities = C;

    fn capabilities(&self) -> &Self::Capabilities {
        &self.capabilities
    }
}
