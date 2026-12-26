# File system details

Depth and rationale. `CLAUDE.md` holds the must-knows; this is everything else. Submodule depth lives in each
submodule's own `DETAILS.md` (`volume/`); the listing engine's is `crates/cmdr-listing/DETAILS.md`, the write engine's
`crates/cmdr-operations/DETAILS.md`.

## Module map

Three submodules carry their own docs: `volume/`, `sync_status/` (the cloud badges), and `restic/` (browsing a
restic backup's snapshots: the overlay row, the parked hub, and the write guards). The leaves beside them:

- `watcher.rs`: OS-driven listing updates: the OS half (rebasing, the stat, the full-re-read decision, the `std::fs`
  fallback on `RefreshOutcome::NoVolume`, repeated at most three times while the hand-over answers `NoVolume` again
  because the read owes a re-read, `directory-deleted`) over the engine's `observe_children` and `refresh`. Its
  per-platform streams speak one `ListingChange`: `watcher/fsevents.rs` (macOS, our `cmdr-fsevent-stream` fork, with
  its own debounce window) and `watcher/notify_stream.rs` (elsewhere, `notify-debouncer-full` over inotify).
- `index_provider.rs`: the app's `VolumeProvider`, so the index never has to import `VolumeManager`. Its
  `ensure_direct_smb` is `network::smb_connect_directly::connect_directly`, with every `UpgradeResult` but `Success`
  read as a refusal. Its presence answer (`mount_identity`, `is_mounted`) reads the non-blocking mount table by
  filesystem identity (`f_fsid` on macOS, `major:minor` from `/proc/self/mountinfo` on Linux), ❌ never by root path: a
  rename moves a mounted drive's root while the drive stays mounted. `index_provider/real_image.rs` pins that on real
  APFS and HFS+ images (`crates/cmdr-index/src/indexing/host/DETAILS.md` § "The volume seam"). `mount_points` hands
  the index the same table, unfiltered (another account's mounts included), which it cuts the boot scan at. Its
  network answer is § "Local disk or not".
- `attributes_overview.rs`: the Change attributes dialog's read of the selection: the engine's `AttributesSummary` plus the owner, group, and single name the listing already holds (`get_attributes_summary`).
- `attributes_change.rs`: what the Change attributes dialog confirms as it crosses IPC (`AttributeChangeRequest`: only the touched bits, by name), turned into the engine's `AttributeChange` and `AttributesInside`.
- `archive_scratch.rs`: where an archive inside an archive is unpacked (`VolumeHost::scratch`): per instance, one
  budget across every copy (the viewer's kept-copies rule), `.cmdr-nested-*` reaped at startup.
- `backend_settings.rs`: live per-backend knobs.
- `cloud_actions.rs`: iCloud download and eviction, gated on `cmdr_fs::cloud_provider` (who owns a path, and what they
  can do).
- `google_drive/`: Drive item links, with `mirror_db.rs` as the mirror-mode fallback.
- `file_provider_actions/`: every provider's own File Provider actions in the file context menu (Dropbox, Google Drive,
  MacDroid, any provider).
- `default_app.rs`: Enter's open in the default app (§ "Default app"). `view_in_app.rs`: "View in app" (⌥F3), the View
  app of an open rule (§ "Open rules").
- `open_selection/`: Enter on several selected files, each app started once with its own (§ "Opening a selection").
- `open_with.rs`: the "Open with" candidate apps (macOS's half in `open_with_macos.rs`). `send_to/`: the apps "Open
  with" remembers (§ "Send to"). `share.rs`: the `Share` submenu's services.
- `open_rules/`: Cmdr's own per-extension rules for which app opens, views, and edits a file (§ "Open rules").
- `get_info.rs`: Finder's Get Info window, through `osascript`, refusing up front when the user has turned off Cmdr's control
  of Finder (why `osascript` and not an in-process Apple Event: its module doc).
- `packages.rs`: asks macOS (`NSURLIsPackageKey`, on its own 8 MB-stack pool) which visible dotted folders are packages
  the list doesn't know, for `enrich_packages`; local volumes only. The per-OS lookup is the `packages/platform/` seam
  (the macOS arm holds the pool, budget, and `is_package_to_macos`; Linux and Windows answer from the list alone), lined
  up with `cmdr-fs`'s `file_extension/platform/`. The rule: `crates/cmdr-fs/DETAILS.md` § "What counts as an
  extension".
- `tags.rs`: Finder tags, the pure half. `tags_io.rs`: their I/O, through the volume. `tags_journal.rs`: a tag write's operation-log entry, for undo. `terminal/`: "open terminal here" (macOS and Windows). `text_editor/`: which app F4 opens a file in (wire
  types; each OS's list and launch in `text_editor/platform/`).

## Local disk or not (`filesystem_kind.rs`)

`MountFacts::is_network` (the index's walker choice, in `index_provider.rs`) and `path_is_on_network_mount` (a watch's
`WatchCoverage`), both beside the probe in `crates/cmdr-local/src/filesystem_kind.rs`, share one predicate, `cmdr_fs::filesystem_kind::mount_is_local_disk`, over a single probe (`filesystem_kind::probe_mount_for_path`: `statfs` on macOS,
`/proc/mounts` on Linux) that returns the fs type AND the mount source. A mount is local only if its source is a block
device (`/dev/…`: disks, partitions, attached disk images) or its type is a known local disk type that needn't have a
device source (`zfs`, `overlay`, `tmpfs`, …). Everything else is "network": shares, FUSE, cloud mounts (`pcloudfs`,
rclone and sshfs over `macfuse`/`osxfuse`), and a mount the probe couldn't resolve.

- **Decision: an allowlist of local, not a denylist of network.** Why: a miss in the allowlist walks a local disk with
  the network walker (slower, safe), while a miss in a denylist (`pcloudfs`, a new FSKit type, FUSE-T posing as `nfs`)
  crawls a remote tree at local-walker speed. That's what a pCloud mount did to a search scoped into it.
- **Decision: watch coverage follows the same answer.** A FUSE or cloud mount's other writers never reach FSEvents, so
  `ThisMachineOnly` is the true answer there too.
- **Consequence:** a FUSE mount under `/Volumes` indexes through the network (trait) walker, never the local one.
- ❌ **Don't trust `MNT_LOCAL`**: Xcode's `devicefs` is flagged local.
- ❌ **Don't widen `volumes::is_network_fs_type` instead**: it also picks the volume-ID derivation, so changing it
  re-IDs existing FUSE volumes and orphans their tabs, `lastUsedPaths`, and index DBs.
- Evidence: exFAT, FAT, and HFS+ disk images report `exfat`, `msdos`, and `hfs` from `/dev/diskNs1` sources (verified
  on macOS 26, `hdiutil attach -nobrowse`, 2026-09-30).

## What `mod.rs` is for

`mod.rs` is a facade: it re-exports the listing, write-operation, volume, and watcher surfaces upward, and it owns
startup wiring that legitimately needs to know every backend (`init_volume_manager`, `register_discovered_volumes`,
the SMB-concurrency setting).

What it deliberately does NOT own is the volume registry itself. The singleton and `get_volume_manager()` live in
`volume_registry.rs`, and call sites import them from there. Reasons, and why a `pub use` shim back into this module is
the thing to resist: `crates/cmdr-volumes/src/registry/DETAILS.md` § "Key decisions".

## Hiding transient scratch (`cmdr_fs::staging`)

Every write lands on a `.cmdr-tmp-*` sibling and takes its real name by a rename, so a copy makes files appear under
names the user didn't create for as long as it takes to write them. The 2026-07-31 incident's visible tail was one of
those left in the pane after an otherwise successful 768-file copy: the SMB watcher won the race against the rename, and
its batched add landed after the rename event that would have cleared it.

**Read-path, not watcher.** Filtering where the frontend asks for a range (`CachedListing::rows`) rather than where the
cache is filled is what makes the fix safe. The cache stays the truth; read boundaries reconcile scratch visibility
through the revisioned projection (`crates/cmdr-listing/DETAILS.md` § "Diff event coalescing"). Filtering the watcher instead inverts the bug into a worse one:
a full listing shows the temp, the watcher skips the removal that would clear it, and the pane keeps an entry pointing
at nothing. The `.sb-` filter lived in `crates/cmdr-smb/src/volume/watcher.rs` from 2026-04-10 to 2026-08-01 and had exactly that ghost — its
`continue` sat above the `match action`, so it skipped `Removed` too.

**Re-testing scratch does not require re-deriving every row on every fetch.** Cached row maps and the scratch-candidate
gate keep ordinary directory reads constant-time; `crates/cmdr-listing/DETAILS.md` § "Row numbers" explains their split.

**Other apps' scratch hides by NAME, and that's a different rule on purpose.** macOS safe-save writes
`file.txt.sb-<uuid>` next to the original on every save (TextEdit, Preview, anything on `NSDocument`). There's no
ownership signal available for a file another process is writing and no way to tell a live one from an abandoned one, so
`advanced.showSafeSaveFiles` is a plain name filter over every drive. That coarseness is acceptable only because the
files aren't ours: an abandoned `.sb-` says something about TextEdit's day, not about a Cmdr bug, so nothing diagnostic
is lost by not surfacing it. It defaults to ON (shown), where Cmdr's own defaults to hidden — hiding another app's files
by name is a bigger claim to make on someone's behalf than hiding our own.

**Ownership, not name.** A scratch file a live operation owns is noise; one nobody owns is a leftover from an
interrupted transfer, and hiding that misreports what's on disk. The mint, the in-flight registry, and why the RAII
guard needs a liveness token behind it all live in `crates/cmdr-fs/src/staging.rs`, so a backend crate can stage a write
without reaching into the app; `staging.rs` re-exports them and adds only the two visibility settings.

**Three shapes, one rule.** Cmdr's scratch is the two file markers (`.cmdr-tmp-`, `.cmdr-temp-`) plus a
cross-filesystem move's staging DIRECTORY (`.cmdr-staging-<op>`), which sits in the destination the user is watching for
the length of the move. `cmdr_fs::staging::is_cmdr_scratch_name` is the union the gate asks, and the directory
registers through the same `StagingTemp` mint, so it hides and un-hides by ownership like everything else. ❗ The
union is the LISTING's question only: the sweep that removes one asks the strict per-kind test instead
(`crates/cmdr-operations/DETAILS.md` § "What the sweep does with each kind"), because a staging directory can hold the user's
only copy and a look-alike name must never reach a `remove_dir`.

**Which token the app hands it.** An operation's temps carry a `Weak` to `WriteOperationState`'s liveness token, dropped
by `end_liveness` wherever the operation leaves its engine's registry. ❌ Not `Arc<WriteOperationState>` reachability —
a task the driver abandoned holds one of those too, and the whole point is that its leftovers stop being hidden. A temp
minted outside any operation (the local safe-overwrite's two files) passes `None` and hides only until its function
returns.

**Known gap.** A leftover only becomes visible on the next fetch, and nothing forces one at settle. In practice
`transfer/volume/cleanup.rs::clean_abandoned_staged_writes` deletes the leftovers and that delete fires a watcher event,
so the pane updates on its own; the gap is the narrow case where the DELETE also fails. An immediate reveal would need
the volume-path to display-path mapping the name-keyed registry deliberately avoids.

**The escape hatch.** `advanced.showStagingTempFiles` (Settings > Advanced, off) shows the in-flight ones too. It's a
separate axis from `showHiddenFiles`: turning on dotfiles isn't a request to watch Cmdr's scratch.

## Cloud actions (`cloud_actions.rs`)

Wraps `FileManager.evictUbiquitousItem(at:)` and `startDownloadingUbiquitousItem(at:)` so the file context menu can
offer "Make available offline" and "Remove download". **iCloud Drive only.**

`NSFileProviderManager`'s host-side methods looked like the cross-provider API but are reserved for the app that
*bundles* the File Provider extension (Dropbox.app for Dropbox, and so on); a third-party app gets
`NSFileProviderErrorProviderNotFound` ("The application cannot be used right now") on the enumerate / evict / download
calls. The `FileManager` ubiquity APIs route through iCloud's separate code path and accept any URL inside an iCloud
container, so the menu items are offered only for paths under `~/Library/Mobile Documents/com~apple~CloudDocs/`.
`is_in_icloud_drive` gates them, by asking `CloudProvider::supports_eviction` rather than re-deriving the path rule. The
module-doc comment in `cloud_actions.rs` has the full story.

## Cloud providers (`cmdr_fs::cloud_provider`)

`crates/cmdr-fs/src/cloud_provider.rs` is the one source of truth for "is this path in a cloud folder, and whose?", shared by the volume switcher (which wants a
display name and a stable volume ID) and the file context menu (which wants to know what the provider can do).
`locate(home, path)` is pure, so it's cheap on every navigation and unit-testable without a real cloud folder;
`crates/cmdr-volumes/src/discovery/platform/macos/cloud.rs` is a thin adapter over it, and takes every drive's ID and name from it.

`supports_eviction()` is the point of the enum: it states once that the eviction pair is iCloud's alone, so a provider
added later can't silently inherit actions it can't perform.

**It sees Google Drive's stream mode only.** Drive for desktop runs in one of two modes. In *stream* mode it lives under
`~/Library/CloudStorage/GoogleDrive-<account>/`. In *mirror* mode the files are ordinary local files in a folder the
user picks (`~/My Drive` by default), indistinguishable from any other directory by path. So a `None` from `locate` does
not prove a path is outside Google Drive.

## File Provider actions (`file_provider_actions/`)

Every custom action a File Provider extension declares, shown in the file context menu as one flat group below Cmdr's
own cloud items, in the provider's order and words, the way Finder shows them. Dropbox 270.3.3261 declares 25, Google
Drive for desktop 130.0 declares 22, MacDroid 2.10 declares seven, and iCloud Drive none. `objc.rs`'s header carries the
private mechanism and its evidence, `mod.rs`'s header the gate, and `declarations.rs` the pure rules.

- **Finder's rules, evaluated in-process.** Each `NSExtensionFileProviderActionActivationRule` is an `NSPredicate` over
  `{fileproviderItems, domainUserInfo}`: the selection's `FPItem`s and the domain's live user info. That matched
  `fileproviderctl evaluate` exactly on a Dropbox file, a Dropbox folder, a file-plus-folder selection, and a streamed
  Drive folder (verified on macOS 26.6.2, private-API probe, 2026-09-12). Dropbox mirrors its own "Right-click actions"
  settings into `domainUserInfo`, so following the rules also follows the user's Dropbox choices.
- **The pre-gate is the domains' storage roots.** A cached registry (`providerDomainsWithError:`, 2.4 ms for four
  domains, refreshed on a thread of its own at most every 30 s) holds each acting domain's `storageURLs`. A row under no
  root never reaches File Provider, so a plain local right-click pays a lock read and at most two `readlink`s, and a
  hung `fileproviderd` can't slow it down. The roots come from File Provider itself, so a domain on an external volume
  or a provider installed later needs no path table. A symlink in the top two levels of home (`~/Dropbox`) is followed
  once; nothing past a link that points elsewhere is read.
- **Then a bounded fetch.** Every row resolves concurrently (`fetchItemForURL:`), then the domain's user info
  (`fetchProviderDomainWithID:`), all inside a 1 s budget on the menu's fact pool (`../menu/context_menu_facts.rs`; the
  menu doesn't wait on it, and a late offer fills in while it's open). Measured 12–23 ms for one
  row and 51 ms for 20 (same probe). All rows in one domain, or no group; past 100 rows, no group.
- **Identifiers repeat** (Drive declares `ACTION_SHARE` three times, each with its own rule and label), so menu IDs are
  `fp-action:<index>` into the offer `MenuContext` keeps, and a click runs exactly the evaluated action on exactly the
  evaluated rows (`../menu/file_provider_items.rs`).
- **Labels are the provider's.** `NSExtensionFileProviderActionName` is a key into the extension's
  `Localizable.strings`. `NSBundle` picks the localization for Cmdr's UI language, then English, then the raw key.
  Label tables and parsed rules are cached per bundle and version.
- **Cmdr hides its duplicates by name** (`declarations.rs`'s `HIDDEN_BY_CMDR`): Drive's open, copy-link, and Gemini
  actions, since Cmdr's own Drive items do the same and also work in mirror mode.
- **Mirror-mode Drive can't have Drive's actions.** A mirrored file isn't a File Provider item, and Drive's Finder menu
  there comes from a Finder Sync extension that only Finder can host.
- **Private API, so it fails closed**: runtime class and selector checks, `objc2::exception::catch` around every call,
  and bounded waits. The operation's completion block goes unused, since its signature is private.
- **Every block handed to File Provider needs a type signature** (`RcBlock::with_encoding`, never `RcBlock::new`). File
  Provider wraps completion handlers through `_Block_signature`, and a block without one becomes a nil handler inside
  File Provider that crashes the app when the reply arrives. The ignored real-item tests in `mod.rs`
  (`CMDR_DRIVE_STREAM_ITEM`, `CMDR_DROPBOX_FILE` / `CMDR_DROPBOX_FOLDER`) cover the late-reply case against real items.

## Google Drive links (`google_drive/`)

Backs "Open in Google Drive", "Copy Google Drive link", and "Ask Gemini". Drive registers no URL scheme (no
`CFBundleURLTypes`, no `NSServices` in its `Info.plist`), so these build web URLs, which also work in mirror mode.
Drive's own File Provider actions, Share among them, come through `file_provider_actions/` (§ "File Provider
actions"), which leaves out Drive's `ACTION_OPEN`, `ACTION_COPY_LINK`, and `ACTION_OPEN_GEMINI_WEB` because these three
items already do their jobs.

**One resolution, every URL.** `item_links()` resolves the item ONCE into a private `ResolvedItem` (id + kind +
resource key) and formats each URL from it, so a context menu never pays two xattr reads or two SQLite round-trips for
the same file. The public answer is a `DriveItemLinks { view_url, gemini_url }`, and `None` still means "not a Drive
item, offer nothing".

- `view_url` is the item's own page, in the shape its kind takes (see `mod.rs` for the per-kind table). A resource key,
  which only items shared through a resource-key link carry, qualifies this URL alone.
- `gemini_url` is `https://drive.google.com/drive/ai?di=<id>`, captured from the `Ask Gemini` entry in Drive for
  desktop's own Finder menu (2026-09-09) beside its `Open with Google Drive` link, which resolved the same id. It's
  `None` for folders: `?di=` names a document, and Drive's own menu leaves the action out there too. No resource key
  rides along, because Drive's own link carries none.

**Gotcha: our `Ask Gemini` shows for every resolvable Drive FILE, Drive's own shows for fewer.** Drive gates its Finder
entry on an account flag (`domainUserInfo.CONTEXT_MENU_OPEN_GEMINI_WEB`) that lives inside its own process and no API
exposes. On an account without Gemini, ours opens a Drive page saying so. Accepted deliberately (2026-09-09): a link
that occasionally lands on an explanation beats hiding the action from everyone who does have it.

**Three ID sources, in this order** — cheapest and most certain first, and the first one to answer wins:

1. **Google-native stubs** (`.gdoc`, `.gsheet`, `.gslides`, `.gform`, …) are small JSON files carrying `doc_id`. They
   work in BOTH Drive modes, and they're first because a native doc's canonical URL is on `docs.google.com`, which the
   bare ID can't tell us. They carry `resource_key` (empty unless the item is shared through a resource-key link) and
   the account `email`; there is **no** `url` field, so the URL has to be built.
2. **The `com.google.drivefs.item-id#S` xattr.** The `#S` suffix is macOS's File Provider syncable-attribute marker and
   part of the name: a `getxattr` for the bare name finds nothing.
3. **Drive's mirror-mode metadata databases** (`google_drive/mirror_db.rs`), the only source that answers for an
   ordinary mirrored file. Its own module header carries the mechanism, the schema, and the fail-closed rules; the
   section below is what a reader needs before touching it.

**Gotcha: the xattr exists in stream mode only.** Verified 2026-09-07 with `xattr -r -l`: present throughout
`~/Library/CloudStorage/GoogleDrive-…` on files AND directories, absent on every file in a mirrored `~/My Drive`. A
stream-mode `.gdoc` carries both sources, holding the identical ID. That's why nothing here gates on a path prefix: the
menu offers its items when an ID resolves, which is self-validating in every Drive setup.

### Mirror mode: resolving through Drive's own databases

A mirrored file is an ordinary local file. No xattr, and `NSFileProviderManager.getIdentifierForUserVisibleFile` answers
"the file doesn't exist" for both `~/My Drive/…` and the `~/Library/CloudStorage/GoogleDrive-…/My Drive/…` symlink that
points at it, while correctly answering `dbitem:17720` for a Dropbox file (verified 2026-09-08). Finder shows Drive
actions there through a Finder Sync extension (`com.google.drivefs.finderhelper.findersync`), which only Finder can
host. So the databases are the only route, and Drive keeps a **pair** of them per account in
`~/Library/Application Support/Google/DriveFS/<account-id>/` (a numeric directory we enumerate, never hardcode):
`mirror_sqlite.db` maps the local tree, `mirror_metadata_sqlite.db` maps a `stable_id` to the Drive item.

**❗ The mirror pair's `stable_id` space is NOT the stream-mode one.** The same file was `330816` in
`mirror_metadata_sqlite.db` and `324388` in the `metadata_sqlite_db` sitting beside it (verified on Drive for desktop
130.0, macOS 26.6.2, 2026-09-09). Reading a mirror id out of the stream-mode database silently hands back a different
file.

**❌ Never resolve by name.** `local_filename` repeats (`_archive` three times in a real 3,268-row mirror) and carries no
index of its own. Resolution is: walk UP the path until an ancestor's inode is a mirror root's (inodes rather than a path
prefix, so both spellings of a mirrored path work), then walk back DOWN one indexed
`UNIQUE (parent_local_stable_id, local_filename)` lookup per component, then **prove it** — the row we land on must
carry the inode the file actually has. A stale row describing the previous file at that path fails the proof.

**Fail closed at every step.** A missing or locked database, a changed schema, a trashed or tombstoned row, an
unresolvable shortcut, an inode mismatch: all produce no menu item, which is exactly what these files got before. The
downside of every failure is bounded at "no worse than not trying"; a wrong link would not be.

**Read-only, forever.** `open_read_only` is the only door (`desktop-rust-sqlite-open-direct` enforces the factory). A
read-only WAL reader does touch the `-shm` sidecar to register a read mark — WAL index bookkeeping, not database
content, and it can't block Drive's writer. `?immutable=1` would avoid even that but ignores the WAL, and the WAL held
222 MB against a 220 MB database here, so it would answer from last month.

**Cost** (measured 2026-09-09 on the real 3,268-item mirror, debug build): 12 µs for a path outside Drive, 0.5 ms for
one inside it, 9.8 ms on the first call of a 30-second window, which is when the account scan runs. The account and root
scan is cached for that window precisely so an ordinary right-click anywhere doesn't open a multi-megabyte SQLite
database to learn nothing.

**Shared drives** need nothing special: a mirrored one is another root row and its files take the same
`drive.google.com/file/d/<id>/view` shape. **Shortcuts** resolve one hop through `shortcut_details` to their target, so
the link opens the file the pane shows rather than the pointer; a shortcut to a shortcut, or one whose target row is
gone, resolves to nothing.

**URL shapes** are each item's `viewUrl` as Google's own Drive API returns it, checked against real items (2026-09-07),
not copied from documentation:

- binary file → `https://drive.google.com/file/d/<id>/view`
- folder → `https://drive.google.com/drive/folders/<id>`
- Doc / Sheet / Slides / Form → `https://docs.google.com/{document,spreadsheets,presentation,forms}/d/<id>/edit`

A Google-native type with no verified editor path (`.gdraw` and friends) falls back to Drive's type-agnostic
`https://drive.google.com/open?id=<id>` resolver rather than an invented editor segment.

**What we deliberately don't offer.** Drive's pin-offline toggle and its Share sheet are File Provider custom actions
reserved for the app that bundles the extension, so the eviction pair stays iCloud-only. Sync status, by contrast, is
already provider-agnostic: a streamed Drive file carries `SF_DATALESS` like any other stub (verified 2026-09-07 with
`stat -f %Sf`), so `sync_status/` answers for Drive without changes.

## Open with (`open_with.rs`)

- `URLsForApplicationsToOpenURL:` produces candidate apps, with multi-selection intersection across the selected files.
  It's macOS 12+, above the bundle's 10.15 floor, so `fetch_candidates_for_path` gates on
  `crate::platform::macos_at_least(12, 0)` and drops to `URLForApplicationToOpenURL:` (macOS 10.10) below that. Catalina
  and Big Sur therefore see only the OS default app in the menu, which is a shorter list rather than a crash: an
  unrecognized selector would raise `NSInvalidArgumentException` and abort the process. The `allowed-newer-selector`
  marker on the call is what tells `desktop-rust-macos-availability` the gate exists (it reads lines, not control
  flow).
- A session cache keyed by `CacheKey` avoids repeated lookups: a file's lowercased extension, or `Folder` for every
  plain folder; it subscribes to `NSWorkspace.didLaunchApplicationNotification` / `didTerminateApplicationNotification`
  for invalidation (per the "Subscribe, don't poll" principle; the TTL is a fallback only).
- **Folders and mixed selections (#772).** A folder is asked about at its own path (`URLsForApplicationsToOpenURL:` on
  the real folder answers the apps declaring folders, Finder first as the default), and a selection of files and
  folders gets the intersection like any other. Each row's kind (`row_kind`, on the query's 8 MB thread) is a `stat`
  plus, for a folder with a dot in its name, `NSURLIsPackageKey` (`packages::is_package_to_the_os`): a package
  (`.rtfd`, `.app`, `.photoslibrary`) is an item macOS shows as a file, so it keeps its extension's key and opens like
  one. Every plain folder shares the `Folder` key: their lists don't depend on the name. `OpenWithMenu` carries the
  answer to the menu with `rows_hold_a_folder`; a folder in the rows offers no "Cmdr rule for .ext files" (a rule opens
  files by extension). A folder only a route serves (inside an archive) gets no Open with at all
  (`menu/DETAILS.md`, the "Open with on a folder" entry), since `open_with_extract` copies files, never folders.
  Windows is unchanged: File Explorer offers no Open with for a folder.
- `open_paths_with` launches with a single multi-URL
  `openURLs:withApplicationAtURL:configuration:completionHandler:` call.
- `pick_app_via_open_panel` shows an `NSOpenPanel` filtered to `.app` bundles for the "Open with → Other…" entry. Its
  title and message are `menu_t` strings; `OpenPanelFor` picks "the selected files" or "the selected items" (a folder
  is among them). Settings' rule editor asks for files.
  It makes the panel with a raw `msg_send!` returning `Option`, because `+openPanel` CAN return nil and the typed
  binding panics on it (CRASH-6AUVK, 0.62.0 on macOS 27.0.1, 2026-12-05: the running app's bundle had been replaced by
  an update). Nil reads as a cancel plus one `warn` line, and is recorded (`native_picker::note_panel_refused`) so the
  caller says a restart fixes it (CRASH-466RV: otherwise the picker silently never appeared).
  `apps/desktop/src-tauri/src/native_picker.rs` is the one place every picker, ours and `rfd`'s, tells a refusal from a cancel.
- Worker threads use 8 MB stacks (FileProvider XPC depth), per the gotcha in `CLAUDE.md`.
- **App names are what Finder shows.** `read_app_display_name` asks `NSFileManager` `displayNameAtPath:` (macOS 10.0)
  and trims a trailing `.app`, which stays when Finder's "Show all filename extensions" is on. The plist's
  `CFBundleDisplayName` / `CFBundleName` are only the fallback for a path with no bundle to ask about, because they
  aren't what people read: VS Code's plist says `Code`, while Finder, Spotlight, and the Dock say "Visual Studio Code"
  (verified on macOS 26.6.2 with VS Code 1.137.0, compiled probe, 2026-09-11). The terminal row, the text editor row,
  and the file-viewer row in `reveal/` name apps through it too.

### Open with on Windows (`open_with_windows.rs`)

- **The list is File Explorer's**: `SHAssocEnumHandlers(".ext", ASSOC_FILTER_RECOMMENDED)` through
  `shell_handlers_windows.rs`, each handler named by `IAssocHandler::GetUIName` and drawn from `GetIconLocation`
  (a classic `file,index` through `SHDefExtractIconW`, a packaged app's `@{…}` resource through `SHLoadIndirectString`
  to its PNG; `../icons/platform/windows/shell_image.rs::app_icon_at`).
- **A candidate's `bundle_id` and `app_path` both carry the handler's id** (`GetName`: a program path for a classic
  app, an app id for a packaged one), which is what a pick names and `open_paths_with` finds the handler by again.
  ❌ Never treat that `app_path` as a file.
- **The default is marked only when Windows says which it is**: `AssocQueryStringW`'s `ASSOCSTR_EXECUTABLE` matched
  against a classic handler's id, else `ASSOCSTR_FRIENDLYAPPNAME` against the names (a packaged app's id is no path).
  The rule is `crates/cmdr-os-shell/src/platform/windows_assoc_rules.rs`, pure, tested on every OS. No match marks nothing, rather than
  calling the Shell's first entry the default.
- **The launch is `IAssocHandler::Invoke` on one data object** over the items' pinned ID lists
  (`SHCreateShellItemArrayFromIDLists`, then `BHID_DataObject`), as File Explorer hands them over: ❌ no command line
  is built from a path. The paths cross through the plain-spelling rules first (`crates/cmdr-os-shell/src/platform/windows_shell_path.rs`);
  a refusal launches nothing and the main window toasts Enter's own words (`OpenWithNoPlainPath`).
- **"Other…" is Windows' "Choose another app"**: `SHOpenWithDialog` with `OAIF_EXEC | OAIF_ALLOW_REGISTRATION |
  OAIF_REGISTER_EXT`, over the main window, on its own Shell thread, which opens the file itself. It takes one file,
  so a multi-selection hands it the first. Rows only a route serves (an archive's insides) don't offer it: the dialog
  needs the file itself, and a refused copy would have no app to name.
- **A per-extension cache, two minutes**, icons included: the Shell has no "the set of apps changed" signal to subscribe
  to, and the in-page menu waits for the list (at most 1.5 s, `commands/menu_in_page.rs`).
- Both the list and the launch run on their own 8 MB threads in an apartment (`crates/cmdr-os-shell/src/platform/windows/apartment.rs`); the
  launch is fire-and-forget and logs its answer, a dismissed dialog quietly. After `Invoke` or the dialog the thread
  serves its apartment's messages for `shell::HANDOFF_LINGER` (3 s) before leaving: neither has a `SEE_MASK_NOASYNC`,
  and a DDE or asynchronous handler takes the files through those messages.
- **A broken lookup is not "no apps"**: `shell_handlers_windows::handlers` answers a typed refusal, so the menu caches
  nothing and asks again next time, and F4 never reads it as "the chosen editor is gone".
- **"Choose another app" isn't offered over a program, script, or shortcut** (`windows_assoc_rules::runs_when_opened`:
  the default `PATHEXT`, `.ps1`, `.msi`, `.lnk`, `.scr`, `.reg`, …): its "Always use this app" would re-associate a
  type Windows runs.
- **A handler's icon is read only from a local location** (`place.rs`'s rule); one on a share gets Windows' generic
  program icon, so a right-click never reaches a server for an icon.

## Send to (`send_to/`)

"Open with"'s remembered apps (#772): the apps a person handed a folder or a mixed selection to, or picked with
"Other…", listed first in the submenu next time, for folders too. Finder has no such list; Total Commander's "Send to"
is the inspiration. macOS only in practice: the store and its commands are on every OS (like the open rules), but only
macOS's menu remembers, and Settings' card hides behind `openWithRules`.

- **Backend-owned**, like the open rules and for the same reason: the menu that reads and writes it is Rust's. The file
  is `send-to-apps.json`, `{ "version": 1, "apps": [{ "app": RuleApp, "lastUsed": <Unix seconds> }] }`, read on first
  use, cached, written temp+rename through `state_recovery` (`StateFile::SendToApps`; a file that won't parse, or
  carries another version, is set aside and the person told once). A hand edit that repeats an app or runs past five is
  tidied on read with a log line.
- **The list rules** (`list.rs`, tested on every OS): at most five, most recently used first; the same app (bundle id,
  case-insensitively, when both have one, else the path: `open_rules::rules::same_app`) never twice, and a reuse moves
  it up with the fresher path and name. A pick noted late never goes above a newer one (`note_used` places by
  `lastUsed`).
- **Found by bundle id first**, like a rule's app (§ "Open rules"): the id follows an app an update moved, so an app
  remembered at `~/Downloads/Foo.app` may later open `/Applications/Foo.app` once LaunchServices knows that copy. The
  saved path is the fallback for a bundle with no id, or a copy LaunchServices doesn't list.
- **What joins it** (`remember.rs`, tested on every OS): a pick from "Send to" or "Other…" always, and a listed app only
  when a row is a folder; a package counts as a file (macOS shows it as one). A listed app picked for files alone stays
  out: its type's list already offers it, and the list stays short for what it's for. Only a pick that launched (or
  started its copy) is remembered. The menu queues each pick with the time it was made, and one thread notes them in
  that order (`menu/open_with/platform/macos_send_to.rs`), so two quick picks end with the second first.
- **Removal is by identity**: `send_to_remove(app)` matches the app as above, and one already gone is
  `SendToRefusal::NotListed`, so a double-click, or a list a menu pick reordered while Settings was open, can't take
  another app.
- **Revisions**: the store counts its changes this session, and every answer (`send_to_list`, `send_to_remove`) and
  every `send-to-changed` is a `SendToList` with that revision and a build number (`seq`). An answer and an event can
  arrive in either order, so a window keeps the highest revision it has seen, and at the same revision the highest
  `seq` (a late lookup's list is the same revision, checked).
- **The stall guard**: finding an app is a LaunchServices lookup plus a `stat`, and an app saved on a mount that stopped
  answering can hang either. LaunchServices' answer is checked against `counts_as_on_this_disk` before any `stat`, so a
  copy on `/Volumes/…` or in the Trash is passed over without touching the disk (the open rules gain this too). A saved
  path is still `stat`ed, since a copy on another disk is a deliberate fallback; that's what `lookup.rs` bounds: each
  lookup runs on its own thread, at most one at a time, cached per list revision and set of installed apps
  (`apps_changed_generation`, 30 minutes at most).
- **Stale while it revalidates** (`lookup.rs`' `Answer`): once any lookup has landed, no caller goes without. A caller
  that finds another lookup out (an app launched mid-right-click moved the key, or a lookup sits on a dead mount) gets
  the last answer as `Answer::Stale` at once, one whose own lookup runs past its budget gets it then, and the fresh
  answer serves the next call. A new key
  still waits up to the budget first, so the right-click after a pick shows the new order (a cold five-app lookup took
  50–85 ms against the menu's 250 ms, measured on David's laptop, 2026-12-15. The menu draws a stale list as is; Settings lays
  it over the current entries (`host::carried_over`: a removed app stays gone, a new one reads not checked yet).
  Only the very first lookup can leave a caller with `Answer::Pending`: the menu then shows no remembered apps, and
  Settings shows each as not checked yet (`SendToAppStatus::NotCheckedYet`, never "isn't installed": nothing is
  known).
- **Settings corrects itself**: a Settings read that got a stale or no answer asked the lookup to call back
  (`Lookup::get_or_call_back`), so when it lands `host.rs` re-reads and sends `send-to-changed`, nothing polls. At the
  same revision the card keeps the higher `seq`, so a slow command answer can't undo the correction.
- **What the menu draws**: the entries the lookup finds, above the candidates and without repeating one
  (`menu/DETAILS.md`, the "Open with on a folder" entry). A gone app is left out of the menu and shown as missing in
  Settings, never dropped from the file: it comes back with its disk.
- **Settings** lists and removes (`send_to_list`, `send_to_remove`) on a card titled "Remembered apps": the UI's name
  for the list, while the code keeps "Send to". There's no Add: an app joins from the menu.

## Default app (`default_app.rs`)

- `open_path` (the command) passes straight through to `open_with_default_app(path, volume_id)`. `volume_id` is the
  volume the ROW lives on; a registered one answering `paths_are_os_visible() == false` refuses with `NotOnThisMac`
  before anything launches. That's the direct SMB share whose macOS mount went away: smb2 keeps browsing, the rows keep
  their `/Volumes/…` paths, and nothing lives there. The frontend can't see it (a stranded volume has no switcher row,
  so it classifies as `local`), which is why the check is here. An unregistered id (the search-results snapshot, a
  favorite) skips it.
- Then it runs `open` (`xdg-open` on Linux) to its exit under `cmdr_os_shell::subprocess::output_within` (15 s), off the IPC
  thread. A non-zero exit is `NotOpened { exit_code }`: `open` exits 1 for a missing file and for one no app takes
  alike (verified on macOS 27.0, `open /nonexistent…` in `default_app_test.rs`, 2026-11-03). ❌ Never read its stderr
  to tell them apart: the wording is the OS's. A spawn failure is `LaunchRefused { errno }`, the deadline `TimedOut`.
- Why it waits: a spawned-and-forgotten `open` hides every refusal, and Enter on a stranded share did nothing at all
  (ERR-NHM5T).
- Windows has no opener program: `ShellExecuteExW`'s default verb (`crates/cmdr-os-shell/src/platform/windows/shell.rs::open_with_default_app`,
  called by the Windows `launch` in `default_app.rs`) runs on its own 8 MB thread in a COM apartment (`on_shell_thread`,
  which logs an answer that lands after the deadline), under the same 15 s deadline, with `SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI`. The item is pinned ONCE as an ID list
  (`SHParseDisplayName`, then `SEE_MASK_INVOKEIDLIST`): a path handed on as text gets searched, so an extensionless
  `report` that vanished could start `report.exe` beside it. It starts in the item's own folder (`lpDirectory`), as
  File Explorer does, so a `.bat` or `.exe` doesn't run in Cmdr's working folder. The Win32 error code is
  `NotOpened.exit_code`; `ERROR_CANCELLED` (a cancelled UAC prompt, a dismissed picker) is `Cancelled`, which the
  frontend leaves quiet. A file no app is set to open (`ERROR_NO_ASSOCIATION`) gets the `openas` verb on the same ID
  list, so Windows' "How do you want to open this file?" picker appears, as in File Explorer. The path goes over in its PLAIN
  spelling (`crates/cmdr-os-shell/src/platform/windows_shell_path.rs`): an app handed the file reads it the Win32 way, so a path with no faithful
  plain form (past 259 units, a name ending in a dot or space, a device name like `CON`) is refused as `NoPlainPath`
  before anything launches, ❌ never sent verbatim or with `\\?\` stripped. The same check backs "Show in File
  Explorer" (`../commands/file_actions/platform/windows.rs`).
- "Open with" (`menu/open_with/mod.rs::launch_with`) asks the same question through `listing_paths_reach_other_apps`, since
  the menu knows the pane's listing, not its volume, and announces a refusal as `OpenWithNotOnThisMac`. Rows that need
  extraction (an archive's insides, a `.git` snapshot, a backup) skip it: the copy is what the app opens.
- The `playwright-e2e` build asks the volume the same way, then records into `crate::open_mock` instead of launching.

## Opening a selection (`open_selection/`)

`open_selection(paths, volume_id)` opens several files of one pane, in its order, each app started once with its files
(#2192). It never refuses as a whole: `OpenSelectionReport` names every file that stayed closed and why
(`StayedClosed`), and the frontend words it as one message. The frontend decides whether a selection comes here at all
(`apps/desktop/src/lib/file-explorer/pane/DETAILS.md` § "Enter on a selection").

- **Plan, then launch.** `plan.rs` is pure over the `Desktop` trait: per file, is it still there, which open rule names
  it, which app is its default, would opening it run it. Files with one app become one group, in the order of each
  app's first file. Only then does anything start, so a slow lookup can't start an app twice. The plan runs under 15 s
  plus 100 ms a file; past it nothing opens.
- **The open rules hold as for one file** (§ "Open rules"): a rule's app comes first, shares a launch with the files
  that go to it by default, and when it's gone its files stay closed (`RuleAppMissing`) while the rest open. ❌ Never the
  default app in its place.
- **A program never starts from here** (`programs.rs` and `open_selection/platform/windows_programs.rs`, pure): one
  started by a slip is one thing, twenty are another, and each has its own Gatekeeper, SmartScreen, or UAC question. On
  macOS that includes anything whose app runs what it's handed (a terminal for an executable with no extension or a
  `.command`, Python Launcher for a `.py`), and on Windows a script whose default app is its script host (`.js` with
  `wscript.exe`), while the same script set to open in an editor is a document. An open rule makes a script a document
  too, unless its app is a terminal.
  - **A link counts as what it leads to** (`Desktop::link_target`): a symbolic link, or a Finder alias, can be called
    anything, and the OS follows it.
  - **On Linux a file only `xdg-open` can place is looked at** (`xdg_mime::holds_a_program`), since it goes by content
    there: an AppImage called `Editor-2.1` would start.
- **A file that only lives in the cloud** is looked at, ❌ never read, by the plan (a `stat`, LaunchServices' metadata);
  the app that opens it brings it down, as for one file. Linux reads the first 4 KB of a file whose name says nothing
  about its type.
- **At most four launches wait at once**, in order, each under Enter's 15 s deadline.
- **macOS**: LaunchServices is asked per FILE (`URLForApplicationToOpenURL:`), ❌ never per extension, because Get
  Info's "Open with" can give one file its own app, then `open -a <app> <files…>`. One `open` carries at most 512 KB of
  paths (macOS takes 1 MB of arguments and environment); a second one brings the rest to the app now running. Its exit
  code answers for the whole group.
- **Windows**: the type's default handler (`shell_handlers_windows::type_default`), then one `IAssocHandler::Invoke` on a data object of
  all the files, as "Open with" does. An app registered for one file at a time is started once per file by the Shell,
  as File Explorer does. A default no handler stands for goes through the default verb, file by file. A type with no app
  is reported: the "How do you want to open this file?" picker, which Enter shows for one file, would come up once per
  file. A path with no plain spelling is found while planning, or it would hold back its whole group.
- **Linux**: `xdg-open` takes one file, so the app's own desktop entry is started
  (`crates/cmdr-os-shell/src/platform/xdg_mime/exec_line.rs`): once with every file for `%F` or `%U`, once per file for
  `%f` or `%u`, as the Desktop Entry spec has it. The default app is remembered per MIME type, ❌ never per extension:
  `a.tar.gz` and `a.gz` are two types. What no command here can start (`Terminal=true`, D-Bus only, no app the globs
  know, a `%f` inside a quoted argument, where `sh -c` would read a file's name as code) goes to `xdg-open` file by
  file, and so does an app's only file, so the desktop's opener keeps the last word. A started app that quits right away isn't noticed: nothing waits for it.
- The `playwright-e2e` build plans for real, then records each file in `crate::open_mock`.

## Open rules (`open_rules/`)

Cmdr's own "open with this app" list (#729, Total Commander's internal associations): each rule names extensions and
up to three apps, at least one, a `RuleRole` each (#2093), and they win over LaunchServices' default:

- **Open**: Enter, double-click, the context menu's Open, MCP's `open_under_cursor` (all `open_with_default_app`), and
  the "Opening in …" name. With no Open app, the default app.
- **View**: "View in app" (⌥F3, `view_in_app.rs`). With no View app, `noViewRule`, and the frontend runs "Open in app".
- **Edit**: F4, ⇧F4's new file, Multi-rename's name list, and theme files (all `open_in_editor`). With no Edit app, "Edit
  files in" (`behavior.textEditorApp`).

macOS only for now: the capability `openWithRules` is off on Linux (no rules) and on Windows (#729's O4, the Shell's
handlers, like § "Open with on Windows"). Everything above the `platform/` seam is portable and tested everywhere, and
the commands are registered on every OS; the Linux and Windows arms find and list no apps.

- **Backend-owned.** The rules live in Rust (`open-with-rules.json`, `store.rs`), not in the frontend's settings store,
  because the open path that follows them is Rust's (`default_app.rs`), and so is the menu's "Cmdr rule for .ext files" (#729
  O2): one owner, one lock, and Enter never waits on a webview. Settings and the menu change them through one function
  (`host::change`, with `rules.rs`' `save_rule` / `remove_rule` / `set_for_extension`), which writes and then broadcasts
  `open-rules-changed` with the whole list. "Cmdr rule for .ext files" has no IPC command: only the native menu asks it.
- **One lookup per role: `rules::app_for_extension(rules, key, role)`.** A rule with no app for the role answers as no
  rule there, so a rule meant only for F4 leaves Enter, "Opening in …", the context menu's "Open in {app}", and the "Cmdr
  rule" submenu's checkmark alone. ❌ Never hand a caller the rule to read its `open` itself: that's why the store has no
  lookup that answers a whole rule.
- **The file**: `{ "version": 2, "rules": [{ "extensions", "open", "view", "edit" }] }`, read on first use (most
  sessions never need it), cached, and written temp+rename through `state_recovery` (`StateFile::OpenWithRules`): a file
  that won't parse, or carries a newer version, is set aside and the person told once, never saved over. Version 1 had
  one `app` per rule, today's `open`: it reads up in memory with every rule kept, and the next change writes version 2,
  never the read. Going back to a Cmdr that only knows version 1 sets the version 2 file aside there, so its rules sit
  in the kept copy. A rule that parses but breaks the invariant (a hand-edited file) is tidied on read with a log line,
  not set aside: a bad value isn't a recovery. One lock covers the cache and the write, so an edit's write can't land
  after a later edit's.
- **The invariant**: no extension in two rules, no rule without extensions or without apps (`NoApp` on a save), every
  extension in `open_with::extension_cache_key`'s form (ASCII-lowercased, no dot), so a file's key matches as is.
  `rules.rs` holds it for every change, and a proptest runs random sequences of saves, removes, and "always open with"
  against it. An entry with a `.` inside (`tar.gz`) is refused: a file's key is its LAST dot's tail, so it could never
  match. `.flac`, `*.flac`, and `FLAC` are forgiven.
- **An app is its bundle id first, its saved path second** (`open_rules/platform/resolve.rs`). The id follows an app an
  update moved or renamed; the path finds a bundle with no id, or a copy LaunchServices doesn't list (one on another
  disk). An id only counts when its bundle is a folder on this computer's own disk
  (`open_with::counts_as_on_this_disk`): LaunchServices keeps answering for a deleted bundle, a backup disk's copy, and
  one in the Trash. A saved path only counts as an absolute `.app`, since `open -a` reads anything else as an app NAME
  to search for. Two rule apps are the same app by id (case-insensitively) when both carry one, else by path, which is
  how "always open with" finds a rule to join (and refreshes its Open app's path).
- **The menu changes Open alone** (`set_for_extension`). A new Open app moves the extension out of its rule with that
  rule's View and Edit apps, into the rule naming the same three apps, else into one of its own: joining on Open alone
  would hand it another rule's View and Edit. "Remove the rule" drops the Open app, and the extension stays, by the same
  move, while View or Edit is left. Every other extension keeps what it had; the proptest checks that too.
- **A missing app opens nothing.** The open answers `OpenPathError::RuleAppMissing { extension, app_name }` and the
  frontend's toast offers "Open in {the OS default app}" (`open_path_ignoring_rules`, named through `default_app_name(path, ignore_rules: true)`) and the rules page. Silently falling
  back to the default app would break the rule the person set, with no sign why. The lookup runs under a 5 s deadline
  (`RULE_APP_TIMEOUT`, a `stat` of a saved path on a dead mount); past it the answer is `TimedOut` and nothing opens,
  for the same reason. Each role has its own refusal and its own way past it: View answers the same `RuleAppMissing`,
  and "Open in app" (`open_path`) is what no View app would have done; Edit answers `OpenInEditorError::RuleAppMissing`,
  and `open_in_editor(…, ignore_rules: true)` goes on to "Edit files in". ❌ An Edit rule's missing app never resets that
  setting; only the setting's own missing editor does (§ "Text editor").
- **"View in app"** (`view_in_app.rs`, #2093) launches like Open: the same volume check, `open -a`, refusals, and E2E
  recording. A file only a route serves (inside an archive) goes to the View app as a read-only copy instead, through
  "Open with"'s own path (`menu/open_with/mod.rs::launch_on_copies`), so `opened` means the copy is on its way and the
  `open-with-*` events (toasts, the password prompt) say how it went. A folder in there answers `noViewRule`, and "Open
  in app" says why it won't open. Without a View app such a file gets "Open in app"'s refusal, ❌ not a copy: ⌥F3 is then
  exactly that command. The command hands the copy launch in, since the menu sits above this module.
- **The launch is `open -a <app> <file>`** through the same `run_opener` as the default-app open: the exit code is the
  answer, under the same 15 s deadline. The `playwright-e2e` build resolves the rule the same way, then records the file
  into `crate::open_mock` (the file only, like every other recorder).
- **The "Opening in …" toast names the rule's Open app** (`default_app_name`), or nothing when it's gone: the open's own
  refusal toast replaces it.
- **The editor's app chooser** (`apps_for_extensions`) is LaunchServices' handlers for each extension's type
  (`LSCopyAllRoleHandlersForContentType`, every role, as Finder's "Open with" lists), intersected across the
  extensions by bundle id, installed copies only, sorted by name. `isDefault` marks the app that is the default for EVERY
  extension asked about. ❌ Not `URLsForApplicationsToOpenURL:` on a made-up path: it answers zero apps (§ "Text
  editor"). An extension no app declares gets a dynamic type with no handlers, so only "Choose an app…" is offered.
- **Settings views time out whole** (`VIEWS_TIMEOUT`, 5 s): past it, every rule reads as "app not found", since the
  lookup that hangs is an app saved on a mount that stopped answering, which couldn't launch either.
- **The menu's "Cmdr rule for .ext files"** (macOS): `open_rules/platform/always.rs` holds the submenu as data (one shared extension, the
  candidates with the rule's Open app checked, "Other…", "Stop") and what an item ID means; the pick
  (`apps/desktop/src-tauri/src/menu/open_with/platform/macos_always.rs`) opens the files with the app like any "Open with" pick, saves through `host::change` with `set_for_extension`, and
  emits `open-rule-set-by-menu` for the toast. The offer is asked with the candidates, off the main thread.

## The Share submenu (`share.rs`)

The file context menu's `Share` is an inline submenu, one item per service macOS offers for the right-clicked rows, the
way Finder and Nimble Commander draw it. `enumerate_offer` enumerates, off the main thread on the menu's fact pool (it
reads each file's attributes, a round trip on a share); `arm_offer` hands the answer to the main thread, where the click
reads it; `../menu/share_submenu.rs` draws; `perform_offered` runs the pick. AirDrop, Mail, Messages, Notes, and every installed share extension come from the system; Cmdr
contributes the file URLs and the item order macOS gave it.

**Decision: hand-build it, and take the deprecation.** `NSSharingService.sharingServicesForItems:` is deprecated (macOS
13, in favour of `NSSharingServicePicker.standardShareMenuItem`) and it is still the only API that hands over the LIST.
`standardShareMenuItem` is a plain action item: `hasSubmenu=false`, `submenu=nil`, title `Share…`, action
`_performStandardShareMenuItem:`, and clicking it opens the same popover (measured on macOS 26.6.2 by interrogating the
item and popping it up for real, 2026-09-09). So there is no modern equivalent to reach for, and no availability gate to
write either: the enumeration is 10.8+. Nimble Commander, whose submenu this matches, references
`NSSharingServicePicker` nowhere and hand-builds from the same call.

**Why it stopped being a popover.** A picker can't say whether it has anything to offer before it's on screen, so a
selection macOS offers nothing for came up as a sheet holding only `Edit Extensions…`. An enumeration answers first, and
an empty answer leaves the whole `Share` item out (`file_context_menu.rs`). ⚠️ That empty case is real and reachable: a
broken symlink and a path that has since vanished both enumerate to zero, while an unreadable file, a FIFO, a device
node, and a directory all still offer services (verified on macOS 26.6.2 across those shapes, 2026-09-09).

**What we gave up with the popover**: the system sheet's `Edit Extensions…` row, which opens the Sharing pane of System
Settings. Nothing in the submenu replaces it today; a `More…` item at the bottom would, at the cost of one catalog key
in every locale.

**Items are `NSURL` file URLs.** Both calls take `NSArray *` with no element type (anything conforming to
`NSPasteboardWriting`); a file URL is what makes every service send the FILE rather than a rendering of it, and it's what
Finder hands over for the same gesture. A path that isn't valid UTF-8 is dropped from the list rather than sinking the
whole share.

**A click is routed by INDEX, and the offer is kept alive in a thread-local.** Menu ids are `share-service:<index>` into
the offer that filled the menu, and `OFFERED` holds both the `Retained<NSSharingService>` list and the very `NSArray`
they were enumerated for, so the pick performs on the items macOS vetted rather than on a re-read of the selection. The
index (not the title) is the key for the house reason: a title is macOS copy in the system language, and two extensions
may well share one. Thread-local rather than a `static` because `Retained` is neither `Send` nor `Sync`; both ends take a
`MainThreadMarker`, which is also what pins fill and read to the same thread.

**Cost on the popup path**: about 11 ms warm, ~190 ms on the first enumeration of the process while LaunchServices wakes
up (measured on macOS 26.6.2, 2026-09-09). Uncached on purpose: the enumeration is per-selection and must be fresh,
and the cold bill is the same one `compute_open_with_choices` already pays here.

**Each item's icon is the service's own `NSImage`, straight from the live offer** (`offered_image`), never drawn to
pixels: `menu/context_menu_icons.rs` copies it, sizes the copy to 16 × 16 pt, and puts it on the item through the one
door every menu image takes (`menu/DETAILS.md` § SF Symbol icons). The copy matters because the image is shared with
the system.

**Which rows may be shared at all is the FRONTEND's answer**, arriving as `PaneContextMenuFacts.canShare`. A service
needs a real file behind the URL, which rules out phones, the SMB host list, an archive's insides, and the virtual
`.git` portal, while the search-results snapshot (real files, no folder of its own) is fine. That mix isn't a single
volume-kind lookup, so it lives in `src/lib/file-explorer/pane/volume/row-capabilities.ts::rowIsOsVisible`. `Share` needs one
more yes on top of it: a non-empty enumeration.

## Open terminal here (`terminal/`)

Layout: `terminal/mod.rs` is the shared core (the wire types, the generic `KnownTerminal<R>` / `TerminalChoice<R>`, the
fallback rule `resolve_choice`, and the volume refusal); `terminal/platform/` is a seam with a macOS and a Windows arm,
with pinned signatures; `terminal/platform/windows_table.rs` is Windows' pure half (table, setting parse, `launch_plan`),
compiled into every OS's test build so its tests run on a Mac. No Linux arm: the module and its three commands are gated
on macOS and Windows, and the `open_terminal_here` capability hides every surface on Linux.

Both arms answer `TerminalAppList.default_id`, the app the default launches here, so the frontend never names an OS's
terminal (`src/lib/open-terminal/DETAILS.md`).

### macOS

macOS has no system-wide "default terminal" setting. Finder's own "New Terminal at Folder" service is hardcoded to
Terminal.app, and iTerm2 works around that by installing its own service. So Cmdr carries a table, the way VS Code,
Marta, and Raycast do.

The external paper trail behind the table (every bundle id's source and date, why each app gets the recipe it gets, and
the per-app window-vs-tab survey) is `docs/notes/terminal-launch-sources-2026-09-04.md`. Read it before adding an app.

- **`KNOWN_TERMINALS`** holds bundle id, display name, and a `LaunchRecipe` for Terminal, Alacritty, Ghostty, Hyper,
  iTerm2, kitty, Warp, and WezTerm. Every bundle id carries its verification source and date in the doc comment above
  the table; a new entry owes the same. Adding one is a single struct literal, nothing else.
- **Three recipes, because three shapes of app exist.** `FolderAsDocument` (`open -b <id> <dir>`) covers everything
  that registers as a folder handler. `WorkingDirectoryFlag` (`open -n -b <id> --args --working-directory <dir>`) is
  Alacritty, which won't take a folder as a document; the `-n` is load-bearing, since without it a running instance is
  merely activated and the args are dropped. `WarpUri` is Warp's documented scheme. A custom "Choose an app…" pick is
  launched with `open -a <app path> <dir>`.
- **No window-vs-tab control, deliberately.** No portable mechanism exists, and the six vendors answer the question six
  different ways. Each app is launched the way it natively takes a folder, and the app's own preferences decide. The
  per-app survey and its sources are in the note above; don't re-litigate the toggle without reading it.
- **`launch_argv` is pure** (choice + folder → argv), which is what makes every recipe unit-testable without launching
  anything. Nothing goes through a shell, so awkward folder names travel as ordinary arguments; Warp's URI is the one
  place that needs encoding, and its `WARP_PATH_SET` keeps `/` literal (legal in a query, and the shape Warp's docs
  show) while encoding `&`, `?`, `#`, `%`, `+`, space, quotes, and every non-ASCII byte. The launch-time verification
  that pins that set is in the note above.
- **Installed-ness is one `URLForApplicationWithBundleIdentifier:` call per app**, asked whenever the settings row
  renders and again at launch time. ❌ Never a `/Applications` scan, and no "Refresh" button, because there's nothing
  to refresh.
- **Icons come from the bundle's own `.icns`** (`open_with::app_icon_data_url`, shared with the text editor row), not from
  the OS icon provider: a plain file read needs no TCC permission and can't descend into a FileProvider XPC chain deep
  enough to overflow a blocking-pool thread's stack.
- **The path-less refusal keys on the volume**, not the path string: `paths_are_os_visible()` is the same reading Quick
  Look and the drag commands take, so an OS-mounted share says yes and MTP, ADB, and a share whose mount went away say
  no. An unknown volume id is an unmount race rather than a verdict, so it assumes yes.
- **Both commands answer with a variant, never a sentence.** `OpenTerminalOutcome` separates `opened` from
  `app_missing_opened_terminal_instead` (the chosen app was uninstalled, so Terminal opened instead) and
  `not_a_local_path`; `OpenTerminalError` is the "couldn't answer at all" half.
- **The chosen app is passed in, never read here.** The frontend owns the settings store; Rust's own loader is the
  startup-time read only (`settings/CLAUDE.md`). Both commands take the stored value as an argument.
- The `playwright-e2e` build records the folder into `crate::open_mock` instead of launching, alongside `open_path` and
  `open_in_editor`, so a suite run doesn't pile up terminal windows nothing can close. It records the FOLDER, never the
  argv: Warp's recipe ends in a URI rather than a path, so a spec reading the argv would assert something different for
  one app in the table than for the other seven.

### Windows (`platform/windows.rs`, `windows_table.rs`)

- **Four known terminals, in default order**: Windows Terminal (`windows-terminal`, `wt.exe`), PowerShell 7 (`pwsh`),
  Windows PowerShell (`windows-powershell`), Command Prompt (`cmd`). The ids are what the setting stores. The default
  (an empty setting, or the registry default `com.apple.Terminal`) is the first installed, else Command Prompt; it's
  never "missing", so a fresh install raises no gone-toast. A gone choice falls back to the default and says so.
- **Installed-ness is `symlink_metadata` on each executable's few known homes**: `%LOCALAPPDATA%\Microsoft\WindowsApps`
  (Store execution aliases), the system folder (`GetSystemDirectoryW`), `%ProgramFiles%\PowerShell\7`, then local
  `PATH` entries (UNC entries skipped: a probe there can wait on a server). ❌ Not `metadata`/`exists`: `wt.exe` is an
  app execution alias, a reparse point that following fails on.
- **The folder is the process's working directory, ❌ never an argument.** Windows Terminal gets `-d .`: it splits its
  whole command line on `;` into subcommands, so a folder like `a;b` would run as two. The shells get no arguments and
  `CREATE_NEW_CONSOLE`. A custom `.exe` pick launches like a shell (the flag is ignored by a GUI program).
  `launch_plan` and `command_line` are pure and tested.
- **The folder's plain spelling** (`AppPath::to_native_plain`): a working directory takes no `\\?\` form. A folder
  whose plain form names a different folder (trailing dot or space, a device name) or runs past 259 units answers
  `OpenTerminalOutcome::NoPlainPath`, ❌ never sent verbatim.
- **`CreateProcessW`, ❌ not `std::process::Command`**: `Command` hands the child Cmdr's std handles whenever Cmdr has
  any (a dev run, a console launch), so a shell on its new console would talk to Cmdr's pipes, and it lets inheritable
  handles leak. Here nothing is inherited.
- **Icons are the Shell's own for the `.exe`**, asked on the icon threads (`icons::platform::native_icons`), ❌ never
  on the blocking pool thread the command runs on: that would leave it in an STA nothing serves. **`is_running` is always
  `false`**: `cmd.exe` and `powershell.exe` run hidden under build tools and tasks, and Windows Terminal runs as
  `WindowsTerminal.exe`, so "exactly one running" would adopt the wrong app.
- **Command Prompt in a network folder is refused** (`command_prompt_in_network_folder`, the outcome
  `command_prompt_cant_open_network_folder`): `cmd.exe` takes no UNC current directory and would start in the Windows
  folder. PowerShell and Windows Terminal take one. A Windows Terminal whose default profile is Command Prompt hits the
  same refusal inside its tab; its profiles aren't read.
- A choice that vanished between resolve and launch is `LaunchRefused`, ❌ never a bare name `CreateProcessW` would
  search for.
- Not verified on a real machine yet: `wt -d .` from an execution alias honoring the inherited working directory.

**Considered and deferred** (revisit only when a user asks):

- **A window-vs-tab toggle**, shown only for the apps that honor one (Warp, Ghostty, WezTerm).
- **A "path to a binary" custom option.** A bare binary path doesn't say how to pass the folder. The right shape is a
  command template with a `{path}` placeholder, split into argv without a shell.

## Text editor (`text_editor/`)

Which app F4 opens a file in: the regular pane, the search-results pane, and the ⇧F4 new-file auto-open all reach
`open_in_editor`. The stored choice (`behavior.textEditorApp`) arrives as an argument, like the terminal's.

- **An open rule's Edit app comes first** (macOS, § "Open rules"; `text_editor/platform/edit_rule.rs` decides, before
  the setting is read): `open -a <app> <file>`, answered as `opened_in_rule_app` with nothing else in the report, so no
  one-time hint is due. When that app is gone it's the typed `ruleAppMissing` and nothing opens. Finding it shares the
  launch's 5 s deadline.
