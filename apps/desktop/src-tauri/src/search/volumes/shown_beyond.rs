//! Which volumes' arenas a search went beyond (Decision 12).

use std::sync::{LazyLock, Mutex};

use crate::ignore_poison::IgnorePoison;

/// Volumes where a search has shown what's in folders the index didn't cover.
///
/// The index can list those folders at any moment, and from then on it answers for
/// them: from an arena that may predate them, which would show FEWER results than
/// the search before, with no signal. Only these volumes are marked. Background
/// indexing writes rows constantly on the boot disk, and catching up on that would
/// put work in front of every search ([`get_loaded`](super::get_loaded) says why that was removed once
/// already), while the lag it would close is the ordinary index lag search has
/// always had.
static SHOWN_BEYOND: LazyLock<Mutex<std::collections::HashSet<String>>> =
    LazyLock::new(|| Mutex::new(std::collections::HashSet::new()));

/// Record that a search showed what's in folders this volume's index doesn't cover,
/// so the next query catches its arena up before trusting it for them.
pub(crate) fn mark_shown_beyond(volume_id: &str) {
    SHOWN_BEYOND.lock_ignore_poison().insert(volume_id.to_string());
}

/// Take the mark, if there is one. Taking it is the caller's promise to catch the
/// arena up; the query that takes it marks the volume again if it shows such
/// folders too.
pub(crate) fn take_shown_beyond(volume_id: &str) -> bool {
    SHOWN_BEYOND.lock_ignore_poison().remove(volume_id)
}
