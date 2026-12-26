//! SMB share listing cache.
//!
//! Provides caching functionality for share listing results to reduce
//! network round-trips and improve responsiveness, plus the person's listing budget
//! (`network.timeout`, `network.shareCacheDuration`) that `smb_client::list_shares` falls back to.

use cmdr_smb::ShareListResult;
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Cached share list with expiration.
pub(super) struct CachedShares {
    result: ShareListResult,
    expires_at: Instant,
}

/// Share cache with configurable TTL.
static SHARE_CACHE: std::sync::OnceLock<Mutex<HashMap<String, CachedShares>>> = std::sync::OnceLock::new();

/// Default cache TTL (30 seconds), the `network.shareCacheDuration` default.
pub(crate) const DEFAULT_CACHE_TTL_MS: u64 = 30_000;
/// Default list shares timeout (15 seconds), the `network.timeout` default.
pub(crate) const DEFAULT_LIST_SHARES_TIMEOUT_MS: u64 = 15_000;

/// The person's `network.timeout`, read from `settings.json` at launch and pushed live by the
/// frontend's settings applier.
static LIST_SHARES_TIMEOUT_MS: AtomicU64 = AtomicU64::new(DEFAULT_LIST_SHARES_TIMEOUT_MS);
/// The person's `network.shareCacheDuration`, kept the same way.
static SHARE_CACHE_TTL_MS: AtomicU64 = AtomicU64::new(DEFAULT_CACHE_TTL_MS);

/// Sets the timeout a share listing gets when its caller names none.
pub fn set_list_shares_timeout_ms(ms: u64) {
    LIST_SHARES_TIMEOUT_MS.store(ms, Ordering::Relaxed);
}

/// The timeout a share listing gets when its caller names none: the `network.timeout` setting.
pub(crate) fn list_shares_timeout_ms() -> u64 {
    LIST_SHARES_TIMEOUT_MS.load(Ordering::Relaxed)
}

/// Sets how long a share listing is cached when its caller names no TTL.
pub fn set_share_cache_ttl_ms(ms: u64) {
    SHARE_CACHE_TTL_MS.store(ms, Ordering::Relaxed);
}

/// How long a share listing is cached when its caller names no TTL: the
/// `network.shareCacheDuration` setting.
pub(crate) fn share_cache_ttl_ms() -> u64 {
    SHARE_CACHE_TTL_MS.load(Ordering::Relaxed)
}

fn get_share_cache() -> &'static Mutex<HashMap<String, CachedShares>> {
    SHARE_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Gets cached shares for a host if still valid.
pub(crate) fn get_cached_shares(host_id: &str) -> Option<ShareListResult> {
    let cache = get_share_cache().lock().ok()?;
    let entry = cache.get(host_id)?;

    if Instant::now() < entry.expires_at {
        let mut result = entry.result.clone();
        result.from_cache = true;
        Some(result)
    } else {
        None
    }
}

/// Caches share list for a host with a configurable TTL.
pub(crate) fn cache_shares(host_id: &str, result: &ShareListResult, cache_ttl_ms: u64) {
    if let Ok(mut cache) = get_share_cache().lock() {
        // Clean up expired entries while we're here
        let now = Instant::now();
        cache.retain(|_, v| v.expires_at > now);

        let ttl = Duration::from_millis(cache_ttl_ms);
        cache.insert(
            host_id.to_string(),
            CachedShares {
                result: result.clone(),
                expires_at: now + ttl,
            },
        );
    }
}

/// Invalidates the cached share list for a host. Called when the user
/// disconnects from a host (`disconnect_network_host`) so a later browse
/// re-fetches the share list and auth mode fresh instead of serving a stale
/// cached entry (a server that went away, or whose creds/shares changed).
pub fn invalidate_cache(host_id: &str) {
    if let Ok(mut cache) = get_share_cache().lock() {
        cache.remove(host_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cmdr_smb::AuthMode;
    use cmdr_smb::ShareInfo;

    #[test]
    fn test_cache_operations() {
        let host_id = "test-host-cache";

        // Initially no cache
        assert!(get_cached_shares(host_id).is_none());

        // Cache something
        let result = ShareListResult {
            shares: vec![ShareInfo {
                name: "TestShare".to_string(),
                is_disk: true,
                comment: None,
                is_hidden: false,
            }],
            auth_mode: AuthMode::GuestAllowed,
            from_cache: false,
        };
        cache_shares(host_id, &result, DEFAULT_CACHE_TTL_MS);

        // Should be cached now
        let cached = get_cached_shares(host_id);
        assert!(cached.is_some());
        let cached = cached.unwrap();
        assert!(cached.from_cache);
        assert_eq!(cached.shares.len(), 1);
        assert_eq!(cached.shares[0].name, "TestShare");

        // Invalidate
        invalidate_cache(host_id);
        assert!(get_cached_shares(host_id).is_none());
    }
}
