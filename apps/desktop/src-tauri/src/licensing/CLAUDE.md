# Licensing subsystem (backend)

Signed license keys, verified offline against a compiled-in list of public keys. The server is asked every seven days,
but only to learn a signed verdict (revoked, expired, renewed). Frontend counterpart: `src/lib/licensing/CLAUDE.md`.

## Module map

- **`verification.rs`**: the trust check for keys and signed `/validate` answers, the key lists (`PRODUCTION_KEYS`,
  `DEV_KEYS`), `LicenseActivationError`. Pure; ❌ never import a sibling into it (layering: `DETAILS.md` § Module
  layering).
- **`license_key.rs`**: the user's key: `verify_license_async`, `store_license`, `get_license_info` and its cache.
- **`offline_policy.rs`**: `resolve_license_state`, the pure decision of what a license is worth without the server.
- **`app_status.rs`**: `AppStatus`, `commit_license`, server re-validation, the cached verdict, the clock guard,
  reminder timer, `CMDR_MOCK_LICENSE`, and `refresh_window_title`. ❗ Every cached-status write calls it; keep it that
  way, since it also tells the listeners (`status_listeners.rs`: the menu bar item).
- **`validation_client.rs`**: `POST /validate` (with a nonce) and `POST /activate`; debug → `localhost:8787`, release →
  `api.getcmdr.com`, E2E → no request. Returns `ValidationOutcome`.
- **`device_id.rs`**: hashed `IOPlatformUUID` (macOS), `/etc/machine-id` (Linux), or `MachineGuid` (Windows) for
  fair-use tracking; each OS's read is in `device_id/platform/`.
- **`key_storage.rs`**: the key in the secret store (Keychain), the `license.json` marker, the launch-time
  migration out of the plaintext file, and the one-probe marker restore after a `license.json` recovery.

## Must-knows

- **Unreachability alone never downgrades a valid signed license.** Perpetual: valid forever, changed only by a verified
  `invalid`/`expired`. Dated key: its signed `expiresAt`. Renewing subscription: last reported period end + 30 days.
  Rules and every hostile case: `DETAILS.md` § Offline policy. ❌ Never reintroduce an age limit on a perpetual license.
- **Only a signed answer counts.** The server signs `/validate` with a license key over our nonce and transaction id
  (prefixes match `api-server/src/licensing/license.ts`). Anything unsigned, forged, replayed, or mismatched is
  `ValidationOutcome::Unverified` and keeps the cache, exactly like `NetworkError` and `UpstreamError`.
- **The key lists and `LICENSE_SERVER_URL` share the `debug_assertions` gate**: each build trusts only its own server's
  signers. ❌ No test key in `PRODUCTION_KEYS`, no production private key in `.dev.vars`. `DETAILS.md` § Signing keys.
- **What names no key verifies against `k1` only**: two-part licenses (every one sold so far) and answers without a
  `kid`. ❌ Never try the other keys for those, and never reuse a `kid`.
- **Open `license.json` through `key_storage::license_store`, ❌ never `app.store("license.json")`**: a bare name
  ignores `CMDR_DATA_DIR` and rewrites the real install's file (#1484).
- **Verify/commit split keeps invalid keys off disk.** Verify (nothing stored) → validate → `commit_license`.
  `commit_license` deliberately skips `last_validation_timestamp`, so `needs_validation()` stays true.
- **`validate_license_async` returns `Result`**: `Err` means "couldn't get a trustworthy answer", `Ok(Personal)` means
  "the server rejected it". Single-flight with a 60 s failure cooldown for periodic runs; explicit activation always
  goes through.
- **The key lives in the secret store, ❌ never `license.json`** (its payload carries the buyer's email). The file holds
  only non-secret state plus a marker, so a Personal install never touches the Keychain. The launch migration drops
  the file's plaintext key only after a verified read-back; on any failure the file stays as it was and the license
  keeps working from it. `DETAILS.md` § Key storage.
- **Time-limited licenses use `effective_now`** (the later of the clock and `license_clock_high_water`), so winding the
  clock back can't stretch one. Perpetual licenses never read the clock.
- **`CMDR_MOCK_LICENSE` bypasses everything** (debug and `playwright-e2e` builds only): `personal`, `personal_reminder`,
  `commercial`, `perpetual`, `expired`, `expired_no_modal`.
- **`should_show_commercial_reminder` starts its 30-day timer on first call** rather than showing on day one.

## Types

- `AppStatus`: `Personal`, `Commercial { license_type, organization_name, expires_at }`, `Expired`.
- `LicenseType`: `CommercialSubscription`, `CommercialPerpetual`.
- Short codes `CMDR-XXXX-XXXX-XXXX` are exchanged by `/activate` for the full key; the license email carries both, and
  the full key activates offline.

Activation flow, signing keys, offline policy, decisions, and gotchas: `DETAILS.md`.
