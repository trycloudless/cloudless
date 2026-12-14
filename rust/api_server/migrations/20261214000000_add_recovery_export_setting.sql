-- Server-free recovery (REC, decision D4): account-wide on/off switch for the
-- recovery index the desktop app writes into the user's own storage.
--
-- The app reads this before each export and only writes the index when it is
-- on. Turning it off only stops new writes; it never deletes anything.
--
-- Default ON, for new and existing accounts alike: existing rows get `true`.
-- The server itself never gates the export endpoint on this value; the client
-- decides.
--
-- Purely additive and idempotent: one NOT NULL column with a constant default
-- (no table rewrite on PostgreSQL 11+), no backfill, no constraint. A server
-- built before this migration never reads or writes the column, so rolling the
-- server back needs no down-migration.

ALTER TABLE users ADD COLUMN IF NOT EXISTS recovery_export_enabled BOOLEAN NOT NULL DEFAULT true;
