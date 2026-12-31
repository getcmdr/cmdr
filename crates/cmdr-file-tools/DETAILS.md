# cmdr-file-tools details

Depth and rationale. `CLAUDE.md` holds the must-knows. The cloud badges have docs of their own:
`src/sync_status/DETAILS.md`.

## Why its own crate

An edit to how a file opens used to wait for the whole app to build (#2562): about 29 s from saving to a finished test,
and about 6 s here. Nothing here needs `tauri`: the tools hardly touch a volume, and what they ask of the app fits one
list.

**What stays in the app**: the menus ("Open with", "Send to", "Cmdr rule for .ext files", Share, the tag circles), which
are `tauri`'s; the events; the open panel for "Other…"; and the IPC commands. `file_system/mod.rs` re-exports this
crate's modules, so the app still says `file_system::tags_io`. `file_system/tags_io_integration_test.rs` stays there
too: it needs a real `SmbVolume`, and this crate's test build does well without `cmdr-smb`.

## What the app hands over (`from_app.rs`)

`FromApp` is a plain list of functions, handed to `connect` as the app starts (`host_wiring/file_tools/` there). Each
field says what it's for.

- **It's read at the border only**: in a function the app calls, which passes on what the ones below it need. So a test
  of the inside hands in its own registry or listing.
- **Asking before `connect` ends the app** with a message naming the missing call. Decision/Why: an empty registry would
  answer "on this disk" for a path a route serves, and an open or a tag write would go ahead on it. The app connects
  first thing in `run()`, and a test holds that place. A test in the app that reaches a tool calls
  `host_wiring::file_tools::connect()` itself.
- **The two lists' files come in as `StateFiles`** (`state_files.rs`: how to read and write one), at
  `RuleStore::attach_at` and `SendToStore::attach_at`. The app answers with `state_recovery`, which sets a file that
  won't parse aside and tells the person.

## The public surface

Capped at what the app names (`index-crate-isolation`). It's wide for its size because it's many small tools, each with
one entry function and the wire types that function answers with; there's no engine behind them to hide more of. What
only a tool's own parts use is `pub(crate)` (`send_to::lookup`, for one). `default_app::check_rule_app` is there because
an app that fetches a file first has to ask about its rule before any launcher can. `send_to::list::set_letter`,
`send_to::host::list_for_menu`, and `open_rules::rules::same_app` are public because the pane's "Open with" menu lives
in the app and needs each: the second waits less than Settings' read, and the third keeps one rule for "the same app".
`testing` (a feature, off in every shipped build) adds a tag write that leaves no history and a pool's busy count. A
wire type's fields carry no doc line, since it would land in `bindings.ts`.

## Module map

- `attributes_overview.rs`: the Change attributes dialog's read of the selection: the engine's `AttributesSummary` plus
  the owner, group, and single name the listing already holds (`get_attributes_summary`).
- `cloud_actions.rs`: iCloud download and eviction, gated on `cmdr_fs::cloud_provider` (who owns a path, and what they
  can do).
- `google_drive/`: Drive item links, with `mirror_db.rs` as the mirror-mode fallback.
- `file_provider_actions/`: every provider's own File Provider actions in the file context menu (Dropbox, Google Drive,
  MacDroid, any provider).
- `default_app.rs`: Enter's open in the default app (§ "Default app"). `check_rule_app` answers for a rule's app before
  there's a file: the app fetches a server's file first (`apps/desktop/src-tauri/src/remote_edit/`). `view_in_app.rs`:
  "View in app" (⌥F3), the View app of an open rule (§ "Open rules").
- `open_selection/`: Enter on several selected files, each app started once with its own (§ "Opening a selection").
- `open_with.rs`: the "Open with" candidate apps (macOS's half in `open_with_macos.rs`). `send_to/`: the apps "Open
  with" remembers (§ "Send to"). `share.rs`: the `Share` submenu's services.
- `open_rules/`: Cmdr's own per-extension rules for which app opens, views, and edits a file (§ "Open rules").
- `get_info.rs`: Finder's Get Info window, through `osascript`, refusing up front when the user has turned off Cmdr's
  control of Finder, and for a path that's no place on this Mac (why `osascript` and not an in-process Apple Event: its
  module doc).
- `packages.rs`: asks macOS (`NSURLIsPackageKey`, on its own 8 MB-stack pool) which visible dotted folders are packages
  the list doesn't know, for `enrich_packages`; local volumes only. The per-OS lookup is the `packages/platform/` seam
  (the macOS arm holds the pool, budget, and `is_package_to_macos`; Linux and Windows answer from the list alone), lined
  up with `cmdr-fs`'s `file_extension/platform/`. The rule: `crates/cmdr-fs/DETAILS.md` § "What counts as an extension".
