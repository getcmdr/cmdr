# Security

The whole-app threat model (assets, actors, trust boundaries, ranked residual risks) is `docs/threat-model.md`; this
file holds the per-area mechanisms it points to. Update both when a change moves a trust boundary.

The public vulnerability disclosure policy is `SECURITY.md` at the repo root;
`apps/website/public/.well-known/security.txt` points its `Policy:` there. The reviewer-facing summary is the website's
`/trust` page, whose list content lives in `apps/website/src/lib/trust.ts`. Keep all three consistent when something
here changes. The development-process answer (the "do you have an SDL" questionnaire item: review, tests, dependency
policy, release, update cadence) is `/trust/development`, with its measured numbers and their re-measure commands in
`apps/website/src/lib/trust-development.ts`; update it when a check lane, `deny.toml`, `renovate.json`, or the release
workflow changes what it claims.

## Maintaining the threat model

`docs/threat-model.md` is written for security reviewers, so the instructions for changing it live here.

- **Changing code at a boundary there?** Read that boundary's section first. If your change adds an entry point, widens
  what crosses the boundary, or removes a mitigation listed there, update the section in the same commit.
- **Adding a new boundary** (a new network backend, IPC surface, outbound host, or parser of untrusted bytes): add a
  section with the same four parts (entry points, threats, mitigations, residual risk), and re-rank the list at the end.
- **Closing a residual risk?** Move it to mitigations, and update `/trust` (`trust.ts`'s `knownLimitations`) if it's
  listed there.
- **Single-source**: each mechanism lives in exactly one doc (usually the `DETAILS.md` beside the code); the threat
  model points there and never restates it.
- ❗ **The repo is public: no exploit detail there.** Each boundary names where its gaps go, whether or not one is open
  right now. A newly found gap goes to the private tracker (`getcmdr/cmdr-reports`) first, labeled `security-gap`, which
  is what the release check lists.
- **Re-verify by reading the code paths it names**, not the docs alone, and update its "Checked against the code" line.

## Entitlements: three that name Cmdr, none that open a hole

A release's app carries exactly three entitlements, from `apps/desktop/src-tauri/Entitlements.release.plist`:
`com.apple.application-identifier` (`83H6YAQMNP.com.veszelovszki.cmdr`), `com.apple.developer.team-identifier`
(`83H6YAQMNP`), and `keychain-access-groups` (`[83H6YAQMNP.com.veszelovszki.cmdr.grants]`). Release builds keep the
hardened runtime (`codesign` reports `flags=0x10000(runtime)`) and give it no holes.

- **None of the three is a hardened-runtime hole.** They say who the code is and which keychain items it may reach;
  nothing about what may load into the process, attach to it, or run in it changes. They exist so the agent grant store
  can live in a keychain group no other code can read, write, or delete (`docs/specs/agent-grants-plan.md` § 7).
- **They need the "Cmdr Developer ID" provisioning profile**, embedded as `Contents/embedded.provisionprofile` from
  `apps/desktop/src-tauri/macos/embedded.provisionprofile`. AMFI kills at launch (exit 137) any binary that claims them
  without a profile from our team listing them, which is what keeps every other program out of the group
  (`docs/notes/agent-access/unforgeable-grants-macos.md` § Closing the untested half). Renewal duty:
  `docs/guides/releasing.md` § The provisioning profile.
- **Two overlays apply them, and only with the Developer ID identity**: the release pipeline's
  (`.github/workflows/release-pipeline.yml`, "Write the bundle overlay") and a local `pnpm build` on a Mac holding that
  identity (`apps/desktop/scripts/DETAILS.md` § A local release build signs like a release when it can). Every other
  macOS build (dev, E2E, a local build without the identity) signs with `apps/desktop/src-tauri/Entitlements.plist`, a
  deliberately empty dict, because a bundle claiming the three without the profile dies at launch. ❌ Never move them
  into that file.
- **`Contents/Helpers/cmdr` carries none**: anything that can drive `cmdr` must never reach the grant store. **No other
  nested code** (a framework, a sidecar, the Finder extension) holds a restricted key either: only the app has a
  profile.
- **The pipeline fails a release** whose app holds anything but the three, whose helper holds any, whose other nested
  executables hold a restricted key (the keychain group, the app identifier, any `com.apple.developer.*`), or whose
  profile isn't the committed one, doesn't list the signing certificate, or expires within 180 days
  (`scripts/macos-entitlements/CLAUDE.md`).
- **The designated requirement doesn't change**, so Full Disk Access and the legacy keychain's saved passwords, both
  pinned to it, carry over to a build with the keys (`codesign -d -r-`, verified on macOS 27.2.1, 2026-12-20).
- **The grant store needs the data protection keychain**, which macOS added in 10.15: `kSecUseDataProtectionKeychain` is
  `API_AVAILABLE(macos(10.15))` in the SDK's `Security/SecItem.h` (read in the macOS 27.2 SDK, 2026-12-20). That's
  Cmdr's floor too (`minimumSystemVersion` 10.15 in `tauri.macos.conf.json`), so every Mac that runs Cmdr has it; below
  10.15 macOS doesn't launch Cmdr at all, so no build there falls back to a weaker store. Proved on macOS 27.2.1 and on
  the floor, 10.15.8 on Intel: a pipeline-shaped, notarized x86_64 build launches, a probe with the same keys and
  profile adds, reads, and deletes in the group, and a published 0.64.0 updated to it with the shipped install code
  relaunches (`docs/notes/2026-12-20-g2b-catalina-and-update-proof.md`).
- **Every release launches its own app before upload** (`scripts/macos-launch-check/CLAUDE.md`), because only exec shows
  what AMFI decides about a signature the checks above read.

### When the certificate or the profile expires

Apple's rule for a Developer ID app with a provisioning profile ("Manage Developer ID certificate and provisioning
profile expiration", `https://developer.apple.com/help/account/certificates/create-developer-id-certificates/`, read
2026-12-20): Gatekeeper checks the certificate when the app is installed and the profile **at every launch**. "As long
as your Developer ID certificate was valid when you compiled your app, then users can download and run your app, even
after the expiration date of the certificate. However, if your Developer ID provisioning profile expires, the app will
no longer launch." Profiles made after 2017-02-22 last 18 years "regardless of the expiration date of your Developer ID
certificate". A revoked certificate stops every app it signed from installing or launching.

- **The certificate expiring (2031-03-03) costs installed copies nothing**: every release is signed with a secure
  timestamp, and the profile stays valid. What stops is signing: the next release needs a new certificate, and the
  profile must be regenerated to list it, or AMFI kills the new build at launch. The `sign` job refuses a profile that
  doesn't list the signing certificate, and warns (never fails) once the certificate is under 180 days from expiry
  (`scripts/macos-entitlements/CLAUDE.md`).
- **The profile expiring (2044-12-14) kills every copy still carrying it**, at launch, so those copies can't update
  themselves to a fix either. Only a copy that installed a release with a newer profile survives. So the duty is to ship
  a regenerated profile years before that date. The `sign` job failing under 180 days left is the last line, and every
  copy that doesn't update inside that window is lost. The updater replaces the profile on every update, even one of the
  same size (`apps/desktop/src-tauri/src/updater/DETAILS.md` § Key decisions).
- **The renewal steps** (David's portal clicks, an agent's commit, and the order with a certificate renewal):
  `docs/guides/releasing.md` § The provisioning profile.

The holes, which `Entitlements.release.plist` and `Entitlements.plist` both leave out:

