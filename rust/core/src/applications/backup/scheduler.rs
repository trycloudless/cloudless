//! Auto-backup scheduler.
//!
//! Runs a periodic loop that triggers backups for all active backup configs
//! on the current device. Platform-independent — only the lifecycle management
//! (start/stop, event forwarding) lives in the Tauri layer.

use chrono::{Duration as ChronoDuration, Utc};
use std::{future::Future, time::Duration};
use tokio::{
    sync::{mpsc, watch},
    time::Instant,
};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};
use uuid::Uuid;

use crate::{
    applications::{
        active_jobs::ActiveJobs,
        backup::{
            backup_config::is_backup_config_readable,
            backup_job::start_backup,
            env::{BackupEnv, SchedulerEnv},
        },
        recovery_export::triggers::{BackupCycleHook, BackupExportTracker},
    },
    domain::{dek::Dek, derived_keys::DerivedKeys},
    ports::api::{
        backup_config_api_port::BackupConfigApiPort, backup_job_api_port::BackupJobApiPort,
        capabilities_api_port::CapabilitiesApiPort,
    },
};
use api_types::{
    backup::{BACKUP_CANCELLED_MESSAGE, BackupResult},
    backup_config::{
        BackupConfigWithRemoteStorage, ListBackupConfigWithRemoteStorageRequest,
        UNREADABLE_BACKUP_CONFIG_MESSAGE,
    },
    backup_job::GetResumableBackupJobRequest,
    capabilities::Capabilities,
};

// Re-export from api_types so downstream crates (tauri, leptos_ui) use the same type.
pub use api_types::scheduler::SchedulerEvent;

/// Configuration for the auto-backup scheduler. Sent via `watch` channel
/// so the running loop picks up changes without restart.
#[derive(Debug, Clone)]
pub struct SchedulerConfig {
    pub interval: Duration,
    pub enabled: bool,
}

/// Why [`run_scheduler_loop`] returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchedulerExit {
    /// Stopped by the app: `cancel` or `stop` fired, or the config sender was dropped.
    Stopped,
    /// The account's capabilities no longer include scheduled backups. The caller
    /// turns the saved auto-backup setting off and tells the UI.
    ScheduledBackupsNotAllowed,
}

/// Result of asking the server, before a cycle, whether it may run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CycleCheck {
    /// Scheduled backups are allowed; runs must be at least this far apart
    /// (`Duration::ZERO` when the account has no minimum).
    Allowed { min_interval: Duration },
    /// The server definitely said scheduled backups are not allowed.
    NotAllowed,
    /// The capabilities could not be checked (offline, server error). Nothing
    /// is turned off: this cycle is skipped and the next one checks again.
    Unavailable,
}

/// Asks the server for the account's current capabilities and maps the answer
/// to a [`CycleCheck`]. Only a definite answer may stop the scheduler; a failed
/// request never does.
async fn check_cycle_allowed<C: CapabilitiesApiPort>(capabilities_api: &C) -> CycleCheck {
    match capabilities_api.get_capabilities().await {
        Ok(resp) => cycle_check_from(&resp.capabilities),
        Err(e) => {
            warn!(
                "Scheduler: could not check the account's capabilities, skipping this cycle: {e}"
            );
            CycleCheck::Unavailable
        }
    }
}

/// Maps capabilities the server returned to a [`CycleCheck`]. Pure, so the rules
/// are unit-tested on their own.
fn cycle_check_from(caps: &Capabilities) -> CycleCheck {
    if !caps.scheduled_backups {
        return CycleCheck::NotAllowed;
    }
    CycleCheck::Allowed {
        min_interval: Duration::from_secs(caps.min_schedule_interval_secs.map_or(0, u64::from)),
    }
}

