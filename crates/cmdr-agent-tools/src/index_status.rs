//! The one word an agent reads for an index's state, shared by every tool and resource
//! that voices it, so two answers can never disagree.

use cmdr_index::Freshness;

/// The freshness token an agent matches on: `fresh` / `scanning` / `stale` /
/// `failed` / `paused`, or `off` when no index is registered. This is the single mapping the
/// resource and the `await index_status` condition share.
pub fn freshness_token(freshness: Option<Freshness>) -> &'static str {
    match freshness {
        Some(Freshness::Fresh) => "fresh",
        Some(Freshness::Scanning) => "scanning",
        Some(Freshness::Stale) => "stale",
        // The DB died with a fatal storage error; indexing stopped until rebuilt.
        Some(Freshness::Failed) => "failed",
        // The disk the index lives on is nearly full: nothing writes, the last-known
        // sizes keep serving (as stale), and it resumes by itself once there's room.
        Some(Freshness::Paused) => "paused",
        None => "off",
    }
}

/// The status token shown for a whole volume: `off` when its index isn't
/// registered/active, else the freshness token. The one place `enabled` +
/// `freshness` collapse into a single agent-facing word, shared by the
/// `cmdr://indexing` summary and the `cmdr://state` volumes `indexStatus` field
/// so the two can never disagree.
///
/// A paused index isn't active, yet it's no more "off" than a running one: its
/// sizes still serve. So `paused` shows through whatever `enabled` says.
pub fn status_token(enabled: bool, freshness: Option<Freshness>) -> &'static str {
    match freshness {
        Some(Freshness::Paused) => freshness_token(freshness),
        _ if enabled => freshness_token(freshness),
        _ => "off",
    }
}
