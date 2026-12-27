//! The macOS release store: one data protection keychain item holding the whole grant set (§ 7 of the plan).
//!
//! Only code carrying our access group (`Entitlements.release.plist` plus the embedded profile) can read, write, or
//! delete the item; a program running as the person gets `-34018`. So there's no copy to replay and no MAC.
//!
//! ❌ Never the legacy login keychain here: its ACL prompt hangs an unattended core. `use_protected_keychain` is on
//! every query, and no access-control flags that could ask the person anything are set.
//!
//! The real `SecItem*` calls need the profile, which a test binary can't carry. They're proven by G2b's probe (the
//! same calls in a scratch bundle signed with the profile) and G12's signed check; the cells below cover what's pure
//! (the item's identity, the status map, the store over a faked item) plus the real calls from an unentitled
//! binary, which must all be refused.

use std::path::Path;

use cmdr_grants::{GrantSet, GrantStore, StoreFault, StorePromise};
use security_framework::access_control::{ProtectionMode, SecAccessControl};
use security_framework::passwords::{
    PasswordOptions, delete_generic_password_options, generic_password, set_generic_password_options,
};
use sha2::{Digest, Sha256};

pub(super) const SERVICE: &str = "com.veszelovszki.cmdr.grants";
/// Team prefix plus the group; the profile and `Entitlements.release.plist` name the same string.
pub(crate) const ACCESS_GROUP: &str = "83H6YAQMNP.com.veszelovszki.cmdr.grants";

/// `errSecItemNotFound`.
const NOT_FOUND: i32 = -25300;
/// `errSecMissingEntitlement`: the code doesn't carry the access group.
const MISSING_ENTITLEMENT: i32 = -34018;

/// The item's account: per data dir, so two instances (dev, E2E, a second install) keep their own, like the
/// socket's address does.
pub(super) fn account_for(data_dir: &Path) -> String {
    let digest = Sha256::digest(data_dir.as_os_str().as_encoded_bytes());
    let short: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
    format!("grants-v1-{short}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Op {
    Read,
    Write,
    Delete,
}

/// What a keychain status means for a store caller. Not found is the caller's `Ok(None)`, never a fault.
pub(super) fn fault_for_status(op: Op, status: i32) -> StoreFault {
    match (status, op) {
        (MISSING_ENTITLEMENT, _) => StoreFault::MissingEntitlement,
        (_, Op::Write) => StoreFault::SaveFailed,
        (_, Op::Read | Op::Delete) => StoreFault::Unreadable,
    }
}

/// The three things the store does to its one item. A seam so the cells fake the keychain.
pub(super) trait ItemOps: Send + Sync {
    /// The item's bytes, `Ok(None)` when there's no item.
    fn read(&self) -> Result<Option<Vec<u8>>, StoreFault>;
    /// Adds the item or updates it whole.
    fn write(&self, bytes: &[u8]) -> Result<(), StoreFault>;
    /// Removes the item; no item is fine.
    fn delete(&self) -> Result<(), StoreFault>;
}

/// The real item, through `security-framework`.
pub(super) struct SecItem {
    account: String,
}

impl SecItem {
    pub(super) fn new(account: String) -> SecItem {
        SecItem { account }
    }

    /// One shape for add, read, update, and delete (G2b's probe ran exactly this).
    fn options(&self) -> PasswordOptions {
        let mut options = PasswordOptions::new_generic_password(SERVICE, &self.account);
        options.use_protected_keychain();
        options.set_access_group(ACCESS_GROUP);
        options
    }
}

impl ItemOps for SecItem {
    fn read(&self) -> Result<Option<Vec<u8>>, StoreFault> {
        match generic_password(self.options()) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.code() == NOT_FOUND => Ok(None),
            Err(e) => Err(fault_for_status(Op::Read, e.code())),
        }
    }

    fn write(&self, bytes: &[u8]) -> Result<(), StoreFault> {
        let mut options = self.options();
        // After first unlock, this device only, and no flags: nothing here can ask the person for anything.
        let access =
            SecAccessControl::create_with_protection(Some(ProtectionMode::AccessibleAfterFirstUnlockThisDeviceOnly), 0)
                .map_err(|e| fault_for_status(Op::Write, e.code()))?;
        options.set_access_control(access);
        set_generic_password_options(bytes, options).map_err(|e| fault_for_status(Op::Write, e.code()))
    }

    fn delete(&self) -> Result<(), StoreFault> {
        match delete_generic_password_options(self.options()) {
            Ok(()) => Ok(()),
            Err(e) if e.code() == NOT_FOUND => Ok(()),
            Err(e) => Err(fault_for_status(Op::Delete, e.code())),
        }
    }
}

