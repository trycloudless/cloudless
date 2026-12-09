use api_types::{
    local_device::{
        CreateLocalDeviceRequest, CreateLocalDeviceResponse, DeviceSummary,
        GetLocalDeviceByPhysicalIdResponse, GetOrCreateLocalDeviceResponse, ListAllDevicesResponse,
        ListDevicesByPlatformResponse, ReplaceLocalDeviceRequest, ReplaceLocalDeviceResponse,
    },
    security_event::SecurityEventType,
};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use crate::{
    core::{
        CoreError, CoreResult,
        ports::{CreateDeviceOutcome, LocalDeviceRepo, ReplaceDeviceOutcome},
    },
    infra::psql::map_sqlx_error,
};

#[derive(Clone)]
pub struct PgLocalDeviceRepo {
    pub pool: PgPool,
}

impl PgLocalDeviceRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

/// One `local_devices` row as the API returns it. `query_as!` maps into this one
/// type so every lookup shares the same column list and mapping.
struct DeviceRow {
    id: Uuid,
    physical_device_id: String,
    display_name: Option<String>,
    platform: String,
    created_at: DateTime<Utc>,
    retired_at: Option<DateTime<Utc>>,
    replaced_by_device_id: Option<Uuid>,
}

impl From<DeviceRow> for GetLocalDeviceByPhysicalIdResponse {
    fn from(r: DeviceRow) -> Self {
        Self {
            id: r.id,
            physical_device_id: r.physical_device_id,
            display_name: r.display_name,
            platform: r.platform,
            created_at: r.created_at,
            retired_at: r.retired_at,
            replaced_by_device_id: r.replaced_by_device_id,
        }
    }
}

impl DeviceRow {
    /// Converts to the get-or-create shape used inside a replace response.
    fn into_get_or_create(self, was_created: bool) -> GetOrCreateLocalDeviceResponse {
        GetOrCreateLocalDeviceResponse {
            id: self.id,
            physical_device_id: self.physical_device_id,
            display_name: self.display_name,
            platform: self.platform,
            created_at: self.created_at,
            was_created,
            retired_at: self.retired_at,
            replaced_by_device_id: self.replaced_by_device_id,
        }
    }
}

/// Turns a by-physical-id lookup result into the API response. No row means this
/// machine is not registered for the user, which is an expected answer (the client
/// then offers to register or replace a computer), so it is `NotFound` (HTTP 404),
/// not a database error (HTTP 500).
fn device_or_not_found(row: Option<DeviceRow>) -> CoreResult<GetLocalDeviceByPhysicalIdResponse> {
    row.map(Into::into)
        .ok_or_else(|| CoreError::not_found("device not found"))
}

/// Key of the per-user advisory lock that serialises device registrations and
/// replacements. (The `replace_device:` prefix predates registrations using it.)
fn device_lock_key(user_id: Uuid) -> String {
    format!("replace_device:{user_id}")
}

/// Postgres SQLSTATE for unique_violation.
const UNIQUE_VIOLATION: &str = "23505";

/// Maps a unique violation on this machine's physical id (a concurrent
/// get-or-create registered it between our check and our insert) to a 409, so the
/// client can re-resolve instead of seeing a 500.
fn map_replace_insert_error(error: sqlx::Error) -> CoreError {
    if let sqlx::Error::Database(db_err) = &error
        && db_err.code().as_deref() == Some(UNIQUE_VIOLATION)
    {
        return CoreError::conflict(
            "this computer was registered while replacing; please try again",
        );
    }
    map_sqlx_error(error)
}