- **Three shapes, told apart structurally.** `system` (or empty) runs `open -t <file>`, byte-identical to F4 before the
  setting existed. An absolute path runs `open -a <app> <file>`. Anything else is a bundle id and runs
  `open -b <id> <file>`, which lets LaunchServices pick the copy. `launch_argv` is pure.
- **The list is `LSCopyAllRoleHandlersForContentType("public.plain-text", kLSRolesEditor)`** through `core-services`.
  Why, from a compiled Swift probe (verified on macOS 26.6.2 with Sublime Text 4200 and VS Code 1.137.0, 2026-09-11):
  - The editor role lists seven for plain text: Xcode, TextEdit, Warp, Path Finder, LibreOffice, Sublime Text, and VS
    Code. The viewer role adds browsers, Notes, and Script Editor, which is what the role filter keeps out.
  - VS Code declares text by extension (`txt`) and OSType (`TEXT`, `utxt`) only, and LaunchServices files it under
    `public.plain-text` and none of `public.text`, `public.utf8-plain-text`, or `public.source-code`. Plain text is
    the one query that lists it, and a union with those types adds nothing.
  - ❌ Not `NSWorkspace` `URLsForApplicationsToOpenContentType:`: no role filter (a second copy of Warp listed twice),
    and it needs `UniformTypeIdentifiers.framework`, which dyld refuses on the 10.15 floor. ❌ Not
    `URLsForApplicationsToOpenURL:` on a made-up path: a path with nothing at it answers zero apps.
  - Both C functions are deprecated since macOS 12 and still in the macOS 26 SDK. `core-services` 1.0.0 marks neither
    `#[deprecated]`, and `desktop-rust-macos-availability` checks Objective-C selectors only. If a bump adds the
    attribute, allow it per call with a reason naming the 10.15 floor.
