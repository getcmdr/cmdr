# Managed policy: details

The canonical key catalog for Cmdr's MDM support. `/trust` and the sample profile mirror this file.

## The policy definition

- `policies.json` is the one machine-readable definition: every key's name and kind (`bool`, `string`, `stringList`)
  in `ALL_KEYS` order, the macOS preference domain, the Windows registry key, and the Group Policy template's copy
  (display names and explain texts). Three readers: the tests here, `/trust` (`apps/website/src/lib/trust-mdm.ts`
  builds its key list and every Windows key mention from it), and the template generator (`scripts/group-policy/`,
  `apps/desktop/packaging/group-policy/CLAUDE.md`). A new key fills in its kind, display name, and explain text here.
- The app itself reads `keys.rs`; tests hold the two together. `public_docs_test.rs`: the names equal `ALL_KEYS` in
  order, the domain equals `config::BUNDLE_ID`, the key equals `POLICY_KEY`, and the sample profile writes each key as
  its kind. `registry_values.rs`: what the template writes for each kind (a bool's `REG_DWORD` 1 and 0, a string's
  `REG_SZ`, a list's numbered subkey) is what `keys::parse` reads as that key's restriction, with no warning.
- `/trust`'s effect copy stays in `trust-mdm.ts` (`policyEffects`); the page refuses to build when it misses a key or
  names an extra one, and the Rust test checks the same.
- The website reads a file in the app crate, so `policies.json` is in the website lane's inputs (`websiteInputs`, CI's
  `website` filter) and in the website image (`.dockerignore`, `apps/website/Dockerfile`).

## The public mirror

- `apps/website/public/mdm/cmdr-managed-preferences.mobileconfig` (a whole unsigned profile, one payload of type
  `com.veszelovszki.cmdr`) and `apps/website/public/mdm/com.veszelovszki.cmdr.plist` (the bare key dictionary, for MDM
  "preference file" uploads), served at `getcmdr.com/mdm/` with their own types (`apps/website/nginx.conf`).
- `/trust#mdm` renders its key list from `managedPreferenceKeys` in `apps/website/src/lib/trust-mdm.ts`, built from
  `policies.json` (§ The policy definition).
- **Drift guard** (`public_docs_test.rs`): the two files' key sets and `/trust`'s effect copy equal `ALL_KEYS`, every
  example value parses without a warning, and the two files carry the same values. A new key fails it until the files and `/trust` list it. The Rust
  lanes and CI's `rust` filter list the three files as inputs, so editing only them isn't a cached pass.
- **`LicenseKey` is only shown, in a comment**: an admin may upload either file unchanged, and an example key would take
  the place of a person's real license. The guard holds both halves (named in each file, set in neither).
- Example values: the telemetry keys and background checks on, the rest at their permissive value (`false`,
  `MaxUpdateVersion` `"1"`, a short host list), so an admin who uploads the file unchanged gets "telemetry off" and
  nothing surprising.
