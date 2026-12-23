//! Which of two clashing files is older: "Overwrite all older" in every engine, and every
//! `destination_is_newer`.
//!
//! One rule in one place, so a clash never says the destination is newer when the policy
//! treats the two files as the same age.

use std::time::{SystemTime, UNIX_EPOCH};

/// How far apart two modified times may be and still count as the same, in whole
/// seconds. FAT and many network shares store time in 2 s steps, so a faithful copy
/// can read a second or two older than its original. The same number as Synchronize
/// folders' (`DEFAULT_TOLERANCE_SECS` in `cmdr-sync`'s `model.rs`).
const SAME_AGE_TOLERANCE_SECS: i64 = 2;

/// Whether a file modified at `modified` is older than one modified at `other`
/// (whole Unix seconds), by more than a filesystem's rounding can explain. An
/// unknown time is never older.
pub(super) fn is_older(modified: Option<i64>, other: Option<i64>) -> bool {
    matches!(
        (modified, other),
        (Some(modified), Some(other)) if other.saturating_sub(modified) > SAME_AGE_TOLERANCE_SECS
    )
}

/// `time` in whole Unix seconds, rounded down: the precision a volume lists, so a
/// local file compares the same way. Negative before 1970.
pub(super) fn unix_secs(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(since) => since.as_secs() as i64,
        Err(before) => {
            let before = before.duration();
            -(before.as_secs() as i64) - i64::from(before.subsec_nanos() > 0)
        }
    }
}

#[cfg(test)]
#[path = "conflict_age_tests.rs"]
mod tests;
