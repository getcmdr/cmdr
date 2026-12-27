//! The wall clock the proposal tools stamp their rows with.

use std::time::{SystemTime, UNIX_EPOCH};

/// Now, in Unix seconds. 0 for a clock set before 1970.
pub(crate) fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
