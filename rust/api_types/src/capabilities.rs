//! What an account is allowed to do, without naming any plan or price.
//!
//! The server resolves a [`Capabilities`] value per user (self-hosted servers
//! return [`Capabilities::unlimited`]). A hosted deployment may add display data
//! ([`PlanDisplay`]) chosen by the server; the app shows it as-is and never
//! derives plan names, prices or URLs itself.
//!
//! When a request would go over a capability, the server answers with
//! [`crate::error::ApiError::LimitReached`], which names the [`LimitKind`].

use serde::{Deserialize, Serialize};

/// What this account may do. `None` on a numeric limit means unlimited.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    /// Most computers (active devices) the account can have. Replaced
    /// (retired) computers don't count.
    pub max_devices: Option<u32>,
    /// Most backup configurations the account can have. Configurations of a
    /// replaced computer don't count.
    pub max_backup_configs: Option<u32>,
    /// Whether the app may run backups on a schedule. Enforced by the app only:
    /// the server can't tell a scheduled backup from a manual one.
    pub scheduled_backups: bool,
    /// Shortest allowed schedule interval, in seconds. `None` means any interval.
    /// Enforced by the app only (schedule picker and scheduler start), like
    /// `scheduled_backups`.
    #[serde(default)]
    pub min_schedule_interval_secs: Option<u32>,
    /// How many days of version history the account can see. Older versions
    /// stay stored (nothing is deleted) and the newest version of each file is
    /// always visible.
    pub history_days: Option<u32>,
    /// At most one computer replacement per this many days. `None` means no
    /// cooldown.
    #[serde(default)]
    pub replace_cooldown_days: Option<u32>,
}

impl Capabilities {
    /// No limits at all: the self-hosted default.
    pub const fn unlimited() -> Self {
        Self {
            max_devices: None,
            max_backup_configs: None,
            scheduled_backups: true,
            min_schedule_interval_secs: None,
            history_days: None,
            replace_cooldown_days: None,
        }
    }

    /// Whether one more computer fits, given `active` computers today.
    pub fn allows_another_device(&self, active: u32) -> bool {
        self.max_devices.is_none_or(|max| active < max)
    }

    /// Whether one more backup configuration fits, given `count` today.
    pub fn allows_another_backup_config(&self, count: u32) -> bool {
        self.max_backup_configs.is_none_or(|max| count < max)
    }

    /// Whether a schedule that runs every `interval_minutes` respects
    /// `min_schedule_interval_secs`. Says nothing about `scheduled_backups`;
    /// callers check that separately.
    pub fn allows_schedule_interval_minutes(&self, interval_minutes: u64) -> bool {
        self.min_schedule_interval_secs
            .is_none_or(|min| interval_minutes.saturating_mul(60) >= u64::from(min))
    }

    /// `interval_minutes`, raised to the shortest allowed interval when it is
    /// shorter (a saved schedule from before the limit applied). The minimum is
    /// rounded up to whole minutes so the result always passes
    /// [`Self::allows_schedule_interval_minutes`].
    pub fn clamp_schedule_interval_minutes(&self, interval_minutes: u64) -> u64 {
        match self.min_schedule_interval_secs {
            Some(min) => interval_minutes.max(u64::from(min).div_ceil(60)),
            None => interval_minutes,
        }
    }
}

impl Default for Capabilities {
    /// Defaults to [`Capabilities::unlimited`].
    fn default() -> Self {
        Self::unlimited()
    }
}

/// Display data chosen by the server. The app shows it as-is and never
/// derives any of it. Absent on self-hosted servers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanDisplay {
    /// Short name of the account's plan, shown on the plan card.
    #[serde(default)]
    pub label: Option<String>,
    /// Web page where the user can get more (opened in the browser).
    #[serde(default)]
    pub upgrade_url: Option<String>,
    /// Web page where the user can manage their account (opened in the browser).
    #[serde(default)]
    pub manage_url: Option<String>,
}

/// Body of `GET /api/account/capabilities` and part of the login response.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilitiesResponse {
    pub capabilities: Capabilities,
    /// Display data from the server; `None` on self-hosted servers.
    #[serde(default)]
    pub plan: Option<PlanDisplay>,
}

impl CapabilitiesResponse {
    /// The upgrade page the server offered, if any.
    pub fn upgrade_url(&self) -> Option<&str> {
        self.plan.as_ref().and_then(|p| p.upgrade_url.as_deref())
    }
}

/// Which capability a request ran into. Sent as a snake_case string; a value a
/// client doesn't know yet parses as [`LimitKind::Unknown`] so a newer server
/// never breaks an older client.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LimitKind {
    MaxDevices,
    MaxBackupConfigs,
    ScheduledBackups,
    ScheduleInterval,
    HistoryDays,
    ReplaceCooldown,
    #[serde(other)]
    Unknown,
}

