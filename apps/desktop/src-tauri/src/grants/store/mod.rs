//! Where the agent grants are kept (§ 7 of `docs/specs/agent-grants-plan.md`). `select` picks the backend from
//! facts about the running code, the backends implement `cmdr_grants::GrantStore`, and [`open_at_launch`] loads once
//! and says so, once, when it can't trust what it found. Design and fail-closed rules: `CLAUDE.md`.

mod file;
mod platform;
mod select;
#[cfg(test)]
mod test_sets;

use std::path::Path;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use cmdr_grants::{GrantSet, GrantStore, StoreFault, StorePromise};

use crate::security_log::{self, GrantsSetAside, SecurityEvent};
use select::{Backend, Facts, GroupFact, NoStoreReason, Os};

const LOG_TARGET: &str = "grants";

/// The store the launch chose, set once by [`start_at_launch`].
static OPENED: OnceLock<Arc<dyn GrantStore>> = OnceLock::new();

/// The store the launch opened, `None` until its first read is done. Whoever holds the grant book treats `None` as
/// "no grants yet", which is also the fail-closed answer.
#[expect(dead_code, reason = "G6a's grant book is the first reader")]
pub(crate) fn opened() -> Option<Arc<dyn GrantStore>> {
    OPENED.get().cloned()
}

/// Grants off in this copy of Cmdr: every load says [`StoreFault::Unavailable`] and every save is refused, so the
/// book is empty and agents get `needsGrant` with `why: noStore`.
struct NoStore;

impl GrantStore for NoStore {
    fn load(&self) -> Result<Option<GrantSet>, StoreFault> {
        Err(StoreFault::Unavailable)
    }

    fn save(&self, _set: &GrantSet) -> Result<(), StoreFault> {
        Err(StoreFault::Unavailable)
    }

    fn promise(&self) -> StorePromise {
        StorePromise::ResistsCasualEditing
    }
}

/// The facts about this running code. The only place that asks the OS.
fn real_facts() -> Facts {
    let os = platform::os();
    Facts {
        os,
        group: platform::own_group(),
        e2e_honored: crate::test_mode::E2E_HONORED,
        // Only Linux needs the probe, and it writes a probe item to the Secret Service, so no other OS asks.
        secret_service: os == Os::Linux && platform::secret_service_answers(),
    }
}

/// A store that refuses every save until a load has succeeded in this run. A load that faults but keeps the data
/// (a key store or keychain that couldn't answer) leaves the book empty, and a save from that empty book would
/// overwrite every other agent's record, denials included. After a fault the caller loads again: the file store's
/// set-aside makes that load `Ok(None)`, so "Allow each agent again" works; a store that still can't answer keeps
/// refusing.
struct LoadFirst {
    inner: Arc<dyn GrantStore>,
    loaded: std::sync::atomic::AtomicBool,
}

impl LoadFirst {
    fn new(inner: Arc<dyn GrantStore>) -> Self {
        Self {
            inner,
            loaded: std::sync::atomic::AtomicBool::new(false),
        }
    }
}

impl GrantStore for LoadFirst {
    fn load(&self) -> Result<Option<GrantSet>, StoreFault> {
        let loaded = self.inner.load();
        self.loaded.store(loaded.is_ok(), std::sync::atomic::Ordering::SeqCst);
        loaded
    }

    fn save(&self, set: &GrantSet) -> Result<(), StoreFault> {
        if !self.loaded.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(StoreFault::SaveFailed);
        }
        self.inner.save(set)
    }

    fn promise(&self) -> StorePromise {
        self.inner.promise()
    }
}

fn build(backend: Backend, data_dir: &Path, keys: Box<dyn file::KeySource>) -> Arc<dyn GrantStore> {
    match backend {
        Backend::File => Arc::new(LoadFirst::new(Arc::new(file::FileStore::new(data_dir, keys)))),
        // A keychain pick only happens on macOS; where there's no such store, grants stay off.
        Backend::Keychain => platform::keychain_store(data_dir)
            .map(|store| Arc::new(LoadFirst::new(store)) as Arc<dyn GrantStore>)
            .unwrap_or_else(|| Arc::new(NoStore)),
        Backend::None(_) => Arc::new(NoStore),
    }
}

fn reason_for_backend(reason: NoStoreReason) -> GrantsSetAside {
    match reason {
        NoStoreReason::NotEntitled => GrantsSetAside::NoStoreNotEntitled,
        NoStoreReason::NoSecretService => GrantsSetAside::NoStoreNoSecretService,
    }
}

