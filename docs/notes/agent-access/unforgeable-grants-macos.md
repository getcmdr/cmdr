# Grants nobody can forge (macOS)

Spike for question 2 of #1990: can a grant record be stored so that another process running as the same user can't forge
one? Proposed: sign each record with a Keychain key that only Cmdr's code signature can read.

Verified on macOS 27.2.1 (build 26B131), Apple silicon (arm64), unsandboxed uid 501, with throwaway Rust probes built
with rustc 1.100.1, 2026-12-19. Probe source and raw logs: the "spike-throwaway" commit on branch
worktree-agent-a0e917505ae553b1d (folder tools/spike-1990-macos).

## The answer

- **Legacy keychain with an ACL: no.** Other code can't READ Cmdr's key, but it can make Cmdr read a key the attacker
  chose, silently, three ways (all shown below). A record signed with that key is one Cmdr accepts.
- **Data protection keychain with an access group: yes, as far as this Mac could test, and it needs a provisioning
  profile.** Without one, every route to it ends in `-34018` ("A required entitlement is not present") or a SIGKILL from
  AMFI. A binary that isn't ours claiming our access group is killed at launch, which is the half that matters for
  forgery. The half that needs the profile (Cmdr's own read and write) is untested; the portal steps are below.
- **Either way, sign against rollback too.** A signed grants file can be replayed: copy it while a grant is live,
  restore it after the person revokes. The keychain item has to hold a generation counter (or the hash of the current
  grants file), bumped on every change.

## What was tried

`kc` is one Rust binary that adds, reads, updates, and deletes a generic password, with interaction off
(`kSecUseAuthenticationUIFail` plus `SecKeychainSetUserInteractionAllowed(false)`), optionally in the data protection
keychain with an access group, optionally in a throwaway file keychain. Signed three ways:

- **`kc-cmdr`**: Developer ID "Rymdskottkarra AB" (Team `83H6YAQMNP`), hardened runtime, identifier
  `com.veszelovszki.cmdr.spike-kc`. Stands in for Cmdr.
- **`kc-evil`**: self-signed "Cmdr Dev", hardened runtime, the SAME identifier.
- **`kc-adhoc`**: ad-hoc, linker-signed.

Test items were named `cmdr-spike-1990-*` in the login keychain, and all were deleted afterwards. The user keychain
search list was changed for one test and restored (checked with `security list-keychains -d user`).

## Legacy keychain (file-based, ACL)

What Cmdr's `SecItemAdd` with no explicit access produces in the login keychain (`security dump-keychain -a`):

- `decrypt derive export_clear export_wrapped mac sign`: only `kc-cmdr`, pinned by its designated requirement
  (`identifier … and anchor apple generic and … leaf[subject.OU] = "83H6YAQMNP"`). A rebuilt, re-signed `kc-cmdr` kept
  reading the item, so updates of Cmdr keep access.
- `encrypt`: `applications: <null>`, meaning any application.
- `partition_id`: `teamid:83H6YAQMNP`.
- `change_acl`: nobody without the keychain password.

Results:

1. **Reading is blocked.** `kc-evil` and `kc-adhoc` reading Cmdr's item: `-25293` ("The user name or passphrase you
   entered is not correct."). With interaction allowed, the same read raised a SecurityAgent dialog asking for the login
   keychain password (`kSecUseAuthenticationUIFail` alone did NOT stop it; the probe hung until stopped). So other code
   gets the key only if the person types their password into a prompt that names the other program.
2. **Overwriting works, and locks Cmdr out.** `kc-evil update` (new value `attacker-key`): `ok`. The item's
   `partition_id` became `cdhash:73c534…` (the writer's), and `kc-cmdr` then got `-25293`. Fail closed: Cmdr can't read,
   and `kc-cmdr delete` still worked, so it recovers by recreating the key, losing every grant. Other code can't delete
   the item (`-25244`, "Invalid attempt to change the owner of this item").
3. **Planting in the login keychain fails.** `kc-evil` adds a new item whose ACL trusts `kc-cmdr`: `ok`, but its
   partition is the writer's, and `kc-cmdr` reads it as `-25293`. Fail closed.
4. **Forged: an attacker's keychain earlier in the search list.** `kc-evil` creates its own file keychain (it knows that
   password), adds an item with the same service name trusting `kc-cmdr`, sets its partition list to `teamid:83H6YAQMNP`
   with `security set-generic-password-partition-list -k <its password>`, and prepends the file to the user search list
   with `security list-keychains -d user -s`. No prompt anywhere. `kc-cmdr`'s ordinary lookup then returned
   `value="attacker-key"` while its real item still sat in the login keychain.
5. **Forged: swap the keychain file Cmdr pins.** Pinning the lookup to one file (`kSecMatchSearchList`) stops 4, so the
   probe pinned a throwaway keychain, then `kc-evil` moved that file aside, created its own keychain at the same path,
   and planted as in 4. `kc-cmdr` read `value="attacker-key"`. The login keychain file is
   `-rw-r--r-- <user> staff ~/Library/Keychains/login.keychain-db`, so the same move works on it (not run on the real
   login keychain: it would take every saved password with it, which is also why a person would notice soon after).
6. **Forged in a keychain without a partition list.** In a keychain made with `security create-keychain`, the item had
   no `partition_id` or `integrity` entry, and `kc-evil update` left the ACL alone: `kc-cmdr` then read `attacker-key`
   directly.

Verdict: the ACL keeps the key secret but doesn't keep it Cmdr's. A same-user process makes Cmdr sign with, and accept
records signed with, a key it knows.

## Data protection keychain (access groups)

1. **No entitlement**: `kc-cmdr` with `kSecUseDataProtectionKeychain`: `-34018`, with and without `kSecAttrAccessGroup`.
2. **`com.apple.security.application-groups` = `83H6YAQMNP.com.veszelovszki.cmdr.spike`** (needs no profile for a
   Team-prefixed group), bare binary and inside an app bundle: still `-34018`. An app group alone doesn't open the data
   protection keychain.
3. **`keychain-access-groups`** or **`com.apple.application-identifier`** on the Developer ID binary: killed at launch,
   exit 137. `amfid` logged
   `Restricted entitlements not validated, bailing out. Error: … Code=-413 "No matching profile found"`.
4. **Forgery attempt**: the same `keychain-access-groups` claim on `kc-evil` (self-signed) and an ad-hoc build: both
   killed at launch, exit 137. Without an Apple-issued profile for Team `83H6YAQMNP`, no binary can carry our group, so
   it can't read, write, or delete the item.
5. **The database file**: `~/Library/Keychains/<UUID>/keychain-2.db` is `-rw-------` and owned by the user, and
   same-user code can open it read-only with `sqlite3` (448 rows in `genp`; the `agrp` column is plain text). Secret
   data is encrypted per item (Apple Platform Security guide, "Keychain data protection"), so the realistic attack on
   the file is deleting it, which is a denial of service on every app at once and fails closed for Cmdr. Editing rows
   (for example rewriting an item's `agrp`) wasn't tried: it would mean writing to the person's live keychain database.
   Apple's design authenticates item attributes inside the encrypted blob; treat that as the one assumption this route
   rests on.

Real-world shape: Claude Desktop ships exactly this. Its `embedded.provisionprofile` is a "Developer ID" profile
(`Name = "Claude - Developer ID - 20260410"`, `ProvisionsAllDevices = true`, valid until 2044) granting
`keychain-access-groups = ["Q6L2SF6YDW.*"]`, and its entitlements name five groups.

## What David would do in the Apple Developer portal

For the access-group route. Steps 1–4 are clicks at developer.apple.com, about 15 minutes; 5–7 are agent work.

1. **Identifiers**: Certificates, Identifiers & Profiles → Identifiers → "+" → App IDs → App. Description "Cmdr", Bundle
   ID "Explicit" `com.veszelovszki.cmdr` (Tauri's `identifier` today). No capability needs ticking:
   `keychain-access-groups` with the Team prefix comes with every profile.
2. **Profiles**: Profiles → "+" → under Distribution, "Developer ID" → App ID `com.veszelovszki.cmdr` → the existing
   "Developer ID Application: Rymdskottkarra AB" certificate → name it, for example "Cmdr Developer ID" → Generate →
   Download. It's a `.provisionprofile` file; send it to the agent (it's not secret, it ships inside the app).
3. **For dev builds (optional)**: dev builds are signed "Cmdr Dev" (self-signed), which can never carry a restricted
   entitlement. Either dev builds keep a weaker, dev-only key store (simplest), or David creates an "Apple Development"
   certificate (Certificates → "+" → Apple Development, from a CSR made with Keychain Access) plus a "macOS App
   Development" profile with this Mac registered under Devices (its Provisioning UDID from System Information →
   Hardware). Recommendation: the dev-only store; a grant in a dev build has no Full Disk Access to protect.
4. **The `cmdr` CLI binary gets no profile and no entitlement**: only the app process ever touches the key. That way
   anything that can drive `cmdr` still can't read it.
5. **Agent**: embed the profile as `Cmdr.app/Contents/embedded.provisionprofile` (Tauri: `bundle.macOS.files` or the
   provisioning-profile setting, whichever the pinned Tauri version supports).
6. **Agent**: add to `Entitlements.plist` `com.apple.application-identifier` = `83H6YAQMNP.com.veszelovszki.cmdr`,
   `com.apple.developer.team-identifier` = `83H6YAQMNP`, and `keychain-access-groups` =
   `[83H6YAQMNP.com.veszelovszki.cmdr.grants]`. These are not hardened-runtime holes like the ones that file's comment
   warns about; update that comment to say so.
7. **Agent**: re-run this spike's `kc-cmdr` probe inside a bundle with the profile, plus the `kc-evil` probes, to close
   the untested half (Cmdr's own add, read, update, delete in the group), and confirm notarization accepts it.

Caveat to put to David: if the profile expires or is revoked, AMFI refuses to launch Cmdr at all (the profile seen in
Claude lasts 18 years, so this is a once-in-a-career renewal, but it's a hard dependency on the Apple Developer
account).

## What a grant can honestly promise

- **With the access group**: "Another program running as you can't create or widen a grant." That holds as long as
  Cmdr's own process isn't fooled into signing one, which is why only a person at the window makes one
  (`docs/specs/agent-access-plan.md` § Grants), plus the generation counter against replaying a revoked grant.
- **With the legacy ACL only**: "Grants resist casual tampering." Honest, but weak: a same-user program can make Cmdr
  trust a key it knows, and Cmdr can't tell. If the profile is a no, this is the fallback, and it's no stronger than a
  file in Cmdr's data folder with an HMAC key next to it; it only adds a step for the attacker. In that case the grant
  dialog shouldn't claim more than question 1 already allows (`docs/notes/agent-access/socket-peer-identity-macos.md`):
  a grant is a record of the person's intent, guarded against mistakes, never a boundary against malware running as
  them.

## Gotchas for whoever builds it

- `kSecUseAuthenticationUIFail` does not stop the legacy keychain's ACL prompt; `SecKeychainSetUserInteractionAllowed`
  does. A background core that touches a legacy item with interaction on can hang on an invisible prompt.
- A foreign write to a legacy item re-partitions it to the writer. Cmdr then reads `-25293` forever, so the code must
  treat that as "key lost", start over, and say so in the window.
- A self-signed identity's partition is `cdhash:…`, so with the legacy route every dev rebuild loses its own key.