/// Runs the auto-backup scheduler loop.
///
/// Returns when `cancel` or `stop` is triggered, or when the account's
/// capabilities no longer include scheduled backups. Each round it:
/// 1. Waits for the configured interval (raised to the account's minimum interval)
/// 2. Checks the account's current capabilities (see below)
/// 3. Lists all active backup configs for the device
/// 4. For each config, checks if a backup is already running
/// 5. Runs backups sequentially (one at a time)
/// 6. Emits `SchedulerEvent`s for the UI
///
/// Capabilities can change while the app runs (the account loses scheduled
/// backups, or gets a longer minimum interval), so they are checked again before
/// every cycle, not only when the scheduler starts:
/// - not allowed: no cycle runs and the loop returns
///   [`SchedulerExit::ScheduledBackupsNotAllowed`];
/// - check failed (offline, server error): this cycle is skipped, nothing is
///   turned off, and the next cycle checks again;
/// - a longer minimum interval: the loop waits the rest of that interval before
///   running, and keeps using it (a `StateChanged` event reports the new interval).
///
/// The check only happens between cycles, so it never cancels a backup that is
/// already running.
///
/// The `config` watch channel allows dynamic reconfiguration (interval changes,
/// enable/disable) without restarting the loop.
///
/// Each scheduled backup runs with a child of `cancel` and is registered in
/// `active_backups`, so stopping the scheduler (Lock, Sign out) or Cancel in the
/// UI also stops a scheduled backup that is mid-run. `stop` is the gentle stop:
/// a backup in progress finishes, no further backup of the cycle starts, and the
/// loop then returns.
///
/// `cycle_hook` is called after each cycle with the storages that got new data
/// (see [`run_backup_cycle`]); it never changes a cycle's result.
#[allow(clippy::too_many_arguments)]
pub async fn run_scheduler_loop<E: SchedulerEnv + Send + Sync + 'static>(
    env: E,
    dek: Dek,
    derived_keys: DerivedKeys,
    device_id: Uuid,
    physical_device_id: String,
    config_rx: watch::Receiver<SchedulerConfig>,
    event_tx: mpsc::Sender<SchedulerEvent>,
    cancel: CancellationToken,
    stop: CancellationToken,
    active_backups: ActiveJobs,
    cycle_hook: BackupCycleHook,
) -> SchedulerExit {
    info!("Auto-backup scheduler started");
    let exit = scheduler_loop(
        env.capabilities_api(),
        config_rx,
        &event_tx,
        &cancel,
        &stop,
        || {
            run_backup_cycle_until(
                &env,
                &dek,
                &derived_keys,
                device_id,
                &physical_device_id,
                &event_tx,
                &cancel,
                &stop,
                &active_backups,
                &cycle_hook,
            )
        },
    )
    .await;
    info!(?exit, "Auto-backup scheduler stopped");
    exit
}

