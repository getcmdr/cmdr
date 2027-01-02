# Delete + trash details

Depth and rationale. `CLAUDE.md` holds the must-knows; the decision detail lives here.

## Volume-delete internals

**Each top-level source reports `source_item_done` once its last entry is gone** (`SourceCountdown`, keyed on the scan's
entries, a folder's own included), as the local walker's `SourceItemTracker` does over its file list. A folder the
best-effort directory pass left standing reports `source_removed: false`. Without it a volume delete reported no source
at all, and an approved AI suggestion's ops stayed `pending` with their files gone. Regression anchor:
`volume_source_done_tests.rs`.

`delete_volume_files_with_progress_probed` (the walk; tests enter through the `_inner` wrapper, gated
`any(test, feature = "testing")`) consumes the scan preview via `take_cached_scan_result_at(preview_id, sources)`, its
sources typed. On hit, top-level files come straight from `CopyScanResult` with no `is_directory` probe; top-level dirs
recurse via the oracle-aware walker. On no-preview paths (MCP, programmatic), the parent oracle answers the top-level
type when the source's parent is watcher-fresh in the listing cache, and otherwise the walker resolves it. Both emit
paths use `with_scan_meta(current_dir, dirs_done, None)` so the scanning UI shows the dir count and the directory the
walker is currently in. The per-entry callback is throttled so the FE tally climbs mid-listing on slow MTP roundtrips.

**The walk keeps its depth on the heap** (`volume_scan.rs::scan_volume_recursive`): the folders it's inside live on a
`Vec`, each folder's own entry is pushed once its children are, so the list stays deepest first, ❌ never a future per
level. A recursive one overflowed the 2 MiB tokio worker on a 400-level tree (#1541). Pinned by
`volume_deep_tree_tests.rs`, red on the recursive walk.

**Files go in the backend's batches where it has them.** A backend that answers `Volume::delete_batch_size` (S3:
`DeleteObjects`, 1,000 keys a request) gets the scanned files in chunks of that size through `delete_files`, one batch
at a time, with the pause and Cancel point between them; everyone else gets one `delete_with_cancel` per file (§ "A few
files on their way at once"). Decision/Why: `delete` on an object store re-proves each path is a file (a capped listing,
then a HEAD) before deleting it, so a 1,005-object folder cost 3,021 requests and minutes on R2 and GCS; the scan
already listed these as files, which is the `delete_files` contract. Every file a batch removed is journaled and counted
even when another in it failed; the first failure ends the delete, reported against its own path (S3 reads each key's
failure out of the answer body). A throttled or cut-off batch is the backend's to send again (`cmdr-s3`'s `batch.rs`).
Pinned by `crates/cmdr-operations/tests/backend_suites/s3_engine_integration_test.rs::a_folder_of_1005_objects_deletes`
(two `DeleteObjects`, no per-object request).

## A link is a leaf

