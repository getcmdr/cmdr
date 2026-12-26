//! "Always require SMB encryption": the person's setting (`network.requireSmbEncryption`) OR
//! the organization's `RequireSMBEncryption`, pushed into `cmdr_smb::SmbEncryption`, which every
//! SMB session Cmdr builds reads (`crates/cmdr-smb/DETAILS.md` § "Requiring encryption").
//!
//! Three inputs, one decision ([`effective`]): the setting read off disk at launch ([`init`],
//! before any volume is built), the settings applier's live pushes ([`set_user_choice`]), and
//! every policy change ([`on_policy_applied`]). ❗ A flip reaches the next session built, never
//! one that's already up.

use crate::network::live_volumes::LiveVolumes;
use std::sync::atomic::{AtomicBool, Ordering};

use cmdr_fs::volume::host::VolumeHost;

/// Whether the organization's policy in force requires encryption. The app reads it at every call,
/// ❌ never kept here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PolicyRequires(pub bool);

static USER_CHOICE: AtomicBool = AtomicBool::new(false);

/// Whether sessions must be encrypted: the person asked, or the organization requires it.
fn effective(user_choice: bool, policy: PolicyRequires) -> bool {
    user_choice || policy.0
}

/// At launch, from the setting as stored (absent reads as off, its default), ❗ before any SMB
/// volume is built: a launch-time upgrade would otherwise open its sessions in the clear.
pub fn init(stored_choice: Option<bool>, policy: PolicyRequires, host: &VolumeHost, live: &LiveVolumes) {
    USER_CHOICE.store(stored_choice.unwrap_or(false), Ordering::Release);
    apply(policy, host, live);
}

/// The person's switch, pushed live by the settings applier.
pub fn set_user_choice(required: bool, policy: PolicyRequires, host: &VolumeHost, live: &LiveVolumes) {
    USER_CHOICE.store(required, Ordering::Release);
    apply(policy, host, live);
}

/// The organization's policy changed.
pub fn on_policy_applied(new: PolicyRequires, host: &VolumeHost, live: &LiveVolumes) {
    apply(new, host, live);
}

fn apply(policy: PolicyRequires, host: &VolumeHost, live: &LiveVolumes) {
    let required = effective(USER_CHOICE.load(Ordering::Acquire), policy);
    let changed = required != cmdr_smb::SmbEncryption::is_required();
    if changed {
        log::info!(
            target: "network::smb_encryption",
            "SMB encryption is {} for sessions built from now on",
            if required { "required" } else { "no longer required" }
        );
    }
    cmdr_smb::SmbEncryption::set_required(required);
    // The kernel mounts follow at once: they're where the requirement would otherwise
    // have a hole (`smb_mount_gate`). Off the caller, since it probes mounts and swaps
    // registry entries.
    if changed {
        let (host, live) = (host.clone(), live.clone());
        host.runtime()
            .spawn(async move { crate::network::smb_mount_gate::follow_requirement(&host, &live).await });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::testing::OwnNetwork;

    #[test]
    fn either_the_person_or_the_organization_requires_it() {
        let (none, required) = (PolicyRequires(false), PolicyRequires(true));
        assert!(!effective(false, none));
        assert!(effective(true, none));
        assert!(effective(false, required), "the policy forces it on");
        assert!(effective(true, required));
    }

    /// The switch the sessions read follows both inputs live. Nextest runs each test in its own
    /// process, so the global flips here reach no other test.
    #[test]
    fn the_session_switch_follows_the_setting_and_the_policy() {
        let own = OwnNetwork::new();
        let (host, live) = (&own.host, &own.live);
        let none = PolicyRequires(false);
        init(None, none, host, live);
        assert!(!cmdr_smb::SmbEncryption::is_required(), "off by default");
        set_user_choice(true, none, host, live);
        assert!(cmdr_smb::SmbEncryption::is_required());
        set_user_choice(false, none, host, live);
        assert!(!cmdr_smb::SmbEncryption::is_required());
        on_policy_applied(PolicyRequires(true), host, live);
        assert!(cmdr_smb::SmbEncryption::is_required(), "the policy alone requires it");
        on_policy_applied(none, host, live);
        assert!(!cmdr_smb::SmbEncryption::is_required());
        cmdr_smb::SmbEncryption::set_required(false);
    }
}