/// The scheduling logic of [`run_scheduler_loop`]: waiting, re-checking the
/// capabilities and deciding when a cycle runs. `run_cycle` runs one backup
/// cycle; it is a parameter so the timing and capability rules can be tested
/// without a backup environment.
async fn scheduler_loop<C, F, Fut>(
    capabilities_api: &C,
    mut config_rx: watch::Receiver<SchedulerConfig>,
    event_tx: &mpsc::Sender<SchedulerEvent>,
    cancel: &CancellationToken,
    stop: &CancellationToken,
    mut run_cycle: F,
) -> SchedulerExit
where
    C: CapabilitiesApiPort,
    F: FnMut() -> Fut,
    Fut: Future<Output = ()>,
{
    // Shortest interval the account allows, from the latest successful check.
    let mut min_interval = Duration::ZERO;
    // When the current wait began. Kept when a check raises the interval, so the
    // loop then only waits the difference instead of a whole new interval.
    let mut wait_started: Option<Instant> = None;

    loop {
        if cancel.is_cancelled() || stop.is_cancelled() {
            return SchedulerExit::Stopped;
        }
        // A new config restarts the wait, as it always has.
        if config_rx.has_changed().unwrap_or(false) {
            wait_started = None;
        }
        let current_config = config_rx.borrow_and_update().clone();

        if !current_config.enabled {
            wait_started = None;
            // Wait for config change or cancellation
            tokio::select! {
                _ = cancel.cancelled() => return SchedulerExit::Stopped,
                _ = stop.cancelled() => return SchedulerExit::Stopped,
                changed = config_rx.changed() => {
                    // Nobody can reconfigure the loop any more: stop it.
                    if changed.is_err() {
                        return SchedulerExit::Stopped;
                    }
                    continue;
                }
            }
        }

        let interval = current_config.interval.max(min_interval);
        let started = *wait_started.get_or_insert_with(Instant::now);
        let due = started + interval;

        // Calculate and emit next backup time
        let remaining = due.saturating_duration_since(Instant::now());
        let next_at =
            Utc::now() + ChronoDuration::from_std(remaining).unwrap_or(ChronoDuration::hours(1));
        let _ = event_tx
            .send(SchedulerEvent::NextBackupAt {
                timestamp: next_at.to_rfc3339(),
            })
            .await;

        // Sleep until due, but wake on cancel, stop or config change
        tokio::select! {
            _ = cancel.cancelled() => return SchedulerExit::Stopped,
            _ = stop.cancelled() => return SchedulerExit::Stopped,
            changed = config_rx.changed() => {
                if changed.is_err() {
                    return SchedulerExit::Stopped;
                }
                // Config changed — re-check from the top with a fresh wait
                wait_started = None;
                continue;
            }
            _ = tokio::time::sleep_until(due) => {
                // Time to run backups
            }
        }

        // Re-check if still enabled after sleep
        if !config_rx.borrow().enabled {
            continue;
        }

        // The account may have changed since the last cycle.
        match check_cycle_allowed(capabilities_api).await {
            CycleCheck::NotAllowed => {
                info!(
                    "Scheduler: scheduled backups are no longer allowed for this account; stopping"
                );
                return SchedulerExit::ScheduledBackupsNotAllowed;
            }
            CycleCheck::Unavailable => {
                // Skip this cycle; the next one checks again.
                wait_started = None;
                continue;
            }
            CycleCheck::Allowed {
                min_interval: allowed_min,
            } => {
                let previous_min = min_interval;
                min_interval = allowed_min;
                let required = current_config.interval.max(min_interval);
                if min_interval != previous_min {
                    let _ = event_tx
                        .send(SchedulerEvent::StateChanged {
                            enabled: true,
                            interval_secs: required.as_secs(),
                        })
                        .await;
                }
                if required > interval {
                    info!(
                        interval_secs = required.as_secs(),
                        "Scheduler: the account now requires a longer interval; waiting before this cycle"
                    );
                    // `wait_started` is kept: wait only for the rest of the new interval.
                    continue;
                }
            }
        }

        wait_started = None;
        // Run one backup cycle
        run_cycle().await;
    }
}

/// Runs one cycle: lists configs, runs backups sequentially.
///
/// Every backup gets a child token of `cancel` and is registered in `active`
/// while it runs. Once `cancel` fires, the backup in progress stops and the
/// remaining configs are not started.
///
/// After the cycle, `cycle_hook` gets the storages where at least one file was
/// stored or moved to the bin (the recovery export trigger). It is not called
/// when nothing changed, and it never changes the cycle's outcome.
#[allow(clippy::too_many_arguments)]
pub async fn run_backup_cycle<E: BackupEnv + Send + Sync + 'static>(
    env: &E,
    dek: &Dek,
    derived_keys: &DerivedKeys,
    device_id: Uuid,
    physical_device_id: &str,
    event_tx: &mpsc::Sender<SchedulerEvent>,
    cancel: &CancellationToken,
    active: &ActiveJobs,
    cycle_hook: &BackupCycleHook,
) {
    run_backup_cycle_until(
        env,
        dek,
        derived_keys,
        device_id,
        physical_device_id,
        event_tx,
        cancel,
        // Nothing asks a one-off cycle to stop gently; `cancel` still stops it.
        &CancellationToken::new(),
        active,
        cycle_hook,
    )
    .await;
}

