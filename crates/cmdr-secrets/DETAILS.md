# cmdr-secrets details

Depth for the pluggable secret store. `CLAUDE.md` holds the must-knows; this file holds rationale and Linux migration
notes.

## The public surface

Kept as narrow as its callers allow, since everything here is next to people's passwords. A new name should say who
asks.

- `SecretStore` and `SecretStoreError`: every caller, and the fakes that licensing's and the wipe's tests build.
- `open`, `StoreSetup`, and `OpenedStore`: the app's `secrets.rs` alone, once per run. `clippy.toml` refuses `open`
  anywhere else, and `crate::secrets` re-exports only what the rest of the app needs, so nobody builds a second store.
- `item_name`: "Delete all Cmdr data", to name what it couldn't remove.
- `system_keychain_smb` (macOS): `server_query_candidates`, `account_for_any`, `read_password`, and what the last one
  answers. The network's two saved-password arms ask.
- `testing::file_store` (a feature, off in every shipped build): the file store the app's `TestStore` writes to.

No backend is public, so nobody can pick one past `open`. What this needs from the app comes in through `StoreSetup`:
the data folder (asked only when a file store opens, so a Mac on the Keychain never makes it here), the E2E answer, and
whether this build honors the plaintext override. **Why the app decides that last one**: it turns on the app's
`playwright-e2e` feature, and a copy of the feature here could be on or off by itself.

## Decisions

- **Generic byte storage, not typed credentials**: the trait stores opaque `&[u8]` / `Vec<u8>` so it stays reusable for
  any future secret type. Callers (`crates/cmdr-network/src/keychain.rs`, `ai/api_keys.rs`) own their own serialization.
- **Backend chosen at init, not per-operation (Linux)**: the design picks one backend at startup via an `is_available()`
  write-read-delete probe. A consequence: credentials saved to Secret Service won't be found if the service later
  becomes unavailable (for example switching from a full desktop environment to headless mid-session). Acceptable
  because Linux SMB is alpha and the scenario is rare.
- **`EncryptedFileStore` and `PlainFileStore` have separate `Mutex` statics** (compiled on different platforms).
- **The Linux probe** (`KeyringStore::is_available()`, a full write-read-delete once at startup) catches locked keyrings
  that silently accept writes without persisting.
- **The test backend refuses to guess a directory**: the app's `init_store()` returns `TestStore` under its own
  `cfg(test)`, so no feature decides whether a test can reach the Keychain, and `TestStore` resolves `CMDR_DATA_DIR`
  fresh on every operation rather than sampling it once, so a test's `crate::test_support::isolate_secrets()` lands
  whatever order the process-global `LazyLock` initialized in. When that var is unset it panics instead of falling back
  to the platform data dir. The fallback is the developer's real `secrets.json`: the suite wrote five live fixtures into
  one, and the entries it left behind then broke `commands::sftp` and `commands::webdav`'s "nothing is stored before
  anything is saved" opener on every subsequent run, on every branch. `TestStore` is `#[cfg(test)]`-only and the app has
  no integration-test targets, so the panic is unreachable from any shipped build. Which tests need the helper, and why
  the reach is wider than it looks: `docs/testing.md` § "Secret-store isolation (Rust)".

## Linux migration notes

- **Encrypted-file path**: `~/.local/share/com.veszelovszki.cmdr/credentials.enc`, matching the app data dir convention.
  (Linux alpha users from before this convention would re-enter SMB passwords after upgrade.)