- `tags.rs`: Finder tags, the pure half. `tags_io.rs`: their I/O, through the volume. `tags_journal.rs`: a tag write's
  operation-log entry, for undo. `terminal/`: "open terminal here" (macOS and Windows). `text_editor/`: which app F4
  opens a file in (wire types; each OS's list and launch in `text_editor/platform/`).
- `framework_pool.rs`: the bounded pool for calls that can hang (§ "Threading"). `sync_status/`: the cloud badges (on
  Linux only their type, `wire.rs`).
- `open_mock.rs`: what the E2E build records instead of launching (`apps/desktop/src-tauri/DETAILS.md` § "The E2E
  build's launch mock").

## Cloud actions (`cloud_actions.rs`)

Wraps `FileManager.evictUbiquitousItem(at:)` and `startDownloadingUbiquitousItem(at:)` so the file context menu can
offer "Make available offline" and "Remove download". **iCloud Drive only.**

`NSFileProviderManager`'s host-side methods looked like the cross-provider API but are reserved for the app that
_bundles_ the File Provider extension (Dropbox.app for Dropbox, and so on); a third-party app gets
`NSFileProviderErrorProviderNotFound` ("The application cannot be used right now") on the enumerate / evict / download
calls. The `FileManager` ubiquity APIs route through iCloud's separate code path and accept any URL inside an iCloud
container, so the menu items are offered only for paths under `~/Library/Mobile Documents/com~apple~CloudDocs/`.
`is_in_icloud_drive` gates them, by asking `CloudProvider::supports_eviction` rather than re-deriving the path rule. The
module-doc comment in `cloud_actions.rs` has the full story.

## Cloud providers (`cmdr_fs::cloud_provider`)

`crates/cmdr-fs/src/cloud_provider.rs` is the one source of truth for "is this path in a cloud folder, and whose?",
shared by the volume switcher (which wants a display name and a stable volume ID) and the file context menu (which wants
to know what the provider can do). `locate(home, path)` is pure, so it's cheap on every navigation and unit-testable
without a real cloud folder; `crates/cmdr-volumes/src/discovery/platform/macos/cloud.rs` is a thin adapter over it, and
takes every drive's ID and name from it.

`supports_eviction()` is the point of the enum: it states once that the eviction pair is iCloud's alone, so a provider
added later can't silently inherit actions it can't perform.

**It sees Google Drive's stream mode only.** Drive for desktop runs in one of two modes. In _stream_ mode it lives under
`~/Library/CloudStorage/GoogleDrive-<account>/`. In _mirror_ mode the files are ordinary local files in a folder the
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
  (`fetchProviderDomainWithID:`), all inside a 1 s budget on the menu's fact pool
  (`apps/desktop/src-tauri/src/menu/context_menu_facts.rs`; the menu doesn't wait on it, and a late offer fills in while
  it's open). Measured 12–23 ms for one row and 51 ms for 20 (same probe). All rows in one domain, or no group; past 100
  rows, no group.
- **Identifiers repeat** (Drive declares `ACTION_SHARE` three times, each with its own rule and label), so menu IDs are
  `fp-action:<index>` into the offer `MenuContext` keeps, and a click runs exactly the evaluated action on exactly the
  evaluated rows (`apps/desktop/src-tauri/src/menu/file_provider_items.rs`).
- **Labels are the provider's.** `NSExtensionFileProviderActionName` is a key into the extension's
  `Localizable.strings`. `NSBundle` picks the localization for Cmdr's UI language, then English, then the raw key. Label
  tables and parsed rules are cached per bundle and version.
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
Drive's own File Provider actions, Share among them, come through `file_provider_actions/` (§ "File Provider actions"),
which leaves out Drive's `ACTION_OPEN`, `ACTION_COPY_LINK`, and `ACTION_OPEN_GEMINI_WEB` because these three items
already do their jobs.

**One resolution, every URL.** `item_links()` resolves the item ONCE into a private `ResolvedItem` (id + kind + resource
key) and formats each URL from it, so a context menu never pays two xattr reads or two SQLite round-trips for the same
file. The public answer is a `DriveItemLinks { view_url, gemini_url }`, and `None` still means "not a Drive item, offer
nothing".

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

**❌ Never resolve by name.** `local_filename` repeats (`_archive` three times in a real 3,268-row mirror) and carries
no index of its own. Resolution is: walk UP the path until an ancestor's inode is a mirror root's (inodes rather than a
path prefix, so both spellings of a mirrored path work), then walk back DOWN one indexed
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
  `cmdr_os_shell::platform::macos_version::macos_at_least(12, 0)` and drops to `URLForApplicationToOpenURL:` (macOS
  10.10) below that. Catalina and Big Sur therefore see only the OS default app in the menu, which is a shorter list
  rather than a crash: an unrecognized selector would raise `NSInvalidArgumentException` and abort the process. The
  `allowed-newer-selector` marker on the call is what tells `desktop-rust-macos-availability` the gate exists (it reads
  lines, not control flow).
- A session cache keyed by `CacheKey` avoids repeated lookups: a file's lowercased extension, or `Folder` for every
  plain folder; it subscribes to `NSWorkspace.didLaunchApplicationNotification` / `didTerminateApplicationNotification`
  for invalidation (per the "Subscribe, don't poll" principle; the TTL is a fallback only).
- **Folders and mixed selections (#772).** A folder is asked about at its own path (`URLsForApplicationsToOpenURL:` on
  the real folder answers the apps declaring folders, Finder first as the default), and a selection of files and folders
  gets the intersection like any other. Each row's kind (`row_kind`, on the query's 8 MB thread) is a `stat` plus, for a
  folder with a dot in its name, `NSURLIsPackageKey` (`packages::is_package_to_the_os`): a package (`.rtfd`, `.app`,
  `.photoslibrary`) is an item macOS shows as a file, so it keeps its extension's key and opens like one. Every plain
  folder shares the `Folder` key: their lists don't depend on the name. `OpenWithMenu` carries the answer to the menu
  with `rows_hold_a_folder`; a folder in the rows offers no "Cmdr rule for .ext files" (a rule opens files by
  extension). A folder only a route serves (inside an archive) gets no Open with at all
  (`apps/desktop/src-tauri/src/menu/DETAILS.md`, the "Open with on a folder" entry), since `open_with_extract` copies
  files, never folders. Windows is unchanged: File Explorer offers no Open with for a folder.
- `open_paths_with` launches with a single multi-URL `openURLs:withApplicationAtURL:configuration:completionHandler:`
  call.
- `pick_app_via_open_panel` (in the app, `apps/desktop/src-tauri/src/file_system/tool_wiring/app_picker/`) shows an
  `NSOpenPanel` filtered to `.app` bundles for the "Open with → Other…" entry. Its title and message are `menu_t`
  strings; `OpenPanelFor` picks "the selected files" or "the selected items" (a folder is among them). Settings' rule
  editor asks for files. It makes the panel with a raw `msg_send!` returning `Option`, because `+openPanel` CAN return
  nil and the typed binding panics on it (CRASH-6AUVK, 0.62.0 on macOS 27.0.1, 2026-12-05: the running app's bundle had
  been replaced by an update). Nil reads as a cancel plus one `warn` line, and is recorded
  (`native_picker::note_panel_refused`) so the caller says a restart fixes it (CRASH-466RV: otherwise the picker
  silently never appeared). `apps/desktop/src-tauri/src/native_picker.rs` is the one place every picker, ours and
  `rfd`'s, tells a refusal from a cancel.
- Worker threads use 8 MB stacks (FileProvider XPC depth), per the gotcha in `CLAUDE.md`.
- **App names are what Finder shows.** `read_app_display_name` asks `NSFileManager` `displayNameAtPath:` (macOS 10.0)
  and trims a trailing `.app`, which stays when Finder's "Show all filename extensions" is on. The plist's
  `CFBundleDisplayName` / `CFBundleName` are only the fallback for a path with no bundle to ask about, because they
  aren't what people read: VS Code's plist says `Code`, while Finder, Spotlight, and the Dock say "Visual Studio Code"
  (verified on macOS 26.6.2 with VS Code 1.137.0, compiled probe, 2026-09-11). The terminal row, the text editor row,
  and the file-viewer row in `apps/desktop/src-tauri/src/reveal/` name apps through it too.

### Open with on Windows (`open_with_windows.rs`)

- **The list is File Explorer's**: `SHAssocEnumHandlers(".ext", ASSOC_FILTER_RECOMMENDED)` through
  `shell_handlers_windows.rs`, each handler named by `IAssocHandler::GetUIName` and drawn from `GetIconLocation` (a
  classic `file,index` through `SHDefExtractIconW`, a packaged app's `@{…}` resource through `SHLoadIndirectString` to
  its PNG; `apps/desktop/src-tauri/src/icons/platform/windows/shell_image.rs::app_icon_at`).
- **A candidate's `bundle_id` and `app_path` both carry the handler's id** (`GetName`: a program path for a classic app,
  an app id for a packaged one), which is what a pick names and `open_paths_with` finds the handler by again. ❌ Never
  treat that `app_path` as a file.
- **The default is marked only when Windows says which it is**: `AssocQueryStringW`'s `ASSOCSTR_EXECUTABLE` matched
  against a classic handler's id, else `ASSOCSTR_FRIENDLYAPPNAME` against the names (a packaged app's id is no path).
  The rule is `crates/cmdr-os-shell/src/platform/windows_assoc_rules.rs`, pure, tested on every OS. No match marks
  nothing, rather than calling the Shell's first entry the default.
- **The launch is `IAssocHandler::Invoke` on one data object** over the items' pinned ID lists
  (`SHCreateShellItemArrayFromIDLists`, then `BHID_DataObject`), as File Explorer hands them over: ❌ no command line is
  built from a path. The paths cross through the plain-spelling rules first
  (`crates/cmdr-os-shell/src/platform/windows_shell_path.rs`); a refusal launches nothing and the main window toasts
  Enter's own words (`OpenWithNoPlainPath`).
- **"Other…" is Windows' "Choose another app"**: `SHOpenWithDialog` with
  `OAIF_EXEC | OAIF_ALLOW_REGISTRATION | OAIF_REGISTER_EXT`, over the main window, on its own Shell thread, which opens
  the file itself. It takes one file, so a multi-selection hands it the first. Rows only a route serves (an archive's
  insides) don't offer it: the dialog needs the file itself, and a refused copy would have no app to name.
- **A per-extension cache, two minutes**, icons included: the Shell has no "the set of apps changed" signal to subscribe
  to, and the in-page menu waits for the list (at most 1.5 s, `apps/desktop/src-tauri/src/commands/menu_in_page.rs`).
- Both the list and the launch run on their own 8 MB threads in an apartment
  (`crates/cmdr-os-shell/src/platform/windows/apartment.rs`); the launch is fire-and-forget and logs its answer, a
  dismissed dialog quietly. After `Invoke` or the dialog the thread serves its apartment's messages for
  `shell::HANDOFF_LINGER` (3 s) before leaving: neither has a `SEE_MASK_NOASYNC`, and a DDE or asynchronous handler
  takes the files through those messages.
- **A broken lookup is not "no apps"**: `shell_handlers_windows::handlers` answers a typed refusal, so the menu caches
  nothing and asks again next time, and F4 never reads it as "the chosen editor is gone".
- **"Choose another app" isn't offered over a program, script, or shortcut** (`windows_assoc_rules::runs_when_opened`:
  the default `PATHEXT`, `.ps1`, `.msi`, `.lnk`, `.scr`, `.reg`, …): its "Always use this app" would re-associate a type
  Windows runs.