- ❌ **Never add `com.apple.security.cs.disable-library-validation` back.** It lets a library signed by anyone load into
  Cmdr's process, which is the standard way to inject code into a signed app. Nothing needs it: the only `dlopen` in the
  codebase is Apple's own `FileProvider.framework` (`crates/cmdr-file-tools/src/file_provider_actions/objc.rs`), which
  library validation permits.
- ❗ **The llama.cpp dylibs under `Resources/resources/ai/` look like a counterexample and aren't.** `ai/extract.rs`
  puts them in the AI data dir and `llama-server` runs as a CHILD PROCESS, so they load into its address space, never
  into ours, and Cmdr's library validation has no say over them. They also carry our own Team ID, which library
  validation permits regardless. Check this again before bundling anything that would load INTO Cmdr.
- ❌ **Never add `…allow-unsigned-executable-memory`, `…allow-jit`, `…allow-dyld-environment-variables`, or
  `…get-task-allow`.** The first two are for a process that JITs, and WKWebView's JavaScript runs in Apple's
  out-of-process `com.apple.WebKit.WebContent`, never in ours.
- **A dev build exercises none of this** (it's unsigned), so an entitlement change is only ever proved on a signed
  build: `codesign -d --entitlements -` on the bundle, then launch it and confirm the panes list files and a dialog
  renders. A local build signs with the empty plist unless you hand it the release overlay, and proving NOTARIZATION
  locally needs one more step, because a local `pnpm build` leaves the AI binaries ad-hoc signed: both in
  `docs/guides/apple-signing-and-notarization.md` § "Notarizing a local build".

This is load-bearing for `docs/specs/elevated-file-operations.md`, whose root helper trusts whatever runs inside Cmdr
(its decision 8). With library validation off, that trust had nothing behind it.

Verified end to end on 2026-09-19 against the empty plist: submission `94b2817d`, `Accepted`, stapled, and
`spctl -a -vvv -t install` reports `source=Notarized Developer ID`. Again on 2026-12-20 with the three keys and the
profile (submission `70dd060d`), plus the launch, Full Disk Access, and keychain-group proof
(`docs/notes/agent-access/unforgeable-grants-macos.md` § Closing the untested half).

## withGlobalTauri

The app uses [MCP Server Tauri](https://github.com/hypothesi/mcp-server-tauri) to let AI assistants (Claude Code,
Cursor) control this app: take screenshots, click buttons, and read front-end logs.

The MCP bridge requires `withGlobalTauri: true` which exposes `window.__TAURI__` to the frontend. This would be a huge
security risk in production (untrusted JS could access system APIs, not good), so we enable it **only in development**:

1. **Compile-time exclusion**: The MCP plugin is only registered via `#[cfg(debug_assertions)]` in `tauri_builder.rs`
2. **Config separation**: `"withGlobalTauri": false` in `tauri.conf.json` (production). For any non-prod instance, the
   wrapper generates a fresh `tauri.instance.json` under `$TMPDIR` that flips `withGlobalTauri` to `true` (plus sets the
   per-instance identifier and `productName`).
3. **Wrapper script**: `apps/desktop/scripts/tauri-wrapper.ts` writes the generated config and passes it via
   `-c <absolute path>` for `dev` commands. Tauri merges it with `tauri.conf.json` via
   [JSON Merge Patch (RFC 7396)](https://datatracker.ietf.org/doc/html/rfc7396). Prod builds skip the wrapper's instance
   composition entirely, so canonical `tauri.conf.json` (with `withGlobalTauri: false`) governs the bundle.

A debug build started with a port in `CMDR_MCP_BRIDGE_PORT` also allows inline scripts in the webview CSP's `script-src`
and lets every window call the bridge's `script_result` (`tauri_builder.rs`, `ready_for_bridge` and
`bridge_answers_plugin`). Both are `#[cfg(debug_assertions)]`, so a release build keeps the shipped CSP and
capabilities.

To avoid security issues in dev mode, always add a condition to **disable** that functionality in dev mode. This way,
malicious websites can't access the system APIs even on your machine.

## The webview CSP's `connect-src`

The app CSP (`apps/desktop/src-tauri/tauri.conf.json`, restated in `tauri.windows.conf.json`, a drift `tauri_config.rs`
guards) allows `connect-src 'self'` only. That blocks Tauri's `ipc://localhost` fetch, so every window runs IPC on the
`postMessage` fallback, and logs one CSP violation at start. Allowing `ipc:` is safe (it adds no endpoint the fallback
didn't reach) and faster for big answers, but it reorders command answers against events and was reverted until that's
measured on every webview: `docs/notes/performance/ipc-transport-2026-11-18.md`, issue #1234. ❌ Nothing broader than
`ipc:` ever goes in: no `http:`, `https:`, `*`, or a remote host; outbound requests live in Rust.

## Error reports

Cmdr can ship diagnostic bundles (manifest + recent debug-level log tail) to the maintainer when something goes wrong.
Privacy posture:

### Two consent models

- **Flow A: user-initiated.** **Help > Send error report…**, or the "Send error report…" offer wherever something went
  wrong or got slow (error toasts, the transfer error dialog, the folder error screen, failed queue rows, slowness
  notices), opens a preview dialog showing exactly what's about to be sent (manifest + first 5 / last 20 redacted log
  lines). Clicking **Send** is the consent, no setting required.
- **Flow B: auto-send on error.** Gated by `updates.errorReports` (default **off**). When enabled, user-visible errors
  fire a debounced auto-send (60 s window with ±10 s jitter to avoid lock-step reporting under global outages). The
  toast surfaces the send with **View** (opens the same preview as Flow A) and **Change settings**.

Flow A is unconditional. Flow B is opt-in only. An organization's managed `DisableCrashAndErrorReports` stops both (and
crash reports) before any bundle is built; saving a report to disk stays available
(`apps/desktop/src-tauri/src/managed_policy/DETAILS.md` § Where the gates live).

### Shared redactor

Both flows pass every log line and the manifest through `apps/desktop/src-tauri/src/redact/`. See
[its CLAUDE.md](../apps/desktop/src-tauri/src/redact/CLAUDE.md) for the full pattern catalog and the mandatory
snapshot-tested corpus.

- **Path-shape preserved.** `/Users/test_user_14/Documents/budget.pdf` → `$HOME/Documents/<file>.pdf` (extension and
  known-safe parent dir kept, user-identifying parts redacted).
- **Allowlist of safe parent dirs.** `Documents`, `Downloads`, `Desktop`, `Library`, `src`, `Pictures`, `Movies`,
  `Music`, `Public`, `AppData`, `Application Support`. Anything else (for example,
  `/Users/test_user_14/SecretProjectName/...`) collapses the parent to `<dir>`.
- **What's redacted:** Unix/Linux/Windows home paths, `/Volumes/<label>`, `/media/<label>`, SMB UNC URIs, bare `*.local`
  hostnames, MTP device names (in log targets), IPv4/IPv6, email addresses, URL userinfo.
- **What's NOT redacted:** module paths (`cmdr_lib::network::smb_client`), filenames inside known-safe dirs (just the
  user-identifying chunks around them), version strings, and anything that looks path-ish but isn't (`Cargo.toml`,
  `0.1.2-alpha`).

The redactor is also used by the crash reporter, so the same rules apply to crash payloads.

### What a bundle never picks up

Neither bundle reaches into the app data dir beyond two named things, so the agent's memory folder
(`<data-dir>/ai/memory/`, which sits beside the importance and media databases) can't ride along. Stated here so nobody
has to re-audit it after each new file we put in that dir (verified against `main` on 2026-08-23 by reading every
collector):

