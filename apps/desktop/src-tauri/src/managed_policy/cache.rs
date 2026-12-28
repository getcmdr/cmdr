//! The process-wide policy: read lazily on first use, re-read on the refresh triggers, and handed
//! out as a cheap `Arc`. Triggers and why each exists: `DETAILS.md` § Refresh.

use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use crate::ignore_poison::{IgnorePoison, RwLockIgnorePoison};

use super::ManagedPolicy;
use super::effects::{self, PolicyApplied, PolicyChange};
use super::keys::{self, Parsed};
use super::provisioning::ProvisionedLicense;

/// Names a plist file that replaces the managed layer, in debug and E2E builds only.
#[cfg(any(debug_assertions, feature = "playwright-e2e", test))]
const OVERRIDE_ENV: &str = "CMDR_MANAGED_PREFS_FILE";

/// An egress read younger than this reuses the last one: an Ask Cmdr tool loop or a suggestion
/// stream fires many requests, and one `cfprefsd` round trip per second is plenty.
const EGRESS_MAX_AGE: Duration = Duration::from_secs(1);

static CACHE: PolicyCache = PolicyCache::new(read_configured_source);

/// The cached policy. The first call anywhere in the process reads it synchronously, so no caller
/// ever sees the "not loaded yet" `Default` (which would be no restriction).
pub fn current() -> Arc<ManagedPolicy> {
    #[cfg(test)]
    if let Some(policy) = test_override() {
        return policy;
    }
    CACHE.current()
}

/// The license the organization manages, from the same read pass as [`current`]. `None`: nothing
/// manages it. ❌ Never derive a restriction from it: it's beside the policy, not in it.
pub fn managed_license() -> Option<ProvisionedLicense> {
    CACHE.license()
}

/// Re-reads the policy now and applies a change (event plus immediate stops). Blocking: call it off
/// the main thread. Returns whether the policy or the managed license changed.
pub fn refresh() -> bool {
    let reread = CACHE.refresh();
    let changed = reread.changed_anything();
    reread.apply();
    changed
}

/// The policy as it is right now, for a path about to send bytes off the Mac (rule 6). Reads
/// fresh unless the last read is under a second old, on a blocking thread so a slow `cfprefsd`
/// never stalls a tokio worker.
pub async fn for_egress() -> Arc<ManagedPolicy> {
    #[cfg(test)]
    if let Some(policy) = test_override() {
        return policy;
    }
    if !CACHE.is_fresh(EGRESS_MAX_AGE) {
        reread_for_egress(|| CACHE.refresh_if_older_than(EGRESS_MAX_AGE)).await;
    }
    current()
}

/// Re-reads on a blocking thread, and runs a change's effects there too. ❗ Not after the `await`:
/// a caller dropped while it waits would leave the new policy in the cache with its stops never run.
async fn reread_for_egress(reread: impl FnOnce() -> Reread + Send + 'static) {
    let applied = tauri::async_runtime::spawn_blocking(move || {
        reread().apply();
    });
    if let Err(e) = applied.await {
        log::warn!(target: "managed_policy", "The egress policy read panicked ({e}); using the cached policy");
    }
}