/// [`run_backup_cycle`] with a gentle stop: once `stop` fires, no further config
/// is started, but the backup in progress is left to finish (only `cancel`
/// cancels it).
#[allow(clippy::too_many_arguments)]
async fn run_backup_cycle_until<E: BackupEnv + Send + Sync + 'static>(
    env: &E,
    dek: &Dek,
    derived_keys: &DerivedKeys,
    device_id: Uuid,
    physical_device_id: &str,
    event_tx: &mpsc::Sender<SchedulerEvent>,
    cancel: &CancellationToken,
    stop: &CancellationToken,
    active: &ActiveJobs,
    cycle_hook: &BackupCycleHook,
) {
    info!("Scheduler: starting backup cycle");

    // List active backup configs for this device
    let configs = match env
        .backup_config_api()
        .list_with_remote_storage(ListBackupConfigWithRemoteStorageRequest {
            physical_device_id: physical_device_id.to_string(),
        })
        .await
    {
        Ok(resp) => resp.list,
        Err(e) => {
            warn!("Scheduler: failed to list backup configs: {}", e);
            return;
        }
    };

    let (active_configs, unreadable) = select_runnable_configs(configs, dek, derived_keys);

    // Folders that can't be read with this key are reported, never backed up.
    for config_id in unreadable {
        let _ = event_tx
            .send(SchedulerEvent::BackupSkipped {
                config_id,
                reason: UNREADABLE_BACKUP_CONFIG_MESSAGE.to_string(),
            })
            .await;
    }

    if active_configs.is_empty() {
        info!("Scheduler: no active backup configs found, skipping cycle");
        return;
    }

    info!(
        "Scheduler: found {} active config(s), running backups sequentially",
        active_configs.len()
    );

    // Storages that got new data, for the recovery export hook.
    let mut tracker = BackupExportTracker::new();
    for config in active_configs {
        if cancel.is_cancelled() || stop.is_cancelled() {
            info!("Scheduler: cycle stopped, not starting remaining backups");
            break;
        }
        let config_id = config.config_id;
        let config_name = config.display_name.clone();

        // Check if a backup is already running for this config
        match env
            .backup_job_api()
            .get_resumable_job(GetResumableBackupJobRequest {
                backup_config_id: config_id,
            })
            .await
        {
            Ok(resp) if resp.job.is_some() => {
                info!(
                    "Scheduler: skipping config {} (backup already in progress)",
                    config_id
                );
                let _ = event_tx
                    .send(SchedulerEvent::BackupSkipped {
                        config_id,
                        reason: "Backup already in progress".to_string(),
                    })
                    .await;
                continue;
            }
            Err(e) => {
                warn!(
                    "Scheduler: failed to check resumable job for {}: {}",
                    config_id, e
                );
                // Continue anyway — start_backup handles this internally too
            }
            _ => {}
        }

        // Start the backup
        let _ = event_tx
            .send(SchedulerEvent::BackupStarting {
                config_id,
                config_name: config_name.clone(),
            })
            .await;

        let env_clone = env.clone_env();
        let dek_clone = dek.clone();
        let derived_keys_clone = derived_keys.clone();
        let backup_cancel = cancel.child_token();
        // Registered for the whole drain below; unregistered when the guard drops.
        let _guard = active.register(config_id, backup_cancel.clone());
        let mut rx = start_backup(
            env_clone,
            dek_clone,
            derived_keys_clone,
            device_id,
            config_id,
            backup_cancel,
        );

        // Drain all events to completion
        let mut failure: Option<String> = None;
        while let Some(event) = rx.recv().await {
            tracker.observe(&event);
            match &event {
                BackupResult::Failed { reason, .. } => {
                    warn!(
                        "Scheduler: backup failed for config {}: {}",
                        config_id, reason
                    );
                    failure = Some("Backup failed".to_string());
                }
                BackupResult::Cancelled { .. } => {
                    info!("Scheduler: backup cancelled for config {}", config_id);
                    failure = Some(BACKUP_CANCELLED_MESSAGE.to_string());
                }
                BackupResult::Completed { .. } => {
                    info!("Scheduler: backup completed for config {}", config_id);
                }
                _ => {}
            }
        }

        if let Some(reason) = failure {
            let _ = event_tx
                .send(SchedulerEvent::BackupFailed { config_id, reason })
                .await;
        } else {
            let _ = event_tx
                .send(SchedulerEvent::BackupCompleted { config_id })
                .await;
        }
    }

    info!("Scheduler: backup cycle finished");
    let changed = tracker.changed_storages();
    if !changed.is_empty() {
        cycle_hook(changed);
    }
}