- **Both return +1 objects (the Create rule), or NULL when nothing claims plain text** (an empty list, not an error).
  Each wrapper null-checks and wraps with `wrap_under_create_rule` exactly once: a get-rule wrap leaks, and a second
  wrap over-releases and crashes somewhere unrelated later.
- **LaunchServices' order isn't stable** (Xcode moved to the front once it became the default), so `apps` comes in no
  particular order and the frontend sorts by name.
- **Bundle ids compare case-insensitively.** Finder's "Change All" stored the default as `com.apple.dt.xcode`, while
  the APIs answer `com.apple.dt.Xcode`.
- **The system default** is `LSCopyDefaultRoleHandlerForContentType("public.plain-text", kLSRolesAll)`. Its id is left
  out of `apps` (it's the "System default (…)" row), and a choice that pins it by id gets a row of its own. A listed id
  counts only while its bundle is on disk: LaunchServices keeps answering for a deleted bundle until it notices.
- **The pick rule: store the bundle id unless the user deliberately picked a different copy than the one
  LaunchServices would launch.** The frontend passes the picked path to `list_text_editors` and stores `chosen_id`. A
  pick becomes its bundle id when that id resolves to the very bundle picked, compared after `std::fs::canonicalize`
  (the dialog's spelling and LaunchServices' can differ by a symlink or a trailing slash), and stays a path otherwise.
  When either side runs through `AppTranslocation/` (a quarantined download macOS runs from a randomized read-only
  mirror), its path says nothing about where the original sits, so the `.app` folder name decides instead: the id
  already matched, and only a copy renamed on purpose is a different one. That's `is_same_bundle`. Translocation is
  real here: Sublime Text and VS Code, both downloaded through a browser, ran from `AppTranslocation/` while
  `URLForApplicationWithBundleIdentifier:` and `NSRunningApplication` reported `/Applications` (same machine and date).
- **A chosen app that's gone** (a bundle id that no longer resolves to a bundle on disk, or a path that isn't a
  directory) gets the file opened with `open -t` and the outcome `chosen_app_missing_opened_default_instead`. An app on
  a volume that's unmounted right now reads as gone too.
