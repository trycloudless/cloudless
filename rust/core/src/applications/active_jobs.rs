//! Registry of running backup or restore jobs that the user can cancel (D5).
//!
//! Each running job registers its [`CancellationToken`] and keeps the returned
//! [`ActiveJobGuard`] alive for as long as it runs; dropping the guard (the job's
//! event stream ended, or its task was aborted) removes the entry, so the registry
//! never holds a stale token. Cancel, Lock and Sign out call [`ActiveJobs::cancel_all`].
//!
//! A list rather than a single slot because a manual backup and a scheduled one can
//! overlap.

use std::sync::{Arc, Mutex, MutexGuard};

/// Re-exported so callers (e.g. the playground binaries) can create the token a
/// cancellable job takes without depending on `tokio-util` themselves.
pub use tokio_util::sync::CancellationToken;
use uuid::Uuid;

/// One registered job.
#[derive(Debug)]
struct ActiveJob {
    /// Unique per registration, so a guard only ever removes its own entry.
    run_id: Uuid,
    /// What is running (backup config id, or restore job/config id). For logs and UI.
    subject_id: Uuid,
    cancel: CancellationToken,
}

/// Shared, cloneable set of running jobs of one kind (backups or restores).
#[derive(Clone, Default, Debug)]
pub struct ActiveJobs {
    jobs: Arc<Mutex<Vec<ActiveJob>>>,
}

/// Removes its job from the registry when dropped.
#[derive(Debug)]
#[must_use = "the job is unregistered as soon as the guard is dropped"]
pub struct ActiveJobGuard {
    jobs: ActiveJobs,
    run_id: Uuid,
}

impl ActiveJobs {
    /// Creates an empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Locks the list. A poisoned lock (a panic while holding it) still holds a
    /// valid Vec, so it is recovered instead of turning Cancel into a panic.
    fn lock(&self) -> MutexGuard<'_, Vec<ActiveJob>> {
        self.jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Registers a running job and returns the guard that unregisters it.
    pub fn register(&self, subject_id: Uuid, cancel: CancellationToken) -> ActiveJobGuard {
        let run_id = Uuid::now_v7();
        self.lock().push(ActiveJob {
            run_id,
            subject_id,
            cancel,
        });
        ActiveJobGuard {
            jobs: self.clone(),
            run_id,
        }
    }

    /// Registers a job only if none is registered, checking and inserting under one
    /// lock so two near-simultaneous starts can't both get through. Returns `None`
    /// when a job is already running. Used for restores, which must not overlap:
    /// two restores into the same folder would race on the same files.
    pub fn register_exclusive(
        &self,
        subject_id: Uuid,
        cancel: CancellationToken,
    ) -> Option<ActiveJobGuard> {
        let mut jobs = self.lock();
        if !jobs.is_empty() {
            return None;
        }
        let run_id = Uuid::now_v7();
        jobs.push(ActiveJob {
            run_id,
            subject_id,
            cancel,
        });
        Some(ActiveJobGuard {
            jobs: self.clone(),
            run_id,
        })
    }

    /// Signals every registered job to stop. Returns true if at least one job that
    /// was not already cancelled was signalled, so a second Cancel click reports
    /// "nothing to cancel" instead of pretending to do something.
    pub fn cancel_all(&self) -> bool {
        let jobs = self.lock();
        let mut signalled = false;
        for job in jobs.iter() {
            if !job.cancel.is_cancelled() {
                tracing::info!(subject_id = %job.subject_id, "Cancelling running job");
                job.cancel.cancel();
                signalled = true;
            }
        }
        signalled
    }

    /// Whether any job is registered (running, possibly already told to stop).
    pub fn is_running(&self) -> bool {
        !self.lock().is_empty()
    }

    /// Ids of the registered jobs' subjects, in registration order.
    pub fn subject_ids(&self) -> Vec<Uuid> {
        self.lock().iter().map(|job| job.subject_id).collect()
    }
}

impl Drop for ActiveJobGuard {
    /// Unregisters the job; called when the job's forwarding task ends.
    fn drop(&mut self) {
        let run_id = self.run_id;
        self.jobs.lock().retain(|job| job.run_id != run_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `register_exclusive` refuses a second job while the first one's guard is
    /// alive, and accepts a new one again once that guard is dropped (the first
    /// job ended).
    #[test]
    fn register_exclusive_refuses_while_a_job_runs() {
        let jobs = ActiveJobs::new();
        let first = jobs
            .register_exclusive(Uuid::now_v7(), CancellationToken::new())
            .expect("first job starts");
        assert!(
            jobs.register_exclusive(Uuid::now_v7(), CancellationToken::new())
                .is_none(),
            "second job refused while the first runs"
        );
        assert_eq!(jobs.subject_ids().len(), 1, "the refused job was not added");
        drop(first);
        assert!(
            jobs.register_exclusive(Uuid::now_v7(), CancellationToken::new())
                .is_some(),
            "a new job starts once the first has ended"
        );
    }

    /// Cancel with nothing running reports false: the UI uses this to say there
    /// was nothing to stop.
    #[test]
    fn cancel_all_on_empty_registry_returns_false() {
        let jobs = ActiveJobs::new();
        assert!(!jobs.cancel_all());
        assert!(!jobs.is_running());
    }

    /// Cancel signals the registered token and reports true; a second Cancel on
    /// the same (already-cancelled) job reports false.
    #[test]
    fn cancel_all_signals_registered_tokens_once() {
        let jobs = ActiveJobs::new();
        let token = CancellationToken::new();
        let subject = Uuid::now_v7();
        let _guard = jobs.register(subject, token.clone());

        assert!(jobs.is_running());
        assert_eq!(jobs.subject_ids(), vec![subject]);
        assert!(jobs.cancel_all(), "first cancel signals the job");
        assert!(token.is_cancelled());
        assert!(
            !jobs.cancel_all(),
            "already cancelled: nothing new to signal"
        );
    }

    /// Dropping the guard removes only its own job, so a finished backup never
    /// leaves a stale token behind and never removes a concurrent one.
    #[test]
    fn dropping_guard_unregisters_only_its_job() {
        let jobs = ActiveJobs::new();
        let manual = jobs.register(Uuid::now_v7(), CancellationToken::new());
        let scheduled_token = CancellationToken::new();
        let scheduled_subject = Uuid::now_v7();
        let _scheduled = jobs.register(scheduled_subject, scheduled_token.clone());

        drop(manual);
        assert_eq!(jobs.subject_ids(), vec![scheduled_subject]);

        // The remaining job can still be cancelled.
        assert!(jobs.cancel_all());
        assert!(scheduled_token.is_cancelled());
    }
}
