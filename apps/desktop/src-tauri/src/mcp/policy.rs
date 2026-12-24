//! How the organization's `DisableAgentAccess` reaches the agent socket: the gated start, the live stop
//! when the policy arrives, and the restore when it lifts. `managed_policy/DETAILS.md` § Key catalog.

use tauri::{AppHandle, Runtime};

use super::server::set_agent_socket;

/// The start, gated on the policy twice: before it (no work for a refused start) and again after the
/// bind. A policy that arrives between the two runs `on_policy_applied`'s stop on a socket that
/// isn't listening yet, finds nothing to stop, and would leave this start's socket up under it; the
/// second look (the policy swaps in before its change is applied, so it linearizes) closes that.
pub(super) async fn start_unless_refused<Fut>(
    policy: impl Fn() -> std::sync::Arc<crate::managed_policy::ManagedPolicy>,
    start: impl FnOnce() -> Fut,
    stop: impl Fn(),
) -> Result<(), String>
where
    Fut: Future<Output = Result<(), String>>,
{
    if let Some(refusal) = access_refusal(&policy()) {
        return Err(refusal);
    }
    start().await?;
    if let Some(refusal) = access_refusal(&policy()) {
        stop();
        return Err(refusal);
    }
    Ok(())
}

/// Why the organization's policy keeps the agent socket from starting, in words the settings
/// window can show. `None` when nothing in the policy stands in the way. The one door every start
/// goes through (`set_agent_socket`), so no caller needs its own check.
pub(super) fn access_refusal(policy: &crate::managed_policy::ManagedPolicy) -> Option<String> {
    policy
        .agents()
        .access_off()
        .then(|| "Your organization turned off agent access, so Cmdr can't let agents in.".to_string())
}

/// The organization's policy just changed. Turning agent access off closes the socket at once, so a
/// running agent doesn't outlive the policy. (Sync, so it needs no app.)
pub fn stop_for_policy(policy: &crate::managed_policy::ManagedPolicy) {
    if policy.agents().access_off() {
        super::socket::stop_socket();
        crate::background::agents_switched(false);
    }
}

/// What a policy change does to the socket.
#[derive(Debug, PartialEq, Eq)]
enum PolicyTransition {
    /// Access just turned off: stop (`stop_for_policy`).
    Stop,
    /// Access was off and now isn't: the person's own stored switch decides again.
    Restore,
    Nothing,
}

fn transition(
    old: &crate::managed_policy::ManagedPolicy,
    new: &crate::managed_policy::ManagedPolicy,
) -> PolicyTransition {
    match (old.agents().access_off(), new.agents().access_off()) {
        (false, true) => PolicyTransition::Stop,
        (true, false) => PolicyTransition::Restore,
        _ => PolicyTransition::Nothing,
    }
}

/// The policy lifted `DisableAgentAccess`: the overlay on `agents.enabled` drops, so a stored yes
/// reads as on again. Re-read the settings and bring the socket and background mode's agent flag
/// back to what the person chose, since nothing else restarts the socket (the settings applier
/// ignores `agents.enabled`).
pub fn restore_after_policy<R: Runtime + 'static>(
    app: &AppHandle<R>,
    old: &crate::managed_policy::ManagedPolicy,
    new: &crate::managed_policy::ManagedPolicy,
) {
    if transition(old, new) != PolicyTransition::Restore {
        return;
    }
    // The hand-off itself, for the order test: what it starts runs on another thread.
    #[cfg(test)]
    log::info!(target: crate::managed_policy::testing::HANDED_OFF, "restore the socket");
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let (reachable, stored_on) = crate::background::agents_from_settings(&app);
        crate::background::agents_switched(stored_on);
        if reachable && let Err(e) = set_agent_socket(&app, true).await {
            log::warn!(target: "mcp", "Couldn't bring the agent socket back after the policy lifted: {e}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_socket_start_refuses_while_the_policy_turns_agent_access_off() {
        use crate::managed_policy::testing::{DISABLE_AGENT_ACCESS, DISABLE_AGENT_GRANTS, forcing};
        assert_eq!(access_refusal(&crate::managed_policy::ManagedPolicy::default()), None);
        assert_eq!(
            access_refusal(&forcing(&[DISABLE_AGENT_GRANTS])),
            None,
            "grants off isn't access off"
        );
        assert!(access_refusal(&forcing(&[DISABLE_AGENT_ACCESS])).is_some());
    }

    #[test]
    fn a_policy_change_stops_restores_or_leaves_the_socket() {
        use crate::managed_policy::{
            ManagedPolicy,
            testing::{DISABLE_AGENT_ACCESS, forcing},
        };
        let (open, closed) = (ManagedPolicy::default(), forcing(&[DISABLE_AGENT_ACCESS]));
        assert_eq!(transition(&open, &closed), PolicyTransition::Stop);
        assert_eq!(transition(&closed, &open), PolicyTransition::Restore);
        assert_eq!(transition(&open, &open), PolicyTransition::Nothing);
        assert_eq!(transition(&closed, &closed), PolicyTransition::Nothing);
    }

    /// The race: a policy arrives after the first look but before the bind finishes. The start must
    /// end with no socket and a refusal, whichever side of the bind the change landed on.
    #[tokio::test]
    async fn a_policy_that_arrives_during_the_bind_leaves_no_socket() {
        use crate::managed_policy::testing::{DISABLE_AGENT_ACCESS, forcing};
        use std::cell::Cell;
        use std::sync::Arc;
        let open = Arc::new(crate::managed_policy::ManagedPolicy::default());
        let closed = Arc::new(forcing(&[DISABLE_AGENT_ACCESS]));
        let (looks, stops, started) = (Cell::new(0), Cell::new(0), Cell::new(false));
        let result = start_unless_refused(
            || {
                looks.set(looks.get() + 1);
                // The first look (before the bind) sees no policy; every later one sees it.
                if looks.get() == 1 { open.clone() } else { closed.clone() }
            },
            || async {
                started.set(true);
                Ok(())
            },
            || stops.set(stops.get() + 1),
        )
        .await;
        assert!(started.get(), "the bind ran: the first look was permissive");
        assert!(result.is_err());
        assert_eq!(stops.get(), 1, "the socket the bind opened is stopped");
        // A policy already in force refuses before any bind.
        let (started, stops) = (Cell::new(false), Cell::new(0));
        let result = start_unless_refused(
            || closed.clone(),
            || async {
                started.set(true);
                Ok(())
            },
            || stops.set(stops.get() + 1),
        )
        .await;
        assert!(result.is_err() && !started.get() && stops.get() == 0);
    }
}
