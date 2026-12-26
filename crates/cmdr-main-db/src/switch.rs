//! Ask Cmdr's own switch, beside the consent it's asked with. The setting is the app's (`settings/ai_gates.rs`); every
//! gate that reads the two together names this.

/// Ask Cmdr's switch (`askCmdr.enabled`) as the gates need it: on, off by the person, or on by
/// the person and pinned off by the organization's policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskCmdrSwitch {
    /// The person switched it on.
    On,
    /// The person's own answer (or no answer yet). Withdraws the purpose of the wake backlog.
    Off,
    /// The person switched it on and the organization's policy (`DisableAI`) pins it off. Nothing
    /// runs, but nothing the person stored is taken away: the policy overlays, it never rewrites.
    ManagedOff,
}