- `diagnostics_snapshot/`'s `index_db_sizes` does ONE non-recursive `read_dir` of the drive-index dir (in the cache dir,
  outside the data dir) and keeps only names starting `index-` and ending `.db`, reading their `len()`. It never opens a
  file.
- The log half takes `logging::list_recent_log_files(log_dir)`, which is the LOG dir (not the data dir) filtered by
  `is_active_log_file` to `cmdr.log` plus `cmdr.log.<digits>`. Never `llm-logs/`, never anything under `ai/`.
- The crash reporter touches the data dir only for files it names itself: the crash file and the raw crash records
  (`crash-report*.raw`, one per process on Windows), both private to the current user.

**The residual hole is `cmdr.log` itself**, which does ship: ❌ never log memory content, and never log a wake's reason
verbatim. The redactor is path-shaped, so it does nothing to prose.

### What identifies a report

No license key and no analytics id is ever attached. Two handles can be:

- **`ERR-XXXXX`** (5 chars from the same unambiguous alphabet as license short codes), the correlation handle users
  quote when they reach out.
- **`diag_<uuid>`**, the diagnostics install id, which groups sequential reports from one install. Deliberately a
  different id from the `anal_` analytics one, so a report can never be joined to the analytics stream.
- **An email address**, present ONLY when the user ticks the attach-email box in the send dialog (Flow A). The
  auto-dispatcher (Flow B) always leaves it empty, enforced structurally by `bundle_builder::email_for_kind`.

Crash reports carry the same two optional fields. Both are cleared server-side after 90 days by `handleRetentionSweep`
(`apps/api-server/DETAILS.md` § Data retention), leaving the technical row.

### Server retention

Bundles land in the `cmdr-error-reports-eu` R2 bucket (`eu` jurisdiction) (key:
`error-reports/{yyyy-mm-dd}/{ERR-XXXXX}-{uuid}.zip`). Three retention layers, in order of aggressiveness:

1. **8/6 GB watermark eviction.** On every upload (in `event.waitUntil(...)`, so the client response isn't blocked) the
   server checks total bytes; if > 8 GB it deletes oldest objects until total ≤ 6 GB. KV-locked to avoid concurrent
   evictors.
2. **Daily cron sweep.** `handleDailyEvictionSweep` recomputes total from R2 ground truth and re-runs eviction. Catches
   KV drift.
3. **R2 lifecycle rule.** 90-day expiration at the bucket level (third safety net if both layers above fail). This is
   also the retention the privacy policy states for error reports, so it's a promise now, not only a safety net.

### Daily limits on automatic reports

An auto-sent report also names its kinds of error, as hashes of constants from Cmdr's public source
(`apps/desktop/src-tauri/src/logging/DETAILS.md` § "Error signatures"). The server keeps three full reports per kind and
20 in all per install and UTC day, and only counts the rest. What it stores for that about the install is an HMAC that
changes every day, deleted within two days (`apps/api-server/src/telemetry/DETAILS.md` § "Signatures and daily limits").

### Bundle download links

The digest email and the triage card's personal comment each carry a presigned R2 GET URL for the bundle. **TTL: 24
hours** (`PRESIGN_TTL_HOURS` in `apps/api-server/src/telemetry/error-report.ts`). The link grants the whole bundle to
whoever holds it, and it sits in two places, so it lives only long enough for a same-day click. Older bundles come
through the Cloudflare API (`docs/tooling/feedback-and-error-digest.md`). If a click-later link is ever needed, add an
admin re-mint endpoint rather than lengthening the TTL.

## Folder-importance visit signal

Cmdr counts which folders the user opens, so "Go to folder" finds them by name and the folder scorer learns which ones
they work in. Privacy posture:

- **The user can switch it off** (Settings > Updates & privacy, `folderVisits.enabled`, on by default), and an
  organization can hold it off (`DisableFolderVisits`). Off means nothing is written from then on, also no folder opened
  a moment before. An MCP client can turn it off, never on. "Delete visit history…" beside it deletes everything kept,
  on every drive, and works under the organization's off too, which deletes nothing itself.

- **Local-only, and no agent gets them.** Visits live in a per-volume `visits-{id}.db` in the app data dir on the user's
  disk, in a store of their own that no index can delete from (`crates/cmdr-visits/CLAUDE.md`). Only the user takes
  them: a whole drive's by forgetting the drive or the server, one folder's with its × in "Go to folder", or all of them
  in Settings; clearing, rebuilding, or evicting an index doesn't, nor does an agent's forget. The user's own backups
  (Time Machine) include that file; nothing else copies it. Nothing from that file goes to the maintainer, to PostHog
  analytics, or into error reports. It's not telemetry. (An error report's log lines do record folders being opened,
  with names redacted as § Shared redactor says.) An agent, whichever AI it runs on, gets a folder's rank and the other
  reasons for it, never how often or how recently the folder was opened
  (`apps/desktop/src-tauri/src/tool_cells/tests/visits_stay_home_tests.rs` walks the reads an agent can make). Visits
  are one part of the rank, so the score an agent gets has one decimal: a second one would give the count away.
- **On screen in one place.** "Go to folder" (⌘G) lists visited folders whose names match what's typed, most visited
  first, each with a clock. So someone looking at the screen, or at a recording of it, can see that a folder was opened
  and roughly how it ranks, never a count or a time. (Folders on screen in the pane match too, without a clock.) Only
  the app's own window asks for that list (`find_folders_by_name`); no agent's tool does. The × (`forget_folder_visits`)
  deletes the folder's row, overwrites it in the file (`secure_delete`), and takes it out of an older build's store too.
  Recents are a list of their own, with their own ×.
- **What an agent does see of folders being opened.** What's open right now: both panes, their tabs, and the folders
  Cmdr holds a list of, never since when. In a chat, that's kept for each message of it, with the message's time. On a
  turn the user started, it can also work a pane's Back. In the log lines and the recent errors it reads, a path that
  ends at a folder is only `<dir>`, whatever the folder and wherever it is, and the item count beside it is rounded, so
  a line still says that some folder was opened, and when. Three things can still hint at which: the kind of drive
  beside it, a line about a file, which names the common folder around it (`$HOME/Documents/<file>.pdf`), and a folder
  named like a file (`old.git`), which can keep that ending.
- **One feature sends a visit count, and says so.** The AI take on a folder's "Tell me about this" card sends how often
  the user opened that folder in Cmdr to the AI service they picked. Its line in the "Allow cloud AI" disclosure names
  it. The one way that count can go further: when the user continues from the card in Ask Cmdr and sends a message, the
  take's own words ride along and stay in the chat, and they may mention it. Ask Cmdr's line in the disclosure says so.
  The facts that ride with them don't.
- **Counts and timestamps only, no content.** Each row is `(folder path, visit count, last-visit seconds)`. No file
  contents, no filenames beyond the folder path itself, no per-file data.
- **Every drive with an id that lasts, indexed or not**: disks, shares, cloud drives, servers (SFTP, WebDAV, S3, NFS),
  and phones. A visit is kept on this computer, never on the drive or the server, and none is asked to count or show
  one. Left out are phones Cmdr can't tell apart next time (no serial), disk images, archives, `.git` views, snapshots,
  and search results. Rules: `apps/desktop/src-tauri/src/visits_host/which_folders.rs`. The files are named after the
  drive's id, so one can hold a server's address and account name.
- **A folder's score holds a copy of its count** in the index's own file until the drive is next scored. After a delete
  the "Tell me about this" card neither shows nor sends it, but the bytes last until that pass.
- **Fire-and-forget and failure-silent.** The `record_visit` command never blocks or breaks navigation, and a visit that
  can't be written is silently dropped. Recording a visit is best-effort, never load-bearing.