- **A handler's icon is read only from a local location** (`place.rs`'s rule); one on a share gets Windows' generic
  program icon, so a right-click never reaches a server for an icon.

## Send to (`send_to/`)

"Open with"'s remembered apps (#772): the apps a person handed a folder or a mixed selection to, or picked with
"Other…", listed first in the submenu next time, for folders too. Finder has no such list; Total Commander's "Send to"
is the inspiration. macOS only in practice: the store and its commands are on every OS (like the open rules), but only
macOS's menus remember (the right-click submenu and the pane's ⌃O menu, #2019), and Settings' card hides behind
`openWithRules`.

- **Backend-owned**, like the open rules and for the same reason: the menu that reads and writes it is Rust's. The file
  is `send-to-apps.json`, `{ "version": 1, "apps": [{ "app": RuleApp, "lastUsed": <Unix seconds>, "letter": "P" }] }`
  (`letter` only on an app that has one, so a file without letters loads as it is), read on first use, cached, written
  temp+rename through `state_recovery` (`StateFile::SendToApps`; a file that won't parse, or carries another version, is
  set aside and the person told once). A hand edit that repeats an app or a letter, or runs past five, is tidied on read
  with a log line.
- **The list rules** (`list.rs`, tested on every OS): at most five without a letter, most recently used first; the same
  app (bundle id, case-insensitively, when both have one, else the path: `open_rules::rules::same_app`) never twice, and
  a reuse moves it up with the fresher path and name. A pick noted late never goes above a newer one (`note_used` places
  by `lastUsed`).
- **Letters** (`list.rs::set_letter`): an app can have one key, A–Z, for the pane's menu. A lettered app stays until
  it's removed or loses the letter, so it doesn't count toward the five. A letter doesn't reorder: an app that joins by
  getting one goes to the end, since that's no use of it. A letter another app has moves at once, and that app counts
  toward the five again. A reuse keeps the letter.
- **Found by bundle id first**, like a rule's app (§ "Open rules"): the id follows an app an update moved, so an app
  remembered at `~/Downloads/Foo.app` may later open `/Applications/Foo.app` once LaunchServices knows that copy. The
  saved path is the fallback for a bundle with no id, or a copy LaunchServices doesn't list.
- **What joins it** (`remember.rs`, tested on every OS): a pick from "Send to" or "Other…" always, and a listed app only
  when a row is a folder; a package counts as a file (macOS shows it as one). A listed app picked for files alone stays
  out: its type's list already offers it, and the list stays short for what it's for. Only a pick that launched (or
  started its copy) is remembered. The menu queues each pick with the time it was made, and one thread notes them in
  that order (`apps/desktop/src-tauri/src/menu/open_with/platform/macos_send_to.rs`), so two quick picks end with the
  second first.
- **Removal is by identity**: `send_to_remove(app)` matches the app as above, and one already gone is
  `SendToRefusal::NotListed`, so a double-click, or a list a menu pick reordered while Settings was open, can't take
  another app.