#[cfg(test)]
thread_local! {
    static TEST_POLICY: std::cell::RefCell<Option<Arc<ManagedPolicy>>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn test_override() -> Option<Arc<ManagedPolicy>> {
    TEST_POLICY.with_borrow(Clone::clone)
}

/// While alive, [`current`] and [`for_egress`] on THIS thread answer `policy`. Per thread, so
/// parallel tests can't see each other's policy; a `#[tokio::test]` (current-thread runtime) runs
/// its tasks on the test thread, so the override reaches them too.
#[cfg(test)]
#[must_use = "the override ends when the guard drops"]
pub struct PolicyOverride(());

#[cfg(test)]
pub fn override_for_test(policy: ManagedPolicy) -> PolicyOverride {
    TEST_POLICY.with_borrow_mut(|slot| *slot = Some(Arc::new(policy)));
    PolicyOverride(())
}

#[cfg(test)]
impl Drop for PolicyOverride {
    fn drop(&mut self) {
        TEST_POLICY.with_borrow_mut(|slot| *slot = None);
    }
}

/// Connects what a policy sets off (`effects`, the app's one ordered list), reads the policy (if
/// nothing has yet), and starts the refresh triggers. Call from `setup()` before anything that
/// might send.
pub fn init(effects: impl Fn(PolicyApplied) + Send + Sync + 'static) {
    effects::launch(effects);
    #[cfg(any(debug_assertions, feature = "playwright-e2e", test))]
    if let Some(path) = crate::native_text::env_path(OVERRIDE_ENV) {
        // The file stands in for the whole managed layer, so its own watch is the trigger that
        // matters; the OS ones below only re-read the same file.
        super::override_watch::start(path);
    }
    super::platform::start_refresh_triggers();
}

fn read_configured_source() -> Parsed {
    #[cfg(any(debug_assertions, feature = "playwright-e2e", test))]
    if let Some(path) = crate::native_text::env_path(OVERRIDE_ENV) {
        log::debug!(target: "managed_policy", "Reading the managed policy from {OVERRIDE_ENV}");
        return keys::parse(&super::source::PlistFileSource::read(&path));
    }
    keys::parse(&*super::platform::system_source())
}

/// What a re-read found changed.
#[derive(Debug, Default)]
struct Reread {
    policy: Option<PolicyChange>,
    license_changed: bool,
}

impl Reread {
    fn changed_anything(&self) -> bool {
        self.policy.is_some() || self.license_changed
    }

    /// Runs what the change sets off, on this thread. ❗ The policy first: its order is a security
    /// promise (`policy_effects.rs`), and a license waits.
    fn apply(self) {
        if let Some(change) = self.policy {
            effects::apply_change(change);
        }
        if self.license_changed {
            effects::apply_license_change();
        }
    }
}

struct Snapshot {
    policy: Arc<ManagedPolicy>,
    license: Option<ProvisionedLicense>,
    warnings: Vec<String>,
    read_at: Instant,
}

impl Snapshot {
    fn new(parsed: Parsed) -> Self {
        log_warnings(&parsed.warnings);
        Self {
            policy: Arc::new(parsed.policy),
            license: parsed.license,
            warnings: parsed.warnings,
            read_at: Instant::now(),
        }
    }
}

fn log_warnings(warnings: &[String]) {
    for warning in warnings {
        log::warn!(target: "managed_policy", "{warning}");
    }
}

/// The lazily loaded, refreshable policy. A struct (not bare statics) so tests can build one over a
/// fake loader and prove the lazy first read.
struct PolicyCache {
    load: fn() -> Parsed,
    state: OnceLock<RwLock<Snapshot>>,
    /// Serializes reads, so callers racing for a stale cache make one `cfprefsd` trip, not many.
    refresh_lock: Mutex<()>,
}

impl PolicyCache {
    const fn new(load: fn() -> Parsed) -> Self {
        Self {
            load,
            state: OnceLock::new(),
            refresh_lock: Mutex::new(()),
        }
    }

    /// The snapshot, reading it synchronously on first use. ❗ This lazy read is what makes
    /// `current()` never fail open: there is no "not loaded yet" state to observe.
    fn state(&self) -> &RwLock<Snapshot> {
        self.state.get_or_init(|| RwLock::new(Snapshot::new((self.load)())))
    }

    fn current(&self) -> Arc<ManagedPolicy> {
        Arc::clone(&self.state().read_ignore_poison().policy)
    }

    fn license(&self) -> Option<ProvisionedLicense> {
        self.state().read_ignore_poison().license.clone()
    }

    fn is_fresh(&self, max_age: Duration) -> bool {
        self.state().read_ignore_poison().read_at.elapsed() < max_age
    }

    fn refresh(&self) -> Reread {
        self.reload(None)
    }

    fn refresh_if_older_than(&self, max_age: Duration) -> Reread {
        self.reload(Some(max_age))
    }

    /// Reads the source again (unless a read under `max_age` old already happened while this one
    /// waited its turn) and swaps the result in. Returns what changed.
    fn reload(&self, max_age: Option<Duration>) -> Reread {
        let state = self.state();
        let _turn = self.refresh_lock.lock_ignore_poison();
        if max_age.is_some_and(|max_age| self.is_fresh(max_age)) {
            return Reread::default();
        }
        let parsed = (self.load)();

        let mut snapshot = state.write_ignore_poison();
        if parsed.warnings != snapshot.warnings {
            log_warnings(&parsed.warnings);
            snapshot.warnings = parsed.warnings;
        }
        snapshot.read_at = Instant::now();
        let license_changed = snapshot.license != parsed.license;
        snapshot.license = parsed.license;
        let policy = (*snapshot.policy != parsed.policy).then(|| {
            let new = Arc::new(parsed.policy);
            let old = std::mem::replace(&mut snapshot.policy, Arc::clone(&new));
            PolicyChange { old, new }
        });
        Reread {
            policy,
            license_changed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::managed_policy::UpdatePolicy;
    use crate::managed_policy::keys::{DISABLE_UPDATES, DISABLE_USAGE_STATS, LICENSE_KEY};
    use crate::managed_policy::source::FakeSource;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;

    fn updates_off() -> Parsed {
        keys::parse(&FakeSource::with(&[(DISABLE_UPDATES, plist::Value::Boolean(true))]))
    }

    #[test]
    fn the_first_read_returns_the_real_policy_not_the_default() {
        let cache = PolicyCache::new(updates_off);
        assert_eq!(cache.current().updates(), UpdatePolicy::Disabled);
    }

    /// The request that noticed a change can be dropped while it waits for the read (a stopped Ask
    /// Cmdr turn). The change's effects still run.
    #[tokio::test]
    async fn a_change_applies_though_the_request_that_noticed_it_was_dropped() {
        let (applied, heard) = mpsc::channel();
        effects::connect_for_test(move |_| applied.send(()).expect("the test listens"));
        let (finish_read, read_waits) = mpsc::channel();
        let mut request = Box::pin(reread_for_egress(move || {
            read_waits.recv().expect("the test lets it finish");
            Reread {
                policy: Some(PolicyChange {
                    old: Arc::new(ManagedPolicy::default()),
                    new: Arc::new(updates_off().policy),
                }),
                license_changed: false,
            }
        }));
        tokio::select! {
            biased;
            () = &mut request => panic!("the read is still waiting"),
            () = std::future::ready(()) => {}
        }

        drop(request);
        finish_read.send(()).expect("the read is still waiting");

        heard.recv_timeout(Duration::from_secs(5)).expect("the effects ran");
    }

    static READS: AtomicUsize = AtomicUsize::new(0);

    /// Each read returns the next policy in a fixed script: usage stats off, then also updates off.
    fn scripted() -> Parsed {
        let n = READS.fetch_add(1, Ordering::SeqCst);
        let mut entries = vec![(DISABLE_USAGE_STATS, plist::Value::Boolean(true))];
        if n >= 1 {
            entries.push((DISABLE_UPDATES, plist::Value::Boolean(true)));
        }
        keys::parse(&FakeSource::with(&entries))
    }

    #[test]
    fn refresh_reports_a_change_once_and_keeps_the_rest_quiet() {
        let cache = PolicyCache::new(scripted);
        assert!(cache.current().usage_stats_disabled());
        assert!(!matches!(cache.current().updates(), UpdatePolicy::Disabled));

        let change = cache.refresh().policy.expect("the second read changes the policy");
        assert!(!matches!(change.old.updates(), UpdatePolicy::Disabled));
        assert_eq!(change.new.updates(), UpdatePolicy::Disabled);
        assert_eq!(cache.current().updates(), UpdatePolicy::Disabled);

        assert!(
            !cache.refresh().changed_anything(),
            "the same policy again is no change"
        );
    }

    /// A `LicenseKey` alone moves no restriction, so the policy comparison can't see it.
    #[test]
    fn a_license_that_comes_changes_or_goes_is_a_change_of_its_own() {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        fn license_scripted() -> Parsed {
            let key = |text: &str| vec![(LICENSE_KEY, plist::Value::String(text.into()))];
            keys::parse(&FakeSource::with(&match COUNT.fetch_add(1, Ordering::SeqCst) {
                0 => vec![],
                1 | 2 => key("CMDR-TEST-TEST-0001"),
                3 => key("CMDR-TEST-TEST-0002"),
                _ => vec![],
            }))
        }
        let cache = PolicyCache::new(license_scripted);
        assert!(cache.license().is_none());

        let mut changes = Vec::new();
        for _ in 0..4 {
            let reread = cache.refresh();
            assert!(reread.policy.is_none(), "a license restricts nothing");
            changes.push((reread.license_changed, cache.license().is_some()));
        }

        assert_eq!(changes, [(true, true), (false, true), (true, true), (true, false)]);
    }

    /// One read can find both. The policy's stops are over before the license hears.
    #[test]
    fn a_policy_change_goes_before_a_license_change() {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&heard);
        effects::connect_for_test(move |applied| {
            sink.lock_ignore_poison().push(match applied {
                PolicyApplied::LicenseKeyChanged => "license",
                _ => "policy",
            });
        });

        Reread {
            policy: Some(PolicyChange {
                old: Arc::new(ManagedPolicy::default()),
                new: Arc::new(updates_off().policy),
            }),
            license_changed: true,
        }
        .apply();

        assert_eq!(*heard.lock_ignore_poison(), ["policy", "license"]);
    }

    #[test]
    fn an_egress_read_inside_the_window_reuses_the_last_one() {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        fn counting() -> Parsed {
            COUNT.fetch_add(1, Ordering::SeqCst);
            keys::parse(&FakeSource::default())
        }
        let cache = PolicyCache::new(counting);
        let _ = cache.current();
        assert_eq!(COUNT.load(Ordering::SeqCst), 1);

        assert!(cache.is_fresh(Duration::from_secs(60)));
        assert!(!cache.refresh_if_older_than(Duration::from_secs(60)).changed_anything());
        assert_eq!(COUNT.load(Ordering::SeqCst), 1, "a fresh cache isn't re-read");

        assert!(!cache.is_fresh(Duration::ZERO));
        assert!(!cache.refresh_if_older_than(Duration::ZERO).changed_anything());
        assert_eq!(COUNT.load(Ordering::SeqCst), 2, "a stale cache is re-read");
    }
}