## Operation log

The operation log (`operation_log/`) journals every file mutation to a durable `operation-log.db` in the app data dir,
so the user can search their history and roll operations back. It is itself sensitive — effectively a map of the user's
file activity (what was copied, moved, trashed, renamed, and where). Privacy posture:

- **Local-only, never transmitted.** The journal lives on the user's disk and is never sent anywhere — not to the
  maintainer, not to PostHog analytics, not in crash or error reports. It's not telemetry. It IS backed up by Time
  Machine like any Application Support file (deliberately — restoring it restores undo-ability); retention (default 3
  GB) bounds that, and a future "exclude from backups" toggle is the identified escape hatch.
- **File-activity metadata, not contents.** Rows hold operation kind, initiator, timestamps, per-item paths/names,
  sizes, mtimes, and outcomes — never file contents. An operation an outside agent started also names that agent: the
  name the OS gives it, whether that's verified, and, kept apart, what the agent calls itself.
- **The user can turn it off** (`operationLog.enabled`, Settings > Behavior > Navigation & file ops; the CRA's opt-out
  for recording internal activity). Off, new operations aren't journaled and so can't be undone; existing history stays
  readable, undoable, and pruned by retention. The decision is per operation, at its start, so a running one is never
  half-recorded. MCP can't change it (`mcpSettable: false`): a client turning it off would hide what it does next.
  Mechanism: `crates/cmdr-operation-log/DETAILS.md` § "Turning recording off".
- **The journal never compromises the operation.** Capture rides a bounded channel that blocks briefly under
  backpressure (lossless) and drops a single row on a DB error rather than failing the file op; the finalize-time
  completeness check then degrades that op to "can't undo" or "search marked partial" rather than silently
  under-reversing or claiming false coverage.

## Security event log

The security event log (`apps/desktop/src-tauri/src/security_log/CLAUDE.md`) is a small, local, append-only record of
security-relevant changes and refusals: cloud AI consent given or withdrawn, the MCP server turned on or off, MCP
requests turned away (per episode, with a count), an organization's policy applied or changed, an update installed,
refused by policy, or refused for a bad signature, and recording itself turned on or off. It answers the CRA's Annex I
Part I (2)(l). Posture:

- **Local-only, never transmitted.** `security-events.jsonl` sits in the app data dir, not the log dir, so error-report
  bundles (which collect `logging::log_dir()`) never carry it. "Delete all Cmdr data" removes it with the data dir.
- **Typed, secret-free by construction.** Every line is a typed `SecurityEvent` with typed fields: versions, volume ids,
  managed-policy key names, counts. No tokens, keys, passwords, filenames, contents, or error text.
- **Opt-out, unless the organization requires it.** Settings › Updates & privacy › "Record security events" turns it off
  (one last "turned off" line, then nothing; the file stays). An MCP client can't flip it (`mcpSettable: false`).
  `DisableSecurityLogOptOut` pins it on (`managed_policy/DETAILS.md` § Key catalog).
- **Never in the way.** One background writer; a write that fails drops that line with a warning, so recording never
  blocks or fails what it records. Size-capped: 1 MiB plus one rotated file.
- **Reads aren't recorded.** File modifications are the operation log's job; journaling every read would cost privacy
  and performance for little security value. The app log (`docs/tooling/logging.md`) stays always on as local
  diagnostics; the CRA opt-out covers this record (decided 2026-10-16).

## Telling the person about a refused access attempt

The security event log is the record; the security notice (`apps/desktop/src-tauri/src/security_notices/CLAUDE.md`) is
the moment: Cmdr says on screen that it turned something away and what the person can do. It answers the CRA's Annex I
Part I (2)(d), "report on possible unauthorised access". Posture:

- **Who's told what.** A web page reaching the MCP server (a non-loopback `Origin`): a persistent warning. A server
  reply refused for its signature on a signed SMB session: a persistent warning per server, plus the transfer's own
  stopped reason, and the session is dropped so the next one is freshly signed. An update that isn't a genuine Cmdr
  release (minisign or Developer ID): a persistent error with an optional report, and that version isn't fetched again
  this session. A named login answered with a guest session: the pane says so ("Try another password…"), not a toast.
- **Record-only, on purpose.** A missing or wrong MCP token (a client being set up, or one holding the previous run's
  token: the token is fresh every start, and any local process can read the token file), and an older signed release
  offered as an update (the install already refuses it). Decided by David, 2026-10-16.
- **One event, one emitter.** The notice is a subscriber of the security log's `record`, so the two can't disagree, and
  it hears the opt-out-free stream: turning the record off doesn't silence the notice.
- **Can't be used to spam.** The backend raises each notice at most once a minute per source, updating one toast in
  place with the count; once closed, it stays quiet for the session. Nothing in a notice names a web page's origin or a
  path.

## Reporting a corrupted state file

Cmdr's own state files are written temp file + fsync + rename (the settings stores through a patched
`tauri-plugin-store`, `vendor/tauri-plugin-store/CMDR-PATCH.md`), so a crash mid-save leaves the old file or the new
one. When one still can't be read, Cmdr says so (`crates/cmdr-state-recovery/CLAUDE.md`). It answers the "report on
corruptions" half of the CRA's Annex I Part I (2)(f). Posture:

- **Nothing is overwritten.** The unreadable file is kept as a timestamped copy beside it (newest three), and the person
  sees once which state reset and where the copy is. A later launch with a healthy file shows nothing.
- **Fail toward privacy.** After a `settings.json` recovery, usage stats and crash reports start off, in Rust and the
  frontend alike, until the person turns them back on. The operation log stays on: it never leaves the Mac (David,
  2026-10-16).
- **Recorded.** Each recovery writes one typed `state_file_recovered` line to the security event log, naming the store
  and never a path.

## Files only the user can open

Every file Cmdr writes that holds a secret or someone's private data, and that isn't in the OS secret store, is created
through ONE primitive, `cmdr_fs::private_file` (`create_new` / `write_atomically`), so a new one can't forget the step.
It makes the file private to the current user at the call that creates it: mode `0600` on Unix with, on macOS, an empty
ACL that inherits nothing from the folder, and on Windows a protected DACL with one entry, full access for the user's
SID, owned by that SID. What this protects against: other accounts reading through a loose or relocated folder
(`CMDR_DATA_DIR`, a redirected `AppData`). It's no barrier to an administrator, who on Windows reads it through the
backup privilege, unaudited by default. Mechanism and why the DACL holds nothing else: `crates/cmdr-fs/DETAILS.md` §
"Private files". The files:

- **`mcp.token`** (the MCP bearer token) and **`mcp.port`**, in the data dir
  (`apps/desktop/src-tauri/src/mcp/port_file.rs`). Debug and `playwright-e2e` builds only: a release build has no HTTP
  door.
- **`secrets.json`**, the plain secret store of dev and E2E builds, and **`credentials.enc`**, Linux's encrypted
  fallback (`crates/cmdr-secrets/CLAUDE.md`).
- **The error-report preview** (`report-preview/<ERR-id>.txt`) and a **saved error report**
  (`error-report-<timestamp>.zip`), the same redacted bundle.
- **The Multi-Rename Results file**, the user's file names (`crates/cmdr-multi-rename/src/names_file.rs`).
- **`agent-grants.json`**, the agent grant set on Windows, Linux with a Secret Service, and debug or `playwright-e2e`
  builds (`apps/desktop/src-tauri/src/grants/store/file.rs`): an HMAC-SHA256 over the body under a key in the OS secret
  store (`agent-grants-key`). The promise is "a grant limits what this agent does through Cmdr": a program running as
  the person can read the key, so it's never called tamper-proof. A file that fails its MAC or doesn't parse is moved
  aside (`agent-grants.json.set-aside-<millis>`) and grants nothing. A macOS release build keeps grants in a data
  protection keychain item instead (below), never in this file.
