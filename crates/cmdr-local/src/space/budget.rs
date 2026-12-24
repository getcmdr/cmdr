//! How much of a drive the app's throwaway copies may fill: the viewer's kept copies and the
//! nested-archive scratch each size their own by it.

use std::path::Path;

mod platform;

/// The smaller of 1% of a drive's size and 10% of its free space.
fn budget_for(total_bytes: u64, available_bytes: u64) -> u64 {
    (total_bytes / 100).min(available_bytes / 10)
}

/// The most throwaway copies in `dir` may hold: the smaller of 1% of its drive and 10% of the
/// drive's free space, measured now (cheap on every OS, `platform::drive_space`). Zero, so
/// nothing is kept, when the drive can't be asked.
pub fn budget_at(dir: &Path) -> u64 {
    let Some(existing) = dir.ancestors().find(|ancestor| ancestor.exists()) else {
        return 0;
    };
    match platform::drive_space(existing) {
        Some(space) => match (space.total_bytes(), space.available_bytes()) {
            (Some(total), Some(available)) => budget_for(total, available),
            _ => 0,
        },
        None => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_budget_is_the_smaller_of_one_percent_of_the_drive_and_ten_percent_of_its_free_space() {
        // A 1 TB drive with 500 GB free: 10 GB (1% of the drive).
        assert_eq!(budget_for(1_000_000_000_000, 500_000_000_000), 10_000_000_000);
        // The same drive with 20 GB free: 2 GB (10% of free).
        assert_eq!(budget_for(1_000_000_000_000, 20_000_000_000), 2_000_000_000);
    }
}
