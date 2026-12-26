# cmdr-secrets

Passwords, API keys, and the license key, in each OS's own secret store. No `tauri` and no app: the app holds the one
store (`apps/desktop/src-tauri/src/secrets.rs`: `store()`, `is_file_backed()`). A store takes opaque bytes; the callers
own their format: `crates/cmdr-network/src/keychain.rs`, `ai/api_keys.rs`, `ai/custom_headers/`,
`licensing/key_storage.rs`, and the agent grants' key. `data_wipe/` lists (`keys`) and deletes them all.

## Module map (`src/`)

- `lib.rs`: the `SecretStore` trait and `open`, which picks the backend once.
- `platform/` (seam): the system stores. `macos/keychain.rs`, `linux/keyring.rs` (Secret Service),
  `windows/credential_manager.rs`, and the instance-suffixed `service_name.rs`.
- `encrypted_file.rs`: the fallback for a Linux without a Secret Service, keyed by `/etc/machine-id`. A file this
  machine can't open is set aside on the next save.
- `plain_file.rs`: a plain JSON file, for dev, E2E, and app tests.
- `system_keychain_smb.rs` (macOS): SMB passwords Finder saved, for a share the person already signed in to.

## Must-knows

- **❌ No OS falls back to `PlainFileStore`.** `CMDR_SECRET_STORE=file` or `CMDR_E2E_MODE=1` picks it on purpose, in
  debug and `playwright-e2e` builds alone; a release build warns and ignores both. Otherwise: macOS the Keychain; Linux
  the keyring when a write-read-delete probe passes, else `EncryptedFileStore`; Windows Credential Manager, no fallback.
- **Item names, service names, and file formats are what people already saved under.** ❌ Never change one: prod is
  `Cmdr`, any other `CMDR_INSTANCE_ID` gets `Cmdr-<instance>` (Linux always `Cmdr`).
- **❌ Never log a secret**, and a key only as `LogPrivate::host`. Each log line names its `cmdr_lib::secrets…` target:
  filters and past reports know it.
- **❌ Never call `system_keychain_smb::read_password` unless the person asked**: it raises a macOS consent dialog, one
  per share at startup. Clippy refuses a call that doesn't name the click (root `clippy.toml`). `account_for_any` reads
  attributes only, no dialog.
- **❌ No test here calls `open` or reads a Keychain.** Only the Windows cells use a real store, under a service of
  their own that they delete. An app test opens with `crate::test_support::isolate_secrets()`; its `TestStore` panics
  without it, and is picked by the app's `cfg(test)`, ❌ never by a cargo feature (`docs/testing.md` § "Secret-store
  isolation (Rust)").
- **`keys` is a required trait method, ❌ never a default**: a backend that answered empty would leave every password
  behind a wipe.
- **Linux's `keyring-core` needs a process-wide default store**: `ensure_default_store()` first in every method, and
  `set_secret`/`get_secret` (bytes), since the `_password` pair forces UTF-8.
- **Windows caps a secret at 2,560 bytes**; past it `set` answers `Other`.
- **The public surface is capped** (`index-crate-isolation`): argue a new name in `DETAILS.md` first.

Why, the Linux and Windows notes, and who asks for each public name: `DETAILS.md`. Read it before any non-trivial work
here.
