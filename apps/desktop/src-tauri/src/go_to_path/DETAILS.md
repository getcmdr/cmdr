# Go to path details

Depth and rationale. `CLAUDE.md` holds the must-knows; the decision rationale and v1 limitations live here.

## Key decisions

- **The backend owns all path resolution; the frontend is a thin presenter.** One `resolve` call serves three callers:
  the live as-you-type warning, the actual jump, and the clipboard-prefill check. A single resolution path means the
  preview and the action can never drift (AGENTS.md principle 3, "smart backend, thin frontend").
- **`..` means what the volume holding the path means** (David's OK 2026-11-21). The rule and its cells: `crates/cmdr-fs/DETAILS.md` § "Typed `..`: the volume answers it".
  - A relative input's LEADING `..`s step up from the pane's folder by text, clamped at the root, as the pane's own
    `..` row and a shell's `cd ..` do: "up from where I am". From a pane inside `/x/link`, `../y` is `/x/y`.
  - Every other `..` asks the volume through `Volume::parent_for_dot_dot`. The local POSIX disk and SFTP answer the
    link target's parent when the last name before the `..` is a symlink (`cmdr_fs::volume::dot_dot`), so
    `/x/link/../y` lands on the target's sibling, as `ls /x/link/../y` does. Windows keeps the lexical default: Win32
    resolves `..` by text before the disk sees it, through junctions and directory symlinks alike, so `C:/x/link/../y`
    is `C:/x/y`. SMB, S3, MTP, ADB, archives, and virtual volumes have no links (or resolve by text) and stay lexical.
  - Faithful by default: only a `..` that crosses a link changes the text, and `crossedLink` tells the dialog so it
    can show where the text really leads (the `info`-tone preview line). That's why this isn't `canonicalize`, which
    needs the whole path to exist (breaking nearest-ancestor) and rewrites every link in the shown path into something
    the user didn't type. A name that doesn't exist is no link, so `<dir>/nope/..` is `<dir>` and a missing tail still
    reaches its nearest existing ancestor. `metadata()` still follows links for the file-vs-dir classification, so a
    symlinked dir navigates into the link path and the listing follows it, correct and intended.
  - A `..` above a root clamps there for a person (go-to, the CLI) and is refused for an agent (`OffRoot`, the MCP
    tools' rule for anything ambiguous: `crates/cmdr-tools/src/agent_path.rs` turns it into the typed `pathOffRoot` tool error).
- **Every answer is an app path** (`cmdr_fs::typed_path` builds it with `AppPath` arithmetic, never `std::path`: a
  scheme-rooted pane's `sftp://h:22/srv` kept its `//`, #1314 item 1). On Windows a typed `C:\Users\test_user_1`,
  `~\Documents`, or `\\server\share` comes back as `C:/Users/test_user_1/…` or `//server/share/`, and a person's names
  lose their trailing dots and spaces as Explorer's address bar drops them (`from_person_typed`'s rule). `~` expands per
  the grammar (`cmdr_fs::tilde`, #1109).
- **A Windows 8.3 short name is spelled long** (#1337): a typed or pasted `C:\Users\LONGNA~1\…` would open under its
  short spelling while every listing, the index, watchers, and favorites name the folder by its long one.
  `AppHost::resolve_typed` ends with `spelled_as_listed`: for a local path holding a `~` on a Windows host only, the longest
  EXISTING prefix goes through `GetLongPathNameW` (`cmdr_fs::app_path::expand_short_names`, which refuses a missing
  path) and the missing tail stays as typed (`long_names.rs`). It runs on the blocking pool inside the resolve's own
  deadline, since the call reads every folder on the way and can wait out a dead share; a miss keeps the typed
  spelling, which still opens the same folder. Every typed-path caller (go-to, the CLI, deep links, the MCP tools)
  gets it. Cells: `long_names_test.rs` (a scripted expander, every OS) and the hosted Windows lane's `go_to_path`
  cells (the runner's TEMP is `C:\Users\RUNNER~1\…`).
- **The volume comes from the registry, in memory**: the longest registered root holding the path, routed volumes
  (archives, `.git` portals) skipped, the boot volume for a local path no closer root holds. No syscall and no dial; a
  scheme path whose server isn't registered has nobody to ask, so a `..` there refuses.
- **Two-layer timeout.** Every stat and every `..` in one resolve runs detached under ONE 2 s `Deadline`
  (`AppHost::within`, `cmdr_fs::deadline::timeout_detached_within`): a hung mount answers `ConnectionTimeout`, and the
  work runs on in its own task rather than being dropped (the MTP rule). The command itself then answers inside the
  deadline, and the frontend's `withTimeout` races it. The local `metadata` and the archive check run on the blocking
  pool inside it.
- **"Couldn't check" is `Invalid`, ❌ never "doesn't exist".** `GoToHost::found` answers `Err` for a missed deadline, no
  volume to ask, or a dropped connection, and `Ok(None)` only for a stat that answered "nothing there" (or refused).
  Reading the first as the second sent a hung mount down the nearest-ancestor walk, every ancestor past the spent
  deadline, to the root: the jump landed on `/` with a "doesn't exist" toast. `Invalid` keeps the dialog open, as the
  old whole-command timeout did. Pinned by `a_hung_mount_with_no_dot_dot_is_nothing_to_go_to_never_the_root`.
- **A detached stat on a hung mount outlives its resolve.** Each resolve that hits one leaves one blocking-pool thread
  parked in `metadata` / `readlink` until the mount answers (the deadline short-circuits the rest of that resolve). The
  preview is debounced (200 ms) and drops a superseded answer, but the backend work isn't canceled, so steady typing
  over a dead mount parks about one thread per pause. Same as it always was; a per-mount "known hung" breaker would cap it.
- **A remote pane's relative input classifies through its volume** (`is_directory`), a local path through `metadata`.
- **Recents rides on the shared `crate::recents` list.** This module supplies the entry shape, the dedupe key (the
  resolved path string), and the cap; the file, dedupe, eviction, and quarantine are shared with Search and Selection.
  The cap stays a per-call argument, so this store's fixed `MAX_RECENTS` never becomes a knob the tunable lists carry, or
  the reverse. Where the shared type's edge sits, and why: `apps/desktop/src-tauri/src/recents/DETAILS.md`.
- **A saved server that moved respells the recents under its old address** (`history::follow_server_move`, called by
  `../server_move.rs`), by whole segments. The old address names nothing saved any more, so a row spelled with it would
  open an Add sheet instead of the server. Handle-less, through `config::standalone_app_data_dir()`, the dir the
  app-bound facade resolves too.

## By name

A text that's no path (`isPathText`, the frontend's) is a folder's name, and `by_name::find` answers what it offers
(#2098, designed by David). The order is `cmdr_fs::go_to_name::rank`, one pure function over what's handed in, the time
included, and its table test is where a change of the numbers shows:

1. The recent whose number was typed.
2. What the text names in the current folder: `resolve`'s answer (as `GoToText::Name`), passed in by the dialog.
3. Visited folders that match from a word's start, by count times how recent (`FADES`), then the recents that do.
4. Visited folders that match only mid-word, then the recents that do.
5. Folders on screen in the focused pane that match, the best match first (`Quality`).
6. The folder the person is in, tagged.

- **Known, and kept for David's week of trying it**: one visit in the last hour beats eight from over a week ago.
- **Visits count on every drive with an id that lasts**, indexed or not (`apps/desktop/src-tauri/src/visits_host/which_folders.rs`). The recents
  match by their own name too (the best match first, then the newest).
- **Counting off hides the visited rows** (`folderVisits.enabled`): recents, the current folder, and the folders on
  screen stay.
- **A recent knows whether it's a file** (`RecentPathEntry::is_file`, written by the jump), so its row has the right icon
  without a look at its drive. So the dialog's no-match text speaks of what its list knows, never of what Cmdr remembers or what exists.
- **Folders on screen** come from the pane's own listing (`folders_on_screen`, `Listings::with_rows` by the listing id
  the dialog sends with each letter): its hidden-files setting and quick filter hold, and no drive is asked, so they're
  found on servers and phones too. `matching_on_screen` runs under the listing cache's read lock, so it copies only
  `MOST_ON_SCREEN` paths. Left out is what going by its path doesn't reach: a server's shares, and rows inside a `.git`
  view, a snapshot, or an archive. ❗ A phone's rows over MTP count from the storage (`/DCIM`), so they go back under the
  pane's drive first, and the dialog's `base_dir` is `getFocusedPaneAddress` for the same reason. A search-results pane has no listing in the backend, so its folders aren't matched.
- **A server's or a phone's name** stands for its address (`NamedPlace`): shown, and matched as the folder above
  (`phone burst`), while `mtp://0-5/65537` never matches. The dialog sends the names, since only the frontend's volume
  list has them all (a nameless phone's word, a server's own name).
- **One folder is one row**, by the folded path. The exception is two folders on screen that differ only in case, which
  a server can hold: both show.
- **A saved server's visited folders show whether it's connected or not**, under the server's name; Enter connects, as a
  recent's does. `KnownDrives` has the servers from the saved list, so none is asked. Disks, SMB shares, and phones only
  show while they're there: nothing in Go to folder could mount or plug one in.
- **A folder that's gone**, visited or a recent, is left out where the boot disk can tell: `about::place`'s walk (name by name from the root,
  each placed in the mount table before it's looked at, links read where they live), over a table where only the boot
  disk counts as near (`Mounts::of_the_boot_disk`), so a sleeping USB disk isn't spun up either. A path under another
  registered drive's root isn't asked about at all. The walk runs with cloud downloads off, so a folder whose cloud
  parent isn't on this device counts as unknown. Mount points compare folded: APFS opens `/Volumes/NASPI` as
  `/Volumes/naspi`. All looks of one answer share `GONE_BUDGET`. Everywhere else the row stays, and going there lands on the nearest
  folder that exists, with the toast.
- **A name that leads off the boot disk** (`nas`, a link to a share, or a mount point in `/Volumes`) is offered as a
  folder without a look behind it, and Enter finds out what it is. `nas/photos` is past the edge, so it's no row: only
  a path says that. A pane already on another drive, a server, or a phone is asked as usual, since the person is there.
- **Speed**: ranking 50,000 visits takes about 20 ms, or 65 ms for two words, on top of 25 ms to read them (verified on
  an M-series Mac, a release build of `rank` and `VisitStore::visits`, 2026-12-30). Folding is what costs, so `is_same`
  and `Text::new` skip it for plain ASCII, and a parent's text is made only for words the name lacks.
  Over 100,000 folders on screen, a letter takes about 25 ms, or 45 ms for two words (same Mac, 2026-12-30,
  `time_a_letter_over_a_full_folder`). Files cost next to nothing.
- **Typed in another case**, a folder that was visited or is on screen shows its own spelling. Any other in the current
  folder shows the text as typed, as a typed path always did.
- **A pane on `~`** (its first start) is a pane on the home folder, for names and relative paths alike (`pane_folder`).

## v1 limitations

- **Case-insensitive dedupe.** The dedupe key is a raw resolved-path string, so on case-insensitive APFS
  `/Users/x/Foo` and `/Users/x/foo` show as two entries. Worst case: a duplicate-looking row. We don't `canonicalize()`
  to fix it (symlink / nearest-ancestor reasons above). Pinned by `the_dedupe_key_is_case_sensitive` in `history.rs`, so
  a change to it is deliberate.