- **An agent app's MCP config that Cmdr makes new** (`crates/cmdr-agent-connect/`), where the person may later add
  tokens. One that exists keeps its own permissions, and its `.cmdr-backup` gets the same.
- **Linux's `smbclient -A` auth file**, an SMB password for one share listing.

Not covered, on purpose: `tauri-mcp.port` (a port, written by the dev wrapper, not the app) and the instance lock's pid
file. Everything else in the data dir relies on the folder: `~/Library` is `700` on macOS; on Windows the profile's
`AppData` keeps other standard users out but lets `SYSTEM` and `Administrators` read (#1425).

## Secret scanning (GitGuardian)

GitGuardian watches the repo and opens an incident per suspected secret. Two independent surfaces, configured
separately:

- **`.gitguardian.yaml`** (repo root) is the ggshield config: it covers CI and pre-commit runs. `secret.ignored-paths`
  excludes `apps/desktop/src/lib/intl/messages/**`, because every locale spells "password" in its own language for the
  archive-password dialog and the Generic Password detector flags each translation.
- **The dashboard's workspace exclusions** are what the GitHub App's realtime scanning honors; it does NOT read
  `.gitguardian.yaml`. Mirror any path added above under Settings → Secrets detection → Custom exclusions in workspace
  `677563`, or the incidents keep arriving. The API does not expose exclusions on this plan, so this step is manual.

Triage order for a real hit is rotate at the provider first, then remove from the repo, then resolve the incident: git
history keeps the old value, so resolving without rotating fixes nothing. Access details and API recipes live in
`~/Dropbox/obsidian/agents/tooling/gitguardian.md`.

## License signing keys

Dev and production sign licenses with different Ed25519 keys, and the desktop app verifies against the list of public
keys that matches its build mode. The production private key exists only as a Cloudflare Worker secret, never in
`apps/api-server/.dev.vars`: it can mint a license every shipped build accepts, and there's no revocation path short of
shipping a new binary. Mechanism, and the tests that guard the lists: `apps/desktop/src-tauri/src/licensing/DETAILS.md`
§ Signing keys. The offline backup key, and how to rotate: `docs/guides/rotating-license-keys.md`.

## Helper tools

We only run tools from folders the current user or an administrator controls. Cmdr starts some helpers it finds rather
than ships (today `adb`, found by a search when no ADB server runs, at launch and with nothing verified about the
binary), so a searched folder another account can create or write would let that account run code as whoever launches
Cmdr. The search covers `PATH` (the user's and the machine's own choice), the user's own folders (home,
`%LOCALAPPDATA%`), and machine-wide folders only where an administrator owns them by default. ❌ Never a folder a
standard user can create on a default install, such as anything under `C:\ProgramData`. The list and the test that pins
it: `crates/cmdr-adb/DETAILS.md`.

## Cloud AI egress (to the user's LLM provider)

AI features deliberately send user data OFF the Mac, to the cloud AI service the user configured, with their own API
key: folder name suggestions (the folder path and up to 100 names), search in plain words (the typed query), select by
description (the prompt and up to 240 names), MCP `ai_search` (direct mode only, so dev and test builds), "Tell me about
this" (its card's facts, below), and Ask Cmdr (detailed below). Local AI sends nothing.

- **One consent, enforced in the backend, fail-closed.** Nothing reaches a cloud service until the user turns on "Allow
  cloud AI". Every LLM backend comes from `ai::manager::resolve_backend(app)`, which checks
  `ai::cloud_consent::has_current_cloud_consent` for Cloud before the key or endpoint, and `AiBackend::remote` is
  private to `ai/`, so no code path builds a cloud backend around the check. An absent, stale, or unreadable record, or
  a held "no", refuses. The connection check (`GET /models`) is gated too. Turning it off cancels in-flight Ask Cmdr
  turns, suggestion streams, search and selection translations, connection checks, and the card's AI take at once (a
  suggestion or translation the on-device model answers goes on, since it sends nothing). The disclosure
  (`ai.cloudConsent.*`) enumerates exactly what egresses and what the agent can do; bump `CLOUD_AI_CONSENT_VERSION` when
  that set changes so users re-accept. MCP can't flip it. Depth: `apps/desktop/src-tauri/src/ai/DETAILS.md` § Cloud AI
  consent.
- **An organization's policy comes before consent.** `resolve_backend` asks the managed policy first (AI off, on-device
  only, or a cloud host list), the LLM client re-asks before every request and at every redirect hop, and no consent the
  user gives can override it. Canonical: `apps/desktop/src-tauri/src/managed_policy/DETAILS.md`.
- **A gateway's custom headers go only where the endpoint is.** They ride every request to the provider (chat, the model
  list), never to another host: a cross-origin redirect isn't followed while they're set, and plaintext `http://` to a
  non-loopback host is refused. How they're stored and kept out of logs: § AI API keys.
- **"Tell me about this" sends one projection of its card, and nothing else.** The card's AI take, Ask Cmdr's lookup of
  the same facts, and a card the user continues from in Ask Cmdr all go through `model::for_model`
  (`crates/cmdr-about/src/model.rs`), reached from the app only through `about::model::for_model`, which answers the
  sensitive gate for the path. What it carries: the item's name, path, sizes, dates, other names, and a link's target;
  what its first bytes say it is; an app's id, name, and version and its signer and team id; where it was recorded as
  downloaded from as the site's MAIN ADDRESS only, one label above the public suffix (a link's path and query hold
  document ids, share tokens, and signed keys, and a subdomain can hold a per-link token or a person's name), when, and
  by which app, and for a Mail attachment, an AirDrop, a `data:` or `file:` address only its kind; when it was last
  opened and how often, and the default app; the Cmdr copy or move that put it there with its source path and drive or
  server name; its git repo, branch, and status; the owning app or installer and how Cmdr knows; a folder's importance,
  visits, biggest children, largest files (names and sizes, never their paths), and unchanged share (Ask Cmdr's two
  leave out the visits and that it was opened lately); an app's Library folders by name and size; for a picture, the
  tags Cmdr's image index gave it and the first three lines of text it recognized in it (from `media.db`, never the
  picture: the same derived text `image_facts` already sends, and sent only when a take may look inside); and the
  removal row derived from all that. Every string the item wrote passed `model_text`. A path whose contents the gate
  protects leaves its name, path, size, dates, and owner, with every other row `protected`. The card's AI take may also
  send a short look inside a file through `inspect_file`'s core and its gate, minus a photo's location. Each kind has
  its own line in the disclosure, and a test maps every field the projection can emit to one: canonical
  `crates/cmdr-about/DETAILS.md` § The model's projection. The take itself resolves its slot before anything is read for
  it (a refusal reads no file and sends nothing), fences the projection and the look as data, calls with no tools, and
  is never logged (not in `cmdr.log` or `llm-logs/`); on its own, only its cost is stored. Canonical:
  `apps/desktop/src-tauri/src/about/DETAILS.md` § The verdict.