/// The log token for a fault found at launch. `None` for the faults a load can't produce.
fn reason_for_fault(fault: StoreFault) -> Option<GrantsSetAside> {
    match fault {
        StoreFault::MissingEntitlement => Some(GrantsSetAside::MissingEntitlement),
        StoreFault::Unreadable => Some(GrantsSetAside::Unreadable),
        StoreFault::NotVerified => Some(GrantsSetAside::NotVerified),
        StoreFault::Malformed(_) | StoreFault::Unparsable => Some(GrantsSetAside::Unparsable),
        // Handled by the backend pick, and a failed save isn't a launch finding.
        StoreFault::Unavailable | StoreFault::SaveFailed => None,
    }
}

/// Opens the store `backend` names and reads it once. A store that can't be trusted is said once (`report`) and the
/// caller starts with no grants; a store with nothing in it is quiet.
fn open_with(
    backend: Backend,
    data_dir: &Path,
    keys: Box<dyn file::KeySource>,
    report: &dyn Fn(GrantsSetAside),
) -> Arc<dyn GrantStore> {
    let store = build(backend, data_dir, keys);
    if let Backend::None(reason) = backend {
        report(reason_for_backend(reason));
        return store;
    }
    match store.load() {
        Ok(Some(set)) => {
            log::info!(target: LOG_TARGET, "Loaded {} agent record(s) from the grant store", set.records().len())
        }
        Ok(None) => log::info!(target: LOG_TARGET, "The grant store is empty"),
        Err(fault) => {
            log::warn!(target: LOG_TARGET, "The grant store couldn't be trusted ({fault:?}), so no agent holds a grant");
            if let Some(reason) = reason_for_fault(fault) {
                report(reason);
            }
        }
    }
    store
}

/// Opens the store off the main thread (the Linux Secret Service probe and the keychain can take a moment) and
/// reads it once. Call once at launch.
pub(crate) fn start_at_launch(data_dir: PathBuf) {
    let spawned = std::thread::Builder::new()
        .name("grant-store-open".into())
        .spawn(move || {
            let store = open_at_launch(&data_dir);
            let _ = OPENED.set(store);
        });
    if let Err(e) = spawned {
        log::warn!(target: LOG_TARGET, "The grant store didn't open, so no agent holds a grant: {e}");
    }
}

fn open_at_launch(data_dir: &Path) -> Arc<dyn GrantStore> {
    let facts = real_facts();
    if facts.os == Os::Mac && facts.group == GroupFact::Unreadable {
        log::warn!(target: LOG_TARGET, "This code's entitlements couldn't be read, so the keychain store is not used");
    }
    let backend = select::select(&facts);
    log::info!(target: LOG_TARGET, "Grant store: {backend:?}");
    open_with(backend, data_dir, Box::new(file::SecretsKey), &|reason| {
        security_log::record(SecurityEvent::AgentGrantsSetAside { reason });
    })
}