- **`opened` means `open` took the request, never that a window appeared.** The first launch of a freshly downloaded VS
  Code exited with no window while `open -b` still exited 0; on a retry, `open -b com.microsoft.VSCode <file>` and
  `open -a "/Applications/Visual Studio Code.app" <file>` both opened the file (same machine and date). Both forms
  work, so bundle ids keep `open -b`.
- **What's verified about `open -t`**: with Xcode set as the plain-text default through Finder's "Change All", `open -t`
  launched Xcode, matching the resolved default. "Change All" writes an all-roles handler (`LSHandlerRoleAll`), so this
  can't tell `kLSRolesAll` from `kLSRolesEditor`: a role-specific override (from `duti`, say) could name one default
  while `open -t` launches another. Unverified.
- **Everything in the report after the launch runs after it, and only when something reads it**: the app's name when
  the outcome is a fallback or the caller asked about other editors (`report_needs_app_name`), and whether other
  editors exist only when asked. That query uses ids and installed-ness only, ❌ no names or icons: all of it shares the
  launch's 5 s deadline, and a deadline expiring after `open` spawned would word an editor that did open as a timeout.
- **Cost** (debug build, same machine and date): the editor query is 0.3 ms warm and 7–14 ms as a process's first
  LaunchServices call. `list_text_editors` with six apps, the default, names, and icons took 371 ms in a cold test
  process and 57 ms warm, nearly all of it icon decoding.
