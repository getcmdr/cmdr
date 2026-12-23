//! Linux: no system proxy layer, so no PAC file ever reaches this arm. In tests, Cmdr's own runner
//! (`own_runner/`) stands in, so `crate::pac`'s shared cells and that runner meet on a real PAC
//! server here too.

use std::time::Duration;

use crate::entries::{Entry, PacSource};

/// No runner on Linux.
#[cfg(not(test))]
pub(crate) fn execute(_: &PacSource, _: &str, _: Duration) -> Option<Vec<Entry>> {
    None
}

/// Cmdr's own runner, on the PAC's text.
#[cfg(test)]
pub(crate) fn execute(source: &PacSource, url: &str, timeout: Duration) -> Option<Vec<Entry>> {
    use super::own_runner::{self, script_source, surroundings};

    let deadline = std::time::Instant::now() + timeout;
    let PacSource::Url(pac_url) = source else {
        return None;
    };
    let script = script_source::fetch(pac_url, timeout)?;
    let left = deadline.saturating_duration_since(std::time::Instant::now());
    own_runner::run(&script, url, surroundings::of_this_machine(), left).ok()
}

/// Nothing runs, so nothing overruns.
pub(crate) fn after_overrun(_: &PacSource) -> Option<Vec<Entry>> {
    None
}