/// "Delete all Cmdr data": removes the keychain item when this code owns one. The file store's file goes with the
/// data dir and its key with the secret store's keys (`data_wipe`), so there's nothing to do for them here.
pub(crate) fn forget(data_dir: &Path) {
    if select::select(&real_facts()) == Backend::Keychain {
        platform::forget_keychain_item(data_dir);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;
    use crate::test_support::TestDir;
    use test_sets::one_allowed;

    struct NoKey;
    impl file::KeySource for NoKey {
        fn get(&self) -> Result<Option<Vec<u8>>, ()> {
            Ok(None)
        }
        fn put(&self, _key: &[u8]) -> Result<(), ()> {
            Ok(())
        }
    }

    fn open(backend: Backend, dir: &TestDir) -> (Arc<dyn GrantStore>, Vec<GrantsSetAside>) {
        let reported = RefCell::new(Vec::new());
        let store = open_with(backend, dir.as_ref(), Box::new(NoKey), &|reason| {
            reported.borrow_mut().push(reason)
        });
        (store, reported.into_inner())
    }

    #[test]
    fn no_store_refuses_everything_and_says_why_once() {
        let dir = TestDir::new("grants-open");
        for (reason, token) in [
            (NoStoreReason::NotEntitled, GrantsSetAside::NoStoreNotEntitled),
            (NoStoreReason::NoSecretService, GrantsSetAside::NoStoreNoSecretService),
        ] {
            let (store, reported) = open(Backend::None(reason), &dir);
            assert_eq!(reported, vec![token]);
            assert_eq!(store.load(), Err(StoreFault::Unavailable));
            assert_eq!(store.save(&one_allowed("a")), Err(StoreFault::Unavailable));
        }
        assert!(
            cmdr_fs::dir_read::read_dir(dir.as_ref()).unwrap().next().is_none(),
            "a refused save writes nothing: no agent-grants.json, no key"
        );
    }

    #[test]
    fn an_empty_file_store_loads_quietly() {
        let dir = TestDir::new("grants-open");
        let (store, reported) = open(Backend::File, &dir);
        assert!(reported.is_empty());
        assert_eq!(store.load(), Ok(None));
    }

    #[test]
    fn garbage_in_the_file_is_reported_once_and_the_copy_is_kept() {
        let dir = TestDir::new("grants-open");
        std::fs::write(dir.as_ref().join(file::FILE_NAME), "garbage").unwrap();
        let (store, reported) = open(Backend::File, &dir);
        assert_eq!(reported, vec![GrantsSetAside::NotVerified]);
        assert_eq!(store.load(), Ok(None), "the next load starts clean");
        let kept = cmdr_fs::dir_read::read_dir(dir.as_ref())
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .contains(".set-aside-")
            })
            .count();
        assert_eq!(kept, 1);
        let (_store, again) = open(Backend::File, &dir);
        assert!(again.is_empty(), "said once: the next launch is quiet");
    }

    #[test]
    fn a_save_is_refused_until_a_load_has_succeeded_and_after_a_load_that_faulted() {
        let inner = Arc::new(cmdr_grants::MemoryStore::new(StorePromise::ResistsCasualEditing));
        let old = one_allowed("a");
        inner.save(&old).unwrap();
        let store = LoadFirst::new(inner.clone());
        assert_eq!(
            store.save(&one_allowed("b")),
            Err(StoreFault::SaveFailed),
            "no load yet"
        );
        inner.fail_loads_with(Some(StoreFault::Unreadable));
        assert_eq!(store.load(), Err(StoreFault::Unreadable));
        assert_eq!(
            store.save(&one_allowed("b")),
            Err(StoreFault::SaveFailed),
            "a faulted load"
        );
        assert_eq!(inner.saves(), 1, "nothing overwrote the kept data");
        inner.fail_loads_with(None);
        assert_eq!(store.load(), Ok(Some(old)));
        store.save(&one_allowed("b")).unwrap();
        assert_eq!(store.load(), Ok(Some(one_allowed("b"))));
    }

    /// The real file store with a key store that can't answer: the save from the empty book is refused and the
    /// other agents' records survive.
    #[test]
    fn a_file_whose_key_cant_be_read_survives_a_save_attempt() {
        struct Flaky(std::sync::atomic::AtomicBool);
        impl file::KeySource for Arc<Flaky> {
            fn get(&self) -> Result<Option<Vec<u8>>, ()> {
                if self.0.load(std::sync::atomic::Ordering::SeqCst) {
                    return Err(());
                }
                Ok(Some(vec![9; 32]))
            }
            fn put(&self, _key: &[u8]) -> Result<(), ()> {
                Ok(())
            }
        }
        let dir = TestDir::new("grants-open");
        let flaky = Arc::new(Flaky(std::sync::atomic::AtomicBool::new(false)));
        let store = build(Backend::File, dir.as_ref(), Box::new(Arc::clone(&flaky)));
        store.load().unwrap();
        store.save(&one_allowed("a")).unwrap();
        let before = std::fs::read(dir.as_ref().join(file::FILE_NAME)).unwrap();
        flaky.0.store(true, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(store.load(), Err(StoreFault::Unreadable));
        assert_eq!(store.save(&GrantSet::new()), Err(StoreFault::SaveFailed));
        assert_eq!(std::fs::read(dir.as_ref().join(file::FILE_NAME)).unwrap(), before);
    }

    #[test]
    fn every_fault_a_load_can_find_has_a_log_token() {
        assert_eq!(
            reason_for_fault(StoreFault::MissingEntitlement),
            Some(GrantsSetAside::MissingEntitlement)
        );
        assert_eq!(
            reason_for_fault(StoreFault::Unreadable),
            Some(GrantsSetAside::Unreadable)
        );
        assert_eq!(
            reason_for_fault(StoreFault::NotVerified),
            Some(GrantsSetAside::NotVerified)
        );
        assert_eq!(
            reason_for_fault(StoreFault::Unparsable),
            Some(GrantsSetAside::Unparsable)
        );
        assert_eq!(reason_for_fault(StoreFault::SaveFailed), None);
    }
}