impl LimitKind {
    /// Plan-free sentence shown when the server sent no message of its own.
    /// `allowed` is the limit's value (a count, or days for history and
    /// cooldown, or seconds for the schedule interval) when known.
    pub fn default_message(self, allowed: Option<u32>) -> String {
        match (self, allowed) {
            (Self::MaxDevices, Some(n)) => {
                format!("Your plan includes up to {n} {}.", plural(n, "computer"))
            }
            (Self::MaxDevices, None) => "Your plan doesn't include more computers.".to_string(),
            (Self::MaxBackupConfigs, Some(n)) => format!(
                "Your plan includes up to {n} {}.",
                plural(n, "backup folder")
            ),
            (Self::MaxBackupConfigs, None) => {
                "Your plan doesn't include more backup folders.".to_string()
            }
            (Self::ScheduledBackups, _) => {
                "Scheduled backups aren't included in your plan.".to_string()
            }
            (Self::ScheduleInterval, Some(secs)) => format!(
                "Your plan runs scheduled backups at most every {}.",
                describe_interval(secs)
            ),
            (Self::ScheduleInterval, None) => {
                "Your plan doesn't include this backup schedule.".to_string()
            }
            (Self::HistoryDays, Some(n)) => format!(
                "Your plan shows {n} {} of version history.",
                plural(n, "day")
            ),
            (Self::HistoryDays, None) => {
                "Your plan doesn't include older version history.".to_string()
            }
            (Self::ReplaceCooldown, Some(n)) => format!(
                "Your plan allows one computer replacement every {n} {}.",
                plural(n, "day")
            ),
            (Self::ReplaceCooldown, None) => {
                "Your plan doesn't allow another computer replacement yet.".to_string()
            }
            (Self::Unknown, _) => "Your plan doesn't include this.".to_string(),
        }
    }
}

/// `"1 computer"` / `"2 computers"`: English plural for the default messages.
fn plural(n: u32, noun: &str) -> String {
    if n == 1 {
        noun.to_string()
    } else {
        format!("{noun}s")
    }
}