pub(super) struct KeychainStore<O: ItemOps> {
    item: O,
}

impl<O: ItemOps> KeychainStore<O> {
    pub(super) fn new(item: O) -> KeychainStore<O> {
        KeychainStore { item }
    }
}

impl<O: ItemOps> GrantStore for KeychainStore<O> {
    fn load(&self) -> Result<Option<GrantSet>, StoreFault> {
        let Some(bytes) = self.item.read()? else {
            return Ok(None);
        };
        // The keychain vouches for who wrote it, so there's nothing to verify, only to parse.
        serde_json::from_slice::<GrantSet>(&bytes)
            .map(Some)
            .map_err(|_| StoreFault::Unparsable)
    }

    fn save(&self, set: &GrantSet) -> Result<(), StoreFault> {
        let bytes = serde_json::to_vec(set).map_err(|_| StoreFault::SaveFailed)?;
        self.item.write(&bytes)
    }

    fn promise(&self) -> StorePromise {
        StorePromise::CantBeForged
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::grants::store::test_sets::{full_set, one_allowed};

    /// `errSecNotAvailable`: this session has no keychain at all.
    const NO_KEYCHAIN: i32 = -25291;

    /// A fake item: bytes in a cell, a fault to hand back, and a log of what was written.
    #[derive(Default)]
    struct FakeItem {
        bytes: Mutex<Option<Vec<u8>>>,
        fault: Mutex<Option<StoreFault>>,
    }

    impl ItemOps for FakeItem {
        fn read(&self) -> Result<Option<Vec<u8>>, StoreFault> {
            if let Some(fault) = *self.fault.lock().unwrap() {
                return Err(fault);
            }
            Ok(self.bytes.lock().unwrap().clone())
        }
        fn write(&self, bytes: &[u8]) -> Result<(), StoreFault> {
            if let Some(fault) = *self.fault.lock().unwrap() {
                return Err(fault);
            }
            *self.bytes.lock().unwrap() = Some(bytes.to_vec());
            Ok(())
        }
        fn delete(&self) -> Result<(), StoreFault> {
            *self.bytes.lock().unwrap() = None;
            Ok(())
        }
    }

    #[test]
    fn the_item_is_named_by_the_plan() {
        assert_eq!(SERVICE, "com.veszelovszki.cmdr.grants");
        assert_eq!(ACCESS_GROUP, "83H6YAQMNP.com.veszelovszki.cmdr.grants");
    }

    #[test]
    fn the_account_follows_the_data_dir() {
        let a = account_for(Path::new("/tmp/test_data_a"));
        assert_eq!(a, account_for(Path::new("/tmp/test_data_a")));
        assert_ne!(a, account_for(Path::new("/tmp/test_data_b")));
        assert!(a.starts_with("grants-v1-"));
        assert_eq!(a.len(), "grants-v1-".len() + 16);
        assert!(!a.contains("test_data"), "the path itself never goes into the keychain");
    }

    #[test]
    fn statuses_map_to_typed_faults() {
        assert_eq!(fault_for_status(Op::Read, -34018), StoreFault::MissingEntitlement);
        assert_eq!(fault_for_status(Op::Write, -34018), StoreFault::MissingEntitlement);
        assert_eq!(fault_for_status(Op::Delete, -34018), StoreFault::MissingEntitlement);
        assert_eq!(fault_for_status(Op::Read, -25293), StoreFault::Unreadable);
        assert_eq!(fault_for_status(Op::Read, -25308), StoreFault::Unreadable);
        assert_eq!(fault_for_status(Op::Delete, -50), StoreFault::Unreadable);
        assert_eq!(fault_for_status(Op::Write, -25299), StoreFault::SaveFailed);
        assert_eq!(fault_for_status(Op::Write, -50), StoreFault::SaveFailed);
    }

    #[test]
    fn no_item_loads_as_none_and_a_save_round_trips() {
        let store = KeychainStore::new(FakeItem::default());
        assert_eq!(store.load(), Ok(None));
        let set = one_allowed("a");
        store.save(&set).unwrap();
        assert_eq!(store.load(), Ok(Some(set)));
    }

    #[test]
    fn a_full_set_fits_and_round_trips() {
        let store = KeychainStore::new(FakeItem::default());
        let set = full_set();
        store.save(&set).unwrap();
        assert_eq!(store.load(), Ok(Some(set)));
        let size = store.item.bytes.lock().unwrap().as_ref().unwrap().len();
        // The spike's real item held 274,329 bytes with eight picked folders per grant; ours has none.
        assert!(size < 400_000, "{size} bytes"); // allowed-pluralize-noun: assertion message
    }

    #[test]
    fn garbage_in_the_item_is_a_fault_never_a_grant() {
        let store = KeychainStore::new(FakeItem::default());
        *store.item.bytes.lock().unwrap() = Some(b"not json".to_vec());
        assert_eq!(store.load(), Err(StoreFault::Unparsable));
        // A set past a cap or of another version doesn't load either.
        *store.item.bytes.lock().unwrap() = Some(br#"{"version":99,"records":[]}"#.to_vec());
        assert_eq!(store.load(), Err(StoreFault::Unparsable));
        *store.item.bytes.lock().unwrap() = Some(Vec::new());
        assert_eq!(store.load(), Err(StoreFault::Unparsable));
    }

    #[test]
    fn a_keychain_error_is_the_stores_fault_and_a_failed_save_keeps_the_old_set() {
        let store = KeychainStore::new(FakeItem::default());
        let old = one_allowed("a");
        store.save(&old).unwrap();
        *store.item.fault.lock().unwrap() = Some(StoreFault::MissingEntitlement);
        assert_eq!(store.load(), Err(StoreFault::MissingEntitlement));
        assert_eq!(store.save(&one_allowed("b")), Err(StoreFault::MissingEntitlement));
        *store.item.fault.lock().unwrap() = None;
        assert_eq!(store.load(), Ok(Some(old)));
    }

    #[test]
    fn it_promises_what_only_the_keychain_group_can() {
        assert_eq!(
            KeychainStore::new(FakeItem::default()).promise(),
            StorePromise::CantBeForged
        );
    }

    /// The real calls a test binary can make: it carries no profile, so the keychain must refuse all three, whatever
    /// session it runs in. A logged-in session answers `-34018`, which also proves the query shape is accepted (not
    /// malformed) and the refusal maps. A session without a data protection keychain (launchd's `System` manager: a
    /// headless account) answers `-25291` to every call, so nothing is stored there either.
    ///
    /// The account is random, so no run meets a real item or another run's.
    #[test]
    fn an_unentitled_binary_is_refused_on_every_op() {
        let item = SecItem::new(format!("cmdr-test-{}", uuid::Uuid::new_v4()));
        let status = generic_password(item.options()).map(|_| ()).map_err(|e| e.code());
        let read = item.read().map(|_| ());
        let write = item.write(b"x");
        let delete = item.delete();
        let (read_fault, write_fault) = match status {
            Err(MISSING_ENTITLEMENT) => (StoreFault::MissingEntitlement, StoreFault::MissingEntitlement),
            Err(NO_KEYCHAIN) => (StoreFault::Unreadable, StoreFault::SaveFailed),
            other => panic!("expected a refusal, got {other:?}"),
        };
        assert_eq!(read, Err(read_fault), "read must be refused");
        assert_eq!(write, Err(write_fault), "write must be refused");
        assert_eq!(delete, Err(read_fault), "delete must be refused");
    }
}
