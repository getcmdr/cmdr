# Archive edits: details

Read this before any non-trivial work here: editing, planning, reorganizing, or advising. The must-knows are in
`CLAUDE.md`; the surrounding managed-op machinery (lanes, admission, conflicts, the settle contract) is
`../../DETAILS.md`, and the mutation mechanism itself is `crates/cmdr-archive/src/mutation/DETAILS.md`.

Editing a `.zip` (mkdir/mkfile/rename/delete inside, or copy/move INTO one) is a temp+rename rewrite (O(archive), or
O(added) for an add, the mutator's lean append), not a metadata syscall, so it runs as a managed op through
`spawn_managed`, NOT `run_instant`. The `archive_edit/` module is the driver; the mutation mechanism (`ArchiveMutator`,
temp+rename safe-overwrite) lives in the archive backend (`crates/cmdr-archive/src/mutation/DETAILS.md`).

## Reaching the edit driver: parent-aware write-routing

A write only reaches this driver if the routing seam DETECTS its target as archive-inner. That detection MUST be
parent-aware, not `std::fs`-only: the sync `archive::path_is_inside_archive` / `path_crosses_archive_boundary`
predicates confirm a `.zip` via `std::fs::metadata` + a local magic read, which silently returns FALSE for an `smb://` /
`mtp://` path — so a write inside a remote zip would fall through to a plain parent-volume write and error confusingly
(data-safe, but wrong). So the routing seams call the async `OperationVolumes::path_is_inside_archive` (delete
`../delete/mod.rs`, rename `../rename.rs`, copy-out / move-out source
`commands/file_system/volume_copy.rs::resolve_source` and the scan-preview source) and `path_crosses_archive_boundary`
(create `../create.rs`), which confirm through the parent's OWN `get_metadata` + 512-byte `read_range` for a remote
parent (`cmdr-archive`'s `ArchiveConfirmer::confirm_on_parent`, the same one the registry's `resolve` asks) and keep the
zero-network `std::fs` fast path for a local one. Copy/move INTO already routed correctly (the dest goes through the
async `resolve` → `dest_resolved.is_archive`). The `route_*` functions then re-split the confirmed app path with the
pure-text `routing::archive_and_inner` (`archive_boundary_candidate_at`; NOT `confirm_archive_boundary`, whose `std::fs`
confirm would wrongly fail for a remote zip): confirmation already happened at the seam. Pinned by
`crates/cmdr-archive/src/confirmer_test.rs` (the confirm: local, remote, a sniff fault, mislabeled) and the
`path_is_inside_archive_*` tests in `crates/cmdr-volumes/src/registry/archive_routing.rs` (the registry's routing).

## The write guard (`routing.rs`)

Every existing-archive route (create, rename, delete, copy-in, move-out) calls `ensure_archive_writable` before the
mutator, typed `ReadOnlyDevice` on a refusal. It answers by the format the host REGISTERED the archive routed there with
(`registered_archive_format`: `resolve` on the parent drive, `RoutedKind::Archive`, `ArchiveVolume::format`): `Zip` and
`Ooxml` are writable (`crates/cmdr-archive/DETAILS.md` § "Document containers are zips you can edit"), every other
format is refused. That one answer covers a built-in name (registered as its suffix's format) and a name the person
ADDED in Settings (`.ktmod`, registered as what its bytes were confirmed as). With nothing routed there, a built-in name
answers by its suffix (`ensure_zip_writable`), and an added name, which says no format, is refused, so a site that skips
the host can only err read-only. Why bytes and never a default: `crates/cmdr-archive/DETAILS.md` § "Archive extensions
the person added".

`is_document_container` (whether copy-in leaves out `__MACOSX` sidecars, `Changeset::document`) reads the same
registered format, so a zip added to the Docs & packs row keeps a document's guards. Pinned by `routing_tests.rs`.

## Local vs remote: one closure, one dispatcher (`run_managed_edit`)

Every apply site in `archive_edit/` runs its plan+apply through
`engine::run_managed_edit(parent_volume_id, archive_path, state, plan_and_apply)` rather than a bare
`spawn_blocking(mutator::apply(...))`. The closure is the SAME blocking plan+apply either way — it plans against, and
mutates, the path it's HANDED. The dispatcher (keyed on `parent.supports_local_fs_access()`) decides what that path is:

- **Local parent**: byte-identical to before — the closure runs on the REAL archive file, and the mutator's own
  temp+rename commits the edit. No pull, no upload.
- **Remote parent** (direct SMB / MTP): routed through `remote::pull_apply_upload_swap`.

**One failure type for both paths.** Every stage, local planning and the remote pull, upload, and swap alike, returns
`edit_error::EditError` (`Cancelled` or `Op(WriteOperationError)`), so the driver's terminal-event handling can't tell a
local edit from a remote one. It sits in its own leaf because `engine` dispatches INTO `remote` and both name it:
defining it in either one welds the two into a module cycle, which is exactly what a twin-enum-plus-`From` pair did
before the two became one type.

**A committed edit shows itself.** Once the dispatch returns `Ok`, `run_managed_edit` drops the archive's parsed index
(`OperationVolumes::forget_archive_index`) and re-reads every listing open at or inside the archive
(`refresh_archive_listings`), all before the caller emits its terminal event, local and remote alike. Nothing else does
it reliably: the FE's post-op `refresh_listing` skips an archive listing (not local, and its volume claims a watch), the
local content watch rides FSEvents (late or dropped for the app's own swap; `crates/cmdr-archive/src/watch/DETAILS.md` §
"Interaction with mutation"), and a remote parent has no watch at all. Living in the chokepoint, it covers copy and move
into, delete, rename, mkdir, mkfile, and move out with no per-route call. Pinned by
`driver_tests::an_open_listing_inside_the_zip` (getcmdr/cmdr-reports#55).

Because the local mutator's `raw_copy_file` needs a `Read + Seek` source (which async ranged reads can't give), a remote
edit does NOT edit in place — it PULLS the `.zip` to a local temp, runs the ordinary local closure there, uploads the
rewritten temp under a remote temp name, then swaps. This means a remote edit needs only streaming read + write + rename

- delete on the parent; it does NOT depend on the SMB positioned-read (`read_range`) primitive that BROWSING needs (the
  CD is parsed from the pulled-local copy, not over ranged reads).

## Remote edit: the data-safety contract (`remote.rs`)

The remote ORIGINAL is byte-for-byte untouched until the very last swap:

1. **Pull** streams the remote `.zip` to a local scratch copy (`open_read_stream`, cancel-checked between chunks,
   `fsync`ed). Writes nothing remote.
2. **Apply** runs the closure on the local copy — the mutator's temp+rename commits onto the scratch file. A
   cancel/fault leaves the scratch file as the pulled original; nothing remote changed.
3. **Upload** streams the edited copy to a NEW remote name (`foo.zip.cmdr-tmp-<uuid>`) via `write_from_stream`; the
   original keeps its name and bytes. The temp is a staged write's, recorded in the in-flight ledger; a cancel/fault
   abandons it, which removes the partial. Every edit route hands `run_managed_edit` its
   `MutatorHooks::remote_progress_observer`, so the upload reports its own `Transferring` axis over the rewritten
   archive's bytes, then indeterminate `FinishingTransfer` through close and swap, under the op's own type (the pull
   stays silent). The upload and the swap are `place_file.rs`'s, which a save of an edited file lands through too
   (`../save_back.rs`), except on an object store, where the edited zip goes straight over the old one
   (`place_whole.rs`) and keeps its metadata, storage class, tags, and access. What both take is in `placing.rs`. The
   zip keeps its own mode (`Wears`, set on the temp): the server's default showed a private zip to everyone there. On a
   share it keeps its access list, which the temp gets while it's empty (`Upload::access_of`), a lean commit's too.
4. **Swap** is the ONLY step that changes the original: a staged write's swap landing
   (`StagedWrite::begin_over_original`, the copy engine's file→file Overwrite, `WriteStaging::StageOverOriginal`). On a
   backend whose forced rename replaces a file in one step (SMB's `ReplaceIfExists`, a local disk) that one rename is
   the swap, and the name never goes empty. Everywhere else (MTP, SFTP, WebDAV, ADB) the original is renamed ASIDE under
   a `FileAside` record (on disk before the move; when the ledger can't confirm it, nothing moves), the temp renamed
   onto its name, and the aside deleted last, ❌ never a rename onto a live name (MTP allows same-name siblings, so that
   would DUPLICATE, and SFTP's forced rename may delete first). A complete archive is at one of the two names at every
   moment: a refused landing puts the original back, a crash leaves the aside record, whose sweep puts the original back
   to an empty name or removes it once the edit is whole at the name, and an aside that won't delete stays beside the
   edit. The rules are `../transfer/DETAILS.md` § "File writes are staged"; ❌ no copy of them here. An object store has
   no swap: `Volume::publish_whole` replaces the zip in one write, judged against the pulled look (`place_whole.rs`). It
   refuses one whose access it can't keep (`ArchiveAccessWouldChange`), and nothing was written.

- **Decision: the swap is the copy engine's landing, not a swap of its own.** One landing function owns every swap (the
  copy engine's file Overwrite lands the same way), so the remote edit inherits its one-step replace, its recorded
  aside, its refusal rules, and its outage settle instead of keeping a third copy of them. The ledger records each
  aside's destination, so nothing parses aside names back, and the next launch's (or arrival's) sweep restores an
  orphaned original instead of the next edit in that folder. So does the next listing of its folder, once per session
  (`OperationVolumes::on_folder_listed`, `../in_flight_listeners.rs`): the share never left, so no arrival comes, and
  the folder the user opened is missing the archive. The sweep asks the server itself (a stat, then a no-clobber rename)
  whether the name is free, ❌ never a listing compared byte for byte, so a case-insensitive server answers in its own
  case rules.

**The swap's ledger home is the parent's id** (`pull_apply_upload_swap`'s `parent_volume_id`). An archive edit's state
names no volume for it: a move out's is the one it extracts onto (`WriteOperationState::landing_on`, for what the
extract leaves in the ledger), and the archive it rewrites can be on another. So the swap names its own, and a swap
whose record has no home fails closed with nothing cleared.

**A dropped share is waited for at every remote step** (`outage_wait.rs`, the copy's wait from
`../transfer/volume_outage.rs`, one outage cap for the edit): the pull runs again (it rewrites the local copy from its
first byte), an upload runs again from the local copy into a fresh temp (the partial goes after the wait, when the
delete can reach the share), and a swap step the transport cut off is settled once the share is back
(`CutOffLanding::resume`, the archive compared in full against the local copy): a whole temp lands without uploading
again, a gone temp counts as landed only when the archive holds exactly the edited bytes, and anything else uploads
again. A wait that ends without the share gives the swap up under the refusal rules (the original put back, or its aside
kept recorded for the share's return) and says "Lost the connection to {server}" (`ServerConnectionLost`), unless the
landing's own outcome (`NewDataKeptAt`) outranks it, and an original left at its aside wraps it in `OriginalsKeptAside`,
naming the aside (`EditLeftovers`, #1697: the archive's name stays empty until the share is back); a Cancel reads as the
cancel it is, and its `write-cancelled` names a landing it kept or a ` (recovered)` archive it saved
(`engine.rs::EditLeftovers`, the `LandsWhenBack` and `Rescued` lines a copy's carries), as a failure does beside its
cause (`NewFilesKept`). A server that didn't answer with its session live is given time the same way, then the same
settle (`transfer/volume_outage.rs::wait_to_run_again`). ❗ Clearing a half upload (`outage_wait::clear_stage`) and a
last look at a cut-off swap run against that same server, so neither may hold a Cancel or a give-up for more than five
seconds; what they leave stays recorded. Neither shape ever leaves the share without a whole archive: a one-step replace
never empties the name, and an aside swap keeps the original whole at its aside. Pinned by `remote_outage_tests.rs` (a
drop at the pull, the upload, and each step of the swap, both shapes, a stale error on the move aside, a silent share's
Cancel between two uploads and inside one, a share that stays gone before and after the move aside, a Cancel in either
wait, a refusal that fails at once, and a drop at the stat after a refused move aside, which waits and takes the spare
temp away: `transfer/DETAILS.md` § the aside-first swap, #1696).

A cancel at ANY point before the swap's landing rename leaves the remote original whole (the local scratch dir and any
partial remote temp are cleaned up: a RAII `ScratchDir` and the staged write's abandon). Pinned by `remote_tests`
(round-trip, cancel-before-swap-leaves-the-original, and the sibling-allowing swap), plus live-remote integration proofs
that drive `pull_apply_upload_swap` against a REAL backend: the backend-blind scenarios in
`network_archive_test_support.rs` (edit, cancel before the swap, routing detection, extract-out, copy-into, compress),
which `smb_archive_integration_test.rs`, `sftp_archive_integration_test.rs`, and `webdav_archive_integration_test.rs`
drive, and `mtp_archive_test` under the `virtual-mtp` feature
(`virtual_mtp_archive_browses_and_extracts_via_read_range` +
`virtual_mtp_remote_zip_edit_deletes_an_entry_through_the_device`, exercising the MTP aside swap). Cost: O(archive)
network per edit for the pull, documented and accepted, and for the upload unless the lean commit below takes it. What
the zip wears comes along where the server keeps it (`placing.rs::Wears`).

## Another app saves the zip during an edit

The newer zip stays, nothing of the edit goes into it, and the operation ends with `ArchiveChangedMeanwhile`, naming the
zip the person knows (#2437). A move deletes its originals only after an edit that landed, so it keeps them all. A zip
that changes AFTER the edit landed, while the originals go, is #2427.

- **Local**: the closures open the zip before they plan against it (`opened_zip.rs`), and the mutator looks again before
  its swap: `crates/cmdr-archive/src/mutation/DETAILS.md` § "Another app saves the zip during an edit".
- **On a server or phone** (`../transfer/original_look.rs`, `OriginalLook`): one stat before the pull's first byte, one
  after its last (a copy half old and half new is never edited), and one right before the swap touches the name. The
  last sits in the landing itself (`StagedWrite::only_over`), so every try asks again, one after an outage included:
  waiting for a share is when somebody else has the most time to save. An unanswered stat waits for the share like any
  step; a refused one, or nothing at the name, counts as a change. ❗ A swap's own rename that timed out can go through
  between two of those looks. So once a swap was cut off, the temp gone means the edit landed, the original at its aside
  means the swap carries on, and only then is it another app's zip. The aside's record stays for a sweep even then
  (`staged_write_landing.rs::original_changed`).
- **An edit that changes nothing** still lets a move's empty folder go, because the zip has one. So it looks once more
  too (`opened_zip::still_the_same`, `LandedNote::lets_originals_go`).
- **The panes read the zip again** after a refusal (`run_managed_edit`), since the person is told to look at it.
- **A move out** looks before its extract (`move_out.rs`, `ExtractedFrom`), since the delete takes entries because of
  what the extract landed: a local zip is held open from there on, a remote one's look goes along as
  `RemoteCommit::since`. Changed in between, the copies stay where they landed, the entries stay in the newer zip, and
  the move ends as `SourceNotRemoved` with this as its cause. ❗ Its message never says to delete the original: the
  newer zip may hold a newer one than the copy.

**What a server's answers can miss.** The look compares every field the stat gives: size, date (whole seconds), and node
number. Two saves of the same size within one second look alike where there's no number. A server that gives no date
leaves it to size and number, so there a save that keeps the size is missed. One that gives no size leaves it to the
date, and one that gives neither can't tell, which counts as a change. A phone (MTP) is asked about the zip by its
number (`Volume::fresh_metadata`), so no older listing answers.

**A save between the last look and the rename behind it**, one round trip, is kept beside the edited zip where the
server replaces through an aside, and the person hears (`../transfer/DETAILS.md` § "File writes are staged"). **What's
left**: a server that replaces in one step (SMB, NFS), where that save is replaced.

Pinned by `remote_changed_meanwhile_tests.rs` (a save at each step, both kinds of swap, a server without dates or
sizes), `staged_write_cut_off_tests::a_swaps_own_late_rename_is_not_mistaken_for_another_apps_save`,
`remote_outage_tests::a_zip_saved_while_the_share_was_out_stays`, and `zip_changed_meanwhile_tests.rs` (each operation
end to end, local and remote).

## An edit that changes nothing

A copy or move INTO a zip whose every item was skipped plans an empty changeset (`Changeset::is_empty`), and
`copy_into.rs` ends before `mutator::apply`, which rewrites the archive whatever it's handed: the zip keeps its bytes
and its date, and no temp is made. A remote one still pulls, since the plan reads the archive, then hears it from the
note (`LandedNote::is_unchanged`) and uploads nothing. ❌ Never inferred from silence: an edit that says neither
"landed" nor "unchanged" uploads. The operation completes and reports its skips as ever, and a move deletes no source.
An empty folder is a change, so it lands. Pinned by `copy_into_unchanged_tests.rs`.

## Remote edit: the lean commit (`remote_tail.rs`)

An edit that only ADDED (copy or move into the zip, a new folder or file) lands locally as the mutator's lean append
(`crates/cmdr-archive/src/mutation/DETAILS.md` § "Adding without rewriting"): the edited copy starts with the original's
bytes up to its old central directory. So step 3 doesn't upload the whole archive; the server builds it from the
original and only the tail crosses the network. Adding 1 MB to a 2 GB zip on a NAS moves 2 GB down (the pull) and about
1 MB up, where a full upload moved 2 GB both ways.

1. **The note.** `MutatorHooks::on_landed` records what each `apply` landed as (`LandedNote`), and the commit
   (`RemoteCommit`, from `MutatorHooks::remote_commit`) carries it to `pull_apply_upload_swap`. Exactly one apply that
   was a lean append offers a lean commit; none, a full rewrite, or several (the working copy then came from something
   other than the remote original) upload whole. An edit that had nothing to change says so instead
   (`record_unchanged`), and nothing is uploaded or swapped (§ "An edit that changes nothing").
2. **Asked before any work**: the parent must answer `supports_copy_within` and `supports_write_at_offset` (SMB today;
   the `InMemoryVolume` knobs `with_copy_within` + `with_write_at_offset` in tests). SFTP copies on its server but can't
   write at an offset, so it uploads whole without copying first.
3. **The server copies** the remote original into the staged write's temp (`copy_within`, SMB's copychunk), then the
   copy is **checked**: its length is the original's, and its bytes at the old directory's offset are the old directory
   the local edit carries verbatim (`TailRewrite::original_cd_moved_to`), read back in 1 MiB windows. That directory
   names every entry's offset, sizes, and CRC, so a remote archive replaced since the pull fails it, never a splice of
   two archives. The commit then asks whether the zip changed, before it uploads the whole archive for nothing (§
   "Another app saves the zip during an edit").
4. **The tail goes over the copy** from the old directory's start (`write_at_offset`, SMB's writer opened at an offset,
   `crates/cmdr-smb/src/volume/write_at.rs`), streamed off the local copy. The new archive is always longer than the
   original (the old directory moves behind the new entries), so nothing stale survives past its end.
5. **The swap** is the unchanged staged landing, with the local copy as the settle's reference.

Any refusal or fault (a server without copychunk, `NotSupported`, a mismatch, a dropped share) abandons the temp and
falls back to the whole upload with its outage waits; the lean commit is tried once, on the first attempt. A cancel ends
the edit with the temp abandoned and the original whole. Progress reports one `Transferring` axis over the kept bytes
(the server's copy, clipped to them) plus the tail. Pinned by `remote_tail_tests.rs` (an add moves only its tail; no
copy without both features; a delete uploads whole; an archive replaced since the pull stays; a cancel during the copy;
the note's one-apply rule) against the `InMemoryVolume`, and on a real share by `cmdr-smb`'s
`copy_test.rs::smb_integration_copy_then_write_at_an_offset_rebuilds_the_file` (Docker; not run in every lane).

Not yet: the pull itself. Planning (conflicts, the archive index) runs on a local working copy, so the archive still
comes down once; planning against ranged reads of the remote archive would take that away too.

**An upload temp the abandon couldn't delete.** The share was out, or refused, so the temp stays listed. Every edit's
terminal (`engine.rs::EditLeftovers::of`, a compress's and a move-out's rewrite included) hands it to the background
cleanup on the parent's drive, in the parent's path space, as a copy's stop does (`../transfer/leftover_cleanup.rs`):
removed once the share is back, else left to the drive's next arrival, ❌ never to the next launch (#574), and
`write-cancelled` names it (`Refused` / `RemovedWhenBack`); a failure names the new archives it kept beside its cause
(`EditLeftovers::beside`). The move-out had skipped it (#1696's other path), so its rewrite's temps went unreported and
waited for the next launch. Pinned by
`engine_tests.rs::a_temp_a_stopped_edit_left_on_a_share_that_is_out_waits_for_the_drives_next_arrival` and
`move_out_tests.rs::move_out_whose_rewrite_stops_names_the_temp_it_left`.

**Stale upload-temp reaping.** A crash or kill between the upload finishing and the swap's landing can leave the
fully-uploaded temp on the remote under its `<archive>.cmdr-tmp-<uuid>` name. It's harmless (the original is intact and
the temp holds the NEW bytes), but untidy. `pull_apply_upload_swap` reaps it at the start of the next edit of the SAME
remote archive — the mirror of the local mutator's `reap_sibling_temps` — via a single `list_directory` of the archive's
parent (split by the app path, so on Windows a POSIX server's `sub\a.zip` sweeps its own folder, never `sub`), deleting
siblings that match this archive's own temp shape. ❗ It skips every temp the in-flight ledger records for the parent
(`in_flight_temps::is_recorded_on`, as the transfer's reap does): a recorded temp is a live upload of ours, or a landing
rescue that couldn't leave temp space, whose temp holds the edit until the sweep lands it. Best-effort and non-blocking
(a listing/delete failure is logged at debug, never fails or delays the edit); one round-trip, nothing on the read path.
Pinned by the `remote_edit_*` reap tests in `remote_reap_tests` (stale-same-archive reaped, fresh spared, other-archive
ignored, delete-failure doesn't fail the edit, a recorded year-old temp spared).

- **Decision — age-gate the remote reap at 24 h (`REMOTE_TEMP_REAP_MIN_AGE`); the local reap has no threshold.** The
  local reap spares a temp this process still writes (a copy or a compress that replaces the zip, which can run beside
  an edit), so any other local leftover is ALWAYS an abandoned build. A remote share is multi-machine: a
  `<archive>.cmdr-tmp-*` sibling with this exact shape may be a LIVE upload from ANOTHER Cmdr instance mid-flight, so
  the remote reap deletes only leftovers whose reported mtime is older than 24 h (an entry with no mtime is treated as
  fresh and spared). Why 24 h: it must comfortably exceed the longest plausible single-archive upload (tens of GB over a
  slow link still finishes in well under a day) PLUS clock skew between this machine and the remote's mtime clock (SMB
  reports server mtime, MTP the device's; the dangerous direction is a server clock BEHIND local, which inflates the
  computed age). The leftover is harmless while it waits and gets cleaned lazily at a later edit, so erring long costs
  almost nothing; erring short risks deleting a legitimate in-flight upload. Consequence, accepted: a
  crash-then-immediate-retry of the same archive leaves the leftover in place until an edit more than 24 h after the
  crash — mtime alone can't tell "my own crash seconds ago" from "another instance uploading now."

## An archive Cmdr couldn't open

(`fresh_openable.rs`, `../unopenable_archive.rs`; Decision/Why, David 2026-12-23, #2306: warn clearly, then let the
person go on). The limits protect the computer's memory from crafted archives, and another app may well open what's past
them, so ❌ don't raise them, and don't keep a person from making one.

- **A person is asked before a byte is packed**: `write-unopenable-archive` names the limit, and the compress parks on
  `state.unopenable_archive` like a move on its Locked question. "Make it anyway" goes on; no is the ordinary cancel.
  Only a 7z has the third limit, so where that's the one it runs into and a zip of the same items would open, "Make a
  zip" is on offer too (`can_make_zip`): the same plan as a zip beside the 7z's name, numbered past anything there
  (`free_zip_beside`), ❌ never over it, since nobody was asked about replacing that. Never offered for a 7z that
  encrypts its filenames: a zip's stay readable. A name the archive can't hold is refused first, so nobody says yes only
  to be turned down.
- **An agent's compress stops with `ArchiveTooBigToOpen`** (`unopenable_archive::may_ask`: a person's own operation,
  with no `StartAnswers`), and no tool answers a person's question: `cmdr://state` shows it as
  `pendingUnopenableArchive`, whose only way out there is cancel.
- **It's still checked before it gets its name, less thoroughly** (`ReadsBackAs::EntryCount`): the three byte counts
  agree, and its directory is walked entry by entry (`ArchiveVolume::count_entries`), no tree built. One that was cut
  short fails that; an entry under a wrong name wouldn't. A 7z's header is read with the memory its writer says it needs
  (`fresh_7z::memory_to_read_back_kib`), not the reader's limit.
- ❗ **Its originals stay, "Move into the archive" or not**: nothing read them back. `run` keeps no `PackedOriginals`
  for it, so even a delete that names this compress keeps them all, and the frontend doesn't start one.
- The completion says how it went on (`asked_about_archive`), so nobody wonders later why Cmdr can't open it.

Pinned by `compress_too_big_tests.rs`, with small `ReadLimits`.

### Hidden entries count too

(`fresh_sidecar_room.rs`, `fresh_sidecars.rs`, #2309) A `__MACOSX/…/._name` entry is no item, but the reader adds its
name to the others', so on a Mac they can take a zip past the 256 MiB its plan fits. ❌ Never counted as if every file
had one: most have none, and the warning would come for archives Cmdr opens.

- **Up front, only where they could matter** (`push_over`): the names alone say whether a sidecar for every file would
  still fit, which is every ordinary selection, and then no file is looked at. Otherwise each file is asked for its
  xattrs until the answer is known.
- **Again while packing** (`SidecarNames`, per sidecar, before it's written), since a file can gain tags in between.
  Past the limit, a person gets the same question partway, once, and an agent's compress stops there rather than after
  hours. A run that starts over after a dropped share counts from nothing, and keeps the yes.
- An archive that went past the limit this way is one Cmdr can't open like any other: counted instead of listed (its
  sidecars with it), and its originals stay.

The readers are a setting (`SidecarReaders`), so tests run on any system.

## The driver, op by op

- **Driver shape.** `archive_edit_start(events, request, interval)` mirrors the volume-delete branch: a deferred async
  start owns the op end to end (a `WriteSettledGuard`, the `ArchiveMutator` run on the blocking pool, the terminal
  event, `on_settled`). The op takes the PARENT drive's lane (archive work shares the device's serialization lane) and
  marks the parent drive busy (eject guard). A `MutatorHooks` bridge wires the mutator's control seam to the live op:
  cancel from `OperationIntent`, pause from the `PauseGate` (a sync park on the blocking thread), throttled
  `write-progress` (two-axis: entries + bytes), and the downloads-watcher ignore registration for the temp AND final
  paths (before each syscall, via the mutator's `note_pending` hook). `Cancelled` emits `write-cancelled`, never
  `write-error`; other mutator faults map to typed `WriteOperationError`. **The entries an edit records as landed or
  removed are `MutationProgress::entries_changed`** (what it adds / deletes / renames), NOT `entries_total` (the
  retained-rewrite count) — deleting one file from a 3-entry zip reports 1, not 2.
- **In-zip delete, rename, and create** journal an `Edit` on the parent volume. Rename keeps the id the caller already
  credited. Empty plans, including same-name renames, skip the journal and rewrite. Ordinary deletes open before the
  preview wait. A delete after compression waits for `may_go` to confirm at least one original can go, then opens before
  applying the edit. Keeping every original completes without a row. A failure or cancellation before that decision
  opens and finalizes the attempt at termination. Pinned by `driver_tests.rs`.
- **Every `write-progress` is mirrored into the status cache.** `MutatorHooks::emit` is the one emit site (scan ticks,
  mutator ticks, the remote upload axis), and it pairs the event with `update_operation_status`, as the transfer
  driver's `emit_progress_and_status` does. The cache is all a query API reads (the MCP `cmdr://state` resource): an op
  that only emitted showed there as `scanning` with no bytes from start to finish, paused or not. ❌ Don't call
  `emit_progress_via_sink` directly from an archive route. Pinned by
  `every_emitted_phase_of_a_compress_reaches_the_status_cache`.
- **E2E pacing.** Under `set_test_throttle` / `CMDR_E2E_COPY_THROTTLE_MS`, `MutatorHooks::on_progress` sleeps once per
  finished entry for the copy throttle's value, in 10 ms slices that return the moment the op is cancelled. It sleeps
  only while an entry remains: the mutator checks cancel before every entry, so a click inside the sleep always stops
  the rewrite, while a sleep after the LAST entry would be dead time, since the commit follows with no check left.
  `archive-editing.spec.ts`'s cancel-paste test depends on it: unpaced, a local paste into a small zip lands before the
  progress dialog can offer an enabled Cancel. Production reads one atomic and never sleeps.
- **Routing seams.** The former archive rejections become routing: `create_directory_managed` / `create_file_managed` (a
  `.zip`-crossing parent), `rename_managed` (an in-archive path), `delete_files_start` (in-archive sources), and the
  `copy`/`move_between_volumes` COMMANDS (an archive-resolved destination). The instant-op forks get a sink from their
  engine host's factory (`engine.host().operation_sink()`), so no command signature changes; a `create`/`rename` return
  is the operation id, not a path (the FE reads it as an op handle).
- **Changeset per op.** mkdir → `{ mkdir }`; mkfile → `{ add }` (empty bytes); rename inside → `{ rename }`; delete
  inside → `{ delete }` (batched across a multi-select in one zip); copy/move INTO → one `{ add + mkdir }` for the whole
  transfer (`route_archive_copy_into` walks the LOCAL sources with `dir_read::walk`). A move INTO deletes the top-level
  sources after the commit, and only when nothing was skipped (the move invariant — never delete a source whose bytes
  didn't land). The removal takes a LEDGER, ❌ never the tree: before anything reads them, `materialize_sources` stamps
  each original through its volume (`transfer::volume::stamp_source`, local and remote alike), and after the commit
  `sweep_carried_source` removes only what's still in the ledger AND still matches its stamp. A file saved over or added
  in the source during the pull or the rewrite exists only there, so it stays, as does one whose volume doesn't answer
  for it right before it would go, and the completion event counts each on `appearedDuringMove` (the toast's "changed /
  appeared during the move" and "couldn't tell whether it changed" sentences). The mechanism and its gaps:
  `../transfer/volume/DETAILS.md` § "Cross-volume move source-delete removes a LEDGER". Pinned by
  `copy_into_drift_tests.rs` (local and remote source). A local source that is or holds a mount point is refused before
  the stamp (`mount_boundary::refuse_moving_a_volume_mount`), or the drive's files would land in the zip and then be
  deleted there: `../transfer/DETAILS.md` § "An Overwrite or a move never removes a mounted drive".
- **Fresh compress is its own managed driver** (`compress.rs` → `fresh_compress.rs`), not an archive mutation. It
  reserves source and destination lanes and registers `WriteOperationType::Compress` before any write. Journal and
  analytics retain `OpKind::ArchiveEdit`, `ArchiveSubkind::Compress`, and `archive_edit_completed`; `net_new` retains
  rollback eligibility and overwrite semantics. Existing-archive copy/move/create/delete continues through
  `ArchiveMutator` unchanged. A NEW archive's compress also journals every entry it plans to pack, right after the plan
  freezes (`journal_originals.rs`): undoing it deletes the archive only while each original is still in place, unchanged
  (`crates/cmdr-operation-log/DETAILS.md` § "A compress's originals must still be there"). The drive the caller named
  (`CompressSettings::source_volume_id`) is what the history files the originals under and what's marked busy, ❌ never
  the volume that reads them: items inside an archive or a snapshot are read by one nobody registered, so its drive went
  unnamed and could be ejected mid-read. Pinned by `compress_source_id_tests.rs`.

  Preflight freezes entry names, kinds, sizes, mtimes, and Unix modes; skips symlinks and special files; and rejects
  local canonical/inode aliases plus destinations inside a source (`fresh_plan::validate_aliases`; on one volume, in the
  spelling its rows carry, since a phone's folder has two: a missed one replaced a source with its own archive, and
  deleting the originals after could take that archive too). An existing archive the OS can't tell from a source FILE
  (no file ids) refuses as `CantTellIfSameFile`: the dialog's overwrite warning was the question, so this is an
  Overwrite that might replace its own source, refused like a copy's, ❌ never worded "inside the source"; a folder
  source is never the archive (`fresh_plan_identity_tests.rs`, every OS). The walk stats only the SELECTED items: every
  child's facts come from its parent's listing, the `scan_walk` shape, because a stat per child cost one network round
  trip per file on SMB and SFTP and a whole parent listing per file on MTP. A symlink is skipped wherever it sits,
  selected or nested, and never followed: a nested one reads off its listing entry's `is_symlink`, and a selected one
  off `Volume::entry_kind` (an `lstat`) before its stat, because SFTP's `get_metadata` follows the link and would pack
  its target. That kind check is the one extra round trip per SELECTED item. A folder that is a link back up its own
  path, which a share lists as a plain folder, is skipped too, asked through `cmdr_fs::volume::link_walk::descend_into`
  like the copy walk's: free where the row names its node (SMB, NFS), one `stat` per folder on a local volume. Special
  files (fifo, socket, device) off the file-type bits of `permissions`: local and ADB listings carry the full `st_mode`,
  SFTP carries the type bits alone (its permission bits stay unset, so copies keep carrying no SFTP mode), and SMB and
  MTP report none, which never reads as special. Opening a FIFO blocks, and on SFTP it blocks the one `sftp-server`
  every operation on the volume shares. The walk reports itself as the `Scanning` phase (files, directories, and bytes
  found so far, plus the directory being listed), throttled to the progress interval, with one final unthrottled tally
  before `Compressing` starts. On one remote volume it applies the same lexical containment rule; unrelated remote
  volume objects are not rejected merely because they expose no inode API. One matching remote spelling is replaced
  under its stored name, several matches are ambiguous and refused, and a new name uses the backend's preferred
  spelling.

  **The walk reads what the dialog already counted, and says so** (#2348). It reads again because the plan has to hold
  what's there now, with dates, modes, and identities the count doesn't keep. A folder of 600,000 files on a slow share
  takes minutes, so:
  - **The count moves inside a folder** (`fresh_listing.rs`). `list_folder` shows a listing's progress as it comes.
    What's shown never goes back (`FoundSoFar`), not even when a dropped share makes a listing start over.
  - **A cancel ends it there.** The listing gets the cancel too (a server's or phone's stops between round trips), and
    one that doesn't listen, like a local disk's, goes on as a task of its own and finishes for nobody. ❌ Never drop
    the read: a phone's session can't lose one halfway. A big folder is sorted off the shared threads for the same
    reason (`in_tree_order`).
  - **The dialog's count is the total** (`MutatorHooks::counted_before`, `WriteProgressEvent::counted_before`), so the
    UI reads "Checking the files: 120,000 of 600,000". Only a finished count, only while no more files turn up than it
    found, and only once the walk has gone on for a second, so an ordinary compress shows nothing new. Links and special
    files are in the dialog's count and not in the walk's, so it can end a little short.
  - Everything else the dialog found is freed as soon as that number is read (`files_the_dialog_counted`).

  When the compress will move its sources (`remember_originals`), the walk also takes each file's exact look, onto the
  same `PlannedEntry` the undo's journal reads, for the delete or trash that follows: `../delete/DETAILS.md` §
  "Originals a compress packed".

  Two selected sources with the same top-level name are a collision inside the fresh plan, not an unconditional
  preflight refusal. Skip retains the first, Rename numbers the later source, Overwrite replaces the first plan, and the
  conditional policies compare the two source metadata records. Stop uses the registered operation's conflict slot,
  announces the human wait, and applies the answer (including apply-to-all) before any destination write.

  **The plan is in tree order** (`fresh_plan.rs`), because the producer writes entries in plan order and the compress's
  progress tree lists them in tree order (`../transfer/DETAILS.md` § "Processing order"). `settle_tops` settles the
  selection first, in selection order (each item's name in the zip, duplicates resolved, links left out), then sorts it
  folders first, by the name the zip holds; the walk sorts every listed level the same way before pushing it. A renamed
  duplicate therefore sorts by its new name (`report (1).txt` before `report.txt`).

  **The walk speaks app paths** (`fresh_plan.rs`): each selected item crosses from the caller's `PathBuf` once, in
  `settle_tops`, and every child joins its folder by the scan walk's rule (`cmdr_fs::app_path::ListedFolder`), so a
  remote child never gains a host separator, and a selection spelled `/src//sub` lists its children canonically
  (`/src/sub/d`). A listed name that isn't one plain name (`..`, `a/b`, empty) fails the plan as a read error on the
  folder that listed it, ❌ never a join: `Path::join` re-listed the parent, or packed a different subtree under this
  folder's name (`fresh_plan_walk_tests.rs`). The walk's `std::path` helpers (the outage wait, error text, the progress
  readout, a local entry's file) take the entry's native text, crossed per entry.

  **The compress's tree rows come from the producer's ticks** (`fresh_rows.rs::CompressRows`): entries are written one
  at a time in plan order and every tick says how many are finished, so the entry in flight is always the
  `entries_done`th and its bytes are the source bytes read since the one before it ended. `produce` stays free of any
  tree vocabulary. Pinned by `fresh_rows_tests.rs::compress_rows_follow_the_producers_ticks_entry_by_entry`; the tree
  itself: `../transfer_tree/DETAILS.md` § "How drivers report".

  **One producer, two destination routes.** Local POSIX, SMB, SFTP, and ADB accept unknown-length writes, so the
  producer streams directly to a tracked same-directory stage with `CreateNew`. WebDAV and MTP receive the same producer
  into a private local spool, then a known-length staged upload (a WebDAV server may take an unknown length and may turn
  out not to, which here would mean compressing everything again). This sequencing makes same-device MTP
  source→destination finish the read/spool leg before any upload begins, avoiding its serialized-session reentrancy. No
  direct route materializes source trees or an archive-sized local file. Same-server SFTP and SMB compress reads and
  writes concurrently over the one volume's connection, which both multiplex (SFTP on one channel, SMB on one session);
  pinned live by `a_compress_of_server_files_onto_the_same_server_lands_a_valid_zip` in both Docker suites.

  **A dev build compresses about nine times slower than a release one, and that is the whole gap.** Deflate runs at
  opt-level 0 under `pnpm dev` (`[profile.dev]` optimizes no dependency, `zlib-rs` included): 319 MB of mixed data
  (random, text, binary) took 34.4 s through the bare `zip` writer in dev (9.3 MB/s of source) against 4.1 s in release
  (78.5 MB/s). In the dev app the same data took 36.7 s onto the local disk and 35.6 s onto a phone over ADB, so the
  destination isn't the limit there; `adb push` of the finished 154 MB ZIP ran at 35 MB/s. ❌ Don't read a dev-build
  compress rate as the product's. (Measured on an M3 MacBook Pro, `zip` 8.6.0 + `zlib-rs` 0.6.5, level 6, Pixel 9 Pro XL
  over USB, 2026-09-30.) In a release build the phone's link is the likelier limit on incompressible data.

  `fresh_zip.rs` drives `zip` 9 `ZipWriter::new_stream` on one OS worker. Local files are read directly; one remote
  feeder is live at a time. Remote input and generated output cross separate four-chunk Tokio channels (the worker parks
  in `blocking_recv` / `blocking_send`), split into 128 KiB payloads, so queued bytes are bounded independently of
  archive size. The ZIP writer necessarily retains O(entries) central-directory metadata. Each remote source sends
  explicit completion, and the output sends an explicit `End` only after the central directory is flushed: feeder loss,
  source error, and an output queue that closes without `End` are typed failures, never EOF, so a destination never
  closes a failed ZIP as a finished file.

  **A file that grew is packed as it was at the plan, without a word (#2330).** A live log never stops growing, so
  stopping for one made its folder impossible to compress. The entry takes the planned bytes and no more: local reads
  run through `take(size)`, and the remote feed stops there, so nothing waits for an end that may not come, and every
  count and check of the finished archive stays as strict as for a file that held still. ❌ No toast, no line, and no
  copy of the file first. Two things do ride on noticing it, so both formats look for one more byte (`fresh_growth.rs`):

  - **Another file in its place only looks grown.** An app that saves safely writes a new file and renames it over the
    old one, and the first bytes of that are no version of either. So the plan keeps which file each one is
    (`PlannedEntry::node`: off an NFS or SMB listing; on a local disk asked a folder at a time, since its rows don't
    say, `name_local_files`), and a grown one that's another file by now stops the compress. A server that names no
    nodes (SFTP, WebDAV, S3, a phone) can't tell, and a file rewritten in place never shows, so there the start of the
    new version goes in.
  - **The archive holds only the start of it**, so `FreshPlan::grown` names it to `PackedOriginals`, and "Move into the
    archive" keeps the original (`../delete/DETAILS.md` § "Originals a compress packed").

  **Any other change stops the compress.** One that shrank fails as `CountMismatch` at its end, one that was replaced as
  `SourceReplaced`. Either is the source's own doing: `pipeline_failure` turns it into `SourceChanged` on the file's own
  path, looked up in the plan because the producer knows an entry only by its name in the archive, and so does a source
  volume's typed `SourceChanged`. A file that couldn't be read is a `ReadError` on that same path, a worker that broke
  down an `IoError`, and only a failure to write is a `WriteError` on the archive. The half-written stage (or the local
  spool) goes on every one of them, and an archive it would have replaced stays. Pinned by
  `compress_source_changed_tests.rs`. Coordinator shutdown closes the output endpoint before joining on the engine
  runtime's blocking pool; `Drop` only signals cancellation (and only for an unfinished pipeline) and never blocks an
  async thread. Thread-spawn failure is typed too.

  **One cancellation source.** `FreshZipCancellation` is a child of the op's tier-1 `backend_cancel`, so a user's Cancel
  and every internal stop (the destination dropping its stream, a producer failure, coordinator shutdown) land on one
  token, and every participant watches it. The producer checks it per chunk and while paused. The feed task races each
  source read against it; on cancel it returns and drops every feeder, and that channel close is what wakes a producer
  parked in `blocking_recv` on a source that stopped answering. The output stream answers the next pull with
  `Cancelled`, and the destination's write callback returns `Break` at its next acknowledgement, which is the only way
  SFTP, SMB, and ADB hear a cancel mid-write (they then remove their own partial). Two waits are deliberately left to
  finish: opening a source stream (one protocol round trip, as in the copy engine) and a backend write already in
  flight. Tier 2 (`backend_abort`) isn't raced here. Pinned by the `cancel_reaches_*` tests in `fresh_compress_tests.rs`
  (a hung remote source and a destination holding a write in flight).

  The producer emits empty directories/files, clamps deflate level to 1–9, and carries Unix modes (an entry with a mode
  declares a Unix creator: the `zip` crate's default is the host's, DOS on Windows, whose attributes a reader takes for
  the read-only flag alone, so the mode read back as `0o775` on the Windows builder, 2026-11-18) and each source's mtime
  (a source with none is dated now) through `cmdr_archive::mutator::with_entry_mtime`: local DOS time plus the exact UTC
  second, the convention `crates/cmdr-archive/src/mutation/DETAILS.md` owns. It sets `large_file(true)` when zlib's
  conservative deflate bound for the planned size (`n + n/8 + n/64 + 5`) reaches `zip::ZIP64_BYTES_THR`: `zip` refuses a
  non-ZIP64 data descriptor once the COMPRESSED size passes 4 GiB, and incompressible input really grows by up to an
  eighth at level 1, so the input size alone failed near-4 GiB videos. Entries from about 3.76 GiB up pay a 20-byte
  ZIP64 extra. Stream local headers cannot be rewritten; only `finish` writes the central directory and returns the
  writer (verified against installed zip 8.6 and zlib-rs 0.6.5 source, 2026-09-29).

  **A password encrypts every file entry with WinZip AES-256 (AE-2).** `CompressSettings` carries the level and an
  optional `CompressEncryption`; its `ArchivePassword` is a shared `Arc<Zeroizing<String>>` with a redacting `Debug` and
  no `Serialize` (`crates/cmdr-operations/src/types/archive_password.rs`). It enters as its own `compress_files`
  argument, ❌ never a `VolumeCopyConfig` field (that config is `Debug`, cloned into retry recipes, and shared with copy
  and move), and travels `start_volume_compress` → `compress_start_leaving_out` → `fresh_compress::start` → the deferred
  closure → `run` → `ProducerRuns::settings`, so a run a dropped share cut off encrypts again with the same password; a
  pause only parks the producer thread, which keeps it in memory. It never reaches `FreshPlan`, the descriptor, the
  journal, or an event. The producer chains `with_aes_encryption` after `with_entry_mtime`, so sidecars inherit it; the
  `zip` crate writes directory entries unencrypted, as every zip writer does, and names, sizes, and dates stay readable
  in the central directory. ❌ Never `{:?}` the per-entry `FileOptions`: `zip`'s derived `Debug` prints the password.
  AES adds 28 bytes per entry (salt, verifier, HMAC), which `needs_zip64` counts. Each entry (and sidecar) gets its own
  random salt, so its own PBKDF2-HMAC-SHA1 key derivation (1,000 iterations, the AE-x spec): a cost per FILE that the
  source-byte progress doesn't show, felt only on trees of many tiny files. The spec forbids sharing a salt. Stream mode
  writes data descriptors, so entries are AE-2 with a zero CRC, which every AES reader accepts. Validation stays
  name-only: the central directory parses without the password. Round-trip, wrong-password, compressed-size, and re-run
  pins: `compress_encrypted_tests.rs` and `fresh_zip_tests.rs` (verified opening in p7zip 16.02 `7z t`, 2026-11-28).

  **A `.7z` name writes a 7z** (`creatable_format`, the reader's own suffix rule; every other format, tar and document
  containers included, keeps the typed read-only refusal; existing-archive EDITS stay zip-only). `fresh_7z.rs` writes it
  with `sevenz-rust2`'s `ArchiveWriter`, which needs `Write + Seek` (the start header names the header written last), so
  a 7z never streams: `run` forces the spool route for it, and the producer writes the spool FILE directly
  (`fresh_pipeline::produce_7z_into`, `written == produced`, the file's size), after which upload, stage validation, and
  publication are the zip's. A local destination therefore pays one spool copy. One SOLID block holds every entry in
  plan order (best ratio, one IV, and the remote feeds drained in the order the feed task sends them); folders and empty
  files ride it as stream-less entries whose readers yield nothing, and an all-empty tree pushes entries one by one.
  Content methods are `[AES, LZMA2]`: the writer applies the last to the data first, so it compresses, then encrypts,
  the chain `7z a -p` makes (`7z l -slt` reads `LZMA2:23 7zAES:19` on both). AES uses 7-Zip's 2^19 key-derivation
  rounds, not the crate's 2^8 default. "Encrypt filenames" sets `set_encrypt_header`, so the read-back
  (`fresh_validate::ReadBack`) passes the password to list it. Each entry's reader counts against the plan (a shrunk
  source is `CountMismatch`, a grown one ends at its planned size), reports progress after every read (where pause
  parks), checks cancel, and records its typed stop in a shared tally, ❌ never classified from the writer's wrapped io
  error. Unix modes ride p7zip's `0x8000` attribute extension and mtimes `NtTime`; no AppleDouble sidecars. ❌ Never
  `{:?}` an `AesEncoderOptions` or `Password`: their derived `Debug` prints the password. Pins: `fresh_7z_tests.rs`,
  `compress_7z_tests.rs` (verified with p7zip 16.02 `7z t`/`7z l`, plain, content-encrypted, and header-encrypted,
  2026-11-28).

  **Finder tags ride `__MACOSX` sidecars, only when worth keeping.** A LOCAL source file's xattrs are read off the fd
  the producer already holds, a local folder entry's off its folder (`FreshZipSource::Local` on a directory entry is
  that folder, read for nothing else), through `cmdr_archive::mutator::local_{file,folder}_sidecar`, the same pair the
  mutator uses (`crates/cmdr-archive/src/mutation/DETAILS.md` § "Entries' xattrs"). A source carrying only provenance,
  quarantine, a last-used date, or an all-zero FinderInfo writes none, so an ordinary zip stays clean. A remote source
  reports no xattrs. The reader hides `__MACOSX`, so the stage's read-back never sees a sidecar, and a SELECTED item
  named `__MACOSX` is skipped and counted by the planner (copy INTO a zip skips one landing at the root `__MACOSX` too):
  it could never be seen again. ❗ `ditto -x -k` (Finder's double-click) streams the LOCAL headers, so a folder entry
  flagged with a data descriptor it never gets loses ditto its place ("Couldn't read pkzip signature") while `unzip` and
  Cmdr, which read the central directory, pass. `zip` 8.6's stream mode did exactly that (#400); 9.0.1 sets no
  descriptor flag on a directory. Pinned for a folder, its files, and their tags by
  `fresh_zip_tests.rs::a_tagged_local_file_and_folder_compress_with_sidecars_ditto_reads` (macOS). A compress that
  leaves a Mac's junk files out writes no sidecar at all (`FreshPlan.sidecars`): `../transfer/DETAILS.md` § "OS junk
  files a transfer leaves out". For a compress that moves its sources, the producer notes what each sidecar holds
  (`HeldXattrs`), so the delete keeps an original whose tags didn't go in whole.

  **What stays out is named** (`left_out.rs`): links, special files, textless names, a duplicate the person skipped, a
  protected item. The plan keeps the count, the first three names, and what kind they are; the completion carries them
  as `left_out`, and the picked ones among them as `top_level_skipped`, a link counting as what a pane shows it as.

  **Validation precedes publication.** After producer close and destination close/sync, producer bytes, writer bytes,
  and staged stat size must agree. `ArchiveVolume` then parses the staged ZIP, which must read back as exactly the
  planned tree (`ExpectedIndex`): each planned name run through the reader's own `sanitize_entry_name`, plus the
  ancestor directories the reader synthesizes, with nothing quarantined. A raw count comparison misfired because the
  reader treats `\` as a separator, so a macOS file named `a\b.txt` reads back as `a/` + `b.txt`. A name the reader
  would quarantine (a macOS `..\notes.txt` reads as `../notes.txt`, past 256 components, past 64 KiB, or nothing at all)
  is refused from the PLAN instead, by `fresh_validate::check_entry_names` before the producer spawns, as a typed
  `ArchiveEntryNameRefused` naming the entry: otherwise the whole compress and upload ran only for the stage check to
  reject it without saying which file. The same pass refuses two entries that read back as ONE path, a file `a\b.txt`
  beside a real `a/b.txt` or a file `a` beside `a\b.txt` (which needs `a` as a folder), as `ArchiveEntryNamesCollide`:
  the stage's set comparison can't see it, because one entry shadows the other and both read back as one node. Two
  folders at one path merge and pass.

  **An archive Cmdr couldn't open is found out from the plan too** (`fresh_validate::check_readable_size`, #2238): over
  2,000,000 items or 256 MiB of paths, packing it took hours before the stage check failed. What happens then: § "An
  archive Cmdr couldn't open". ❗ It must never be stricter than the reader, so nothing here counts on its own: the
  names go through the reader's own pass (`ArchiveIndex::check_names`: implied folders, the root, and a zip folder's
  trailing slash count, `__MACOSX` entries don't), under the reader's own constants (`ReadLimits`, which a test
  shrinks). A selection past both limits hears about the items, the number a person can act on. A 7z has a third limit,
  on what its header takes to parse (1 GiB, as `sevenz-rust2` charges it), and the other two don't cover it: a path
  counts about four times over there, so 2,000,000 files with 134-byte paths need some 1.1 GB. `fresh_7z::header_bytes`
  adds up what the reader charges for the header this writer writes, a few hundred bytes short and never over, pinned
  against the real parser by `the_header_estimate_is_what_the_reader_charges_and_never_more`. What the plan can't know
  is the `__MACOSX` names a Mac's xattrs add to a zip: § "Hidden entries count too". The stage check stays as the
  backstop. SFTP validates through positioned reads; ADB uses bounded, safely quoted device-side Toybox `dd` windows, so
  neither downloads the staged archive. Cancellation or any mismatch abandons only the owned stage. Local POSIX and SMB
  publish with their declared atomic replace rename (SMB's is one `ReplaceIfExists` SET_INFO). Backends without one use
  the existing tracked `DisplacedDestination`: set the original aside, land without force, restore on refusal, and
  surface `OriginalsKeptAside` if the shared rescue had to keep it under a stable ` (recovered)` name. Stage and aside
  recovery records carry the real destination volume ID and remain live until landing, deletion, or rescue settles. No
  sole good copy remains in reapable temp space. After publication, the driver notifies the final archive path (never
  the hidden stage) and journals that same target.

  **A dropped share is waited for** (the copy's wait, `../transfer/volume_outage.rs`, one outage cap per compress). The
  producer can't resume mid-stream, so the plan is replayable: its entries keep a remote source as a path
  (`fresh_plan.rs::PlannedSource`), and every run bridges its own feeds (`FreshPlan::bridged`) under its own
  cancellation source, which a pipeline that stopped has requested for itself. The direct route waits on the source and
  the destination, then abandons the stage and makes the archive again into a fresh one; the spool route makes the spool
  again after a source drop, and uploads the same spool again after a destination drop, ❌ without making the archive
  again. A validation read the share dropped is checked again the same way (`validate_stage` hands back the volume's own
  error). ❗ Every publish mode classifies before acting (the loop: `fresh_publish.rs`): a publish rename the transport
  cut off may have been performed, so it's settled once the share is back (`CutOffLanding` for a new archive,
  `CutOffPublish` in `../transfer/staged_write_publish.rs` for both replace modes): a whole temp publishes without
  making the archive again, a temp gone with the archive at the size written is published, and anything else puts the
  original back and runs again. Deleting the temp on any rename error had reported a failure for an archive the server
  had published. A wait that ends without the share says "Lost the connection to {server}" (`ServerConnectionLost`),
  unless an original set aside couldn't go back (`OriginalsKeptAside` outranks). The displaced publish's own rename
  aside waits and settles too (`../transfer/volume/displaced_destination.rs::displace_destination`). Pinned by
  `fresh_compress_outage_tests.rs`. The planning walk waits too: each of its reads (a selected item's type and stat,
  every folder's listing) goes through `outage_wait.rs::read_through_outages`, which runs that one read again once the
  share is back, so the walk carries on at the folder it was listing, and an entry joins the plan only after its
  parent's listing answered, so none is planned twice. No transfer probe speaks for a compress yet, so the wait is
  announced on its own progress (the `Scanning` tick reads `Reconnecting`). Pinned by `fresh_plan_outage_tests.rs`.

  Progress has two unrelated byte axes. `Compressing` counts uncompressed source bytes/entries. The last source tick
  becomes indeterminate `FinishingCompression` before ZIP close, count reconciliation, validation, and local
  publication. Fallback upload starts a fresh `Transferring` axis over completed-ZIP bytes, switches to indeterminate
  `FinishingTransfer` instead of emitting 100%, and stays there through backend close, remote validation, and
  publication. Direct remote generation moves from `Compressing` to indeterminate `FinishingCompression` for the same
  close, validation, and publication work without inventing a transfer axis. The spool route is two steps a person can
  see (zip here, then upload), so `MutatorHooks::number_steps_as_zip_then_upload` stamps its compress phases
  `step: 1 of 2` and its transfer phases `2 of 2` on `WriteProgressEvent::step`; the frontend only words it ("Step 1 of
  2: Compressing"). A direct stream is one step and carries no `step`. Pause parks source production or spool reads at
  chunk boundaries. Cancel reaches every participant through the one cancellation source above, removes the owned stage,
  and never publishes. Pinned by `fresh_zip` tests plus local/remote compress tests for backpressure, late source
  failure, publication refusal/recovery, aliases, old-target preservation, remote sources, and same-device MTP fallback.

- **The writability guard precedes registration and every write.** `compress_start` first asks `creatable_format`, by
  the BUILT-IN suffix table whatever the person edited, so document containers (Compress makes archives, not documents;
  editing an existing one is fine) and read-only archive formats are refused with their bytes unchanged.
- **Compression level has two owners with one setting.** Fresh creation carries `VolumeCopyConfig::compression_level` on
  `CompressSettings` to each entry's options; existing-archive additions carry it on the `Changeset`. `None` means level
  six, values clamp to 1–9, and internal diagnostic ZIPs keep their own fixed level.
- **Source-side pull for a REMOTE source (SMB / MTP → zip).** A copy/move INTO a zip whose SOURCE volume has no
  `local_path()` can't be walked with `std::fs`, so `archive_copy_into_start` runs a pull stage FIRST, inside the op: it
  streams each source subtree into a `ScratchDir` via the copy engine's `pull_path_to_local` seam (which reuses
  `copy_single_path` — nested-tree recursion, chunked streaming, cancel, pause), then the ordinary changeset walk +
  apply runs against the pulled bytes. This is ORTHOGONAL to the archive PARENT's local-vs-remote handling
  (`run_managed_edit`), so all four source×parent combinations work. The pull is SILENT (no progress events); the
  planning walk's tally comes next, then the rewrite stage drives the progress bar, matching the remote-PARENT flow. The
  metadata size is never trusted — the pull streams the real bytes, so a source whose listed size lies still lands
  correct content. A cancel or fault during the pull returns before `run_managed_edit` opens the archive, so the zip
  stays byte-for-byte intact; the `ScratchDir` (shared with the remote-edit flow, `../scratch_dir.rs`) is cleaned on
  every exit. Pinned by the remote-source `copy_into_tests`.
- **A remote name the pull can't land as itself is refused per item, counted, and kept** (Decision/Why, David
  2026-12-07: keep refusing, for now). On Windows the pull's native scratch read a POSIX server's `x\a.txt` as folder
  `x`, file `a.txt`: under Overwrite it replaced the zip's own `a.txt`, and `x\a.txt` plus `y\a.txt` pulled onto one
  scratch file before the move deleted both originals. A remote name that isn't UTF-8 was skipped by the pull yet
  deleted by the move, on every host. Both are refused per item now, and the originals stay; macOS and Linux still land
  `x\a.txt` as its own entry. Pinned by
  `copy_into_tests.rs::moving_a_backslash_name_into_a_zip_is_refused_and_keeps_both_files`.
- **Duplicate pre-check for create / rename** (`archive_inner_exists`). `route_archive_create` and
  `route_archive_rename` reject a name that already exists inside the zip UP FRONT with the same friendly "already
  exists" message the real-FS mkdir/rename paths use, so the FE shows the standard copy — the mutator otherwise only
  rejects a duplicate at write time (`zip`'s `Duplicate filename`), after building a temp. It dispatches on the parent
  like `run_managed_edit`: a LOCAL (or unregistered) parent parses the central directory straight off the real file
  (off-executor), a REMOTE parent reads it through the parent volume (a ranged tail read via `resolve`, not a full
  pull). A parse failure resolves to "not a duplicate" so the managed op still surfaces the real fault. Copy/move-INTO
  conflicts are handled by the policy layer below, not this pre-check.
- **Unrepresentable source entries are skipped, never lost (data safety).** A zip changeset can only carry real files
  and directories. When `route_archive_copy_into` walks the sources, any entry that's a symlink or special file
  (fifo/socket/device — including a broken symlink, since `symlink_metadata` classifies it as neither file nor dir) is
  counted as skipped rather than added. On a MOVE, any skip suppresses the source deletion (all-or-nothing — the whole
  transfer degrades to a copy, so a symlink is never removed from the source while absent from the archive). A remote
  source's pull counts what it couldn't bring the same way (`MaterializedSources::left_out`: a link whose target is
  gone, a link or special file with no bytes), ❌ never packs the scratch copy as if it were whole. Each is recorded
  with its reason (`CopyIntoPlan::left_out`; the pull's are the copy engine's own, handed on by `pull_path_to_local`,
  whose silent ledger records nothing in `endings` itself, ❌ or they'd count twice): a link `LinkNotHeld`, a special
  file `NoContent`, a refused name `NameRefused`, what the walk couldn't read `UnverifiablePrecondition`.
- **An entry name is the source name's own Unicode text, or the item is refused and counted** (#1832; never lossy past
  the OS boundary, `crates/cmdr-fs/DETAILS.md` § "App paths"). Copy-in, compress (zip and 7z), and the inner paths
  create, rename, delete, and move out target all go through `routing::entry_name_text` (a native `OsStr`) or
  `routing::app_entry_name_text` (an app spelling, escapes of either alphabet decoded, so a literal U+10FEE9 goes in as
  itself, ❌ never the escape code points `wire()` holds). A name with no text (a Linux `caf\xE9.txt`, a Windows
  unpaired surrogate) is a counted skip for an item of a batch (a folder with its subtree, so a move keeps its source)
  and a typed `SourceNotFound` / `DestinationNotFound` / `MutationError::NotFound` for a path an edit targets. ❌ Never
  a dropped item reported as done (a top-level one was `continue`d uncounted, so a move deleted it) and never the lossy
  `caf\u{FFFD}.txt`, which can land on a real entry of that name. Decision/Why not its raw bytes: neither writer takes
  them (`zip`'s `start_file` and `sevenz-rust2`'s entry name are `str`), and rc-zip reads every zip name without the
  UTF-8 flag in ONE code page it guesses for the whole archive (CP437 or Shift_JIS), so `caf\xE9.txt` would list as
  `cafΘ.txt`, extract under that name, and could tip the guess for the archive's other legacy names (verified by reading
  `vendor/rc-zip` `fsm/archive.rs` and `zip` 9.9.0 `write.rs`, 2026-12-09). Pinned by `entry_names_tests.rs` (the
  non-UTF-8 cells are Linux-only; the round trip runs on every Unix) and
  `routing_tests.rs::an_inner_path_with_no_text_names_no_entry`.
- **Both managed routes end through `engine.rs::emit_archive_terminal`**, which owns the one three-arm match from
  outcome to `write-complete` / `write-cancelled` / `write-error`, with what the edit left behind (`EditLeftovers`: a
  move's newcomers on `write-complete`, the landings a Cancel kept on `write-cancelled`, named on the parent's drive).
  The journal reads the same outcome through `edit_error.rs::terminal_status`. An archive edit reports
  `top_level_skipped: None`: it leaves out unrepresentable entries and in-zip clashes, not items a user picked in a
  pane, so the FE words the summary from `files_skipped` alone.
- **A move into a zip keeps an original the zip doesn't hold all of** (#2311): tags, a comment, an icon, a resource
  fork, a hidden or locked flag, an alternate data stream. The rule is "Move into the archive"'s, single-sourced in
  `../packed_originals.rs::archive_holds` (what counts and what doesn't: `../delete/DETAILS.md` § "Originals a compress
  packed"), and `../held_by_archive.rs` brings it to `delete_originals`:
  - **What the zip got** comes from the edit: the mutator hands over each sidecar as it writes it
    (`MutationHooks::on_sidecar`), and the print of what it reads BACK is kept by where the edit read the item. Nothing
    is kept for a document, which gets no sidecars, nor for a folder the zip already had, since nothing is written for
    it. So those two, and a fork past the sidecar's 16 MiB, need no case of their own.
  - **What the original wears** is asked right before it goes, so tags put on while the move ran count. A local item by
    its `lstat`, xattrs, and streams; a server's by its values (`../packed_attributes.rs::are_held`), 256 files an ask,
    good for 5 seconds. ❌ Not `are_plain` there, which keeps every tagged file: the pulled copy did bring the tags
    along. A server that can't say keeps its file.
  - **A folder is asked about itself last**, once everything in it went, so it stays alone.
  - Counted in `notHeldCount`. A move between drives passes no `HeldByArchive`, so its sweep is what it always was.
  - Pinned by `copy_into_attributes_tests.rs`; on Linux nothing writes a sidecar, so any `user.*` attribute stays.
- **A move whose sources couldn't be removed says so, both directions, as a plain cross-volume move does**
  (`WriteOperationError::SourceNotRemoved`, `transfer/volume/DETAILS.md` § "A refused source delete is
  `SourceNotRemoved`"). Into a zip: once the edit commits, `copy_into.rs::delete_originals` sweeps each carried source
  (`sweep_carried_source`, which waits out a dropped share), and the first refusal stops the sweep with
  `SourceNotRemoved` naming the leaf that refused and, as `landed_at`, the archive; the sources after it stay. Out of a
  zip: a rewrite that fails after a clean extract names the first entry it would have dropped and the destination
  folder, the rewrite's refusal as `cause`; when the extract failed too, its failure stays the one reported. **Why**
  (#1695): the into-zip sweep only logged a refusal, so the move ended in `write-complete` with `files_skipped: 0` and
  the originals still there, and a bare rewrite refusal reads as "nothing moved", which sends a retry into the copies
  that landed. Pinned by
  `copy_into_remote_tests.rs::move_into_whose_source_refuses_the_delete_reports_the_source_not_removed`,
  `move_out_tests.rs::move_out_whose_rewrite_is_refused_reports_the_sources_not_removed`, and the harness input in
  `fuzzing/judge_tests.rs::a_move_into_a_zip_whose_source_stays_says_so`.
- **A Cancel once the zip is written stops the removal of the originals** (#2277; "Cancel is not Rollback": nothing more
  goes, nothing comes back, and the zip keeps everything). `delete_originals` ends as `OriginalsAfter::StillInPlace`,
  which becomes ONE `write-cancelled` with `originals_still_in_place` and a `Canceled` history row. Its files are
  counted by the ledger the move stamped, and its `count` is of top-level items, one emptied halfway, or kept for a
  changed file or for something the zip doesn't hold, included. The sweep asks before every request that removes a file,
  inside a folder too, and once more after asking a server what the files wear (`../transfer/volume/DETAILS.md` § "A
  Cancel stops the sweep at its next request that removes a file"), and a Pause holds it there. The removal is a stage
  of its own on the bar (`../transfer/DETAILS.md` § "The source sweep reports itself"). A cancel that lands after the
  last original went leaves the move done. The history offers no undo, as for every zip edit (`ZipEditUnsupported`). ❗
  So no text about an archive edit may say that Cancel always leaves the archive as it was. Pinned by
  `move_into_stop_tests.rs`.
- **Move OUT of a zip is a compound op** (`route_archive_move_out`), NOT a per-file `Volume::delete` (the
  `ArchiveVolume` is read-only). It takes its caller's `Initiator` and journals one `archive_edit` row (subkind `Edit`,
  `not_rollbackable`) under it, finalized at the op's terminal with the extract's file and byte totals. One that stopped
  or failed counts only what left the zip (`Endings::only_went`), with what the rewrite says it dropped, folder entries
  included, after a failure that still took out the sources before it. The row is the credit for who started the move
  (`../../../cmdr-operation-log/DETAILS.md` § Archive move-OUT). One managed Move op runs two phases on ONE lifecycle:
  (1) extract the selected entries to the destination through the ordinary cross-volume copy engine
  (`copy_volumes_with_progress`, wrapped in a `SuppressTerminalsSink` that withholds the copy's terminal event so the
  compound op emits the single Move terminal, reads `files_skipped`, and collects the fully-extracted sources via
  `note_source_landed_clean`); (2) a batch `{ delete }` archive rewrite via the mutator. **MOVE INVARIANT**: an entry is
  deleted ONLY after its destination copy is durably committed (the copy engine syncs each file, and the destination's
  `Volume::flush_writes` barrier confirms them before the delete; a refusal deletes nothing, and a clean extract then
  completes with `durability_unconfirmed`) AND won't be rolled back, so a crash or cancel never loses both copies.
  **Partial-move policy: per-source convergence.** The batch drops exactly the top-level sources that extracted with
  nothing left out (`CreatedPaths::left_anything_out`, ❌ never a zero file count: an empty folder left out for its name
  holds no file): a source with a skipped child stays in the archive (deleting its subtree would drop the un-landed
  child — the partial-merge-skip hazard); a HARD error deletes the durable PREFIX so a retry moves only the remainder;
  CANCEL and ROLLBACK delete nothing (cancel matches the plain cross-volume move, whose source-delete never runs on
  cancel; rollback removes the dest copies, so nothing durable remains). The delete stays ONE atomic O(archive) rewrite
  over the converged subset, never n per-entry rewrites. It sets `Changeset::deletes_spare_hidden`, so a dir source
  takes only the entries the reader's tree SHOWED under it, which are exactly what extracted: a raw entry the tree hides
  (a `..` component, a file under a file, a file at a folder's path) never landed, so a raw-name prefix match would have
  deleted its only copy (#525, pinned by `move_out_of_a_folder_keeps_the_entries_the_reader_hid_under_it`). An F8 of a
  FOLDER takes an older version of a file too, and leaves the files the pane counts as not listed (mutation DETAILS §
  "no edit ever deletes"). A FILE, F8'd or moved, takes its entry alone, so what's stored hidden under it stays and
  shows as a folder of that name (mutation DETAILS § "a delete or Overwrite of a FILE takes that entry alone"). **The
  deep-skip count is load-bearing**: a merge child resolved to Skip is invisible to the driver's top-level accounting,
  so the copy engine folds each source's deep skips into its verdict (`CreatedPaths::left_anything_out`); without that
  fold a directory source with a deep skip would report zero skips and the delete would drop its whole subtree (data
  loss). Progress is two honest phases (extract bytes, then rewrite bytes). Pinned by the `move_out_*` tests (incl. the
  deep-skipped-child, partial-converge, durable-prefix-on-error, and rollback pins).
- **Onto its own archive** (`own_archive.rs`). A copy or move out of a zip whose destination is the archive's own drive
  (`lane_key`, the parent's) is refused whole at the routed start, before anything is read or written
  (`WriteOperationError::LandsOnItsOwnArchive`), when a top-level source would land on an archive its read goes through:
  the archive file itself, or, for a folder merged over a folder holding the archive, an entry of its own at the
  archive's place (a listing that can't say `NotFound` counts as one). Both ends are compared where they really are
  (`Volume::resolved_path`) as well as by their text, and every name folded: a destination reached through a link, or
  typed in another case, is the archive's own folder too, and an Overwrite there replaced the archive under the extract.
  Two folders that differ only in case on a drive that keeps them apart are refused with them, the cheap side of being
  wrong. An archive is known by its name, by being the one the volume reads, or by being a file on the drive: a
  `setup.exe` that unpacks itself has no archive's name. Both questions cross alphabets (`crates/cmdr-fs/DETAILS.md` §
  "App paths"): a zip's reader and the share it sits on may spell one name two ways. Every policy gets it. **Why**: the
  extract reads the archive until its last entry lands, and the move rewrites it after. Under Overwrite the archive was
  replaced by its own entry, losing every entry left in it (a copy too); under Skip the clash kept the archive and the
  move then rewrote it, so a Skip didn't mean "untouched". A per-item redirect (the self-collision's ` (N)`,
  `../transfer/DETAILS.md` § "Self-collision") would need the conflict scan and the oracle to learn a new landing rule
  for a corner nobody reaches on purpose, so it refuses like a folder copied into itself. Found by the generated write
  sequences (#881, slow-checks run 47951762315: a copy of the zip moved into it, then that entry moved back out next to
  it). Pinned by `own_archive_tests.rs`, `../extract/hostile_tests.rs`, and
  `fuzzing/judge_tests.rs::an_archive_entry_headed_onto_its_own_archive_is_refused_before_anything_moves` (Skip, Rename,
  and Overwrite, as a move and a copy).
- **Conflicts.** An add whose inner path already exists is resolved against the archive index. BOTH the pre-resolved
  policies and Stop PLAN inside the managed op (`archive_copy_into_start`), against the working copy `run_managed_edit`
  hands the closure — the real archive for a LOCAL parent, the pulled-local copy for a REMOTE one. Planning up front
  against the archive path would break a REMOTE edit (`LocalFileSource::open` on a direct-SMB / MTP path fails, or opens
  the OS mount the design routes around); planning inside the op is what keeps a remote plan on the pulled bytes. A
  pre-resolved policy resolves each collision non-interactively (`build_copy_into_changeset`): Skip drops the add;
  Overwrite replaces the existing entry then adds: a FOLDER goes whole (`deletes`), a FILE goes alone
  (`replaced_files`), keeping any entry hidden beneath it, which a folder replacing it then shows and plans against
  (`copy_into_plan.rs::Views`, mutation DETAILS § "an Overwrite of a FILE takes that entry alone"); Rename picks a
  unique ` (n)` name; OverwriteSmaller/Older compare size/mtime (strict). **Crossing types takes a person's consent**:
  an incoming FILE landing on an archive DIRECTORY of that name reduces to Skip under the pre-resolved policy and under
  a same-kind latched "* all", so neither can delete the directory and everything under it. What does replace is a plain
  Overwrite answered on the prompt for that shape, and the "* all" it latched into the file-over-folder bucket — the
  person saw both kinds named. `conflicts.rs::resolve_effective` routes every arm through the shared
  `../conflict.rs::resolution_for_clash`, which the local-FS and cross-volume engines answer with too; the conditional
  variants stay refused whoever asked, having no honest question to ask here anyway (a directory node carries no size
  and no mtime). The mirror direction is the same clash: a source FOLDER meeting a same-named FILE goes through
  `resolve_effective` too (the zip can't hold both: every reader drops an entry whose parent is a file), so only an
  answered Overwrite replaces the file, Rename moves the folder, and everything else skips it
  (`copy_into_clash_tests.rs`). Pinned by
  `copy_into_tests.rs::a_blanket_overwrite_never_replaces_an_archive_directory_with_a_file`. **An earlier item of the
  same batch is a destination too** (`copy_into_plan.rs::Planned`): every planned add and mkdir records its kind and
  local source, so a file and a folder of one name in one batch meet as the folder-vs-file clash they are (the prompt
  names both kinds and shows the earlier item's facts), ❌ never a file-vs-file prompt or the mutator's `EntryUnderFile`
  backstop, and two files of one name meet as a file clash, ❌ never two adds at one name. An Overwrite there supersedes
  the earlier item (a folder with everything planned under it); it never reaches the zip, so it counts as skipped and a
  move keeps every source (#591). **The Stop policy prompts interactively** (`build_copy_into_changeset_interactive`):
  the op is registered so `resolve_write_conflict(op_id)` can reach the oneshot, and each FILE collision emits a
  `write-conflict` and blocks on the answer, reusing the pure `ApplyToAll` latch
  - the oneshot plumbing (store the sender BEFORE the emit). Dir-vs-dir collisions merge silently — only files prompt
    (the app-wide rule). A cancel during a pending prompt drops the sender → the planner bails → the archive is
    untouched. Every Skip (a conflict resolved to Skip, a conditional policy that declines to overwrite, or an
    unrepresentable entry) joins the plan's `left_out`, which gates the move-source deletion and is counted in the
    completion. Pinned by the `interactive_*` tests. **The planning walk reports every item before it plans it**
    (`CopyInto::on_walked`, the `Scanning` phase through `MutatorHooks::emit_scan_progress`), so the announcement on
    both edges of the wait has a tick to re-send, and the queue row says it needs an answer (`../../DETAILS.md` §
    "Parking on a person"). It names no folder: a remote source is walked in its scratch copy. **It stops and parks at
    every item too** (`CopyInto::stop_or_park`, under every policy), and asks once more after the last, so a cancel or a
    pause never waits for a big folder to be walked to its end. Pinned by `copy_into_stop_tests.rs`.
- **Duplicating INSIDE a zip is deliberately out of scope.** The rule that turns a same-folder copy into a duplicate
  (`../transfer/DETAILS.md` § "Self-collision (duplicating in place)") governs the two transfer engines; this is a
  third, independent pipeline with its own conflict layer and no same-location guard to remove, so a source pasted into
  its own folder inside a zip behaves tolerably by accident: `Rename` numbers it, `Stop` asks a question about a file
  that is its own clash. Making that question go away here is its own effort. Related: `conflicts.rs::find_unique_inner`
  is a THIRD ` (N)` numbering implementation, kept separate on purpose (it numbers slash-joined inner-path strings
  against an `ArchiveIndex` plus a planned set, and doesn't continue a trailing sequence); its own doc comment says what
  to reach for if archive numbering ever has to match the filesystem's.
- **Mutation-test coverage (`cargo mutants` on `archive_edit/`).** Every conflict-resolution and routing/data-path
  mutant is killed (Rename numbering incl. dotfiles, OverwriteSmaller/Older strict `<` incl. the equal-size/mtime
  boundary, move-source deletion gating, per-source move-out convergence (deep-skip count, durable-prefix delete),
  dir-merge mkdir guard, settle payloads). The only deliberately-unkilled survivors are in `MutatorHooks` —
  progress-emit THROTTLING, pause parking, and the cancel-during-rewrite bridge. These are UX/timing, data-safe by
  construction (the mutator's own cancel-abandons-temp and progress semantics are pinned in
  `crates/cmdr-archive/src/mutation/mutator_test.rs`), and killing them would need flaky timing-based tests — not worth
  it per the mutation-score guidance.

A single Copy can supply an explicit top-level destination leaf to the copy-into changeset. The shared contract and
validation live in `../transfer/DETAILS.md` § "Named destinations"; the change applies before archive conflict
resolution.
