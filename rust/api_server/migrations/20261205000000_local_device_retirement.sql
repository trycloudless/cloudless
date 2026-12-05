-- Replacing a computer (DEV-1).
--
-- When a user moves to a new computer, the old device is *retired*, never deleted:
-- deleting a local_devices row would cascade-delete its backup history
-- (backup_config.local_device_id and remote_file_versions.device_id are
-- ON DELETE CASCADE), and GC would then delete the chunks.
--
-- A retired device:
--   * keeps all its configs, versions, jobs and chunks (restorable from any device);
--   * does not count towards the plan's device or folder limits;
--   * is refused new writes (configs, backup jobs, file versions) by the server.
--
-- Purely additive: nullable columns, no backfill, every existing row stays active.

ALTER TABLE local_devices
    ADD COLUMN IF NOT EXISTS retired_at TIMESTAMPTZ NULL,
    ADD COLUMN IF NOT EXISTS replaced_by_device_id UUID NULL;

-- Retired <=> has a replacement; a device can't replace itself.
ALTER TABLE local_devices
    ADD CONSTRAINT local_devices_retirement_consistent
        CHECK ((retired_at IS NULL) = (replaced_by_device_id IS NULL)
               AND replaced_by_device_id IS DISTINCT FROM id);

-- The replacement must belong to the same user (composite FK, like the other
-- device-scoped references; local_devices_id_user_id_key provides the target).
ALTER TABLE local_devices
    ADD CONSTRAINT local_devices_replaced_by_owned_by_user
        FOREIGN KEY (replaced_by_device_id, user_id) REFERENCES local_devices(id, user_id);

-- Limit counting only looks at active devices.
CREATE INDEX IF NOT EXISTS idx_local_devices_user_active
    ON local_devices(user_id) WHERE retired_at IS NULL;

-- Audit trail for replacements. Constraint name verified against a database migrated
-- to 20261203000000 (it is the default name Postgres gave the inline CHECK in
-- 20260101000000_schema.sql).
ALTER TABLE security_events DROP CONSTRAINT security_events_event_type_check;
ALTER TABLE security_events ADD CONSTRAINT security_events_event_type_check CHECK (event_type IN (
    'export_recovery_key',
    'change_recovery_key',
    'recover_with_recovery_key',
    'change_password',
    'replace_device'
));
