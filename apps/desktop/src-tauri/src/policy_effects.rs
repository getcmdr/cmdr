//! What an organization's policy sets off in the app, in one visible list. `managed_policy` tells
//! this module and knows none of its listeners; `lib.rs` connects the two.
//!
//! ❗ **The order is a security promise, and every stop is over when [`apply`] returns.** The
//! security log hears first, so the entry exists whatever the rest does; what needs no app (SMB
//! encryption, the agent socket) stops before the windows hear; bringing the socket back comes
//! last. `managed_policy/effects_test.rs` holds the order. Why each effect exists:
//! `managed_policy/DETAILS.md` § What a change does.

use tauri::{AppHandle, Runtime};

use crate::managed_policy::{PolicyApplied, PolicyChange};

/// The effects over `app`, for `managed_policy::init`.
pub(crate) fn for_app<R: Runtime>(app: &AppHandle<R>) -> impl Fn(PolicyApplied) + Send + Sync + 'static + use<R> {
    let app = app.clone();
    move |applied| apply(&app, &applied)
}

fn apply<R: Runtime>(app: &AppHandle<R>, applied: &PolicyApplied) {
    match applied {
        PolicyApplied::Launch(policy) => crate::security_log::on_policy_applied(None, policy),
        PolicyApplied::Change(change) => {
            stop_what_needs_no_app(change);
            crate::managed_policy::tell_windows(app, &change.new);
            crate::ai::managed::apply_policy_change(app, &change.old, &change.new);
            // A pin on `appearance.appColor` or `theme.mode` wins over the theme's own.
            crate::themes::on_policy_applied(app);
            crate::mcp::restore_after_policy(app, &change.old, &change.new);
        }
    }
}

/// The first part of a change: the security log's entry, SMB encryption, and the agent socket.
pub(crate) fn stop_what_needs_no_app(change: &PolicyChange) {
    crate::security_log::on_policy_applied(Some(&change.old), &change.new);
    crate::network::smb_encryption::on_policy_applied(&change.new);
    crate::mcp::stop_for_policy(&change.new);
}

#[cfg(test)]
mod tests {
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
}
