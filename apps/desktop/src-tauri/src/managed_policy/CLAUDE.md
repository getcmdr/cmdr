# Managed policy (MDM)

What an organization's configuration profile or Group Policy restricts: telemetry, updates, AI, SMB encryption, and agent access.
macOS reads the FORCED layer of the `com.veszelovszki.cmdr` preferences domain; Windows reads
`SOFTWARE\Policies\Rymd\Cmdr` in HKLM then HKCU (machine wins); Linux reads "no restriction".

## Module map

- `mod.rs`: `ManagedPolicy` and its typed answers (`updates()`, `ai()`, `ai_destination()`, …). `cache.rs`: `current()`,
  `refresh()`, `for_egress()`, and `init()`. `effects.rs`: tells the app's effects (`../policy_effects.rs`, the ordered
  list of what a change stops). `platform/` (seam): each OS's source and refresh trigger
  (`macos/`: CFPreferences, activation and folder watch; `windows/`: the registry and its change watch;
  `registry_values.rs`: registry types as policy values and the hive merge, pure).
  `override_watch.rs`: the live re-read of the `CMDR_MANAGED_PREFS_FILE` plist (debug and E2E builds).
- `keys.rs`: key names and the one parse. `source.rs`: the source trait, the test-build plist file, the fake.
- `agent.rs`: the five agent keys' typed answers (`agents()`), `AgentGrantPlace`.
- `provisioning.rs`: `managed_license()`, the organization's `LicenseKey`, beside the policy.
- `ceiling.rs`, `hosts.rs`: `MaxUpdateVersion` and `AllowedCloudAIHosts`. `egress.rs`: `allows(Egress)`. `refusal.rs`:
  `ManagedAiRefusal`. `locked.rs`: `locked_settings`, `refuses_write`, and `overlay`. `view.rs`: `ManagedPolicyView`,
  the command, the event. Frontend half: `apps/desktop/src/lib/managed-policy/CLAUDE.md`.

## Must-knows

- **The canonical key catalog is `DETAILS.md`.** `/trust` and the sample profile mirror it, and `public_docs_test.rs`
  fails until a new key reaches both and `policies.json` (the definition the website and template read). ❌ In Rust,
  spell a key name only in `keys.rs`.
- **Policy only restricts.** No key turns anything on; a key forced to its permissive value is "not managed".
  `LicenseKey` gives something, so ❌ it never joins `ManagedPolicy`, `ALL_KEYS`, the view, or the security log.
- **`LicenseKey` is a credential.** ❌ Never log, serialize, or send it; `ManagedLicenseKey` can't be printed.
- **Only forced values count.** `CfPrefsSource` asks `CFPreferencesAppValueIsForced` before `CopyAppValue`, which
  merges the user's own `defaults write` too. ❌ Never read the domain any other way. On Windows only admins can write
  under `Policies`, so all of it counts.
- **A value we can't read restricts as much as that key can** (rule 4), with one `warn!` per change.
- **Never fail open.** `current()` reads synchronously on first use, so no caller sees an unloaded `Default` (= no
  restriction). ❌ Don't add a "loaded yet?" state.
- **Egress reads fresh.** A path about to send bytes calls `for_egress().await` (coalesced to one `cfprefsd` trip per
  second), never `current()`.
- **One decision per rule.** `allows(Egress)`, `ai_destination`, and `locked_settings` decide; callers ask, ❌ never
  re-derive a rule from the fields.
- **A change's order is a security promise**: security log, stops, windows, then the rest, on the thread that read it. The
  list lives in `../policy_effects.rs`; `effects_test.rs` holds it. ❌ Never call a feature from this module.
- **The overlay never writes.** `overlay()` changes an in-memory `settings.json` map; ❌ never persist its result.
- **`CMDR_MANAGED_PREFS_FILE` works only in debug, `playwright-e2e`, and test builds.** ❌ Never in a release build.

Key catalog, parse rules, precedence, refresh triggers, gate locations, and manual testing: `DETAILS.md`. Read it
before any non-trivial work here: editing, planning, reorganizing, or advising.