- **A new machine id makes `credentials.enc` unreadable for good** (a home folder restored onto a new install, a cloned
  VM). `get` and `keys` answer the error and touch nothing. The first `set` or `delete` sets the file aside through
  `cmdr_state_recovery::set_aside` (`StateFile::Credentials`, one notice) and starts an empty store. Before that, every
  save read the file first and failed, so no password could ever be saved again (#537). The module also compiles for
  tests on any Unix (with `cocoon` as a dev-dependency), so these cells run on a Mac.
- ❗ **Set-aside needs a key this machine REALLY has.** The machine id is read at every operation (`machine_key`): a
  machine id that exists but can't be read right now (EIO, EACCES) fails the operation, ❌ never the fixed fallback key,
  which would fail to open this machine's own file and set it aside on the next save. The fallback keys only a machine
  with no id at all (absent or blank `/etc/machine-id`), where it is that machine's real key for good, so a foreign file
  there is still set aside.
- ❗ **A `cocoon` bump must keep old files opening.** `testdata/credentials-cocoon-0.5.enc` is a store file cocoon 0.5
  wrote (container format v1, test-only key); `a_store_file_from_cocoon_0_5_format_v1_still_opens` decrypts it on
  whatever cocoon is linked. ❌ Never regenerate it: add a fixture per new format version instead.
- ⚠️ **Known limitation: two OSes sharing one home folder** (a dual boot, each with its own machine id) can't share
  `credentials.enc`: each one's first save sets the other's file aside. A keyring (Secret Service) avoids it; per-id
  file names would trade it for a restored home starting empty without a notice.
- **`keyring-core` over `keyring = "3"`**: adopted during the keyring v4 ecosystem split, when the canonical `keyring`
  crate became a sample/example crate and the cross-platform API moved to `keyring-core` with each backend shipping
  separately. We picked the zbus-based backend (`zbus-secret-service-keyring-store` with `rt-tokio-crypto-rust`) since
  we already use zbus + tokio + RustCrypto, so no system libdbus is needed.

## Dev, E2E, and the file stores

- File stores follow `CMDR_DATA_DIR`, so dev and prod credentials stay apart. The dev file isn't encrypted: it's the
  developer's own machine and dev folder. A store on a system backend is kept apart by the instance suffix instead, so a
  stray dev launch can't mix into prod's items.
- **`fell_back_to_file`** drives a one-time toast about where credentials are kept (`is_file_backed`). True only for a
  store that fell back for lack of a keyring; one chosen on purpose answers false, so dev shows no toast.
- The Keychain listing (`keys`) reads attributes only, which raises no consent dialog.

## Windows (Credential Manager)

- **Crate**: `windows-native-keyring-store` 1.1 on `keyring-core` 1, the Windows backend from the keyring-rs maintainers
  (open-source-cooperative), so the Linux and Windows arms share one API (checked 2026-11-18: 4.5M downloads, last
  commit 2026-11-04, not archived; 1.1.0 released 2026-05-24; `cargo deny` clean). The store is built per operation
  (`Store::new()` is an `Arc` and a timestamp), never installed as `keyring-core`'s process-wide default, so it can't
  collide with anything else that sets one.
- **One generic credential per key**, target `<service>:<key>` through the crate's explicit `target` modifier
  (`Cmdr:license.key`, `Cmdr:smb://nas/share`), so Credential Manager lists them readably and `keys()` finds them with
  one anchored prefix pattern. The listing reads target names only, never a secret.
- **`CRED_PERSIST_LOCAL_MACHINE`**, not the crate's default `Enterprise`: a secret stays on this PC and never roams with
  a domain profile, like the macOS login Keychain item and the device-bound license.
- **Serialized process-wide** (`SERIAL`): the crate warns that Credential Manager doesn't reliably order operations on
  one target from different threads.
- **Errors**: `ERROR_NOT_FOUND` → `NotFound`, `ERROR_NO_SUCH_LOGON_SESSION` (no profile loaded, so no vault) →
  `AccessDenied`, the rest → `Other`. The crate's Win32 error type is private, so `ERROR_ACCESS_DENIED` can only be
  `Other`.
- **No probe, no fallback.** Credential Manager doesn't accept a write it then drops (the reason Linux probes), and
  every interactive session has a vault, so the arm always answers `CredentialManagerStore` and `is_file_backed()` stays
  false. A vault that's out of reach fails each operation; ❌ secrets never move into a file instead.
- ❗ **2,560 bytes a secret** (`CRED_MAX_CREDENTIAL_BLOB_SIZE`); past it `set` refuses whole with `Other`. Today's
  secrets (SMB `user\0password`, API keys, the license JSON) fit; a new, larger secret type would need splitting.
- **Plaintext left by earlier Windows dev builds**: before this arm, any Windows build fell back to `PlainFileStore`
  (`secrets.json` in the data dir). No Windows build ever shipped, so only developer machines can hold one. It's not
  imported: a dev build launched through `tauri-wrapper.ts` still uses it on purpose (`CMDR_SECRET_STORE=file`), and a
  release build ignores it, so a stale file sits unread until its data dir goes ("Delete all Cmdr data" removes the data
  dir). Re-enter those secrets once.
- ❗ **A logon without credentials has no vault.** Over key-based OpenSSH (and in other network or S4U logons) every
  call answers `ERROR_NO_SUCH_LOGON_SESSION`, so `AccessDenied` (verified on Windows 10 22H2 build 19045, the builder,
  2026-11-18). An interactive desktop session, a CI runner, and SYSTEM have one.
- **Tested on the builder** against the real Credential Manager under a `CmdrTest-<tag>-<pid>` service whose credentials
  each test deletes on drop (`credential_manager.rs` tests). Over SSH they fail for the reason above; run the test
  binary from a scheduled task as SYSTEM instead (all five passed that way, none left behind, 2026-11-18).

## `system_keychain_smb.rs` mechanics (macOS)

Reads `kSecClassInternetPassword` items keyed by `srvr`/`acct`/`smb` (which the generic-password store can't), via raw
`SecItemCopyMatching` through `security-framework-sys` + `core-foundation`. `server_query_candidates` tries the name
forms Finder might key by (mDNS service name first); `is_real_account` skips the "No user account" guest sentinel. The
consent dialog on `read_password` is drawn by SecurityAgent and its text isn't customizable.

**A declined request ends the search** (`SavedPassword::Declined`): the names are one server's, so going on to the next
brought the same question right back, first for its IP address and then for its Bonjour name (#2231). Canceled, denied,
and "macOS couldn't ask" count as declined, by status code (`classify_status`, the store's own classification). Nothing
found, an item that isn't text, and any other Keychain fault go on to the next name, since nobody said no. Both callers
treat a no like a miss and open the sign-in sheet. The loop takes its two reads as closures (`first_password`), so ❌ no
test reaches the real Keychain.