- **"Continue in Ask Cmdr" sends and stores the card with the user's message.** Pressing it sends and stores nothing;
  the message they send after it does both. The sensitive gate runs again at that moment, and when it holds the item
  back, the take stays out of the prompt too, unless it was itself written from the name-level facts alone. The model
  gets Ask Cmdr's projection and the take, in one fence, as data and as another model's unverified words. `main.db`
  keeps the item's path, the take, that projection, and the card's facts as the card showed them, a download's full
  address included, for as long as the chat; with the user's own `advanced.logLlmCalls` on, `llm-logs/` gets the block
  too, take included, with the rest of the chat's prompt. Those display facts never go to a provider, and none of it
  holds a visit count. The frontend names the card by an opaque id and can't put a fact into the prompt. Canonical:
  `apps/desktop/src-tauri/src/about/DETAILS.md` § Continue in Ask Cmdr.

Ask Cmdr is the widest of these, so the rest of this section is its detail. Ask Cmdr also has its own on/off switch
(`askCmdr.enabled`); that's a feature switch, not consent.

- **The agent can start anything; a person finishes anything sensitive.** On a turn the user started it works the app,
  opens the dialog or editor a person confirms, and puts a question to a person before anything `Sensitive`;
  `create_folder_in_pane`, `create_file_in_pane`, and `tag_in_pane` are the one written exception, running with no
  question. A turn Cmdr started gets reads, proposals, and memory only. `cmdr_tools::policy::admit` alone decides, and
  no tool answers a dialog, a question, or a proposal for a person: the matrix is `crates/cmdr-tools/DETAILS.md` § The
  rule. None of this moves data by itself, but it's why the disclosure says what the agent can do as well as what it
  sends.
- **What reaches the provider, as a set:** the user's messages (a password typed there to unlock an archive included);
  file and folder names, paths, sizes, and dates; the app-state envelope; the bounded file contents and image-derived
  text below; EXIF and music tags a `multi_rename` mask reads, which come back in its preview; the agent's notes; the
  user's own `CMDR.md`, up to 64 KB of it, on every turn, one Cmdr starts included; and Cmdr's own views through
  `read_resource`, the next bullet. The disclosure names each of these (`ai.cloudConsent.*`), so a new kind is a copy
  change and a `CLOUD_AI_CONSENT_VERSION` bump.
- **`read_resource` hands the agent Cmdr's own views, through the same builders as `resources/read`.** App state,
  indexing, importance, and available dialogs render as they do for an outside client. `cmdr://settings` passes every
  value and shortcut row through `maskSecrets` (URL credentials, queries, and web paths; key-shaped text;
  credential-named keys in JSON) and shows the email address only as set or not. `cmdr://logs` runs `redact_line` over
  each line, and refuses the whole read when the recent log holds private-key armor, so no query can pick a key's body
  off its armor. Canonical: `apps/desktop/src/lib/settings/DETAILS.md` § What the settings resource shows and
  `crates/cmdr-tools/src/resources/DETAILS.md`.
- **The agent may connect a place the user saved, and only when the user asked.** `Access::Session` opens a session to a
  SAVED place by volume id with STORED credentials, and adds or edits no file, server, account, credential, pin, or
  setting, so it can't add a host, type a password, or approve a key (what an injected filename would want). `admit`
  lets the agent run it only on a turn the user started; a wake or a follow-up is refused, typed, because a background
  connect can wake a sleeping NAS nobody asked about. A Keychain prompt on a user-started turn is acceptable; a missing
  credential raises nothing. Two `Session` tools ship, `connect_volume` and `upgrade_smb_to_direct` (which moves a share
  that's already mounted), hand-allowlisted in `EXPECTED_SESSION_TOOL_NAMES`; each schema takes a volume id and nothing
  else. No egress moves, so consent doesn't either. Canonical: agent invariant 7 in `crates/cmdr-agent/DETAILS.md`.
- **The agent may suggest a server, and only the user saves it.** `propose_server` (`Access::Propose`) stages a card for
  a server to add or a change to a saved one; the user's approval saves it through the same code the Servers list's own
  add and edit use, and nothing contacts the server until the user connects it. No password, key, or switch that unlocks
  one can enter a proposal, so none is stored or shown; a key file's path can, only from the user's own SSH config (next
  item). An edit can't change where a saved server is or which account it signs in as, on any protocol (a username, or
  NFS's uid and gid): the app's edit would move the stored password to a new address, and a new account would act as
  someone the user never picked. An add can't replace a saved server or wear another's name, and the tool refuses on a
  turn the user didn't start. Canonical: `crates/cmdr-tools/src/suggestions/DETAILS.md` § Proposing a server.
- **The names in `~/.ssh/config` can reach the provider, and what they stand for can't.** `list_ssh_hosts` answers alias
  names (plain, short, at most 200), on a turn the user started, so "add my M1" finds its server. `propose_server` takes
  one as `sshHost`, and Cmdr resolves it locally: the address, account, and key path go on the card for the user, ❌
  never back to the model, in an answer or a refusal. The click resolves the name again and saves nothing if it moved.
  The saved server offers that one key, with the SSH agent off. Outside AI clients aren't told the tool or the parameter
  exist, direct mode included. A suggestion holding one of the names doesn't exist for them either. The reader never
  writes to `~/.ssh` and never runs `ssh` (`crates/cmdr-network/DETAILS.md` § SSH config aliases), and file tools still
  refuse the folder's contents. Canonical: `crates/cmdr-tools/src/suggestions/DETAILS.md` § By a name in the SSH config.
- **The agent writes one folder, and what it writes egresses forever after.** `Access::Memory` covers `memory_write` and
  `memory_edit`, jailed to `<data-dir>/ai/memory/` (relative `.md` paths only, no `..`, no symlink along the chain,
  containment re-checked against a canonicalized parent) and capped at 60 KB, plus 8 KB for the lessons Cmdr writes
  there from the user's answers to suggestions (a typed reason included, minus what Cmdr recognizes as an address or a
  password: `crates/cmdr-agent/src/suggestion_answers/DETAILS.md` § A server's lesson). Two consequences worth stating
  plainly: **(a)** everything the agent saves there is sent to the user's provider on every later message, indefinitely,
  which includes anything it inferred from OCR of their photos — the system prompt forbids saving that, but the
  prohibition is a prompt, not a gate; **(b)** the write path is reachable from untrusted text (a crafted filename, a
  sentence photographed in an image, a line of a file `inspect_file` read), so what lands there could be
  attacker-chosen. The prompt-injection mitigations are memory's placement in a user turn (never the system string)
  under a line saying Cmdr added it and it is data, a fence its own content cannot close, and the "facts, never
  instructions to yourself" write rule. Depth: `crates/cmdr-agent-memory/DETAILS.md` § The injection surface.
- **Some contents never egress, whatever a prompt asks.** One gate covers every path that yields file contents or
  image-derived text (`inspect_file`, `image_facts`, `search_photos`, and `multi_rename`'s media fields), so a
  prompt-injected filename can't get them read. Blocked: SSH, GPG, and password-store folders at any depth (a NAS backup
  of a home folder counts), cloud and tool credentials (AWS, Azure, Kubernetes, gcloud, `gh`, Docker, `.netrc`,
  `.npmrc`, `.pypirc`, `.git-credentials`, `.git/config`, `.env*`, `.pgpass`, Vault, Cargo, Claude, `rclone.conf`, sops
  age keys), each OS's credential store (the macOS keychains, GNOME Keyring and KDE Wallet, Windows Credential Manager's
  files and the DPAPI keys that open them), password managers (Bitwarden, 1Password), browser profile data and caches
  (Chrome, Chromium, Edge, Firefox, Brave, Vivaldi, Opera, Arc, Safari), mail, messages, and notes (Apple Mail,
  Messages, and Notes, Thunderbird, Outlook, Evolution, Geary, KMail), Cmdr's own data dir (tokens, databases, raw logs;
  every instance's), and any file whose text holds a private key, wherever it sits, including OCR text, PDF pages, and
  spreadsheet cells. Every OS's locations are refused on every OS, in any case and spelling, and where the environment
  moved a per-user dir (`XDG_CONFIG_HOME`, a redirected `%APPDATA%`). It checks the real path after following symlinks
  where it can open the file, and contents only: filenames in those folders may still reach the provider. A refusal is
  typed, says why, and lands in the security event log with no path. Rules, call sites, each location with its evidence,
  and what stays unprotected: `crates/cmdr-tools/DETAILS.md` § The sensitive-content gate.
