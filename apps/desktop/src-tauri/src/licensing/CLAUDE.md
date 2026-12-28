# Licensing subsystem (backend)

Signed license keys, verified offline against compiled-in public keys. The server is asked every seven days, only for a
signed verdict. Frontend counterpart: `src/lib/licensing/CLAUDE.md`.

## Module map

- **`verification.rs`**: the trust check for keys and signed `/validate` answers, the key lists (`PRODUCTION_KEYS`,
  `DEV_KEYS`), `LicenseActivationError`. Pure; ❌ never import a sibling into it (`DETAILS.md` § Module layering).
- **`license_key.rs`**: the user's key: `verify_license_async`, `store_license`, `own_license_info` and its cache.
- **`managed_key.rs`**, **`managed_slot.rs`**, **`managed_activation.rs`**: the organization's `LicenseKey`: what it is now,
  what `license.json` remembers of it, and the loop that activates it.
- **`offline_policy.rs`**: `resolve_license_state`, the pure decision of what a license is worth without the server.
- **`app_status.rs`**: `AppStatus`, `commit_license`, server re-validation, the cached verdict, the clock guard,
  reminder timer, `CMDR_MOCK_LICENSE`, and `refresh_window_title`. ❗ Every cached-status write calls it, which also
  tells the listeners (`status_listeners.rs`).
- **`validation_client.rs`**: `POST /validate` (with a nonce) and `POST /activate`; debug → `localhost:8787`, release →
  `api.getcmdr.com`, E2E → no request. Returns `ValidationOutcome`.
- **`device_id.rs`**: the hashed machine id for fair-use tracking; each OS's read is in `device_id/platform/`.
- **`key_storage.rs`**: the key in the secret store (Keychain), the `license.json` marker, the migration out of the
  plaintext file, and the marker restore after a recovery.

## Must-knows

- **The organization's license wins while its key is there, working or not; the person's own waits untouched.** Ask
  `app_status`, ❌ never `own_license_info`, for what's in force. ❌ Never write the managed one into the person's store
  keys or secret entry, or remember anything of it without its `KeyBinding`.
- **The managed key reaches no log line or window.** ❌ Never log an activation error's detail for it: a garbled answer
  quotes the key. `DETAILS.md` § The organization's license.
- **Unreachability alone never downgrades a valid signed license.** Only a verified `invalid`/`expired` ends a
  perpetual one. Rules per type: `DETAILS.md` § Offline policy. ❌ Never reintroduce an age limit on a perpetual license.
- **Only a signed answer counts.** The server signs `/validate` with a license key over our nonce and transaction id
  (prefixes match `api-server/src/licensing/license.ts`). Anything unsigned, forged, replayed, or mismatched is
  `ValidationOutcome::Unverified` and keeps the cache, like an unreachable server.
- **The key lists and `LICENSE_SERVER_URL` share the `debug_assertions` gate**: each build trusts only its own server's
  signers. ❌ No test key in `PRODUCTION_KEYS`, no production private key in `.dev.vars`. `DETAILS.md` § Signing keys.
- **What names no key verifies against `k1` only.** ❌ Never try the other keys for it.
- **Open `license.json` through `key_storage::license_store`, ❌ never `app.store("license.json")`**: a bare name
  ignores `CMDR_DATA_DIR` and rewrites the real install's file (#1484).
- **Verify (nothing stored) → validate → `commit_license`** keeps invalid keys off disk. It skips
  `last_validation_timestamp` on purpose, so `needs_validation()` stays true.
- **`validate_license_async` returns `Result`**: `Err` means "couldn't get a trustworthy answer", `Ok(Personal)` means
  "the server rejected it". Periodic runs are single-flight with a 60 s failure cooldown.
- **The key lives in the secret store, ❌ never `license.json`** (its payload carries the buyer's email). The file holds
  only non-secret state plus a marker, so a Personal install never touches the Keychain. `DETAILS.md` § Key storage.
- **Time-limited licenses use `effective_now`** (the later of the clock and `license_clock_high_water`), so winding the
  clock back can't stretch one. Perpetual licenses never read the clock.
- **`CMDR_MOCK_LICENSE` bypasses everything** (debug and `playwright-e2e` builds only); values: `get_mock_status`.
- **`should_show_commercial_reminder` starts its 30-day timer on first call** rather than showing on day one.
- Short codes `CMDR-XXXX-XXXX-XXXX` are exchanged by `/activate` for the full key; the license email carries both, and
  the full key activates offline.

Activation flow, signing keys, offline policy, decisions, and gotchas: `DETAILS.md`.
