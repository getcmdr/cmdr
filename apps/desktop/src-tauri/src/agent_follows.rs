//! What a moved setting sets off in the assistant, in one visible list. `settings::store_watch` tells `lib.rs` once the
//! file holds the new value, whichever window made the change, and `lib.rs` hands the assistant's here.

use crate::agent::{self, chat, wake};
use crate::settings::store_watch::FreshKeyMove;

/// Follows a setting the assistant reads fresh.
///
/// - The Ask Cmdr switch: [`agent::follow_switch`].
/// - The proactive cadence: it drives a timer parked on the wake loop's own thread, so the loop
///   has to hear it to re-read and re-arm (turning proactive on wakes a parked scheduler; a
///   lengthened delay reaches the folders already queued, since the inbox merge is min-only).
/// - Ask Cmdr's model: read fresh at use, but it lifts a backoff the wake loop holds against the
///   old model (`agent/wake/schedule.rs`).
/// - The spend limit: the answer running or paused right now follows it.
pub(crate) fn settings_move(moved: FreshKeyMove) {
    match moved {
        FreshKeyMove::AskCmdrSwitch => agent::follow_switch(),
        FreshKeyMove::WakeCadence => wake::send_control(wake::WakeControl::SettingsChanged),
        FreshKeyMove::AgentModel => wake::send_control(wake::WakeControl::ProviderChanged),
        FreshKeyMove::SpendPause => chat::spend_pause::refresh_limit(),
        // Not the assistant's: `lib.rs` routes the theme to `themes::follow_selection` and background
        // mode to `background::follow_settings`.
        FreshKeyMove::ReadAtUse | FreshKeyMove::ActiveTheme | FreshKeyMove::Background => {}
    }
}