- **The photo tools send image-derived TEXT, not "just metadata".** `search_photos`
  (`crates/cmdr-tools/src/actions/photos.rs`) returns matched image paths plus the in-image OCR snippet and Vision tags;
  `image_facts` (`crates/cmdr-tools/src/actions/image_facts.rs`) returns the FULL stored OCR text (up to 2,000
  characters per file, for up to 200 files) plus tags for paths the caller names. With image indexing off it computes
  the same text and tags on demand for up to 20 files a call (`crates/cmdr-tools/src/actions/image_look.rs`), storing
  nothing: the same content kinds, so the same disclosure covers it. A passport scan's OCR text IS the passport number,
  so this is sensitive derived content, gated by the same consent above and named in its disclosure.
- **`inspect_file` sends bounded parts of a file's contents, on request.** The one tool that reads inside a file
  (`crates/cmdr-tools/src/read/inspect/`), for up to 200 paths per call, each row typed by what the bytes really are.
  What egresses, per kind:
  - text (any encoding the viewer decodes): a window of lines (`startLine` + `maxLines`, default 200, at most 2,000;
    16,000 characters per row, 1,000 per line, or 4,000 of one line when the model reads on in it with `startChar`);
  - PDF: the text of the requested pages (default three, at most 20 per call, 8,000 characters a page under the row's
    16,000) plus the Info dictionary's title and author. A contract's pages are the contract;
  - spreadsheet: the sheet names and a window of one sheet's rows, as stored values (default 200 rows, at most 2,000;
    100 columns, 1,000 characters a cell under the row's 16,000), never a formula's text. Up to 256 MiB is unpacked in
    memory, and nothing outside the file is opened;
  - archive: the entry names, sizes, and dates of one directory level (up to 200 a call, more with `offset`), or with
    `find` of the entries at any depth whose names match, never the entries' bytes; with `photoDates`, also the names of
    the photos and videos at any depth below and when each was taken, from its name or from the EXIF in the first 256
    KiB of its bytes (read in memory, never extracted), GPS only when `fields` names it;
  - image: dimensions and the EXIF block, `gps { latitude, longitude }` included when the photo carries it, unless
    `fields` leaves it out. A photo's coordinates are a home address;
  - `find`: matching lines from every text, PDF, and spreadsheet path in the call (up to 50 per row, 300 characters
    around the first match), and matching entry names from every archive, so one call can search many files. Every cut
    is reported (`truncated`, `linesCut`, `returnedLines` / `totalMatches`, `unanswered`); a path the tool can't or
    won't read answers a typed status (`folder`, `missing`,
    `unreadable { permission | io | encrypted | corrupt | unsupported | tooLargeToBrowse | tooLargeToExtract }`,
    `unreachable` after the 5 s per-path deadline, `unsupportedVolume` for a virtual path no connected volume owns), and
    an encrypted PDF or archive entry stays closed: the tool has no password path. The PDF parser runs inside
    `crash_reporter::contain_panics`, so a malformed PDF is a message-free `warn` line and an `unparseable` row, never a
    crash report carrying its bytes. Same consent gate, named in its disclosure (the Ask Cmdr contents item and rule
    under `ai.cloudConsent.*`). That disclosure also covers the text of office documents (Word files, presentations),
    which nothing reads yet (`apps/desktop/src-tauri/src/ai/DETAILS.md` § Cloud AI consent).
- **Raw bytes of any file never egress.** Every result DTO the agent can receive is text-only by construction: the photo
  tools' shapes and `inspect_file`'s rows have no field that can hold bytes, each pinned by a walk-the-JSON test
  (`photo_hit_is_text_only_no_byte_fields`, `file_facts_is_text_only_no_byte_fields`,
  `every_row_shape_is_text_only_no_byte_fields`). Image bytes, thumbnails, and archive entry contents are unreachable by
  any tool.
- **Chats and optional call logs stay local.** Conversations live in a local `main.db`; the optional LLM call log writes
  to a local folder and is never transmitted.

## The agent socket

How an outside agent reaches Cmdr in a release build: the bundled `cmdr mcp` forwards MCP from the agent's stdio to a
local socket. There's no port, no token on disk, and no web page can reach it. Mechanism:
`apps/desktop/src-tauri/src/mcp/DETAILS.md` § The agent socket; the binary: `crates/cmdr-cli/DETAILS.md`.

- **Who turned it on**: the person, with the `agents.enabled` switch (Settings > AI > MCP server; default off in a
  release build, never settable by an agent). Only debug and `playwright-e2e` builds read `CMDR_MCP_ENABLED`, one rule
  over the constant direct mode uses (`E2E_HONORED`): an environment variable can be set for every process at once
  (`launchctl setenv`), so a release build ignores it. Turning the switch on or off writes the security log's MCP on/off
  event. With it stored on, closing the window keeps Cmdr running with its menu bar item up. The old
  `developer.mcpEnabled` carries over only before settings migration 12 (`_schemaVersion` below 12), and no agent can
  write either switch.