- The `playwright-e2e` build records the FILE into `crate::open_mock` instead of launching, whatever the choice, so
  every `e2e_opened_paths` consumer is untouched. On macOS that's `text_editor/platform/macos.rs`'s own `launch`; off
  macOS it's the command's E2E arm.

### Text editor on Windows (`text_editor/platform/windows.rs`)

- **The list is the Shell's plain-text handlers** (`shell_handlers_windows::apps_for("txt")`, what File Explorer's
  "Open with" offers for a `.txt`); its marked default is the "System default (…)" row. `system` opens the file in that
  default whatever the file's own type, as `open -t` does; with no plain-text handler at all, the file's own default app.
- **Three shapes in one string, decided in `text_editor/platform/windows_rules.rs`** (pure, tested everywhere): the sentinel, a
  listed handler's id, or an absolute program path from "Choose an app…". A listed id wins, since a classic handler's
  id IS its program's path, so a pick of a listed program stores the handler. A choice naming nothing any more (an
  uninstalled handler, a deleted program, a macOS bundle id) falls back to the default with
  `chosen_app_missing_opened_default_instead`.
- **A handler gets the file through `IAssocHandler::Invoke`; a picked program starts with the file as its one
  argument**, quoted by `std::process::Command`, in the file's folder. ❌ Never a hand-built command line.
