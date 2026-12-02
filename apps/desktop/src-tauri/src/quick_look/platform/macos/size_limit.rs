//! The Quick Look size limit: the biggest file Quick Look copies out of an archive (or
//! a repo's `.git` trees), or off a phone or server, to preview, `advanced.quickLookSizeLimitMb` in Settings.
//!
//! Seeded from `settings.json` at startup (`apply_saved_limit`), live-set by
//! `commands::settings::set_quick_look_size_limit_mb` (through the `quick_look/platform/` seam) when the person changes it. Decimal megabytes, as the
//! setting's "(MB)" label says, like the other MB settings in Advanced.

use std::sync::atomic::{AtomicU64, Ordering};

/// The registry default, `advanced.quickLookSizeLimitMb` in `definitions/advanced.ts`.
pub(crate) const DEFAULT_SIZE_LIMIT_MB: u64 = 50;

const BYTES_PER_MB: u64 = 1_000_000;

static SIZE_LIMIT_BYTES: AtomicU64 = AtomicU64::new(DEFAULT_SIZE_LIMIT_MB * BYTES_PER_MB);

/// The current limit, in bytes.
pub(crate) fn size_limit_bytes() -> u64 {
    SIZE_LIMIT_BYTES.load(Ordering::Relaxed)
}

/// Sets the limit, in decimal megabytes.
pub(crate) fn set_size_limit_mb(mb: u64) {
    SIZE_LIMIT_BYTES.store(mb.saturating_mul(BYTES_PER_MB), Ordering::Relaxed);
}

/// Seeds the limit from `settings.json` at startup: the saved MB, or the default when unset.
pub(crate) fn apply_saved_limit(saved_mb: Option<u64>) {
    set_size_limit_mb(saved_mb.unwrap_or(DEFAULT_SIZE_LIMIT_MB));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_limit_is_read_in_decimal_megabytes() {
        set_size_limit_mb(50);
        assert_eq!(size_limit_bytes(), 50_000_000);
        set_size_limit_mb(DEFAULT_SIZE_LIMIT_MB);
    }
}