- `apps/website/public/mdm/cmdr-full-disk-access.mobileconfig`: a PPPC profile (`com.apple.TCC.configuration-profile-policy`)
  granting Full Disk Access plus the five narrower file services the app's `Info.plist` asks for. It's not a managed
  preference and Cmdr never reads it; it lives here because it's the other MDM file admins download. **Guard**
  (`pppc_profile_test.rs`): every grant names `config::BUNDLE_ID` and a code requirement built from the Tauri config
  (`tauri.conf.json`'s bundle id plus the Team ID in `tauri.macos.conf.json`'s `signingIdentity`), `codeRequirement` in `trust-mdm.ts` equals it too, entries use
  `Allowed` (`Authorization` needs macOS 11; the floor is 10.15), and neither profile reuses the other's identifiers or
  UUIDs. Which TCC services it carries and why: the comment at the top of the file and `/trust#mdm-deploy`. Not yet
  tested on an MDM-enrolled Mac (only the requirement, against the shipped 0.50.0 with `codesign -v -R=`, 2026-10-07);
  that's the open "test it" item on #118. PPPC payloads are deprecated from macOS 27 but still apply, and the
  declarative replacement (`com.apple.configuration.app.settings` → `Privacy`) has no Full Disk Access key yet
  (verified against Apple's device-management docs, 2026-10-07).

## The preference domain

- Domain: `com.veszelovszki.cmdr` (`config::BUNDLE_ID`), passed explicitly, never `kCFPreferencesCurrentApplication`, so
  dev builds and tests read the same domain as release.
- Profiles write `/Library/Managed Preferences/com.veszelovszki.cmdr.plist` (device scope) or
  `/Library/Managed Preferences/<user>/com.veszelovszki.cmdr.plist` (user scope). `CFPreferencesCopyAppValue` merges
  both with the user's own layer; `CFPreferencesAppValueIsForced` tells the managed layer apart. `CfPrefsSource` asks
  `IsForced` first and only then copies the value.
- Each read pass starts with `CFPreferencesAppSynchronize`, or a profile installed while Cmdr runs stays invisible.
- Each OS's source and refresh trigger sit behind `platform/` (`system_source()`, `start_refresh_triggers()`).
- Linux: `NoManagedPrefs`, "no restriction". A future Linux source (for example `/etc/cmdr/policy.json`) slots in
  behind `ManagedPrefsSource` in `platform/linux.rs`.

## The Windows registry keys

- `HKLM\SOFTWARE\Policies\Rymd\Cmdr` (computer policy) and `HKCU\SOFTWARE\Policies\Rymd\Cmdr` (user policy), read
  through the 64-bit view. The path is `POLICY_KEY` in `platform/registry_values.rs`. Same key names as macOS,
  compared case-insensitively as the registry does. Per name, the machine's value wins over the user's (Group Policy's
  rule; Chrome and Edge read theirs the same way). Only administrators and Group Policy can write under either
  `Policies` key, so every value there counts as forced, the equivalent of macOS's `IsForced`.
- **Decision/Why: the vendor level is `Rymd`** (David, 2026-11-18). Group Policy's convention is
  `Policies\<vendor>\<product>` (`Policies\Google\Chrome`, `Policies\Mozilla\Firefox`), and the vendor is
  Rymdskottkärra AB, shortened to `Rymd`, which will ship a second product beside Cmdr. ❗ Settled for good: once admins
  deploy GPOs that name it, the path can't move. Nothing shipped on Windows before the decision, so there's one path
  and no fallback read of an older one.
- Types (`platform/registry_values.rs`, tested on every OS): `REG_DWORD` / `REG_QWORD` → integer (a bool key reads `0`
  as false, anything else true; `MaxUpdateVersion` reads it as a major); `REG_SZ` / `REG_EXPAND_SZ` → string, not
  expanded; `REG_MULTI_SZ`, or a subkey of string values named `1`, `2`, … (what an ADMX `<list>` element writes) →
  array, for the list keys, ordered numerically. Within one hive a plain value outranks a list subkey of the
  same name. Anything else (`REG_BINARY`, a bad length, broken UTF-16) → data, so that key restricts (rule 4).
- **Gotcha/Why: an empty list subkey reads as not set.** Disabling an ADMX list policy clears its values and can leave
  the subkey behind, empty; read as an empty list, "disabled" would have allowed no cloud AI host, the opposite of its
  meaning. An explicit empty `REG_MULTI_SZ` still allows no host, as on macOS.
- A hive we can't read at all is logged and read as empty, like a CFPreferences read that fails on macOS.
- The Group Policy template (ADMX and ADML for Group Policy and Intune) is generated from `policies.json`:
  `apps/desktop/packaging/group-policy/CLAUDE.md`. `/trust#windows` names the path from `windowsPolicyKey` in
  `apps/website/src/lib/trust-mdm.ts`, read from `policies.json`, which `public_docs_test.rs` pins to `POLICY_KEY`;
  that section stays hidden until a release ships Windows.

## Key catalog

Every key here only turns something off or narrows it (`LicenseKey`, the one that gives something: § The license key).
Absent or forced to its permissive value means "no restriction".

- **`DisableUsageStats`** (bool): no heartbeat, no events; spool and unreported uptime deleted. Locks
  `analytics.enabled` to off.
- **`DisableCrashAndErrorReports`** (bool): no crash report, no "Attach logs", no automatic or manual error report, no
  amend; a pending crash file is discarded at launch. "Save to disk" stays. Locks `updates.crashReports` and
  `updates.errorReports` to off. In-app feedback is NOT covered: it's text the person typed and sent on purpose (decided
  2026-10-05).