- A path with no plain spelling is `OpenInEditorError::NoPlainPath` before anything launches, worded as Enter's.
- **F4 never runs a file.** With no plain-text handler, or with the lookup broken, "the system default" is Notepad from
  the system folder with the file as its one argument (`DefaultEditor::Notepad`), or `LaunchRefused` if it's missing;
  ❌ never the file's own default verb, which on a `setup.exe`, `.bat`, or `.ps1` RUNS it. A broken lookup also keeps
  a stored handler (it's tried as it stands) rather than resetting it.
- A picked editor counts as there when it's a file or an app execution alias (`platform::files::is_file_or_alias`):
  a packaged editor picked from `%LOCALAPPDATA%\Microsoft\WindowsApps` fails `is_file`.

## Finder tags (`tags.rs`, `tags_io.rs`)

What a tag is, why reading them is deferred, and how the listing carries them forward across a re-stat:
`crates/cmdr-listing/DETAILS.md` § "Finder tags". This is the app's half: reading and writing the xattr.

**Split.** `tags.rs` is pure (the plist both ways, the toggle rule, the applied-colors rule, the skip vocabulary). `tags_io.rs` is the I/O, through `Volume::read_xattr_many` / `write_xattr`, so a direct SMB share reads over smb2 and works with its macOS mount gone. It's macOS only: elsewhere `tags_io_off_macos.rs` takes the module's name and its commands answer "nothing to do", so callers stay `#[cfg]`-free. ❌ `cmdr_fs::finder_tags::read_tags` (a local `getxattr`) is for a caller already in OS paths, a custom folder's icon, and never for a row.

**Which volume.** `tag_store_for` asks `VolumeManager::resolve` about the row's PARENT with the listing's volume id: `photos.zip` is a file on the drive, and resolving the row itself would route to the archive inside it. A routed or undecided parent (an archive's insides, the `.git` portal, a restic view) stores nothing, and neither does a backend without xattrs. With no listing to ask (a search hit), the registered volume with the longest root over the path answers. A batch resolves each folder once.

**Timeouts.** Every wait is on the reply, ❌ never the work (`timeout_detached_typed`): the read or write lands behind a reply that gave up, and it's the work that patches the listing. The wait is `io_budget(state, tier)`: the 2 s read and 5 s write tiers on a disk or an OS mount, at least 10 s on a live session, whose transport tells slow from dead. All reads share `TAG_READS`, a `BlockingBudget` of four (the listing engine's sweep reads through `read_chunk`, one permit per 500-path chunk, via the `TagReader` seam in `apps/desktop/src-tauri/src/host_wiring/listing/tags.rs`; there is no frontend sweep), so a sweep chunk that outran its reply keeps its place and a slow share slows the sweep down rather than piling up behind it.

**Reading for display.** Paths a listing just named, so `XattrReadMode::AssumePathsExist`. Decision/Why: a steady cost whatever share of the folder is tagged: about 10% slower than `Verified` at 5% tagged, about twice as fast when every file is, with a tighter p99 under load, and a row gone since the listing is the same answer ("no tags"). Numbers: `docs/notes/smb-finder-tags-2026-10-31.md`; a whole-folder sweep on a direct share spreads over extra sessions (about 2× on a QNAP): `docs/notes/smb-finder-tags-2026-12-20.md`. ❌ A failed read leaves its path out of the update rather than reading as empty: the listing replaces unconditionally, so a dropped connection would otherwise blank every dot in the pane.

**Write path.** `tags_io::write_tags` encodes the full desired set as a **binary** plist (`plist::Value::to_writer_binary`; `plist` defaults to XML, which is NOT Finder-compatible) of `"Name\nN"` strings (always with the `\nN` suffix, even color 0, matching Finder) and writes it through the volume. The encode↔decode round-trip is verified **semantically**, not byte-for-byte against a Finder reference, since valid bplists differ in object-table ordering and dedup.

**Clearing writes, ❌ never deletes.** An empty set is the 42-byte empty-array plist, on every volume. It's what macOS's own API leaves behind (verified on macOS 27.0.1, `NSURLTagNamesKey` = `[]`, then `xattr -px`, on APFS, 2026-10-31; `tags.rs::clearing_encodes_to_the_empty_plist_macos_writes` pins the bytes), and it's the only thing that works on a QNAP, which answers success to a delete and keeps the attribute (`crates/cmdr-smb/DETAILS.md` § "Extended attributes"). So the empty array reads as no tags everywhere. A file already in the target state is not written, whichever write got it there: no attribute or an empty array counts as cleared, and the merge writers compare first, since a stream write bumps the date on a `streams_xattr` server.

**Where the menu offers tags.** Only where the volume stores xattrs (`Volume::supports_xattrs`, published as `canStoreXattrs`) and the row is a real entry on it (`PaneContextMenuFacts.can_tag`, the frontend's `rowCanHoldTags`). Decision/Why: hiding an action that can't work beats explaining after the click, so a phone, an ADB device, an SFTP or WebDAV server, an archive's insides, or a `.git`-portal row shows no circles. Keyed on the capability, ❌ never a list of backends, so a new protocol-only backend (S3) hides them for free. A direct SMB share keeps them with or without its mount, unless the server has no named streams (a plain Samba, asked at connect). (A deliberate unmount unregisters the volume, so "without its mount" means one proven dead while the session lives: `docs/notes/smb-finder-tags-2026-10-31.md`.) A macOS-mounted filesystem that can't store xattrs still shows them; only trying can tell.

**Two readers.** `parse_tags_plist` is lenient, for display: a bad plist or a non-array root reads as no tags, and non-string elements are dropped. `tags_io::read_for_merge` is the write path's: `XattrReadMode::Verified`, so a missing file is an error, then `parse_tags_plist_strict`, and a typed `TagReadError` (`Unreadable(VolumeError)` / `Undecodable`) otherwise. Decision/Why: a
read-modify-write that took "couldn't read" for "untagged" replaced every tag on the file with the one being toggled
(#541; reachable through write-without-read permission, an ACL, or a value another tool wrote oddly). Every merging
write (`tags_io::toggle_colors`, the MCP `set` and `toggle`) goes through it and SKIPS a file it refuses, listing it
in `TagToggleOutcome.skipped`; a skipped file also stays out of the all-have decision. `report_skips` logs each one and
emits `tags-skipped { count }` to the main window, which raises the `fileExplorer.tags.skipped` warning toast
(`apps/desktop/src/lib/file-explorer/pane/file-operations/tags-skipped-toast.ts`). Pinned in `tags_write_test.rs` (malformed, non-string element, mode
`0200`, mixed selection).

`tags_io::toggle_colors(volume_id, paths, colors)` is the higher-level op behind both triggers: it reads each path's current tags,
works out every color it was given in memory (so two colors are still one write per file), applies Finder's multi-file rule (if EVERY path already carries the color, remove it from all; otherwise add the
canonical system tag — `Red\n6`, …, `Gray\n1` — to every path that lacks it), preserves all other tags, skips rewriting
files already in the target state, and returns the new per-path sets. The `toggle_tags(listing_id, paths, color)` IPC
command wraps it in the write tier above and feeds the result to `Listings::apply_row_facts` (`RowFacts::Tags`) so the panes refresh
immediately. A same-color _custom_ tag counts as "applied" (no duplicate system tag is added; removing strips every tag
of that color).

**D11 — never touch `com.apple.FinderInfo`.** The write path touches ONLY `_kMDItemUserTags`. That 32-byte `FinderInfo`
blob carries `kHasCustomIcon` (`0x0400` at offset 8, see `icons/per_path.rs`) plus type/creator codes; zeroing it would
destroy custom folder icons and break `custom_folder_icon`. Modern Finder reads tags straight from
`_kMDItemUserTags`, so the dot/color shows without the legacy label bits — verified to survive in
`tags_write_test.rs::tagging_preserves_finder_info_custom_icon_flag`. A write is atomic per attribute, so a single
file is never half-written; a multi-file toggle that fails mid-loop leaves earlier files updated and propagates the
error (the IPC command logs it rather than surfacing a hard failure — tags are low-stakes and the panes still reflect
what's on disk).

**Every tag write is undoable from the operation log, also after a crash in the middle of it.** One action is ONE `tag`
operation (`TagWrites`, `tags_journal.rs`), with its initiator: the keyboard command and the menu circles as `user`, the
MCP `tag` tool by caller. Every writer (`apply_merge` under `toggle_colors` and `edit_tags`, and `clear_tags`) works out all
its writes first and hands them to `tags_io::write_files`, the ONE place that writes tags: it opens the operation with
the first write, and puts a chunk of up to 256 files in the history, each with the raw value it holds and the one it's
about to get, before it writes the first of them (`crates/cmdr-operation-log/DETAILS.md` § "A metadata write is recorded
before it happens"). A failure partway keeps the files before it. ❌ No writer writes a file whose current value it couldn't read: that file is a typed `TagSkip` in the outcome (`TagReadError::Unreadable`), because a write with no before can't be undone. Why bytes, why the empty array stands in for "no attribute", and the undo's recheck:
`crates/cmdr-operation-log/DETAILS.md` § "A tag write restores the exact prior value".

**Other clients' tags.** The share watcher opts into the metadata bits (`smb2::WatchOptions::metadata`), and a change on a row asks `ListingHost::row_xattrs_may_have_changed`, which `tags_io::refresh_rows` answers by reading those rows again for any pane showing their folder. Apart from `directory_changed` because a re-stat can't see a tag: no new size, and on a QNAP no new date either. A pane on an OS-mounted share hears no such thing: FSEvents on `smbfs` sees only this machine.

### Named tags: the tag editor (`tag_editor/`, `known_tags.rs`)

The ⌃T popover (`apps/desktop/src/lib/file-explorer/tags/CLAUDE.md`) reads and writes through here. The codec and the
"same tag" rule are `cmdr_fs::finder_tags` (`crates/cmdr-fs/DETAILS.md` § "Finder tag names"), so a name matches the
same way in the summary, the apply, the suggestions, and the rename.

- **`get_tags_on_selection`** reads like a write reads (`read_for_merge`, strict), so the tri-state rows describe
  exactly what an apply merges into; an unreadable or undecodable file counts as `unreadable` and the apply skips it.
  Past the read tier it answers `timed_out` with an empty summary, and the popover shows no rows (a "still reading"
  note and Try again): listing suggestions over an unread selection would offer its own tags as absent.
- **`edit_tags`** (`tags_io::edit_tags`): the staged adds and removes, applied to each file's tags AS READ, then one
  write per file, ONE journaled `tag` operation credited to the person. Its id comes back for the toast's Undo.
- **Suggestions** (`tags_io::known_tags`): every tag a pane showed (`read_on_group` notes them) or a write left, kept in
  `known-tags.json` in the data dir (private to the user, written atomically, capped at 2,000 names), plus a READ-ONLY
  look at Finder's lists through CFPreferences (`com.apple.finder` `FavoriteTagNames`, and `FinderTagDict` where macOS
  keeps one: absent on macOS 27.2.1, 2026-12-20), plus the seven colors. ❌ Suggestions never decide what a row shows,
  and nothing writes Finder's preferences: a rename leaves Finder's sidebar list alone, and its dialog says so.
- **System color names in every language** (`tag_editor/platform/macos_color_names.rs`, `get_system_tag_color_names`):
  Finder's own string table, so the frontend's one `isSystemColorTag` knows "Piros" is red whatever the languages.
  The same answer names red in the language this Mac speaks (`current_red`, for the search dialog's example): the first
  of the `AppleLanguages` the table has, matched by `tag_editor/platform/color_names.rs`, which also tries Apple's older locale
  names (`zh_CN` for `zh-Hans`, `zh_TW` for `zh-Hant`, `no` for `nb`). ❌ No fallback to English: an unknown name is `None`.
- **Rename** (`count_tag_rename`, `start_tag_rename`): the engine's `tag_rename` (`crates/cmdr-operations/src/tag_rename/CLAUDE.md`).
  The Spotlight scope (`macos_spotlight.rs`) runs `mdfind -onlyin <volume root> "kMDItemUserTags == '<name>'cd"` on a
  local volume and keeps the hits that belong to that volume (another drive mounted inside it is its own volume, and
  one operation writes through one). `mdfind` runs bounded (`run_bounded`): killed past 30 s or when the dialog stops
  its count, so a hung `mds` can't hold the dialog or the start. The count answers a typed `TagRenameCountRefusal`
  (`notSearchableHere`, `spotlightTimedOut`, `spotlightUnavailable`, `couldNotCount`, `stopped`), and the dialog words
  each one.
- **Merge color** (`known_tags::merge_color`, in the count's reply and the MCP `rename`): Finder's registry color for the
  new name, else the color the files in scope carry (the walk's first hit), else the last color Cmdr saw. Suggestions
  take Finder's color the same way: Cmdr's is only the last it saw, Finder's is the tag's one sidebar dot.

### Finder tags MCP consumer

The MCP `tag` tool wraps `tags::toggle_colors` / `set_tags` (and `system_color_name` for canonical names), plus `add` / `remove` through `tags_io::edit_tags` and `rename` through the engine's `start_tag_rename` (the sink is the engine host's own, `operation_sink`; `crates/cmdr-tools/src/actions/tags_named.rs`), resolving
target paths off the pane state and refreshing via `Listings::apply_row_facts` (`RowFacts::Tags`). `set` and `toggle` merge, so they skip
unreadable files and name them in the tool result; `clear` keeps nothing, so it overwrites a value it can't decode, but it skips a file it can't READ the same way, since a write with no known before couldn't be undone. `cmdr://state` file entries also surface a
`[tags:…]` marker mirrored from `PaneFileEntry.tags`. See `crates/cmdr-tools/src/resources/DETAILS.md`.

## Threading

The 8 MB-stack OS thread pattern (instead of rayon) for macOS framework calls is in `framework_pool.rs` as the
reference, a bounded pool shared by sync status and the file context menu's slow facts. The reasoning: NSURL resource-value lookups and FileProvider queries make synchronous XPC round-trips that
can consume deep stack frames through FileProvider override chains (iCloud, Dropbox), exceeding rayon's 2 MB worker
stack; running them on rayon would also starve the pool, which should stay reserved for CPU-bound work.

A per-call `std::thread::scope` isn't good enough on its own: those calls can block forever, so the threads have to be
pooled and hard-capped or they accumulate (21-23 of them in the 2026-07-31 wedge). The pool compiles on every OS: the
"Tell me about this" card (`apps/desktop/src-tauri/src/about/pool.rs`) runs its `lstat`, xattr, and file reads on its own `about_facts` pool on
Linux too, where a dead mount wedges a thread the same way. `src/icons/` (a separate top-level
module) follows the same rule for `fetch_path_icons`.

How it grows (`Inner::needs_worker`): a submit adds a thread when the queue holds more jobs than idle workers AND fewer
than `target_workers` are available, never past `max_workers` for the pool's whole life.

- **Idle workers are counted against the queue**, ❌ never "any worker idle": a burst submitted at once otherwise saw the
  one worker it had just spawned (not yet on its job) as idle and queued every later job behind it, so a card's dozen
  rows ran one at a time (found 2026-11-13, a host test for the card pool).
- **A wedged worker** (`wedged_after`, on one job) stops counting and is reported once by the call it last named.
- **`spare_after`** (optional, the card's `about_facts` pool only) lets a worker merely SLOW on one job stop counting
  too, so the next caller's quick jobs get threads instead of queueing behind a cold git walk or a receipt lookup. Why:
  with four workers held by one card's slow rows, the next card's rows all timed out at their 1 s budget
  (`about::tests::a_slow_card_cant_starve_the_next_cards_rows`). The ceiling still bounds what a dead mount can strand,
  and the threads stay for the process's life, so a pool that sets it grows to `max_workers` under sustained slow load.
  The other pools keep `None`: their callers ask one batch at a time.

## Watcher threading

The listing watch's handler runs on notify-rs's debouncer thread (Linux) or the blocking pool (macOS's FSEvents pump
hands each window to `spawn_blocking`, since the handler stats every path), and neither has a Tokio runtime context, so
`tokio::spawn` there panics with "there is no reactor running". It bit `watcher.rs`'s full-reread fallback path (`>500` events or
ambiguous event kinds), then again in v0.24.0 via the git watcher's `FullRefresh` (CRASH-26SBB). The listing engine
spawns every re-read on the runtime it was built with (`crates/cmdr-listing/CLAUDE.md`, enforced by its
`clippy.toml`), so a `FullRefresh` from any thread is safe. App code on a watcher OS thread uses
`tauri::async_runtime::spawn` (same as `indexing::watch::watcher`), on every watcher OS thread (git, SMB, MTP, archive),
not just notify-rs.

## Arming a listing watch is detached

The listing engine reaches the watcher as its first `ListingObserver` (`watcher::observer()`, installed by
`host_wiring::listing::install`): an open arms through `start_watching_detached`, and a close runs `stop_watching` after the
cache removal. `start_watching_detached` hands the arm to the blocking pool; the listing pipeline never waits for it. Arming is slow,
and slow by an amount that has nothing to do with the directory being listed:

- `FSEventStreamCreate` + `FSEventStreamStart` are a handshake with `fseventsd`, and `create_event_stream` blocks until
  the stream's new CFRunLoop thread has published its `CFRunLoopRef`.
- `coverage_for_watched_path` adds a `statfs`.
- Worst of all, it queues on `WATCHER_MANAGER` behind the PREVIOUS listing's teardown, because the frontend fires
  `listDirectoryEnd(old)` immediately before loading the new directory (`listing-loader.ts`).

That mattered because `read_directory_with_progress` armed the watch before it emitted `listing-complete`, and the pane
renders nothing until that event (`listing-loader.ts::handleListingComplete` is the only place a listing is committed).
So the whole arm was dead time the user saw as a stalled "Sorting your files, preparing view…".

Measured while navigating a warm `~/Downloads` (macOS 26.5.2, 2026-08-11, from the `stall_probe::listing` line): p50
88 ms, p75 288 ms, p90 653 ms, max 1,509 ms, against `read_dir` 0–8 ms and `sort` 0 ms. A release build on the same
machine was worse (p90 775 ms, max 5,081 ms), so this was never a debug-build artifact. **Cost is independent of
directory size** — a 3-entry folder hit 723 ms while a 265-entry folder hit 57 ms — which is what says "lock and
run-loop scheduling", not "I/O proportional to the work".

Two supporting changes came with it:

- **`stop_watching` drops the `WatchedDirectory` OUTSIDE the manager's write lock.** Dropping it tears an FSEvents run
  loop down, and `EventStreamHandler::abort` waits for the loop to go idle before joining the stream's thread. Holding
  the write lock across that is what made an arm queue behind the previous teardown. ❌ Don't fold the removal and the
  drop back into one `if let Ok(mut manager) = …` block.
- **The Linux debouncer uses `NoCache`, not `RecommendedCache`.** The file-id map exists to pair a rename's `From` with
  its `To`, and pays for it by walking the watched directory and `stat`ing every entry at arm time. Cmdr gets nothing
  for that: `handle_directory_change_incremental` collects the unique paths out of a batch and re-stats each one, so a
  rename classifies identically whether it arrives paired or as two halves, and either half on the root is a
  `ListingChange::Structural`.

**The reconcile half of a detached arm is not optional.** `list_directory_end` removes the listing from the listing cache
and then removes a watch the arm may not have inserted yet, so an arm can land on a listing nobody will ever close
again. `arm_and_reconcile` re-checks the listing cache membership after arming and tears the watch down if the listing
went away; without that, each such navigation strands an FSEvents stream, its CFRunLoop thread, and a manager entry for
the life of the process, each one still costing `fseventsd` fan-out. Pinned by
`watcher_test::a_detached_arm_that_lost_the_race_leaves_no_watch_behind`, which drives `arm_and_reconcile` directly so
the losing interleaving is the only one under test.

**A change that lands before the stream starts is caught by an mtime check.** The FSEvents stream starts
"since now", so a child created between the listing's read and the arm is never reported, and the pane missed it
until the user navigated away and back. The arm is not short: under fseventsd load it landed 4–10 s after the open
(verified on macOS 27, release E2E build at load 7–18, `ended while arming` lines in the debug file log, 2026-10-13;
a standalone notify 8.2 loop measured each `watch` at 40–900 ms and each teardown at up to 660 ms on the same host).
`arm_and_reconcile` stats the directory before and after arming and calls `handle_directory_change` only when
`arm_missed_a_change` says so:

- The mtime moved across the arm: a child was created, removed, or renamed.
- The pre-arm mtime is within `MTIME_GRANULARITY` (2 s, FAT's and some SMB servers' tick) of `opened_at`, or later.
  That covers a change in the same coarse tick as the previous one (the mtime doesn't move), a change between the read
  and the first stat, and one while the task waited in the blocking pool. `opened_at` is taken on the open path for
  that last reason.
- Either stat failed: the re-read reports a vanished directory.

Decision/Why: one stat pair per navigation, with the full readdir only when the mtime can't rule a change out, because
an unconditional re-read doubles the I/O of opening a 100k-entry folder. Known gaps: an edit INSIDE an existing child
doesn't touch the directory's mtime, so a size change in the window waits for that file's next event; and a volume
clock running more than a tick behind ours can hide a same-tick change (one running ahead only costs re-reads). Pinned
by `watcher_test::a_detached_arm_rereads_a_change_that_landed_while_it_was_in_flight` (the arm closure writes the file)
and `an_arm_rereads_only_when_the_directory_mtime_cannot_rule_out_a_change`. End to end, `file-watching.spec.ts`
parks the arm on the E2E-only `set_test_arm_hold` latch (`test_mode::wait_for_listing_arm_release`, called in
`arm_listing_watch` after the first stat, a no-op outside E2E mode) and lands a write in the gap without flushing.

`watcher_start_ms` in the `stall_probe::listing` line now measures only the dispatch, so it should read ~0. A
regression that puts arming back on the critical path shows up there first.

The line is `info`, and `warn` when `read_dir_ms` reaches 1,000 (`streaming.rs::listing_done_level`): a busy NAS holds
single requests for 0.3–6 s, and a bundle reader looking for why a folder took long to open finds it at a glance.
`entries=` on the same line tells a huge folder from a held request. On SMB the held call also gets its own rolled-up
line (`cmdr-smb`'s `slow_calls`).

## Tests arm no OS stream

`start_watching` splits into bookkeeping (the `WATCHER_MANAGER` entry, its coverage from `coverage_for_watched_path`,
the reconcile, `stop_watching`) and `arm_stream`, the OS half. A test build arms `WatchStream::Scripted` there: the
manager entry and coverage are real, there's no stream, and its drop is free. A test that blocks on a real delivery
opts its listing in with `watch_for_real(listing_id)` first, and `has_os_stream` says which one a watch got.

Decision/Why: the choice is per listing id because `WATCHER_MANAGER` and the test binary's engine (which arms through
the watch observer) are process-wide, and plain `cargo test` runs every test in one process, so a global switch would
turn real delivery off for the real cell too. An injectable manager couldn't reach arms that go through the shared
engine, and choosing by path root would be magic by location. Test builds default to scripted, so a new test that only
asserts arming can't add `fseventsd` load by accident: a stream start took 4–10 s on a busy host and teardown up to
660 ms, the arming tests logged 8 s timeouts by the dozen, and every live stream starved the real-delivery cells too.
Same split as the git portal (`crates/cmdr-git/DETAILS.md` § "The watcher splits into bookkeeping and a backend") and
the downloads watcher (`apps/desktop/src-tauri/src/downloads/DETAILS.md` § "Testing").

**One real cell**: `watcher_test::entries_that_went_with_a_replaced_watch_root_leave_the_listing`, since what FSEvents
reports for a replaced root is the OS's to answer. ❌ Don't add a second for a property of our batch handling: build
`ListingChange`s and call `handle_directory_change_incremental`, as `rewrite_a_dotfile_beside_a_visible_file` does, or
feed synthetic FSEvents `Event`s through `classify` / `pump` (`watcher_fsevents_test.rs`).
The E2E arm latch (`set_test_arm_hold`) runs in the app, so it always gets the real stream.

## Watcher path rebasing

On macOS, FSEvents reports canonical paths (`/private/tmp/…`) while the listing cache holds the user-navigated form
(`/tmp/…`). `watcher.rs::rebase_event_path` compares the firmlink-normalized forms
(`indexing::paths::firmlinks::normalize_path`) and rebases matching event paths onto the listing's directory. A raw
`path.parent() == dir_path` comparison silently dropped every event for listings under `/tmp`, `/var`, and `/etc`, so
the pane never updated until the user re-navigated.

FSEvents also resolves a **symlinked watch root** and reports events under the real target, so the handler additionally
matches against the `canonicalize`d watch dir. This bit Google Drive, whose `My Drive` is a symlink to `~/My Drive`, so
rename/create/delete never refreshed the pane; iCloud and Dropbox mount real directories and hit the firmlink path
instead.

## Reordered rows

A row whose own sort key changes (an mtime bump under sort-by-date, a size change under sort-by-size) jumps to a new
position while every other row merely slides over. `DiffChangeType::Move` reports that jump with `previous_index` and
`index`, and it carries the fresh entry, so it replaces the `Modify` rather than accompanying it.

**Why a dedicated variant rather than a remove plus an add**: the frontend rides the pane cursor and the selection along
a move by identity (`listing-diff-sync.svelte.ts::reconcileCursorAndSelection`). Reported as a remove plus an add, the
cursor instead stays on the vacated index, which now holds a neighbour. Watch a big folder being deleted in a
date-sorted pane and that reads as if the wrong folder were disappearing, which is exactly how it was found.

Both watcher paths produce it: the incremental path from `update_entry_sorted`'s pane rows (the cache re-inserts the
entry at its new sorted position, and a row that differs before and after is a move), and the full re-read path from
`compute_diff`. Both speak the pane's rows, not entry indices: `crates/cmdr-listing/DETAILS.md` § "Diffs speak the pane's rows".

`compute_diff` has to separate a real jump from the index shift every row below an add or a remove takes, or an ordinary
delete would make the pane chase the cursor around. It reads the surviving rows' old positions in new order and keeps
the longest increasing subsequence of them (patience sorting, O(n log n)); those rows held their relative order, and the
rest are the minimal set that genuinely moved.

**One event's removals are one call**, `listing::remove_entries_by_paths`, not a loop: the batch resolves every doomed
row against the pre-removal listing in a single pass under one write lock, which is what keeps the rows the
`directory-diff` carries in one row space and stops a 500-path event walking the listing 1,000 times. Why, and what
the loop cost: `crates/cmdr-listing/DETAILS.md` § "Entries by path".

## Replacing a watch root

The incremental watcher path classifies each event against the cached listing, so it can only learn about entries the OS
names. When the watched directory is itself replaced (a `git checkout` across branches, `rsync --delete`, unzipping over
a folder, a build regenerating its output dir), macOS names almost none of them.

Measured against a live pane by logging the raw debounced batch (macOS 26.5.2, `notify-debouncer-full` 0.7.0,
2026-08-08),
`rm -rf target && mkdir target && touch gamma.txt delta.txt` delivers exactly:

- `Remove(Folder)` on the watch root
- `Create(Folder)` on the watch root
- `Modify(Metadata(Extended))` on the watch root
- `Create(File)` for each NEW child

There is **no remove event for the old children at all**: the directory went away as a unit, and FSEvents reports the
unit. All three root-level events are correctly rejected by `rebase_event_path` (their parent isn't the watch root), so
a child-only classifier applied the adds and kept every entry the replacement took away. The pane then showed a union of
the old and new listing, indefinitely: no later event ever mentions a removed name, and the ghosts survive a `⌘R`-less
session until the user navigates away and back. Repeated replacements stack more ghosts. The FSEvents stream itself
survives the replacement, so this is not a dead watch: the pane keeps getting *some* updates, which is what made it look
like a refresh timing issue rather than a correctness one.

`watch_root_identity_changed` therefore escalates to the full re-read (`handle_directory_change`) whenever a
`ListingChange::Structural` (a create, remove, rename, mount, or unmount) names the watch root itself (in either path
form, via `event_targets_watch_root`, for the same reason `rebase_event_path` needs two). The re-read diffs against
disk, replaces the listing, and, when the directory is genuinely gone, emits `directory-deleted` and stops the watch.
The real-stream cell `entries_that_went_with_a_replaced_watch_root_leave_the_listing` still passes on
`cmdr-fsevent-stream` (macOS 27.0, 2026-10-29), so the FSEvents shape above holds without `notify` in between.

**Gotcha**: a metadata change on the root (`ListingChange::Content`) is deliberately not a trigger. Every ordinary
child create or remove bumps the directory's own mtime and produces one, so counting it would route every change
through the full re-read and cost the incremental path its entire reason to exist.

## Lost history: a missed rename-out under load (ERR-X84HN)

**Symptom** (2026-10-28, 0.56.0, macOS 27.0.1): another app renamed a file out of a `~/Downloads/<dir>/<dir>` pane, the
indexer's FSEvents stream logged it, and the pane's listing watch fired nothing for 11 minutes, until the person's
delete of the stale row failed. Heavy indexing and SMB load were running. The delete side is handled
(`crates/cmdr-operations/src/delete/DETAILS.md` § "An item that's already gone is done").

**Ruled out** (code reading, notify 8.2.1 and notify-debouncer-full 0.7.0 sources, 2026-10-29, when the macOS watch
still ran on `notify`):

- **Own-write suppression**: nothing in the listing watcher or `cmdr-listing` mutes events after Cmdr's own operation.
  `host().announce` feeds the downloads watcher's ignore set only, so Cmdr's move two minutes earlier can't have muted it.
- **The batch handling**: on macOS a rename reaches us as `Modify(Name(Any))` on the old path (FSEvents only says
  `ItemRenamed`); the debouncer routes it through `handle_rename_from` because the path no longer exists, and
  `handle_directory_change_incremental` rebases it, stats it as gone, and removes the row. `NoCache` changes nothing
  there (§ "Arming a listing watch is detached").
- **The debounce window**: 200 ms by default, and every escape hatch re-reads (a debouncer `Err`, over 500 events,
  `EventKind::Any` / `Other`). A rescan-flagged event becomes the debouncer's `rescan_event`, delivered as `Other`.
- **A late arm**: covered by the mtime check in `arm_and_reconcile`; and an arm hours earlier can't explain a rename
  minutes later.
- **Path forms**: a firmlinked path, a symlinked root, and a differently normalized name all match through
  `canonical_dir` (§ "Watcher path rebasing").

**Leading hypothesis, unverified**: dropped events. Under churn macOS drops fine-grained events and raises
`MustScanSubDirs` (with `UserDropped` / `KernelDropped`) on ever-higher paths, up to `/` (observed by the indexer on
David's Mac, 14 of 28 scans 2026-07-18..20, `crates/cmdr-index/src/indexing/reconcile/reconciler/rescan/route.rs`).
notify's FSEvents callback kept an event only when its path `starts_with` the watched directory, so a rescan anchored
at an ANCESTOR of a listing was discarded before the debouncer saw it, and the listing never learned it lost events.
Reproducing it needs provoked kernel or user drops, which no test here can script.

**What we do about it** (#813, David's pick of option (b) over re-reading open listings from the indexer's stream,
which would tie pane freshness to indexing being on): the macOS watch runs on our `cmdr-fsevent-stream` fork, which
hands over every event, and `watcher/fsevents.rs::classify` decides relevance itself:

- A `MustScanSubDirs` / `UserDropped` / `KernelDropped` anchored at the root or any ancestor (in any path form, up to
  `/`) is a `ListingChange::Rescan`: the listing re-reads. At a direct child, that child is re-stated; deeper, nothing
  the listing shows can have changed.
- The fork's own overflow flag (its channel was full, so events were lost) is a rescan too, cleared once reported.
- Everything else is kept exactly where `notify`'s non-recursive filter kept it: the root and its direct children.
- One `info` line per debounce window names the anchor (`Watcher: FSEvents lost history at …`), so a bug bundle can
  finally tell "macOS lost history and we re-read" from "the watch heard nothing".

Still unconfirmed: whether a single-directory stream is handed ancestor-anchored drops at all. If a stale pane recurs
with no such line in the bundle, the next step is option (a): re-read open listings under the indexer's drop anchors.
Pinned by `watcher_fsevents_test.rs` (synthetic events, including a drop at `/` re-reading a real listing).

## Windows listing watches

`LocalWindowsVolume` answers `can_watch_listings` (#1330), so a pane on a drive or share folder arms the same
`notify_stream.rs` watch Linux uses, over `ReadDirectoryChangesW`. What's Windows-shaped:

- **Paths cross once each way.** The watch opens `cmdr_local::reading::watch_os_path` (the verbatim `\\?\C:\…`, so a
  folder past `MAX_PATH` arms), and `translate` hands every event path through `listing_spelling_of` back to the app
  spelling (`C:/…`) the listing and its rows key on. Without the crossing, `has_entry`'s string match would miss every
  removal. On Linux both are the identity.
- **A rename is two halves** (`FILE_ACTION_RENAMED_OLD_NAME`, `…_NEW_NAME`): both are `Structural`, and the stat sorts
  them, as on Linux.
- **A case-only rename** (`a.txt` → `A.txt`): a Windows stat of the old spelling answers for the new one, so the plain
  stat kept both rows. The handler stats through `get_single_entry` (`FindFirstFileExW` reads the folder's own
  name for it), so the old spelling reads as gone. On macOS and Linux it's the plain stat, no extra syscall.
- **Lost events re-read.** A `ReadDirectoryChangesW` overflow is a `Flag::Rescan` event (`ListingChange::Rescan`, a full
  re-read), and a deleted root is a `Remove(Folder)` on the root (`watch_root_identity_changed`, then
  `directory-deleted`). `notify` 8 dropped both silently, so a bump has to keep them (#1128, #1330; by hand on real
  Windows: flood a watched folder with 20,000 files from four threads, then delete it).
- **Coverage per drive kind**, decided at arm time (`coverage_for_watched_path`, the `GetDriveTypeW` probe in
  `cmdr-local`'s `filesystem_kind.rs`). Verified on Windows 10 22H2 with a `FileSystemWatcher` (which is
  `ReadDirectoryChangesW`) and a second process writing, 2026-11-21:
  - A fixed drive: `EveryWriter` (`C:\`, also through a `C:/` spelling).
  - A `subst` letter: `EveryWriter`. A watch on `Q:\` heard a write through the target folder and the other way round.
    `GetVolumePathNameW` refuses a `subst` path (`ERROR_INVALID_PARAMETER`), so the probe falls back to the letter's
    root, which answers `DRIVE_FIXED` and `NTFS`.
  - A removable drive: `ThisMachineOnly` (`MountProbe::on_removable_drive`). Every writer does go through this
    machine's filesystem driver while it's plugged in, and unplugging it invalidates the handle (the watch's error path
    below), but nobody has checked FAT32's and exFAT's change notifications on one, and an unverified claim mustn't
    let a delete walk skip a read. Raise it once a removable FAT32 and exFAT drive show every writer.
  - A mapped drive or UNC share (`DRIVE_REMOTE`): `ThisMachineOnly`. Over `\\localhost\C$` the watch heard a local
    process's write, because a Windows server answers SMB change notify for every writer, but a NAS may not implement
    it, and no server forwards a change the network buffer (64 KiB) dropped. So it never lets a delete walker skip a
    read.
  - A fixed FAT32, FAT, or ReFS drive probes local (`mount_is_local_disk` knows Windows' own names for them), so it's
    `EveryWriter` like NTFS, and a delete walker there skips its re-read. FAT has no change journal, but change notify
    doesn't need one: the FAT driver answers `IRP_MN_NOTIFY_CHANGE_DIRECTORY` (`FsRtlNotifyFullChangeDirectory`) and
    reports each change from its own create, write, rename, and delete paths (`FsRtlNotifyFullReportChange`), and every
    writer on this machine goes through that driver (verified by reading Microsoft's `fastfat` sample,
    `filesys/fastfat/dirctrl.c` and `fatprocs.h` at `Windows-driver-samples` `d49bb7d72f`, 2026-11-23; not yet watched
    on a real FAT32 fixed drive). ReFS is a native Windows filesystem with the same notify support NTFS has. A
    removable FAT32 or exFAT drive stays `ThisMachineOnly` (above).
- **What the open handle blocks** (notify opens it `FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE`; same
  probe, 2026-11-21): deleting the watched folder works (it's gone at once, and the same name can be made again),
  renaming the watched folder itself works, deleting an ancestor works. ❗ Renaming or moving an ANCESTOR fails with
  "Access is denied" while a pane shows a folder under it: NTFS refuses to rename a directory with an open handle below
  it, whatever the share mode (#1340).
- **Cmdr's own writes release the watch first** (`watcher/release.rs`). The write engine announces every path before
  its syscall (`OwnWrites`, a rename both ends, a trash its source); on Windows `host_wiring/operations/own_writes.rs` hands
  each announce to `release_watches_at_or_below`, which closes every watch on that folder or below it, and waits for
  the close: notify closes the handle on its own server thread, so `notify_stream::close_now` asks for the `unwatch` and
  waits for its answer, which that thread gives once the handle is closed. A released watch's coverage is
  `None`; after 1 s with no further announce at or above it, it re-arms and re-reads (the pane lands on a parent if
  its folder went with the write). An announce inside a watched folder (every file of a copy) releases nothing and
  costs a read lock. Another program's rename of an ancestor still fails (#1340, decided: live with it).
- **A drive's removal query holds its watches** (`hold_drive` / `take_back_drive` / `forget_drive`): the same close,
  but held: nothing under a held drive re-arms (`rearm` refuses there), a Cmdr write's 1 s quiet timer included, or
  it would reopen a handle the removal waits on. `take_back_drive` re-arms every let-go watch under the drive whatever
  release let it go last, so a second hold or a write during the hold can't leave one behind. The Windows drive watcher
  (`volume_lifecycle/DETAILS.md` § "Windows: drive arrival and removal") takes them back only if the removal is refused; a
  removal that went through moves the pane, which closes the listing.
- **A watch the OS stopped** (a fatal completion error, which notify reports): notify unwatches after
  it, so `notify_stream::arm`'s `lost` hook drops the listing's coverage at once and re-arms after the same quiet
  period. Without it the listing kept `EveryWriter` over a dead watch.
- **In the running app** (a debug build on the builder, 2026-11-21, PowerShell and `cmd` as the other program, the
  pane on `D:\`, which no index watches, so only this watch could update it): a create showed in about 0.6 s; a
  rename, a case-only rename of a file and of a folder, a delete, and a size change all showed (by screenshot); 3,000
  files made in a burst took the over-500 re-read; deleting 20,000 files overflowed the buffer and logged
  `Watcher: the OS lost events for …, re-reading` three times; deleting the watched folder emitted `directory-deleted`
  within about 200 ms. Under a flood from a test program, unpatched 8.2.2 reported nothing and the patched copy
  reported `Rescan` twice. Two engine and frontend gaps it surfaced, neither Windows-watch code: a burst can leave a
  pane two files short (#1342), and a deleted folder on `D:` re-lands on itself instead of its parent (#1341).
  ❗ `cmdr://state`'s rows don't refresh on a same-count change (#1343): check a rename by screenshot.
- **Idle cost**: one directory handle and one pending overlapped read per watch, completed by the kernel, so nothing
  polls the disk. The debouncer thread waits with no timeout while nothing is pending and ticks (a quarter of the
  window) only while events wait (#1345), so an idle watch on Linux wakes nothing (inotify blocks with no timeout too).
  On Windows, notify's server thread also waits with no timeout.

## Tag analytics

`toggle_colors` reports `tag_toggled` at its single exit, so all three triggers (the seven keyboard commands, the
context-menu circles, and the MCP `tag` tool) are covered without any of them having to remember. The trade is that
the event can't say WHICH trigger fired; a `surface` parameter would have meant threading one through every caller and
every test for a question none of them asks yet. ❌ The `color` prop is the Finder palette's canonical name (a closed
set of seven), never a tag's own text, which is user-authored content. Props: `src-tauri/src/analytics/DETAILS.md` §
"Starter event set".
