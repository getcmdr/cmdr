//! Telling the app what the policy did. This module knows no listener: the app hands `init` one
//! ordered function (`crate::policy_effects`), and every launch and change goes through it.

use std::sync::{Arc, Mutex};

use tauri::{AppHandle, Runtime};
use tauri_specta::Event as _;

use crate::ignore_poison::IgnorePoison;

use super::{ManagedPolicy, ManagedPolicyChanged, ManagedPolicyView};

/// A policy change: the one in force before and the one now.
#[derive(Debug)]
pub struct PolicyChange {
    pub old: Arc<ManagedPolicy>,
    pub new: Arc<ManagedPolicy>,
}

/// What just happened to the policy.
#[derive(Debug)]
pub enum PolicyApplied {
    /// The app launched with a policy that restricts something.
    Launch(Arc<ManagedPolicy>),
    Change(PolicyChange),
    /// A change noticed before the app connected its effects, so before anything started.
    ChangeBeforeLaunch(PolicyChange),
    /// `LicenseKey` came, changed, or went (`provisioning.rs`). It restricts nothing, so it's no
    /// [`PolicyChange`], and it carries no value: licensing reads that itself.
    LicenseKeyChanged,
}

type Effects = Arc<dyn Fn(PolicyApplied) + Send + Sync>;

static LISTENER: Listener = Listener::new();

/// The app's effects, and the changes that came before they were connected.
struct Listener(Mutex<Connection>);

enum Connection {
    /// Nothing to tell yet. ❗ A change waits here rather than being dropped, so none skips a stop.
    Waiting(Vec<PolicyChange>),
    Connected(Effects),
}

impl Listener {
    const fn new() -> Self {
        Self(Mutex::new(Connection::Waiting(Vec::new())))
    }

    /// Runs the effects of every waiting change, oldest first, then sends each later one straight
    /// to `run_effects`. The lock is never held while an effect runs.
    fn connect(&self, run_effects: Effects) {
        loop {
            let waiting = {
                let mut connection = self.0.lock_ignore_poison();
                match &mut *connection {
                    Connection::Waiting(waiting) if !waiting.is_empty() => std::mem::take(waiting),
                    _ => {
                        *connection = Connection::Connected(run_effects);
                        return;
                    }
                }
            };
            for change in waiting {
                run_effects(PolicyApplied::ChangeBeforeLaunch(change));
            }
        }
    }

    /// Runs the effects of `change` on this thread: they're over when this returns.
    fn tell(&self, change: PolicyChange) {
        let run_effects = match &mut *self.0.lock_ignore_poison() {
            Connection::Waiting(waiting) => {
                waiting.push(change);
                return;
            }
            Connection::Connected(effects) => Arc::clone(effects),
        };
        run_effects(PolicyApplied::Change(change));
    }

    /// Tells of a changed `LicenseKey`. Before the connection there's nothing to tell: licensing
    /// starts after it, and reads the key in force then.
    fn tell_license(&self) {
        let run_effects = match &*self.0.lock_ignore_poison() {
            Connection::Waiting(_) => return,
            Connection::Connected(effects) => Arc::clone(effects),
        };
        run_effects(PolicyApplied::LicenseKeyChanged);
    }
}

/// The launch's part of `init`: connects the effects, which runs those of every change that came
/// first, then logs the policy in force by then, and tells the effects when it restricts anything.
pub(super) fn launch(effects: impl Fn(PolicyApplied) + Send + Sync + 'static) {
    let run_effects: Effects = Arc::new(effects);
    LISTENER.connect(Arc::clone(&run_effects));
    let policy = super::current();
    log::info!(target: "managed_policy", "Managed policy at launch: {}", summary(&policy));
    if policy.is_managed() {
        run_effects(PolicyApplied::Launch(policy));
    }
}

/// Logs a policy change, then runs its effects.
pub(super) fn apply_change(change: PolicyChange) {
    log::info!(
        target: "managed_policy",
        "Managed policy changed: {} (was {})",
        summary(&change.new),
        summary(&change.old)
    );
    LISTENER.tell(change);
}