- **`DisableAutomaticUpdateChecks`** (bool): no background check; a manual check still works. Locks `updates.autoCheck`
  to off.
- **`DisableUpdates`** (bool): no check of any kind, no download, no install. Overrides the other two update keys. Locks
  `updates.autoCheck` to off.
- None of the three update keys reach a Microsoft Store install: the Store updates it, and Cmdr's updater never runs
  there (`updater/DETAILS.md` § Who may check). An admin holds a Store copy back with Windows' own Store policies.
- **`MaxUpdateVersion`** (string, or an integer read as a major): "never update past this version". `"0.52"` allows up
  to the last 0.52.x (core `< 0.53.0`), `"0.52.3"` up to and including 0.52.3, `"1"` anything below 2.0.0. Grammar: one
  to three dot-separated non-negative integers, optional leading `v`, surrounding whitespace trimmed. A `<real>` is
  refused (`0.5` and `0.50` are the same real). Unparseable or empty: behaves as `DisableUpdates`. Compared on the
  release core only, so `0.53.0-rc.1` doesn't pass `"0.52"`. ❗ The updater only knows the NEWEST release
  (`latest.json`), so once a release past the ceiling ships, a held Mac gets no more patches: it's "hold here until IT
  moves the ceiling", not a channel. Combines with `DisableAutomaticUpdateChecks`.
- **`DisableAI`** (bool): no AI at all, local model included: no LLM call, no model download, no `llama-server`, no Ask
  Cmdr, MCP `ai_search` refuses. The media index's on-device CLIP model is NOT covered: it's search indexing, not a
  generative feature (decided 2026-10-05). Locks `ai.provider` to `off` and `askCmdr.enabled` to off.
- **`DisableCloudAI`** (bool): the local model stays allowed; nothing goes to a cloud provider, loopback endpoints
  (Ollama, LM Studio) included, since `localhost` can be a tunnel to anywhere. `ai.provider` can't be `cloud`; a stored
  `cloud` reads as `off` (❌ never `local`: that would start a multi-GB download).
- **`AllowedCloudAIHosts`** (array of strings): cloud AI may only reach these hosts. Entries: a host
  (`api.openai.com`), `host:port`, a `*.` suffix pattern (`*.openai.azure.com`: any subdomain, not the apex), or a
  pasted URL (only its host and an explicit port count). Matching: IDNA to punycode, case-insensitive, one trailing dot
  ignored, compared as `url::Host` values (so `::1` matches `[::1]`); an entry with a port matches only that port, one
  without matches any. Malformed entries (`*`, `*.`, a pattern on an IP, a `*` elsewhere, an unparseable port, a path
  without a scheme) are dropped with a warning. An empty list, or a non-array value, allows no host, which equals
  `DisableCloudAI`. Recipe for "local Ollama only": leave `DisableCloudAI` off and list `localhost` and `127.0.0.1`.
