-- PRICE-1: limits for the Free, Plus and Plus Lifetime plans.
--
-- Internal tier names are unchanged; only their limits move:
--   free     ("Free")          1 computer, 1 backup configuration, no schedule,
--                              30 days of version history (was 7).
--   starter  ("Plus", annual)  3 computers, unlimited backup configurations (was 3),
--                              scheduled backups, unlimited version history.
--   lifetime ("Plus Lifetime") 3 computers (was unlimited), otherwise as Plus.
--   pro      (no longer sold)  unchanged: unlimited.
--
-- Data-only and idempotent: re-running sets the same values. Accounts that
-- already have more computers than the new limit keep every existing computer
-- and its backups; the limit is only checked when a new computer is added.
--
-- Self-hosted servers with BILLING_MODE=disabled never read this table (every
-- user gets unlimited limits). See "Plan limits" in README.md to change these rows.
--
-- Keep in sync with SubscriptionTier::limits() in rust/api_types/src/subscription.rs.

UPDATE tier_limits
SET max_devices = 1,
    max_backup_configs = 1,
    auto_backup_enabled = FALSE,
    metadata_retention_days = 30,
    updated_at = NOW()
WHERE tier = 'free';

UPDATE tier_limits
SET max_devices = 3,
    max_backup_configs = NULL,
    auto_backup_enabled = TRUE,
    metadata_retention_days = NULL,
    updated_at = NOW()
WHERE tier IN ('starter', 'lifetime');