/// Logs that the managed license changed (❌ never the key), then has the app act on it.
pub(super) fn apply_license_change() {
    log::info!(target: "managed_policy", "The managed license key came, changed, or went");
    LISTENER.tell_license();
}

/// Sends every window the policy now in force. One of the effects of a change, so its place in the
/// order is `crate::policy_effects`' to pick.
pub fn tell_windows<R: Runtime>(app: &AppHandle<R>, policy: &ManagedPolicy) {
    let payload = ManagedPolicyChanged {
        policy: ManagedPolicyView::from(policy),
    };
    if let Err(e) = payload.emit(app) {
        log::warn!(target: "managed_policy", "Couldn't emit managed-policy-changed: {e}");
    }
}

fn summary(policy: &ManagedPolicy) -> String {
    if policy.is_managed() {
        format!("{policy:?}")
    } else {
        "no restrictions".to_string()
    }
}

/// Connects `effects` with no launch, for a test.
#[cfg(test)]
pub(super) fn connect_for_test(effects: impl Fn(PolicyApplied) + Send + Sync + 'static) {
    LISTENER.connect(Arc::new(effects));
}

/// The app's own effects run by a test, over a mock app or none.
#[cfg(all(test, unix))]
pub mod for_test {
    use super::*;

    fn change(old: ManagedPolicy, new: ManagedPolicy) -> PolicyChange {
        PolicyChange {
            old: Arc::new(old),
            new: Arc::new(new),
        }
    }

    /// A policy change's part that needs no app, so a test can prove it stops the agent socket
    /// (`mcp/socket/tests.rs`).
    pub fn apply_change_for_test(old: ManagedPolicy, new: ManagedPolicy) {
        crate::policy_effects::stop_what_needs_no_app(&change(old, new));
    }

    pub fn apply_change_with_app_for_test<R: Runtime>(app: &AppHandle<R>, old: ManagedPolicy, new: ManagedPolicy) {
        connect_for_test(crate::policy_effects::for_app(app));
        apply_change(change(old, new));
    }

    /// The launch as `init` runs it, minus the refresh triggers. `changed_before` is a change
    /// noticed before it.
    pub fn launch_for_test<R: Runtime>(app: &AppHandle<R>, changed_before: Option<(ManagedPolicy, ManagedPolicy)>) {
        if let Some((old, new)) = changed_before {
            apply_change(change(old, new));
        }
        launch(crate::policy_effects::for_app(app));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::managed_policy::testing::{DISABLE_AGENT_ACCESS, DISABLE_AI, DISABLE_UPDATES, forcing, restricting};

    fn change_to(key: &str) -> PolicyChange {
        PolicyChange {
            old: Arc::new(ManagedPolicy::default()),
            new: Arc::new(forcing(&[key])),
        }
    }

    /// A change that arrives while the waiting ones run their effects comes after them, not lost
    /// and not ahead.
    #[test]
    fn what_came_before_the_connection_runs_first_and_nothing_is_lost() {
        static LATE: Listener = Listener::new();
        let heard: Arc<Mutex<Vec<String>>> = Arc::default();
        LATE.tell(change_to(DISABLE_AI));

        let sink = Arc::clone(&heard);
        LATE.connect(Arc::new(move |applied| {
            let first = sink.lock_ignore_poison().is_empty();
            if first {
                LATE.tell(change_to(DISABLE_UPDATES));
            }
            let (when, change) = match applied {
                PolicyApplied::Change(change) => ("live", change),
                PolicyApplied::ChangeBeforeLaunch(change) => ("before", change),
                PolicyApplied::Launch(_) | PolicyApplied::LicenseKeyChanged => {
                    unreachable!("no launch and no license here")
                }
            };
            let keys = restricting(&change.new).join(" ");
            sink.lock_ignore_poison().push(format!("{when} {keys}"));
        }));
        LATE.tell(change_to(DISABLE_AGENT_ACCESS));

        assert_eq!(
            *heard.lock_ignore_poison(),
            ["before DisableAI", "before DisableUpdates", "live DisableAgentAccess"]
        );
    }
}
