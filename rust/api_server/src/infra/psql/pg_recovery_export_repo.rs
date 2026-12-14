//! PostgreSQL implementation of the recovery export repository.
//!
//! Every query filters by the authenticated `user_id`. A page is read inside one
//! `REPEATABLE READ, READ ONLY` transaction, so a version and its chunk list come
//! from the same snapshot even while a backup or GC runs.

use api_types::recovery_export::{RecoveryExportConfig, RecoveryExportDevice};
use async_trait::async_trait;
use sqlx::PgPool;
use uuid::Uuid;

use crate::{
    core::{
        CoreResult,
        ports::recovery_export::{
            ExportChunkRow, ExportPageQuery, ExportPageRows, ExportVersionRow, RecoveryExportRepo,
            select_page_len,
        },
    },
    infra::psql::{map_sqlx_error, require_affected, require_row},
};

/// PostgreSQL recovery export repository.
#[derive(Clone)]
pub struct PgRecoveryExportRepo {
    pub pool: PgPool,
}

impl PgRecoveryExportRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl RecoveryExportRepo for PgRecoveryExportRepo {
    /// Loads one export page. Steps, all in one snapshot:
    /// 1. the storage must be the caller's (else NotFound);
    /// 2. up to `max_versions + 1` exportable versions after the cursor, each
    ///    with its chunk count (the extra one tells whether more remain);
    /// 3. `select_page_len` picks the prefix that fits the page limits;
    /// 4. the chunk rows of the picked versions;
    /// 5. first page only: devices, configs and the stuck-uploading count.
    async fn load_export_page(
        &self,
        user_id: Uuid,
        query: ExportPageQuery,
    ) -> CoreResult<ExportPageRows> {
        let mut tx = self.pool.begin().await.map_err(map_sqlx_error)?;
        // Must be the first statement of the transaction.
        sqlx::query!("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;

        let storage = sqlx::query!(
            r#"SELECT id FROM remote_storages WHERE id = $1 AND user_id = $2"#,
            query.storage_id,
            user_id,
        )
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        require_row(storage, "storage")?;

        // Exportable: UploadCompleted, VerifiedOnRemoteStorage, Restored (active)
        // and MovedToBin (bin). Uploading, UploadFailed, VerifiedOnRemoteStorageFailed
        // and Deleted are never exported. Keyset pagination on the primary key.
        let fetch_limit = i64::try_from(query.max_versions.saturating_add(1)).unwrap_or(i64::MAX);
        let candidates = sqlx::query_as!(
            ExportVersionRow,
            r#"
            SELECT rfv.id,
                   rfv.backup_config_id AS config_id,
                   rfv.device_id,
                   rfv.encrypted_name,
                   rfv.name_nonce,
                   rfv.version,
                   rfv.size,
                   rfv.local_file_updated_at AS modified_at,
                   (rfv.status = '"MovedToBin"'::jsonb) AS "in_bin!",
                   (SELECT COUNT(*)
                      FROM remote_file_version_chunks rvc
                     WHERE rvc.remote_file_version_id = rfv.id) AS "chunk_count!"
              FROM remote_file_versions rfv
             WHERE rfv.user_id = $1
               AND rfv.storage_id = $2
               AND ($3::uuid IS NULL OR rfv.id > $3)
               AND rfv.status IN ('"UploadCompleted"'::jsonb,
                                  '"VerifiedOnRemoteStorage"'::jsonb,
                                  '"Restored"'::jsonb,
                                  '"MovedToBin"'::jsonb)
             ORDER BY rfv.id
             LIMIT $4
            "#,
            user_id,
            query.storage_id,
            query.cursor,
            fetch_limit,
        )
        .fetch_all(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        // A negative count cannot happen; treat it as 0 here and let the
        // application's chunk-count check catch any mismatch.
        let counts: Vec<u64> = candidates
            .iter()
            .map(|v| u64::try_from(v.chunk_count).unwrap_or(0))
            .collect();
        let take = select_page_len(&counts, query.max_versions, query.max_chunk_refs);
        let has_more = candidates.len() > take;
        let mut versions = candidates;
        versions.truncate(take);

        let version_ids: Vec<Uuid> = versions.iter().map(|v| v.id).collect();
        // Only chunks of this user and this storage are joined: a reference to
        // any other chunk drops out here, and the application then skips the
        // version because its chunk count no longer matches.
        let chunks = if version_ids.is_empty() {
            Vec::new()
        } else {
            sqlx::query_as!(
                ExportChunkRow,
                r#"
                SELECT rvc.remote_file_version_id AS version_id,
                       rvc.chunk_index,
                       c.hash,
                       c.size,
                       c.storage_meta
                  FROM remote_file_version_chunks rvc
                  JOIN chunks c
                    ON c.id = rvc.chunk_id
                   AND c.user_id = $2
                   AND c.storage_id = $3
                 WHERE rvc.remote_file_version_id = ANY($1::uuid[])
                   AND rvc.user_id = $2
                 ORDER BY rvc.remote_file_version_id, rvc.chunk_index
                "#,
                &version_ids,
                user_id,
                query.storage_id,
            )
            .fetch_all(&mut *tx)
            .await
            .map_err(map_sqlx_error)?
        };

        let (devices, configs, stale_uploading) = if query.is_first_page() {
            // Configs on this storage, plus any config a version on this storage
            // points at, so every exported version's config is listed.
            let configs = sqlx::query_as!(
                RecoveryExportConfig,
                r#"
                SELECT bc.id,
                       bc.local_device_id AS device_id,
                       bc.display_name,
                       bc.encrypted_source_dir,
                       bc.source_dir_nonce
                  FROM backup_config bc
                 WHERE bc.user_id = $1
                   AND (bc.storage_id = $2
                        OR bc.id IN (SELECT rfv.backup_config_id
                                       FROM remote_file_versions rfv
                                      WHERE rfv.user_id = $1 AND rfv.storage_id = $2))
                 ORDER BY bc.id
                "#,
                user_id,
                query.storage_id,
            )
            .fetch_all(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;

            // Devices of those configs and of the versions on this storage,
            // retired ones included (their backups stay restorable).
            let devices = sqlx::query_as!(
                RecoveryExportDevice,
                r#"
                SELECT d.id, d.display_name, d.platform
                  FROM local_devices d
                 WHERE d.user_id = $1
                   AND (d.id IN (SELECT bc.local_device_id
                                   FROM backup_config bc
                                  WHERE bc.user_id = $1
                                    AND (bc.storage_id = $2
                                         OR bc.id IN (SELECT rfv.backup_config_id
                                                        FROM remote_file_versions rfv
                                                       WHERE rfv.user_id = $1
                                                         AND rfv.storage_id = $2)))
                        OR d.id IN (SELECT rfv.device_id
                                      FROM remote_file_versions rfv
                                     WHERE rfv.user_id = $1 AND rfv.storage_id = $2))
                 ORDER BY d.id
                "#,
                user_id,
                query.storage_id,
            )
            .fetch_all(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;

            // Versions whose upload never finished (no status update for a day):
            // not exported, but counted so the app can warn that the index is
            // incomplete.
            let stale = sqlx::query_scalar!(
                r#"
                SELECT COUNT(*) AS "count!"
                  FROM remote_file_versions
                 WHERE user_id = $1
                   AND storage_id = $2
                   AND status = '"Uploading"'::jsonb
                   AND created_at < now() - interval '24 hours'
                "#,
                user_id,
                query.storage_id,
            )
            .fetch_one(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;

            (devices, configs, u64::try_from(stale).unwrap_or(0))
        } else {
            (Vec::new(), Vec::new(), 0)
        };

        tx.commit().await.map_err(map_sqlx_error)?;

        Ok(ExportPageRows {
            devices,
            configs,
            versions,
            chunks,
            has_more,
            stale_uploading,
        })
    }

    /// Reads the caller's setting; NotFound if the account no longer exists.
    async fn get_recovery_export_enabled(&self, user_id: Uuid) -> CoreResult<bool> {
        let row = sqlx::query_scalar!(
            r#"SELECT recovery_export_enabled FROM users WHERE id = $1"#,
            user_id,
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(map_sqlx_error)?;
        require_row(row, "user")
    }

    /// Writes the caller's setting; NotFound if the account no longer exists.
    async fn set_recovery_export_enabled(&self, user_id: Uuid, enabled: bool) -> CoreResult<()> {
        let result = sqlx::query!(
            r#"UPDATE users SET recovery_export_enabled = $1 WHERE id = $2"#,
            enabled,
            user_id,
        )
        .execute(&self.pool)
        .await
        .map_err(map_sqlx_error)?;
        require_affected(result.rows_affected(), "user")
    }
}

/// Database tests. They need a PostgreSQL database with all migrations applied:
///
/// ```text
/// DATABASE_URL=postgres://... cargo test -p api_server --lib pg_recovery_export_repo -- --ignored
/// ```
///
/// Each test creates its own users (random ids and emails), so the tests can run
/// in parallel and against a database that already holds data; each deletes
/// its users at the end. Never point this at a database you care about.
#[cfg(test)]
mod db_tests {
    use super::*;
    use crate::core::{
        CoreError,
        recovery_export::{application, env::RecoveryExportEnv},
    };
    use api_types::recovery_export::{
        RecoveryExportPageRequest, RecoveryExportPageResponse, RecoveryExportVersionState,
        UpdateRecoveryExportSettingsRequest,
    };
    use std::collections::HashSet;

    #[derive(Clone)]
    struct PgEnv {
        repo: PgRecoveryExportRepo,
    }

    impl RecoveryExportEnv for PgEnv {
        type Repo = PgRecoveryExportRepo;
        fn recovery_export_repo(&self) -> &Self::Repo {
            &self.repo
        }
    }

    /// Connects to `DATABASE_URL`.
    async fn env() -> PgEnv {
        let url = std::env::var("DATABASE_URL").expect("DATABASE_URL must be set");
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(4)
            .connect(&url)
            .await
            .expect("connect");
        PgEnv {
            repo: PgRecoveryExportRepo::new(pool),
        }
    }

    fn pool(env: &PgEnv) -> &PgPool {
        &env.repo.pool
    }

    /// One user with one device, one storage and one config on it.
    struct Account {
        user_id: Uuid,
        device_id: Uuid,
        storage_id: Uuid,
        config_id: Uuid,
    }

    /// Creates a user (setting left at its column default), a device, a storage
    /// and a backup config.
    async fn account(pool: &PgPool) -> Account {
        let user_id = Uuid::now_v7();
        sqlx::query("INSERT INTO users (id, email, name, password_hash) VALUES ($1, $2, 'T', 'x')")
            .bind(user_id)
            .bind(format!("{user_id}@rec2.test"))
            .execute(pool)
            .await
            .expect("user");
        let device_id = device(pool, user_id).await;
        let storage_id = storage(pool, user_id).await;
        let config_id = config(pool, user_id, storage_id, device_id).await;
        Account {
            user_id,
            device_id,
            storage_id,
            config_id,
        }
    }

    async fn device(pool: &PgPool, user_id: Uuid) -> Uuid {
        let id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO local_devices (id, physical_device_id, user_id, display_name, platform)
             VALUES ($1, $2, $3, 'Laptop', 'macos')",
        )
        .bind(id)
        .bind(id.to_string())
        .bind(user_id)
        .execute(pool)
        .await
        .expect("device");
        id
    }

    async fn storage(pool: &PgPool, user_id: Uuid) -> Uuid {
        let id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO remote_storages (id, user_id, name, storage_type, config)
             VALUES ($1, $2, 'S', 'LocalFs', '{}'::jsonb)",
        )
        .bind(id)
        .bind(user_id)
        .execute(pool)
        .await
        .expect("storage");
        id
    }

    async fn config(pool: &PgPool, user_id: Uuid, storage_id: Uuid, device_id: Uuid) -> Uuid {
        let id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO backup_config (id, user_id, storage_id, local_device_id,
                 encrypted_source_dir, source_dir_nonce, source_dir_blind_index, display_name)
             VALUES ($1, $2, $3, $4, '\\x0102'::bytea, '\\x0303'::bytea, $5, 'Docs')",
        )
        .bind(id)
        .bind(user_id)
        .bind(storage_id)
        .bind(device_id)
        .bind(id.as_bytes().to_vec())
        .execute(pool)
        .await
        .expect("config");
        id
    }

    /// Inserts `count` versions with the given JSON status, `created_hours_ago`
    /// old, and returns their ids (random v4 ids from the database: the export
    /// orders by id whatever the version).
    async fn versions(
        pool: &PgPool,
        a: &Account,
        count: i32,
        status: serde_json::Value,
        created_hours_ago: i32,
    ) -> Vec<Uuid> {
        sqlx::query_scalar(
            "INSERT INTO remote_file_versions (id, user_id, device_id, storage_id, encrypted_name,
                 name_nonce, name_blind_index, version, size, status, status_history,
                 backup_config_id, created_at)
             SELECT gen_random_uuid(), $1, $2, $3, '\\x0a0b'::bytea, '\\x0c0c'::bytea,
                    decode(md5(gen_random_uuid()::text), 'hex'), 1, 42, $4, '[]'::jsonb, $5,
                    now() - make_interval(hours => $7)
               FROM generate_series(1, $6)
             RETURNING id",
        )
        .bind(a.user_id)
        .bind(a.device_id)
        .bind(a.storage_id)
        .bind(status)
        .bind(a.config_id)
        .bind(count)
        .bind(created_hours_ago)
        .fetch_all(pool)
        .await
        .expect("versions")
    }

    fn completed() -> serde_json::Value {
        serde_json::json!("UploadCompleted")
    }

    /// Inserts one chunk row with the given storage_meta.
    async fn chunk(pool: &PgPool, a: &Account, storage_meta: serde_json::Value) -> Uuid {
        let id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO chunks (id, hash, size, user_id, storage_id, storage_meta, status_history)
             VALUES ($1, $2, 4096, $3, $4, $5, '[]'::jsonb)",
        )
        .bind(id)
        .bind(id.as_bytes().to_vec())
        .bind(a.user_id)
        .bind(a.storage_id)
        .bind(storage_meta)
        .execute(pool)
        .await
        .expect("chunk");
        id
    }

    fn good_meta() -> serde_json::Value {
        serde_json::json!({"ObjectStore": {"key": "u/obj", "hash": "ab"}})
    }

    /// Points chunk indexes 0..n of `version_id` at `chunk_id` (one chunk row may
    /// be referenced many times, which keeps big versions cheap to set up).
    async fn refs(pool: &PgPool, a: &Account, version_id: Uuid, chunk_id: Uuid, n: i32) {
        sqlx::query(
            "INSERT INTO remote_file_version_chunks (remote_file_version_id, chunk_id, chunk_index, user_id)
             SELECT $1, $2, i, $3 FROM generate_series(0, $4 - 1) AS i",
        )
        .bind(version_id)
        .bind(chunk_id)
        .bind(a.user_id)
        .bind(n)
        .execute(pool)
        .await
        .expect("refs");
    }

    async fn cleanup(pool: &PgPool, users: &[Uuid]) {
        sqlx::query("DELETE FROM users WHERE id = ANY($1)")
            .bind(users)
            .execute(pool)
            .await
            .expect("cleanup");
    }

    async fn page(
        env: &PgEnv,
        user_id: Uuid,
        storage_id: Uuid,
        cursor: Option<Uuid>,
    ) -> CoreResult<RecoveryExportPageResponse> {
        application::export_page(
            env.clone(),
            user_id,
            RecoveryExportPageRequest { storage_id, cursor },
        )
        .await
    }

    /// Pages through the whole export and returns every page.
    async fn all_pages(env: &PgEnv, a: &Account) -> Vec<RecoveryExportPageResponse> {
        let mut pages = Vec::new();
        let mut cursor = None;
        loop {
            let p = page(env, a.user_id, a.storage_id, cursor)
                .await
                .expect("page");
            cursor = p.next_cursor;
            pages.push(p);
            if cursor.is_none() {
                return pages;
            }
            assert!(pages.len() < 100, "paging does not end");
        }
    }

    /// Only the owner can export a storage: another user's storage and an unknown
    /// id are both 404 NotFound ("storage not found"), and the owner's export
    /// contains only the owner's versions.
    #[tokio::test]
    #[ignore = "needs DATABASE_URL pointing at a migrated throwaway database"]
    async fn foreign_or_unknown_storage_is_not_found_and_exports_are_isolated() {
        let env = env().await;
        let pool = pool(&env);
        let a = account(pool).await;
        let b = account(pool).await;
        let a_versions = versions(pool, &a, 2, completed(), 0).await;
        let _b_versions = versions(pool, &b, 3, completed(), 0).await;

        for storage_id in [b.storage_id, Uuid::now_v7()] {
            let err = page(&env, a.user_id, storage_id, None)
                .await
                .expect_err("must be refused");
            assert!(matches!(err, CoreError::NotFound { .. }), "got {err:?}");
            assert!(err.to_string().contains("storage not found"), "got {err}");
        }

        let own = page(&env, a.user_id, a.storage_id, None)
            .await
            .expect("own");
        let ids: HashSet<Uuid> = own.versions.iter().map(|v| v.id).collect();
        assert_eq!(ids, a_versions.into_iter().collect());
        assert_eq!(own.configs.len(), 1);
        assert_eq!(own.configs[0].id, a.config_id);
        assert_eq!(own.devices.len(), 1);
        assert_eq!(own.devices[0].id, a.device_id);

        cleanup(pool, &[a.user_id, b.user_id]).await;
    }

    /// Exported statuses: UploadCompleted, VerifiedOnRemoteStorage, Restored
    /// (active) and MovedToBin (bin). Uploading, UploadFailed,
    /// VerifiedOnRemoteStorageFailed and Deleted are never exported, and a fresh
    /// Uploading row is not counted as skipped.
    #[tokio::test]
    #[ignore = "needs DATABASE_URL pointing at a migrated throwaway database"]
    async fn status_filter_and_bin_state() {
        let env = env().await;
        let pool = pool(&env);
        let a = account(pool).await;
        let completed = versions(pool, &a, 1, completed(), 0).await[0];
        let verified =
            versions(pool, &a, 1, serde_json::json!("VerifiedOnRemoteStorage"), 0).await[0];
        let restored = versions(pool, &a, 1, serde_json::json!("Restored"), 0).await[0];
        let binned = versions(pool, &a, 1, serde_json::json!("MovedToBin"), 0).await[0];
        for excluded in [
            serde_json::json!("Uploading"),
            serde_json::json!({"UploadFailed": "boom"}),
            serde_json::json!({"VerifiedOnRemoteStorageFailed": "boom"}),
            serde_json::json!("Deleted"),
        ] {
            versions(pool, &a, 1, excluded, 0).await;
        }

        let p = page(&env, a.user_id, a.storage_id, None)
            .await
            .expect("page");
        assert_eq!(p.next_cursor, None);
        assert_eq!(p.skipped_versions, 0);
        let state = |id: Uuid| {
            p.versions
                .iter()
                .find(|v| v.id == id)
                .map(|v| v.state)
                .unwrap_or_else(|| panic!("{id} missing"))
        };
        assert_eq!(p.versions.len(), 4);
        assert_eq!(state(completed), RecoveryExportVersionState::Active);
        assert_eq!(state(verified), RecoveryExportVersionState::Active);
        assert_eq!(state(restored), RecoveryExportVersionState::Active);
        assert_eq!(state(binned), RecoveryExportVersionState::Bin);

        cleanup(pool, &[a.user_id]).await;
    }

    /// 1203 versions page as 500 / 500 / 203, ascending, with no version lost or
    /// repeated; devices and configs only on the first page.
    #[tokio::test]
    #[ignore = "needs DATABASE_URL pointing at a migrated throwaway database"]
    async fn pages_close_at_500_versions_and_extras_are_first_page_only() {
        let env = env().await;
        let pool = pool(&env);
        let a = account(pool).await;
        let all: HashSet<Uuid> = versions(pool, &a, 1203, completed(), 0)
            .await
            .into_iter()
            .collect();

        let pages = all_pages(&env, &a).await;
        let sizes: Vec<usize> = pages.iter().map(|p| p.versions.len()).collect();
        assert_eq!(sizes, vec![500, 500, 203]);
        let seen: Vec<Uuid> = pages
            .iter()
            .flat_map(|p| p.versions.iter().map(|v| v.id))
            .collect();
        assert!(
            seen.windows(2).all(|w| w[0] < w[1]),
            "ascending, no repeats"
        );
        assert_eq!(seen.into_iter().collect::<HashSet<_>>(), all);
        assert_eq!(pages[0].configs.len(), 1);
        assert_eq!(pages[0].devices.len(), 1);
        for later in &pages[1..] {
            assert!(later.configs.is_empty() && later.devices.is_empty());
        }

        cleanup(pool, &[a.user_id]).await;
    }

    /// A page closes at 5000 chunk refs: two 2500-chunk versions fill a page
    /// exactly; with 2000 + 2000 + 2000 the third moves to the next page.
    /// Chunks come back in index order with storage_meta verbatim.
    #[tokio::test]
    #[ignore = "needs DATABASE_URL pointing at a migrated throwaway database"]
    async fn pages_close_at_5000_chunk_refs_without_splitting_a_version() {
        let env = env().await;
        let pool = pool(&env);

        // Exactly at the limit: 2500 + 2500 fit, the 1-chunk version does not.
        let a = account(pool).await;
        let c = chunk(pool, &a, good_meta()).await;
        let mut ids = versions(pool, &a, 3, completed(), 0).await;
        ids.sort();
        refs(pool, &a, ids[0], c, 2500).await;
        refs(pool, &a, ids[1], c, 2500).await;
        refs(pool, &a, ids[2], c, 1).await;
        let pages = all_pages(&env, &a).await;
        let shape: Vec<Vec<usize>> = pages
            .iter()
            .map(|p| p.versions.iter().map(|v| v.chunks.len()).collect())
            .collect();
        assert_eq!(shape, vec![vec![2500, 2500], vec![1]]);
        let meta = serde_json::to_value(&pages[0].versions[0].chunks[0].storage_meta).expect("ser");
        assert_eq!(meta, good_meta());

        // Over the limit: 2000 + 2000 + 2000 -> [2000, 2000], [2000].
        let b = account(pool).await;
        let c = chunk(pool, &b, good_meta()).await;
        let mut ids = versions(pool, &b, 3, completed(), 0).await;
        ids.sort();
        for id in &ids {
            refs(pool, &b, *id, c, 2000).await;
        }
        let shape: Vec<usize> = all_pages(&env, &b)
            .await
            .iter()
            .map(|p| p.versions.len())
            .collect();
        assert_eq!(shape, vec![2, 1]);

        cleanup(pool, &[a.user_id, b.user_id]).await;
    }

    /// A version with more than 5000 chunks is never split or dropped: it gets a
    /// page of its own, between its neighbours.
    #[tokio::test]
    #[ignore = "needs DATABASE_URL pointing at a migrated throwaway database"]
    async fn huge_version_gets_a_page_of_its_own() {
        let env = env().await;
        let pool = pool(&env);
        let a = account(pool).await;
        let c = chunk(pool, &a, good_meta()).await;
        let mut ids = versions(pool, &a, 3, completed(), 0).await;
        ids.sort();
        refs(pool, &a, ids[0], c, 1).await;
        refs(pool, &a, ids[1], c, 6000).await;
        refs(pool, &a, ids[2], c, 1).await;

        let pages = all_pages(&env, &a).await;
        let shape: Vec<Vec<usize>> = pages
            .iter()
            .map(|p| p.versions.iter().map(|v| v.chunks.len()).collect())
            .collect();
        assert_eq!(shape, vec![vec![1], vec![6000], vec![1]]);
        assert_eq!(pages[1].versions[0].id, ids[1]);
        assert!(
            pages[1].versions[0].chunks.iter().all(|ch| ch.size == 4096),
            "every chunk present"
        );

        cleanup(pool, &[a.user_id]).await;
    }

    /// A version with a chunk whose storage_meta does not deserialize is not
    /// exported (no empty-key placeholder) but counted in skipped_versions; a
    /// version stuck Uploading for over 24 hours is counted on the first page
    /// only; one uploading for an hour is not counted.
    #[tokio::test]
    #[ignore = "needs DATABASE_URL pointing at a migrated throwaway database"]
    async fn unreadable_meta_and_stale_uploading_are_counted_not_exported() {
        let env = env().await;
        let pool = pool(&env);
        let a = account(pool).await;
        let good_chunk = chunk(pool, &a, good_meta()).await;
        let bad_chunk = chunk(pool, &a, serde_json::json!({"Bogus": {"x": 1}})).await;
        let mut ids = versions(pool, &a, 2, completed(), 0).await;
        ids.sort();
        refs(pool, &a, ids[0], good_chunk, 1).await;
        // Second version: chunk 0 fine, chunk 1 unreadable.
        refs(pool, &a, ids[1], good_chunk, 1).await;
        sqlx::query(
            "INSERT INTO remote_file_version_chunks (remote_file_version_id, chunk_id, chunk_index, user_id)
             VALUES ($1, $2, 1, $3)",
        )
        .bind(ids[1])
        .bind(bad_chunk)
        .bind(a.user_id)
        .execute(pool)
        .await
        .expect("bad ref");
        versions(pool, &a, 1, serde_json::json!("Uploading"), 25).await;
        versions(pool, &a, 1, serde_json::json!("Uploading"), 1).await;

        let first = page(&env, a.user_id, a.storage_id, None)
            .await
            .expect("page");
        assert_eq!(first.versions.len(), 1);
        assert_eq!(first.versions[0].id, ids[0]);
        assert_eq!(
            first.skipped_versions, 2,
            "1 unreadable + 1 stale uploading"
        );

        // A later page (any cursor) does not count the stuck upload again.
        let later = page(&env, a.user_id, a.storage_id, Some(ids[0]))
            .await
            .expect("later page");
        assert_eq!(
            later.skipped_versions, 1,
            "only the unreadable one in range"
        );
        assert!(later.versions.is_empty());

        cleanup(pool, &[a.user_id]).await;
    }

    /// A retired (replaced) device and its config are still listed, with the
    /// new device, so their versions stay restorable.
    #[tokio::test]
    #[ignore = "needs DATABASE_URL pointing at a migrated throwaway database"]
    async fn retired_devices_are_included() {
        let env = env().await;
        let pool = pool(&env);
        let a = account(pool).await;
        let new_device = device(pool, a.user_id).await;
        let new_config = config(pool, a.user_id, a.storage_id, new_device).await;
        sqlx::query(
            "UPDATE local_devices SET retired_at = now(), replaced_by_device_id = $1 WHERE id = $2",
        )
        .bind(new_device)
        .bind(a.device_id)
        .execute(pool)
        .await
        .expect("retire");
        versions(pool, &a, 1, completed(), 0).await;

        let p = page(&env, a.user_id, a.storage_id, None)
            .await
            .expect("page");
        let devices: HashSet<Uuid> = p.devices.iter().map(|d| d.id).collect();
        assert_eq!(devices, HashSet::from([a.device_id, new_device]));
        let configs: HashSet<Uuid> = p.configs.iter().map(|c| c.id).collect();
        assert_eq!(configs, HashSet::from([a.config_id, new_config]));
        assert_eq!(p.versions.len(), 1);

        cleanup(pool, &[a.user_id]).await;
    }

    /// The setting is on for a new account (column default), can be turned off
    /// and on again, only changes the caller's row, and is NotFound for an
    /// account that does not exist.
    #[tokio::test]
    #[ignore = "needs DATABASE_URL pointing at a migrated throwaway database"]
    async fn settings_default_on_and_update_only_the_caller() {
        let env = env().await;
        let pool = pool(&env);
        let a = account(pool).await;
        let b = account(pool).await;

        let get = |user_id| application::get_settings(env.clone(), user_id);
        let set = |user_id, enabled| {
            application::update_settings(
                env.clone(),
                user_id,
                UpdateRecoveryExportSettingsRequest { enabled },
            )
        };

        assert!(get(a.user_id).await.expect("get").enabled, "default on");
        set(a.user_id, false).await.expect("off");
        assert!(!get(a.user_id).await.expect("get").enabled);
        assert!(
            get(b.user_id).await.expect("get").enabled,
            "other user unchanged"
        );
        set(a.user_id, true).await.expect("on");
        assert!(get(a.user_id).await.expect("get").enabled);

        let ghost = Uuid::now_v7();
        assert!(matches!(get(ghost).await, Err(CoreError::NotFound { .. })));
        assert!(matches!(
            set(ghost, false).await,
            Err(CoreError::NotFound { .. })
        ));

        cleanup(pool, &[a.user_id, b.user_id]).await;
    }
}
