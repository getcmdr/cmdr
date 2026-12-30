//! What an organization's policy sets off in the app, in one visible list. `managed_policy` tells
//! this module and knows none of its listeners; `lib.rs` connects the two.
//!
//! ❗ **The order is a security promise, and every stop is over when [`apply`] returns.** The
//! security log hears first, so the entry exists whatever the rest does; what needs no app (SMB
//! encryption, the agent socket, then counting opened folders) stops before the windows hear; bringing the socket back
//! comes last. `managed_policy/effects_test.rs` holds the order. Why each effect exists:
//! `managed_policy/DETAILS.md` § What a change does.

use tauri::{AppHandle, Runtime};

use crate::managed_policy::{PolicyApplied, PolicyChange};
use cmdr_network::smb_encryption::PolicyRequires;

/// The effects over `app`, for `managed_policy::init`.
pub(crate) fn for_app<R: Runtime>(app: &AppHandle<R>) -> impl Fn(PolicyApplied) + Send + Sync + 'static + use<R> {
    let app = app.clone();
    move |applied| apply(&app, &applied)
}

fn apply<R: Runtime>(app: &AppHandle<R>, applied: &PolicyApplied) {
    match applied {
        PolicyApplied::Launch(policy) => crate::security_log::on_policy_applied(None, policy),
        // ❗ Without the restore: `setup()` starts the socket itself, by the policy in force then and
        // only once what an agent's request needs is there.
        PolicyApplied::ChangeBeforeLaunch(change) => stop_and_tell(app, change),
        PolicyApplied::Change(change) => {
            stop_and_tell(app, change);
            crate::mcp::restore_after_policy(app, &change.old, &change.new);
        }
        PolicyApplied::LicenseKeyChanged => crate::licensing::on_managed_key_changed(app),
    }
}

/// Everything a change does but bring the socket back.
fn stop_and_tell<R: Runtime>(app: &AppHandle<R>, change: &PolicyChange) {
    stop_what_needs_no_app(change);
    crate::managed_policy::tell_windows(app, &change.new);
    crate::ai::managed::apply_policy_change(&change.old, &change.new);
    // A pin on `appearance.appColor` or `theme.mode` wins over the theme's own.
    crate::themes::on_policy_applied(app);
}

/// The first part of a change: the security log's entry, SMB encryption, the agent socket, and opened folders.
pub(crate) fn stop_what_needs_no_app(change: &PolicyChange) {
    crate::security_log::on_policy_applied(Some(&change.old), &change.new);
    cmdr_network::smb_encryption::on_policy_applied(
        PolicyRequires(change.new.smb_encryption_required()),
        &crate::network_host::network().host,
        &crate::network_host::network().live,
    );
    crate::mcp::stop_for_policy(&change.new);
    // ❗ After the agent: it waits for a write under way, which a slow disk can hold up.
    crate::visits_host::on_policy_applied(&change.new);
}

#[cfg(test)]
mod tests {
    use crate::test_support::place_in_lib_rs as place;
    use std::sync::Arc;

    use super::*;
    use crate::managed_policy::{
        ManagedPolicy,
        testing::{DISABLE_UPDATES, forcing},
    };
    use crate::security_log::{PolicyTrigger, SecurityEvent, testing};

    #[test]
    fn a_change_reaches_the_security_log_with_key_names_only() {
        let capture = testing::capture_events();
        let old = Arc::new(ManagedPolicy::default());
        let new = Arc::new(forcing(&[DISABLE_UPDATES]));
        stop_what_needs_no_app(&PolicyChange { old, new });
        assert_eq!(
            capture.events(),
            vec![SecurityEvent::ManagedPolicyApplied {
                trigger: PolicyTrigger::Change,
                keys_before: vec![],
                keys_after: vec![DISABLE_UPDATES.to_string()],
            }]
        );
    }

    /// What a policy can forbid starts only after `managed_policy::init` in `setup()`, so a change
    /// noticed before it finds nothing to stop, and everything that starts later reads the policy
    /// itself.
    #[test]
    fn nothing_a_policy_can_forbid_starts_before_the_policy_is_in_force() {
        let policy = place("managed_policy::init(policy_effects::for_app(app.handle()))");

        assert!(place("security_log::init(") < policy, "a launch entry needs its log");
        assert!(
            place("ai::effects::connect(ai_effects::all())") < policy,
            "a narrowing stops the running turns and the card's verdict"
        );
        for start in [
            // Reports.
            "crash_reporter::init(",
            "error_reporter::auto_dispatcher::set_app_handle(",
            "error_reporter::auto_dispatcher::set_enabled(",
            // SMB sessions.
            "cmdr_drives::startup::register_volumes(",
            "cmdr_network::smb_encryption::init(",
            "cmdr_network::mdns_discovery::install(",
            "cmdr_network::smb_launch_upgrade::upgrade_existing_smb_mounts(",
            // Usage stats.
            "analytics::init(",
            "analytics::start()",
            // Updates, agents, and AI.
            "updater::handoff::sweep_at_launch()",
            "mcp::start_mcp_server_background(",
            "ai::manager::init(",
            "agent::start(",
        ] {
            assert!(policy < place(start), "`{start}` starts before the policy is in force");
        }
        assert!(
            place("cmdr_network::smb_encryption::init(")
                < place("cmdr_network::smb_launch_upgrade::upgrade_existing_smb_mounts(")
        );
    }
}