#[async_trait]
impl LocalDeviceRepo for PgLocalDeviceRepo {
    async fn create(
        &self,
        user_id: Uuid,
        local_device: CreateLocalDeviceRequest,
        max_devices: Option<u32>,
    ) -> CoreResult<CreateDeviceOutcome> {
        let mut tx = self.pool.begin().await.map_err(map_sqlx_error)?;

        // Same per-user lock as `replace`: registrations and replacements of one
        // user run one at a time, so the count below can't go stale before the
        // insert commits.
        let lock_key = device_lock_key(user_id);
        sqlx::query!(
            r#"SELECT pg_advisory_xact_lock(hashtextextended($1, 0))"#,
            lock_key,
        )
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        if let Some(max) = max_devices {
            // Retired (replaced) devices don't count towards the limit.
            let active = sqlx::query!(
                r#"SELECT COUNT(*) AS "count!" FROM local_devices WHERE user_id = $1 AND retired_at IS NULL"#,
                user_id
            )
            .fetch_one(&mut *tx)
            .await
            .map_err(map_sqlx_error)?
            .count;
            if active >= i64::from(max) {
                tx.rollback().await.map_err(map_sqlx_error)?;
                return Ok(CreateDeviceOutcome::LimitReached);
            }
        }

        let id = Uuid::now_v7();
        let row = sqlx::query!(
            r#"
            INSERT INTO local_devices (id, user_id, physical_device_id, display_name, platform)
            VALUES ($1, $2, $3, $4, $5)
            RETURNING id, physical_device_id, display_name, platform, created_at
            "#,
            id,
            user_id,
            local_device.physical_device_id,
            local_device.display_name,
            local_device.platform
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        tx.commit().await.map_err(map_sqlx_error)?;

        Ok(CreateDeviceOutcome::Created(CreateLocalDeviceResponse {
            id: row.id,
            physical_device_id: row.physical_device_id,
            display_name: row.display_name,
            platform: row.platform,
            created_at: row.created_at,
        }))
    }

    async fn get_by_physical_id(
        &self,
        user_id: Uuid,
        physical_device_id: &str,
    ) -> CoreResult<GetLocalDeviceByPhysicalIdResponse> {
        let row = sqlx::query_as!(
            DeviceRow,
            r#"
            SELECT id, physical_device_id, display_name, platform, created_at,
                   retired_at, replaced_by_device_id
            FROM local_devices
            WHERE user_id = $1 AND physical_device_id = $2
            "#,
            user_id,
            physical_device_id
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(map_sqlx_error)?;

        device_or_not_found(row)
    }

    async fn list_by_platform(
        &self,
        user_id: Uuid,
        platform: &str,
    ) -> CoreResult<ListDevicesByPlatformResponse> {
        // Active devices only: this list feeds the mobile device picker, which
        // auto-adopts a lone device. A retired phone must never be adopted again.
        let rows = sqlx::query_as!(
            DeviceRow,
            r#"
            SELECT id, physical_device_id, display_name, platform, created_at,
                   retired_at, replaced_by_device_id
            FROM local_devices
            WHERE user_id = $1 AND platform = $2 AND retired_at IS NULL
            ORDER BY created_at DESC
            "#,
            user_id,
            platform
        )
        .fetch_all(&self.pool)
        .await
        .map_err(map_sqlx_error)?;

        let devices = rows
            .into_iter()
            .map(|row| DeviceSummary {
                id: row.id,
                physical_device_id: row.physical_device_id,
                display_name: row.display_name,
                platform: row.platform,
                created_at: row.created_at,
                retired_at: row.retired_at,
                replaced_by_device_id: row.replaced_by_device_id,
                last_backup_at: None,
            })
            .collect();

        Ok(ListDevicesByPlatformResponse { devices })
    }

    async fn list_all(&self, user_id: Uuid) -> CoreResult<ListAllDevicesResponse> {
        // Retired devices are included so the UI can label a replaced computer's
        // folders. last_backup_at = latest finished backup over the device's folders
        // ("completed_with_errors" still backed most files up).
        let rows = sqlx::query!(
            r#"
            SELECT d.id, d.physical_device_id, d.display_name, d.platform, d.created_at,
                   d.retired_at, d.replaced_by_device_id,
                   (SELECT MAX(j.completed_at)
                      FROM backup_jobs j
                      JOIN backup_config c ON c.id = j.backup_config_id
                     WHERE c.local_device_id = d.id
                       AND c.user_id = d.user_id
                       AND j.status IN ('completed', 'completed_with_errors')
                   ) AS last_backup_at
            FROM local_devices d
            WHERE d.user_id = $1
            ORDER BY d.created_at DESC
            "#,
            user_id
        )
        .fetch_all(&self.pool)
        .await
        .map_err(map_sqlx_error)?;

        let devices = rows
            .into_iter()
            .map(|row| DeviceSummary {
                id: row.id,
                physical_device_id: row.physical_device_id,
                display_name: row.display_name,
                platform: row.platform,
                created_at: row.created_at,
                retired_at: row.retired_at,
                replaced_by_device_id: row.replaced_by_device_id,
                last_backup_at: row.last_backup_at,
            })
            .collect();

        Ok(ListAllDevicesResponse { devices })
    }

    async fn find_matching_device(
        &self,
        user_id: Uuid,
        physical_device_id: &str,
        platform: &str,
        display_name: Option<&str>,
    ) -> CoreResult<Option<GetLocalDeviceByPhysicalIdResponse>> {
        // Retired rows are returned as they are (retired_at set): a replaced computer
        // that comes back gets its own old device, never a new one, and its writes
        // are then refused by the server.
        let row = if !physical_device_id.is_empty() {
            // Desktop devices carry a stable physical_device_id (machine_uid): exact match.
            sqlx::query_as!(
                DeviceRow,
                r#"
                SELECT id, physical_device_id, display_name, platform, created_at,
                       retired_at, replaced_by_device_id
                FROM local_devices
                WHERE user_id = $1 AND physical_device_id = $2
                "#,
                user_id,
                physical_device_id
            )
            .fetch_optional(&self.pool)
            .await
            .map_err(map_sqlx_error)?
        } else {
            // Mobile devices have no stable id — match on (platform, display_name) instead.
            // `display_name = $3` uses SQL equality semantics, so two devices with a NULL
            // display_name never match each other (NULL <> NULL) and are never merged.
            sqlx::query_as!(
                DeviceRow,
                r#"
                SELECT id, physical_device_id, display_name, platform, created_at,
                       retired_at, replaced_by_device_id
                FROM local_devices
                WHERE user_id = $1 AND physical_device_id = '' AND platform = $2 AND display_name = $3
                "#,
                user_id,
                platform,
                display_name
            )
            .fetch_optional(&self.pool)
            .await
            .map_err(map_sqlx_error)?
        };
        Ok(row.map(Into::into))
    }

    async fn replace(
        &self,
        user_id: Uuid,
        request: &ReplaceLocalDeviceRequest,
        cooldown_since: Option<DateTime<Utc>>,
        user_agent: Option<String>,
    ) -> CoreResult<ReplaceDeviceOutcome> {
        let mut tx = self.pool.begin().await.map_err(map_sqlx_error)?;

        // Serialise all replaces of one user, so two concurrent replaces can't both
        // pass the cooldown check or both claim this machine.
        let lock_key = device_lock_key(user_id);
        sqlx::query!(
            r#"SELECT pg_advisory_xact_lock(hashtextextended($1, 0))"#,
            lock_key,
        )
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        // Lock the old device. FOR UPDATE serialises with the FOR SHARE taken by
        // config / backup-job / file-version writes for that device, so no write can
        // land in its namespace after this transaction commits.
        let old = sqlx::query_as!(
            DeviceRow,
            r#"
            SELECT id, physical_device_id, display_name, platform, created_at,
                   retired_at, replaced_by_device_id
            FROM local_devices
            WHERE id = $1 AND user_id = $2
            FOR UPDATE
            "#,
            request.replaced_device_id,
            user_id
        )
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?
        .ok_or_else(|| CoreError::not_found("device"))?;

        // Already retired: replay if it was this machine that replaced it (a retry of a
        // request that committed), otherwise refuse. Checked before the cooldown so a
        // retry right after a successful replace is never refused.
        if let (Some(retired_at), Some(replaced_by)) = (old.retired_at, old.replaced_by_device_id) {
            let replacement = sqlx::query_as!(
                DeviceRow,
                r#"
                SELECT id, physical_device_id, display_name, platform, created_at,
                       retired_at, replaced_by_device_id
                FROM local_devices
                WHERE id = $1 AND user_id = $2
                "#,
                replaced_by,
                user_id
            )
            .fetch_one(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;

            if replacement.physical_device_id == request.physical_device_id
                && replacement.retired_at.is_none()
            {
                tx.commit().await.map_err(map_sqlx_error)?;
                return Ok(ReplaceDeviceOutcome::Done(ReplaceLocalDeviceResponse {
                    device: replacement.into_get_or_create(false),
                    replaced_device_id: old.id,
                    replaced_at: retired_at,
                }));
            }
            return Err(CoreError::conflict(
                "that computer was already replaced by another computer",
            ));
        }

        if old.physical_device_id == request.physical_device_id {
            return Err(CoreError::conflict("a computer can't replace itself"));
        }

        // This machine's existing row, if any. An active one means there is nothing
        // to replace. A retired one is this machine coming back ("make this my
        // computer again"): it is reactivated below, because its physical id is
        // unique per user and it is this machine's own namespace (no merge).
        let this_machine = sqlx::query_as!(
            DeviceRow,
            r#"
            SELECT id, physical_device_id, display_name, platform, created_at,
                   retired_at, replaced_by_device_id
            FROM local_devices
            WHERE user_id = $1 AND physical_device_id = $2
            FOR UPDATE
            "#,
            user_id,
            request.physical_device_id
        )
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        if this_machine
            .as_ref()
            .is_some_and(|d| d.retired_at.is_none())
        {
            return Err(CoreError::conflict(
                "this computer is already registered on your account",
            ));
        }

        if let Some(since) = cooldown_since {
            // Latest replacement = newest retired_at among currently retired devices.
            // (A reactivated device loses its retired_at, but only through a newer
            // replacement, which leaves a newer retired_at behind.)
            let last = sqlx::query!(
                r#"
                SELECT MAX(retired_at) AS last_replaced_at
                FROM local_devices
                WHERE user_id = $1 AND retired_at IS NOT NULL
                "#,
                user_id
            )
            .fetch_one(&mut *tx)
            .await
            .map_err(map_sqlx_error)?
            .last_replaced_at;

            if let Some(last_replaced_at) = last
                && last_replaced_at >= since
            {
                return Ok(ReplaceDeviceOutcome::CooldownActive { last_replaced_at });
            }
        }

        let (new_device, was_created) = match this_machine {
            Some(retired_self) => {
                let row = sqlx::query_as!(
                    DeviceRow,
                    r#"
                    UPDATE local_devices
                    SET retired_at = NULL, replaced_by_device_id = NULL
                    WHERE id = $1 AND user_id = $2
                    RETURNING id, physical_device_id, display_name, platform, created_at,
                              retired_at, replaced_by_device_id
                    "#,
                    retired_self.id,
                    user_id
                )
                .fetch_one(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
                (row, false)
            }
            None => {
                let row = sqlx::query_as!(
                    DeviceRow,
                    r#"
                    INSERT INTO local_devices (id, user_id, physical_device_id, display_name, platform)
                    VALUES ($1, $2, $3, $4, $5)
                    RETURNING id, physical_device_id, display_name, platform, created_at,
                              retired_at, replaced_by_device_id
                    "#,
                    Uuid::now_v7(),
                    user_id,
                    request.physical_device_id,
                    request.display_name,
                    request.platform
                )
                .fetch_one(&mut *tx)
                .await
                .map_err(map_replace_insert_error)?;
                (row, true)
            }
        };

        let retired_at = sqlx::query!(
            r#"
            UPDATE local_devices
            SET retired_at = now(), replaced_by_device_id = $3
            WHERE id = $1 AND user_id = $2
            RETURNING retired_at AS "retired_at!"
            "#,
            old.id,
            user_id,
            new_device.id
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?
        .retired_at;

        // Pause the old computer's folders: old app versions skip inactive configs in
        // their scheduler instead of failing every interval. Nothing else is touched:
        // configs, versions, jobs and chunks stay, and stay restorable.
        sqlx::query!(
            r#"UPDATE backup_config SET is_active = false WHERE local_device_id = $1 AND user_id = $2"#,
            old.id,
            user_id
        )
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        sqlx::query!(
            r#"
            INSERT INTO security_events (id, user_id, event_type, physical_device_id, ip_address, user_agent)
            VALUES ($1, $2, $3, $4, NULL, $5)
            "#,
            Uuid::now_v7(),
            user_id,
            SecurityEventType::ReplaceDevice.to_string(),
            request.physical_device_id,
            user_agent,
        )
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        tx.commit().await.map_err(map_sqlx_error)?;

        tracing::info!(
            %user_id,
            replaced_device_id = %old.id,
            new_device_id = %new_device.id,
            reactivated = !was_created,
            "device replaced"
        );

        Ok(ReplaceDeviceOutcome::Done(ReplaceLocalDeviceResponse {
            device: new_device.into_get_or_create(was_created),
            replaced_device_id: old.id,
            replaced_at: retired_at,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A row for the lookup tests; the values only need to survive the mapping.
    fn sample_row() -> DeviceRow {
        DeviceRow {
            id: Uuid::now_v7(),
            physical_device_id: "mac-001".into(),
            display_name: Some("MacBook Pro".into()),
            platform: "macos".into(),
            created_at: Utc::now(),
            retired_at: None,
            replaced_by_device_id: None,
        }
    }

    /// An unknown machine id must be NotFound (HTTP 404), not a database error
    /// (HTTP 500): the desktop client reads NotFound as "this computer is new" and
    /// moves on to register / choose / replace a computer.
    #[test]
    fn missing_device_is_not_found() {
        let err = device_or_not_found(None).expect_err("no row must be an error");
        assert!(matches!(err, CoreError::NotFound { .. }), "got {err:?}");
        assert!(err.to_string().contains("device not found"));
    }

    /// A known machine id still returns the device with every field mapped.
    #[test]
    fn existing_device_is_returned() {
        let row = sample_row();
        let id = row.id;
        let device = device_or_not_found(Some(row)).expect("row must map to a device");
        assert_eq!(device.id, id);
        assert_eq!(device.physical_device_id, "mac-001");
        assert_eq!(device.display_name.as_deref(), Some("MacBook Pro"));
        assert_eq!(device.platform, "macos");
        assert!(device.retired_at.is_none());
    }
}