/// Splits a cycle's configs into the ones to back up and the ids of active ones
/// that cannot be read with this key.
///
/// Inactive configs are dropped. An active config is only run when its settings
/// and storage decrypt; otherwise it is returned in the second list so the caller
/// can report it. It is never started, so no job, upload or cleanup runs for it.
fn select_runnable_configs(
    configs: Vec<BackupConfigWithRemoteStorage>,
    dek: &Dek,
    derived_keys: &DerivedKeys,
) -> (Vec<BackupConfigWithRemoteStorage>, Vec<Uuid>) {
    let mut runnable = Vec::new();
    let mut unreadable = Vec::new();
    for config in configs.into_iter().filter(|c| c.is_active) {
        if is_backup_config_readable(&config, dek, derived_keys) {
            runnable.push(config);
        } else {
            warn!(config_id = %config.config_id, "Scheduler: skipping unreadable backup config");
            unreadable.push(config.config_id);
        }
    }
    (runnable, unreadable)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder encrypted with another key is never selected to run: it comes back
    /// in the unreadable list (so it is reported) while the readable folder runs.
    /// Inactive folders are neither run nor reported.
    #[test]
    fn unreadable_configs_are_reported_not_run() {
        use crate::applications::backup::backup_config::test_support::server_record;
        use zeroize::Zeroizing;

        let mine = Dek {
            key: Zeroizing::new([1u8; 32]),
        };
        let other = Dek {
            key: Zeroizing::new([2u8; 32]),
        };
        let my_keys = DerivedKeys::derive(&mine).unwrap();
        let other_keys = DerivedKeys::derive(&other).unwrap();

        let good = server_record("Docs", &my_keys, &mine);
        let bad = server_record("Photos", &other_keys, &other);
        let mut inactive_bad = server_record("Old", &other_keys, &other);
        inactive_bad.is_active = false;
        let (good_id, bad_id) = (good.config_id, bad.config_id);

        let (runnable, unreadable) =
            select_runnable_configs(vec![bad, good, inactive_bad], &mine, &my_keys);
        assert_eq!(runnable.len(), 1);
        assert_eq!(runnable[0].config_id, good_id);
        assert_eq!(unreadable, vec![bad_id]);
    }

    // ── Capability re-check before each cycle ──────────────────────────
    //
    // These drive `scheduler_loop` (the timing and capability rules of
    // `run_scheduler_loop`) with a scripted capabilities server and a fake
    // cycle that only counts runs, so no backup environment is needed. The
    // intervals are a few milliseconds of real time.

    use crate::ports::api::{ApiClientError, ApiResult};
    use api_types::capabilities::CapabilitiesResponse;
    use async_trait::async_trait;
    use std::{
        collections::VecDeque,
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        },
    };

    /// A capabilities server that answers from a script, then with "unlimited"
    /// (the self-hosted answer) once the script runs out. Counts the requests.
    struct ScriptedCapabilities {
        answers: Mutex<VecDeque<Result<Capabilities, ()>>>,
        calls: AtomicUsize,
    }

    impl ScriptedCapabilities {
        fn new(answers: Vec<Result<Capabilities, ()>>) -> Self {
            Self {
                answers: Mutex::new(answers.into()),
                calls: AtomicUsize::new(0),
            }
        }

        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
    }

    #[async_trait]
    impl CapabilitiesApiPort for ScriptedCapabilities {
        async fn get_capabilities(&self) -> ApiResult<CapabilitiesResponse> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let next = self
                .answers
                .lock()
                .expect("answers lock")
                .pop_front()
                .unwrap_or(Ok(Capabilities::unlimited()));
            match next {
                Ok(capabilities) => Ok(CapabilitiesResponse {
                    capabilities,
                    ..Default::default()
                }),
                // Stands in for "offline" or "server error".
                Err(()) => Err(ApiClientError::InvalidUrl("unreachable".into())),
            }
        }
    }

    /// Capabilities without scheduled backups (the account lost them).
    fn not_allowed() -> Capabilities {
        Capabilities {
            scheduled_backups: false,
            ..Capabilities::unlimited()
        }
    }

    /// Capabilities with scheduled backups but a minimum interval of `secs`.
    fn min_interval(secs: u32) -> Capabilities {
        Capabilities {
            min_schedule_interval_secs: Some(secs),
            ..Capabilities::unlimited()
        }
    }

    /// An enabled schedule running every `millis` milliseconds.
    fn every_ms(millis: u64) -> SchedulerConfig {
        SchedulerConfig {
            interval: Duration::from_millis(millis),
            enabled: true,
        }
    }

    /// Everything a `scheduler_loop` test drives: the config sender (kept alive,
    /// since dropping it stops the loop), the event receiver and both tokens.
    struct Harness {
        config_tx: watch::Sender<SchedulerConfig>,
        config_rx: watch::Receiver<SchedulerConfig>,
        event_tx: mpsc::Sender<SchedulerEvent>,
        event_rx: mpsc::Receiver<SchedulerEvent>,
        cancel: CancellationToken,
        stop: CancellationToken,
    }

    impl Harness {
        fn new(config: SchedulerConfig) -> Self {
            let (config_tx, config_rx) = watch::channel(config);
            let (event_tx, event_rx) = mpsc::channel(64);
            Self {
                config_tx,
                config_rx,
                event_tx,
                event_rx,
                cancel: CancellationToken::new(),
                stop: CancellationToken::new(),
            }
        }

        /// All events the loop emitted so far.
        fn events(&mut self) -> Vec<SchedulerEvent> {
            let mut out = Vec::new();
            while let Ok(e) = self.event_rx.try_recv() {
                out.push(e);
            }
            out
        }
    }

    /// Runs `scheduler_loop` with a fake cycle that counts its runs and asks the
    /// loop to stop (gently) once it has run `stop_after` times. Fails the test
    /// instead of hanging if the loop does not return within 5 seconds.
    async fn drive(
        h: &Harness,
        caps: &ScriptedCapabilities,
        stop_after: usize,
    ) -> (SchedulerExit, usize) {
        let cycles = AtomicUsize::new(0);
        let exit = tokio::time::timeout(
            Duration::from_secs(5),
            scheduler_loop(
                caps,
                h.config_rx.clone(),
                &h.event_tx,
                &h.cancel,
                &h.stop,
                || {
                    let n = cycles.fetch_add(1, Ordering::SeqCst) + 1;
                    if n >= stop_after {
                        h.stop.cancel();
                    }
                    async {}
                },
            ),
        )
        .await
        .expect("scheduler loop did not return");
        (exit, cycles.load(Ordering::SeqCst))
    }

    /// The staging bug: the account lost scheduled backups while the app ran.
    /// The check before the cycle sees it, the cycle does NOT run, and the loop
    /// returns `ScheduledBackupsNotAllowed` so the app can turn the setting off.
    #[tokio::test]
    async fn lost_capability_stops_the_loop_without_running_the_cycle() {
        let h = Harness::new(every_ms(5));
        let caps = ScriptedCapabilities::new(vec![Err(()), Ok(not_allowed())]);
        // First check fails (skip), second says "not allowed" (stop).
        let (exit, cycles) = drive(&h, &caps, usize::MAX).await;
        assert_eq!(exit, SchedulerExit::ScheduledBackupsNotAllowed);
        assert_eq!(
            cycles, 0,
            "no cycle may run once scheduled backups are not allowed"
        );
        assert_eq!(caps.calls(), 2);
    }

    /// A failed check (offline, server error) turns nothing off: that cycle is
    /// skipped, the loop keeps going, and the next cycle checks again and runs.
    #[tokio::test]
    async fn failed_check_skips_only_that_cycle() {
        let h = Harness::new(every_ms(5));
        let caps = ScriptedCapabilities::new(vec![Err(()), Err(()), Ok(Capabilities::unlimited())]);
        let (exit, cycles) = drive(&h, &caps, 1).await;
        assert_eq!(
            exit,
            SchedulerExit::Stopped,
            "stopped by the test, not by the failed checks"
        );
        assert_eq!(
            cycles, 1,
            "the two failed checks skipped their cycles; the third ran"
        );
        assert_eq!(caps.calls(), 3);
    }

    /// The account now requires a longer minimum interval (1 s) than the saved
    /// schedule (50 ms): the cycle does not run at 50 ms but once 1 s has passed
    /// since the wait began, and the UI is told the new interval.
    #[tokio::test]
    async fn longer_minimum_interval_delays_the_cycle_to_that_interval() {
        let mut h = Harness::new(every_ms(50));
        let caps = ScriptedCapabilities::new(vec![Ok(min_interval(1)), Ok(min_interval(1))]);
        let started = Instant::now();
        let (exit, cycles) = drive(&h, &caps, 1).await;
        let elapsed = started.elapsed();

        assert_eq!(exit, SchedulerExit::Stopped);
        assert_eq!(cycles, 1);
        assert!(
            elapsed >= Duration::from_secs(1),
            "the cycle ran after {elapsed:?}, before the 1 s minimum"
        );
        // Check at 50 ms raised the interval; check at 1 s let the cycle run.
        assert_eq!(caps.calls(), 2);
        let events = h.events();
        assert!(
            events.iter().any(|e| matches!(
                e,
                SchedulerEvent::StateChanged {
                    enabled: true,
                    interval_secs: 1
                }
            )),
            "the UI must learn the new interval: {events:?}"
        );
        // Two "next backup" times: the original one and the one at the new interval.
        let next_count = events
            .iter()
            .filter(|e| matches!(e, SchedulerEvent::NextBackupAt { .. }))
            .count();
        assert_eq!(next_count, 2, "{events:?}");
    }

    /// Self-hosted servers return unlimited capabilities: cycles run at the
    /// configured interval, with no interval change reported, exactly as before.
    #[tokio::test]
    async fn unlimited_capabilities_run_every_cycle_as_before() {
        let mut h = Harness::new(every_ms(5));
        let caps = ScriptedCapabilities::new(vec![]);
        let (exit, cycles) = drive(&h, &caps, 3).await;
        assert_eq!(exit, SchedulerExit::Stopped);
        assert_eq!(cycles, 3);
        assert_eq!(caps.calls(), 3, "one check per cycle");
        assert!(
            !h.events()
                .iter()
                .any(|e| matches!(e, SchedulerEvent::StateChanged { .. })),
            "nothing changed, so nothing is reported"
        );
    }

    /// The check never cancels a backup that is running: it only happens between
    /// cycles. A cycle that is in progress when the account loses the capability
    /// (and when the gentle `stop` fires) runs to its end before the loop returns.
    #[tokio::test]
    async fn running_cycle_finishes_before_the_loop_stops() {
        let h = Harness::new(every_ms(5));
        // Allowed for the first cycle, not allowed for the next one.
        let caps =
            ScriptedCapabilities::new(vec![Ok(Capabilities::unlimited()), Ok(not_allowed())]);
        let finished = Arc::new(AtomicBool::new(false));
        let cycles = AtomicUsize::new(0);

        let exit = tokio::time::timeout(
            Duration::from_secs(5),
            scheduler_loop(
                &caps,
                h.config_rx.clone(),
                &h.event_tx,
                &h.cancel,
                &h.stop,
                || {
                    cycles.fetch_add(1, Ordering::SeqCst);
                    let finished = finished.clone();
                    async move {
                        // A long backup, still running when the capability is lost.
                        tokio::time::sleep(Duration::from_millis(30)).await;
                        finished.store(true, Ordering::SeqCst);
                    }
                },
            ),
        )
        .await
        .expect("scheduler loop did not return");

        assert_eq!(exit, SchedulerExit::ScheduledBackupsNotAllowed);
        assert_eq!(cycles.load(Ordering::SeqCst), 1);
        assert!(
            finished.load(Ordering::SeqCst),
            "the running cycle must finish"
        );
    }

    /// The gentle stop (used when the app learns the capability is gone outside
    /// the loop) lets the running cycle finish, then returns `Stopped`.
    #[tokio::test]
    async fn gentle_stop_during_a_cycle_lets_it_finish() {
        let h = Harness::new(every_ms(5));
        let caps = ScriptedCapabilities::new(vec![]);
        let finished = Arc::new(AtomicBool::new(false));
        let stop = h.stop.clone();

        let exit = tokio::time::timeout(
            Duration::from_secs(5),
            scheduler_loop(
                &caps,
                h.config_rx.clone(),
                &h.event_tx,
                &h.cancel,
                &h.stop,
                || {
                    let finished = finished.clone();
                    let stop = stop.clone();
                    async move {
                        stop.cancel();
                        tokio::time::sleep(Duration::from_millis(20)).await;
                        finished.store(true, Ordering::SeqCst);
                    }
                },
            ),
        )
        .await
        .expect("scheduler loop did not return");

        assert_eq!(exit, SchedulerExit::Stopped);
        assert!(
            finished.load(Ordering::SeqCst),
            "the cycle in progress must not be cut short"
        );
    }

    /// When the app drops the config sender (it took the scheduler handle away),
    /// the loop stops instead of spinning on a closed channel.
    #[tokio::test]
    async fn dropped_config_sender_stops_the_loop() {
        let h = Harness::new(SchedulerConfig {
            interval: Duration::from_secs(3600),
            enabled: false,
        });
        let caps = ScriptedCapabilities::new(vec![]);
        let Harness {
            config_tx,
            config_rx,
            event_tx,
            cancel,
            stop,
            ..
        } = h;
        drop(config_tx);
        let exit = tokio::time::timeout(
            Duration::from_secs(5),
            scheduler_loop(&caps, config_rx, &event_tx, &cancel, &stop, || async {}),
        )
        .await
        .expect("scheduler loop did not return");
        assert_eq!(exit, SchedulerExit::Stopped);
        assert_eq!(caps.calls(), 0);
    }

    /// The pure mapping from capabilities to the per-cycle decision.
    #[test]
    fn cycle_check_maps_capabilities() {
        // Self-hosted: allowed, no minimum.
        assert_eq!(
            cycle_check_from(&Capabilities::unlimited()),
            CycleCheck::Allowed {
                min_interval: Duration::ZERO
            }
        );
        // Lost scheduled backups: not allowed, whatever the minimum says.
        assert_eq!(cycle_check_from(&not_allowed()), CycleCheck::NotAllowed);
        // Allowed with a minimum interval: the minimum is carried over.
        assert_eq!(
            cycle_check_from(&min_interval(7200)),
            CycleCheck::Allowed {
                min_interval: Duration::from_secs(7200)
            }
        );
    }

    #[test]
    fn scheduler_config_defaults() {
        let config = SchedulerConfig {
            interval: Duration::from_secs(3600),
            enabled: true,
        };
        assert!(config.enabled);
        assert_eq!(config.interval.as_secs(), 3600);
    }

    #[test]
    fn scheduler_event_serialization() {
        let event = SchedulerEvent::BackupStarting {
            config_id: uuid::Uuid::nil(),
            config_name: "Test".to_string(),
        };
        let json = serde_json::to_string(&event).unwrap();
        assert!(json.contains("BackupStarting"));
        assert!(json.contains("Test"));
    }
}
