-- Restore jobs can be interrupted (app closed, connection lost) and resumed.
--
-- 1. 'interrupted' status: a job left 'running' when the app restarts is marked
--    'interrupted' instead of staying 'running' forever; only interrupted jobs can
--    be resumed.
-- 2. device_id: which device ran the restore. Restored files live on that device's
--    disk, so marking stale jobs and resuming them must be scoped to the device;
--    otherwise unlocking device A would interrupt a restore that is live on device B.
--    Nullable: rows created before this migration have no device and are treated as
--    belonging to whichever of the user's devices resumes them first.

ALTER TABLE restore_jobs
    DROP CONSTRAINT IF EXISTS restore_jobs_status_check,
    ADD CONSTRAINT restore_jobs_status_check
        CHECK (status IN ('running', 'completed', 'failed', 'interrupted'));

ALTER TABLE restore_jobs
    ADD COLUMN IF NOT EXISTS device_id UUID NULL;

-- Ownership enforced by a composite FK, like other device-scoped tables:
-- the device must belong to the job's user.
ALTER TABLE restore_jobs
    ADD CONSTRAINT restore_jobs_device_owned_by_user
        FOREIGN KEY (device_id, user_id) REFERENCES local_devices(id, user_id);

CREATE INDEX IF NOT EXISTS idx_restore_jobs_user_device_status
    ON restore_jobs(user_id, device_id, status);
