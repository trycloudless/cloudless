//! The signed-in account's limits, read once per account and app session
//! through the read-only `get_plan_limits` command.
//!
//! `get_capabilities` is not used here on purpose: it stops the scheduler when
//! scheduled backups are not allowed, which a screen that only shows limits
//! must never do. [`PlanLimitsCache`] is provided by `App`; a failed load is
//! not cached (nothing is shown, and the next screen that asks tries again).

use std::collections::{HashMap, HashSet};

use api_types::capabilities::Capabilities;
use leptos::prelude::*;
use uuid::Uuid;
use wasm_bindgen_futures::spawn_local;

use crate::components::common::tauri_invoke_no_args;
use crate::state::SessionSignal;

/// Per-account limits for this app session, and the accounts with a load in
/// flight. Provided once by `App`.
#[derive(Clone, Copy)]
pub struct PlanLimitsCache {
    loaded: RwSignal<HashMap<Uuid, Capabilities>>,
    loading: RwSignal<HashSet<Uuid>>,
}

impl PlanLimitsCache {
    /// An empty cache (nothing loaded yet).
    pub fn new() -> Self {
        Self {
            loaded: RwSignal::new(HashMap::new()),
            loading: RwSignal::new(HashSet::new()),
        }
    }
}

impl Default for PlanLimitsCache {
    fn default() -> Self {
        Self::new()
    }
}

/// Whether `user`'s limits still need loading: not loaded yet and no load in
/// flight. Pure so the "load once per account" rule can be unit-tested.
fn needs_load(user: Uuid, loaded: &HashMap<Uuid, Capabilities>, loading: &HashSet<Uuid>) -> bool {
    !loaded.contains_key(&user) && !loading.contains(&user)
}

/// The signed-in account's `history_days` limit, loaded on first use per
/// account and app session. `None` while unknown (signed out, loading, or the
/// load failed) and when history is unlimited, so callers show nothing then.
pub fn use_history_days() -> Signal<Option<u32>> {
    let limits = use_plan_limits();
    Signal::derive(move || limits.with(|l| l.as_ref().and_then(|c| c.history_days)))
}

/// The signed-in account's limits, loaded on first use per account and app
/// session. `None` while unknown (signed out, loading, or the load failed):
/// callers must treat that as "no limit known", never as "limit reached",
/// because the server still enforces every limit.
pub fn use_plan_limits() -> Signal<Option<Capabilities>> {
    let (Some(cache), Some((session, _))) = (
        use_context::<PlanLimitsCache>(),
        use_context::<SessionSignal>(),
    ) else {
        leptos::logging::error!("use_plan_limits called without its contexts");
        return Signal::derive(|| None);
    };
    let user = Memo::new(move |_| session.get().user_id);

    Effect::new(move |_| {
        let Some(uid) = user.get() else { return };
        let load = cache
            .loaded
            .with_untracked(|l| cache.loading.with_untracked(|f| needs_load(uid, l, f)));
        if !load {
            return;
        }
        cache.loading.update(|f| {
            f.insert(uid);
        });
        spawn_local(async move {
            let answer = tauri_invoke_no_args::<Capabilities>("get_plan_limits").await;
            let _ = cache.loading.try_update(|f| {
                f.remove(&uid);
            });
            match answer {
                Ok(limits) => {
                    // The command answers for whoever is signed in now: keep
                    // the answer only if that is still `uid`.
                    if user.try_get_untracked().flatten() == Some(uid) {
                        let _ = cache.loaded.try_update(|l| {
                            l.insert(uid, limits);
                        });
                    }
                }
                Err(e) => {
                    leptos::logging::warn!(
                        "get_plan_limits failed, not showing limit notes: {}",
                        e.user_message()
                    );
                }
            }
        });
    });

    Signal::derive(move || {
        let uid = user.get()?;
        cache.loaded.with(|l| l.get(&uid).cloned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A limits value with a 7-day history, for the cache tests.
    fn seven_days() -> Capabilities {
        Capabilities {
            history_days: Some(7),
            ..Capabilities::unlimited()
        }
    }

    /// An account is loaded once per session: not again once its limits are
    /// cached, and not twice while a load is in flight. Another account
    /// still needs its own load (limits are per account).
    #[test]
    fn limits_are_loaded_once_per_account() {
        let a = Uuid::now_v7();
        let b = Uuid::now_v7();
        let mut loaded = HashMap::new();
        let mut loading = HashSet::new();
        assert!(needs_load(a, &loaded, &loading), "nothing known yet");

        loading.insert(a);
        assert!(!needs_load(a, &loaded, &loading), "load already in flight");

        loading.remove(&a);
        loaded.insert(a, seven_days());
        assert!(!needs_load(a, &loaded, &loading), "already cached");
        assert!(
            needs_load(b, &loaded, &loading),
            "other account loads its own"
        );
    }

    /// The limits are read only through `get_plan_limits`: invoking
    /// `get_capabilities` here would stop the scheduler on accounts without
    /// scheduled backups. The files view shows the note through this hook.
    #[test]
    fn limits_are_read_without_the_scheduler_side_effect() {
        let src = include_str!("plan_limits.rs");
        let call = ["(\"", "get_capabilities", "\")"].concat();
        assert!(
            !src.contains(&call),
            "plan_limits must not invoke get_capabilities"
        );
        assert!(src.contains("(\"get_plan_limits\")"));

        let files_view = include_str!("main_layout/files_view.rs");
        assert!(files_view.contains("use_history_days()"));
        assert!(files_view.contains("<HistoryLimitNote"));
    }
}
