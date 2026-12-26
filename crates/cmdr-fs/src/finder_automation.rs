//! What macOS has stored about Cmdr controlling Finder over Apple Events
//! (System Settings > Privacy & Security > Automation, `kTCCServiceAppleEvents`),
//! asked WITHOUT prompting.
//!
//! Two features ask Finder for something through a spawned `osascript`: Get Info
//! (the app's `crates/cmdr-file-tools/src/get_info.rs`) and the last-resort trash route
//! (`cmdr-operations`' `delete/trash/platform/macos/finder.rs`). Once the person
//! has said no, every later ask dies with -1743 and nothing on screen, which
//! nothing would ever report, so both read the stored answer first and explain a
//! denial themselves.

/// What macOS has stored about Cmdr controlling Finder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinderAutomation {
    /// The person allowed it.
    Allowed,
    /// No answer yet: the next ask shows macOS's one-time prompt.
    NotAskedYet,
    /// The person turned it off, so macOS drops every ask without a word.
    Denied,
    /// The question couldn't be answered (Finder not running, say). `osascript`
    /// launches Finder and asks again, so a caller proceeds.
    Unknown,
}

mod platform;

/// Reads the stored answer for "may Cmdr send Finder any event", never prompting.
/// `Unknown` off macOS, where there's no Finder.
pub fn finder_automation() -> FinderAutomation {
    platform::finder_status().map_or(FinderAutomation::Unknown, from_status)
}

/// Reads `AEDeterminePermissionToAutomateTarget`'s status. The codes are
/// `AppleEvents.h`'s: `noErr`, `errAEEventNotPermitted`, and
/// `errAEEventWouldRequireUserConsent`.
fn from_status(status: i32) -> FinderAutomation {
    match status {
        0 => FinderAutomation::Allowed,
        -1743 => FinderAutomation::Denied,
        -1744 => FinderAutomation::NotAskedYet,
        _ => FinderAutomation::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_permission_answer_by_status_code() {
        assert_eq!(from_status(0), FinderAutomation::Allowed);
        assert_eq!(from_status(-1743), FinderAutomation::Denied);
        assert_eq!(from_status(-1744), FinderAutomation::NotAskedYet);
        // `procNotFound`: Finder isn't running, so the database wasn't consulted.
        assert_eq!(from_status(-600), FinderAutomation::Unknown);
    }
}