- **`DisableSecurityLogOptOut`** (bool): the security event log (`../security_log/CLAUDE.md`) records whatever the
  person's switch says. It turns off an opt-out, so it still only restricts, but it's the one lock that pins a switch
  ON: `securityLog.enabled` to on. The log's own state follows it live (`security_log::on_policy_applied`), writing
  "recording turned on/off by the organization" when the policy starts or stops requiring it (decided 2026-10-16, #456).

- **`RequireSMBEncryption`** (bool): every SMB session Cmdr builds must be encrypted, and one that can't (no cipher, or
  a guest session) is refused. It takes a plaintext connection away, so it still only restricts; like the security log
  key it pins a switch ON: `network.requireSmbEncryption` to on. `cmdr_network::smb_encryption` ORs it with the person's
  setting live (`on_policy_applied` from `policy_effects`); a session already up keeps going until it's rebuilt
  (`crates/cmdr-smb/DETAILS.md` § "Requiring encryption"). The macOS kernel mount Finder uses isn't covered: macOS
  negotiates it (decided 2026-11-04, #932).

- **`DisableFolderVisits`** (bool): Cmdr doesn't count which folders are opened (`crates/cmdr-visits/CLAUDE.md`). Locks
  `folderVisits.enabled` to off. `visits_host::apply_switch` reads the policy with the person's switch, and
  `visits_host::on_policy_applied` (from `policy_effects`) turns counting off when the policy arrives: over when it
  returns, a save under way included, and before the windows hear. Lifting it, the settings applier pushes the person's
  own choice again. ❗ It deletes nothing: what was counted is the person's data, and only their own "Delete" in Settings
  takes it, which stays available under the policy (decided 2026-12-30, #2679).

- **`DisableAgentAccess`** (bool): no agent socket at all. `settings::agent_access::agents_enabled` and `agents_stored_on` answer
  `false` whatever the stored switch, the legacy carry-over, the build default, or `CMDR_MCP_ENABLED` say;
  `mcp::set_agent_socket(true)` refuses (`access_refusal`, checked before the bind and again after it, so a policy
  arriving mid-start ends with no socket); a policy change that turns it on stops the running socket
  (`mcp::stop_for_policy` from `policy_effects`); lifting it re-reads `settings.json` and brings the socket back if
  the person's switch is on (`mcp::restore_after_policy`). Locks `agents.enabled` to off, so the settings file and `set_setting`
  can't set it. The debug HTTP door isn't covered (debug and E2E builds only). The security log's MCP off event has no
  policy initiator; the `ManagedPolicyApplied` event names the key.
- **Not public yet**: the four grant keys below are parsed and have typed answers, but nothing reads them yet, so
  they stay out of `policies.json`, the Group Policy template, `/mdm`, and `/trust` (`keys::UNPUBLISHED_KEYS`; the drift
  guard demands the mirrors match). `DisableAgentGrants`, `DisableAgentGrantContents`, `AllowedAgentGrantPlaces` go
  public with G6a (the grant book clamps by them) and G6b (locked rows); `DisableAgentGrantDefaults` with G6b.
- **`DisableAgentGrants`** (bool, not read yet): no standing grants and no requests: every agent works under the un-granted rule;
  stored grants stay dormant. Read through `ManagedPolicy::agents().grants_off()` by the grant book (G6a).
- **`DisableAgentGrantContents`** (bool, not read yet): no grant reads contents; the dialog's contents row shows locked off
  (`agents().contents_off()`).
- **`AllowedAgentGrantPlaces`** (array of strings, not read yet): the dialog rows an organization allows, by token (`home`,
  `desktop`, `documents`, `downloads`, `media`, `cloud`, `externalDrives`, `networkShares`, `savedServers`, `devices`,
  `pickedFolders`; `AgentGrantPlace` in `agent.rs`). Trimmed, case-insensitive. Unknown entries are dropped with a
  warning; a non-array value, an empty list, and a list with no readable entry allow no row. Rows outside it show
  locked off and live grants are clamped at use (`agents().allowed_places()`, `place_allowed`, which is also false for
  every place under `DisableAgentGrants`). On Windows an empty list subkey reads as not set (as for
  `AllowedCloudAIHosts`).
- **`DisableAgentGrantDefaults`** (bool, not read yet): every row starts unticked for every agent (`agents().defaults_off()`).
- The five agent keys live in `agent.rs` (one field and one method each), so dropping one is deleting those, its parse
  line and `restricting` row in `keys.rs`, its `policies.json` entry, and its mirror rows. Key names are settled for
  good once a release ships them. The grant-side keys have no registry setting to lock; their readers (the grant book,
  the dialog) ask the typed answers.

Not keys (stay out until an admin asks; decided 2026-10-05): a Jamf JSON schema, and "force on"
keys such as a pre-configured corporate AI gateway.

Egress no key turns off: license validation, the S3 price list (`Egress::S3PriceList`, always allowed), the CLIP model
download, and the user-initiated feedback and beta signup.

## The license key

- **`LicenseKey`** (string): the organization's Cmdr license, the full key or a short code. ❗ The one key that PROVIDES
  instead of restricting (decided in #377, 7a: a read beside `ManagedPolicy`, so "policy only restricts" stays true). It
  comes from the same source in the same read pass (`Parsed::license`), and `managed_license()` answers it as a
  `ProvisionedLicense`. It isn't in `ALL_KEYS`; `published_keys()` adds it for the public mirrors.
- **Only a forced value counts**, by construction: `provisioning.rs` reads through `ManagedPrefsSource`, so a person's
  or a program's `defaults write` never supplies one, and on Windows only the `Policies` keys do.
- Whitespace anywhere in it goes (a key pasted from an email wraps). A blank or non-string value is
  `ProvisionedLicense::Unreadable`: still managed, and a license that doesn't work.
- **It never leaves**: `ManagedLicenseKey` prints as "redacted" and has no `Display`, `Serialize`, or `specta::Type`; the
  warning for an unreadable value names the key only, ❌ never the value (the other keys' warnings quote theirs); a
  change logs that it changed. It's in no view, event, lock, summary, or security log entry. The AI tools
  refuse every file under `Library/Managed Preferences`, and Windows' `Registry.pol`, which holds the policy values in
  the clear (`crates/cmdr-tools/src/sensitive/locations_tests.rs` pins it).
- **Accepted**: any program on the computer can read the value where the OS keeps it. MDM has no private channel for one,
  and `/trust` and the template tell admins.
- **A change** is its own (`Reread::license_changed`), since a new key moves no restriction. `PolicyApplied::LicenseKeyChanged`
  goes through `policy_effects.rs` after a policy change's own effects from the same read, so no stop waits for it.
  One noticed before `init` is dropped: licensing starts later in `setup()` and reads the key in force then.
- What a license does with it (whose wins, the exchange, retries, what a person sees): `../licensing/DETAILS.md` § The
  organization's license.

## Value parsing

- **Bools** accept `<true/>` / `<false/>`, an integer (`0` false, anything else true), and the strings `true`, `false`,
  `yes`, `no`, `1`, `0` in any case, trimmed. `defaults write … Key true` without `-bool` stores a string, hence the
  coercion. Anything else reads as `true` (restrictive) and warns.
- A forced value Core Foundation can't convert reads as `plist::Value::Data`, the wrong type for every key, so each key
  takes its restrictive reading.
- Unknown keys are ignored with one `debug!` (sources that can list their keys only), so a profile written for a newer
  Cmdr doesn't break an older one.
- Warnings go to the log only when they differ from the previous read: a bad profile warns once, not on every refresh.

## Precedence

- AI: `DisableAI` > `DisableCloudAI` > `AllowedCloudAIHosts`, folded into `ManagedPolicy::ai()` (`Allowed` /
  `LocalOnly` / `Off`) and `ai_destination()`. Only Cmdr's own `llama-server` (`AiDestination::LocalServer`) counts as
  on-device.
- Updates: `DisableUpdates` wins; `MaxUpdateVersion` and `DisableAutomaticUpdateChecks` combine, which is why
  `UpdatePolicy::Enabled` carries both.
- Per gate: allowed = policy allows AND the user's own setting allows.

## Data flow

- `ManagedPolicy` (fields as parsed) → typed answers → `ManagedPolicyView` (one payload for `get_managed_policy` and the
  `managed-policy-changed` event, carrying the lock list and what the Settings "what your organization manages" summary
  needs: update ceiling, AI mode, allowed hosts).
- `locked_settings()` maps policy to settings-registry ids: `Fixed { value }` or `DisallowedValues { values, fallback }`.
  `LockedValue` is a typed `bool | string` because `serde_json::Value` can't cross IPC. The fallback rides along so
  neither the frontend nor `overlay()` decides the safe value.
- `refuses_write(policy, id, value)` reads the same list for MCP `set_setting`, before its frontend round trip: a
  `Fixed` lock refuses every write, `DisallowedValues` only its values. The frontend's settings store applies the list
  the same way on reads and writes (`apps/desktop/src/lib/managed-policy/DETAILS.md`).
- `overlay()` applies the locks to a raw `settings.json` map in memory. A missing or non-object file becomes an object
  holding just the pinned values when anything is locked, since its readers fall back to defaults (`analytics.enabled`
  defaults to on).

## Refresh

- **Lazy first read**: `current()` initializes through a `OnceLock`, so no caller observes an unloaded policy. `init()`
  in `setup()` (before `crash_reporter::init`) forces that read at a known point; it's the one CF read on the main
  thread.
- **Activation**: `NSApplicationDidBecomeActiveNotification` on the DEFAULT center, read on a blocking thread.
- **Folder watch**: FSEvents on `/Library/Managed Preferences`, recursive, skipped when the folder doesn't exist (the
  first profile creates it; activation catches that one). Activation alone misses an MDM push while Cmdr stays
  frontmost through a long Ask Cmdr turn or a model download. Chromium watches the same path and also reloads
  periodically, calling it "undocumented and therefore fragile".
- **Windows registry watch** (`platform/windows/watch.rs`): `RegNotifyChangeKeyValue` on `SOFTWARE\Policies` in both
  hives, subtree included (the parent, since `Policies\Rymd\Cmdr` doesn't exist until the first policy creates it), on one
  thread that re-arms the one-shot notifications each round and re-reads 250 ms after a change so a GPO refresh's
  burst of writes is one read. If the watch stops, it logs, and egress reads and the next launch still apply a change.
- **Every egress**: `for_egress().await`, coalesced to one read per second, behind a lock so racing callers make one
  trip.
- A change is logged and goes through § What a change does, on the thread that read it. ❗ For an egress read
  that's its blocking thread, not the caller after its `await`: a request dropped while it waits (a
  stopped Ask Cmdr turn) would otherwise leave the new policy cached and its stops never run.

## What a change does

`managed_policy` names none of its listeners. `init` takes them as one function, `policy_effects::for_app`
(`../policy_effects.rs`), and `effects.rs` calls it for the policy found at launch (`PolicyApplied::Launch`, only when it
restricts something) and for every change (`PolicyApplied::Change`). `effects.rs` logs both first, and holds no lock
while an effect runs. A change then runs, in
this order, and every stop is over when it returns:

1. `security_log::on_policy_applied`: the entry, key names only, never values. The one effect a launch has.
2. `cmdr_network::smb_encryption::on_policy_applied`: re-decides whether new SMB sessions must encrypt.
3. `mcp::stop_for_policy`: closes the agent socket under `DisableAgentAccess`.
4. `visits_host::on_policy_applied`: stops counting opened folders under `DisableFolderVisits`. After the agent, since it
   waits for a write under way, which a slow disk can hold up.
5. `managed_policy::tell_windows`: the `managed-policy-changed` event.
6. `ai::managed::apply_policy_change`: cancels in-flight AI calls on any narrowing (the turns and the card through
   `ai_effects.rs`, which `lib.rs` connects before `init`), and stops `llama-server` plus a model
   download when `DisableAI` arrives (`ai/DETAILS.md` § Managed policy).
7. `themes::on_policy_applied`: re-reads the theme, on another thread.
8. `mcp::restore_after_policy`: brings the socket back once the policy lifts, on another thread.

A change noticed before `init` waits in `effects.rs`, and `init` runs it as `PolicyApplied::ChangeBeforeLaunch`, before
the launch entry: 1 to 7, so none skips a stop. 8 is left out, since `setup()` starts the socket itself, by the policy in
force then, once the panes and grants an agent's request reads are there. Waiting is safe because nothing a policy can
forbid runs that early: reports, volumes, the heartbeat, updates, the socket, and AI all start later in `setup()`
(`policy_effects.rs`'s test holds that order), and each asks `current()`, which answers the new policy from the moment
it's read.

`effects_test.rs` records the order where each effect lands (log lines, a security log subscriber, the event). The last
two hand their work to another thread, so in test builds they log the hand-off (`testing::HANDED_OFF`).

## Where the gates live

- **Api-server egress**: `server_request::send(Egress, request)` asks `allows` on a fresh read and refuses with
  `ServerRequestError::BlockedByPolicy` before anything leaves. Every api-server sender goes through it, the heartbeat
  included. Commands that build a bundle first ask the same decision through `server_request::check_policy`.
- **Usage stats**: `analytics::send_permission` and the heartbeat's config shape read `settings.json` through
  `overlay`, so a managed off is an ordinary opt-out and the heartbeat reports effective values plus a coarse
  `managedByOrganization` bool.
- **Ask Cmdr's switch**: `settings::load_ask_cmdr_switch` (the send gate and the wake readiness) reads through
  `overlay` too, as `AskCmdrSwitch::ManagedOff` when `DisableAI` pins a stored on. That's the policy's off, not the
  person's: the wake loop goes quiet but keeps its stored backlog, and a send names the organization.
- **Crash reports**: `check_pending_crash_report` discards the pending file unoffered under `DisableCrashAndErrorReports`.
- **Updates**: `ManagedPolicy::update_to(version)` is the one version decision (`UpdateRefusal::Disabled` /
  `AboveCeiling`). The updater asks `updates()` before a check (no request under `DisableUpdates`, none for a
  background trigger under `DisableAutomaticUpdateChecks`), then `update_to` for the offered release, again before the
  download and the install, and once more for the version the extracted archive names. `updater/DETAILS.md` § Managed
  policy.
- **AI**: `ai_destination` is the one decision, asked by `resolve_backend` (the typed reason, before consent) and by
  the LLM client before every request (the backstop, on a fresh read), plus each redirect hop.
  `any_cloud_refusal` is its host-independent half, for the consent predicate and cloud-only features.
  `ai/DETAILS.md` § Managed policy.
- **SMB encryption**: `cmdr_network::smb_encryption::effective` (setting OR policy) sets `cmdr_smb::SmbEncryption`, which
  every SMB `ClientConfig` reads when its session is built.
- **Themes**: `themes::` reads `theme.active` through `overlay` and re-reads on every change (`policy_effects` →
  `themes::on_policy_applied`). A lock on `appearance.appColor` or `theme.mode` wins over a theme's own `accent` or
  forcing `appearance` (`ActiveTheme`'s override marks; the page and Rust's native fill then follow the OS scheme). No
  key locks any of the three, and none is planned (decided): a key that forced a look would be the first "force on" key
  (see "Not keys" above). `../themes/DETAILS.md` § Policy.

## Accepted residuals

- **`DisableAutomaticUpdateChecks` trusts the frontend's trigger.** `check_for_update(trigger)` refuses an automatic
  trigger, but the trigger is a frontend argument, so a bypassed or buggy frontend that labels its poll `command` runs
  background checks under that key (rule 1). Decided 2026-10-05 to accept it rather than move the poll into Rust: the
  frontend is our own code (no third party drives that command; MCP has no update tool), a manual check is allowed under
  this key anyway, so the most a mislabeled poll does is ask more often, nothing above `MaxUpdateVersion` installs, and
  `DisableUpdates` still blocks every request in the backend whatever the trigger says. Moving the decision would mean a
  Rust-side scheduler that owns the startup check, the poll interval, and the onboarding hold, all of which live in
  `src/lib/updates/updater.svelte.ts` today. Revisit if a non-UI caller ever gets an update-check path.

## Testing

- **Live check for the agent keys** (verified 2026-12-20, dev app): `CMDR_MANAGED_PREFS_FILE=/path/p.plist pnpm dev`
  with `DisableAgentAccess` true. Settings › MCP server shows "Let agents use Cmdr" locked off with the managed note,
  and the socket doesn't listen; editing the file live applies it.
- Tests elsewhere put a policy in force with `testing::override_for_test(testing::forcing(&[KEY]))`: a guard that makes
  `current()` and `for_egress()` answer that policy on the test's own thread (a `#[tokio::test]` runs its tasks there),
  so parallel tests never see each other's policy.
- `public_docs_test.rs` is the drift guard (§ The public mirror, § The policy definition); `desktop-group-policy-fresh`
  holds the ADMX template to `policies.json`.
- Unit tests run over `FakeSource`. `platform/macos/mod.rs` has a scratch-domain CF test (`com.getcmdr.policytest.<tag>`)
  proving a value in the user's own layer isn't reported; `source.rs` a `PlistFileSource` round trip. On Windows,
  `platform/windows/` reads two scratch keys under `HKCU\Software\CmdrTest` as the machine and user hives through the
  real registry calls, and its watch test wakes on a nested write there; ❌ no test writes under `Policies`. `view.rs` tests
  `get_managed_policy` end to end through `CMDR_MANAGED_PREFS_FILE`.
- Dev and E2E: `CMDR_MANAGED_PREFS_FILE=/path/to/policy.plist pnpm dev` (debug and `playwright-e2e` builds only). The
  file is a plain plist dictionary of keys; every key in it counts as forced. `override_watch.rs` watches the file's
  folder and re-reads on any event naming the file (❌ never on an open: the re-read opens it), so an edit applies live; write it atomically (temp + rename) or a
  read can catch half a plist (it reads as no policy, with a warning, until the next event). A missing file is no
  policy, quietly: the macOS E2E lane points every shard at one that doesn't exist, and `managed-policy.spec.ts` writes
  and removes it.
- **A real MDM**: David's self-hosted Fleet test rig (the "fleet" NAS service in his private infra repo) pushes the published
  `cmdr-managed-preferences.mobileconfig` and `cmdr-full-disk-access.mobileconfig` to an enrolled Mac (the M1). An agent
  drives a run end to end from there, and checks the result without root: the profile lands in
  `/Library/Managed Preferences/com.veszelovszki.cmdr.plist`, Cmdr's log prints `Managed policy at launch:
  ManagedPolicy { … }`, and for Full Disk Access, `/Library/Application Support/com.apple.TCC/MDMOverrides.plist` names
  the bundle and the `fda_probe` log line flips to `→ FDA granted` after a restart (TCC honors the grant about a minute
  after the profile file appears). Verified on 2026-10-14: Cmdr 0.52.0 installed from its `.pkg`, macOS 27.0.1, both
  profiles applied and read back exactly as published.
- **Quicker, without an MDM** (needs `sudo`):
  `sudo defaults write "/Library/Managed Preferences/com.veszelovszki.cmdr" DisableUsageStats -bool true`, then
  re-activate Cmdr (or rely on the folder watch). If `IsForced` doesn't see it, make the file `root:wheel` `0644` like a
  profile-written one, then `sudo killall cfprefsd`. Undo with
  `sudo defaults delete "/Library/Managed Preferences/com.veszelovszki.cmdr"`. Not run yet; the MDM run above covers
  the same read path. On an MDM-enrolled Mac, `mdmclient` may rewrite that folder.
- Opening a `.mobileconfig` by hand installs managed preferences (System Settings › General › Device Management), but
  never a privacy (PPPC) profile: macOS applies those only from an MDM the Mac is enrolled in.