- **Revisions**: the store counts its changes this session, and every answer (`send_to_list`, `send_to_remove`) and
  every `send-to-changed` is a `SendToList` with that revision and a build number (`seq`). An answer and an event can
  arrive in either order, so a window keeps the highest revision it has seen, and at the same revision the highest `seq`
  (a late lookup's list is the same revision, checked).
- **The stall guard**: finding an app is a LaunchServices lookup plus a `stat`, and an app saved on a mount that stopped
  answering can hang either. LaunchServices' answer is checked against `counts_as_on_this_disk` before any `stat`, so a
  copy on `/Volumes/…` or in the Trash is passed over without touching the disk (the open rules gain this too). A saved
  path is still `stat`ed, since a copy on another disk is a deliberate fallback; that's what `lookup.rs` bounds: each
  lookup runs on its own thread, at most one at a time, cached per list revision and set of installed apps
  (`apps_changed_generation`, 30 minutes at most).
- **Stale while it revalidates** (`lookup.rs`' `Answer`): once any lookup has landed, no caller goes without. A caller
  that finds another lookup out (an app launched mid-right-click moved the key, or a lookup sits on a dead mount) gets
  the last answer as `Answer::Stale` at once, one whose own lookup runs past its budget gets it then, and the fresh
  answer serves the next call. A new key still waits up to the budget first, so the right-click after a pick shows the
  new order (a cold five-app lookup took 50–85 ms against the menu's 250 ms, measured on David's laptop, 2026-12-15. The
  menu draws a stale list as is; Settings lays it over the current entries (`host::carried_over`: a removed app stays
  gone, a new one reads not checked yet). Only the very first lookup can leave a caller with `Answer::Pending`: the menu
  then shows no remembered apps, and Settings shows each as not checked yet (`SendToAppStatus::NotCheckedYet`, never
  "isn't installed": nothing is known).
- **Settings corrects itself**: a Settings read that got a stale or no answer asked the lookup to call back
  (`Lookup::get_or_call_back`), so when it lands `host.rs` re-reads and sends `send-to-changed`, nothing polls. At the
  same revision the card keeps the higher `seq`, so a slow command answer can't undo the correction.
- **What the menu draws**: the entries the lookup finds, above the candidates and without repeating one
  (`apps/desktop/src-tauri/src/menu/DETAILS.md`, the "Open with on a folder" entry). A gone app is left out of the
  right-click menu, dimmed in the pane's menu, and shown as missing in Settings, never dropped from the file: it comes
  back with its disk.
- **What the pane's menu reads** (`host::list_for_menu`): Settings' list, waiting 500 ms at most, since a person is
  looking at it. A later answer arrives as `send-to-changed`.
- **Settings** lists and removes (`send_to_list`, `send_to_remove`) on a card titled "Remembered apps": the UI's name
  for the list, while the code keeps "Send to". There's no Add: an app joins from a menu. The card shows each app's
  letter; it's set in the pane's menu.

## Default app (`default_app.rs`)

- `open_path` (the command) passes straight through to `open_with_default_app(path, volume_id)`. `volume_id` is the
  volume the ROW lives on; a registered one answering `paths_are_os_visible() == false` refuses with `NotOnThisMac`
  before anything launches. That's the direct SMB share whose macOS mount went away: smb2 keeps browsing, the rows keep
  their `/Volumes/…` paths, and nothing lives there. The frontend can't see it (a stranded volume has no switcher row,
  so it classifies as `local`), which is why the check is here. An unregistered id (the search-results snapshot, a
  favorite) skips it.
- Then it runs `open` (`xdg-open` on Linux) to its exit under `cmdr_os_shell::subprocess::output_within` (15 s), off the
  IPC thread. A non-zero exit is `NotOpened { exit_code }`: `open` exits 1 for a missing file and for one no app takes
  alike (verified on macOS 27.0, `open /nonexistent…` in `default_app_test.rs`, 2026-11-03). ❌ Never read its stderr to
  tell them apart: the wording is the OS's. A spawn failure is `LaunchRefused { errno }`, the deadline `TimedOut`.
- Why it waits: a spawned-and-forgotten `open` hides every refusal, and Enter on a stranded share did nothing at all
  (ERR-NHM5T).
- Windows has no opener program: `ShellExecuteExW`'s default verb
  (`crates/cmdr-os-shell/src/platform/windows/shell.rs::open_with_default_app`, called by the Windows `launch` in
  `default_app.rs`) runs on its own 8 MB thread in a COM apartment (`on_shell_thread`, which logs an answer that lands
  after the deadline), under the same 15 s deadline, with `SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI`. The item is pinned
  ONCE as an ID list (`SHParseDisplayName`, then `SEE_MASK_INVOKEIDLIST`): a path handed on as text gets searched, so an
  extensionless `report` that vanished could start `report.exe` beside it. It starts in the item's own folder
  (`lpDirectory`), as File Explorer does, so a `.bat` or `.exe` doesn't run in Cmdr's working folder. The Win32 error
  code is `NotOpened.exit_code`; `ERROR_CANCELLED` (a cancelled UAC prompt, a dismissed picker) is `Cancelled`, which
  the frontend leaves quiet. A file no app is set to open (`ERROR_NO_ASSOCIATION`) gets the `openas` verb on the same ID
  list, so Windows' "How do you want to open this file?" picker appears, as in File Explorer. The path goes over in its
  PLAIN spelling (`crates/cmdr-os-shell/src/platform/windows_shell_path.rs`): an app handed the file reads it the Win32
  way, so a path with no faithful plain form (past 259 units, a name ending in a dot or space, a device name like `CON`)
  is refused as `NoPlainPath` before anything launches, ❌ never sent verbatim or with `\\?\` stripped. The same check
  backs "Show in File Explorer" (`apps/desktop/src-tauri/src/commands/file_actions/platform/windows.rs`).
- "Open with" (`apps/desktop/src-tauri/src/menu/open_with/mod.rs::launch_with`) asks the same question through
  `listing_paths_reach_other_apps`, since the menu knows the pane's listing, not its volume, and announces a refusal as
  `OpenWithNotOnThisMac`. Rows that need extraction (an archive's insides, a `.git` snapshot, a backup) skip it: the
  copy is what the app opens.
- The `playwright-e2e` build asks the volume the same way, then records into `crate::open_mock` instead of launching.

## Opening a selection (`open_selection/`)

`open_selection(paths, volume_id)` opens several files of one pane, in its order, each app started once with its files
(#2192). It never refuses as a whole: `OpenSelectionReport` names every file that stayed closed and why
(`StayedClosed`), and the frontend words it as one message. The frontend decides whether a selection comes here at all
(`apps/desktop/src/lib/file-explorer/pane/DETAILS.md` § "Enter on a selection").

- **Plan, then launch.** `plan.rs` is pure over the `Desktop` trait: per file, is it still there, which open rule names
  it, which app is its default, would opening it run it. Files with one app become one group, in the order of each app's
  first file. Only then does anything start, so a slow lookup can't start an app twice. The plan runs under 15 s plus
  100 ms a file; past it nothing opens.
- **The open rules hold as for one file** (§ "Open rules"): a rule's app comes first, shares a launch with the files
  that go to it by default, and when it's gone its files stay closed (`RuleAppMissing`) while the rest open. ❌ Never
  the default app in its place.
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
- **Windows**: the type's default handler (`shell_handlers_windows::type_default`), then one `IAssocHandler::Invoke` on
  a data object of all the files, as "Open with" does. An app registered for one file at a time is started once per file
  by the Shell, as File Explorer does. A default no handler stands for goes through the default verb, file by file. A
  type with no app is reported: the "How do you want to open this file?" picker, which Enter shows for one file, would
  come up once per file. A path with no plain spelling is found while planning, or it would hold back its whole group.
- **Linux**: `xdg-open` takes one file, so the app's own desktop entry is started
  (`crates/cmdr-os-shell/src/platform/xdg_mime/exec_line.rs`): once with every file for `%F` or `%U`, once per file for
  `%f` or `%u`, as the Desktop Entry spec has it. The default app is remembered per MIME type, ❌ never per extension:
  `a.tar.gz` and `a.gz` are two types. What no command here can start (`Terminal=true`, D-Bus only, no app the globs
  know, a `%f` inside a quoted argument, where `sh -c` would read a file's name as code) goes to `xdg-open` file by
  file, and so does an app's only file, so the desktop's opener keeps the last word. A started app that quits right away
  isn't noticed: nothing waits for it.
- The `playwright-e2e` build plans for real, then records each file in `crate::open_mock`.

## Open rules (`open_rules/`)

Cmdr's own "open with this app" list (#729, Total Commander's internal associations): each rule names extensions and up
to three apps, at least one, a `RuleRole` each (#2093), and they win over LaunchServices' default:

- **Open**: Enter, double-click, the context menu's Open, MCP's `open_under_cursor` (all `open_with_default_app`), and
  the "Opening in …" name. With no Open app, the default app.
- **View**: "View in app" (⌥F3, `view_in_app.rs`). With no View app, `noViewRule`, and the frontend runs "Open in app".
- **Edit**: F4, ⇧F4's new file, Multi-rename's name list, and theme files (all `open_in_editor`). With no Edit app,
  "Edit files in" (`behavior.textEditorApp`).

macOS only for now: the capability `openWithRules` is off on Linux (no rules) and on Windows (#729's O4, the Shell's
handlers, like § "Open with on Windows"). Everything above the `platform/` seam is portable and tested everywhere, and
the commands are registered on every OS; the Linux and Windows arms find and list no apps.

- **Backend-owned.** The rules live in Rust (`open-with-rules.json`, `store.rs`), not in the frontend's settings store,
  because the open path that follows them is Rust's (`default_app.rs`), and so is the menu's "Cmdr rule for .ext files"
  (#729 O2): one owner, one lock, and Enter never waits on a webview. Settings and the menu change them through one
  function (`host::change`, with `rules.rs`' `save_rule` / `remove_rule` / `set_for_extension`), which writes and then
  broadcasts `open-rules-changed` with the whole list. "Cmdr rule for .ext files" has no IPC command: only the native
  menu asks it.
- **One lookup per role: `rules::app_for_extension(rules, key, role)`.** A rule with no app for the role answers as no
  rule there, so a rule meant only for F4 leaves Enter, "Opening in …", the context menu's "Open in {app}", and the
  "Cmdr rule" submenu's checkmark alone. ❌ Never hand a caller the rule to read its `open` itself: that's why the store
  has no lookup that answers a whole rule.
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
  frontend's toast offers "Open in {the OS default app}" (`open_path_ignoring_rules`, named through
  `default_app_name(path, ignore_rules: true)`) and the rules page. Silently falling back to the default app would break
  the rule the person set, with no sign why. The lookup runs under a 5 s deadline (`RULE_APP_TIMEOUT`, a `stat` of a
  saved path on a dead mount); past it the answer is `TimedOut` and nothing opens, for the same reason. Each role has
  its own refusal and its own way past it: View answers the same `RuleAppMissing`, and "Open in app" (`open_path`) is
  what no View app would have done; Edit answers `OpenInEditorError::RuleAppMissing`, and
  `open_in_editor(…, ignore_rules: true)` goes on to "Edit files in". ❌ An Edit rule's missing app never resets that
  setting; only the setting's own missing editor does (§ "Text editor").
- **"View in app"** (`view_in_app.rs`, #2093) launches like Open: the same volume check, `open -a`, refusals, and E2E
  recording. A file only a route serves (inside an archive) goes to the View app as a read-only copy instead, through
  "Open with"'s own path (`apps/desktop/src-tauri/src/menu/open_with/mod.rs::launch_on_copies`), so `opened` means the
  copy is on its way and the `open-with-*` events (toasts, the password prompt) say how it went. A folder in there
  answers `noViewRule`, and "Open in app" says why it won't open. Without a View app such a file gets "Open in app"'s
  refusal, ❌ not a copy: ⌥F3 is then exactly that command. The command hands the copy launch in, since the menu sits
  above this module.
- **The launch is `open -a <app> <file>`** through the same `run_opener` as the default-app open: the exit code is the
  answer, under the same 15 s deadline. The `playwright-e2e` build resolves the rule the same way, then records the file
  into `crate::open_mock` (the file only, like every other recorder).
- **The "Opening in …" toast names the rule's Open app** (`default_app_name`), or nothing when it's gone: the open's own
  refusal toast replaces it.
- **The editor's app chooser** (`apps_for_extensions`) is LaunchServices' handlers for each extension's type
  (`LSCopyAllRoleHandlersForContentType`, every role, as Finder's "Open with" lists), intersected across the extensions
  by bundle id, installed copies only, sorted by name. `isDefault` marks the app that is the default for EVERY extension
  asked about. ❌ Not `URLsForApplicationsToOpenURL:` on a made-up path: it answers zero apps (§ "Text editor"). An
  extension no app declares gets a dynamic type with no handlers, so only "Choose an app…" is offered.
- **Settings views time out whole** (`VIEWS_TIMEOUT`, 5 s): past it, every rule reads as "app not found", since the
  lookup that hangs is an app saved on a mount that stopped answering, which couldn't launch either.
- **The menu's "Cmdr rule for .ext files"** (macOS): `open_rules/platform/always.rs` holds the submenu as data (one
  shared extension, the candidates with the rule's Open app checked, "Other…", "Stop") and what an item ID means; the
  pick (`apps/desktop/src-tauri/src/menu/open_with/platform/macos_always.rs`) opens the files with the app like any
  "Open with" pick, saves through `host::change` with `set_for_extension`, and emits `open-rule-set-by-menu` for the
  toast. The offer is asked with the candidates, off the main thread.

## The Share submenu (`share.rs`)

The file context menu's `Share` is an inline submenu, one item per service macOS offers for the right-clicked rows, the
way Finder and Nimble Commander draw it. `enumerate_offer` enumerates, off the main thread on the menu's fact pool (it
reads each file's attributes, a round trip on a share); `arm_offer` hands the answer to the main thread, where the click
reads it; `apps/desktop/src-tauri/src/menu/share_submenu.rs` draws; `perform_offered` runs the pick. AirDrop, Mail,
Messages, Notes, and every installed share extension come from the system; Cmdr contributes the file URLs and the item
order macOS gave it.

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
`NSPasteboardWriting`); a file URL is what makes every service send the FILE rather than a rendering of it, and it's
what Finder hands over for the same gesture. A path that isn't valid UTF-8 is dropped from the list rather than sinking
the whole share.

**A click is routed by INDEX, and the offer is kept alive in a thread-local.** Menu ids are `share-service:<index>` into
the offer that filled the menu, and `OFFERED` holds both the `Retained<NSSharingService>` list and the very `NSArray`
they were enumerated for, so the pick performs on the items macOS vetted rather than on a re-read of the selection. The
index (not the title) is the key for the house reason: a title is macOS copy in the system language, and two extensions
may well share one. Thread-local rather than a `static` because `Retained` is neither `Send` nor `Sync`; both ends take
a `MainThreadMarker`, which is also what pins fill and read to the same thread.

**Cost on the popup path**: about 11 ms warm, ~190 ms on the first enumeration of the process while LaunchServices wakes
up (measured on macOS 26.6.2, 2026-09-09). Uncached on purpose: the enumeration is per-selection and must be fresh, and
the cold bill is the same one `compute_open_with_choices` already pays here.

**Each item's icon is the service's own `NSImage`, straight from the live offer** (`offered_image`), never drawn to
pixels: `apps/desktop/src-tauri/src/menu/context_menu_icons.rs` copies it, sizes the copy to 16 × 16 pt, and puts it on
the item through the one door every menu image takes (`apps/desktop/src-tauri/src/menu/DETAILS.md` § SF Symbol icons).
The copy matters because the image is shared with the system.

**Which rows may be shared at all is the FRONTEND's answer**, arriving as `PaneContextMenuFacts.canShare`. A service
needs a real file behind the URL, which rules out phones, the SMB host list, an archive's insides, and the virtual
`.git` portal, while the search-results snapshot (real files, no folder of its own) is fine. That mix isn't a single
volume-kind lookup, so it lives in `apps/desktop/src/lib/file-explorer/pane/volume/row-capabilities.ts::rowIsOsVisible`.
`Share` needs one more yes on top of it: a non-empty enumeration.

## Open terminal here (`terminal/`)

Layout: `src/terminal/wire.rs` holds the wire types, and is the whole module on Linux; `terminal/mod.rs` is the shared
core (the generic `KnownTerminal<R>` / `TerminalChoice<R>`, the fallback rule `resolve_choice`, and the volume refusal);
`terminal/platform/` is a seam with a macOS and a Windows arm, with pinned signatures;
`terminal/platform/windows_table.rs` is Windows' pure half (table, setting parse, `launch_plan`), compiled into every
OS's test build so its tests run on a Mac. No Linux arm: the rest of the module and its three commands are gated on
macOS and Windows, and the `open_terminal_here` capability hides every surface on Linux.

Both arms answer `TerminalAppList.default_id`, the app the default launches here, so the frontend never names an OS's
terminal (`apps/desktop/src/lib/open-terminal/DETAILS.md`).

### macOS

macOS has no system-wide "default terminal" setting. Finder's own "New Terminal at Folder" service is hardcoded to
Terminal.app, and iTerm2 works around that by installing its own service. So Cmdr carries a table, the way VS Code,
Marta, and Raycast do.

The external paper trail behind the table (every bundle id's source and date, why each app gets the recipe it gets, and
the per-app window-vs-tab survey) is `docs/notes/terminal-launch-sources-2026-09-04.md`. Read it before adding an app.

- **`KNOWN_TERMINALS`** holds bundle id, display name, and a `LaunchRecipe` for Terminal, Alacritty, Ghostty, Hyper,
  iTerm2, kitty, Warp, and WezTerm. Every bundle id carries its verification source and date in the doc comment above
  the table; a new entry owes the same. Adding one is a single struct literal, nothing else.
- **Three recipes, because three shapes of app exist.** `FolderAsDocument` (`open -b <id> <dir>`) covers everything that
  registers as a folder handler. `WorkingDirectoryFlag` (`open -n -b <id> --args --working-directory <dir>`) is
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
  renders and again at launch time. ❌ Never a `/Applications` scan, and no "Refresh" button, because there's nothing to
  refresh.
- **Icons come from the bundle's own `.icns`** (`open_with::app_icon_data_url`, shared with the text editor row), not
  from the OS icon provider: a plain file read needs no TCC permission and can't descend into a FileProvider XPC chain
  deep enough to overflow a blocking-pool thread's stack.
- **The path-less refusal keys on the volume**, not the path string: `paths_are_os_visible()` is the same reading Quick
  Look and the drag commands take, so an OS-mounted share says yes and MTP, ADB, and a share whose mount went away say
  no. An unknown volume id is an unmount race rather than a verdict, so it assumes yes.
- **Both commands answer with a variant, never a sentence.** `OpenTerminalOutcome` separates `opened` from
  `app_missing_opened_terminal_instead` (the chosen app was uninstalled, so Terminal opened instead) and
  `not_a_local_path`; `OpenTerminalError` is the "couldn't answer at all" half.
- **The chosen app is passed in, never read here.** The frontend owns the settings store; Rust's own loader is the
  startup-time read only (`apps/desktop/src-tauri/src/settings/CLAUDE.md`). Both commands take the stored value as an
  argument.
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
  (Store execution aliases), the system folder (`GetSystemDirectoryW`), `%ProgramFiles%\PowerShell\7`, then local `PATH`
  entries (UNC entries skipped: a probe there can wait on a server). ❌ Not `metadata`/`exists`: `wt.exe` is an app
  execution alias, a reparse point that following fails on.
- **The folder is the process's working directory, ❌ never an argument.** Windows Terminal gets `-d .`: it splits its
  whole command line on `;` into subcommands, so a folder like `a;b` would run as two. The shells get no arguments and
  `CREATE_NEW_CONSOLE`. A custom `.exe` pick launches like a shell (the flag is ignored by a GUI program). `launch_plan`
  and `command_line` are pure and tested.
- **The folder's plain spelling** (`AppPath::to_native_plain`): a working directory takes no `\\?\` form. A folder whose
  plain form names a different folder (trailing dot or space, a device name) or runs past 259 units answers
  `OpenTerminalOutcome::NoPlainPath`, ❌ never sent verbatim.
- **`CreateProcessW`, ❌ not `std::process::Command`**: `Command` hands the child Cmdr's std handles whenever Cmdr has
  any (a dev run, a console launch), so a shell on its new console would talk to Cmdr's pipes, and it lets inheritable
  handles leak. Here nothing is inherited.
- **Icons are the Shell's own for the `.exe`**, asked on the icon threads (`icons::platform::native_icons`), ❌ never on
  the blocking pool thread the command runs on: that would leave it in an STA nothing serves. **`is_running` is always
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
    `public.plain-text` and none of `public.text`, `public.utf8-plain-text`, or `public.source-code`. Plain text is the
    one query that lists it, and a union with those types adds nothing.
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
- **Bundle ids compare case-insensitively.** Finder's "Change All" stored the default as `com.apple.dt.xcode`, while the
  APIs answer `com.apple.dt.Xcode`.
- **The system default** is `LSCopyDefaultRoleHandlerForContentType("public.plain-text", kLSRolesAll)`. Its id is left
  out of `apps` (it's the "System default (…)" row), and a choice that pins it by id gets a row of its own. A listed id
  counts only while its bundle is on disk: LaunchServices keeps answering for a deleted bundle until it notices.
- **The pick rule: store the bundle id unless the user deliberately picked a different copy than the one LaunchServices
  would launch.** The frontend passes the picked path to `list_text_editors` and stores `chosen_id`. A pick becomes its
  bundle id when that id resolves to the very bundle picked, compared after `std::fs::canonicalize` (the dialog's
  spelling and LaunchServices' can differ by a symlink or a trailing slash), and stays a path otherwise. When either
  side runs through `AppTranslocation/` (a quarantined download macOS runs from a randomized read-only mirror), its path
  says nothing about where the original sits, so the `.app` folder name decides instead: the id already matched, and
  only a copy renamed on purpose is a different one. That's `is_same_bundle`. Translocation is real here: Sublime Text
  and VS Code, both downloaded through a browser, ran from `AppTranslocation/` while
  `URLForApplicationWithBundleIdentifier:` and `NSRunningApplication` reported `/Applications` (same machine and date).
- **A chosen app that's gone** (a bundle id that no longer resolves to a bundle on disk, or a path that isn't a
  directory) gets the file opened with `open -t` and the outcome `chosen_app_missing_opened_default_instead`. An app on
  a volume that's unmounted right now reads as gone too.
- **`opened` means `open` took the request, never that a window appeared.** The first launch of a freshly downloaded VS
  Code exited with no window while `open -b` still exited 0; on a retry, `open -b com.microsoft.VSCode <file>` and
  `open -a "/Applications/Visual Studio Code.app" <file>` both opened the file (same machine and date). Both forms work,
  so bundle ids keep `open -b`.
- **What's verified about `open -t`**: with Xcode set as the plain-text default through Finder's "Change All", `open -t`
  launched Xcode, matching the resolved default. "Change All" writes an all-roles handler (`LSHandlerRoleAll`), so this
  can't tell `kLSRolesAll` from `kLSRolesEditor`: a role-specific override (from `duti`, say) could name one default
  while `open -t` launches another. Unverified.
- **Everything in the report after the launch runs after it, and only when something reads it**: the app's name when the
  outcome is a fallback or the caller asked about other editors (`report_needs_app_name`), and whether other editors
  exist only when asked. That query uses ids and installed-ness only, ❌ no names or icons: all of it shares the
  launch's 5 s deadline, and a deadline expiring after `open` spawned would word an editor that did open as a timeout.
- **Cost** (debug build, same machine and date): the editor query is 0.3 ms warm and 7–14 ms as a process's first
  LaunchServices call. `list_text_editors` with six apps, the default, names, and icons took 371 ms in a cold test
  process and 57 ms warm, nearly all of it icon decoding.
- The `playwright-e2e` build records the FILE into `crate::open_mock` instead of launching, whatever the choice, so
  every `e2e_opened_paths` consumer is untouched. On macOS that's `text_editor/platform/macos.rs`'s own `launch`; off
  macOS it's the command's E2E arm.

### Text editor on Windows (`text_editor/platform/windows.rs`)

- **The list is the Shell's plain-text handlers** (`shell_handlers_windows::apps_for("txt")`, what File Explorer's "Open
  with" offers for a `.txt`); its marked default is the "System default (…)" row. `system` opens the file in that
  default whatever the file's own type, as `open -t` does; with no plain-text handler at all, the file's own default
  app.
- **Three shapes in one string, decided in `text_editor/platform/windows_rules.rs`** (pure, tested everywhere): the
  sentinel, a listed handler's id, or an absolute program path from "Choose an app…". A listed id wins, since a classic
  handler's id IS its program's path, so a pick of a listed program stores the handler. A choice naming nothing any more
  (an uninstalled handler, a deleted program, a macOS bundle id) falls back to the default with
  `chosen_app_missing_opened_default_instead`.
- **A handler gets the file through `IAssocHandler::Invoke`; a picked program starts with the file as its one
  argument**, quoted by `std::process::Command`, in the file's folder. ❌ Never a hand-built command line.
- A path with no plain spelling is `OpenInEditorError::NoPlainPath` before anything launches, worded as Enter's.
- **F4 never runs a file.** With no plain-text handler, or with the lookup broken, "the system default" is Notepad from
  the system folder with the file as its one argument (`DefaultEditor::Notepad`), or `LaunchRefused` if it's missing; ❌
  never the file's own default verb, which on a `setup.exe`, `.bat`, or `.ps1` RUNS it. A broken lookup also keeps a
  stored handler (it's tried as it stands) rather than resetting it.
- A picked editor counts as there when it's a file or an app execution alias (`platform::files::is_file_or_alias`): a
  packaged editor picked from `%LOCALAPPDATA%\Microsoft\WindowsApps` fails `is_file`.

## Finder tags (`tags.rs`, `tags_io.rs`)

What a tag is, why reading them is deferred, and how the listing carries them forward across a re-stat:
`crates/cmdr-listing/DETAILS.md` § "Finder tags". This is the app's half: reading and writing the xattr.

**Split.** `tags.rs` is pure (the plist both ways, the toggle rule, the applied-colors rule, the skip vocabulary).
`tags_io.rs` is the I/O, through `Volume::read_xattr_many` / `write_xattr`, so a direct SMB share reads over smb2 and
works with its macOS mount gone. It's macOS only: elsewhere `tags_io_off_macos.rs` takes the module's name and its
commands answer "nothing to do", so callers stay `#[cfg]`-free. ❌ `cmdr_fs::finder_tags::read_tags` (a local
`getxattr`) is for a caller already in OS paths, a custom folder's icon, and never for a row.

**Which volume.** `tag_store_for` asks `VolumeManager::resolve` about the row's PARENT with the listing's volume id:
`photos.zip` is a file on the drive, and resolving the row itself would route to the archive inside it. A routed or
undecided parent (an archive's insides, the `.git` portal, a restic view) stores nothing, and neither does a backend
without xattrs. With no listing to ask (a search hit), the registered volume with the longest root over the path
answers. A batch resolves each folder once.

**Timeouts.** Every wait is on the reply, ❌ never the work (`timeout_detached_typed`): the read or write lands behind a
reply that gave up, and it's the work that patches the listing. The wait is `io_budget(state, tier)`: the 2 s read and 5
s write tiers on a disk or an OS mount, at least 10 s on a live session, whose transport tells slow from dead. All reads
share `TAG_READS`, a `BlockingBudget` of four (the listing engine's sweep reads through `read_chunk`, one permit per
500-path chunk, via the `TagReader` seam in `apps/desktop/src-tauri/src/host_wiring/listing/tags.rs`; there is no
frontend sweep), so a sweep chunk that outran its reply keeps its place and a slow share slows the sweep down rather
than piling up behind it.

**Reading for display.** Paths a listing just named, so `XattrReadMode::AssumePathsExist` (rows no listing holds go
through `read_chunk` with `Verified`: a results pane's file may be long gone, and keeps its dots). Decision/Why: a
steady cost whatever share of the folder is tagged: about 10% slower than `Verified` at 5% tagged, about twice as fast
when every file is, with a tighter p99 under load, and a row gone since the listing is the same answer ("no tags").
Numbers: `docs/notes/smb-finder-tags-2026-10-31.md`; a whole-folder sweep on a direct share spreads over extra sessions
(about 2× on a QNAP): `docs/notes/smb-finder-tags-2026-12-20.md`. ❌ A failed read leaves its path out of the update
rather than reading as empty: the listing replaces unconditionally, so a dropped connection would otherwise blank every
dot in the pane.

**Write path.** `tags_io::write_tags` encodes the full desired set as a **binary** plist
(`plist::Value::to_writer_binary`; `plist` defaults to XML, which is NOT Finder-compatible) of `"Name\nN"` strings
(always with the `\nN` suffix, even color 0, matching Finder) and writes it through the volume. The encode↔decode
round-trip is verified **semantically**, not byte-for-byte against a Finder reference, since valid bplists differ in
object-table ordering and dedup.

**Clearing writes, ❌ never deletes.** An empty set is the 42-byte empty-array plist, on every volume. It's what macOS's
own API leaves behind (verified on macOS 27.0.1, `NSURLTagNamesKey` = `[]`, then `xattr -px`, on APFS, 2026-10-31;
`tags.rs::clearing_encodes_to_the_empty_plist_macos_writes` pins the bytes), and it's the only thing that works on a
QNAP, which answers success to a delete and keeps the attribute (`crates/cmdr-smb/DETAILS.md` § "Extended attributes").
So the empty array reads as no tags everywhere. A file already in the target state is not written, whichever write got
it there: no attribute or an empty array counts as cleared, and the merge writers compare first, since a stream write
bumps the date on a `streams_xattr` server.

**Where the menu offers tags.** Only where the volume stores xattrs (`Volume::supports_xattrs`, published as
`canStoreXattrs`) and the row is a real entry on it (`PaneContextMenuFacts.can_tag`, the frontend's `rowCanHoldTags`).
Decision/Why: hiding an action that can't work beats explaining after the click, so a phone, an ADB device, an SFTP or
WebDAV server, an archive's insides, or a `.git`-portal row shows no circles. Keyed on the capability, ❌ never a list
of backends, so a new protocol-only backend (S3) hides them for free. A direct SMB share keeps them with or without its
mount, unless the server has no named streams (a plain Samba, asked at connect). (A deliberate unmount unregisters the
volume, so "without its mount" means one proven dead while the session lives:
`docs/notes/smb-finder-tags-2026-10-31.md`.) A macOS-mounted filesystem that can't store xattrs still shows them; only
trying can tell.

**Two readers.** `parse_tags_plist` is lenient, for display: a bad plist or a non-array root reads as no tags, and
non-string elements are dropped. `tags_io::read_for_merge` is the write path's: `XattrReadMode::Verified`, so a missing
file is an error, then `parse_tags_plist_strict`, and a typed `TagReadError` (`Unreadable(VolumeError)` /
`Gone(VolumeError)` / `Undecodable`) otherwise. Decision/Why: a read-modify-write that took "couldn't read" for
"untagged" replaced every tag on the file with the one being toggled (#541; reachable through write-without-read
permission, an ACL, or a value another tool wrote oddly). Every merging write (`tags_io::toggle_colors`, the MCP `set`
and `toggle`) goes through it and SKIPS a file it refuses, listing it in `TagToggleOutcome.skipped`; a skipped file also
stays out of the all-have decision. `report_skips` logs each one and emits `tags-skipped { count, gone }` to the main
window, which raises the `fileExplorer.tags.skipped` warning toast, or `fileExplorer.tags.gone` for files that aren't
there anymore (`TagReadError::Gone`; "check that you can open it" would send someone after a deleted file)
(`apps/desktop/src/lib/file-explorer/pane/file-operations/tags-skipped-toast.ts`). Pinned in `tags_write_test.rs`
(malformed, non-string element, mode `0200`, mixed selection).

`tags_io::toggle_colors(volume_id, paths, colors)` is the higher-level op behind both triggers: it reads each path's
current tags, works out every color it was given in memory (so two colors are still one write per file), applies
Finder's multi-file rule (if EVERY path already carries the color, remove it from all; otherwise add the canonical
system tag — `Red\n6`, …, `Gray\n1` — to every path that lacks it), preserves all other tags, skips rewriting files
already in the target state, and returns the new per-path sets. The `toggle_tags(listing_id, paths, color)` IPC command
wraps it in the write tier above and feeds the result to `Listings::apply_row_facts` (`RowFacts::Tags`) so the panes
refresh immediately. A same-color _custom_ tag counts as "applied" (no duplicate system tag is added; removing strips
every tag of that color).

**D11 — never touch `com.apple.FinderInfo`.** The write path touches ONLY `_kMDItemUserTags`. That 32-byte `FinderInfo`
blob carries `kHasCustomIcon` (`0x0400` at offset 8, see `apps/desktop/src-tauri/src/icons/per_path.rs`) plus
type/creator codes; zeroing it would destroy custom folder icons and break `custom_folder_icon`. Modern Finder reads
tags straight from `_kMDItemUserTags`, so the dot/color shows without the legacy label bits — verified to survive in
`tags_write_test.rs::tagging_preserves_finder_info_custom_icon_flag`. A write is atomic per attribute, so a single file
is never half-written; a multi-file toggle that fails mid-loop leaves earlier files updated and propagates the error
(the IPC command logs it rather than surfacing a hard failure — tags are low-stakes and the panes still reflect what's
on disk).

**Every tag write is undoable from the operation log, also after a crash in the middle of it.** One action is ONE `tag`
operation (`TagWrites`, `tags_journal.rs`), with its initiator: the keyboard command and the menu circles as `user`, the
MCP `tag_in_pane` tool by caller. Every writer (`apply_merge` under `toggle_colors` and `edit_tags`, and `clear_tags`)
works out all its writes first and hands them to `tags_io::write_files`, the ONE place that writes tags: it opens the
operation with the first write, and puts a chunk of up to 256 files in the history, each with the raw value it holds and
the one it's about to get, before it writes the first of them (`crates/cmdr-operation-log/DETAILS.md` § "A metadata
write is recorded before it happens"). A failure partway keeps the files before it. ❌ No writer writes a file whose
current value it couldn't read: that file is a typed `TagSkip` in the outcome (`TagReadError::Unreadable`), because a
write with no before can't be undone. Why bytes, why the empty array stands in for "no attribute", and the undo's
recheck: `crates/cmdr-operation-log/DETAILS.md` § "A tag write restores the exact prior value".

**Other clients' tags.** The share watcher opts into the metadata bits (`smb2::WatchOptions::metadata`), and a change on
a row asks `ListingHost::row_xattrs_may_have_changed`, which `tags_io::refresh_rows` answers by reading those rows again
for any pane showing their folder. Apart from `directory_changed` because a re-stat can't see a tag: no new size, and on
a QNAP no new date either. A pane on an OS-mounted share hears no such thing: FSEvents on `smbfs` sees only this
machine.

**Rows no listing holds.** Every write here, landed or refused partway, and every `refresh_rows` names its files through
`FromApp::tags_may_have_changed`, before any listing is asked: a search results pane shows rows of no listing
(`apps/desktop/src/lib/search/DETAILS.md` § "Tags on a snapshot's rows").

### Named tags: the tag editor (`tag_editor/`, `known_tags.rs`)

The ⌃T popover (`apps/desktop/src/lib/file-explorer/tags/CLAUDE.md`) reads and writes through here. The codec and the
"same tag" rule are `cmdr_fs::finder_tags` (`crates/cmdr-fs/DETAILS.md` § "Finder tag names"), so a name matches the
same way in the summary, the apply, the suggestions, and the rename.

- **`get_tags_on_selection`** reads like a write reads (`read_for_merge`, strict), so the tri-state rows describe
  exactly what an apply merges into; an unreadable or undecodable file counts as `unreadable`, a deleted one as `gone`,
  and the apply skips both. Past the read tier it answers `timed_out` with an empty summary, and the popover shows no
  rows (a "still reading" note and Try again): listing suggestions over an unread selection would offer its own tags as
  absent.
- **`edit_tags`** (`tags_io::edit_tags`): the staged adds and removes, applied to each file's tags AS READ, then one
  write per file, ONE journaled `tag` operation credited to the person. Its id comes back for the toast's Undo.
- **Suggestions** (`tags_io::known_tags`): every tag a pane showed (`read_on_group` notes them) or a write left, kept in
  `known-tags.json` in the data dir (private to the user, written atomically, capped at 2,000 names), plus a READ-ONLY
  look at Finder's lists through CFPreferences (`com.apple.finder` `FavoriteTagNames`, and `FinderTagDict` where macOS
  keeps one: absent on macOS 27.2.1, 2026-12-20), plus the seven colors. ❌ Suggestions never decide what a row shows,
  and nothing writes Finder's preferences: a rename leaves Finder's sidebar list alone, and its dialog says so.
- **System color names in every language** (`tag_editor/platform/macos_color_names.rs`, `get_system_tag_color_names`):
  Finder's own string table, so the frontend's one `isSystemColorTag` knows "Piros" is red whatever the languages. The
  same answer names red in the language this Mac speaks (`current_red`, for the search dialog's example): the first of
  the `AppleLanguages` the table has, matched by `tag_editor/platform/color_names.rs`, which also tries Apple's older
  locale names (`zh_CN` for `zh-Hans`, `zh_TW` for `zh-Hant`, `no` for `nb`). ❌ No fallback to English: an unknown name
  is `None`.
- **Rename** (`count_tag_rename`, `start_tag_rename`): the engine's `tag_rename`
  (`crates/cmdr-operations/src/tag_rename/CLAUDE.md`). The Spotlight scope (`macos_spotlight.rs`) runs
  `mdfind -onlyin <volume root> "kMDItemUserTags == '<name>'cd"` on a local volume and keeps the hits that belong to
  that volume (another drive mounted inside it is its own volume, and one operation writes through one). `mdfind` runs
  bounded (`run_bounded`): killed past 30 s or when the dialog stops its count, so a hung `mds` can't hold the dialog or
  the start. The count answers a typed `TagRenameCountRefusal` (`notSearchableHere`, `spotlightTimedOut`,
  `spotlightUnavailable`, `couldNotCount`, `stopped`), and the dialog words each one.
- **Merge color** (`known_tags::merge_color`, in the count's reply and the MCP `tag_in_pane` tool's `rename`): Finder's
  registry color for the new name, else the color the files in scope carry (the walk's first hit), else the last color
  Cmdr saw. Suggestions take Finder's color the same way: Cmdr's is only the last it saw, Finder's is the tag's one
  sidebar dot.

### Finder tags MCP consumer

The MCP `tag_in_pane` tool wraps `tags::toggle_colors` / `set_tags` (and `system_color_name` for canonical names), plus
`add` / `remove` through `tags_io::edit_tags` and `rename` through the engine's `start_tag_rename` (the sink is the
engine host's own, `operation_sink`; `crates/cmdr-tools/src/actions/tags_named.rs`), resolving target paths off the pane
state and refreshing via `Listings::apply_row_facts` (`RowFacts::Tags`). `set` and `toggle` merge, so they skip
unreadable files and name them in the tool result; `clear` keeps nothing, so it overwrites a value it can't decode, but
it skips a file it can't READ the same way, since a write with no known before couldn't be undone. `cmdr://state` file
entries also surface a `[tags:…]` marker mirrored from `PaneFileEntry.tags`. See
`crates/cmdr-tools/src/resources/DETAILS.md`.

## Threading

The 8 MB-stack OS thread pattern (instead of rayon) for macOS framework calls is in `framework_pool.rs` as the
reference, a bounded pool shared by sync status and the file context menu's slow facts. The reasoning: NSURL
resource-value lookups and FileProvider queries make synchronous XPC round-trips that can consume deep stack frames
through FileProvider override chains (iCloud, Dropbox), exceeding rayon's 2 MB worker stack; running them on rayon would
also starve the pool, which should stay reserved for CPU-bound work.

A per-call `std::thread::scope` isn't good enough on its own: those calls can block forever, so the threads have to be
pooled and hard-capped or they accumulate (21-23 of them in the 2026-07-31 wedge). The pool compiles on every OS: the
"Tell me about this" card (`apps/desktop/src-tauri/src/about/pool.rs`) runs its `lstat`, xattr, and file reads on its
own `about_facts` pool on Linux too, where a dead mount wedges a thread the same way.
`apps/desktop/src-tauri/src/icons/` (a separate top-level module) follows the same rule for `fetch_path_icons`.

How it grows (`Inner::needs_worker`): a submit adds a thread when the queue holds more jobs than idle workers AND fewer
than `target_workers` are available, never past `max_workers` for the pool's whole life.

- **Idle workers are counted against the queue**, ❌ never "any worker idle": a burst submitted at once otherwise saw
  the one worker it had just spawned (not yet on its job) as idle and queued every later job behind it, so a card's
  dozen rows ran one at a time (found 2026-11-13, a host test for the card pool).
- **A wedged worker** (`wedged_after`, on one job) stops counting and is reported once by the call it last named.
- **`spare_after`** (optional, the card's `about_facts` pool only) lets a worker merely SLOW on one job stop counting
  too, so the next caller's quick jobs get threads instead of queueing behind a cold git walk or a receipt lookup. Why:
  with four workers held by one card's slow rows, the next card's rows all timed out at their 1 s budget
  (`about::tests::a_slow_card_cant_starve_the_next_cards_rows`). The ceiling still bounds what a dead mount can strand,
  and the threads stay for the process's life, so a pool that sets it grows to `max_workers` under sustained slow load.
  The other pools keep `None`: their callers ask one batch at a time.

## Tag analytics

`toggle_colors` reports `tag_toggled` at its single exit, so all three triggers (the seven keyboard commands, the
context-menu circles, and the MCP `tag_in_pane` tool) are covered without any of them having to remember. The trade is
that the event can't say WHICH trigger fired; a `surface` parameter would have meant threading one through every caller
and every test for a question none of them asks yet. ❌ The `color` prop is the Finder palette's canonical name (a
closed set of seven), never a tag's own text, which is user-authored content. Props:
`apps/desktop/src-tauri/src/analytics/DETAILS.md` § "Starter event set".