The volume walker descends only what is a directory AS ITSELF, so a link to a folder is one entry, deleted with one
`Volume::delete` of the link. Every place a kind comes from is link-aware: a child's `EntryKind::of` (the listing's
`is_symlink` beats its `is_directory`), a top-level source's entry in a pane's watcher-fresh parent listing
(`scan_preview::entry_in_parent_listing`, no I/O, which also hands over a file's size), and otherwise
`volume_scan.rs::top_level_entry`: `Volume::entry_kind` on a backend that can hold links (`BackendKind::has_symlinks`),
a plain `get_metadata` elsewhere (what `entry_kind` asks there anyway, and its size serves the outage re-check). A
cached preview's "directory" is never taken on its word: the backend's batch scan follows a selected link (a
cross-volume copy streams what a link points at), so the walker re-asks the parent listing or `entry_kind`, one probe
per top-level folder with a cold parent. A delete-purpose preview recounts a selected link as one leaf
(`count_selected_links_as_links`), so the dialog's count describes the delete, but the walker's own answer is what
protects the target.

The local walker removes each leaf through `local_disk::remove_leaf` (`cmdr_local::remove_leaf`), one rule with
`LocalWindowsVolume::delete`: on Windows a folder link (a junction, a folder symlink) wears `FILE_ATTRIBUTE_DIRECTORY`
itself, so it goes through `RemoveDirectoryW`, which takes the link and never its target's contents; `DeleteFileW`
answered "Access is denied" for one (#1386). Elsewhere it's `unlink`. `local_link_delete_tests.rs` pins it on every OS.

❗ On a share the OS mounted neither walker can see a link at all: Samba's reads as the folder it points to. One that
leads back up its own path is caught, and refuses the whole delete as `LinkLeadsBack` before anything is removed
(#2224): the local walker's in `../scan_walker.rs`, the volume walker's in `volume_loops.rs`. A pane on a mounted share
deletes through the VOLUME walker (its own volume id), and a local volume's `listings_mark_links` is `true`, so nothing
else there asks. A selected loop is refused by its own name, whether the pane's row, a preview, or `entry_kind` said
what it is. One the mount SHOWS as a link (NFS, `sshfs`) is removed like any link. For every other hidden link the start
moves the delete onto the share's direct connection, or refuses (`crates/cmdr-operations/DETAILS.md` § "Links a share
hides"), so a walker reads a mounted share only where nobody can tell and the person chose to go on.

A child's `EntryKind::of` is only as good as the listing under it. Where a listing can list a link as the folder it
points to (`BackendKind::listings_mark_links` is `false`: SMB, since Samba never marks a Unix symlink), the walker asks
`Volume::entry_kind` of every listed folder before descending it, ONE round trip per folder (SMB's is a bare compound
stat), and a link it names is a leaf like any other. A cached listing (`authoritative_listing`) is the same listing, so
it gets the same probe, and a pane's parent listing gives a selected folder there no hint
(`scan_preview::entry_in_parent_listing` answers `None`, so `entry_kind` decides, for the walk and the preview count).
Regression anchor: #613 (deleting a folder on a Samba share that held a symlink to another folder in the share deleted
that folder's files).

Pinned by `volume_symlink_tests.rs` (nested link, link-following backend, a listing that hides the link, pane-listed
parent, cold preview, preview count), `link_delete_tests.rs` (the same over a real `LocalPosixVolume`), and the
backends' half by the conformance cell `assert_delete_of_a_link_to_a_folder_removes_the_link_alone` (local, ADB, SFTP).
Regression anchor: #505 (a nested `data -> ~/Photos` link on an external drive took `~/Photos`).

## A mount is a wall

A permanent delete of a folder with a drive, disk image, or share mounted somewhere inside it (or of a mount point
itself, picked in `/Volumes` from a boot-disk pane) refuses the whole delete with `MountedVolumeInside { mount_point }`,
before anything is deleted, as Finder does. A walk into the mount would empty that volume, and the busy mount point's
`remove_dir` would then fail silently. Decision/Why: refusing names the mount and changes nothing, where skipping the
subtree and reporting it as left behind would be a delete that quietly did less than asked.

- **The walk's test** (`mount_boundary::is_mount_boundary`): a directory whose device differs from its parent's,
  confirmed by the OS mount table (`transfer_sides::root_is_listed`, on the path with links resolved). The device check
  keeps an ordinary directory at one parent `stat`; the table rules out a macOS firmlink, which crosses volumes with no
  mount. A parent that can't be read skips the shortcut and asks the table, and a table that can't be read counts as a
  mount: it never answers "no" without evidence. A Linux bind mount of the same filesystem keeps its device, so the walk
  misses it; the delete-phase check below catches it.
- **Where it's asked**: the shared local walk (`scan_walker.rs`, `WalkContext::on_mount_boundary`) for a delete's own
  scan AND for a delete-purpose preview; and the volume walker for a backend with a `local_path` (a `LocalPosixVolume`
  folder), on the blocking pool. A remote backend's mounts are its server's business.
- **Asked again right before the delete phase** (`refuse_deleting_a_mount` / `refuse_deleting_a_volume_mount`): one
  mount-table read for any mount at or under the sources. The local walker deletes a cached preview's file list as is,
  and a drive mounted between the preview and the Delete press turns those paths into the drive's files (regression
  anchor: #586). The table lists bind mounts too. A drive mounted DURING the delete phase isn't re-checked; that window
  is the phase's own length.
- **The local walker trusts only a delete's preview** (`ScanPreviews::take_cached_delete_scan`): every cached preview
  records its `ScanPreviewPurpose`, and a list walked for a copy or a compress (which didn't stop at a mount and may
  have followed a selected link) is dropped for a fresh scan. So is one with a folder that something else took the place
  of: past a link, its paths are another folder's files.
- **"Delete the others" goes with the dialog's walk too**, cut down to the sources left (`ScanResult::only`), so it
  takes what the dialog counted in them: a file that landed there since stays, with its folder (§ "A folder that
  stays").
- **Copies don't stop at a mount**: the context field is `None` for every non-delete walk. An Overwrite that REPLACES a
  folder does refuse one (`mount_boundary::refuse_a_mount_inside`, read off the mount table without walking the tree),
  and so does a move onto another volume, for its sources: `../transfer/DETAILS.md` § "An Overwrite or a move never
  removes a mounted drive".

Pinned on a real APFS image mounted inside a test folder (`real_image.rs`, the disk-image lane): the boot-disk walker
for the folder and for the mount point, the delete preview (caches nothing), a drive mounted after the preview, and the
volume walker. Regression anchor: #507.

## The home folder stays

A delete, trash, move, or rename whose sources include the person's own home folder, or a folder holding it (`/Users`,
`/`), refuses the whole batch with `WriteOperationError::HomeFolder { path, relation, action }` (an instant rename:
`MutationError::HomeFolder`) before anything is read, moved, or removed. A delete loses the files; a move or a rename
leaves macOS looking for the account in the wrong place, and a move onto another volume is copy-then-delete besides.
`action` (`HomeFolderAction`: `delete`, `move`, `rename`) picks the words. Decision/Why: a typed refusal at the engine's
door, not a frontend check, because every caller (a person, MCP, an AI suggestion) funnels through these starts and a
frontend-only rule would let MCP through.

- **Where it's asked** (`home_folder.rs`, crate root): `delete_files_start` and `trash_files_start` (`write_start.rs`);
  `route_volume_move` (every move, a local one too, and the retry's) and `start_rename_by_move` (`routing.rs`);
  `rename_managed` (`rename.rs`) and its pre-flight `check_rename_permission_for_volume` (`rename/preflight.rs`);
  `start_renames` (`rename/bulk/by_move.rs`); and `start_scan_preview` for a `Delete` purpose
  (`ScanPreviewRefusal::HomeFolder`, a backstop the delete dialog renders). The guard takes app paths: on the local disk
  each crosses `to_native` once for the lexical and identity checks; with no disk (the demo) it compares app paths. The
  scan preview takes app paths too, and crosses them to its local walk after the guard (`start_natives`).
- **The frontend asks first** through `Operations::home_folder_guard` (the `check_home_folder_guard` command, on the
  desktop and in the demo), before a delete or move dialog or a folder's rename editor renders, so no confirm UI ever
  shows for a refused one: `apps/desktop/src/lib/file-operations/delete/DETAILS.md` § "The home folder refuses up
  front". Async (`blocking_with_timeout`, 2 s, a `BlockingBudget`): a timeout answers "go ahead", and the start refuses
  the same way.

- **The home comes from the host** (`OperationsBuilder::home_folder`): the app's `dirs::home_dir()`, the demo's
  `/Users/you` from its tree. No home guards nothing. Only the default volume (`root`) is checked.
- **Compared lexically, then by file identity on the local disk**: `~` expanded, `.`/`..` folded, trailing slashes
  dropped; then the source's `lstat` (dev, inode) against `stat` of the home and every folder above it, under both its
  canonical path and its `/System/Volumes/Data` firmlink twin. That catches a path through a symlinked folder, another
  letter case, and the firmlink spelling. The source's `lstat` runs only when its PARENT (one followed `stat` per
  distinct parent, `ParentVerdicts`) is a folder above the home: a folder that is or holds the home has such a parent,
  and folders aren't hard linked, so 200,000 siblings in `~/Downloads` cost one `stat` (#1948: 5 s of `lstat`s on the
  main thread before). Not on Linux, where a bind mount shows the home folder at an unrelated path with the same
  identity: there every source keeps its `lstat`. `lstat`, so a SYMLINK pointing at the home stays deletable: removing
  it removes only the link. The demo (no local disk) is lexical only; its volume has no links.
- **Other users' homes stay deletable, movable, and renamable**, and a COPY of the home folder goes ahead: it leaves the
  original where macOS expects it.

## A folder we can't change refuses the whole delete (`unwritable_folders.rs`)

A delete removes files first, so anything it can't remove used to show only once every file before it was gone for good.
Both walkers now ask about the finished list first, and refuse whole.

- **What's asked**: on this machine's own disks, macOS answers about each item (`local_disk::removal_probe`,
  `access(_DELETE_OK)`): the rule `unlink` and `rmdir` run, so modes, access control entries that grant or deny, locks,
  sticky folders, and read-only disks all count as they will at the delete. Linux has no such question, so each
  non-empty folder answers for what's in it (`access(W_OK)`). A sticky folder there passes, and the delete meets it.
  Windows isn't asked: an item's own permissions let it go there, whatever its folder's say.
- **On a share** (or any mount that isn't our own disk) a question can be a round trip, so a folder is asked, and an
  item in it only where the folder says no. A server can let a file go from a folder that takes no new ones, so the item
  has the last word.
- **What it answers**: a folder in the selection that takes no writes is `FoldersNotWritable`, by its owner (another
  account's, or ours with write access off: `write_block`), counted per picked item. It counts for EVERY picked item
  above it, since search results can pick a folder and something in it. The refusal carries the paths of the first three
  of each kind (`named`), for the message. An item wearing a lock the person can take off (`has_owner_lock`: Finder's
  Locked, by its flag), or in a folder of the selection that does, blocks its picked items the same way (`Locked`, the
  lightest kind: unlocking alone doesn't open a read-only folder), each with the first thing locked in it (`lock`). One
  picked item that's only locked is `FileLocked` with that path. Any other refusal (a system lock, a protected item, the
  folder HOLDING the selection, a read-only disk) is the error the delete would have met there, with nothing gone.
- **When**: the delete preview, once its walk is done (`ScanPreviewCompleteEvent::blocked_sources`, so the dialog can
  offer the others), and each walker right before its first removal, since a preview can be minutes old. ❌ No second
  walk. The preview names only what blocks picked items, and only on the startup disk; any other refusal comes at the
  start.
- **Every drive with a place on this disk**: an external drive, a cloud drive, and a mounted share go through the volume
  walker (`refuse_what_cannot_go_on`). A server or a phone Cmdr talks to itself answers at the delete.
- **Not covered**: a permission that changes during the delete, and a macOS rule `access` doesn't know.

(Verified on macOS 27.2.1 (APFS), 2026-12-27: `access(_DELETE_OK)` against the `unlink` and `rmdir` that followed, over
17 arrangements. `unwritable_folders_tests.rs` deletes real folders so arranged. Another owner's folder is pinned only
through the pure rule, since making one takes root. Cost: 0.9 s for 180,000 items read a moment ago, 3 s when macOS had
to read them again. A real share is untested.)

## Waiting out a dropped share

A volume delete on a server (SMB, SFTP, WebDAV, S3) or a phone over ADB waits for a dropped session the way a copy does
(`../transfer/volume_outage.rs`: bounded, cancelable at once, pausable, shared per lane), in `run/outage.rs`:

- **The dialog says so**: each wait re-sends the newest progress as it starts and once it's over (`OutageAnnounce`, as a
  copy's walk does), since a delete that stands still sends none. A synchronize run's own deletes don't announce.
- **The walk's reads** (the type probe, each listing) are safe to run twice, so they go through
  `through_outages_announced` as they are.
- **Each delete, file or folder, waits on its own loop** (`outage::delete_entry`), because a delete isn't safe to run
  twice blind: the drop may have swallowed the reply of a delete that went through, and during the outage another client
  may have put a different file at that path. So every attempt after a wait first asks whether the folders on its way
  are still folders (`after_a_wait.rs`), and then re-checks the entry against what the walk listed (`Listed`: its
  `EntryKind`, and a file's size and date). Gone means done: the cut-off delete went through, and it counts as deleted.
  A first try's `NotFound` is someone else's doing: § "An item that's already gone is done". Another kind, another size
  or date, or a size the walk never learned means someone else's file: it stays, and the delete stops on
  `WriteOperationError::ChangedWhileDisconnected` (stopping rather than carrying on, since the evidence says someone is
  changing that tree right now, and a delete has no rollback). The same entry is deleted again with the same
  non-recursive `delete`, ❌ never a recursive one. A date that either look is missing says nothing, and nor does an
  object store's, whose listing gives another one than its stat.
- **A batch** (`delete_files`, S3) is one call, so its answer for a file the drop cut off goes into that file's loop as
  an error already in hand (with the batch's `StartedOn`), which starts at the wait.
- **The size the re-check needs** comes from the listing (a pane's, for a top-level source), or from the scan preview
  for a top-level file, so a file a pane already shows costs no request before its delete. A top-level file with neither
  takes it from the walk's own probe on a backend without links (one `get_metadata`, so an object store spends one HEAD
  per selected file, the one its cost estimate counts). Where links exist the probe is an `entry_kind` with no size, so
  a file there gets one more `get_metadata`, only on a volume with a session (`connection_state` answers): no other
  volume is ever waited for. Pinned by `a_selected_file_costs_one_stat_that_also_proves_it_for_a_re_run` and
  `a_selected_file_its_pane_listing_describes_costs_no_stat`.
- **A folder's delete** goes on past a refusal, but the delete then ends as § "A folder that stays" says, and so does an
  outage that ends the pass: before, the folder pass swallowed both and the delete read as complete.
- **The terminal error names the server**: `entry_stop::EntryStop` / `ReadStop` carry what the wait learned
  (`LostConnection`) to `transfer::volume::map_failure_after_wait`, so the person reads "Lost the connection to
  {server}" (`ServerConnectionLost`, the delete's own verb in the FE), the file as context only.

- **A Cancel, a Pause, or another file's failure during the wait** keeps the delete from going again: a pause parks it,
  and everything is asked anew after the resume. When the run ends there, a server that reads live is asked once whether
  the entry is gone (`DeleteRun::ended`, five seconds at most), the folders on its way first: gone was this run's
  delete, so it's counted and in the history. ❌ Not when a folder on the way is a link by now: a name missing there
  says nothing about the file. A server that's still away can't say either. Then the file isn't counted, the log names
  it, and `Endings::delete_unanswered` notes it: the `write-cancelled` carries how many (`deletes_unanswered`), so the
  dialog says neither "the rest are still there" nor "No files were deleted" over files nobody knows about.
- **A Cancel waits 15 seconds for the deletes that are out** (`ANSWERS_AFTER_A_STOP`), first ones and repeated ones
  alike, and 5 more for that last look: 20 at worst. Without it a silent server held a Cancel until its backend gave up,
  which is 30 seconds on SFTP and SMB, minutes on S3, and ten minutes on WebDAV. ❌ Not shorter: a disk that spins up
  first answers after ten or so, and its deletes count. ❌ Not on a phone, whose session a dropped call can break. What
  hasn't gone yet (`clear_to_go`) stops at once. A pause and another file's failure wait for the answers however long
  they take, and a Cancel is still there to press.

Pinned by `delete_outage_tests.rs` and `overlap_tests.rs`.

## A few files on their way at once

Each delete is a small request that waits for its answer, so one after another the round trip sets the speed. So
`volume_files.rs` keeps several under way: as many as `Volume::max_concurrent_deletes` says, the next one as soon as any
has answered (`../removal/side_by_side.rs`, `Window`). Folders still go one by one after all files, deepest first. With
a limit of one it's the same code, and the requests, events, and history rows come in the walk's order. What it brings:
`docs/notes/overlapping-deletes.md`.

**How many** is the person's number (`network.deleteConcurrency`, 16 by default), under the backend's own ceiling:

- **SFTP**: the number itself. Every request goes out on the one channel.
- **SMB**: at most `max_concurrent_ops`, so the SMB setting and the session's credit window both hold. One until a
  session has measured that window.
- **WebDAV**: at most `max_concurrent_ops` (4), since each request in flight holds a connection.
- **S3**: one batch at a time. **Everything else** (NFS, MTP, ADB, a local disk, a mounted share): one, the trait's
  default, so a new backend overlaps its deletes only once somebody opts it in.

❗ **The rule: nothing goes that a delete of one file at a time would have left alone at that moment, beyond what was on
its way already.** What it takes, all in `run.rs` and `run/outage.rs`:

- **A file is asked everything in its own turn, right before its own delete** (`DeleteRun::clear_to_go`): Cancel and
  Pause, the folders on its way, a lock. ❌ Not when its turn is handed out. Nothing is awaited between the last check
  and the request, and a stop that came while it asked sends it around again.
- **While one is unsettled, no new one goes** (`Unsettled`). One whose answer never came may turn out to be somebody
  else's file, which ends the delete, and one file at a time would never have got to the next.
- **An answer about a folder is only as good as the last wait** (`Waits`). Any file's wait, and any pause, makes all of
  them old at once, so a file never trusts what a neighbor learned before it. A folder that's a link by then stops the
  delete as `ChangedWhileDisconnected` once any wait was for the server. After a pause alone it's still `SourceChanged`,
  whose text speaks of a copy.
- **One waits for the server, the rest wait for that** (`DeleteRun::wait`): the first in line does the dialing, and how
  it ended counts for all. N dials at once would be N sign-ins, and the person hears of one wait either way.
- **Whatever ends the run, every delete that's out gets its answer first.** What went is counted, journaled, and says
  its source is done, and only then does the run end.
- **Which end is reported**: a Cancel that any file met, else the first failure in the WALK's order, ❌ not in the order
  the answers came. A Cancel that comes in after a failure, with no file left to meet it, leaves the failure.
- **A `423` from a server that locks as it deletes** says nothing about the file, so one refused as in use (`FileInUse`)
  beside others gets one more turn once nothing else is out. It counts as sent again: its kind, size, and date are asked
  first, for whoever had it open may have saved it. One that isn't the same stays, reported with the refusal it got
  ("File is in use"), ❌ never as changed while the connection was gone. The same goes for one that's being deleted
  (`DeletePending`): over SMB, a file's delete takes its `._` file along, whose own may be beside it. Any other refusal
  is about the file, and is final.
- **What a drop cut off goes again one at a time** (`DeleteRun::goes_again`), and after each drop half as many go at
  once for the rest of the run (`DeleteRun::at_once`): 16, 8, 4, 2, 1. A server that hangs up for being asked so much at
  once takes them in the end, ❌ where asking the same again ended the delete as a lost connection.

**Decision**: the window polls its deletes in the order they went in, ❌ not by which woke. **Why**: the same answers
then give the same run, which the generated-sequence seeds rely on (`../fuzzing/DETAILS.md`).

Pinned by `overlap_tests.rs` (each rule on a server that holds its answers) and `overlap_property_tests.rs` (any mix of
answers, a Cancel or a Pause at any delete: the history is exactly what went).

## The volume delete's own lifecycle

`volume_start.rs::start_volume_delete` registers the op with the manager and hands it a deferred async start;
`drive_volume_delete` is that start. A local delete rides `start_write_operation`'s generic spawn, but the `Volume`
trait's I/O is `async`, so a volume delete owns its own: the settle guard, `await_claimed_preview`, `open_volume_op`
under the REAL volume id (never the `"root"` the local helpers bake in), the source binding, the walk, the terminal
event, and `on_settled`.

The deferred is a NAMED future taking one moved-in struct, not an inline `async move` block. Inline, it was ~140 lines
nested inside a closure inside a starter inside the module facade, and the shape it forms — descriptor literal, three
`Arc::clone` rebinds, `ManagedTaskGuard`, settle guard — is the same boilerplate `transfer/volume/move_same.rs` and
`transfer/volume/copy_start.rs` already carry, so a second literal copy of it is duplication a checker can see. Keep it
named.

Per-source outcomes reach the sink from here too: the binding's pre-flight (`../source_binding.rs`) announces every
source it drops. `../../DETAILS.md` § "Per-source outcomes".

## What each branch does with a missing or wrong fact

Delete is the operation with no rollback, so every branch here has to have an answer for "what if this fact is absent or
wrong". The audit, top to bottom:

- **Which selection the cached preview describes.** Bound at the cache, not here: `take_cached_scan_result` compares the
  entry's `sources` against the operation's and treats a mismatch as a miss (`../../DETAILS.md` § "The cache is bound to
  its request"). Both walkers then fall through to a fresh scan. Before that binding, the LOCAL walker was the sharpest
  edge in the app: it takes the cached result wholesale and iterates `scan_result.files` without ever re-reading its own
  `sources`, so a `preview_id` pointing at another tree deleted that tree. Pinned by `preview_binding_tests.rs`.
- **A source the cached `per_path` doesn't cover** (the volume walker's `None` arm). Forwards `kind_hint: None`, and
  `scan_volume_recursive` PROPAGATES a failed probe rather than defaulting. It looks like the bug class and is its
  opposite; a `Some(false)` there would be the guess. The whole-map-empty case (`file_count > 0`, `per_path` empty) is
  the exact production shape the original copy bug rode in on, so it's pinned end to end in
  `delete_volume_reuse_tests.rs`.
- **A source whose stat can't be answered** (the no-preview path). Also forwards the oracle's `Option` straight to
  `scan_volume_recursive`, so an unanswerable stat fails that item. The walker used to resolve the top level itself with
  `.unwrap_or(false)`, which made an unanswered stat a confident "file": the entry went in as `is_dir: false` with zero
  bytes, so progress described one file and no bytes for what might be a whole tree, and the `delete` that followed
  either took the tree (on a backend that recursed) or died on a confusing `ENOTEMPTY`. **What the user sees now**:
  deleting a folder whose stat failed reports a per-item failure with the folder still standing, instead of appearing to
  delete "one file". That's the honest outcome, it fires only on a probe error, and a retry after a transient MTP stat
  failure is cheap.
- **A cached listing that's stale by one.** Covered by the data-safety contract below: exact observed paths only.

What the `Volume::delete` non-recursion contract does and doesn't buy this walker: it bounds the BLAST RADIUS of a wrong
`is_dir` on a top-level source (a `delete` that would have taken a tree refuses instead), but it never bought a truthful
progress count, and it's a property of the conformance assertion every backend runs, not of a doc comment. The contract
itself is single-sourced at `crates/cmdr-fs/src/volume/mod.rs`.

The walker deletes the folders it walked through `Volume::delete_directory`, ❌ never `delete`: on S3 a markerless
folder is gone with its last child, and a plain delete of its path then takes a file of the same name nobody selected
(issue #510). The same holds for every engine walk that removes a folder it walked (the move's source sweep, the
rename-merge's source cleanup, `remove_tree`) and every reversal removing a folder it created (a cancelled copy's prune,
the journal rollback's `RemoveDir`, both through `unblocked_removal.rs` with `NodeKind::Directory`), pinned by
`crates/cmdr-operations/src/transfer/volume/folder_delete_kind_tests.rs`.

## Originals a compress packed (`packed_sweep.rs`, `packed_trash.rs`)

"Move into the archive" with no trash to fall back on ends in a permanent delete of the compress's sources, which may
run hours after the bytes were read (it waits for a person's yes). So `WriteOperationConfig::packed_by` names the
compress, and the delete takes only what that compress packed and only while it's still that. ❌ Never the ordinary
walkers, which delete what their own fresh scan finds.

**One capture, two readers.** The compress's plan captures each original once, BEFORE its bytes are read
(`PlannedEntry::packed_original`, `archive_edit/fresh_plan.rs`). The journal keeps its place, size, and date for the
undo; with `VolumeCopyConfig::remember_originals`, `../packed_originals.rs` keeps each file's exact look too, for this
delete. Each stays as strict as its own act needs. A save between the look and the read keeps a file whose new version
is in the archive too: a duplicate, never a loss. The record waits on the engine under the compress's id, in memory,
until the delete completes; a failed or cancelled one can run again. With no record (a restart, or past 200,000 waiting
files the oldest go), everything stays.

**A file that grew while it was packed always stays** (`PackedOriginals::holds_only_the_start_of`, #2330): the archive
has its planned bytes and lacks the rest. The compress says so from what its read found, ❌ never left to the look: a
server can list a file someone is writing at its old size and date (NTFS does until the writer closes it), and a file
that grew between its listing and its look has a look that matches forever.

**The archive must still be there.** While Cmdr waits for the yes, the originals are all in place, so undoing the
compress from the history is allowed and removes the archive; a yes after that would delete the only copy left. So the
delete first looks for the archive at its size and date (`MadeArchive`, through `Volume::fresh_metadata`: a phone may
still list an archive that just went), once it holds the source's lane, which the undo needs too: neither runs inside
the other. A dropped server is waited for. Gone, changed, or unreachable, everything stays and `archiveUnconfirmed` says
why. The undo's half is `crates/cmdr-operation-log/DETAILS.md` § "A compress's originals must still be there". Pinned by
`packed_archive_tests.rs`.

- **Local disk**: an `lstat`'s size, nanosecond mtime, node, and ctime, asked again right before each file's own delete.
  The ctime catches a rewrite that puts the old date back (`rsync -t`, `cp -p`); it's left out for a hard-linked file
  (deleting its other link moves it) and an online-only one (the compress's own read downloads it). The price: a file
  whose permissions changed stays too.
- **A `._name` goes along with its item** (`../sidecar_pairs.rs`): macOS deletes it on FAT and exFAT, where it holds the
  tags (`cmdr_fs::apple_double`), and `cmdr-smb` on a share that keeps resource forks there (a QNAP). So its change is a
  change of the item, and the item stays. A local file's look includes it (`SidecarStamp`); a remote file is judged with
  its `._name` row, and a folder with the one beside it, right before each goes. One the compress didn't pack is new in
  a folder it walked, whatever its date; left out as junk or beside a source picked by itself, it must be older than the
  read. A packed `._name` waits until its item has gone and stays with one that stays, selected sources included. Pairs
  match ignoring case (Windows renames `photo.JPG` and leaves `._photo.JPG`). None is counted beside its item: the item
  is what the person hears about. Pinned by `packed_sidecar_tests.rs`. (Verified on macOS 27.2, exFAT disk image, by
  hand, 2026-12-23: a file tagged while Cmdr asked went with its new tags. All of `packed_sidecar_tests.rs` and
  `packed_sweep_tests.rs` passed that day with `TMPDIR` on an exFAT and a FAT32 image, the `._` files macOS makes for a
  test's own files dated back, since one just made can't be vouched for. The share half is from reading
  `cmdr-smb/src/volume/apple_double.rs`.)
- **Everything else**: the listing row's size, whole-second mtime, and node id where the backend has one. A folder is
  listed again when its rows are over 5 seconds old (ten listing times, for a slow one). A top-level file's stat is
  compared with its stat.
- **A server or a phone is asked about each file again right before it goes** (`packed_sweep/last_look.rs`, #2526),
  after everything else that has to be asked. What it doesn't answer for stays (`Unproven`). A few files go side by
  side, so the round trips overlap: as many as the server takes (`max_concurrent_ops`), 16 at most
  (`removal/side_by_side.rs`, which a move's source sweep shares).
  - ❗ **Each file goes right after its own answer** (`Sweep::take`), ❌ never once its whole group has answered: one
    slow answer (a WebDAV one may take a minute) would age all the others, and a save in that time would be lost.
  - **A refused delete gets one more turn by itself**, asked about again, once the ones beside it are through: a server
    that locks as it deletes answers `423` to a file only for being busy with its neighbor. Refused again, it ends the
    delete and is the file the message names. Everything that went by then is counted and in the history.
  - **A dropped connection leaves the deletes that were out open** (`CutOff`). Once the server is back, one that's gone
    counts as deleted and gets its history row, as in `run/outage.rs`, and one that's there is judged anew.
  - **Cancel** is asked between a file's answer and its delete, **Pause** between groups; what waited is asked again. A
    folder's files are all through before the folder's own turn.
  - Pinned by `packed_group_tests.rs`.
  - A stat's date agrees with the listing's there, and a node id counts only where both have one: SMB's stat has none.
  - **An object store** is asked by a listing before each batch of a thousand, ❌ never by a stat, whose date on S3 is
    another one (`LandedModified`). `Volume::list_files_again` lists only the stretch of names the batch covers, and a
    folder's files go by name, so that's about one request a batch, whatever the folder's size.
  - **A phone over MTP** is asked about each file by its number (`Volume::fresh_metadata`, one `GetObjectInfo`), ❌
    never by `get_metadata`, which may answer from a listing five seconds old. That number is compared too, as long as
    the phone is on the connection the compress read it over (`PackedOriginals::counts_numbers`), so another file under
    the name stays even at the same size and date. After a replug its files go by size and date. Pinned on a virtual
    phone by the app's `mtp_last_look_test.rs`, a move's originals included.
  - What it costs: `docs/notes/packed-delete-last-look.md`. Pinned by `packed_last_look_tests.rs`.
- **Inside a zip**: a source with an entry whose `__MACOSX` sidecar a person would miss stays, and the others go. Then
  the zip itself, right before the edit (`archive_edit/driver.rs`, after a remote one's pull), asked the same fresh way.
  Its entries change only when it does, and a changed zip can't say which, so all of them stay.

**Unproven keeps.** A file whose date couldn't show a save stays: no date (or epoch 0), or, unlike in a move, one so
close to the read that a later save could land on the same tick (10 seconds on a server or phone, 2 on a local disk with
coarse dates, 0.1 with fine ones).

**With a trash, the same: only what's still as it was packed goes** (`packed_trash.rs`, `packed_by` on a trash), asked
right before each item's own turn, once the archive was found where it was put. A trash moves an item whole, so a folder
is looked through first, and goes in one piece when it holds what was packed and nothing else. Otherwise it stays, with
what changed, what nothing can vouch for, and what turned up since, and the rest in it goes piece by piece, each asked
again. A `._name` waits until its item went, and stays with one that stays.

- **Two things go along that the delete would keep**, since Undo brings an item back with all it wears: tags the archive
  doesn't hold, and an OS junk file that turned up (Finder writes a `.DS_Store` into any folder it shows, which would
  take every folder someone looked at apart).
- **A pause or a cancel ends a look** (`Turn::NotNow`): what was found before a pause says nothing after it.
- **What stayed is no news** (#2330): the completion counts the picked items that did (`top_level_skipped`), and nothing
  on screen says more. What nothing could vouch for is (`unprovenCount`), and so is an archive that's gone or changed
  (`archiveUnconfirmed`), as for a delete.
- **The record outlives a trash the OS refused part of**: "Ask Finder" sends those items through here again.
- **Undo** puts each part back where it was, since each is a trashed item of its own in the journal, and leaves what
  stayed alone.

Pinned by `packed_trash_tests.rs`.

**What the archive doesn't hold keeps its original.** An archive has the contents; tags, comments, a custom icon, and a
resource fork are in it only as an AppleDouble sidecar, which a 7z, a zip with clutter skipped, and anything packed from
a server or phone don't get. So right before each delete the item's xattrs are asked again, and whatever
`would_be_missed` (`crates/cmdr-archive/src/apple_double.rs`) must be in the archive, or the item stays
(`Verdict::NotHeld`, `notHeldCount`). When in doubt, it stays: a listing or value that didn't read, a fork past the
sidecar's 16 MiB. A kept folder's other files still go. Pinned by `packed_attributes_tests.rs`.

- **Compared, not flagged**: the zip producer notes a print of each sidecar as it reads BACK (`mutator::sidecar_holds`),
  and the delete prints the live values. So a value the sidecar left out, one it cut short, and tags added to a folder
  while Cmdr asked (no date shows those on APFS) all come out as "not held".
- **Decision/Why: an ordinary download goes (#2257).** `would_be_missed` is what a sidecar is written for
  (`worth_keeping`) minus where a file was downloaded (`cmdr_fs::metadata::is_download_record`) and a second last-used
  date. Every Mac browser writes `kMDItemWhereFroms`, so counting it would keep nearly everything in Downloads. A zip's
  sidecar still carries it. Anything else stays the original: a text's encoding, a screenshot's marks. ❌ Not the longer
  list comparing two files ignores, which takes names that do say something.
- **Decision/Why: a sync app's own notes keep nothing** (`cmdr_fs::metadata::is_sync_note`): Dropbox puts two on every
  file and folder it syncs, so counting them left everything behind on a move out of its folder. They say where a file
  stands with the app, and mean nothing elsewhere. ❗ Whole names, ❌ no prefix: what a person set in the same namespace
  (`com.dropbox.ignored`) still counts. Which names, and what each rests on: `crates/cmdr-fs/DETAILS.md` § "Comparing
  two files' metadata".
- **Hidden, Locked, and the other user flags** keep an item too: no archive has a place for them, and
  `CarriedMetadata::worth_keeping` counts them as missed. Off the `lstat` the look already takes, or off the listed row
  (`missed_listed_flags`; SMB's DOS attributes), so neither costs a round trip, except one per picked server folder. ❌
  Not Hidden on a dot file, whose name hides it already: Samba marks every one. ❌ Nor on an OS junk file
  (`cmdr_fs::os_junk_files`): Explorer hides every `Thumbs.db`, which would keep each folder of photos. ❌ Nor where
  Finder Info says it, as on a custom icon's `Icon\r`: a sidecar holds that one. A locked file used to stop the whole
  delete with a "permission denied".
- **What doesn't keep one**: an ACL (who may open it here, meaningless where the archive is extracted, and inherited by
  whole shared folders), a creation date (almost every edited file has an older one, so nothing would ever go), a hard
  link (each name's contents are packed), and a sparse file's holes (they read as the zeros they stand for).
- **A server** (`../packed_attributes.rs`): `Volume::list_xattrs_many`, 256 files an ask, good for 5 seconds like the
  rows, so there's no round trip per file: 50,000 files were 198 asks, and on a local disk the extra `listxattr` was
  lost in the noise (debug build, in-memory server, 2026-12-23). An ask is 8 round trips to a delete's one, so it added
  3% to a delete at 20 ms a round trip, and 10% at 100 ms, where answers go stale before all 256 are used (same setup, a
  simulated delay). A share the OS mounted answers one file at a time instead. A backend that shows no xattrs (SFTP, S3,
  a phone) costs nothing and can't say. An SMB server that can't list a file's streams keeps every file.
- **A `._name` that didn't go in** (skipped as clutter, or beside a file picked by itself) is read on a server before
  its item goes: that's where such a share keeps the tags. macOS leaves an empty one beside most files (blank fork, zero
  Finder Info), which keeps nothing. On a local disk one skipped as clutter is read too: a share mounted on Linux, or a
  folder copied off one, keeps the tags there, and the kernel never shows them as the item's own.
- **A 7z made on a FAT or exFAT stick** holds the tags as the `._name` file it packed, and the item still stays: its
  xattrs read the same as on any disk, and this only keeps more.
- **Windows' alternate data streams** keep an item (#2320): no archive has a place for one, so there's nothing to
  compare. `archive_holds` asks `cmdr_fs::extra_streams::try_holds_extra_stream_at`, ❗ the strict form, where an item
  whose streams couldn't be listed is an error and stays; a FAT or exFAT disk has none, so nothing there stays for one.
  What Windows writes by itself never counts (`is_windows_own` there). Pinned on the Windows lane by
  `packed_attributes_tests.rs`. Files on a share Cmdr reads itself have their streams listed as attributes, so the
  server half covers them.

**A folder goes only once a fresh listing shows nothing left in it**, because a WebDAV server deletes a folder with
whatever it holds. OS junk the compress left out goes with its folder, as in a move.

**What it can still miss**: a save between the last look and the delete (microseconds locally, a round trip or two on a
server or a phone, on S3 also the 1 s and 2 s a throttled batch waits before `cmdr-s3` sends it again), a same-size save
on a server that also kept the date, a server whose clock runs more than about 10 seconds behind while the file was
saved right before the compress, an app still writing through an open file, and a save another computer made on a
mounted share, which macOS can hide for as long as it caches the file's attributes. New tags on a server can be missed
for as long as an ask's answers are used (above).

**What stays is recorded one way** wherever the originals are, on a disk or a server, in the trash's own round, or
inside a zip (`../archive_edit/driver.rs`): `endings::ORIGINAL_KEPT`, one per original. It's left out for a reason
(`SkipReason::OriginalKept`) that no sentence of the skip list words, since `appearedDuringMove` says it. A newcomer was
never an original, so it isn't counted, nor is a `._name` that stays with its item. How it's counted: § "What a delete
or trash says of each item".

What stayed goes out on the completion's `appearedDuringMove` (`unprovenCount` is this delete's alone, `notHeldCount`
also a move into a zip's). Pinned by `packed_sweep_tests.rs` and `../packed_originals_tests.rs`.

## Originals a move left for want of a date (`undated_originals.rs`)

The person's answer after a move off a device that dates nothing. What may go, the looks before each file, and who may
say yes: `../transfer/volume/DETAILS.md` § "Originals without a date". As a delete it's a normal one: `volume_start.rs`
spawns it on both volumes' lanes, so no undo of the move runs beside it. What stays is `ORIGINAL_KEPT`, as for a
compress's originals.

## What a delete or trash says of each item

Every count comes from `Endings` (`../../DETAILS.md` § "One ending per item"): a file a walker unlinks and an item the
trash takes is `ItemEnding::Removed`, and `completed.rs` makes both endings from the record.

- **The history counts what went, ❌ never the plan** (`Endings::plan_removal`): it sums a finished operation up by its
  item count, and "Deleted 3 items" over a file that stayed is a lie. A delete of empty folders alone counts no files,
  so it says how many folders went (`Endings::folder_removed`), in the message and the history.
- **A stopped one says how many are gone** (`emit_stopped`), the number its history has. ❗ Stopped during its scan,
  that's none, however many files the scan had counted: the person reads it in the alert after a cancel.
- **What the trash refused is in neither count**: `refused` says it, as in a synchronize run.
- **What had left or changed before it started** is left out with its reason (`../source_binding.rs`,
  `../queued_sources.rs`). An item the already-gone check finds first (§ "An item that's already gone is done") stays
  with `already_gone` and its own note, in neither count.

Pinned by `endings_tests.rs`, `packed_archive_tests.rs`, `trash_tests.rs`, and `../finished_header_tests.rs`.

## A folder that stays

Both walkers remove folders last, deepest first, and go on past one that won't go. Two reasons, two endings (#2283):

- **It still lists an item no path reaches** (a mounted share's look-alikes, `../../DETAILS.md` § "Two files under one
  listed name"): the delete completes, `out_of_reach` names the item, and every folder above it reports
  `source_removed: false`.
- **Anything else** (a file that arrived meanwhile, a folder without write permission): the pass finishes the other
  folders, then the delete ends as `FolderStayed` (`folder_stayed.rs`): the first such folder, whether something is in
  it, and what refused. **Why**: it used to complete, so a person read "deleted" over a folder that was still there. And
  the refusal alone read as if nothing had gone, though everything that could go is gone and journaled by then, which is
  what the message adds. ❗ It says "everything else it could": an item no path reaches may have stayed too. A drive or
  a server that left keeps its own error.

**A `._` file nobody listed keeps its folder too.** A folder goes through `cmdr_fs::dir_read::remove_empty_dir`, since
macOS's own `rmdir` deletes the `._` files of a folder that holds nothing else. So the scan has to name every one of
them, on a drive that keeps tags in `._name` as well, where the kernel deletes that file along with `name`: gone by its
own turn counts as done, and it may also go first.

Cells: `deep_twins_tests.rs` (`a_delete_*`), `dotted_files_tests.rs`, and `folder_stayed.rs`; on real FAT32 and exFAT
images, by hand, `../transfer/move_op/fat_delete_hand_run_tests.rs`.

## An item that's already gone is done (`already_gone.rs`)

A delete or trash whose top-level item is already gone (another app, a sync client, or a script moved or deleted it,
often while a pane still showed it) completes instead of failing. **Why**: ERR-X84HN (2026-10-28): a file moved out by
another app stayed in the pane, the person deleted it, and the existence check stopped the delete with `SourceNotFound`,
which the FE logged at ERROR twice and auto-sent as an error report. The file was gone, which is what the person asked
for.

- **Where**: the first step of each starter's body (local delete and trash in `../local_start.rs`, the volume delete in
  `volume_start.rs::run_volume_delete`), BEFORE the source binding and the queue check. A queued delete whose items left
  meanwhile therefore completes, and ❌ never asks "delete the rest?" about items whose absence is the goal.
- **The probe**: one per top-level source. Local: the start's one read of each source (`../preflight.rs`,
  `SourceEntry::is_gone`: `NotFound`, ❌ never an unreadable item). Volume: the walk's own top-level probe
  (`volume_scan::top_level_entry`, link-aware, so a dangling link is there, not gone), and the walk takes its answer as
  the top-level hint (`delete_volume_files_with_progress_probed`). ❌ Never a second probe per item: on S3 it cost a
  HEAD (a folder, a listing too) the cost estimate doesn't count
  (`s3_integration_the_engine_sends_what_the_estimate_counts_*`). Only a POSITIVE `NotFound` counts; "we couldn't look"
  stays in the batch, so the engine's typed error says what happened (a dead mount must never read as "already gone").
- **Listed, but no lookup finds it, isn't gone**: a mounted share lists such a file (`../../DETAILS.md` § "Two files
  under one listed name"). A top-level `NotFound` whose folder still lists that name is kept out of the batch as
  unreached, named by the completion, and ❌ never counted as already gone.
- **What it reports**: each gone source gets a `Skipped` `source_item_done` with `source_removed: true` (so search
  snapshots drop it, and an approved suggestion's op isn't recorded as deleted: a moved-away file still exists), and the
  completion carries `already_gone: Some(AlreadyGone { item_count, total_count, name })`, `name` only for a single one.
  All gone: a completion with nothing done (`complete_all_gone`). Some gone: `AlreadyGoneSink` wraps the sink and stamps
  the note on the walk's own completion, so the walkers know nothing of it.
- **Logged at info**: an expected outcome, and warn reaches error-report bundles.
- **The confirming dialog's preview found it gone**: the scan wait (`../scan_bridge.rs::await_claimed_preview`) steps
  past a preview that settled with `SourceNotFound` for a delete or trash (`MissingSource::IsTheGoal`), drops the
  preview, and lets the op's own probe above decide; the walk then re-scans on its cache miss. Any other preview failure
  still fails the op, and a copy or move still fails on `SourceNotFound`. **Why**: ERR-7YG5T (2026-11-07): a second
  delete of an SMB file the first had just removed failed on its preview's `NotFound` before `split_on` ran. An in-zip
  delete (`ArchiveEdit`) still fails there: it has no probe to defer to, and it would rewrite the zip to remove nothing.
- **The race inside a walk**: the LOCAL walker treats a `NotFound` from `remove_file` (a file the scan listed, gone
  before its unlink) as done, with no journal row. The VOLUME walker does the same (`outage::Removed::AlreadyGone`): a
  first try's `NotFound` counts as done, unjournaled, once the link-aware `entry_kind` agrees nothing is there (a
  backend whose delete follows a dangling link answers `NotFound` for a link that stays, and that stays a failure). One
  extra request, only on that failure path. After an outage wait, the re-check's gone still counts as DELETED
  (journaled): the cut-off delete may have been ours (`run/outage.rs`). A caller that checks each file itself (a
  synchronize run's replacement) deletes through `checked_file.rs`, which waits and journals the same way. An SMB delete
  that took a `._` sidecar the walk also listed answers that walk's later delete of it `Ok` itself:
  `crates/cmdr-smb/DETAILS.md` § "AppleDouble sidecars".
- Frontend counterpart (the "already gone" toast and its setting):
  `apps/desktop/src/lib/file-operations/delete/DETAILS.md`.

Pinned by `already_gone_tests.rs`.

## Key decisions

**Decision**: Volume delete reuses the scan preview and is oracle-aware on the no-preview path. **Why**: Before this,
`delete_volume_files_with_progress_inner` ignored `config.preview_id` and re-ran `scan_volume_recursive`. On MTP that
meant a second 17 s parent listing for a 135-photo `/DCIM/Camera` delete after the user already paid that cost in the
pre-flight dialog, and the second scan emitted no per-top-level-file progress so the UI looked frozen. The fix has three
parts. (1) `take_cached_scan_result_at(preview_id, sources)` at the top: on hit, top-level files are recorded from
`CopyScanResult::total_bytes` with no `is_directory` probe and no `list_directory` round-trip, and top-level dirs
recurse via the oracle-aware `scan_volume_recursive`, their kind re-checked link-aware first (§ "A link is a leaf"). (2)
The walker's internal `volume.list_directory(path, ...)` is preceded by
`Listings::authoritative_listing(volume_id, path)`; on hit, the cached entries replace the volume call at every
recursion level. (3) On the no-preview path, the parent oracle supplies the top-level type when a pane has the source's
parent open and watcher-fresh, skipping the probe; on a miss the hint stays `None` and the walker resolves it (see the
branch audit above). The cache-hit path emits a throttled scan-progress event per `progress_interval` while building the
entry list, so the FE dialog shows movement. Pinned by `delete_volume_reuse_tests.rs`.

Data-safety contract: stale-by-one cached entries can either silently skip a now-gone file (acceptable: the user already
moved it) or attempt to delete a missing one (the volume's `delete` errors cleanly). Neither can delete the wrong file
because we feed `volume.delete(&entry.path)` exact paths the cache observed; a cached entry that races with a concurrent
rename addresses the old path the next call won't find.

**Decision**: Delete and trash don't `fsync` (or fire any global `sync(2)`) after removing files. **Why**: A non-durable
delete fails annoyance-class, never data-loss-class: if the machine crashes before the deletion is flushed, the deleted
file reappears and the user re-deletes it. Paying for a targeted `fdatasync` over every removed path (and its parent
dirs) isn't worth the cost. The old code fired a detached whole-machine `sync(2)`; that flushed every filesystem on the
box, stalling unrelated apps (against AGENTS.md principle #5, "be respectful to the user's resources"), and as
fire-and-forget it didn't even make "complete" mean "durable." Copy and move are the data-loss-class operations (a move
can leave bytes nowhere durable), so they get the real targeted flush; see `../transfer/DETAILS.md` § "Durability" and
`../../DETAILS.md` § "Key decisions (shared)". Enforced by the crate's `clippy.toml` (`libc::sync` is a disallowed
method) and by `tests.rs::no_spawn_async_sync_in_the_engine`, which fails the suite if the `spawn_async_sync` helper
reappears in `crates/cmdr-operations/src/`.

## Where each of the three loops parks

All three destructive loops in this directory ask `state.stop_or_park_sync()` / `_async()` where they already observed
cancel (`../../DETAILS.md` § "Pause / resume" owns the primitive): the local walker's delete-phase file and dir loops,
the volume walker's two, and trash's per-item loop. **The SCAN recursion is deliberately NOT gated** — pausing mid-scan
would freeze a half-counted "Scanning…" for no benefit, since nothing has been destroyed yet.

Trash's boundary is the ITEM, and that's all it can ever be: `trashItemAtURL` hands a whole top-level tree to the OS in
one call, so there is no seam inside it the way the walkers have one per file. Pinned by `trash_pause_tests.rs`, which
drives the loop over paths that don't exist so it exercises the boundary without moving anything into the real trash.

## Who emits `write-cancelled` when a scan bails

`scan_volume_recursive` checks cancel at every recursion level, so a helper that emitted the terminal event where it
bails would fire it once per stacked frame. It returns `Err(Cancelled)` silently instead, and the top-level caller emits
through `emit_cancelled_if_aborted`; the local walker's scan leaves it to the start (`../ending_said.rs`). **Any new
per-level-cancel scan owes the same split**, whichever operation adds it. Pinned by
`delete_cancel_during_scan_emits_write_cancelled`.

## A refused delete says what's already gone

A permanent delete the OS stops partway (a root-owned folder inside an app bundle answers `EACCES`) can't be undone, so
the dialog says how many files are gone (`permissionDeniedMessage`'s `deletedSoFar`, off the event's
`progress_at_stop`). That reads the status cache, which progress frames update only every `progress_interval`, so the
local walker flushes its counts into the cache before it returns a leaf's refusal (`remove_one_leaf`'s caller). Without
it a refusal inside the first frame reported nothing deleted (ERR-RB2XQ, cmdr-reports#122; pinned by
`a_refused_delete_reports_every_file_it_already_removed`). Cmdr has no elevated delete on purpose: a privileged helper
is a security-sensitive surface for a rare case, and Finder (with an admin password) or `sudo` is the way through.

## A routed source is refused once (`trash_files_start`)

A path a route serves (inside a `.zip`, a repo's `.git` trees, a restic view) has no file for the OS trash, so
`trash_files_start` refuses the batch with `ReadOnlyDevice { side: Source }`, naming the routed volume
(`routed_writes::first_routed`), after the home-folder guard and after it frees the dialog's preview. This is the only
check: the window's `trash_files` command repeats none (pinned by the app's
`apps/desktop/src-tauri/src/operations_host/trash_routing_tests.rs`, which runs the zip, portal, and restic routes
through the app's registry). A path with no native spelling then fails `start_natives` as an `IoError`, so it is
refused, never skipped.

## What a batch trash reports (`trash_files_with_progress`)

`trashItemAtURL` is atomic per top-level item, so a batch has three endings, not two, and each one has to be readable
from the terminal event alone. Progress counts items rather than bytes for the same reason; the byte figure, when there
is one, comes from sizes computed before the batch started, never from the trash calls themselves.

- **Every item taken** → `write-complete` with `refused: None`. A plain success.
- **Every item refused** → `write-error` carrying `WriteOperationError::TrashRefused { item_count, reason, message }`,
  where `reason` is `strongest_refusal` over the per-item reasons: the one that opens the most doors, ❌ not the most
  common one, since a batch with a single permission refusal among vanished files is still a batch a permission grant
  might unblock. The error dialog renders it.
- **Some taken, some refused** → `write-complete` with `refused: Some(TrashRefusedItems { item_count, reason })`, the
  same `strongest_refusal`, so the mixed ending explains itself exactly as the total one does.

Both carry `by_reason` too, each reason with its own count, the strongest first: a batch refused for two reasons says
both, since "close it there" and "raise the limit" are about different items.

**An item may also be gone without a trace in the trash** (`TrashLanding::MayBeDeleted`, only Windows): the Shell
answered "done" and named no Recycle Bin item, which is how it reports a delete for good. It counts as trashed, ❌ never
as refused or failed, since it's gone from its folder. `may_be_deleted` on the ending (`WriteCompleteEvent`,
`CancelRollback` for a stopped batch, and `WriteErrorEvent` for a synchronize run that couldn't go on) names up to five
and counts the rest, once, and the op is noted `MayBeDeletedForGood`, so nothing offers an undo that can't work. A
rename that trashes what it replaces answers the same through its reply. (Linux's missing location is `Unreported`: the
item IS in the trash there.)

**A permission refusal is narrowed by the item, at the refusal** (`trash/platform/macos.rs::refine_permission_refusal`).
Each of these comes back as the same 513 a TCC-protected spot does, so the `NSError` can't tell them apart, but the item
and where it sits can, asked in this order:

- **A lock flag** (`uchg`, `schg`, append-only) → `Locked`.
- **A parent failing `access(W_OK)`** → `FolderNotWritable`.
- **A sticky parent (`+t`) where neither the item nor the folder is ours** → `OwnedByAnotherUser`. `access(W_OK)` passes
  there, so only the ownership rule (`sticky_rule_refuses`) sees it. Finder gets through by asking for an admin password
  (its usual prompt, not re-tested for this case).
- **The item itself a folder failing `access(W_OK)`** → `FolderOwnedByAnotherUser` or `FolderReadOnly`, by the same
  `write_block` a delete asks: moving a folder to another parent rewrites its `..`. Only the item: such a folder INSIDE
  it moves along, and a read-only file moves too.
- **A cloud-drive item** (strictly inside a known `~/Library/CloudStorage/<domain>/` or iCloud Drive,
  `cloud_trash/platform/macos.rs::cloud_drive_holding`) that every fallback route refused → `CloudDriveRefused`, from
  513 AND 3328 alike, ahead of the Trash check: the provider refuses the app, not the Trash. See "A cloud drive refuses
  the trash" below.
- **The item's trash folder (`trash_dir_for_path`) EXISTING and refusing `access(W_OK)` with `EACCES` or `EPERM`**
  (`routes::trash_folder_refuses_writes`) → `TrashNotWritable`, as after a migration leaves `~/.Trash` owned by someone
  else. ❌ A missing folder (errno 2) is not it: a File Provider names a `<root>/.Trash` that often doesn't exist, and
  reading that as "your Trash takes no writes" sent a OneDrive user off to repair a Trash that was fine (ERR-AM9QW,
  cmdr-reports#164; pinned by `only_a_trash_folder_that_exists_and_refuses_is_unwritable`). The only one offered a
  permanent delete: the source folder is fine. Once per such batch, `note_unwritable_trash` logs that folder's facts at
  info (`platform::trash_folder_facts`, macOS: home or volume trash, owner uid against our euid, mode, symlink,
  `st_flags`), numbers only, so a report tells the migration case from a mode or flag change (cmdr-reports#121). The
  dialog's advice says how to repair the folder, beside the permanent delete.
- **An access control entry ON THE ITEM denying us `delete`** → `ProtectedFromDeletion`, asked as `access(_DELETE_OK)`.
  macOS puts one on its standard folders, `~/Public/Drop Box` for one, which no mode or owner shows. An entry on the
  FOLDER that keeps its items (`deny delete_child`) is `FolderNotWritable` (`access(_RMFILE_OK)`).
- **Else** it stays `NotPermitted`, and `refused_item_facts` logs what the item and its folder look like (numbers, and
  whether it's an app), so a report can name the next case. An app macOS keeps other apps from changing (App Management)
  is the likely one: unproven, so it has no kind of its own.

(verified on macOS 27.0 with `trashItemAtURL`: a `chflags uchg` file and a file in a `0555` folder, 2026-10-14; a
root-owned file hard-linked into `/private/tmp`, and a file on a disk image whose `.Trashes/501` is `0500`, both 513
over `NSOSStatusErrorDomain -5000`, 2026-11-10.) Rank in `strongest_refusal`: `NotPermitted` (may be a grant away),
`Locked`, `FolderNotWritable`, `OwnedByAnotherUser`, `FolderReadOnly`, `FolderOwnedByAnotherUser`,
`ProtectedFromDeletion`, `FinderNotAllowed`, `CloudDriveRefused`, `TrashNotWritable`, `InUse`, `PastBinLimit`,
`BinRefused` (all Windows), `NoTrashForVolume`, `NameNotRecyclable` (Windows), `AlreadyInTrash`, `Other`. Regression
anchors: ERR-JQK62, ERR-KKQHK.

**The refusal carries the `NSError` codes as their own field**, underlying chain included (`error_codes`:
`NSCocoaErrorDomain 513 < NSOSStatusErrorDomain -5000`), in `MutationError::TrashRefused::codes`, and a batch's
`WriteOperationError::TrashRefused::codes` holds each distinct chain once (`refused_codes`, at most three). The sentence
is identical across every cause above; the codes are what a report can tell apart. ❗ They stay a field AHEAD of
`message`: a report caps a `detail=` value at 200 chars, and appended to the sentence, behind the item's path, they were
cut from every line (ERR-J3GAK, cmdr-reports#121; pinned by
`a_refused_trash_keeps_its_os_error_codes_under_the_report_cap`). The refusal's own text names them before the words too
(`the Trash refused it (Reason; codes): …`). Windows' `HRESULT` still rides in its `detail` (`codes: None` there and on
Linux).

**Decision/Why no `NSWorkspace.recycleURLs` fallback.** It looked like a way through for an unexplained 513 ("it goes
via Finder"), but on macOS 27.0 it refused both reproducible 513 cases above with the same 513, while plain files with
`com.apple.macl`, quarantine, and provenance attributes trashed fine through `trashItemAtURL` (2026-11-10, a Swift probe
calling both APIs). Finder's edge is that it can ask for an admin password, which no in-process API gives us, so the
copy points there instead (cmdr-reports#104).

**Why `refused` exists as its own field.** The mixed ending used to emit a bare completion with `files_skipped: 0` and
nothing else: two items in, one trashed, and the terminal event said "1 file, 0 skipped" while the refused one sat
untouched in the pane (a Dropbox online-only file beside an ordinary one, 2026-09-17). ❌ It can't ride `files_skipped`:
a skip is something the user or a policy CHOSE, and the frontend words the two differently. ❌ And it can't become a
whole-batch error: the items that DID go are in the trash, the journal holds exactly those, and the undo has to reverse
what happened rather than what was asked for.

**The journal is per item, which is what keeps the accounting honest.** `record_local_leaf` and the buffered
`search_only` leaves are persisted only on a successful `move_to_trash_sync`, so a refused item leaves no row: a
rollback restores what really moved, and a search snapshot never reports a trash that never happened. `items_done`
likewise counts successes alone, so `files_processed` and `bytes_processed` describe what landed. Beyond the summary,
every refused item also emits its own `Failed` `source_item_done` event, since the terminal event speaks for the batch
and not for any one source. Pinned by `a_partly_refused_batch_reports_what_it_left_behind` and
`a_batch_the_os_took_in_full_reports_nothing_left_behind` in `trash_tests.rs`.

Frontend counterpart (which toast, at which level): `apps/desktop/src/lib/file-operations/delete/DETAILS.md` § Edge
cases.

## A cloud drive refuses the trash (`trash/platform/routes.rs`, `trash/platform/macos/`)

cmdr-reports#164 (ERR-AM9QW, OneDrive), #165 (ERR-QZSBP) and #166 (ERR-E4WCF, both iCloud Drive). Root cause, verified
on macOS 27.2.1 (26B131) with OneDrive 26.228.1122, `log stream` of `fileproviderd` and Finder plus Swift and C probes,
2026-12-17:

- **`fileproviderd` refuses `trashItemAtURL` for an item the calling app didn't create**: Foundation sends the call over
  XPC, and `fileproviderd` answers `NSCocoaErrorDomain 513` (no underlying error) in under 1 ms, without ever asking
  OneDrive. Every refused file lacked a `com.apple.macl` naming the caller (cloud-origin files carry none); folders
  aren't gated this way. The same file and API from the app that made it trashes fine.
- **Not fixable from our side of the API**: `NSFileProviderDomainUsageDescription` and granted File Provider consent
  still get 513; `NSWorkspace.recycle` gives the same 513; wrapping in `NSFileCoordinator` still refuses (and Apple DTS
  says not to, thread 128381). `URLForDirectory(.trashDirectory)` for these items flips between 3328 and a provider
  `<root>/.Trash` that often doesn't exist, which is where the misread errno 2 came from.
- **Finder never calls `trashItemAtURL`**: it takes a coordination claim, moves the item into `~/.Trash`, and writes Put
  Back; `fileproviderd` then sends the provider a delete, so the item lands in its online recycle bin.

**iCloud Drive refuses the same way** (verified on macOS 27.2.1 (26B131), real Cmdr 0.65.0 over MCP plus an
ad-hoc-signed probe app launched with `open`, TextEdit-made files, 2026-12-18): `trashItemAtURL` answers a bare 513 for
a file, materialized or online-only (a folder trashes fine, into iCloud's own trash). It was missed at first because the
routes reused the online-only routing's predicate, which leaves iCloud out on purpose (see "A trash of online-only cloud
content becomes a delete"). Now both ask one drive lookup (`cloud_trash/platform/macos.rs`: `known_cloud_drive` by path,
iCloud included), and only the routing drops iCloud.

**"Desktop & Documents Folders" is invisible to a path rule** (#165's paths were `~/Documents/…`; verified with the
setting turned on, same Mac and date): `~/Desktop` and `~/Documents` stay real folders, each marked as an iCloud domain
root of its own (`com.apple.file-provider-domain-id: com.apple.CloudDocs.…`), and `com~apple~CloudDocs/Documents` is a
link pointing the OTHER way, so resolving links finds nothing. `trashItemAtURL` refuses a foreign file there with the
same 513, and `trash_dir_for_path` names a `~/Documents/.Trash` that doesn't exist (#165's errno 2), while Finder puts
the item in `~/Library/Mobile Documents/.Trash`. So `cloud_drive_holding` (the refusal routes' lookup) adds the nearest
marked folder above the item, below home, as iCloud Drive (`holding_with`), and the provider-trash route uses the trash
macOS names for the DRIVE's root (`DriveHolding::root`), ❌ never the item's own. The marker is private to Apple:
without it, such an item keeps today's refusal and the Finder offer, nothing worse.

What each route did with a foreign iCloud file (same setup):

- **`FSMoveObjectToTrashSync`**: lands in `~/.Trash` with Put Back (Finder restored one into iCloud Drive), but it takes
  the item OUT of iCloud: iCloud.com's Recently Deleted never listed it, so iCloud recorded a plain delete and the Mac's
  local Trash holds the only copy. An online-only file is DOWNLOADED first, inside the one blocking call (1.1 s for 17
  bytes), and a folder's online-only children too.
- **A plain or coordinated rename into the trash macOS names for the item** (`~/Library/Mobile Documents/.Trash`, marked
  `com.apple.fileprovider.trash`): `fileproviderd` adds its own put-back records, the item stays in iCloud and shows in
  iCloud.com's Recently Deleted (30 days), an online-only one stays online-only (no download), and it shows in the
  Trash. That's exactly what `trashItemAtURL` does with an iCloud item it allows (a folder, here), Finder's Put Back
  greyed included (no `ptbL` record in that folder's `.DS_Store`); iCloud.com's Recover and Cmdr's History undo restore
  it.
- **Finder** (`delete` over AppleScript): the same iCloud trash, no download, with Put Back.

**Decision: fall back, in order, only for a cloud-drive item** (`routes::fallback_routes`; the routes run only for a
513-or-3328 refusal of an unlocked item strictly inside a known `~/Library/CloudStorage/<domain>/` or iCloud Drive).
Which trash the drive keeps is `routes::DriveTrash`, from `CloudProvider::keeps_a_synced_trash` (iCloud Drive alone):

1. **`FSMoveObjectToTrashSync`** (`trash/platform/macos/carbon.rs`): CarbonCore, deprecated since 10.8 and resolved at
   run time with `dlsym`, so a macOS that drops it turns the route off instead of stopping Cmdr from launching. It's the
   only non-Finder route that does a REAL trash: `~/.Trash`, name de-duplication, Put Back (Finder restored one into
   OneDrive, which re-uploaded it), the provider's online recycle bin, no Apple Event. It needs only the File Provider
   consent listing the folder already needs (denied: `-5000`). It also took an online-only web-made file, with
   materialization on. Its in-trash location comes back from `FSRefMakePath`, so the journal row's dest (and History's
   rollback) is real. For a drive with a synced trash it goes SECOND, after that trash (it takes the item out of the
   drive), and ❌ never for an ONLINE-ONLY item there: it would download the file with no progress and no cancel.
2. **The provider's own trash** (`trash/platform/macos/provider_trash.rs`), ONLY for `DriveTrash::Synced`, and FIRST
   there: a `renamex_np(RENAME_EXCL)` into `trash_dir_for_path`'s answer for the drive's root, counting names up
   (`name 2.ext`) so nothing there is replaced. ❗ It refuses unless that folder carries `com.apple.fileprovider.trash`
   (`~/.Trash` doesn't), so it can never move an item OUT of its drive, which would download an online-only one. ❌
   Never for a third-party drive: OneDrive's `<root>/.Trash` is unsynced, and an item moved there vanishes locally (a
   delete).
3. **Finder over `osascript`** (`trash/platform/macos/finder.rs`), only with `FinderFallback::On`: the person's "Ask
   Finder to delete" click, or the `fileOperations.trashThroughFinder` setting ("Always do this"). Its first ask raises
   macOS's one-time "Cmdr wants access to control Finder" prompt, which must never come as a surprise. A denied
   automation answer (`cmdr_fs::finder_automation`, read without prompting) refuses as `FinderNotAllowed` without
   asking. A symlink never goes here (Finder would trash its target). The in-trash path is Finder's own answer. While
   macOS's prompt is up (automation `NotAskedYet`), the batch's clock pauses (`HumanWaitSource::FinderPrompt` through
   `BatchPersonWait`, re-announced like every person wait), so the ETA doesn't charge a person's reading time to the
   trash.

The whole chain runs with the thread's dataless-materialization I/O policy ON (`carbon::MaterializeDataless`, restored
on drop): a process launched from a shell that turned it off (Claude Code's does, so a dev build would) otherwise gets
`EDEADLK` and folder `-8013` from a File Provider (Apple TN3150). Each landed fallback logs its route at info (`trash`
target, codes only), and a full refusal logs every route's code and carries them in `codes`
(`…513; FSMoveObjectToTrashSync OSStatus -5000; Finder automation denied`).

**What the person sees when every route said no**: `CloudDriveRefused`, whose words blame the cloud drive, offer the
permanent delete (the provider keeps deleted files), and ❌ never send anyone off to Finder. A batch that didn't ask
Finder yet carries the refused items' paths as `finder_may_trash` (on `WriteOperationError::TrashRefused` and on a
partial completion's `TrashRefusedItems`), and the frontend offers "Ask Finder to delete" for exactly those
(`apps/desktop/src/lib/file-operations/delete/ask-finder.ts`). A batch that did ask carries none, so the offer can't
loop.

Rejected: a plain `rename` into `~/.Trash` (no Put Back, no de-duplication) and, for a third-party drive, into
`<root>/.Trash` (the provider adopts it as its unsynced trash and the item vanishes locally: effectively a delete). Not
verified: other providers than OneDrive and iCloud Drive (Dropbox likely, per sxyazi/yazi#4406). Regression anchors:
`an_icloud_refusal_tries_icloud_s_own_trash_then_carbon_core`,
`an_online_only_icloud_file_never_goes_through_carbon_core`, `a_third_party_drive_never_uses_its_own_trash_folder`,
`only_a_folder_marked_as_a_file_provider_trash_counts`; the end-to-end check is the ignored
`a_foreign_cloud_drive_file_still_reaches_the_trash`, run from an app bundle launched with `open` (a shell-launched
process inherits the terminal's access and never sees the refusal).

## Where a trash is (`trash_dir_for_path`)

macOS keeps ONE trash per volume: `~/.Trash` for the boot volume, `<mount point>/.Trashes/<uid>` for everything else.
`trash_dir_for_path` asks Cocoa the same question the trash move itself asks
(`URLForDirectory:inDomain:appropriateForURL:create:`) rather than reconstructing the layout from `statfs` + `getuid`,
so a disk image, a synthetic firmlink, or a volume with no trash answers for itself instead of against our guess.
`create: false` keeps it a pure lookup: asking never brings a trash directory into existence.

**Gotcha: it answers for a VOLUME, not an item.** `appropriateForURL:` resolves the URL's volume, and a path that
doesn't exist has none — so it errors. Every caller asks about paths that are routinely gone by then (the item the user
just trashed is no longer where it was), which is why the resolver walks up to the nearest existing ancestor: same
volume, same trash. ❌ Don't remove the walk; without it the function returns `None` in exactly the case it exists for,
and "Go to trash" silently stops working. `trash_dir_for_path_answers_for_a_path_that_is_already_gone` and
`trash_dir_for_path_climbs_past_several_missing_levels` pin it, and
`trash_dir_for_path_matches_where_the_item_actually_landed` pins the resolved directory against where a real trash move
puts a file.

`None` stays the ordinary answer for a volume with no trash (FAT32, SMB) and on Linux, so callers say "nowhere to go"
rather than reporting something went wrong.

**An item in the trash already is refused** (`AlreadyInTrash`, `trash::move_to_trash_with`, the one door every caller
takes). `trashItemAtURL` on one answers success with the item's own path and moves nothing, so the batch said "Trash
complete" and the history got a row whose two places are one (undoing such an old row leaves the item where it is).
`is_in_trash_folder` asks whether a folder is its own drive's trash or inside it, by path or identity, and only for a
path with a `.Trash` or `.Trashes` in it. A selection all in the trash routes to the permanent delete
(`TrashRouting::PermanentDeleteAlreadyInTrash`). Linux and Windows name no trash folder, so they answer `false`: a
second trash there isn't looked into. (Verified on macOS 27.2.1 on a disk image's own trash, 2026-12-27,
`real_image.rs`.)

## Linux: the XDG trash (`trash/platform/linux.rs`, `xdg.rs`)

The `trash` crate does the move (freedesktop.org Trash spec: the mount's `.Trash/<uid>` or `.Trash-<uid>`, else the home
trash `$XDG_DATA_HOME/Trash`) but doesn't say where the item went, so the arm reads it back from the layout it writes
(`xdg.rs`). A trash folder holds `files/<slot>` and `info/<slot>.trashinfo` (`Path=` the original, percent-encoded); the
crate's slot is the item's name on its first try, then `<name>.2`, `<name>.3`, …, the first whose record AND entry are
both free (`trash` 5.4 `freedesktop.rs::move_to_trash`).

- **Before the move**, each candidate trash folder's next free slot: the home trash plus every ancestor's `.Trash/<uid>`
  and `.Trash-<uid>`. Every ancestor rather than the mount table's pick, so the arm can't disagree with the crate about
  which mount holds the item; it costs a few `lstat`s per item.
- **After**, the one slot that now holds an entry and a record naming the item's canonical path (canonical parent plus
  its own name, as the crate records it) is the in-trash location, journaled as the row's dest like macOS's, so the undo
  is the same rename back. None, or two (a race with another trash of the same path), answer `None`.
- **A trash row with no location makes the op not rollbackable** (`journal::record_trashed` notes
  `TrashLocationUnknown`), so History says why instead of offering a Roll back that can only skip every item (#1737). An
  item Windows may have deleted for good gets the harder `MayBeDeletedForGood` instead.
- **A restore drops the record** (`forget_restored` → `xdg::record_of`), or the desktop's trash lists an item that's
  gone. Shape-checked hard, since the rollback runner calls it after every same-volume restore rename: only an entry in
  `files/` of a folder named like a trash (`Trash`, `.Trash-<uid>`, `.Trash/<uid>`), whose `info/` record starts
  `[Trash Info]`.
- `trash_dir_for_path` stays `None` here: which trash an item WILL go to depends on the crate's mount-table pick, and
  "Go to trash" has nothing to show for a volume.
- (verified against `trash` 5.4.0's source, 2026-12-15; `linux_tests.rs` pins it against the real crate on the Linux
  lanes, `xdg_tests.rs` pins the layout rules on every Unix.)

## Windows: the Recycle Bin (`trash/platform/windows/`)

One `IFileOperation::DeleteItem` per top-level item, on the caller's worker thread in a single-threaded COM apartment it
enters and leaves (`shell.rs`; a thread already in a multithreaded apartment hands the call to a short-lived thread of
its own, since Microsoft supports `IFileOperation` in a single-threaded one only), with
`FOF_NO_UI | FOF_ALLOWUNDO | FOFX_RECYCLEONDELETE | FOFX_EARLYFAILURE`. `IFileOperation` over `SHFileOperationW` because
Microsoft replaced the latter with it in Vista, and only it hands back the in-trash item (`PostDeleteItem`'s
`psiNewlyCreated`). Cancel and progress stay the batch loop's, between items, exactly as on macOS: a same-drive recycle
is one rename, so a folder costs one call.

- **❗ The Shell DELETES what it can't recycle**, silently under `FOF_NO_UI` (a share, a USB stick, a `subst` letter, a
  bin turned off, an item past the bin's size limit). Three walls stop it, and the item stays. Which reason the person
  reads is the next bullet's.
  - **`bin.rs`, before the Shell**: a drive that keeps no bin, and a FILE past the bin's limit. Whether a drive keeps
    one is `cmdr_local::recycle_bin`, the ONE answer the volume's `has_trash` and the switcher row's `supports_trash`
    read too, so the UI never offers a bin the refusal then denies (#1332): a fixed disk (`GetDriveTypeW`) Windows names
    a volume GUID for (a `subst` letter has none), its bin not turned off (`NukeOnDelete`, the `NoRecycleFiles` policy).
    Read live, so a setting changed in Explorer counts at the next question. The limit is Explorer's per-drive
    `MaxCapacity` in MiB under `HKCU\…\Explorer\BitBucket\Volume\{GUID}`, or the `RecycleBinSize` policy's percentage,
    the smaller; 5% of the drive when neither is written, at or below Windows' own starting size. Each policy is read
    for the user and the machine, and the strictest wins: Windows goes by the machine's where they differ. ❗ The
    Shell's flags don't give that file away: it announces it WITH `TSF_DELETE_RECYCLE_IF_POSSIBLE`, deletes it for good,
    and reports `PostDeleteItem` success (`0x00270008`) with no new item. A bin that's merely full takes the item (it
    trims old ones later), so only the limit matters. An item that can't be read is refused too (`Other`), ❌ never
    taken for a folder, which isn't weighed.
  - **`bin.rs` also refuses a damaged bin** (`DriveBin::opens`, `BinRefused`), since the Shell, `FOF_NO_UI` or not, asks
    the person about one in a dialog of its own: to empty the whole bin, or for a folder, to delete it for good, "Yes"
    being the default on both. Until it's answered, neither the item nor a Cancel gets anywhere. Damaged is a file where
    `$RECYCLE.BIN` or the person's `<SID>` folder in it belongs, or a folder they have no right to add to; it's opened
    with those rights, and nothing is written. ❌ Any other answer isn't damage. (Verified on Windows 10 22H2, in the
    running app on a virtual NTFS disk, 2026-12-24.)
  - **The sink's `PreDeleteItem`**: a delete announced without `TSF_DELETE_RECYCLE_IF_POSSIBLE`, which cancels it before
    anything is touched (Microsoft's documented contract for an error from it).
  - **The sink weighs the item again** (`bin.rs`) as the Shell announces the recycle: a file still being written may
    have outgrown the bin since the first weighing, or someone lowered the limit in Explorer, and a call can take a
    while (61 to 224 ms on a bin just made, in the probe below). What's left is a change between that answer and the
    Shell's own look, which nothing here can close: such a delete comes back with no bin item, and logs the error below.
  - **The sink again: any announcement past the first.** One item recycles as one move, so a second means the Shell fell
    back to a folder's children: it does for a folder that can't move whole (past the limit in total, even when each
    file fits), answering the folder `COPYENGINE_S_NOT_HANDLED` and announcing each child for good. A vetoed
    announcement counts as the first, so nothing gets through after a veto either.
  - ❌ Never `FOF_WANTNUKEWARNING` instead: it raises the Shell's own dialog. ❌ Never drop a wall because another one
    or the switcher row ("no trash", the same `cmdr_local::recycle_bin` answer) seems to cover it.
  - **The first delete on a drive may be asked again** (`ask_until_settled`). While a drive's `$Recycle.Bin\<SID>` is
    being made, by our own first delete or another program's, the Shell announces an item WITHOUT the recycle flag, as
    on a drive with no bin: the sink vetoes it, and the person read "no Recycle Bin" on a drive that has one (#2161). So
    that one answer, on a drive `bin.rs` read a bin for, is asked again after each of `WAITS`, and a `trash` warning
    logs each retry with the veto's trigger and flags. ❌ Never relax the veto instead: every try weighs the item and
    passes all three walls afresh, and the last answer stands. A bin whose folders don't open (`BinDamaged`, before the
    Shell or in the sink) is asked again the same way, since a folder half made may answer so too. Every other refusal
    is final at once. (Measured on CI's Windows Server runner, NTFS, a scratch VHD whose bin was removed before each
    round, 2026-12-23, PR #2219: 64 of 1,080 first deletes from 8 threads were vetoed this way (flags `0x202`), and 61
    of 1,992 from 24; none stayed vetoed when asked again. Asked again by the engine, 872 of 872 landed. Once the bin
    exists, 0 of 2,240 parallel deletes were vetoed. A `<SID>` folder that exists without the Shell's setup gets the
    same veto every time, one missing only its `desktop.ini` doesn't: which points to a second delete finding the first
    one's folder half made. A bin left broken that way stays refused. Not seen: the same race between processes, 0 of 54
    first deletes from six at once, too few to rule it out.)
  - A success with no bin item answers `TrashLanding::MayBeDeleted` (§ above) and logs an error (`trash` target): it's
    how the Shell reports a delete for good it chose, so a case none of the walls knows reaches a report.
  - (verified on Windows 10 22H2, NTFS, `C:` with a 5,831 MB bin, sparse files, `windows_tests.rs` on the builder,
    2026-11-21: 5,831 MiB recycled, 5,832 MiB and 64 GiB were deleted for good before `bin.rs`; a folder of two 4 GiB
    files fell back to its children and was vetoed whole; a 4 GiB file into a bin already holding 3 GiB landed.)
- **A refusal says which of the three it was** (#2301), because the way out differs:
  - **`NoTrashForVolume`**: `bin.rs` found no bin on the drive. The dialog offers the permanent delete.
  - **`PastBinLimit`**: a file past the limit (`bin.rs`, before the Shell or when the sink weighs it again), or a folder
    whose contents add up to more. The Shell refuses such a folder exactly as it refuses a damaged bin, so after a veto
    `folder_weight.rs` adds it up off its folders' listings, for three seconds at most. The dialog offers raising the
    limit or the permanent delete.
  - **`Other`** for a folder that couldn't be added up (out of time, or something in it won't read): the dialog shows
    what Windows reported. ❌ Never `BinRefused` then, whose advice to empty the bin would cost what's in there for
    nothing.
  - **`InUse` or `NotPermitted`**: the Shell's own answer to the item as a whole, before it fell back to a folder's
    children (`Veto::first_result`), names it.
  - **`BinRefused`**: `bin.rs` read a bin that takes the item, and the Shell still wouldn't recycle it, mostly a damaged
    `$Recycle.Bin`. The dialog says how to repair it, ❌ never the permanent delete: the bin is a click from working. ❌
    Never this reason where `bin.rs` found no bin.
  - Pinned by `windows_tests.rs::every_refusal_has_its_own_reason` and the bin's own cells.
- **The in-trash location is the Shell's `$R…` item** (`C:\$Recycle.Bin\<SID>\$RAB12CD.txt`), returned in the app
  spelling and journaled as the trash row's dest like macOS's, so the trash undo is the same one rename back. The bin
  lists an item by its `$I…` record beside it (original path, size, date), so a restore then deletes that record
  (`forget_restored`, called by the rollback runner after a same-volume restore rename on a local-disk volume; a no-op
  off Windows and for any other path), or Explorer would list an entry whose item is gone. The pair is the Shell's own
  naming (`$R` and `$I` share their random suffix in one `<SID>` folder), and the restore first proves the `$R` item is
  the one the trash left (`landed_node_holds` when the row recorded its node, a file's size and date), so the record
  removed is that item's. A restore by hand in Explorer is Explorer's own and needs nothing from us; an emptied bin
  reads as "nothing came back".
- **Refusals are read from the Shell's `HRESULT`**, ❌ never its words: a sharing or lock violation (the Win32 codes or
  `COPYENGINE_E_SHARING_VIOLATION_SRC`) is `InUse`, which the dialog words with a Retry (closing the item elsewhere is
  the fix), an access refusal `NotPermitted`, the rest `Other`. The `detail` carries the `HRESULT`.
- **❗ A name Win32 rewrites is refused before the Shell** (`shell_spelling`, #1842): the Shell parses plain paths only,
  so asked to recycle `notes.` it would take `notes`. Such an item (or one in such a folder) answers `NameNotRecyclable`
  and stays; the dialog offers a rename or the permanent delete, which does reach it. ❌ Never rename it for the person
  to get it in: the bin would then list, and Explorer restore, a name they never gave it. A folder with an ordinary name
  recycles whole, whatever its contents are called.
- **A read-only file recycles**: Windows moves one like any other, so it isn't Locked here (only the permanent delete
  and an Overwrite refuse it, `local_disk::locked_against_removal`).
- **"Go to Recycle Bin" opens File Explorer** (the app's `open_trash_view`, in
  `apps/desktop/src-tauri/src/commands/file_actions/platform/windows.rs`: `ShellExecuteExW` with
  `FOLDERID_RecycleBinFolder`'s ID list), and `trash_dir_for_path` answers `None`. Decision (#1332): the bin is one
  Shell view of every drive's `$R…` items, whose names and places only the `$I…` records hold, so no folder a pane lists
  is it; a virtual listing of the records would be a second Recycle Bin to keep in step with the Shell's. The frontend
  asks `open_trash_view` first (macOS and Linux answer `NoView` with no I/O), so the toast never lands a pane on a `$R…`
  name either. A drive with no bin answers `NoView`, and the pane path says there's no trash.
- (verified on Windows 10 22H2, NTFS, `windows_tests.rs` on the builder and the running app, 2026-11-21: a file and a
  folder on `C:` land as `$R…` items with their bytes, a file another program holds unshared refuses as `InUse` and
  stays, so does a folder holding one, a junction recycles as the link and its target stays, a file through
  `\\localhost\C$` (no bin) is vetoed by the sink and by `bin.rs` each on its own, and a restore by rename plus
  `forget_restored` takes the entry out of the bin.)

## A trash of online-only cloud content becomes a delete (`cloud_trash.rs`)

A third-party File Provider under `~/Library/CloudStorage/<domain>/` evicts files it has uploaded, leaving a placeholder
macOS marks `SF_DATALESS` (Finder calls these "online-only"). `cloud_trash::is_online_only` is the one `SF_DATALESS`
read. The per-OS halves (where the item sits, and its own mark) are `cloud_trash/platform/`.

**The reason for the whole feature is the DOWNLOAD, ❌ not the refusal.** The Trash is a folder on the boot volume, so
putting an evicted file there means pulling its bytes back from the provider first, and macOS does exactly that: an
online-only Dropbox file trashed in ~500 ms and landed in `~/.Trash` at its full 111 kB (verified on macOS 27.0, prod
build, 2026-09-17). Three small PNGs is half a second; a folder holding 50 GB of online-only content is 50 GB over
someone's connection, to fill a folder they are about to empty, for files they just said they don't want. That is why
the routing fires even in the cases where the trash WOULD have succeeded, and why ❌ nobody should "simplify" this into
reacting to an error.

Reacting to the error wouldn't work anyway, on two counts:

- **It isn't deterministic.** The same file trashed at 08:45, was refused at 09:06:00, refused again at 09:06:36, and a
  sibling went through at 09:06:20 (same log). "Try it and see" is not a design.
- **One condition, two `NSError` codes.** 513 (`NSFileWriteNoPermissionError`, «you don't have permission to access it»)
  and 3328 (`NSFeatureUnsupportedError`, «the volume "Macintosh HD" doesn't have one») both come back for it, and they
  land in two different `TrashRefusalKind` buckets. The item's own flag is the reliable signal, and it answers before a
  byte moves.

**`SF_DATALESS` is `0x40000000`**, from `/Library/Developer/CommandLineTools/SDKs/MacOSX.sdk/usr/include/sys/stat.h:359`
("file is dataless object"), verified on macOS 27.0 / Command Line Tools, 2026-09-17, against a real evicted Dropbox
file whose `stat -f "%Sf"` reads `compressed,dataless`. ❗ The `libc` crate does NOT export it (its `SF_*` set stops at
`SF_SETTABLE` / `SF_ARCHIVED` / `SF_IMMUTABLE` / `SF_APPEND`), which is why the constant is declared in
`cloud_trash/platform/macos.rs` with that citation.

**Windows has the same problem with Cloud Files placeholders** (OneDrive and every other sync engine on the Cloud Files
API). The Recycle Bin is a folder on the same drive, and a file manager that recycles an online-only placeholder
downloads it first (Total Commander's users hit it with OneDrive), while Microsoft says files deleted from the cloud,
online-only ones included, "don't appear in your computer's Recycle Bin" (support.microsoft.com, "Restore files deleted
from your OneDrive", read 2026-12-08): OneDrive keeps them in its own. **Decision**: the same routing, with the Windows
halves in `cloud_trash/platform/windows.rs`:

- **The mark** is a FILE's recall bit (`FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS` or `_ON_OPEN`, `cmdr_fs::cloud_files`),
  off `symlink_metadata`'s attributes. A folder never counts, as on macOS: its walk answers.
- **The place** is "the item AND its folder are Cloud Files items" (`cmdr_fs::cloud_files::placeholder_state_at`, two
  folder records, nothing opened). Windows has no fixed layout like `CloudStorage`, but only a registered sync engine
  can make a placeholder, so the record is the proof. The parent half keeps a sync root's own folder on the trash, like
  a macOS drive root. ❗ It assumes a sync root's folder carries the cloud tag itself; if one doesn't, its direct
  children keep the trash, the cautious side (real-desktop check pending). There's no "known provider" filter: no Cloud
  Files engine is known to make deletes final.

**Decision**: F8 opens the permanent-delete flow when a selected item is inside such a drive AND carries `SF_DATALESS`.
The confirmation dialog looks different from the trash one, so the swap is visible, and the provider's own server-side
retention (Dropbox keeps 30 days) means the file is still recoverable. The frontend asks `trash_routing_for_paths`
before it opens the dialog; the answer is a typed `TrashRoutingAnswer`, and the routed case lands in the same permanent
delete Shift+F8 runs, with the same `WriteOperationType::Delete`.

**Reading the flag never materializes anything.** `symlink_metadata` + `st_flags` is metadata only; ❌ never open or
read a file to find out, which would be the very download this exists to avoid. `symlink_metadata` also keeps the LEAF
symlink unfollowed, matching the rule below.

**What the rule matches**, and why each edge is where it is:

- The item carries `SF_DATALESS`. ❌ NOT "it's in a cloud folder": an ordinary, materialized Dropbox file trashes
  perfectly well, and routing it to a permanent delete turns a working trash into data loss. Being in the drive only
  makes the flag meaningful.
- A path strictly inside `~/Library/CloudStorage/<domain>/`, Apple's documented File Provider location since macOS 12.3.
  Provider identity itself is `cmdr_fs::cloud_provider`'s single source; this module only asks it.
- ❌ NOT iCloud Drive (`~/Library/Mobile Documents/com~apple~CloudDocs/`). Its synced trash
  (`~/Library/Mobile Documents/.Trash`) takes an online-only file WITHOUT a download, through `trashItemAtURL` or, when
  `fileproviderd` refuses that, the provider-trash route (see "A cloud drive refuses the trash"), so the download this
  routing exists to avoid never happens there, and F8 stays a real trash.
- ❌ NOT a provider Cmdr doesn't know by name (`CloudProvider::keeps_deleted_items_recoverable`). A `CloudStorage`
  directory is not proof of a cloud service: MacDroid publishes an Android phone as a File Provider
  (`CloudStorage/MacDroid-<device>/`), where a delete is final and nothing keeps a copy. The dialog this routing opens
  promises one, so an unknown provider keeps the OS trash and its refusal, which loses nothing.
- ❌ NOT the `CloudStorage` container, and ❌ NOT a drive's own root. Deleting a whole cloud root permanently would take
  the account's entire local copy; that one keeps the OS trash and its refusal.
- ❌ NOT "any location with no trash". A freshly formatted USB stick answers "no trash" from a volume probe only because
  nobody has trashed anything on it yet, and routing that to a permanent delete would be a data-loss bug.
- ❌ NOT a volume question at all. A File Provider folder is not its own volume: `~/Library/CloudStorage/Dropbox` and
  `~` report the same device on the same `/dev/disk3s5` (verified on macOS 27.0, `stat -f '%d'`, 2026-09-17), so
  `trash_dir_for_path` answers `~/.Trash` for these paths and can see nothing.

**A selected FOLDER is answered by the walk the dialog already runs.** `SF_DATALESS` lives on files, so a folder never
carries it. `routing_for` reports `folder_may_hold_online_only` instead, and the confirmation's scan preview tallies
evicted entries as it descends (`scan_walker.rs`'s `OnlineOnlyWatch`, armed only for a `Delete`-purpose preview, by
`selection_touches_known_cloud_drive`), publishing `online_only_found` on `scan-preview-progress` and `-complete`. ❌
Never a second walk, and ❌ never a walk for a plain-file selection: one `symlink_metadata` per selected item is the
whole cost there. The arming gate is what keeps every ordinary scan byte-for-byte what it was, including the extra
`lstat` the oracle-served (cached-listing) path needs, since a cached `FileEntry` carries no `st_flags`. One hit ends
the probing. Both the gate and the routing resolve symlinks once per distinct PARENT folder (`SiblingResolver`): per
source, ⌘A on 200,000 siblings spent ~9 s in `realpath` before the walk started, and a transfer paid it too for a flag
nothing reads (#1951).

**All or nothing across the selection.** One online-only item routes the whole gesture. ❌ Not per item: splitting one
keystroke into "these go to the Trash, those get deleted permanently" is two mental models in one confirmation, and no
readable copy comes out of it. An empty selection, an item we can't stat, an unreadable home directory, and a timeout
all answer `Trash`: an unanswerable question means the OS attempt, never a delete.

**The routing also says HOW MUCH of the selection is evicted**, because that's the one thing the confirmation's two
wordings differ on: the mixed banner offers "deselect all online-only files" as a way out, and the all-online-only one
can't, since that would leave nothing selected. So `TrashRouting` has two delete variants,
`PermanentDeleteAllOnlineOnly` and `PermanentDeleteMixedOnlineOnly`, rather than one variant plus a field nothing forces
you to set. Both run the same permanent delete.

- **`All` is a claim, so it's only made about items positively read as evicted.** Anything that didn't resolve or
  couldn't be stat'ed counts toward the ordinary side and lands on `Mixed`. That copy says less and its remedies still
  work, so guessing wrong costs nothing; the other direction would tell someone every file they picked is online-only
  when one of them was merely unreadable.
- **A FOLDER's walk can only ever produce `Mixed`.** It reports one boolean for the whole subtree (`online_only_found`),
  so a hit says "something in here is evicted" and nothing about the rest, and a folder holding one evicted file beside
  a hundred ordinary ones is the ordinary case. The frontend maps that hit to the mixed wording (`DeleteDialog.svelte`'s
  `onlineOnlyFoundByWalk`).

**A refusal that IS online-only suppresses the Full Disk Access offer.** `trash_files_with_progress` stats each refused
item (`trashItemAtURL` is atomic, so a refusal left it exactly where it was) and sets `online_only` on
`WriteOperationError::TrashRefused`. Per the two-codes finding above, a 513 refusal of an evicted file is
indistinguishable by reason from a real permission problem, and telling someone to go grant Full Disk Access when their
file simply lives on Dropbox's servers is a wrong answer they would act on. The frontend gates the paragraph on it
(`transfer-error-messages.ts`).

**Symlinks resolve first, but only above the leaf.** Dropbox links `~/Dropbox` at its `CloudStorage` drive, so a literal
prefix test would miss half the ways a person reaches the same file. `resolve_through_symlinks` canonicalizes the
nearest existing ANCESTOR and re-attaches the names below it, which also survives a leaf that's already gone. The leaf
itself is deliberately left unresolved: trashing a symlink acts on the LINK, so a link in an ordinary folder pointing
into a cloud drive keeps the ordinary behavior.

**What the tests can't prove.** Only a File Provider can set `SF_DATALESS`, so no test creates a really-evicted file.
`routing_with` takes an injected `ItemFacts` reader and `OnlineOnlyWatch` an injected probe; the suites pin the RULE and
the WIRING, while the flag read itself (`st_flags & SF_DATALESS`) rests on the header citation and David's
`stat -f "%Sf"` check above.