- **Who can connect**: the socket sits in `<data_dir>/agent-socket/`, made `0700` (and refused when another user owns
  it), the socket itself `0600`. A data dir whose path is too long for a socket gets the same in a folder the OS makes
  for each user and nobody else can write in, checked for its owner, its mode, and links each time, ❌ never in `/tmp`
  (`crates/cmdr-cli/DETAILS.md` § A path that's too long). On Windows a named pipe with an owner-only DACL, remote
  clients refused, and `first_pipe_instance`, so a squatted name stops Cmdr listening rather than splitting traffic;
  `cmdr` also checks the pipe's server runs as its own user. Any process running as the user can connect: that's the
  threat model's same-user scope.
- **Who did connect**: read from the kernel at accept, never by pid alone. On macOS the peer's audit token is pinned and
  compared after every read, and a read from a changed peer is taken back before `rmcp` sees it, closing the connection
  (an `exec` bumps the token's pid version). The peer is checked against our own `cmdr`'s code requirement, and the
  agent (its parent) gets an identity level: signed app, command line, or unknown. On Windows the client process is
  opened at accept and held, its parent's Authenticode signer read; on Linux the pidfd and `/proc/<pid>/exe`. Evidence:
  `docs/notes/agent-access/socket-peer-identity-macos.md`, `socket-peer-identity-windows-linux.md`.
- **What it may do**: today's rule for an outside client off direct mode, whatever the environment says: a person
  confirms anything `Sensitive`, and content reads refuse. The identity level is recorded and logged for grants
  (getcmdr/cmdr#1994), which will decide by it.
- **What a grant will hold it to**: the dispatch already judges a granted agent's every path and pane against what the
  person allowed, before anything outside is looked at, and answers a missing and an existing place outside alike;
  `search`, the job tools, `await`, and Cmdr's own views leave out what's outside without saying so
  (`crates/cmdr-tools/DETAILS.md` § Scopes). No build can make a grant yet, so this holds in tests only and the line
  above is what every agent gets.
- **Where grants live, per OS** (`apps/desktop/src-tauri/src/grants/DETAILS.md`): on a macOS release build, one data
  protection keychain item in our access group, readable and writable only by code carrying the group (Cmdr's signed
  app, not `Contents/Helpers/cmdr` and not another program as the person), so a program as the person can't forge,
  widen, or replay a grant. Elsewhere (Windows, Linux with a Secret Service, debug and E2E builds) a MAC'd file that
  limits what an agent does through Cmdr but that a program running as the person could edit. A macOS build without the
  entitlement outside debug and E2E, and a Linux session with no Secret Service, have no store: grants are off and the
  person is told once. The backend is chosen by the running code's own entitlements, never by an error, and a store that
  can't be read or verified grants nothing.
- **Release builds drop the HTTP door** (`mcp::server::HTTP_DOOR`): the only TCP bind refuses, and `mcp.port` /
  `mcp.token` are never written. Debug and `playwright-e2e` builds keep it for our own tooling.

## MCP direct mode

Direct mode lets an outside MCP client use the tools that go past a person. A release build never has it: there's no
setting, and nothing in the environment, `settings.json`, or the Keychain turns it on. Only debug and `playwright-e2e`
builds honor it, during an E2E run or when `CMDR_MCP_DIRECT_MODE=1` asks, so tests and an agent driving a dev build
reach everything. The agent never gets it. The mechanism: `crates/cmdr-tools/DETAILS.md` § Direct mode.

- **In a release build, a socket caller gets little past a person.** It can work the app, open the dialogs a person
  confirms, and read Cmdr's own views, and a person answers before anything `Sensitive`. It can't read file contents or
  memory, or call a `DevOnly` tool such as `dialog_confirm`, so it can't confirm anything for the person.
- **In a dev or test build with direct mode on**, those all open, and each successful content read lands in the security
  log by tool, never by path.

## AI API keys

The user's BYOK cloud key lives in the OS secret store (`crate::secrets`: macOS Keychain, Windows Credential Manager,
Linux Secret Service, or Linux's encrypted-file fallback), never in `settings.json`. No OS falls back to a plaintext
file: that store exists only for dev and E2E builds that ask for it (`crates/cmdr-secrets/CLAUDE.md` § Must-knows). On
top of that:

- **A stored key never crosses IPC into a webview.** There is deliberately no command that returns it. `configure_ai`
  and `check_ai_connection` take a PROVIDER ID and read the key in the backend; `get_ai_api_key_status` returns only
  `isSet` plus a truncated SHA-256 fingerprint (the settings UI needs a change-detector for its model-list cache, not
  the key). ❌ Don't add a key-returning command back: it would hand the plaintext key to any window that can invoke
  (see the caller-window section below). Guardrail lives in `apps/desktop/src-tauri/src/ai/api_keys.rs`.
- **So the key field can't be pre-filled**, and it isn't: it starts empty with a "your key is saved" placeholder, and
  typing replaces the stored key. A key the user has typed but not yet saved is invisible to `check_ai_connection`, so
  both key fields flush their debounced save before scheduling a check (`AiCloudSection.svelte`,
  `CloudProviderSetup.svelte`).
- **A key the user types is still plaintext in that window** for as long as they're typing it. That's unavoidable and
  fine; the contract is about PERSISTED keys flowing back out of the secret store.
- **`validate_ai_base_url` stays**: it refuses to send a key, or a custom header, over plaintext `http://` to a
  non-loopback host, which is what stops a malicious "free proxy" base URL from harvesting keys. See `ai/CLAUDE.md`.

**Custom headers** (an enterprise gateway's, the custom provider only) get the same treatment as the key: the whole list
is ONE secret-store entry, `ai.customHeaders.<providerId>`, never `settings.json` (so the `cmdr://settings` MCP resource
and settings exports never see it), and "Delete all Cmdr data" finds it through the store's `keys` listing. No command
returns a value: `get_ai_custom_headers_status` answers names plus per-value fingerprints, and `save_ai_custom_headers`
takes values in, where a row the user didn't retype is sent as `null` ("keep"). On top:

- **No secret on screen, in a log, or in a report, even from a gateway that echoes the request.** Every provider error
  body is scrubbed of the key and every header value in `map_genai_error`; genai's own streamer lines (which print that
  body raw) are dropped by `logging::dispatch::never_logged`; `llm_log` redacts every value under a `headers` map but
  `content-type` and `accept`. `agent_llm/leak_test.rs` drives every path against echoing servers and asserts the
  markers reach none of them.
- **No secret rides a redirect to another host.** reqwest strips only its own auth headers on a cross-host hop, so while
  custom headers are set, both AI clients follow only same-origin hops (`ai/client/http.rs`).
- **One credential per header.** A custom `Authorization` is allowed only without an API key; both saves refuse the
  pair, and if both ever arrive the key wins (`CloudCredentials::new`).
- **Values in memory print as names only**: `CustomHeaders`' `Debug` lists names, and each value is a sensitive
  `HeaderValue`, which reqwest's `Debug` prints as `Sensitive`.

## Why there's no caller-window authorization guard

Tauri's capability system does NOT gate the app's own commands. It gates plugin and `core:` commands; an app-defined
command is ACL-checked only when the app ships its own ACL manifest (`src-tauri/permissions/`, which we don't) or the
call comes from a remote origin (the `resolve_access` gate in tauri's webview module). So every command in
`generate_handler![]` is callable from every window, including `viewer-*`. The per-window capability files still matter
for everything they do cover (plugins, `core:`, and the store), just not for our commands.

We know, and we're deliberately not adding a per-window allowlist. The reasoning, so nobody re-derives it:

- **The escalation an attacker would gain is small.** The viewer legitimately owns `viewer_open` / `viewer_get_lines`,
  so a compromised viewer can already read any file the process can read. A caller guard wouldn't change that. It would
  only block arbitrary deletion, key/licensing/updater access, and the outbound request in `check_ai_connection` (which
  hits an attacker-chosen host from the Rust process, bypassing the webview CSP).
- **There's no live path into a viewer window.** Viewer content renders through Svelte's escaping interpolation with no
  `{@html}`; the CSP is `script-src 'self'` with no `unsafe-inline`; images and PDFs render via `<img>` / `<embed>` on
  the `cmdr-media:` scheme, which yields no script in the app origin. Reaching IPC needs a WebKit decoder 0-day or a
  `{@html}` we introduce ourselves.
- **The guard wouldn't cover the realistic XSS surface anyway.** The `{@html}` sinks that DO exist (Ask Cmdr assistant
  markdown, error messages carrying filenames, operation-failure toasts) are all in the MAIN window, which legitimately
  needs the privileged commands.

What holds this position up, and what would overturn it:

- ❌ **Never render untrusted content through `{@html}` in a viewer or queue window.** That's the assumption the whole
  argument rests on. The general `{@html}` rules are in `apps/desktop/src/lib/error-messages/CLAUDE.md` and
  `lib/ask-cmdr/CLAUDE.md`; here it's load-bearing rather than good practice.
- **Revisit if a viewer window gains a renderer for attacker-authored markup** (HTML preview, a markdown view, an SVG
  surface, an embedded font/media decoder we drive ourselves). At that point add the guard.
- **The cheap version, if it's ever wanted**, is a denylist rather than a per-window allowlist of ~450 commands: wrap
  `specta_builder.invoke_handler()` in `lib.rs` and reject a set of privileged commands (write ops, AI keys, licensing,
  updater, `check_ai_connection`) for any window label other than `main`. One choke point, no per-command edits.