/// Human wording for an interval in seconds: whole weeks, days or hours when it
/// divides evenly, otherwise minutes.
fn describe_interval(secs: u32) -> String {
    const HOUR: u32 = 3600;
    const DAY: u32 = 24 * HOUR;
    const WEEK: u32 = 7 * DAY;
    let (n, unit) = if secs >= WEEK && secs.is_multiple_of(WEEK) {
        (secs / WEEK, "week")
    } else if secs >= DAY && secs.is_multiple_of(DAY) {
        (secs / DAY, "day")
    } else if secs >= HOUR && secs.is_multiple_of(HOUR) {
        (secs / HOUR, "hour")
    } else {
        (secs.div_ceil(60).max(1), "minute")
    };
    if n == 1 {
        unit.to_string()
    } else {
        format!("{n} {unit}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Capabilities with only a minimum schedule interval set.
    fn with_min_interval(secs: Option<u32>) -> Capabilities {
        Capabilities {
            min_schedule_interval_secs: secs,
            ..Capabilities::unlimited()
        }
    }

    /// No minimum: every interval is allowed and nothing is clamped.
    #[test]
    fn schedule_interval_without_minimum_allows_anything() {
        let caps = with_min_interval(None);
        assert!(caps.allows_schedule_interval_minutes(1));
        assert_eq!(caps.clamp_schedule_interval_minutes(15), 15);
    }

    /// A weekly minimum refuses daily schedules, accepts exactly a week and
    /// longer, and raises a shorter saved interval to one week.
    #[test]
    fn schedule_interval_respects_weekly_minimum() {
        let week_secs = 7 * 24 * 3600;
        let caps = with_min_interval(Some(week_secs));
        assert!(!caps.allows_schedule_interval_minutes(24 * 60));
        assert!(caps.allows_schedule_interval_minutes(7 * 24 * 60));
        assert!(caps.allows_schedule_interval_minutes(14 * 24 * 60));
        assert_eq!(caps.clamp_schedule_interval_minutes(60), 7 * 24 * 60);
        // Already long enough: unchanged.
        assert_eq!(
            caps.clamp_schedule_interval_minutes(14 * 24 * 60),
            14 * 24 * 60
        );
    }

    /// A minimum that isn't a whole number of minutes rounds up, so the
    /// clamped interval is itself allowed.
    #[test]
    fn clamped_interval_is_always_allowed() {
        let caps = with_min_interval(Some(90));
        let clamped = caps.clamp_schedule_interval_minutes(1);
        assert_eq!(clamped, 2);
        assert!(caps.allows_schedule_interval_minutes(clamped));
    }

    /// Self-hosted servers send this: nothing is capped and scheduling is on.
    #[test]
    fn unlimited_has_no_caps() {
        let c = Capabilities::unlimited();
        assert_eq!(c.max_devices, None);
        assert_eq!(c.max_backup_configs, None);
        assert!(c.scheduled_backups);
        assert_eq!(c.min_schedule_interval_secs, None);
        assert_eq!(c.history_days, None);
        assert_eq!(c.replace_cooldown_days, None);
        assert_eq!(Capabilities::default(), c);
    }

    /// "Another one fits" means strictly below the cap; unlimited always fits.
    #[test]
    fn allows_another_respects_caps() {
        let capped = Capabilities {
            max_devices: Some(1),
            max_backup_configs: Some(3),
            ..Capabilities::unlimited()
        };
        assert!(capped.allows_another_device(0));
        assert!(!capped.allows_another_device(1));
        // Over the cap (e.g. the limit was lowered later) still refuses more.
        assert!(!capped.allows_another_device(5));
        assert!(capped.allows_another_backup_config(2));
        assert!(!capped.allows_another_backup_config(3));

        let open = Capabilities::unlimited();
        assert!(open.allows_another_device(u32::MAX));
        assert!(open.allows_another_backup_config(u32::MAX));
    }

    /// The optional fields may be missing on the wire and then mean "no limit".
    #[test]
    fn optional_fields_default_when_missing() {
        let json = r#"{"max_devices":1,"max_backup_configs":1,"scheduled_backups":false,"history_days":7}"#;
        let c: Capabilities = serde_json::from_str(json).expect("parse");
        assert_eq!(c.min_schedule_interval_secs, None);
        assert_eq!(c.replace_cooldown_days, None);
        assert_eq!(c.max_devices, Some(1));
    }

    /// Self-hosted responses carry no plan block; the app then hides the plan card.
    #[test]
    fn response_without_plan_parses() {
        let json = serde_json::json!({ "capabilities": Capabilities::unlimited() });
        let r: CapabilitiesResponse = serde_json::from_value(json).expect("parse");
        assert_eq!(r.plan, None);
        assert_eq!(r.upgrade_url(), None);
    }

    /// The upgrade URL comes straight from the server's plan block.
    #[test]
    fn upgrade_url_reads_plan_block() {
        let r = CapabilitiesResponse {
            capabilities: Capabilities::unlimited(),
            plan: Some(PlanDisplay {
                label: Some("Basic".into()),
                upgrade_url: Some("https://example.com/up".into()),
                manage_url: None,
            }),
        };
        assert_eq!(r.upgrade_url(), Some("https://example.com/up"));
    }

    /// Wire names are stable snake_case strings; unknown ones don't fail.
    #[test]
    fn limit_kind_wire_names() {
        assert_eq!(
            serde_json::to_string(&LimitKind::MaxDevices).expect("ser"),
            r#""max_devices""#
        );
        assert_eq!(
            serde_json::to_string(&LimitKind::ReplaceCooldown).expect("ser"),
            r#""replace_cooldown""#
        );
        let k: LimitKind = serde_json::from_str(r#""something_new""#).expect("parse");
        assert_eq!(k, LimitKind::Unknown);
    }

    /// Default messages never name a plan and use the right plural.
    #[test]
    fn default_messages_are_plan_free() {
        assert_eq!(
            LimitKind::MaxDevices.default_message(Some(1)),
            "Your plan includes up to 1 computer."
        );
        assert_eq!(
            LimitKind::MaxBackupConfigs.default_message(Some(3)),
            "Your plan includes up to 3 backup folders."
        );
        assert_eq!(
            LimitKind::ScheduledBackups.default_message(None),
            "Scheduled backups aren't included in your plan."
        );
        assert_eq!(
            LimitKind::ScheduleInterval.default_message(Some(7 * 24 * 3600)),
            "Your plan runs scheduled backups at most every week."
        );
        assert_eq!(
            LimitKind::ScheduleInterval.default_message(Some(6 * 3600)),
            "Your plan runs scheduled backups at most every 6 hours."
        );
        assert_eq!(
            LimitKind::ScheduleInterval.default_message(Some(90)),
            "Your plan runs scheduled backups at most every 2 minutes."
        );
        assert_eq!(
            LimitKind::HistoryDays.default_message(Some(30)),
            "Your plan shows 30 days of version history."
        );
        assert_eq!(
            LimitKind::ReplaceCooldown.default_message(Some(30)),
            "Your plan allows one computer replacement every 30 days."
        );
        assert_eq!(
            LimitKind::Unknown.default_message(None),
            "Your plan doesn't include this."
        );
    }
}
