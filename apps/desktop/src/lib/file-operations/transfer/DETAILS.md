# Transfer details

Pull-tier docs for `lib/file-operations/transfer/`: architecture, flows, and decision rationale. Must-know invariants
and gotchas live in `CLAUDE.md`.

## The stalled-transfer notice

`transfer-stall.ts` holds two presentation decisions: how long to wait before calling a transfer stalled
(`STALL_NOTICE_SECONDS`, 10 s), and what the time line says instead of an ETA while bytes are genuinely on their way
(`waitLineFor`). Everything else comes from the backend's `TransferActivity`, derived from the live in-flight probe (see
`crates/cmdr-operations/src/transfer/DETAILS.md` § "The stall signal").

**The wait line, before the first byte, while a response arrives, while a volume comes back, and while an undo meets a
file in use.** Four backend readings drive it, and the readout's time line shows at most one, below a stall and above an
ETA:

- `sourceInboundBytesPerSecond` set: "Receiving from the source at 19 kB/s". The backend sends it only while the byte
  counter stands still, so it's the rate of a response that hasn't finished arriving (one SMB compound read, or one 8 MB
  chunk on a slow link). It also HOLDS BACK the stall notice: data still flowing is slow, not stopped, and a warning
  card over a live rate would contradict itself. ❌ Never add it to a bar: it's connection-wide and unverified.
- `openingSource` set and under 10 s still: "Waiting for the source to start sending (4s)". Before the first byte there
  is no countdown to protect, so there's nothing to wait out; the backend heartbeats from the first still second for
  exactly this. Past 10 s with nothing arriving, the stall notice takes over and names the source.

- `waitingOn: 'reconnecting'`: "Waiting for Testnas to come back…", named by `reconnectingVolume`. A share dropped off
  the network and the backend is reconnecting it for a bounded time (`crates/cmdr-operations/src/transfer/DETAILS.md` §
  "Waiting out a volume that went away"). It outranks the other two (nothing arrives from a volume that's gone), shows
  from the first second, holds back the stall notice (the wait is named), and wears the stalled tone, since it's the
  news on the row. It's also the one line `ScanPhaseBody` renders: a Retry while the NAS is still down waits before its
  first step, while it's still counting.

  With `reopenByHand`, the share isn't mounted any more and Cmdr doesn't open it by itself, so the line reads "Waiting
  for Testnas to come back. If the server is on, open the share again." (`waitingForVolumeKey`, the one place that picks
  the words). Two sentences don't fit the time column, so the readout gives them its whole width and lets them wrap.

- `waitingOn: 'inUse'`: "Waiting for photo-005.bin, which is in use…", or how many items once there was more than one
  (`itemsInUse`). An undo gives such a file a moment, seconds at most, and the bar stands still meanwhile. The backend
  waits out the first half second before it says so. The line takes the readout's whole width (the "files left" side
  included) and shortens a long name in the middle, so it never pushes the bars together. It stays up between two busy
  files: `../operation-session/DETAILS.md` § "Read surface", `activityDisplay`.

All stay silent for `paused` and `conflict`. ERR-CNK7M is the case: a 377 kB file sat 20 s on a silent 0% bar. Pinned by
`transfer-stall.test.ts` (`waitLineFor`), `TransferProgressReadout.svelte.test.ts`, and
`TransferProgressDialog.stall.test.ts`.

**Why the threshold differs from the log's.** The log watchdog waits 20 s because a log line wants to stay rare across a
long transfer. Ten seconds of a frozen bar is already long enough that a person wonders whether the app has died, and a
countdown is a lie the moment it stops being true. Both read the same `stillForSeconds`, so the two can't contradict
each other.

**What stays silent.** `paused` and `conflict` (a clash is open and unanswered) are the transfer behaving correctly, and
a surface is always saying so: the progress dialog in its title, and for an operation no dialog owns, the main window's
prompt (`../DETAILS.md` § "Conflict prompts for operations with no dialog"). That's what makes the silence honest, so a
clash that could go unprompted would turn `conflict` into a wedge with nothing on screen to explain it. An operation
with no activity at all (local copy, delete, trash, which keep no in-flight table) also stays silent rather than
guessing.

**Where it sits, and what it's made of.** A warning-toned `SectionCard` at the FOOT of the dialog body, below the
current-file line and directly above the button row, at full content width with no inset of its own. It's the reason a
person reaches for Cancel, so it belongs beside the button they'd reach for rather than wedged into the readout, and it
gets the card's `--spacing-lg` padding so a warning doesn't read as a cramped aside. The tone comes from the house
primitive (`#lib/ui/SectionCard.svelte`), the same one `TransferDialog`'s conflict block uses, so the two warning
surfaces in the transfer flow can't drift apart and both themes are handled in one place. Per the tone contract the fill
and border carry the warning and the text keeps its normal color; the hourglass icon is the one colored mark, in
`--color-warning-text` (the brand `--color-warning` only clocks ~3.3:1 on the tint). The notice renders outside the
branch that owns the progress bars, so `TransferProgressDialog`'s `showStall` re-states the two phases that branch
excludes: a scan writes nothing to be stalled about, and a view with no phase yet knows too little to accuse anything.
The notice ends on "The log has the details." plus a "Taking long? Send a report" link (`stallIncidentFor`: the
operation, the backend's stillness, the side it waits on), so the log it points at can reach the team in one click. The
transfer error dialog's footer offers "Send error report…" the same way, without a letter key: reporting is a side trip,
not an answer to the stop.

Pinned by `TransferProgressDialog.stall.test.ts` (placement, tone, silence while moving, and an axe pass over the
stalled state, which the tier-3 suite can't reach because it only renders the just-mounted dialog).

**The in-flight line is conditional, not permanent.** It renders only inside the stall notice, and only when
`inFlight > 0`. During a healthy transfer the file counter plus a speed and an ETA is enough, and "5 files in flight"
would be noise on every copy. It earns its place exactly when it explains something: a stalled counter reading lower
than what the person can see at the destination, which is the confusion the 2026-07-31 incident produced. The counter
itself is honest and ❌ must not be "fixed" to close that gap; why, and what the payload can't express, is
`crates/cmdr-operations/src/transfer/transfer_driver/DETAILS.md` § "The file counter counts COMPLETED files".

## File map

`TransferDialog.test.ts` covers preflight and conflict UX; `TransferDialog.targets.test.ts` covers filename targets and
rename-by-move. Both use the IPC doubles and mount helpers in `test-transfer-dialog-harness.ts`, which unmounts every
dialog after each test so pending debounce work cannot reach another test's mocks.

Where a symbol lives and who calls it: `codegraph_search` / `codegraph_explore`. The area's shape: `CLAUDE.md` § Module
map. What the pieces DO is in the sections below: the two dialogs and both state factories in § "How transfer flows",
the compress components (level slider, estimate line, name helper, dest-exists check, move into the archive) in §
"Compress mode", the extract ones in § "Extract mode", the password prompt in § "The unlock prompt (archives and restic
repos)", the `..` helpers in § "Index conversion for `..` entry", and pause / queue / `backgrounded` in § "Pause, Queue,
and auto-queue". Only the layout facts that none of those carry live here:

- **In `transfer-progress-state.svelte.ts`, `backgrounded` and `destroyed` are plain `let`s, NOT `$state`.** They're
  read on teardown paths that run during synchronous reactive-scope disposal, where a `$state` rune read returns a STALE
  value: that is how a just-queued transfer once got cancelled, killing the transfer and opening the queue window empty.
  Full why in the module header; don't "modernize" them into runes.
- **`DirectionIndicator.svelte` is the progress dialog's alone** (the confirm dialog shows its `From` card instead). Its
  optional `sourceLabel` / `destinationLabel` props override the path-basename label so a volume root renders the volume
  display name, not a raw machine id (an MTP storage id like `65538`). `direction` is optional too: it points the arrow
  at a PANE, which an adopted operation has no way to know (the registry snapshot names paths), so without it the
  indicator reads source → destination — the same "from → to" the queue row the user just came from shows. ❌ Never gate
  the whole indicator on `direction`: a dialog that named neither end of the transfer is worse than one that names both
  without pointing at a pane.
- **`conflict-policy.ts` is the ONE map from an MCP `onConflict` name to a conflict policy**, read by both programmatic
  entries: `TransferDialog.svelte` (a `copy` / `move`'s `onConflict`, the preset it opens on) and
  `pane/dialogs/dialog-state.svelte.ts` (`dialog_confirm` on an already-open one). They each used to carry a private
  copy, and the copies had drifted — one spelled the conditional policies `overwrite_all_smaller`, the other
  `overwrite_smaller_all` — with neither spelling reachable through any tool, so nothing surfaced it. The drift matters
  because the fallback is silent: a name the map doesn't know becomes `skip`, so a caller asking to be asked per file
  would instead watch every clash get skipped. The backend validates the name against one list
  (`crates/cmdr-tools/src/actions/mod.rs::CONFLICT_POLICIES`), and both callers now log a name this map has never heard
  of.
- **The progress dialog's Rollback is a controller plus a button.** `transfer-rollback.svelte.ts` owns the one reversal
  decision (blocked or live, what it promises, the confirmation's asked state) and `TransferRollbackControls.svelte`
  renders the button in its three readings. It's split that way because the two halves can't share a subtree: the button
  sits in the dialog's button row, while `RollbackConfirmDialog` stacks over the whole dialog and is also raised from
  the conflict body, which replaces that row. `../DETAILS.md` § "Rollback asks first".
- **The progress dialog's title is `transfer-progress-title.ts::progressTitle`**, one ordered decision, and its footer
  is a component per mode: `TransferRunningActions.svelte` and `TransferDoneActions.svelte`.
  `TransferProgressMilestones.svelte` announces each quarter of the work.
- **The setup dialog's count is `TransferScanTallies.svelte`**, and `TransferScanNotice.svelte` says when it couldn't
  finish.
- **`TransferSourceSection.svelte` is the setup dialog's "From" part**: the folder's line, and the two pieces below.
- **`TransferSourceNames.svelte` names the first five items under the source folder**, only for a transfer nobody picked
  in a pane just now (`doubt`: a pasted move Cmdr can't vouch for), so the person sees what goes.
  `TransferDoubtNote.svelte` says above them why it asks, one sentence per `MoveDoubt`, and describes the dialog to a
  screen reader. ❗ Each sentence claims only what Rust is sure of (`clipboard/state.rs`). Such a dialog also takes
  `ModalDialog`'s `opensOnItsOwn` guard: a paste opens no dialog otherwise, so the key after ⌘V mustn't answer it.
- **`TransferStallNotice.svelte`** is the stalled-transfer card at the foot of the progress dialog (§ "The
  stalled-transfer notice").
- **`TransferConflictsSection.svelte` is the setup dialog's "files already exist" block** ("couldn't find out", the
  merge and clash lines, the policy radios, and their notes). Presentational: `TransferDialog.svelte` owns the conflict
  check and the policy rules (§ "The remembered conflict policy") and hears each pick through `onPick`. Its radio list
  lives in `conflict-policy-labels.ts`, which the progress dialog's caption words its policy from too (§ "The
  conflict-policy caption").
- **The operation keys inside the setup dialog are two files** (§ "The operation keys inside the dialog"):
  `operation-keys.ts` matches the keys, holds the early ones, and drives the box; `destination-selection.ts` is the pure
  range logic.
- **The done state is four files** (§ "The done state"): `transfer-progress-state.svelte.ts` holds it (`done`,
  `closeDone`), `transfer-done-summary.ts` words the title and figures, `TransferDoneSummary.svelte` renders the lines
  under the bars, and `transfer-done-undo.svelte.ts` is the Undo controller.
- **`ScanPhaseBody.svelte` is shared by the progress dialog and the queue row** (`comfortable` and `compact` densities),
  so a change to it lands on both surfaces.
- **`transfer-complete-toast.ts::composeTransferCompleteToast` splits TOP-LEVEL items by type only** ("Moved 1 file and
  3 folders"), never interior counts. It omits zero parts, and the skip suffix stays file-worded (the backend counts
  skipped LEAVES). When a top-level kind probe comes back partial it falls back to flattened file-count wording. F5/F6
  feed it the split from real selection stats; drag-and-drop and clipboard paste feed it from a batched
  `stat_paths_kinds` / `read_clipboard_files` probe, which never asks about files on a server or a phone.
- ❗ **Each selection count is reduced by the skips of ITS OWN kind**, from `WriteCompleteEvent.topLevelSkipped`
  (`{files, folders}`). `filesSkipped` cannot stand in for it: that counts leaves, nested ones included, so subtracting
  it from `fileCount` only held while every skip was a top-level file. Once a folder's child could be skipped, a
  Skip-All over `readme.txt` + `docs/` read "Copied 1 folder, skipped 3 files" — the two skipped children ate the
  top-level file that DID copy — and a folder refused onto a same-named file still read "Copied 1 folder". A folder
  counts as skipped only when NOTHING under it landed; one refused child leaves it copied, because it partly arrived.
  The `?? filesSkipped` fallback is that old heuristic on purpose, for the engines that report no breakdown (in-archive,
  a same-volume rename), whose skips are all top-level files today. An item that left before the operation started is
  `kindUnknown`: a selection of one kind says which it was, and a mixed one falls back to the file-count wording
  (`canSplit`), and so does a move that left a picked folder standing around something it kept (`foldersKept`): that
  folder didn't move, its files did. Backend contract: `crates/cmdr-operations/src/types/skipped.rs::TopLevelSkipped`.
- **A skip the engine knows a reason for gets that reason's own counted sentence, on a line of its own** under the
  outcome, in the toast and in the done state (`skip-reasons.ts`, off `WriteCompleteEvent.skipReasons`). The outcome's
  "already at the target" and "already existed" then count only the rest (`unexplainedSkips`): a broken link that a
  share can't hold was never there (#2287), nor was a Locked item, whose own sentence (`lockedKept`) already explains it
  (`SAID_ELSEWHERE`, #2339). A line each, ❌ never one paragraph: several reasons at once have to stay readable at a
  glance (`ToastItem` stacks a string's lines). A delete or trash counts `itemsDone`, what it settled less what it left
  out, and says "Nothing deleted" over a reason when that's none. A completion with one speaks even where clean
  completions are silenced. A synchronize run (#2289) says its total first, then up to eight reasons: a change on either
  side since the review, what Cmdr couldn't check or finish, a folder that still holds something, a refused name, a
  broken link, a link the drive can't hold (#1843), and nothing to copy, the first three short enough for one line.
  Which files they were is #261's list, ❌ not the toast's.
- **A move that left something in the source appends a sentence per kind** ("2 items appeared in “Work” during the move
  and stay there", "1 item changed during the move and stays where it is, in “Work”"), off
  `WriteCompleteEvent.appearedDuringMove` — typed data (`itemCount`, `changedCount`, `folderName`, `folderCount`), never
  prose crossing IPC. It means a cross-filesystem move found files the copy phase never carried, or originals saved over
  after their copy, so the source sweep left them alone (backend: `crates/cmdr-operations/src/transfer/DETAILS.md` §
  "deletes a LEDGER"). The move still reads as a success, and the toast stays `success`, not a warning: nothing went
  wrong, some files simply arrived too late to travel. ❌ The sentences never say "the folder “Work”" (the name can be
  an archive's), and never only "stay in Work": an archive takes its folder's name by default, so beside `Work.zip` that
  read as the items staying in the archive (#2364). Absent on every other ending, so the historic wordings render
  byte-identical.
- **A copy or move whose destination couldn't keep some metadata appends one calm sentence**, LAST, naming the classes
  ("This destination can't store some details, so they stayed behind: creation dates and Finder tags."; after a move,
  whose originals are gone, "…, so the moved items no longer have them: creation dates and Finder tags."), off
  `WriteCompleteEvent.metadataLeftBehind`: typed classes and counts, never prose. Names only, after a colon, joined with
  the UI language's "and" (`formatConjunctionList`: an "or" inside a negation read stiff in fr, hu, and nl); the counts
  go to the backend's log line. The toast stays `success`: every byte landed. There's no queue-row line: the queue
  window hides finished rows (`queue/CLAUDE.md`), so the toast is the one surface. Backend contract:
  `crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "Copies keep the source's metadata".
- **A move that left Locked items in place appends a sentence per kind**, after the metadata note, off
  `WriteCompleteEvent.lockedKept`: the ones the person chose to skip, then the ones macOS keeps locked. The toast stays
  `success`, and quiet beside a done state, which says the same (`locked-kept.ts`). Backend:
  `crates/cmdr-operations/DETAILS.md` § "Moving Locked items".
- **What no path reached raises a second, persistent `warn` toast** (`out-of-reach-toast.ts`, off
  `WriteCompleteEvent.outOfReach`): the first three items by name and folder, the rest counted, why, and how to reach
  them (`transfer.outOfReach.*`). A move and a delete say the items and their folders stayed; a copy, a compress, and a
  synchronize say they were left out. The completion drops to `warn`, never says a kept folder moved (`foldersKept`),
  and leaves these items out of its "already there" count (`skippedFiles`). Backend: `crates/cmdr-operations/DETAILS.md`
  § "Two files under one listed name".
- **A delete that ran to its end over a folder that wouldn't go** ends in the error dialog as `folder_stayed`: which
  folder, why (something is in it, or the cause's own words and advice), and that Cmdr deleted everything else it could
  (`folderStayedMessage`). ❌ Never the cause alone: "Couldn’t delete the file" read as if nothing had gone.
- **A copy whose closing flush couldn't confirm its files are on the disk raises a second, persistent `warn` toast**
  (`composeDurabilityUnconfirmedToast`, off `WriteCompleteEvent.durabilityUnconfirmed`, which names only the destination
  volume), and the completion drops to `warn` too, the way a partly refused trash does. Every file landed, so the
  completion sentence stays true; the warning is the part worth reading in full, so it waits to be closed. Backend
  contract: `crates/cmdr-operations/src/transfer/DETAILS.md` § "Durability" (#461).

## Single-item destinations

A single-item Copy/Move target always includes the destination leaf, prefilled with the original name. Absolute local
paths name the exact location, including the mount root; an absolute remote path names a location within the selected
volume. Relative paths resolve from the source folder and volume, including nested paths; their LEADING `..`s step up
from the source folder by text (clamped at its root), as the pane's `..` row does; `~/` resolves from the local home
directory. `resolveTransferFilename` splits the path through the grammar (`#lib/path/grammar`), and `transfer-target.ts`
selects the effective volume. **Every other `..` (after a name: `/x/link/../dst/name`) stays in the text the dialog
sends**, ❌ never folded here: across a symlink the OS reads it as the link target's sibling, so the backend resolves it
on the destination volume for every probe and start alike (`commands/DETAILS.md` § "Sent paths"). The "already in this
location" warning and the rename-in-place routing compare text, so a `..` after a name leaves both to the backend. On
Windows a typed `\` separates like `/` (`typedSeparators`), and a drive or share path (`D:\backup\x`, `\\nas\share\x`)
is absolute and always this machine's, whatever volume is picked, so its root survives the split; `\\nas` with no share
is refused with its own message (`validateShareNamed`, #1118). **Such a path's volume is the listed one whose root holds
it, a share's row included** (a mapped drive's row is a `network` one, read off the row by `volumeKindOf`); a share
nobody mapped has no row, so the picked volume (the destination pane's share) stays. ❌ Never fall back to the boot
drive and hang the path off its root: `toVolumeRelativePath` keeps a drive or share path off the volume WHOLE, and the
backend refuses it as another volume's. #1384: a copy into `\\localhost\C$\…\dst` targeted `C:/`, because only
local-kind rows qualified and the off-volume path collapsed to `/`. A POSIX `/Users/x` on a drive or share is that
volume's own (`C:/Users/x`, as `wire_path::anchored` reads it). Any other path off its volume (a POSIX `/Users/x`
against `/Volumes/USB`, another device's URL) has no spelling there: `toVolumeRelativePath` answers `''`, so the box
prefills empty, the target resolves to none, and a skipped dialog (`confirmation-skip.ts`) shows instead, ❌ never `/`
(the volume's root) or the whole POSIX path (`anchor_at_root` hangs it off the root): both copy into the wrong folder.
**Several items' folder (and a compress's archive) goes through the same reading** (`resolveTransferFolder`,
`TransferDialog`'s `folderTarget`): a typed `D:\backup` turns its separators and lands on `D:`'s row; without it the
backend got `D:\backup`, no app path, and refused. Every other text there stays the picked volume's to read.
**Decision/Why the frontend picks the volume**: the picker, the probes, and the conflict scan re-run per keystroke
against a volume id, and the volume list (`listedOsVolumeHolding`, shared with navigation) answers synchronously; the
backend still has the last word, since `anchor_at_root` refuses every drive, share, or scheme path off the volume it's
sent with. What only the backend knows (a share's UNC spelling or a second letter is its mapped drive's volume, a macOS
share's second mount is the share's) rides on the row as `aliasRoots`, so the lookup stays synchronous: a path below an
alias root lands on that row, rebased onto its root (`//nas/media/x` reads `Z:/x`, #1391). Empty leaves and final `.` /
`..` components cannot confirm. A folder copy names the copied or moved folder itself. Multiple selections still target
a directory, preserving each selected item's name.

**A trailing slash means "into this folder"**: `/Users/me/Documents/` keeps the item's own name inside `Documents`.
Without it the last segment is always the new name, so a pasted folder path would rename the item after that folder: a
folder source silently MERGES into it (dir + dir is a merge, not a conflict), and a Move then removes the original.
**Decision/Why:** we kept "the last segment is the name" (no existence lookup deciding the meaning, which would make the
same text mean two things depending on disk state) and made the slash the explicit "into". When the conflict check finds
the named target is an existing folder under a different name than the source's, the conflict card leads with
`namedFolderHint` pointing at the slash (`transfer-conflict-check.svelte.ts::namedTargetIsFolder`). Same name means an
ordinary merge, so it stays quiet.

A complete target equal to its source shows the existing "already in this location" warning and disables confirm for
both Copy and Move, including Enter and MCP `dialog_confirm`. The comparison uses the full canonical destination, so
matching volume-relative names on different volumes remain valid. A different name in the source folder is valid.
Copy/Move toggles preserve the complete edited target; switching to/from Compress derives a target from the same parent.

**A single-item Move inside its own folder is a rename, and the rename flow runs it.**
`transfer-target.ts::isRenameInPlace` flags it on the confirm (`renameInPlace`): same volume, target parent equal to the
source's folder, not S3. `dialog-state.svelte.ts::renameInSourcePane` then calls the source pane's
`startRename({ initialName, commitTarget })` (`rename/rename-flow.svelte.ts`), which renames that path at once, with no
Enter. **Decision/Why:** the rename engine already answers everything such a move needs, on every volume: F2's conflict
and extension asks, a case-only change on a case-folding filesystem (`notes.txt` to `Notes.txt`, which the move engine's
identity check would drop as "already in place"), and one undo row. Teaching the move engines a case-only special case
instead fixed local drives only, since SMB and MTP have no inode to settle identity. It falls back to the transfer for
an MCP call (it waits for an operation id) and when the source pane has left the folder. S3 keeps the transfer, which is
what its rename runs on anyway.

The confirm carries the effective volume, its volume-relative parent, and `destinationName` separately. The volume
selector and space, existence, and conflict checks follow that destination. A filename conflict probe asks for the new
name but forwards the ORIGINAL source name as a bulk-skip key. Destination edits invalidate old conflict answers
immediately and debounce another check; an old in-flight answer cannot supply skip names to a newer target.

The pane preserves `destinationName` through progress and retry and suppresses the automatic rename editor when the user
already supplied a name. Backend landing and safety: `crates/cmdr-operations/src/transfer/DETAILS.md` § "Named
destinations".

## How transfer flows

1. **TransferDialog** (destination picker + dry-run scan)
   - Pre-fills destination from the opposite pane, volume-relative via `toVolumeRelativePath`. That derivation is
     load-bearing rather than cosmetic: a prefill that comes out RELATIVE fails the absolute-path check below, and
     `handleConfirm` then refuses to dispatch, so the Copy button does nothing and says nothing. Why a remote volume's
     root needs trimming before the slice: `#lib/path/DETAILS.md` § "Volume membership is a component match".
   - The segmented Copy/Move toggle is always shown so the user can flip the operation regardless of how the dialog was
     triggered (F5/F6, command palette, drag-and-drop).
   - Resolves a complete single-item Copy/Move target as described in § "Single-item destinations", then validates path
     structure via `validateDirectoryPath()` from `#lib/utils/filename-validation` (empty, absolute, null bytes, length
     limits: the destination's own, in its unit, once `transfer-dest-name-rules.svelte.ts` hears them, this OS's
     before), then checks logical constraints (a folder into its own subfolder). A destination that IS the source's own
     folder is allowed: it duplicates, and the backend resolves that per item
     (`crates/cmdr-operations/src/transfer/DETAILS.md` § "Self-collision (duplicating in place)").
   - The logical check anchors BOTH sides on their own volumes first (`anchorOnVolume`, the frontend twin of
     `root_anchored`): the box is volume-relative, the sources are the pane's absolute paths. Comparing raw spellings
     never caught a folder copied into itself on a drive under `/Volumes`, and refused cross-volume copies whose paths
     merely repeated. It doesn't fold case (it can't know the volume's case rule); the backend's canonicalizing guard
     catches that. The skip-confirmation path calls the same validator.
   - Optional dry-run scan to detect conflicts upfront. Shows sampled conflicts (max 200) with streaming progress.
   - User makes conflict decisions before operation starts, inside a `warning`-toned `SectionCard`: the count and the
     question it raises ("3 files already exist. What do you want to do with them?") in normal text color, over five
     radios laid out `columns={3}` so they fill the card's width as 3 + 2 rather than wrapping wherever the labels
     happen to run out. The options are "Skip all", "Overwrite all", "Overwrite all smaller", "Overwrite all older",
     "Ask for each". When `totalConflictCount === 1`, the radio labels drop "all" ("Skip", "Overwrite", "Overwrite if
     smaller", "Overwrite if older") and "Ask for each" becomes "Ask later" since a single conflict can't be asked "for
     each". The conditional policies map to the typed `ConflictResolution` variants `overwrite_smaller` /
     `overwrite_older`. See the BE doc § "Key patterns and gotchas (shared)" for the strict-comparison / fail-closed
     contract.
   - **Folders always merge; the upfront check classifies collisions.** The conflict check (`conflicts.check()`, from
     `transfer-conflict-check.svelte.ts`) runs on mount **in parallel with the scan preview** (it's one cheap dest
     listing, not the recursive byte scan — `conflictCheckPromise` is assigned synchronously in `onMount`). "Cheap" is
     relative: on a big remote directory that one listing still runs for minutes, which is why the confirm doesn't wait
     for it (§ "The confirm dispatches without waiting for the conflict check"). Each collision is classified by the
     backend-resolved `sourceIsDirectory` / `destIsDirectory` flags (the BE resolves real per-item types + sizes from
     the source volume with one `get_metadata` per top-level path, 16 at a time and never a subtree walk, when the check
     passes `sourceVolumeId` + `sourcePaths`):
     - **dir + dir** → a silent merge, NOT a conflict. Surfaced as an informational line ("N folders already exist
       there, so their contents will merge."); never counted in `totalConflictCount`; never forwarded as a bulk-skip
       name (a merging folder must not be skipped wholesale).
     - **file + file / cross-type (file↔folder)** → a real conflict. Counts toward `totalConflictCount` and feeds the
       `preKnownConflicts` bulk-skip list.
     - The file-policy radios show when there's a real conflict OR a folder merge — a merge can surface file clashes
       mid-operation the upfront (top-level-only) check can't see, and the radios pre-answer them.
     - **Merges alone get a neutral card and count-free labels.** The card is warning-toned only when
       `totalConflictCount > 0`. Without a known clash, a `mergeQuestion` line ("If a file inside them already exists:")
       ties the radios to the files INSIDE the merged folders, and the labels drop "all" ("Skip", "Ask for each"): with
       a count of zero, "Skip all" read as skipping the folders themselves.
     - **A COPY that merges offers Synchronize folders** (`transfer-sync-offer.ts`), under the choices. A copy never
       takes away what the source no longer has, so build output copied over the last one piles up stale files that
       clash with nothing, and no conflict can warn about them. The offer closes the dialog the way Cancel does, then
       opens the sync dialog in Mirror right on the same folders; nothing runs until its review. It shows only for a
       whole folder: one folder that merges (its full target, renamed or not), or everything in the source folder. That
       second one is the opener's word (`isWholeFolder`), and a quick filter, a drop, a paste, or a search result never
       says it: a mirror of a partial pick would copy and delete more than was picked. It names every option and show
       filter, since what it leaves out comes from the last sync: a file filter would hide the stale files, Size only
       would skip a changed file, and a show filter would keep the deletes out of the list the person reviews. No offer
       into an archive or a read-only place, and none where one folder holds the other, which sync refuses. ❌ No
       "Replace folder" here, and no tip in the conflict dialog (David, 2026-12-21): that would put a recursive delete
       inside copy.
     - **Top-level is where the check stops, deliberately.** Making it recursive means walking the whole destination
       tree before every copy, and the single listing it does today already runs for minutes on a big remote directory.
       Deep clashes are meant to surface mid-operation and get answered there, by the progress dialog or by the main
       window's prompt (`../DETAILS.md` § "Conflict prompts for operations with no dialog"). So a deep clash that nobody
       answers is a missing listener, never a reason to widen this check.
     - **Cross-type guardrail.** When a real conflict is a type mismatch AND the user selects "Overwrite all", a red
       warning appears (mirrors the per-file dialog's file↔folder warning): overwriting replaces items of a different
       type, including folder contents.

2. **TransferProgressDialog** (operation execution)
   - Dispatches the operation on mount, whether or not `TransferDialog`'s preview has finished walking. The operation
     claims that preview in the backend and its own task waits for it, so the dialog is a view over a named operation
     from the first frame. While `phase === 'scanning'` it renders the scan-phase body and disables Rollback (nothing
     written yet); Pause and Background both stay. Pause reaches the WALK — it parks between entries on the operation's
     own gate (`crates/cmdr-operations/src/scan_bridge.rs` § `ScanPause`) — so a paused scan is titled "Paused" and
     drops its spinner and its rates, because it has genuinely stopped.
   - Routes to a backend command through `transfer-dispatch.ts`, then binds the session for the id it gets back.
   - Subscribes to nothing. The window's fan-out holds the seven streams and buffers whatever arrives for an id no
     session has claimed yet, which covers the gap between the start command answering and the binder acquiring. § "The
     dialog is a view".
   - Dual progress bars (size + file count). Speed (both bytes/s and files/s) and ETA come pre-computed from the backend
     (`crates/cmdr-operations/src/eta.rs`) on every `WriteProgressEvent`; the dialog renders the numbers and applies a
     tiny display low-pass to the ETA to prevent flicker. No FE-side math. See BE § "ETA + throughput".
   - Dynamic stage indicator: "Scanning" → "Copying" → "Writing the last piece..." (+ "Removing the originals..." for a
     cross-disk move, § below).
   - **Starting, then preparing.** Until the start command answers there's no operation to read, so the dialog titles
     itself "Starting…" over a spinner (`progress.starting`), ❌ never the opening phase's scan of zeros: at 200,000
     paths the answer takes a moment (#1952). Then a local start reads each source once
     (`crates/cmdr-operations/src/preflight.rs`) and reports `phase: 'preparing'`, items checked of all of them: the
     title says "Checking the selected items…" and the shared readout shows the count bar (`progressCountKind` counts
     items; no bytes, so no size bar).
   - **Flushing phase.** When a `write-progress` event arrives with `phase: 'flushing'`, the dialog title shows
     **"Writing the last piece..."** (exact copy). This is the backend's closing flush (the syncs and the drive's cache
     barrier) over the freshly written destinations — on slow media (USB sticks, SD cards) it's a real multi-second
     pause, so the bar must not sit frozen at 100% pretending the work is done. The phase maps back to the active stage
     chip (copying/moving) in `getStageStatus`, since it's the tail of the copy, not a separate chip. Shown for both
     copy and move. Pinned by `TransferProgressDialog.flushing.test.ts`. See the BE doc § "Durability" for what the
     flush actually does.
   - **Removing the originals** (`phase === 'deleting'` on a MOVE): the closing stage of a move that copies first and
     only then removes the sources: between disks or volumes, or into a zip (`isRemovingOriginals`, `../op-kind.ts`).
     The title reads "Removing the originals..."; the readout counts files, from inside a picked folder too, and the
     size bar drops out since no bytes move. ❌ Don't fold this into `titleActive`'s `delete` arm: "Deleting..." over a
     move the user asked for reads as their files being destroyed. A move WITHIN one disk never reaches it (a rename
     leaves no originals), and a real `delete` operation keeps "Deleting...", which is what its `deleting` phase
     actually is. Why the backend emits it at all, and what the dialog looked like when it didn't:
     `crates/cmdr-operations/src/transfer/DETAILS.md` § "The source sweep reports itself". Pinned by
     `TransferProgressDialog.flushing.test.ts`.
   - **Comparing the files in both places** (`phase === 'comparing_both'`): a part of that stage in "Move the rest",
     with a size bar, since both files are read whole. Its label comes from `archivePhaseLabel`, and Rollback is off as
     in the sweep (`reversalWindowClosed`). Backend: `crates/cmdr-operations/DETAILS.md` § "Files in both places".
   - **Scanning-phase UI** (`phase === 'scanning'`, the one path there is now): rendered via `ScanPhaseBody`. Shows
     source path, running tallies (`bytesFound / filesFound / dirsFound`), FE-computed throughput from `ScanThroughput`
     (`../scan-throughput.ts`), and a spinner. Current directory (`event.currentDir`) renders above the filename so the
     user sees where in the tree the walker is. Title is reframed per operation: "Verifying before copy…", "Counting
     items to delete…", etc. A small counting bar and a time left join the rate ONLY when the file total is honestly
     known (`../scan-progress.ts`: the index's `expectedFilesTotal`, else the pane's file count for a selection with no
     folders), per umbrella #1946's rule: always a count and a rate, a bar and ETA never against a guess. It stays `sm`,
     under the tallies and the spinner, because an earlier full-size bar here read as "already deleting".
   - Conflict resolution inline (if using `Stop` mode instead of dry-run). The per-file dialog has a 2-column grid: left
     column is the single-file action (`Skip` / `Rename` / `Overwrite`), right column is the apply-to-all variant
     (`Skip all` / `Rename all` / `Overwrite all`). A 4th row holds the two conditional bulk actions
     (`Overwrite all smaller` / `Overwrite all older`), which are always apply-to-all by design (no single-file variant;
     the bulk semantic is the point).
   - Cancel button → rollback transaction (user chooses keep/rollback).
   - **Rollback is BLOCKED wherever the backend can't reverse, or can't reverse any more.** Both affordances (the
     conflict-section footer and the main footer) render the button `aria-disabled` with a tooltip that says why, and
     the press is guarded so a blocked click asks nothing. `aria-disabled` rather than `disabled`, in both spots and for
     both reasons: a disabled button leaves the tab order and takes its explanation with it. Plain Cancel stays
     reachable throughout: the conflict footer always shows one (stop, keep what is written, key C) beside Rollback,
     live or blocked, so a clash never forces a choice between answering it and undoing the whole operation. Two reasons
     reach the state, and the dialog folds them into one `rollbackBlockedTooltip`:
     - **The strategy can't reverse at all**: the operation's `rollbackSupport` names a reason, plus the props-only
       `isSameVolumeMove` for the frames before the first snapshot lands (a move where source and destination are the
       SAME non-default volume — one smb2 share, one MTP device — which the backend runs as a server-side
       `volume.rename` rename-merge that stops without reversing). The tooltip is worded per reason
       (`../reversal-wording.ts`'s `rollbackBlockedTooltipKey`): a move between volumes, one within a volume, a zip
       rewrite, a move out of a zip, each saying why and what Cancel still does. Local→local same-FS moves keep a live
       Rollback (real `MoveTransaction` rollback), so the default local volume is excluded from the props rule.
     - **It could, and the moment has passed**: `reversalWindowClosed` (`../reversal-wording.ts`) — a move in its
       `deleting` phase has landed every file and committed, so a Rollback there would only stop the source sweep. It
       outranks the strategy's reason, since only it says what Cancel does by then (a zip rewrite's reason still speaks
       of the archive as it was). The tooltip says so and points at the Cancel that still spares the untouched
       originals; the stacked confirmation is withdrawn if the phase arrives while it's up, because its promise has just
       become false.

     Pinned by `TransferProgressDialog.rollback.test.ts`.

3. **TransferErrorDialog** (error display)
   - Renders entirely from the typed `WriteOperationError` (`WriteErrorEvent` carries no prose): title, message, and
     suggestion via `getUserFriendlyMessage` / `FallbackErrorContent`; category + retry classification via
     `getErrorDisplayMeta` (`transfer-error-display-meta.ts`). `transfer-error-messages.ts` hands a refused zip edit to
     `archive-edit-error-messages.ts`, a refusal over what was picked or where it would go to
     `refusal-error-messages.ts`, and one over links on a share to `share-link-error-messages.ts` (the details block is
     in `transfer-error-details.ts`, the two volume-went-away sentences in `transfer-error-volume-gone.ts`, a refused
     trash's in `trash-refused-messages.ts`, the shared raw `errors.write.*` lookup in `transfer-error-catalog.ts`). All
     words live on the FE.
   - Paths arrive in the app's wire spelling (`C:/x` on Windows, a non-UTF-8 name as its escape). A PATH param goes
     through `pathHtml` (`path-html.ts`: `shownPath`, then HTML-escaped), so Windows reads `C:\x`; a NAME param takes
     `escapeHtml` alone. The finished sentences read through `withoutEscapes` (U+FFFD). Pinned by
     `transfer-error-messages.escapes.test.ts`.
   - The technical-details block (`transfer-error-details.ts`) shows paths as raw wire text (`C:/x` on Windows), ON
     PURPOSE: it's for bug reports, and one spelling on every OS beats a native one there. ❌ Don't route it through
     `shownPath` / `pathHtml`.
   - `originals_kept_aside` opens with sentences from `kept-aside-sentences.ts`, picked by each original's typed
     `reason` (❌ never the cause's words): `folderTookName` says a folder took the name and to rename it back;
     `replaceInterrupted` (the share dropped mid-replace, the original at its `.cmdr-temp-*` aside) says Cmdr puts it
     back by itself the next time it reaches the share; `inUse` (something held it through every try) says that, and
     that Cmdr puts it back by itself. A mixed list says one sentence per reason, each with its own count.
     `replaceUnanswered` (nobody knows whether the replacing rename happened, the original beside it as ` (recovered)`)
     says to look whether the new item arrived, and to rename the old one back if not. `replacementUnfinished`,
     `leftOfReplaced`, and `nameTaken` (a synchronize run's type replacement; `nameTaken` also for a local original
     whose name something took meanwhile) read the other way round: the original has the name, or its full replacement,
     or something else, so the cause keeps the title and the advice, and a sentence per entry closes the message. Why
     the auto-restore claim holds: `crates/cmdr-operations/src/transfer/DETAILS.md` (search `KeptAsideReason`).
   - Container colors and icon vary by category: error-bg + CircleAlert (`serious`), warning-bg + TriangleAlert
     (`transient`), neutral secondary-bg + Info (`needs_action`).
   - The failure's ONE frontend line (`reportOutcome`, and a refused start in `transfer-dispatch.ts`) logs the typed
     fields through `writeErrorForLog`, without `message`, plus `op=` to join the backend's `write_operations` line that
     carries the OS's words marked. Why: `apps/desktop/src/lib/logging/DETAILS.md` § "Marking values for error reports".
   - The same category sets the failure's log level (`logLevelFor`, `transfer-error-log-level.ts`): `serious` at error,
     the rest at warn, a cause-carrying wrapper at its cause's. An error line feeds the auto-sent error report, so an
     expected refusal (permission, space, a name) must never log at error (ERR-4K2HT, a refused delete in a system
     folder; ERR-XFP5T, an SMB file open elsewhere, `file_in_use`). The backend's own line for a failed copy (local and
     volume) follows the same rule: `WriteOperationError::is_expected_refusal`
     (`crates/cmdr-operations/src/error_classification.rs`) answers false for exactly the `serious` kinds, and only
     those raise the `LocalCopyFailed` / `VolumeCopyFailed` error report. Both sides are pinned to one shared table,
     `crates/cmdr-operations/src/write_error_log_levels.json` (a sample of every variant and its level), from
     `transfer-error-log-level.test.ts` and the Rust classifier's test, so they can't drift; a new variant fails the FE
     test until its sample is there. Each failure logs ONCE, FE side: `reportOutcome` for a failed run,
     `startTransferOperation` for a refused start; the pane's `handleTransferError` / adopted `handleError` log nothing,
     since a second error line pushed one failure over the "two errors in 60 s" threshold by itself.
   - "Retry" button shows when `category === 'transient'` or the variant's `retryHint` is true, AND there's something to
     retry: `DialogManager` passes `onRetry` only when `TransferErrorPropsData.retry` holds the failed operation's birth
     context. Retry settles the failure like Close, then starts that context again through `startBirthOperation` as a
     NEW operation (`retryPropsFrom`: fresh preview, no stale pre-known conflicts, no warning about lost data, no MCP
     round-trip, initiated by the user, and marked `firstStartedByAgent` when an agent made the first start). An adopted
     failure has no birth context, so no Retry. ❌ Don't drop the `onRetry` wiring: without it the whole meta table is
     decoration (it was, until cmdr-reports#17). Pinned by `DialogManager.svelte.test.ts`.
   - `getErrorDisplayMeta` mirrors the category/retryHint the Rust write-error mapper assigned per variant; keep the two
     in step if a `WriteOperationError` variant is added.
   - **A refused trash words itself from its typed `TrashRefusalKind`, and says "try again" only where a fix made
     elsewhere lets the same trash through** (`fixedElsewhere`: `inUse`, `pastBinLimit`, `binRefused`, all Windows).
     `trash_refused` exists precisely because the flattened `io_error` version said "Try again. If the problem persists,
     check the technical details below" over a permission refusal that retrying cannot change, with the OS's actual
     reason folded away behind a disclosure. Each reason gets its own explanation and its own way through: permanent
     delete only for `noTrashForVolume`, `trashNotWritable`, `pastBinLimit`, and `nameNotRecyclable` (where the TRASH
     refused, not the item), ❌ never for `binRefused` (a damaged bin can be repaired), and ❌ never for a
     permission-shaped reason, since a permanent delete needs the same permission the trash was refused (ERR-JQK62 sent
     a user from one refusal into the next). When this Mac is ALSO missing Full Disk Access and the reason is
     permission-shaped, one extra line offers that — additive, never a replacement, and never on a reason Cmdr couldn't
     classify. The rule and why it's narrow: `#lib/onboarding/DETAILS.md` § "What an error message may add about it".

## The unlock prompt (archives and restic repos)

Copying or moving a source out of an encrypted archive (legacy PKWARE ZipCrypto zip today) or a restic backup repo needs
a password before the read can decrypt. The backend raises a typed `WriteOperationError` of type
`archive_needs_password` carrying the source `path`, the `container` that asked, and a `wrongAttempt` flag; the frontend
turns that into a prompt-and-retry loop instead of the generic error dialog. A listing that needs the password (a
header-encrypted archive, a repo's snapshots) raises the same `UnlockDialog` in browse mode, from the listing loader's
`onNeedsPassword`. The viewer window draws it too, for a file it opens from a locked archive, with its own small flow
(`apps/desktop/src/routes/viewer/DETAILS.md` § "A file in a locked archive").

The two containers answer differently, and the backend's typed `VolumeError::NeedsPassword { container }` says which one
this is (`LockedContainer`, raised by `cmdr-archive` and `cmdr-restic`, carried on both `ListingErrorReason` and
`WriteOperationError`). ❌ Never classify by path: a header-encrypted 7z backed up in a restic snapshot sits under
`Browse snapshots`, yet the archive is what's locked, and a path test once worded its prompt as a backup's and sent its
password to the repo check. Only the display name reads the path (`containerName` in
`pane/dialogs/unlock-flow.svelte.ts`).

- **A repo verifies before the dialog closes.** Submit calls `unlockContainer` with the "Remember in Keychain" choice
  (on by default) and a fresh `unlockId`; the dialog stays up with the field and Unlock disabled and a spinner (its
  `role="status"` label says it's checking), and Cancel stays live. `unlocked` closes and follows up exactly like an
  archive's submit (browse re-lists, transfer re-dispatches); `wrongPassword` re-arms it in place: the `rejections` bump
  keeps the password but selects it, and says so again (below). A refusal that never reached the repo (`timedOut`,
  `volume`, ...) keeps the password and shows the couldn't-reach note, since it says nothing about the password.
- **A refusal is said AT the field, every time** (`UnlockDialog.svelte`, both containers). The title turns to the retry
  title, the body stays put, and the retry message renders under the field as a `role="alert"` note the field points at
  (`aria-invalid` via `TextInput`'s `invalid`, `aria-describedby`); focus returns with the text selected, and the field
  shakes once. Why each refusal re-says it: a swap of the copy above the field went unnoticed in QA, and a SECOND
  refusal changed nothing at all. So the note is `{#key rejections}` (a fresh alert node is what a screen reader
  re-announces), and the shake alternates two identical keyframes by the count's parity (only a changed animation name
  restarts one), inside `@media (prefers-reduced-motion: no-preference)`, so Reduce motion never shakes.
- **Cancel mid-check closes at once.** `handleCancel` sends `cancelContainerUnlock(unlockId)` and only then
  `forgetContainerPassword`, in that order: a check finishing between a forget and a later cancel would keep the
  password behind the forget. A check whose id the flow no longer holds (cancelled, answered over MCP, swept) is ignored
  when it answers. The backend half: `src-tauri/src/commands/DETAILS.md` § "The one deliberate drop".
- **The fallback pane behind the prompt names a backup**: `renderListingError(error)` picks
  `errors.listing.resticRepoNeedsPassword` for a `resticRepo` container, since it's visible for the whole check.

- **Interception is a branch in `handleTransferError`** (`pane/dialogs/dialog-state.svelte.ts`), NOT in the transfer
  dialogs. When `error.type === 'archive_needs_password'`, it shows `UnlockDialog` and returns before the generic-error
  path. It deliberately keeps `transferProgressProps` alive (only unmounting the progress dialog, which is safe because
  the write-error already settled the op) so the same operation can be re-dispatched. The archive lives on the source
  pane's volume (an archive pane keeps its parent drive's `volumeId`), so
  `parentVolumeId = transferProgressProps. sourceVolumeId`; the prompt's `path` is the errored source `path`
  (`unlock_container` accepts the container OR any inner path). The prompt names an archive via `archiveNameFromPath`
  (the leftmost archive-boundary segment), a repo by its folder.
- **Submit → store then re-dispatch (an archive).** `handleUnlockSubmit` calls `setArchivePassword`, then re-shows the
  progress dialog with the same props but `previewId: null` — the first dispatch consumed the scan preview, so the retry
  re-scans the archive index (fast; scanning reads the index without decrypting). ⚠️ Clearing the id is now load-bearing
  rather than tidy: the retry is a NEW operation, and the backend refuses a second claim on one preview, so a
  carried-over id would silently downgrade to a full re-walk. A wrong password makes the backend raise
  `archive_needs_password` again with `wrongAttempt: true`, so the interception fires a second time and the dialog
  re-prompts (fresh mount: retry title, the note under an empty field, one shake).
- **An agent's unlock stores but never starts.** The MCP `unlock` tool routes to `supplyStoredPassword` instead of
  `handleUnlockSubmit`, and ❌ never re-dispatches: it settles the transfer, and the agent runs `copy` / `move` again so
  extraction goes through the same gate as every other write. `pane/DETAILS.md` § "Only a PERSON's submit
  re-dispatches".
- **Mid-transfer wrong password.** ZipCrypto's open-time check false-accepts ~1/256, caught later at end-of-stream CRC,
  so a `wrongAttempt: true` error can arrive AFTER progress started. The interception is in the running-op error path,
  so this is handled the same as an up-front rejection — no separate pre-flight branch.
- **Cancel settles cleanly.** `handleUnlockCancel` calls `forgetContainerPassword` (after dropping a repo check in
  flight) and runs the same tail a dismissed transfer error does — refresh both panes, drop the source-pane operation
  snapshot and selection, null the props, refocus — so nothing looks stuck. The op already terminated on the backend
  (the write-error settled it), so there's no running op to cancel.
- **AES archives reach here too.** WinZip AES (AE-1/AE-2, what `7z -mem=AES256` and recent WinZip write) decrypts
  through the `zip` crate's `aes-crypto` feature, and a password-protected 7z through `sevenz-rust2`'s `aes256`, so both
  raise this prompt and both can be unlocked by it (`crates/cmdr-archive/src/read/archive_test.rs`,
  `read/multiformat_test.rs`). Only the rejection family — not-an-archive, an unsupported codec, a synthesized tree past
  the node cap — collapses to `Unsupported` and takes the ordinary friendly-error path instead.

Backend counterpart (decrypt path, the typed signal, per-archive password storage + LRU lifetime):
`crates/cmdr-archive/DETAILS.md` § "Password-protected archives".

## Key decisions

### One transfer entry seam for F5/F6, drag-and-drop, and paste

Three entry paths start a transfer, and they all prepare it through `pane/file-operations/transfer-entry.ts` so they
can't drift:

- **F5/F6** (`pane/file-operations/file-operation-commands.ts::openTransferDialog`) — real volume ids from the listing,
  listing-stats counts, opens `TransferDialog` (destination picker).
- **Drag-and-drop** (`drag/drop-transfer.ts::handleFileDrop`) — absolute dropped paths, opens `TransferDialog`. See
  `file-explorer/drag/CLAUDE.md`.
- **Clipboard paste** (`pane/file-operations/clipboard-operations.ts::pasteFromClipboard`) — skips `TransferDialog` and
  goes straight to the progress dialog (paste has no destination picker, that's by design), but still runs the same
  guard. The one exception opens it: a move of files on a server or a phone that this run didn't put on the clipboard
  (`../../file-explorer/pane/DETAILS.md` § "Volume capabilities").

`transfer-entry.ts` exposes two pure functions every path calls:

- **`checkTransferDestinationGuard(destVolumeId, volumes)`** — the shared destination guard chain. Order: search-results
  refusal (not-a-folder toast, gated `!canWrite` scoped to the `search-results` kind so the wording stays correct) then
  read-only alert (off `VolumeInfo.mountIsReadOnly`). Returns `{ ok: true }` or a `{ ok: false, alert | toast }` the
  caller surfaces through its own dialog/toast plumbing. **The copy is the E2E-asserted contract — don't reword it.** An
  unknown destination id (no `VolumeInfo`) is allowed through: we can't prove read-only, and blocking on "unknown" would
  break a transfer to a freshly-mounted volume.
- **`resolveSourceVolumeId(paths, volumes, resolvePathVolume)`** — resolves the REAL source volume for DROPPED and
  PASTED paths so they carry the same accurate `sourceVolumeId` an F5 transfer does. FAVORITES
  (`category === 'favorite'`) are filtered out of the candidate set first: they're picker-only pseudo-volumes the
  backend can't dispatch against, so a path under `~/Desktop` must resolve to its BACKING real volume (`root`), not the
  non-existent `fav-desktop` (dropping a Desktop file used to fail with "Source volume 'fav-desktop' not found"). Then
  frontend longest-prefix (`drag/drop-operation.ts::findVolumeIdForPath`, handles MTP-shaped paths) → backend
  `resolve_path_volume` for the common parent when no registered root matches → `root` (the honest unknown). NEVER
  returns a knowingly-wrong id: when per-path matches disagree (sources span volumes) or no volume claims the path, it
  returns `root`, which gives a degraded-but-correct result. A lookup that breaks down rejects, and
  `sourceVolumeIdOrToast` (what a paste and a drop call) starts nothing then, with a toast. The drop path feeds the
  result into `startScanPreview`'s `sourceVolumeId` arg via `TransferDialog`, so the byte scan stats the right volume (a
  cross-volume drop's counters fill instead of reading 0). It runs for EXTERNAL drops only; an in-app self-drag bypasses
  it via the recorded self-drag identity (the drop carries the source volume + volume-relative paths directly — see
  `file-explorer/drag/CLAUDE.md` § "Self-drag identity").

  **What naming the source volume buys the paste path.** The bytes never depended on it: clipboard paths are absolute
  and the backend's both-local branch does `src_root.join(absolute)`, which is the absolute path, and the local move
  engine picks same-fs vs cross-fs from runtime device ids. Everything keyed on the volume ITSELF does depend on it, and
  a flat `root` broke all of it: the source volume has to enter the busy set so Eject stays DISABLED while a paste reads
  off a USB stick, a DMG, or a mounted share (`status_cache.rs::compute_busy_volume_ids` filters root out, and
  `crates/cmdr-drives/src/eject/mod.rs::eject` refuses only what's in that set); the operation has to take the source
  mount's lane so two pastes off one device serialize; the operation log records the source; and
  `TransferProgressDialog`'s direction header resolves the source label off that id.

  ❌ Not `pane/search-results/snapshot-source-volume.ts::resolveSnapshotSourceVolume` for the paste — that one also
  answers `supportsTrash`, which a paste has no use for, and it deliberately skips the backend round-trip because a
  snapshot's paths came out of ONE volume's index. Clipboard paths carry no such guarantee (they can come from Finder or
  any other app), so the `resolve_path_volume` fallback is exactly what they need.

**What a paste leaves to the backend.** With no dialog, a paste has none of F5's early warnings (free space, a folder
that takes no writes, S3's cost line), and it names no conflict policy, so the progress dialog asks on each clash, as
"Ask for each" does. The start and the engine refuse what F5's would: the person's home folder, a volume that isn't
connected, a folder that takes no writes, no room for a copy. A phone or a server is a destination like any other here;
the pane's path goes whole (`sftp://…/inbox`), and `resolve_dest_path` anchors it as it does the dialog's
volume-relative one.

**What a cut's move leaves on the clipboard is Rust's** (`src-tauri/src/clipboard/DETAILS.md` § "What a stopped move
leaves"): the items that stayed, still cut. The move itself keeps every original whose copy didn't land; ❌ nothing in
the paste path removes files.

**Folder-targeted transfers into the source folder are asymmetric between Copy and Move.** Copy duplicates each item
under a free ` (N)` name. Move is already done, so the batch validator rejects it, and
`clipboard-operations.ts::pasteWouldMoveNothing` short-circuits a cut-paste whose sources are all already in the
destination: no dialog or transfer, and the clipboard survives for the next paste. A partial set dispatches normally and
the backend drops identity moves. The frontend check is lexical; the backend settles filesystem identity
(`crates/cmdr-operations/src/transfer/DETAILS.md` § "Self-collision (duplicating in place)"). The single-item dialog
instead compares complete destinations, as described in § "Single-item destinations".

What the pre-confirm conflict check owes that backend is the SOURCE side of the question:
`transfer-conflict-check.svelte.ts` forwards `sourceVolumeId` and `sourcePaths` to `scanVolumeForConflicts`, and only
with those can the command drop the collisions that name a source itself. Without them the check matches by name alone,
every source of a same-folder copy comes back as its own clash, and the dialog grows a conflict count, the
overwrite/skip/rename radios, and a bulk-skip list naming the files the user asked to duplicate.
`transfer-conflict-check.svelte.test.ts` pins it with a mock that behaves like that backend rather than answering a
canned list.

#### Only paste and F5 end a duplicate in the rename editor

A transfer that duplicates ONE item in the folder it already lived in can end by opening the inline rename editor on the
copy, stem selected, so naming it costs one keystroke sequence and Esc keeps the generated ` (N)` name. Which gestures
ask for that is carried by `duplicateFollowUp`, a REQUIRED field on both `TransferDialogPropsData` and
`TransferProgressPropsData`: every gesture dispatches the same backend copy, so a trigger that said nothing would
inherit whatever the last one wanted. The mechanism is `pane/file-operations/duplicate-rename.ts`; the settled tail that
runs it is `pane/DETAILS.md` § "Naming a duplicate".

Who answers what, and why:

- **Paste** (`clipboard-operations.ts`) and **batch F5** (`file-operation-commands.ts::openUnifiedTransferDialog`) say
  `openRenameEditor`. They're the gestures where a person has just DIRECTED a copy somewhere, and they're what issue #50
  actually asked for ("all file managers I used so far would ask for a new name **when pasting**").
- **An F5 anyone but a person started** says `nothing` (`initiator === 'user'` picks): an agent's copy has no business
  pulling focus into a text field in front of whoever is watching, and the next keystroke there would edit a name.
- **Drag and drop** (`drag/drop-transfer.ts::DROP_DUPLICATE_FOLLOW_UP`) says `nothing`. A drag ends with the mouse, and
  stealing focus into a text field on mouse-release is the wrong shape.
- **The Duplicate command** (`pane/file-operations/duplicate-command.ts`) says `nothing`. ⌘D _is_ Finder's Duplicate,
  and the familiarity that justifies the key rests on it asking nothing; an editor would also break stamping out several
  copies in a row, since after the first ⌘D focus sits in an editor and the second does nothing until Esc.

**The modal "name the copy" prompt issue #50 asked for is what this replaces.** A blocking dialog would tax every paste
for the minority of pastes where the generated name isn't fine, and it's the wrong shape in a keyboard-first app. The
two mainstream conventions disagree only about WHEN the name is chosen (Finder names it after, with no prompt; Total
Commander names it before, in the copy dialog's target field), and the split above serves both: the gestures that ask
land in an editor one keystroke sequence long, the ones that don't are already finished. No setting gates it either, for
the same reason: two gestures that ask and two that don't already cover both preferences, so a toggle would be a
preference nobody needs to find.

**Single-item F5/F6 chooses the name in its target field**, so its duplicate follow-up is `nothing`; the target contract
lives in § "Single-item destinations". Batch F5 and Paste retain the inline rename follow-up above.

### Unified components for Copy + Move

Copy and Move share 95%+ of UI/flow. Differences:

- Labels ("Copy" vs "Move")
- Backend command (`copyBetweenVolumes()` vs `moveBetweenVolumes()`; a move is one command for every route)
- Post-completion: move refreshes both panes (source files gone)
- Cross-FS move has an extra closing stage, § "Removing the originals"

Parameterizing by `operationType` avoids duplication and guarantees UX consistency.

### Compress mode (the Transfer dialog's third operation)

Compress rides the SAME dialog/progress/state components as copy/move via `operationType: 'compress'`. The backend
carries `WriteOperationType::Compress` through registration, progress, terminal events, and bindings while mapping it to
archive-edit journal and analytics semantics. The seed mechanism lives in
`crates/cmdr-operations/src/archive_edit/DETAILS.md` § "The driver, op by op". The user-visible differences from
copy/move:

- **The progress title follows the backend phase.** `Compressing` measures uncompressed source bytes; `Transferring`
  measures the completed archive's compressed bytes and starts a new ETA. `FinishingCompression` and `FinishingTransfer`
  have no honest denominator, so the dialog renders a spinner and phase label instead of `TransferProgressReadout`. A
  local compress has no transfer phase. The queue row and corner chip consume the same `archivePhaseLabel` /
  `isIndeterminateProgressPhase` rules, so backgrounding cannot change the claim. A copy or move INTO a zip on a remote
  volume ends with the same two upload phases under its own `copy` / `move` dialog.
- **The path field is a new FILE, not a destination folder.** It defaults to the other pane's folder plus a suggested
  `<name>.zip` (`initialEditedPath` + `suggestCompressArchiveName`) and stays editable. Suggested name: single source →
  `<basename>.zip`; multiple → `<source-directory-basename>.zip`, falling back to the first selection's basename at a
  volume root. The extension is never stripped, so a `.zip` source becomes `data.zip.zip` (a NEW archive) and a dotted
  folder name is never mangled. `transfer-compress-name.ts` is a pure, unit-tested helper.
- **A suggested name is a free one** (`suggested-archive-name.svelte.ts`): with `w.zip` taken the box says `w (1).zip`,
  so replacing an archive takes a typed name. **Why**: a second "Move into the archive" from one folder suggested the
  same name, and Enter replaced the archive holding the only copy. The backend finds it (`free_archive_path`), over the
  engine's own ` (N)` numbering and the same probe as the warning below, so it reaches as far as that probe does: this
  computer, a connected server, a phone. It asks on open, on a switch to Compress, and on another volume or format, each
  time from the name without its number (`w.7z` may be free where `w.zip` isn't). ❌ Never for a typed name, typed back
  included: any edit of the box, its folder too, makes the name the person's. A confirm waits for the answer (up to 10
  seconds, the button spins, Cancel stays live). When the volume can't say, or the first 100 numbers are taken, the
  plain name stays, with the warning. It claims nothing: an archive another compress is still making isn't there yet.
- **The archive format is the target's NAME SUFFIX, `.zip` or `.7z`**, exactly as Cmdr's reader decides it, so there is
  no format argument across IPC: `compressFiles` writes a 7z when the destination ends in `.7z` (case-insensitive) and a
  zip for `.zip`. The dialog's zip / 7z `ToggleGroup` (first child of `.compress-extras`, above the level slider;
  dialog-local `compressFormat`, zip by default, no setting) only rewrites that suffix. `compress-format.ts` holds the
  pure rules: switching swaps ONLY a trailing `.zip` / `.7z` on the path box's leaf (appends when the leaf has neither),
  and typing a leaf that ends in either flips the toggle (an effect in `TransferDialog`), so the box and the control
  never disagree. `getPathValidationError` accepts either suffix and still refuses a bare `.zip` / `.7z`. The format
  survives a trip through Copy and back (`editedPathAfterOperationChange` takes it). The compression level applies to
  both (LZMA2 preset for 7z). `CompressEstimateLine` models deflate, so it is hidden for a 7z rather than shown wrong.
- **Dest-exists overwrite, NOT the conflict-policy UI** (decided; the multi-file skip/overwrite/rename policy is about
  files landing INTO a folder, which is meaningless when creating ONE new file). Compress skips
  `transfer-conflict-check` entirely and instead runs `createTransferDestExistsCheck` on the target `.zip`, surfacing a
  yellow "a file with this name is already here — Cmdr will replace it" warning (`targetWillBeOverwritten`); the
  conflict-policy radios never render. The inner-conflict policy passed to the backend is a fixed `overwrite` constant
  (a fresh empty zip has no entries, and two sources in one folder can't share a name).
- **Confirm routes to `compressFiles`**, not `copyBetweenVolumes` (`transfer-dispatch.ts::dispatchCompress`). One
  command handles local and (later) remote sources; the scan preview still runs for the Size bar.
- **A compression-level slider shows in compress mode only** (`CompressLevelControl.svelte`, below the scan tallies). It
  renders the shared `SettingSlider` with "Faster"/"Smaller" `endLabels` and binds to `behavior.archiveCompressionLevel`
  by id, so the dialog and the Settings › Behavior › Archives row are ONE persisted value with no dialog-local state —
  moving either reflects in the other live. `dispatchTransferOperation` reads the setting once at dispatch and passes
  `compressionLevel` in the op config for compress, copy, AND cross-volume move (one uniform level for every user-driven
  zip write; the backend ignores it for non-archive copies). The level's effect on the archive (added-entries-only,
  clamped 1..=9, `None` = crate default 6) is single-sourced in `crates/cmdr-operations/DETAILS.md` § "Archive edits" →
  the mutation `DETAILS.md`.
- **An explicitly-approximate estimated size shows in compress mode only** (`CompressEstimateLine.svelte`, beside the
  scan tallies). The backend samples it once during the deep scan (local sources only; suppressed for remote) and ships
  per-class level-6 subtotals on `scan-preview-complete`; `transfer-scan-state` exposes them as `estimatedBytes`. The
  line re-scales to the selected level via `compress-estimate-scaling.ts` with no re-scan (it subscribes to the same
  `behavior.archiveCompressionLevel` setting the slider writes), shows a loading affordance while a local scan runs, and
  renders nothing when the estimate is absent. The sampler, budgets, and level curve are single-sourced in
  `crates/cmdr-operations/DETAILS.md` § "Compressed-size estimate".
- **The Copy / Move / Compress row is the `ui/ToggleGroup` primitive** (`semantics: 'toggles'`, `fullWidth`), wrapped in
  a `.operation-toggle` div that supplies only the side inset. `toggles`, not `tabs`: the row picks a stored value and
  has no tab panels, so AT should hear "toggle button, Compress, pressed" rather than a promised "tab 1 of 3". E2E and
  unit tests select its cells as `.tg-root .tg-item`, and the active one as `.tg-item[data-state='on']` (the `tabs`
  branch marks it with `.is-active` instead).
- **Move is grayed out where nothing can be taken away** (a disk image, a tar, a backup, a read-only drive), with the
  reason as its tooltip and in its `aria-label`; F6 does nothing there. `transfer-entry.ts::whyNoMoveFrom` asks the same
  thing as the guard that refuses F6 in the pane.
- **Both compress-only blocks live in one `.compress-extras` wrapper** that stacks them on the dialog body's rhythm and
  gives the mode switch a single element to `transition:slide`. The dialog passes `growDownward` to `ModalDialog` so the
  extra height extends downward instead of re-centering the whole dialog mid-switch (`lib/ui/DETAILS.md` § ModalDialog).
  The slide duration is 0 under `prefers-reduced-motion` and 0 before the first paint, so opening straight into Compress
  doesn't animate.

- **"Protect with a password" is an off-by-default AES archive (zip or 7z), and its password never outlives the confirm
  path** (`CompressEncryptionControl.svelte`, below the level slider, inside `CompressSection.svelte`). **Format, level,
  and password sit under a folded "Options" disclosure** (a plain `<button>` with `aria-expanded`, styled like the
  dialog's "From" / "To" section labels because it's a header that folds, not a link; `CompressOptions.expanded`, folded
  on every open), beside a quiet summary of what's chosen ("7z · level 6 · password protected"), so the dialog stays
  short; the size estimate stays outside it. For a 7z the estimate reads "Estimated size, up to" with no `~`: it models
  deflate, and LZMA2 nearly always packs smaller, so it's an honest ceiling (`CompressEstimateLine`'s `upperBound`). Its
  labels ("Format", "Compression level") are body size (`--font-size-md`): nothing in the section may inherit the
  browser's 16px. Folding keeps every value. ❗ While the password section holds a confirm (`blocksConfirm`), the
  options stay open and the toggle is disabled with a tooltip saying why: a disabled Compress button never has a hidden
  reason. Its first row is the format: a "Format" label and a compact zip / 7z segmented control at its natural width.
  **The format is remembered**: it starts on `behavior.archiveCompressFormat` (Settings › Behavior › Archives), and a
  person's pick, the toggle or a typed `.zip` / `.7z` suffix, writes it back (`CompressOptions.rememberFormat`), the way
  the level slider writes the level; the initial path is named with that suffix. Every other value lives in
  `compress-options.svelte.ts` (`CompressOptions`), `TransferDialog` state ONLY: not a setting, not a store, not the MCP
  dialog mirror. `compress-password.ts` holds the pure rules. Ticking shows the password and a confirmation SIDE BY SIDE
  (`type="password"`, `autocomplete="new-password"`), with "Encrypt filenames" under the fields as the password's
  sub-option for a 7z. **Showing the password (the eye in the first field) drops the confirmation**: a visible typo
  needs no second typing, so `revealed` skips the mismatch rule; showing or hiding clears the confirmation, so hiding
  again asks for it afresh. An info tip is worded per format (a zip: filenames stay visible, Finder and Windows Explorer
  can't open AES zips; a 7z: the same, plus a pointer to "Encrypt filenames"), and per OS (`{platform, select}`: Finder
  on macOS, File Explorer on Windows, "your file manager" elsewhere). Unticking, or switching to Copy or Move, clears
  both. A confirm is held by an empty or mismatched password at ALL THREE gates: the primary button,
  `StartInBackgroundButton`, and `handleConfirm` itself (so MCP `dialog_confirm` answers `notStarted`); Enter in a field
  is claimed like the path box's. The password rides ONE path: confirm payload
  (`TransferConfirmPayload.compressPassword`, compress only) → `handleTransferConfirm` → `TransferProgressPropsData` →
  `DialogManager` → `TransferProgressDialog` → `TransferDispatchConfig` → `dispatchCompress`, which passes
  `{ password }` (or `null`) as `compressFiles`'s `encryption`. **A protected compress gets NO Retry**: a retry without
  the password would quietly write an UNPROTECTED zip, and keeping it for one would copy it into a second slot. So
  `retryPropsFrom` returns `null` for it (the error dialog then offers no Retry, nor "Copy anyway"), and the
  archive-password prompt, whose submit re-dispatches from the birth slot, is skipped for it too (the stop shows as an
  ordinary error). The birth slot is nulled on cancel, completion, and error as for any operation. The confirm takes the
  password the instant `handleConfirm`'s gate passes and locks the section while it awaits the scan, so an edit in that
  window can't turn a ticked box into an unprotected zip. Copies that live as long as the op does, all in memory: the
  progress state's config, and for a background or queued compress the background watcher's props (which is also what
  tells its error path to offer no Retry). JS strings can't be wiped; the engine's copy is
  (`crates/cmdr-operations/src/types/archive_password.rs`). Pinned by `dialog-state.compress-password.svelte.test.ts`
  and `TransferDialog.compress-password.test.ts`.
- **"Encrypt filenames" is a 7z-only second box** (header encryption: the archive can't even be listed without the
  password), shown by `CompressEncryptionControl` only while the format is 7z AND "Protect with a password" is ticked,
  unchecked by default. Unticking protect, or switching to zip, clears it. It is not a secret, but it rides the
  password's path (`compressEncryptFilenames` on `TransferConfirmPayload` → `TransferProgressPropsData` →
  `DialogManager` → `TransferProgressDialog` → `TransferDispatchConfig` → `dispatchCompress`, which sends
  `encryptFilenames: true` only then) and is taken at the same gate (`compressEncryptionForConfirm`), so a later edit
  can't change it. It never reaches a retry: a protected compress has none. Pinned by
  `TransferDialog.compress-format.test.ts`.

#### Move into the archive

A "Move into the archive" checkbox (`CompressMoveToggle.svelte`) sits in the "To" card, under the junk-files row and in
its small type and tight rhythm, because like that row it decides what happens to the files, not how the archive is
built. ❌ Never folded under Options: it decides whether the originals stay. Its caption takes room only while the box
is ticked. ❗ The row aligns its children to the start: a labelled `Checkbox` cancels its click band with a negative
margin, so a stretched one in a column runs `--spacing-xs` past it and the dialog body scrolls sideways (the gallery's
`compress` state puts this under `dialog-wrapping.spec.ts`). Off on every open and dropped when the person leaves
Compress (`CompressOptions.moveSources`, `leaveCompress`), ❌ never remembered: a choice that removes files is made
afresh each time. Its caption says where the originals go, off `paneOffersTrash` for the source pane: the trash, or a
permanent delete Cmdr asks about first. Absent where nothing can leave the source (`paneLetsItemsGo`: a tar or 7z, a
`.git` or restic snapshot, a read-only mount). The choice rides `compressMovesSources` (sent only as `true`) on
`TransferConfirmPayload` → `TransferProgressPropsData` → `DialogManager` → `TransferProgressDialog` →
`TransferDispatchConfig`.

**Decision: the removal is the ORDINARY delete flow, run after the compress, ❌ never a delete inside it.** **Why**: the
person's trash preferences (which volumes have one, online-only cloud files, the Settings switch that turns the trash
off) all live in the delete flow's doors, and a second copy of them would drift. So a completed moving compress hands
its sources to `../../file-explorer/pane/file-operations/compress-move-sources.ts`, called from BOTH completions a birth
context reaches (`dialog-state.svelte.ts::handleTransferComplete` and the background watcher's `onCompleted`):

- **Trash available** (`paneOffersTrash`, no online-only content, the trash not turned off): a background trash, the
  delete dialog's own F2 path, so its Undo toast follows and nothing modal interrupts. ❗ Started with `keepsSelection`:
  by then the source pane's selection is one the person made since.
- **Otherwise**: the delete confirmation through `showDeleteConfirmation`, the one door every delete opens through, so a
  permanent delete always asks, and a folder that may hold online-only files is settled by the dialog's own scan. Held
  by `whenDialogsClear` while the progress dialog's done state is still up. ❗ It sets `opensOnItsOwn` (`ModalDialog`'s
  arming guard): it can appear minutes later under someone typing, and Enter is its delete button. A server's or a
  phone's paths can't be stat'ed, so its file and folder counts come from the compress's own.

**The originals go only after a COMPLETED compress, and only when nothing was left out.** A completion is a written,
CHECKED archive: the backend publishes it only after reading it back
(`crates/cmdr-operations/src/archive_edit/DETAILS.md` § "The driver, op by op"). A cancel, an error, or a window that
closed mid-way never calls the follow-up, so every one of those keeps the originals (the safe direction). So does an
archive the person had made though Cmdr can't open it (`askedAboutArchive`, `cannotOpen`): nothing read it back. A
compress that skipped anything (a link, a special file; `filesSkipped` or `topLevelSkipped`) keeps EVERY original and
says why in a warning toast: half a selection gone is harder to reason about than all of it kept. A flush the disk
didn't confirm ends the compress as an error (`fresh_pipeline.rs`); the `durabilityUnconfirmed` check and its toast only
cover an engine that would complete instead. OS junk files the person chose to leave out don't count as skipped, so they
go with their folder. A moving compress sends `rename`, not the fixed `overwrite`, as its inner-conflict policy: two
same-named sources (a search result's) then both go in, so no original it removes is missing from the archive.

**The archive says what it's missing** (`compress-left-out.ts`): links, special files, and names no archive can hold
never go in, moving or not. So a compress's completion carries `leftOut` (a count, the first three names, a typed
reason), the toast adds "2 items aren't in the archive: a and b." with why, and turns into a warning; the done state
says the same in place of its "already existed" line. The picked items among them (`topLevelSkipped`) come off
"Compressed 2 files".

**Taking items OUT of an archive says what's still in it** (`unlisted-in-archive.ts`, #2240): when it holds files no
pane can show, `unlistedInArchive` adds "2 files are still in the archive, because their names aren’t safe to use. Keep
the archive so you don’t lose them." to a copy's or move's toast, and to a drag out's (macOS). The toast turns into a
warning and speaks whatever the done notifications say, beside a dialog kept open too, which doesn't say it.

**A copy out of a disk image nobody checked says so** (`source-unchecked.ts`): `sourceUnchecked` adds "Cmdr couldn’t
check the disk image for damage." It stays an info toast, since nothing is known to be wrong, and speaks whatever the
done notifications say, as the one above does.

**The question names the archive.** It can open minutes after the compress, when nothing is selected any more, so
`archiveName` puts "They're in “qa1.zip” now." on top and drops "selected" from the title.

**Every original that changed stays.** The dispatch asks the compress to remember what it read (`rememberOriginals`),
and the follow-up names that compress (`packedBy`) on both ways out, ❗ even when its id is unknown: one naming no
compress takes whatever is there. Either then takes only what's still as it was packed
(`crates/cmdr-operations/src/delete/DETAILS.md` § "Originals a compress packed"), and what a delete kept gets a warning
toast of its own (`planCompletionToasts`' `kept`), in the words an ordinary move uses for the same thing; one whose tags
or other attributes the archive doesn't hold has a sentence of its own (`notHeldCount`). When the archive itself is gone
or changed by then (someone undid the compress while Cmdr asked), everything stays and the toast says that instead
(`archiveUnconfirmed`). The TRASH says nothing about a file that changed or turned up (#2330: a live log is no news),
and its count falls back to "items" then, since a folder's parts went and the folder didn't. It has the delete's words
for the other two: an original nothing could vouch for, every one of them when the backend remembers nothing of the
compress, and an archive that's gone. Pinned by `compress-move-sources.test.ts`,
`dialog-state.compress-move.svelte.test.ts`, `TransferDialog.compress-move.test.ts`, `compress-basic.spec.ts` (the
trash), and `mtp-move-into-archive.spec.ts` (no trash).

### Extract mode (the Transfer dialog's fourth operation)

⌥F9 (`file.extract`) opens the dialog in it, and the F5, F6, and ⌥F5 dialogs offer it as a fourth cell whenever a picked
row is an archive. Which rows are is decided once, before the dialog, from the selection the operation reads anyway
(`../../file-explorer/pane/file-operations/extractable-rows.ts`), and travels as `extractable` (the archives in picked
order, plus how many other rows are left out). `sourcePaths` keeps EVERY picked row, so a switch to Copy still copies
them all. With no archive picked there's no cell, and ⌥F9 is a toast instead of a dialog.

**An extract is a `copy` operation with facts attached**, ❌ never an operation type of its own: progress, queue,
conflicts, undo, and the journal are a copy's. What makes it one is `extract: { archivePath, landing }` on
`TransferProgressPropsData` → `DialogManager` → `TransferProgressDialog` → `TransferDispatchConfig`, where
`transfer-dispatch.ts` routes on it to `extractArchive` BEFORE looking at the operation type. ❗ **Those facts are the
only thing between a re-dispatch and a wrong write.** The unlock's submit (progress dialog and background), the error
dialog's Retry, "Copy anyway", and Skip all start again from the birth props, and one that lost `extract` would copy the
archive FILE to the destination and look like it worked. So ❌ never rebuild those props field by field without it.
Pinned by `../../file-explorer/pane/dialogs/dialog-state.extract.svelte.test.ts` (each re-dispatch, with
`copyBetweenVolumes` asserted untouched after every case), `DialogManager.svelte.test.ts`, and
`TransferProgressDialog.policy.test.ts`. The queue row's Retry is the backend's (`retryFailedOperation`), which kept how
the operation started.

**One operation per archive.** Each can fail, ask for its password, or be canceled without the others.
`../../file-explorer/pane/file-operations/extract-starts.ts` splits a confirm: ONE archive goes the way of any F5 (the
progress dialog, or the background on F2); SEVERAL go straight to the background, each start awaited before the next so
the queue holds them in the picked order, with one toast for the lot. The selection goes with the FIRST that started: a
slow one after it would otherwise clear rows picked meanwhile. Starts the backend refuses are named together in one more
toast, and the rest go on. "One or several" counts what's left after the archives known to hold nothing. An MCP
`dialog_confirm` waits for one operation id, so it gets the first archive's that started and hears a refusal only when
none did.

**The dialog looks inside, and nothing waits for it** (`extract-mode.svelte.ts`). `examineArchive` runs one archive at a
time, only while this mode is up, and an answer stays for the dialog's life, so a trip to Copy and back asks nothing
twice. Enter works from the first frame: an archive nobody has looked into starts, and the backend finds out.
`ExtractSection.svelte` gives each archive a line saying what will happen, in place of Copy's size count:

- **A folder name that's taken** (`destinationExists`, asked again once the typing pauses) says it goes into the next
  free name, ❌ never which: the backend picks it when the operation gets its turn, and one queued before it may take
  the name this dialog saw free. Of two picked archives with one folder name, the later line says it too.
- **Locked, damaged, or nobody could say** still starts: the password prompt, the ordinary error dialog, or the backend
  answers. **Empty or not an archive** isn't started, and with nothing left to start the confirm button is off, with the
  reason above it.

**"Put each archive in its own folder"** (`ExtractLandingToggle.svelte`, above the junk-files row, on for every open and
❌ never remembered) is `landing`: `ownFolder` lands in a folder nothing else uses, so nothing can clash, no policy is
asked, and the remembered one is neither read nor saved. Off is `loose`: the contents go straight into the destination,
and the policy radios show. **No conflict check runs** either way: what's inside isn't known until the backend lists it,
so a clash is met by the policy, mid-run.

**It ends as an extract, not a copy** (`extract-complete-toast.ts`, off `extractedArchive`): the toast counts what came
out of the archive by its name, and the dialog says "Extracting…", "Extract canceled", and, kept open, "Extracted 3
files" (`extract` on its birth props). The queue row and the operation log still call it a copy. One that landed nothing
is `info`, and speaks from the background too, where other completions stay quiet. ❗ With no files it says "There were
no files to extract", ❌ never that the archive was empty: the completion counts files alone, so an archive of empty
folders, which did land, looks the same. A dialog the queue's Show opened has no birth props, so its toast still counts
a copy.

**The box always names a folder**, for one archive too, so switching between a single item's Copy and Extract rewrites
it (`readBoxAlike`). What describes the picked rows as they lie on disk is off here, since it would be about the archive
file: the scan preview and its tallies, the S3 cost line, and the notes on hardlinks, portable names, and extra data.

A drop of promised files (another app's, landing in a temp folder) never offers Extract: that folder goes with the first
operation that ends, under the archives still queued.

### The operation keys inside the dialog

F5, F6, ⌥F5, and, with an archive picked, ⌥F9 (`file.copy`, `file.move`, `file.compress`, `file.extract`, rebound keys
included) keep working in the open dialog (#2505, Total Commander's F5, F5). The toggle's cells show each key in their
tooltip and `aria-keyshortcuts`.

- **The active operation's key steps the box's selection**: the whole path (how it opens), the last name without its
  extension, that name with it, and round (`destination-selection.ts`). Empty and repeated steps drop out, so a folder
  or an extensionless name has two. Any other selection, or focus elsewhere in the dialog, goes to the bare name, read
  from the text as it is now. A trailing slash is skipped and makes the name a folder's; several items' box names a
  folder, whose dots never split. Unlike F2's cycle there's no extension-only step.
- **Another operation's key is the toggle** (`changeOperation`). Copy ↔ Move leaves the box alone, so the text, the
  selection, and focus stay; to or from Compress, or between one item's leaf and Extract's folder, the text is new, and
  its bare name gets selected. The free archive name arriving later keeps whichever step was selected
  (`suggested-archive-name.svelte.ts`).
- **Rename mode is a move only**: the move key steps, the others are claimed and do nothing.
- **Nothing switches the operation once a confirm is under way** (`operationIsLocked`, for the toggle too): the confirm
  awaits the box, the scan's start, or, for a queued Enter or F2, the destination check, and reads the operation after
  that.
- **Early keys run in order after the box's first focus and selection** (`operationKeys.settle()`): the ones held while
  the press waited (`queuedOperations`, `pane/DETAILS.md` § "A key typed while a file command waits"), then any pressed
  while the mount still resolves the home folder. A confirm that beats the mount settles them first, so F6, Enter always
  moves, and F6, F2 moves in the background. The scan state ignores a switch before `scan.start()`, or the mount would
  start a second walk.
- **Both roads of a key land here**: the dialog's keydown, and the native menu's accelerator through
  `#lib/commands/menu-claims.ts`, with the echo of one press dropped per operation.
- **A key that types or edits text stays the field's** when someone binds an operation to it
  (`#lib/shortcuts/text-combos.ts`: ⌘C, ⌘V, word motion, …). Outside a field it works.
- **`setSelectionRange` alone may not scroll** in WebKit, so `selectInBox` measures the text and sets `scrollLeft` for a
  name past the box's edge (verified on macOS 27.2, a 1,254 px path in a 406 px box in the dev app, 2026-12-25).

### Rename mode (F2 on a big S3 folder)

`TransferDialogPropsData.newName` turns the Move dialog into a rename confirmation (`rename/DETAILS.md` § "A rename that
copies"). The path box holds folder + new name, the Copy/Move/Compress toggle gives way to one hint line, and the volume
picker is disabled (`renameByMove` works on one volume). It is ❌ never `isSameVolumeMove`: the deep scan runs so the
dialog shows the counts, and the backend consumes the preview. The top-level conflict check is skipped
(`data-conflict-state="skipped"`; the source would clash with itself), the leaf is validated as a NAME, and the
dest-exists probe asks about the folder. Confirm splits the box (`splitPathLeaf`: a trailing slash is an empty name, ❌
never the folder's name one level up) into `destination` + `newName`, which rides to `transfer-dispatch.ts` and routes
to `renameByMove`. `retryPropsFrom` keeps it.

### Same-FS move optimization

When source and destination are on the same filesystem (checked via `metadata.dev()`), backend uses instant `rename()`.
Frontend handles this by:

- Skipping progress dialog if operation completes before render
- Showing brief success toast instead
- Still doing conflict scan upfront in dry-run mode (just `exists()` checks, ~100 ms for 10k files)

### A move that renames skips the deep scan preview

`isSameVolumeMove` (derived in `TransferDialog`, no extra prop) is true for a Move whose source and destination volume
match AND that renames in place, in one of two shapes:

- **One non-default volume** (one smb2 share, one MTP device), `!renamesCanCopy`: a server-side rename-merge.
- **The local disk** (`root` → `root`) when the backend says every holding folder shares the destination's filesystem
  (`transfer-rename-probe.svelte.ts` → `localMoveIsRename`, rule in `crates/cmdr-operations/src/rename_probe.rs`). The
  local same-filesystem engine (`move_op/same_fs.rs`) builds its tree from the sources and never reads a preview; only
  `cross_fs.rs` does. A mount under a folder is another filesystem, so a move into one copies and keeps the scan.

Either way the deep recursive scan preview, which exists only to feed the Size bar and tallies, is pure waste: it cost
30–40 s of "Verifying before move…" on a NAS, and 19 s for 200,000 files on the local disk with the move waiting on it
(#1949). Rename mode is never it (the deep scan runs so the dialog shows the counts, and the backend consumes the
preview), nor is a volume whose renames copy (S3): its move is billed server-side copying, so the dialog scans for the
counts and the S3 cost line, and confirm hands the preview id to `move_within_same_volume`, which waits it out through
`await_claimed_preview` exactly as for rename mode.

❌ Not `TransferProgressDialog`'s `isSameVolumeMove`: that one is about rollback, and keeps `root` out because a local
rename keeps real rollback (`MoveTransaction`).

**The local probe is a hint, ❌ never the engine's choice.** The backend still picks the engine per source. It's asked
of the folders HOLDING the sources (one per distinct parent, so 200,000 siblings cross IPC as one path), so a source
that is itself a mount point reads "rename" here and copies there; that engine finds no preview and walks for itself,
the fail-closed miss every walker has. Any doubt (unreadable path, timeout at 1.5 s here or 2 s in the backend, no
engine yet) answers "no", which scans as before. It's asked while both ends are `root` whatever the toggle says (a Copy
→ Move flip needs no round trip), re-asked debounced as the destination changes (the last answer stays until a newer
lands), awaited at mount BEFORE `scan.start()` (so a rename never starts a preview it would cancel), and asked afresh at
confirm, so what a confirm dispatches never rests on an answer for an older path. The backend's `local_move_start` frees
a preview it was handed anyway when the same probe says rename (`crates/cmdr-operations/src/transfer/DETAILS.md` § "A
rename never waits on a preview").

The scan-preview machinery (the listeners, `start()` / `cancelPreview()`, the toggle `$effect`, the awaitable
`scanStarted` promise) lives in **`transfer-scan-state.svelte.ts`** (`createTransferScanState`), and the conflict-check
machinery in **`transfer-conflict-check.svelte.ts`** (`createTransferConflictCheck`). `TransferDialog` instantiates both
synchronously during init (so the scan factory's internal `$effect` lands in the component's effect-tracking context,
the L3 pattern), passes its reactive inputs as getter callbacks, and reads state back through getters. The scan factory
only reacts to the `isSameVolumeMove` boolean.

- `onMount` calls `scan.start()`, which starts the deep preview only when NOT a move that renames.
- The scan factory's `$effect` keyed on `isSameVolumeMove` handles Copy/Move, destination, and probe-answer changes
  AFTER mount: becoming a rename **cancels** the in-flight preview (`cancelPreview()` evicts it without touching the
  independent conflict check); leaving it (to Copy, or a move that copies) **(re)starts** it.
- `handleConfirm` for a rename dispatches IMMEDIATELY with `previewId = null`, which the backend reads as "this
  operation has no preview" rather than as a miss, so nothing waits and nothing re-walks. Like every other path, it
  waits for the conflict check only under the `skip` policy (see below).
- The cheap top-level conflict check (decoupled from the deep preview) keeps running independently on mount, so a rename
  still surfaces "N folders will merge" and the file-policy radios.
- Tallies: the selection's own top-level counts (`fileCount` / `folderCount` from the pane); the size stays at the zero
  bytes a rename moves. The progress dialog reads with Files-only progress; the complete toast counts top-level items.
- Pinned by `TransferDialog.test.ts` § "same-volume move scan gating" and § "local move that renames in place" (one
  probe per holding folder, no scan, pane counts, `previewId = null`, a mount under a folder scans, confirm re-asks, a
  hung probe still scans).

### The clash choices stay in view

At the default window, 1080 × 720, a merge's choices have to show without scrolling, in every language: German once had
all of them below the fold. So "From" is one line with no card, the sections sit `--spacing-md` apart, and the
Synchronize folders offer comes after the choices, where a long translation may scroll. The tallest are French and
Russian, whose merge line takes two lines; they have 9 px to spare (measured over the 14 full languages in the browser
demo at 100% text size, Chromium, 2026-12-27, before the "Only some files…" row). At 125% the last choices scroll. An
added line above the choices needs that measured again; `conflict-copy.spec.ts` checks it in the running app. The folded
"Only some files…" row takes 25 px: French and Russian go from 33 px to spare to 8 (the dialog alone on a page over
stubbed IPC, Chromium, 1080 × 720, 2026-12-29).

### The remembered conflict policy

The "files already exist" radios open on `fileOperations.defaultConflictPolicy` (Settings > Behavior > Navigation & file
ops, default "Ask later" = `stop`), the Total Commander habit of setting "overwrite older" once. A person opts in
explicitly: a "Remember this choice" checkbox (with an `InfoTip`) sits right under the radios in
`TransferConflictsSection.svelte`. The rules live in `remembered-conflict-policy.ts`, keyed on where the dialog's policy
came from (`ConflictPolicySource`: `remembered`, `picked`, `preset`, or `explicit`):

- **One setting, and the box is derived from it.** It starts ticked exactly when the saved policy isn't `stop`
  (`rememberStartsTicked`). A confirm saves the selected policy when it's ticked and `stop` when it isn't, so unticking
  is how a person forgets a saved choice. Decision/why: a second boolean ("remember on/off") beside the policy could
  disagree with it; with one value, "nothing saved" and "ask later" are the same state.
- **Hidden, not disabled, on "Ask later".** Ticked or not, a confirm there saves `stop`, so there's nothing to choose.
  Gotcha: confirming on "Ask later" therefore forgets a saved choice too.
- **A plain pick is for this transfer only.** Picking a radio never changes the default without the tick. Decision/why:
  saving every confirmed pick silently would turn an "overwrite" picked once into a habit nobody chose.
- **Written on confirm, never on tick.** Copy, Move, Background, and F2 save; Cancel saves nothing, and neither does a
  confirm while the radios (so the box) are off screen. It's skipped when the outcome equals the saved value, so sparse
  persistence never pins the default (`lib/settings/DETAILS.md` § Sparse persistence), and for compress, which has no
  conflict choice. An MDM lock refuses it inside `setSetting`.
- **MCP never writes it.** A `copy` / `move`'s `onConflict` is a `preset`, taking the remembered policy's place for that
  one dialog, and a `dialog_confirm` marks its policy `explicit`, even over a person's ticked box: an agent's choice is
  not the person's habit. A person picking a radio over a preset makes it `picked`, and the box saves it as usual.
- **A remembered or preset policy goes out only while its radios are on screen** (`conflictChoiceVisible`). Still
  checking, "couldn't find out", or no clash at all: the confirm sends `stop` instead. Decision/why: a saved `overwrite`
  the person never saw would otherwise apply to a clash the upfront check missed (a listing that couldn't run, a file
  that appeared meanwhile), and confirming before the check answered would send a remembered `skip` without the names it
  needs (below). For a preset the stakes are a model's choice: an Enter while the check is pending must not send
  `overwrite` with nothing on screen. A `picked` or `explicit` policy is sent as is.
- **A remembered or preset overwriting policy says so in words.** Under the radios, `.remembered-overwrite-note`
  (warning text, icon, and a warning-colored rule on the dialog background, so it stands apart from the card's own
  warning tint) names which files it replaces, and the radio group's `aria-describedby` points at it. It's gone once the
  person picks anything, including another overwriting option, since that's no longer an unnoticed carry-over. A preset
  has its own wording: nobody saved it.

E2E specs share one app per shard, so a saved policy would leak into the next spec; the conflict-family specs reset it
through `resetRememberedConflictPolicy` (`test/e2e-playwright/conflict-helpers.ts`).

### "Skip system clutter files" (#314, #1305, #1416)

The "To" card ends with a checkbox and a link. The backend skips ONE merged set of macOS, Windows, and Linux clutter on
every OS (a stick or a share carries what every system wrote), so the label is one plain message naming two examples
(`.DS_Store`, `Thumbs.db`), the same on every OS; the setting's help text lists the whole set. The rules live in
`os-junk-files.ts`; which names match, and what a transfer then does with them (the walks, the totals, a move's husk
folders, a zip's `__MACOSX` sidecars), is the backend's: `crates/cmdr-operations/src/transfer/DETAILS.md` § "OS junk
files a transfer leaves out".

- **It starts from `fileOperations.osJunkFiles`** (`include` / `skip` / `ask`, default `ask`): ticked only on `skip`. It
  was `fileOperations.macOnlyFiles` until #1305; settings migration 11 carries a stored choice across. The link names
  that default ("Including by default", "Skipping by default"), or on `ask` offers "Don't ask again", and opens Settings
  at the row either way. A pasted move that asks (`doubt`) leaves that offer out: it would read as about the dialog's
  own question, which comes back by design.
- **The checkbox is always a one-off override**: ❌ it never writes the setting. Until the person touches it, it follows
  a default they change through the link while the dialog is open.
- **The preview walks with the same choice**, so the tallies match what the operation writes, and a flip walks again
  (`transfer-scan-state.svelte.ts`'s OS-junk `$effect`; the backend treats a preview that left out something else as a
  miss, so a flip racing the confirm costs a rescan, never wrong totals).
- **A confirm nobody saw** (skipped confirmation, a start with no dialog) sends the setting's starting state, so `ask`
  includes them (`transfer-dispatch.ts`, `defaultOsJunkFiles`). **A rename never leaves anything out**: rename mode
  shows no checkbox, and the dispatch sends `include` for any `newName`.

### "Only some files" (#707)

A folded row at the foot of the copy dialog's "To" card (`CopyFilterSection.svelte`) holds one field, in Synchronize
folders' Filter syntax through the shared `#lib/utils/name-filter.ts`; ❌ no second syntax. The state is
`copy-filter.svelte.ts`. What a filter matches (a link by its own name, `._photo.jpg` with `photo.jpg`, every folder
created regardless) is the backend's.

- **A plain copy only** (`applies`): not a move, a compress, an extract, a rename, or a copy into a zip, whose starts
  refuse a filter. The text stays while the row is away. Three places keep it off those starts: `applies` in the dialog,
  `filterOfPlainCopy` in `confirm-dialogs.svelte.ts`, and `dispatchCopy`, the one dispatch that passes it on.
- **Never remembered**: folded and empty each time. A filter left over from an earlier copy would leave files out
  unnoticed. For the same reason the folded row shows the patterns, which still apply.
- **`latest` is what the field says; `applied` follows once the typing rests** (300 ms). The scan walks for `applied`,
  and only other patterns walk again (`followOnlyFiles`, by `sameNameFilter`). The conflict check goes by `latest`: any
  change drops its answer at once, so a clash for a left-out file never shows, and its own debounce does the waiting.
- **The dialog keeps its height while a typed filter is being counted** (`hold-height.svelte.ts`). The counts and the
  clash choices go away on every change and come back, and a shrunk `growDownward` dialog returns to where it opened, so
  the field once hopped 96 px down and back at each pause (default window, a clash showing, 2026-12-30). It may still
  grow, and lets go once the walk and the clash check have both answered.
- **A confirm takes `latest`.** `confirmNow` settles the field and calls `followOnlyFiles` itself, before it awaits
  `scanStarted`: the effect would run too late, and the copy would get the preview of another filter. The backend reuses
  a preview only for the same filter, so a miss there costs a second walk, never wrong files.
- **Nothing matches** (`nothingMatches`) needs a finished walk for `latest` that found no file and left some out. It
  blocks the button, Enter and F2 (`confirmFromUser`), and an MCP confirm (`confirmNow`). Until that walk is done, Copy
  stays live. Empty folders alone left nothing out, so they still copy.
- **Counts are of what goes.** The tallies come from the filtered walk, with "N files left out" under them
  (`leftOutByFilter`, in no other count). What the pane counted covers every picked file, so with a filter the title
  names no numbers when files are picked, and `scanFileTotal` gives no total here or in the progress dialog. The queue
  row keeps naming what was picked.
- **Left out isn't skipped**, which means a file that was there already. `left-out-by-filter.ts` words it for the toast
  and the done state, and it speaks for a background copy and with completion toasts off (`saysWhatStayedOut`, and
  `saysMore` in `dialog-state.svelte.ts`). `topLevelSkipped` counts picked files the filter left out, so the toast's
  split stays right; without that breakdown it counts files alone.
- **It goes along** with a Retry (`retryPropsFrom` spreads the props) and with the Synchronize folders offer, which
  opens on the same filter.

### The confirm dispatches without waiting for the conflict check

A confirm dispatches as soon as the preview id is in hand, even with the check still running.

**Why it's safe.** The upfront conflict list is not a correctness input, it's a bulk-skip perf optimization:
`build_pre_skip_set` (`crates/cmdr-operations/src/transfer/transfer_driver/mod.rs`) returns an empty set unless
`config_resolution == Skip`, and the copy pipeline has a second independent `Skip` gate (`transfer/copy/mod.rs`).
`VolumeCopyConfig::pre_known_conflicts` says so in its own doc comment: "Ignored for other resolution modes (Stop still
prompts; Overwrite still proceeds normally)." Under the default `stop` the backend prompts per clash at runtime with
apply-to-all latching (`crates/cmdr-operations/src/conflict.rs`), and a backgrounded operation's conflict still reaches
the user through `../operation-conflict.svelte.ts`. So dispatching with `conflicts: []` costs pre-flight _information_,
never safety.

**What `skip` gives up.** Under `Skip all` the names let the backend drop the clashing sources upfront instead of
discovering each one serially through per-file `get_metadata` stats, so the progress bar reflects them immediately. A
human can't select `skip` while the check is running — the policy radios live in the
`{:else if totalConflictCount > 0 || mergeFolderCount > 0}` branch, unreachable while `isCheckingConflicts` — and a
preset waits for those radios too. Only a `dialog_confirm` naming `skip_all` can get there first, and it costs that
operation the head start.

**What still gets awaited on every path:** `scan.scanStarted`, so the backend holds the preview before an operation
names it. Dispatching sooner, the operation would find nothing to claim, fall into the backend's miss case, and re-walk
the tree CONCURRENTLY with the preview this dialog already started: the exact contention the backend's wait exists to
prevent, and worst on MTP and SMB. `DeleteDialog` awaits its own `scanStarted` for the same reason. The IPC registers
the preview and spawns the walk on a background thread (`crates/cmdr-operations/src/scan_preview.rs`), but it carries
every source path, so at 200,000 paths it took roughly 4–8 s on a busy machine (2026-12-12 QA, #1946).

**The preview id is the dialog's own.** `startScan` mints it (`crypto.randomUUID()`) and sets `previewId` BEFORE the
IPC, so the listeners match the walk's events from the first one (no recovery read after the IPC returns), and a Cancel
can free the preview by id while the start is still on its way. The backend reads a cancel that beat its start as a
tombstone, and the late start walks nothing (`ScanPreviews::register_preview`).

**Cancel, ×, and Escape stay live while a confirm is pending.** `handleCancel` sets `cancelled`, frees the preview, and
closes; the pending confirm wakes from `scanStarted`, sees `cancelled` (or `destroyed`), and dispatches NOTHING. ❌ A
cancelled confirm never dispatches: that's the data-safety line. Only `dispatched` (set right before `onConfirm`) makes
`handleCancel` a no-op and teardown keep the preview, because the operation owns it from then on. `confirmed` only stops
a second confirm and keeps the scan effects from restarting a walk.

**The honest pending state.** `confirmPending` (a `$state`, unlike the plain `confirmed`) disables the confirm buttons
and renders a decorative `<Spinner size="sm" />` next to the unchanged `confirmLabel` for however long a path does
await. The spinner carries no `label`, so it's `aria-hidden` and the button's accessible name stays exactly the label:
the pending state costs no new catalog key and no a11y assertion. Cancel is never disabled by it.

**The conflict check is stopped, not only ignored.** Each check mints an id; `reset()` (the target changed) and
`cancel()` (teardown) send `cancelConflictCheck(id)`, and the backend's check answers `cancelled` at its next leg and
stops fanning out source stats (`crates/cmdr-operations/src/conflict_checks.rs`). A closed dialog's 200k-path check used
to run on for 10.9 s beside the next one.

Pinned by `TransferDialog.test.ts` § "confirm without waiting for the conflict check": a pending check doesn't block a
`stop`-policy confirm or a same-volume move, `skip` still waits and still forwards the names, the button disables and
shows a spinner while genuinely pending, and Cancel, ×, or Escape during a pending confirm closes and dispatches
nothing.

### `data-scan-state` marker on the tallies element

`TransferDialog`'s `.scan-stats` element carries a `data-scan-state` attribute (`counting` | `done` | `skipped`) derived
from the existing `scanComplete` / `isSameVolumeMove` state — NO new wire event. It's the race-free "counting done"
signal E2E uses: the shared `expectDialogCounters(tauriPage, …)` helper polls it to a terminal state before asserting
the counter line, so an assertion never fires against a partial in-flight tally.

- `done` → the deep scan finished; the tallies are final. `done` wins over `skipped` (a same-volume COPY still scans).
- `skipped` → no deep scan runs (the move renames in place, zero bytes), so the file and folder tallies show the
  selection's own top-level counts and the size cell HIDES: "0 bytes" would be a number nothing measured (umbrella
  #1946's honest-progress rule). The helper only accepts this state when the caller opts in with `allowSkipped`, and
  reads a missing size as `bytes: null`; it finds each cell by `data-stat` (`size`, `files`, `folders`), ❌ never by
  position.
- `counting` → a scan is in flight or about to start on mount.
- `unavailable` → the scan stopped without an answer. The tallies stay on screen as a FLOOR, with the notice below
  saying so; see "When the dialog can't find out".

Pinned by `TransferDialog.test.ts` § "data-scan-state marker" (counting → done, the skipped fast path, and the counting
→ skipped toggle), and `TransferDialog.unavailable.test.ts` for `unavailable`.

### Conflict-check indicator

The conflict check uses a reserved spinner slot beside the file count. It appears only after the actual check has run
for 100 ms, clears immediately on completion or target changes, and never adds a row or shifts the count. The existing
checking message labels the spinner for assistive technology and, as its tooltip, for a sighted person wondering what it
waits on; the shared spinner honors reduced motion. The debounce before a check starts does not count toward the delay.

### `data-conflict-state` marker on the dialog body

The sibling marker for the OTHER async settle in this dialog: the top-level conflict check
(`transfer-conflict-check.svelte.ts`). `.dialog-body` carries `data-conflict-state` (`checking` | `done` | `skipped` |
`unknown`), derived from that factory's status — again no new wire event.

- `done` → the check RAN, and the conflicts section below it is final.
- `unknown` → the check couldn't run, so nothing is known about the destination. ⚠️ A failure used to land in `done`
  with an empty conflict list, which is byte-identical to a clean destination; see "When the dialog can't find out".
- `skipped` → compress makes ONE new file, so the multi-file check never runs; the dest-exists affordance answers
  instead.
- `checking` → the dest listing is in flight, or about to start on mount.

**It lives on the BODY, not on the conflicts section, because there IS no conflicts section when the check comes back
clean.** That asymmetry is the whole point: `waitForConflictPolicy` can only ever observe the conflict outcome, so a
test that legitimately accepts both (`conflict-edge-cases.spec.ts` › `directory-over-file`) has nothing to poll and
reaches for a fixed `sleep`. `waitForConflictCheck` in `conflict-helpers.ts` polls this marker instead.

### The box shows text, `editedPath` is the address

The box is a `DestinationBox` (`destination-box.svelte.ts`). The `<input>` binds `box.text`, the SHOWN form of the
address it was last set from (`withoutEscapes`, every escape as U+FFFD; `apps/desktop/src/lib/path/DETAILS.md` § "The
escape"): an input would draw an escape's raw glyph, and the Linux catch-all reads field values. `editedPath`, which
every logic read takes, is `box.path`: the BACKEND's reading of the text (`edited_destination`, over
`cmdr_fs::app_path::edited_address`, the one door rename shares; Decision/Why: smart backend, thin frontend, and only
the backend can tell a kept escape from a pasted escape-range character). Name by name, a name at a place the prefill
holds one keeps what the person left of it (`AppNameBuf::from_edit`), a leaf equal to a source's shown name takes the
source's own, and every name past the prefill's reads as typed. So an untouched box sends the exact prefill, an edited
leaf keeps the folder's address, a retargeted folder keeps the file's own name (copying `caf\xe9.txt` never lands as
`caf\u{FFFD}.txt`), and an extension-only edit keeps the byte. The box asks from an `$effect` on every edit; until the
answer for what's in it now lands, `path` is the text itself (what it is whenever no escape is involved), and a confirm
waits for it (`box.whenSettled()`), so an Enter right after a keystroke sends what the person meant. Pinned by
`crates/cmdr-fs/src/app_path/edit_test.rs` and `TransferDialog.targets.test.ts`'s "confirms the backend's reading of the
box".

- ❗ Every site that sets the box goes through `box.set(address)` (the initial path, an operation change, the compress
  suffix, the root echo, `~`, the volume picker), ❌ never `displayPath`: its pick and S3-account removal would change
  the path.

### Destination path: home shortcut, long-form display, and "will be created" warning

The destination box (`editedPath`) accepts the home shortcut as well as absolute paths: `validateDirectoryPath` passes a
leading `/`, a bare `~`, or `~/…`. `~` is the app's internal stand-in for the home dir; the backend expands it on
execution (`copy_between_volumes`/`move_between_volumes` expand a leading `~` for a destination volume with a local path
via `crates/cmdr-operations/src/routing.rs::resolve_dest_path`, which the write-access probe below anchors through too).

Two niceties on top:

- **Home shows as its long form.** On mount the dialog resolves the home folder (`getHomeFolder`, the backend's app-path
  spelling) and, when `editedPath` is exactly `~` (the destination pane sitting at home root), replaces it with the
  absolute path (`/Users/me`) — a bare `~` in the box reads as a glitch. A `~/sub` path keeps its short form; only the
  exact-home case expands. Done before the scan and conflict check so they run against the absolute path.
  - **Gotcha**: the home folder comes from the BACKEND as an app path, ❌ never Tauri's `homeDir()`: on Windows that
    answers the native `C:\Users\…`, which the app-path grammar can't read, so `resolveTransferFilename` named no leaf
    for any `~/…` target and the dialog refused every local copy with "Filename can't be empty" (#1292, verified on
    Windows 10 22H2 build 19045, 2026-11-19).
- **Yellow "this folder will be created" warning.** A debounced (`createDebounce`, 300 ms) `destinationExists` probe of
  the resolved destination flips `targetMissing`. When the path is structurally valid (no red `pathError`) but the
  folder doesn't exist, the field takes `TextInput`'s `warning` state (a yellow border and ring) and a yellow message
  line (`.path-warning`, keys `targetWillBeCreated{Copy,Move}`). The red error always wins — the two never show at once.
  A timeout is inconclusive (hung mount), so it stays quiet rather than over-promising. A monotonic `existsCheckSeq`
  drops a stale probe that lands after a newer keystroke. **The probe counts a look-alike** (`destinationExists`, ❌ not
  `pathExistsChecked`): a folder the share holds in another Unicode spelling (`fotók` composed vs decomposed) is where
  the copy merges, so "will be created" would lie, and compress's overwrite warning (below) must show for an archive
  it's about to replace in place. It costs one listing of the parent, only for a non-ASCII name that missed on a
  byte-exact volume; a listing that fails reads as "couldn't tell". Backend:
  `apps/desktop/src-tauri/src/commands/file_system/path_checks.rs`.
- **Red "nothing can go here" notice.** The same debounced probe also asks `destinationWriteAccess` (the
  `destination_write_access` command: `Volume::write_access_at` on the resolved folder, 2 s, `unknown` for an
  unregistered volume). A definite `unwritable` shows a red line under the box (`#transfer-path-refusal`, keys
  `destinationReadOnly` / `destinationNoPermission` / `destinationNotWritable`, one per reason the backend could tell
  apart) and suppresses the yellow "will be created" warning, which would be a promise the transfer can't keep. The
  structural red error still wins. While it shows, Confirm is disabled and Enter does nothing (`confirmFromUser`), the
  way a path error disables them, with the notice as the reason. Decision/Why: the transfer asks the same question
  before it writes and refuses with the typed `destination_not_writable` error anyway, so an enabled button led only to
  that refusal in an extra dialog. ❗ The gate sits in `confirmFromUser`, ❌ never `handleConfirm`: an MCP confirm goes
  through `handleConfirm` and meets the backend's typed refusal, where a refused confirm would leave its round trip
  waiting. `unknown` shows nothing and blocks nothing. A `queuedKey` Enter or F2 (typed while F5/F6 waited,
  `pane/DETAILS.md` § "A key typed while a file command waits") awaits the probe's first answer (`whenAnswered`) before
  it reaches `confirmFromUser`, so the notice stops it too. The phone case this exists for: copying onto a Pixel's `/`
  surfaced only after confirm, as "Not enough space".
- **Yellow "this path repeats the place's folder" warning (#164).** The same debounced probe asks `destinationRootEcho`
  (the `destination_root_echo` command over `cmdr_fs::volume::root_echo`, whose rule and why live in
  `crates/cmdr-fs/DETAILS.md` § "`root_anchored`"). On a place rooted at a server folder, `/srv/data/photos` reads two
  ways, so `#transfer-path-root-echo` names where it goes (`/srv/data/srv/data/photos`) and offers `/photos` behind a
  "Use shorter path" button. ❌ Nothing rewrites the box on its own, and Enter sends what the box says: the doubled
  folder can be real. It shows for a prefilled path too, and outranks "will be created" (usually also true of the
  doubled folder); red errors and the refusal outrank it.

Backend counterpart: every transfer path creates a missing destination (and ancestors) before transferring — the local
copy/move paths via `ensure_destination_dir` (`crates/cmdr-operations/src/validation.rs`), and the cross-volume +
same-volume-rename pipelines via `Volume::create_directory_all` (recursive mkdir on the dest volume, works on local,
SMB, MTP, in-memory). So the warning is honest for EVERY destination type, which is why it's no longer gated to local
destinations (there's no `isLocalDestination` check — `showTargetWarning` keys only off `targetMissing` + no
`pathError`).

### The clash prompt names the folder, not just the file

`TransferConflictDialog` leads with the destination's basename, and under it, quietly, the folder that file sits in
(`containingFolder`, `transfer-dialog-utils.ts`). A bare name answers "what" and not "which", and a copy of a deep tree
raises one prompt per clash: a QA pass over 1,600 folders that each held an `f001` got 1,600 questions that read
identically.

- **The folder, not the whole path.** The name stays the headline, because it is what the buttons act on. A dialog
  leading with a deep absolute path buries that.
- **Mid-truncated toward its tail** (`useShortenMiddle`, `preferBreakAt: '/'`, `startRatio: 0.3`), because the deepest
  segments are the ones that differ, and the house tooltip carries the whole path on hover. Same treatment and same
  parameters as the scan phase's "From:" line and the search results' current path, so paths in tight space behave one
  way across the app.
- **The DESTINATION's folder**, which is where the file that would be overwritten lives and what every button acts on.
- **`null` rather than a guess** for a path that can't yield a parent (relative, `~`-rooted). Backend paths are absolute
  or virtual-volume URLs, so that is a bug elsewhere, and the prompt shows the name alone rather than inventing a
  folder.
- **A look-alike clash says so** (`destinationIsLookAlike`: the destination holds the name in another Unicode spelling,
  `café` composed vs decomposed). A quiet line under the folder (`lookAlikeHint`) explains that the names look the same
  but the server spells them differently and that Overwrite replaces the one that's there. The headline is already the
  stored entry's own spelling, which is the one Overwrite replaces and keeps, so nothing else changes; the incoming
  spelling prints identically and isn't shown. Backend side: `crates/cmdr-operations/src/transfer/volume/DETAILS.md` §
  "Look-alike names and new-name spelling".

### What helps decide a clash

Two things on `TransferConflictDialog` answer nothing and leave the prompt up:

- **`ConflictCompareLine`**, with the size and date rows because it's a fact about the two files: "Comparing contents…"
  with a bar, then whether they hold the same bytes, or which one couldn't be read and "Try again". Equal bytes under
  different tags or other metadata say so, with an info icon: ❌ never the green check, which says skipping leaves
  nothing behind. A plain "Same contents" claims nothing about metadata Cmdr couldn't read. The engine compares by
  itself, and only when the clash says `comparing`, so the line has its height from the first frame and nothing below it
  moves. A verdict goes to a live region; the bar carries the comparing text. State: `../operation-session/DETAILS.md` §
  "A clash's comparison".
- **"Show differences…" (V)**, in the button grid over a divider of its own, whenever the clash carries
  `compareVolumes`. It opens the compare window (`#lib/file-compare/open-compare.ts`) with the existing file on the left
  and the incoming one on the right. It's a grid cell like the answers, so it takes their size, but ❌ not inside
  `.conflict-buttons`, which holds answers only.

A control that unmounts with the focus on it ("Try again" does) drops focus on `<body>`, where no letter key is heard,
so the line calls `reclaimFocus` after every change of state. Pinned by `TransferConflictDialog.compare.svelte.test.ts`.

### The clash prompt and the error dialog answer by letter

Every button of `TransferConflictDialog` and `TransferErrorDialog` has a fixed bare letter, shown in a chip inside it,
with Enter as the safe answer (Skip, Close). The progress dialog forwards its keydowns to the conflict body's exported
`handleKeydown`, and the body takes focus back when the swap from the progress body dropped it. Key map, guards, and the
"typing elsewhere" decision: `../DETAILS.md` § "Letter keys on decision prompts".

### Index conversion for ".." entry

When the directory has a parent entry shown at index 0, frontend indices are offset by +1 from backend:

- Frontend `[0, 1, 2, 3]` with `hasParent=true` → Backend `[-1, 0, 1, 2]` → filtered to `[0, 1, 2]`
- Index 0 with `hasParent=true` is always the ".." entry (backend index `-1`, invalid)
- `toBackendCursorIndex(0, true)` returns `null` to signal no-op

## Names that won't work on Windows

A copy to a Mac's exFAT stick or to a share takes `12:30.txt` and `CON`, but Windows (and, for a stick's stand-ins,
Linux) won't read them as typed (`crates/cmdr-fs/DETAILS.md` § "Name rules"). The dialog says so before any byte moves,
in yellow under the path box, ❌ never blocking Confirm:

- **The scan counts, the destination decides.** The transfer's scan counts the names Windows can't use per class,
  destination-blind (`ScanPreviewCompleteEvent.namePortability`, kept by `transfer-scan-state.svelte.ts`).
  `transfer-dest-name-rules.svelte.ts` asks `getNameRules` for the typed destination (debounced, latest wins), and
  `namePortabilitySummary` (`transfer-name-portability.ts`) counts only the classes that destination WARNS about. A
  class it refuses (a Linux driver's `:`) stays the landing's per-item refused-name prompt; a POSIX destination says
  nothing.
- **The one name the dialog names** (rename mode's new name, a compress's zip, a single item's leaf) is checked against
  the same rules: a refusal is the red path error, a warning a yellow line.
- **Before the rules answer**, POSIX's apply (no warning), and a typed path is held to this OS's limits.

**The box's own spaces go, the item's don't** (`trimmedTarget`): text around the path is trimmed, but a trailing space
the single item's own name ends in stays. Trimmed too, an untouched box landed `spaced ` as `spaced`, another file's
name (#1842).

## Extra data that won't go along

On Windows, a FAT or exFAT stick holds files' own bytes alone, so the alternate data streams other apps keep with them
don't arrive (#1841). Nor do they on a server, a phone, or a bucket, where Cmdr doesn't send them (#2321), so no text
here says that the destination can't store them (why a line and not a question:
`crates/cmdr-operations/src/transfer/DETAILS.md` § "Extra data streams"). `transfer-left-behind-streams.svelte.ts` asks
`findStreamLeftBehind` once the scan is done, and again as the typed destination settles; a yellow line under the path
box names one such item, with a move's own ending, since a move loses the data. ❌ Never blocks Confirm, and ❌ never
waits: a person faster than the answer hears it from the completion toast. It asks nothing on macOS and Linux, in rename
mode, or for a compress.

**A move tells the backend whether the person had seen the line** (`warnedOfLostStreams`, #2325), and without that word
the backend keeps every original that would lose something. The line counts once it has been on screen for a second
without a break (`createNoticedLine`), in a move's own words: an Enter already on its way when the line comes up
confirmed nothing about it. `TransferDialog` takes it at the PRESS and sends the word only if the same warning still
stands at the dispatch: a line that shows up while the confirm waits warned nobody, and neither did one about another
drive. ❗ Everything else is "not warned", so it has no opt-out to forget: "Skip confirmation", a paste, a drag, an MCP
`dialog_confirm` (a tool pressed, nobody read it), and a Retry (`retryPropsFrom` drops it). Pinned by
`TransferDialog.left-behind-streams.test.ts`.

## When the dialog can't find out

Both pre-confirm questions reach a volume that can stop answering, and each has a settled shape for "I couldn't".

**The size scan.** `transfer-scan-state.svelte.ts` records `scanFailure = { timedOut }` from `scan-preview-error`
(`timedOut` is the backend watchdog's typed flag, ❌ never read off the message). The dialog keeps the tallies — they're
a real floor, and blanking them would claim the source is empty — adds a warning-toned line saying either that the
source isn't responding or that the measurement couldn't finish, and offers **Try again**, which frees the dead preview
and walks again (`scan.retry()` = `cancelPreview()` + `startScan()`, so the retry can't adopt the old scan's events).

**Retry, and NOT "proceed without a scan", is the affordance offered.** Proceeding is already possible: the confirm
button stays live throughout, because the preview only feeds this Size line and a cache the operation can rebuild
itself. A second button for something the primary button already does would be noise. What the user can't do without
help is ask again after plugging the network back in.

**A source no volume answers for is refused, with neither Retry nor Confirm.** A phone unplugged under a search-results
pane leaves a non-local volume id nothing registers. `start_scan_preview` refuses it with a typed `ScanPreviewRefusal`
(`SourceNotConnected`) instead of walking `adb://…` on the Mac, and the wrapper hands it back as `{ refusal }`, which
the scan state keeps as `sourceRefusal`. The dialog reads `unavailable`, says the phone or server isn't connected any
more, and disables Confirm (Enter too): retrying or proceeding can only fail until it's back. A confirm that beats the
refusal (MCP `dialog_confirm`) reaches the backend, which answers `source_no_longer_connected` and its own error dialog.
The delete dialog treats the refusal like a walk that stopped. Pinned by `TransferDialog.unavailable.test.ts` § "a
source no volume answers for".

**The conflict check.** `transfer-conflict-check.svelte.ts` carries a `status` of `idle` / `checking` / `answered` /
`unknown` (a bounded `withTimeout` at 35 s over the IPC, just above the backend's own 30 s budget, catches a call that
never returns at all). `unknown` renders its own line, because rendering nothing is what a genuinely clean destination
renders, and the user is about to decide what happens to their files on the strength of it. Because that line is on
screen, a volume that couldn't answer (a rejection or the timeout) logs at warn; only a throw while reading an answer
the volume DID give logs at error, since that one is our defect. At error level, every slow or disconnected volume filed
an error report (ERR-J9BKB, ERR-F7N2B, ERR-YKADZ).

**A wedged SOURCE no longer costs the whole answer.** The 30 s backend budget covers both legs, but the optional
source-stat leg is capped at a third of it, so a source that never answers still leaves the mandatory destination scan
two thirds of the budget. The check then comes back with a real verdict built on the FE's own name-only
`sourceIsDirectory` values, rather than `unknown`. Only a destination that can't be read reaches `unknown` now.

**Why an unknown check is still safe to transfer on.** The pre-flight names feed `pre_known_conflicts`, which the
backend reads under `Skip` alone as a bulk-skip PERF hint (`build_pre_skip_set`); every clash is still detected and
arbitrated at write time. An unknown check contributes no names, so nothing is pre-skipped, and the policy radios never
render for it — leaving the default `stop`, which prompts per clash. ❌ Don't "helpfully" default an unknown check to a
non-prompting policy: that would turn "nobody looked" into a silent overwrite.

## What the error dialog says when a drive was pulled

`device_disconnected` is the one write error whose copy is about WHERE THE USER'S FILES ARE, not about what went wrong,
because it's read by someone who has just pulled a stick mid-transfer and is worried. Three facts in order: which drive
went, how far the transfer got, and what's where now.

The backend supplies both: `error.side` (`DisconnectedSide`: role, volume id, the volume's name, and the counterpart
volume's name) and `WriteErrorEvent.progressAtStop` (files and bytes done, plus a move's `sourcesRemoved` /
`sourcesLeft`). ❗ Every one of those is captured when the transfer STARTS — the volume list has already dropped an
unmounted volume by the time this renders, so ❌ nothing here looks a name up or infers a side from a path.

`progressAtStop` rides on the EVENT, not on the error, so it travels as its own argument: `transfer-progress-state` →
`onError(error, progressAtStop)` → `dialog-state.openTransferError` → `TransferErrorPropsData` → `TransferErrorDialog` →
`FallbackErrorContent` → `getUserFriendlyMessage(error, op, progressAtStop)`. A surface that kept only the error (a
retained failure in the queue, `queue/failure-reason.ts`) passes nothing and gets the sentence that needs no counts,
which is why the sided keys fall back rather than rendering "0 of 0 files".

Four sided sentences (`errors.write.deviceDisconnected.sided.<role>.<copy|move>`) plus the plain per-op ones for a
backend session that dropped with no typed side (MTP, SMB). The move-to-the-drive sentence carries no counts on purpose:
a move that stops keeps every original, so there is no partial state to report. `move_not_confirmed` is its neighbour:
the move's closing flush couldn't prove the copies were on disk, so every original stayed put, and the copy says exactly
that.

## What it says when a server's connection was lost

`server_connection_lost` is the backend's outage verdict (`crates/cmdr-operations/src/transfer/DETAILS.md` § "Waiting
out a volume that went away"): an operation on a server (SMB, SFTP, WebDAV, S3) waited for it and gave up, or couldn't
wait at all. The connection is the cause, so the title names the server ("Lost the connection to {volumeName}") and the
file is context, by its last path segment (the full path is in the technical details). `gaveUpAfterSecs` picks the
sentence: a number words the wait through `formatDuration`, `null` (a sign-in needed, or a link that kept dropping) says
the connection dropped. The verb comes from the operation type, never the error: copy, move, delete, compress, and an
archive edit each have one (`transfer-error-volume-gone.ts`). Retry stays on, for once the server is back. ❌ Nothing
here infers "server" from a path: a phone or a local drive never gets this variant and keeps `device_disconnected`.

Two neighbors of the outage verdict, both `needs_action`: `changed_while_disconnected` (only a delete builds it: when
the share came back, a file no longer matched what the walk listed, so the delete left it and stopped;
`transfer-error-volume-gone.ts`) and `landing_not_recorded` (Cmdr refused to clear the way because its note of the
replace couldn't be saved, so the file stays; `transfer-error-messages.ts`).

## Copy anyway

`insufficient_space` is a question, not a verdict: its `required` is an upper bound (files already at the destination
can make a copy need less, and the backend only looks at them on a local disk), so the copy is worded "may not have
enough space" and the error dialog offers **Copy anyway** beside Retry and Close (Retry, because freeing up space is
what the suggestion asks for, and then the same copy is the way out; `destination_full` offers Retry for the same
reason, in the dialog and on a retained queue row). The click runs `dialog-state.handleTransferErrorCopyAnyway`, which
starts the failed copy's birth context again (`retryPropsFrom`, fresh preview, same conflict policy) with
`spaceShortfall: 'proceed'`, settling the failed one like a close. The field rides `TransferProgressPropsData` →
`TransferProgressDialog` → `TransferDispatchConfig` → `copyBetweenVolumes`, and the backend then skips its free-space
check (`SpaceShortfall` in `crates/cmdr-operations/DETAILS.md` § "The free-space pre-flight"). A destination that really
fills up still stops the copy, as `destination_full`.

Close stays primary, so Enter takes the safe way out. The button appears only for a `copy` with a birth context: an
adopted operation (queue window) and a retained failure have nothing to start again, and the suggestion text never names
the button for that reason. A plain Retry of a refused copy asks about space again; one of a copy already started anyway
keeps `proceed`. An MCP-started copy surfaces the same refusal to the agent, and only the person's click goes ahead.
Pinned by `TransferErrorDialog.typed.test.ts`, `DialogManager.svelte.test.ts`, and
`dialog-state.failure-handover.svelte.test.ts`.

## Folders that may be links

`folders_may_be_links` is a question too, for a delete, move, or overwrite on a mounted share where nobody could tell
links from folders (`crates/cmdr-operations/DETAILS.md` § "Links a share hides"). Nothing was removed. `why` picks the
text and the buttons:

- Switched off, for the share or for all: "Turn on direct connection", and no way to go on.
- Anything else: "Go on anyway", which starts the same operation with `acceptHiddenLinks: true`, and "Connect directly"
  unless the server itself gave the answer (`serverTooOld`, `sameFolder`), which connecting won't change.
- `sameFolder` has words of its own: it names the two folders the server lists as one, and how to keep the files.

Connecting runs `connectDirectly`; once connected, the dialog the person had confirmed opens again as it was (`askedIn`
on the birth context). A start no dialog asked about (a paste) starts again. Cancel is the safe answer (Enter). An agent
gets the same words back as its answer (`transfer-dispatch.ts`'s `whyForAgent`).

`link_on_mount` is no question: Cmdr knows the item is a link, and that the mount would act on what it leads to, so both
stay. It names the link and offers the same button, ❌ never "Go on anyway". A rename says it under its field
(`mutation-error-messages.ts`).

`link_acts_on_target` is the same link where no connection does better (Samba 4.20 and 4.21): only the server itself can
change it, so there's no button but Retry, for after the person did.

`link_leads_back` names a link that leads back up its own path, its folder, and where it leads. Only the server can
remove it, so Retry is for once somebody did.

## Gotchas

- **Always use batch IPC for selection lookups.** `get_selection_snapshot` (paths and counts), `get_selection_entries`
  (full `FileEntry` objects), and `get_delete_selection` (F8: paths, counts, and only the dialog's preview rows whole)
  fetch all selected items in a single IPC call, and only while the rows are the revision the pane applied
  (`pane/DETAILS.md` § Compare directories). Never loop over `getFileAt` per-index; with 50k selected files, per-file
  IPC takes 5-10 seconds. Batch calls take ~1 ms regardless of count.
- **MTP move is interleaved copy + delete per file.** Moves involving MTP volumes copy and then delete each file
  individually (not copy-all-then-delete-all). Minimizes duplicates on partial failure: if it fails mid-way, only the
  current file exists in both places. The progress UI shows three stages (Scanning → Copying → Removing source). If copy
  succeeds but delete fails, the user keeps files in both places (safer than losing data).
- **Whether Rollback works is the OPERATION's answer, never the volume ids'.** A cross-volume move can't be reversed at
  all (the driver treats `RollingBack` exactly like `Stopped` and reports `rolled_back: false`) and looks, from the
  props, exactly like a perfectly reversible transfer. So both this dialog's footers read `rollbackSupport` off the
  registry snapshot, the same verdict the queue window reads. The props-only same-volume-move rule stands beside it for
  the frames before the first snapshot lands. See `crates/cmdr-operations/DETAILS.md` § "Rollback availability".
- **Dry-run conflict sampling.** If >200 conflicts, `DryRunResult.conflicts` contains a random sample. Check
  `conflictsSampled: true` and `conflictsTotal` for the exact count.
- **Progress dialog edge case.** Same-FS move completes so fast that the complete event may fire before the dialog
  mounts. Handle by checking operation status on mount and showing toast if already done.
- **Source pane refresh.** Move operations must refresh **both** panes post-completion (source files disappeared). Copy
  only refreshes destination.
- **Rollback / Cancel buttons disable during settle window.** `TransferProgressDialog` holds open for
  `MIN_DISPLAY_MS = 400 ms` after `write-complete` so the user can read the final state. During that window, both Cancel
  and Rollback buttons must be disabled (`disabled={isCancelling || operationSettled}`); a click here hits a backend
  whose operation state was already removed, so it's a no-op but briefly flashes "Rolling back..." giving false
  feedback. `operationSettled` reads the session's `settled`, which flips the moment a terminal event lands.
- **`write-cancelled` carries what the REVERSAL managed, not a boolean.** `event.rollback` is a `CancelRollback`: a
  three-state `outcome` (`notRolledBack` / `rolledBack` / `partiallyRolledBack`), how many items came back, and what the
  reversal left behind grouped by reason with one example name each. A reversal leaves things behind on purpose — it
  refuses to delete a destination something else changed since the transfer wrote it (BE doc:
  `crates/cmdr-operations/src/transfer/DETAILS.md` § "What a reversal does with that identity"). § "What a cancelled
  transfer's reversal says afterwards" is what turns it into a sentence.
- **Cancel close is two-condition: `write-cancelled` + `write-settled`.** When the user clicks Cancel (without
  rollback), `TransferProgressDialog` does NOT close immediately. It keeps the "Canceling…" label up until both events
  have arrived for this `operationId`, then applies the existing `MIN_DISPLAY_MS` floor and closes via
  `onCancelled(filesProcessed)`. After 200 ms of waiting, the label gains a clarifying tail: "Canceling… (cleaning up)",
  whatever the volume. The BE-side contract — settle fires after a fully-torn-down spawn task, even on panic — lives in
  the BE doc § "Settle contract". Race protection comes free from reading state rather than events: the view closes when
  the session reports BOTH an outcome of `cancelled` and `settleEventReceived`, whichever order they land in. Complete /
  error paths are unchanged: they still close on the existing `MIN_DISPLAY_MS` gate without waiting for settle. The wait
  is never the only exit: `progress.dismiss()` backs a Close button that leaves at once, and the last-resort
  `CANCEL_SETTLE_FALLBACK_MS` (20 s) sits above the backend's 15 s `CANCEL_DRAIN_DEADLINE`, so the automatic path can't
  report `0 files` before the real count lands. A settle disarms that timer, so a `write-settled` with NO terminal event
  before it gets its own exit: after `SETTLED_WITHOUT_ENDING_GRACE_MS` (1 s, for a trailing event's delivery lag) the
  view asks the operation log how the operation ended (`getOperationLogDetail`, readable from `write-settled` on) and
  logs a warning with the answer. `done` closes as the completion it was, with the journal's `itemsDone` and
  `bytesTotal`; anything else, or no journal row (the operation log off), takes the neutral `onCancelled` close. ❌
  Never read a settle without a terminal event as a cancel: a finished move would run the cancel tail (re-select the
  moved rows) over the panes. It once happened as a backend contract breach (a cancel at a clash prompt went out as
  `Failed(Cancelled)` and emitted nothing, cmdr-reports #48), and once as a frontend one (an ambient session took the
  `write-complete`, `../operation-session/DETAILS.md` § "How an operation ended"). Why the cancel wait matters: the
  original incident was an MTP delete cancel followed by an immediate second F8 — the device was still mid-teardown, the
  second op queued behind the 17 s tail, hit the 30 s op timeout, and wedged the USB session.
- **Scan preview reuse, and who waits for it.** `TransferDialog` starts a scan preview on mount. If the user confirms
  before the scan finishes, the scan keeps running (`TransferDialog` sets `confirmed = true` and skips cancellation in
  `onDestroy`), and `TransferProgressDialog` dispatches the operation IMMEDIATELY. The wait lives in the backend: the
  operation claims that `previewId` at registration and its own task parks on it before writing anything
  (`crates/cmdr-operations/src/scan_bridge.rs`). That is what gives a still-scanning transfer an `operationId`, a queue
  row, Background, and a place in the quit gate from the first frame. The dialog renders the scan phase from ordinary
  `write-progress` in `phase: 'scanning'`, which the backend forwards from the claimed preview under the operation's id,
  so one branch feeds both the preview and the backend's own foolproof re-scan. ❌ The dialog must never cancel the
  preview on teardown: the operation owns it, and a viewer detaching is not a cancel. The scan-error and scan-cancelled
  listeners also flip `started = true` as a terminal signal, so a late `scan-preview-complete` event can't dispatch an
  operation after we've errored or cancelled.
- **A `transfer-scan-state` start can be overtaken before it's under way.** An MCP `dialog_confirm` unmounts the dialog,
  or the Copy/Move toggle lands on a same-volume move and `cancelPreview()` resets the scan, while the listeners are
  still registering. `startScan` reads its getters before the first await, and each start carries a generation that the
  next start and `cancelPreview()` bump. An overtaken start keeps no listener, starts nothing, and frees a preview whose
  id lands late, so it can't write that id over the reset or over the scan a toggle back to Copy started.
  `../DETAILS.md` § "A dialog's async start can outlive it".

## What a cancelled transfer's reversal says afterwards

`cancel-rollback-toast.ts` reads `event.rollback` and raises the toast the user reads a second after the progress dialog
closes. `readCancelRollback` is pure and returns the already-localized lines; `raiseCancelRollbackToast` is the only
impure half. `CancelRollbackToastContent.svelte` stacks them: a headline, the expectation-setting line, one bullet per
typed reason, then any recovered-original paths and staged scratch.

**Why this exists at all.** The in-flight reversal's bar DRAINS, and every item it walks past advances it, so it always
lands on zero (BE doc: `crates/cmdr-operations/src/transfer/DETAILS.md`). Zero therefore means "this reversal is
finished", not "everything came off the disk" — and without a summary, a bar hitting zero on a reversal that
deliberately left four files behind is a lie the user has no way to catch. The bar completing and the summary telling
the truth are ONE design, not two features: a bar stranded at 94% reads as a crash, and a user who thinks the app
crashed never reads the line that would have explained things.

**Raised here, not by the parent.** The completion toast is composed up in `pane/dialogs/dialog-state.svelte.ts` because
it needs birth context (the selection's file/folder split) that only the parent holds. This one needs nothing but the
event, and raising it where the event lands means the started arm and the ADOPTED arm both get it without
`onCancelled`'s signature having to carry a report the parent would only pass through.

**Two deliberate silences.** `notRolledBack` says nothing: everything the transfer wrote is still where it landed, which
is exactly what a plain Cancel asks for and what stopping a reversal before its first item leaves. A clean reversal with
`reversed === 0` says nothing either — the transfer had written nothing to undo, and "Removed 0 items" is noise.

**Both silences break on a field, never on `outcome`.** `stagedLeftovers` breaks them because `outcome` answers for the
LEDGER alone, and Cmdr's own scratch can outlive a perfect reversal. `originalsStillInPlace` breaks the first one for
the same reason and is the sharper case: a cross-filesystem move stopped on its last step (deleting the originals, after
every file has already arrived) has some of the user's originals gone for good and no reversal coming for them, yet its
`outcome` is a truthful `notRolledBack`. Silence there tells a user who pressed Rollback that nothing happened. So
`moveStopped` says how many files moved, how many are still in their old place, and that the copies stay. Where nobody
counted files (a move out of a zip), `moveAlreadyLanded` says that Cmdr stopped before all the originals were gone, that
everything it moved is at the destination and staying there, and how many originals are still in the folder the move
started from ("in whole or in part": the stop can land halfway through a folder). A rest that was still counting, or
waiting in the queue, names no number at all (`moveRestStoppedUncounted`). ❌ It never says "while removing the
originals": a move between volumes removes them in batches while it still copies, and most cancels land in the copying,
where the count includes what it never got to. A move into a zip says the same once the zip is written — at `info`,
because nothing went wrong, and claiming no undo, because none is coming. The removal clause earns its length: without
it the user has to infer from a bare count that some originals went, which is the one fact they can't check by looking
at the toast. Why the backend spends a field on this instead of an outcome:
`crates/cmdr-operations/src/transfer/DETAILS.md` § "A stop in the source sweep says where the files are".

`recovered` breaks both silences too. It names each original that an Overwrite displaced and the exact ` (recovered)`
path where Cmdr preserved it when its old name stayed occupied, and what a synchronize run kept of a type replacement
(`kept-aside-lines.ts` words each by its reason, for the completion toast's `keptAside` too). This is data the user can
find, not a reversal skip and not Cmdr scratch, so it gets its own bullet list, exact full paths, the longer timeout,
and `info` level. A recovered entry also downgrades clean-completion wording and colour: `rolledBack` answers for the
ledger, not whether every displaced original reclaimed its name.

**How a stopped reversal is told apart from a skipping one**, with no extra field on the wire: a full pass that skipped
nothing lands `rolledBack`, so `partiallyRolledBack` with an EMPTY `skips` can only be a reversal the user stopped, and
it gets its own wording. When a stop DOES carry skip groups the partial wording covers it, because every line that
wording prints is true either way and none of them claims the ledger was walked to the end. ❌ Don't "fix" this with a
`stoppedEarly` flag on the event: the wire already answers the question, and the partial wording is written so it can't
overclaim.

**The verb comes off the EVENT's operation type, never a view's config.** Only a same-volume move carries items home;
every other in-flight reversal deletes what the transfer wrote, and a cross-drive move can't be reversed at all
(`notRolledBack`, so it never picks a verb — its own line is `moveStopped`, or `moveAlreadyLanded`). A dialog that
ADOPTED a running operation was handed no birth context, so its config's operation type is inert there — reading it
would word a move's reversal as a delete on exactly the path where nobody could see it coming.

**Level is decided by whether Cmdr CHOSE the leftover.** Drift, an unverifiable snapshot, an occupied spot, and a
non-empty folder are all Cmdr protecting something, which is `info`. `failed`, `locked`, and `inUse` are the undo being
turned down, which is `warn`. The line over the reasons follows the same split: `leftBehind` ("Cmdr skips anything it
isn't sure about") only while every reason is Cmdr's own choice, the neutral `stayed` as soon as one isn't. ❌ Never
colour a deliberate skip as a warning: the whole point of the copy is that the user finishes reading it feeling Cmdr did
the careful thing.

**The way to try again shows only when it works.** For `inUse` and `failed`, which may pass, a line under the reasons
sends the user to the operation log, where a canceled operation whose rollback left something reads "Partly rolled back"
and offers "Roll back the rest". `tryAgainLine` asks the log itself (`getOperationLogDetail`, once the operation
settled) and takes `partiallyRolledBack` or `rollbackable`: an operation that replaced something can't be rolled back
from there, and with recording off there's no row. The toast is up before that answer lands, so the line joins it a
moment later (`tryAgain`, a promise). ❌ Never state it without asking.

**The reason lines are two keys per reason, named and counted**, for the reason `#lib/ask-cmdr/`'s rename-undo rail
already found: "name the one file" vs "count them" is a display decision, not a plural category, and a locale with only
`other` (Chinese, Vietnamese) can't express both from one message. `alreadyGone` maps to `null` — the backend counts it
as reversed, so it never arrives as a skip — and so does `vanished`, which only the journal's restore-move of a FINISHED
operation reports. Both stay in the map so a NEW `SkipReason` is a compile error here rather than a count silently
dropped off the list.

**Cmdr's OWN leftovers get their own lines, outside the reason list.** `rollback.stagedLeftovers` is one group per fate
of the `.cmdr-tmp-*` writes a stopped transfer's cleanup couldn't take off the destination at once (BE doc:
`crates/cmdr-operations/src/transfer/DETAILS.md` § "Naming what a cancel left behind"), one line each, worded by fate
(`STAGED_KEYS`): `refused` (the destination answered no; Cmdr tries again the next time it connects), `removedWhenBack`
(the server was out; Cmdr removes them once it's back), `landsWhenBack` (a COMPLETE file waiting for its name, named by
that name), and `rescued` (a COMPLETE file saved under a ` (recovered)` name because it couldn't take its own, named by
the name it has now). ❌ Neither of the last two is ever worded as something to remove or delete: it's the user's data,
and a FAILED transfer names them too, beside its cause (`new_files_kept`, `transfer-error-messages.ts`, its own
`errors.write.newFilesKept.*` lines). Three rules the readout enforces, and they exist because the defect being fixed
was a toast that said the reversal was clean while gigabytes sat on the user's NAS:

- **A leftover always speaks**, including through both silences above. `notRolledBack` carrying one raises a toast with
  no headline at all, which is how a plain Stop and a cross-volume move's cancel get to report theirs.
- **It never renders as a clean success.** The headline drops to the partial wording (`someDeleted`, never
  `doneDeleting`, which says "the items Cmdr had written" and would claim a completeness the destination just denied)
  and the level goes `warn`, whatever `outcome` says. `outcome` answers for the LEDGER only, so `rolledBack` plus a
  leftover is a real combination rather than a contradiction to paper over.
- **It sits BELOW the bullets, not among them.** The bullets live under "Cmdr skips anything it isn't sure about", which
  is Cmdr protecting the user's files; this is Cmdr's own working file, and borrowing that framing would read as a
  choice nobody made.

The refused line says it is safe to delete and that Cmdr tries again **the next time it connects** to that drive or
server: the background pass retries once, then the ledger's reconnect sweep (or the next launch) does. ❌ Never promise
a time or "the next transfer": the transfer-start reap spares anything recorded or under an hour old, so a person who
cancels and retries straight away meets their own leftover. Over-promising there would re-create the exact defect this
line was added to remove.

**The confirmation ends where its siblings do.** `fileOperations.rollbackConfirm.body` carries the same "Cmdr skips
anything it isn't sure about, so a few may stay behind" clause as its three `bodyUndo*` siblings, because the recheck
makes "this deletes every file the operation has written so far" an over-promise. The Rollback TOOLTIP carries no such
hedge: its job is telling Rollback apart from Cancel, the confirmation two clicks later carries the detail, and hedging
a seven-word tooltip would blunt the warning it exists to deliver. It does split by operation, though
(`inFlightRollbackTooltipKey`), because "delete every file written so far" over a move's reversal isn't a hedge missing,
it's the wrong verb.

## The dialog is a view

`createTransferProgressState` is two things with one lifetime between them, and the split is the point.

**Birth** runs once. It claims the foreground slot, calls `dispatchTransferOperation`, answers the MCP round-trip, and
ends when an `operationId` exists. **The view** is everything after: it binds the session for that id
(`bindOperationSession`) and renders it, commands through it, and owns only what belongs to a piece of UI.

Birth also hands the backend the top-level split it confirmed (`fileCount` / `folderCount` → `sourceKinds` on every
command but compress), which is how the queue row says "2 folders and 1 file" without a `stat` per source; a start that
doesn't know it (MCP) sends nothing and the row says "3 items".

What the view owns, and why each one is genuinely view-scoped:

- `MIN_DISPLAY_MS`, the anti-flicker floor, measured from when THIS VIEW appeared rather than when the operation
  started. The floor exists because something appeared and vanished too fast to read, which is a fact about the thing on
  screen. The two clocks coincide for a dialog that started its own transfer, and they diverge for one that adopts a
  transfer already in flight: the operation's clock would say "twenty minutes, no flash possible" about a dialog that
  had been up for 50 ms. The view's clock is the honest one.
- `dismiss()`, the settle-slow label, and the last-resort close timer: all about how long a person is made to watch.
- `backgrounded` and the Queue handoff: the decision that THIS dialog should stop showing a queued operation. Another
  view of the same operation sees the same status and does nothing. (The auto-queue path is that split in miniature: the
  session observes `status === 'queued'`, the view decides to detach.)

What the session owns: phase, counts, `currentFile`, rates, the smoothed ETA, the scan readout, `activity`, the clash,
the outcome, the lifecycle status, and all five commands with their in-flight guards. ❌ The view keeps no second copy
of any of it, and no listener of its own — the window's fan-out is the only subscriber, and its unclaimed-id buffer is
what covers the gap between the start command answering and the binder acquiring on the next effect flush.

**Birth is skippable.** `adoptOperationId` names an operation that is already running, and `start()` binds its session
instead of dispatching: the queue's Show button, and the reason the two halves are worth separating at all. The view is
otherwise the same one, down to the buttons. Four things differ, each for its own reason:

- **Auto-queue is off.** It is a decision a DISPATCHING view makes (don't stack a second modal over the one already up);
  a view opened precisely to watch this operation would instead bounce it back out of sight, which reads as the button
  doing nothing. The queue row correspondingly doesn't offer Show on a `queued` row.
- **Rollback comes from the registry row.** `rollbackSupport` reads the snapshot's verdict, which is a promise about the
  OPERATION; an adopted view has no volume ids or direction to reason from. The props-only same-volume-move rule stands
  beside it for the window before the first snapshot lands, and the two phase gates (nothing written during a scan,
  nothing reversible once a move is sweeping its sources) apply to an adopted view exactly as they do to a dispatching
  one — they read the live phase, which is the one thing both kinds of view always have.
- **The parent runs no pane tail.** An adopted view has no birth context, and the two-slot arrangement in `dialog-state`
  is what makes the wrong version unreachable: `../../file-explorer/pane/DETAILS.md` § "Birth context".
- **An adopted REVERSAL ends by leaving the registry.** Show is offered on an operation-log undo too, and that operation
  emits progress with no terminal event, so the view closes through `onCancelled` once its session reports
  `leftRegistry`, whether it finished or a Cancel stopped it. Without that, it never closes on its own and every Cancel
  waits out `CANCEL_SETTLE_FALLBACK_MS`. ❌ The reading is gated on `snapshot.reverses`: an ordinary transfer's removal
  can overtake its `write-complete`, and closing on it would report a cancel for a copy that finished. `canHandOff` also
  refuses an operation that left, so closing the modal can't "background" something that's gone.

**An adopted view never shows `OPENING_PHASE`, and that is a decision.** `scanning` is what a DISPATCHING view opens on,
because a confirmed transfer is about to count; an adopted operation could be anywhere, and titling a 21%-written copy
"Verifying before copy…" over an empty scan readout is what shipped for about an hour before the real-app run caught it.
So an adopted view reports `phase: null` until the operation speaks, and the dialog renders its title, its paths, and
its buttons with no bars at all.

That is normally the same frame: the window's fan-out keeps the newest tick of every live operation and hands it to a
session attaching late (`../operation-session/DETAILS.md` § "Where a live operation had got to"). The empty state is
what is left over — a window that has heard nothing at all, with the operation paused so no tick is coming, which after
a reload is a real path. It shows "Paused", offers Resume, and fills in the moment the operation says where it is.

**Escape cancels; × detaches.** Escape is the Cancel button (`onescape` → `handleCancel(false)`: keeps what's written,
asks nothing), and once Cancel is spent (cancelling, or settled) it falls back to the close, so it always leads out.
Why: on a progress dialog, Escape means "stop", and hiding the window there surprised the person who pressed it. The
dialog opens with focus on Pause, so Space pauses and resumes with no binding of its own, and the direction row is the
dialog's `aria-describedby`, so a screen reader hears what's running beside the title before it hears "Pause".

**A cancel pressed here is acknowledged.** Once a plain Cancel from this view (button, Escape, or the clash prompt's
Cancel) has fully landed (`write-cancelled` AND `write-settled`), the dialog stays up with its last numbers and an alert
(`TransferCanceledAlert.svelte`) stacks on it: "Copy canceled / You've canceled this copy…" with OK (Enter and Escape
press it too). OK runs `acknowledgeCancel()`, which raises the "what stayed" toast (`cancel-rollback-toast.ts`) and
closes with no anti-flicker floor. Why the dialog stays behind: the person sees how far it got before it goes. Only a
cancel THIS view asked for (`cancelPressedHere`) waits: one from the queue window or an MCP agent closes as before, a
Rollback says what it undid in its own toast, and the fallback closes (`dismiss()`, the last-resort timer, a settle with
no terminal event) skip it, since each is already a way out. The copy says what happened to the files handled so far,
per operation type (`transfer-done-summary.ts::canceledMessage`): a copy, a move, a trash, and a delete each say how
many items they had done, the number the operation log has, and any other goes without one (`canceledAlertMessage`). A
move that stopped while clearing its originals has items in both places, so the alert says how many originals are left
(`originalsStillInPlace`), and the toast after OK leaves that line out. A delete with files the server never answered
for (`deletesUnanswered`) can't say what's still there, so it takes the text without a count too. A move that FAILED
partway says it at the end of its error dialog (`transfer-error-so-far.ts`). Pinned by
`transfer-progress-state.svelte.test.ts` § cancel and `TransferProgressDialog.cancel-settle.test.ts`; E2E specs press
Cancel through `cancelTransferFromDialog`.

A pasted cut that stopped partway, canceled or on a problem, adds "Paste again to move the rest." here and in the error
dialog, only while the clipboard holds it (`cut-rest.svelte.ts`) and ❗ never beside "Move the rest": one way on, not
two. The alert waits for the backend's word on the button first, or the sentence would flash by. A cancel from the queue
window has no alert, so the toast says it (`raiseCancelRollbackToast`, `saysPasteAgain`).

### The rest of a canceled job

The alert offers "Move the rest" or "Copy the rest" beside OK (`TransferCanceledAlert.svelte`, #261), through the
queue's own Retry (`createStayedRetry`). A canceled job is in no list, so the alert asks for it by id
(`getKeptOperation`): the backend says whether there's a rest and whether it can still start
(`crates/cmdr-operations/DETAILS.md` § "The rest after a Cancel or a missing right"). For a move it says before the
press that the originals go only after a comparison. The press closes both dialogs and shows the new operation.

- **Decision/Why here**: the alert already says what the Cancel left behind, and it's up until the person answers it, so
  the button is still there a minute later. Cancel asks nothing new: OK, Return, and Escape do what they did. A row in
  the queue would light the corner chip for something the person chose, and the toast is gone in seconds.
- A rest that's canceled in turn counts what it did itself, and says "more" (`rollback.goesOn`): "No files were copied"
  would hide what the first run brought.
- A rest that's canceled from its own dialog while it still waits in the queue never began, and the backend sends no
  event for it. So the dialog asks what the job before it still offers and brings the alert back with the button
  (`transfer-progress-state.svelte.ts::closeDropped`, `rest-never-began.ts`).
- R presses it, after `DECISION_KEYS_ARM_MS`. A refused start says why in the alert.
- **A cancel from the queue window has none**: that window says nothing about what stayed, and the toast the dialog
  leaves when it's stopped from there has no button either. For a pasted cut it says that pasting again moves the rest.

### Closing, and a Cancel before the id

**Teardown stops nothing.** A close is a detach: `ModalDialog`'s `onclose` (× and MCP close) goes to `detach()`, which
hands a still-running operation to the queue window (exactly as the Queue button does) and otherwise just stops
watching. An unmount does neither — the operation lives in the backend registry, and the corner chip and the queue
window keep showing it.

**A Cancel that beats the id is the same Cancel.** Pressed while the start command is still in flight (or in the
sub-frame before the binder acquires), it sets `cancelRequestedBeforeSession`, and an effect sends it through the
session's `cancel` (the MANAGER-level `cancel_operation`, because an operation admitted behind a busy lane has no write
op to cancel yet) the moment a session exists. From there it is the ordinary cancel: the dialog waits out
`write-settled` and shows the acknowledgement. Why: birth used to close the dialog the moment the id landed, before the
backend had stopped and with no alert, so a new op could dispatch against a volume still tearing down, and a busy main
thread at launch made that the path `mtp-cancel-volume-settled.spec.ts` hit (2026-11-18). Two edges follow: an
early-cancelled op that was still `queued` is dropped without ever spawning, so it sends no terminal event and leaving
the registry closes the view (safe only because the last row said `queued`); and while a cancel is on its way the
auto-queue stands down, so a cancelled op never shows up waiting in the queue.

Two shapes of that rule are worth stating, because each is one condition standing between a keystroke and the wrong
answer:

- **While a clash is showing there is no `onclose` at all**, so no ×, and Escape goes to the conflict body as its
  Cancel. Backgrounding a parked operation would leave it waiting on a question nobody is asking (the conflict host
  discards a clash the foreground owned), and dismissing would tell the pane "cancelled" about an operation that is
  still parked. The conflict body carries Skip, Rename, Overwrite, Cancel, and Rollback, which is every honest way out.
  Same rule the main window's conflict prompt follows (`../DETAILS.md` § "Conflict prompts").
- **`dismiss()` refuses to speak for an operation that ended some other way.** It reports `onCancelled`, and the pane
  runs a different tail for a cancel than for a completion, so it fires only while a cancel is what is happening.
- **A detach with no session leaves the operation alone.** The binder acquires on the first effect flush after the id
  lands, and in that sub-frame sliver nothing knows whether the operation is still running — so `detach()` logs and
  returns rather than falling through to `dismiss()`, which would report `onCancelled(0)` and run the pane tail over a
  transfer that is still copying. Same refusal `handleCancel` makes in the same window, and for the same reason: with no
  session there is nothing to ask and nothing to say.

**A `gone` outcome closes the dialog too.** The session resolves `gone` when it has heard nothing about the operation
and `list_operations()` doesn't have it either. For a dialog that just dispatched, that means the operation ended inside
the sliver between the start command answering and the session claiming its id — and the honest reading is "it's over,
we don't know how", so the view closes through `onCancelled(0)` rather than sitting empty. The buffered terminal event
normally wins that race, which is why this is a corner rather than a path.

## The live file tree (progress dialog)

A copy, move, or compress shows `../transfer-tree/TransferTree.svelte` under the readout once it's past its scan and has
an id (`treeOperationId`); delete, trash, and an edit inside an existing archive keep the plain readout. Which
operations and phases get one is `../transfer-tree/tree-operation.ts`, shared with the queue rows. It pulls on the
session's progress tick (`progress.progressTick`), 8 rows tall at most before a resize, as few as it has.

- **The dialog is fully resizable only while the tree shows** (`resizable={… ? true : 'horizontal'}`): the tree is the
  one child that absorbs extra height. The non-conflict body is a `.progress-body` column filling the body, so a taller
  dialog hands its slack to the tree's `flex: 1 1 auto`; at its natural height the dialog is exactly as tall as its
  content. While a clash or a reversal hides the tree, `ModalDialog` sets the user's height aside and the dialog takes
  its natural height; the height comes back with the tree if the window still fits it (`../../ui/DETAILS.md` §
  ModalDialog).
- **The height the user drags to is remembered across operations** (#428): a drag that ends while the tree shows saves
  it (`saveProgressDialogHeight`, `app-status.json`), and the next dialog's tree opens at it (`restoreHeight`), fitted
  to the window. A drag while the tree is hidden saves nothing: the dialog has no height of its own then.
- **The tree takes the current-file line's place**: it names every file at work, the line only one of them.
- **❌ No tree during a reversal** (an in-flight rollback or an adopted undo): its rows would still say "done" about
  files that are going away. A clash replaces the body as before, so the tree remounts after it; `treeMemory`
  (`createTransferTreeMemory`) brings it back as the user left it: hand toggles, following, scroll, and height.

## The conflict-policy caption

A copy or move's progress dialog says, in one quiet line under the from → to names, what happens to a file that already
exists at the destination: "If a file already exists: Overwrite if older" (#483).

- **The source is the operation's registry row** (`OperationSnapshot.conflictPolicy`, through
  `progress.conflictPolicy`), ❌ never the dialog's `conflictResolution` prop. An ADOPTED dialog has no birth config at
  all, and the policy changes mid-run: a clash answered with "… all" latches a new one, and the backend re-broadcasts
  the row (`crates/cmdr-operations/DETAILS.md` § "The live policy and the start time a row reports"). A dispatching
  dialog shows its own confirmed policy only for the frames before the first snapshot lands, where the two are the same
  answer.
- **The wording is the setup dialog's own**: `conflict-policy-labels.ts` holds the radios list
  `TransferConflictsSection` renders, and the caption picks the radios' count-free form ("Overwrite if smaller", "Ask
  for each"), so one policy can't read two ways across the two dialogs. Rename has no radio (only a clash's "Rename all"
  reaches it), so it takes that button's word.
- Copy and move only. Compress swaps the policy for a dest-exists check, and delete, trash, and archive edits have none
  (their rows report `null`). The queue row doesn't show it yet.

## The done state

A copy or move that left files behind, and any Retry of one, shows a summary here whatever the setting says:
`../partly-done/DETAILS.md`.

With "Keep the progress window open when a file operation finishes" on (`fileOperations.keepProgressOpenWhenDone`, off
by default, #484), a COMPLETED operation keeps its progress dialog up until the person closes it. Errors and cancels
keep their own flows, and a backgrounded operation has no dialog to keep. It applies to an adopted dialog too.

- **The parent hears the completion at once, and the unmount later.** `reportCompletion` reads the setting at the moment
  of completion, sets `done`, and calls `onComplete(payload, { keptOpen: true })` with no anti-flicker floor (nothing is
  about to vanish), so the panes refresh and the selection clears while the summary is read. The dialog comes down on
  `onDoneClosed`, from `closeDone()`: Close, Enter (outside a button, so Undo stays Undo), Escape, ×, and an MCP close
  (a `detach()` on a done dialog is a close). The single-shot `closed` latch covers it like every other way out. The
  parent (`../../file-explorer/pane/dialogs/dialog-state.svelte.ts`) holds a duplicate's rename editor until then, so it
  doesn't open under the modal.
- **What it shows**: a past-tense title off `WriteCompleteEvent` that counts what the operation DID, skips excluded
  ("Copied 1,234 files", "Nothing copied" when all were skipped), with a line of its own for the files a stopped job had
  brought before "Copy the rest" (`brought-before.ts`: "were already there", ❌ never "skipped"; for a move that they're
  "still in both places", or beside a skip it reads as one file told twice); both bars full from the completion's own
  counts (each from the last tick where that's higher: a folder skipped whole is one item of no size in the completion,
  and all its files in the bars), with no rate or time left; the #483 caption; the tree, when it was showing; then
  `TransferDoneSummary`: size, time, and average speed (time from the snapshot's `startedAt`, the admission stamp, so an
  adopted dialog has it too; under a second or unknown, the size alone), the conflict skips ("Skipped 12 files that
  already existed"), and what the OS refused to trash, in the trash toast's own words.
- **Toasts stay quiet about what the dialog says** (`planCompletionToasts`, shared by the started and adopted arms): no
  plain completion toast and no refused-trash toast while kept open, but one that carries something the dialog doesn't
  (items a move left behind, metadata the destination couldn't keep, Locked items, files an archive still holds) still
  raises, and so does the durability warning. A trash is still remembered for Edit > Undo trash. The foreground slot
  stays held until the dialog unmounts, so the corner chip doesn't announce it either.
- **The person can turn the "it worked" toasts off** ("Show a notification when a copy, move, or delete finishes",
  `behavior.notifications.operationDone`, Settings > Behavior > Notifications). The callers read it and pass it to
  `planCompletionToasts` as `doneToasts`; off, a plain `success` completion raises nothing, while an `info` (all
  skipped) or `warn` outcome, one carrying more than the counts, the refused-trash toast, and the durability warning all
  still raise. A trash is still remembered for Edit > Undo trash. The drag-out bridge (`file-explorer/drag/`) follows
  the same switch: a clean session takes its in-progress toast down instead of replacing it.
- **Undo is the operation log's finished-operation rollback, ❌ never a second path** (`transfer-done-undo.svelte.ts`).
  It waits for `write-settled` (journal rows are readable only then), reads the row with `getOperationLogDetail`, offers
  exactly what `rowRollbackAction` admits, asks through `RollbackConfirmDialog` with the variant the JOURNAL's kind
  picks, and dispatches `rollbackOperation`. On success the dialog closes and the reversal runs as its own queued
  operation, the way the history dialog dispatches and lets go (`#lib/operation-log/DETAILS.md` § "The rollback flow");
  a refusal is worded under the summary and the dialog stays. Before the row is readable, or when it says no, the button
  is `aria-disabled` with the reason. Offered for copy, move, trash, and compress with the operation log recording; ❌
  never for a delete (nothing to restore), an archive edit, or a reversal.

## What a screen reader hears (progress dialog)

The bars aren't live: NVDA beeps any visible progress bar's change, while Narrator and VoiceOver say nothing until focus
lands on one (task 64). So the dialog speaks in two polite places, both inside the `aria-modal` dialog (anything outside
it is hidden from a reader):

- **The title** (`ModalDialog`'s `announceTitleChanges`): each new phase ("Scanning to copy…" → "Copying…" → "Paused" →
  "Copied 3 files") is said once. The first title is the dialog's name, so opening doesn't double it.
- **Each quarter of the work, once** (`../progress-milestones.ts` into a `LiveAnnouncer`): "25% done", off the bytes
  when their total is known, else the count. A jump across two quarters says the higher one; a new phase (a move's
  removal of the originals) starts its own count; a pause, cancel, reversal, clash, or the done state says nothing
  there, since the title says each. 100% is the done title's. Pinned in `TransferProgressDialog.done.test.ts`.

## Pause, Queue, and auto-queue (progress dialog)

`TransferProgressDialog` exposes three operation-manager controls during the active copy/move/delete phases, alongside
the existing Cancel/Rollback. They show only while `canPauseOrQueue` is true (session bound, not cancelling/rolling-
back/settled, no conflict prompt up).

- **Lifecycle status comes from `operations-changed`, not `write-progress`.** The dialog reads `session.status`, which
  the session takes from the manager's thin snapshot. The bar-is-moving truth is that snapshot status (`running` vs
  `paused` vs `queued`), never `write-progress`: a parked op emits no further ticks, so its last one describes a
  transfer that has stopped. This mirrors the queue window's rule (see `../queue/CLAUDE.md`). The Pause↔Resume
  label/icon and the "Paused" title both follow it, so the UI flips only once the backend actually parked — never
  optimistically.
- **Pause/Resume** is `session.togglePause()`, which steers by that same status (no rollback semantics; the op keeps its
  lane slot while paused). The session's `pauseInFlight` guards against a double-click racing the IPC, and because the
  guard lives on the shared session, a queue row watching the same operation sees the press too.
- **Queue (send to background)** is FRONTEND-ONLY state, no backend command. `handleQueue` sets the local `backgrounded`
  flag, opens NO window (`../queue/DETAILS.md` § "Backgrounding never opens the window"), shows the handoff toast
  (`../queue/queue-handoff-toast.ts`, group `transfer-queue`, with a "Show in operation queue" button), and calls
  `onQueue(operationId)` so the parent (`dialog-state.svelte.ts` → `handleTransferQueue`) unmounts the modal **without
  cancelling** the op and hands its birth context to the background watch (§ "Starting in the background", for the
  archive-password stop). The op runs on, now managed in the queue window. The button reads "Background" with an empty
  queue and "Queue" otherwise (`../queue/queue-backlog.ts`); the action is the same either way.
- **`backgrounded` is a one-way latch, not a guard against anything.** It records that this view has already handed the
  operation over, so a second Queue press, an auto-queue firing behind a manual one, and a close during the handoff are
  all no-ops. It no longer suppresses a teardown cancel, because there is no teardown cancel: every unmount leaves the
  operation running. It stays a plain `let` regardless — see § "File map".
- **Dialog-scoped F2 → Queue.** `handleKeydown` (passed to `ModalDialog` as `onkeydown`) intercepts `F2` and triggers
  `handleQueue`, so F5, Enter, F2 still works; F5, F2 (TC's own muscle memory) is the setup dialog's, § "Starting in the
  background". It is NOT a `command-registry` binding: F2 is globally `file.rename`. The mechanism that scopes it:
  `ModalDialog`'s overlay `handleOverlayKeydown` `stopPropagation`s every keydown before it can reach the global root
  key handler, so while the dialog is open F2 never reaches `file.rename`; and when the dialog unmounts, the handler
  goes with it, so F2 falls through to `file.rename` again. No global binding is ever installed or removed — the
  leak-free property is structural, not bookkeeping. (Pinned by the negative test in
  `TransferProgressDialog.queue.test.ts`.) `preventDefault` stops any default browser action on the key.
- **Auto-queue surfacing.** When a new op starts on a busy lane, the manager admits it as `queued` rather than spawning
  it. A DISPATCHING view watches `session.status` for that and auto-backgrounds: a quiet "N transfers ahead" handoff
  toast and unmounts, exactly like a manual Queue. ❌ An ADOPTED view (`adoptedOperationId`, the queue window's Show)
  never does, and the effect returns early for one: a dialog opened precisely to watch this operation hiding itself
  again is the button appearing to do nothing. The currently-foregrounded op keeps its modal; we never stack a second
  modal. "N ahead" counts the ops occupying lanes (running or paused) in the main window's operations store — the same
  live rows the Background/Queue label reads — floored at 1. The dialog needs no seeding logic of its own: a session
  that hears nothing on attach asks `list_operations()` itself, which is what catches the registration tick that fired
  before anything in this window was watching.

## Starting in the background (F2 in a setup dialog)

Total Commander's "F2 Queue": in the copy / move / compress / extract dialog (`TransferDialog.svelte`) and the trash
dialog (`../delete/DeleteDialog.svelte`), F2 or the Background / Queue button beside Confirm starts the operation with
NO progress dialog (#381). So F5, F2, F5, F2 queues two copies without a modal in between.

**The key is on the button.** Both Background / Queue buttons (here and the progress dialog's) carry `keyHint="F2"`
(`Button`'s key slot, the same chip the decision prompts use for their letters), so a mouse user learns the key. The
chip is `aria-hidden` and the button says `aria-keyshortcuts="F2"` (the house menu's pattern), keeping the accessible
name equal to the word. ❌ Don't give either button an `aria-label`: axe-core (4.14+, `label-content-name-mismatch`,
WCAG 2.5.3) counts the hidden chip as visible text, so any label must contain "Background F2" word for word, which no
sentence does. The tooltip describes what the button does.

**F2 is Enter plus one flag.** The dialog runs its own confirm (`confirmFromUser` → `handleConfirm`), so it meets the
same guards (a destination that refuses writes, a source that can't be read), waits for `scan.scanStarted` the same way,
and sends the same `TransferConfirmPayload` with `startInBackground: true`. The button, its label rule ("Queue" while
other work is live, "Background" otherwise, `../queue/queue-backlog.ts` with no self id), and its tooltip naming F2 live
in `../StartInBackgroundButton.svelte`; the plain-F2 matcher in `../start-in-background-key.ts`. Dialog-scoped exactly
like the progress dialog's F2: `ModalDialog`'s overlay stops every keydown, so F2 is `file.rename` again once the dialog
closes (negative tests in `TransferDialog.background.test.ts` and `../delete/DeleteDialog.background.svelte.test.ts`).
**A held F2 must not rename the cursor file**: with no modal mounting, the dialog is gone while the key is still down,
and its auto-repeat would reach `file.rename`. The F2 press arms `swallowHeldKeyRepeat`, a capture listener on `window`
that eats that key's repeats until it comes up.

**An F2 typed before the dialog is up counts too** ("F5, F2" in one go): it arrives as `queuedKey: 'F2'` and confirms
through the same `confirmFromUser`, or, with the confirmation skipped, starts in the background from there
(`confirmation-skip.ts`). How the wait holds it, and why it never becomes a rename: `pane/DETAILS.md` § "A key typed
while a file command waits".

**Trash only, ❌ never a permanent delete.** The delete dialog offers the button and F2 only while its FINAL
`isPermanent` is false, so the switch, a held Shift, online-only content (up front or found by the walk mid-confirm), an
archive, and a volume with no trash all take them away, and `⇧F2` matches nothing. The confirm re-checks after its
awaits (Shift can go down meanwhile), and the background callback `onConfirmInBackground(previewId)` carries no mode, so
`dialog-state`'s `handleTrashInBackground` can only build a `trash`. Two more locks behind it: `background.start`
refuses a `delete` outright, and a permanent delete sent off with Queue isn't tagged `startInBackground`, so its
password re-dispatch reopens the progress dialog.

**No modal, ever.** `../../file-explorer/pane/dialogs/dialog-state.svelte.ts` hands the birth props to
`../../file-explorer/pane/file-operations/background-operations.svelte.ts`, which starts them through
`transfer-dispatch.ts::startTransferOperation` (the same dispatch, MCP reply, and typed error the progress dialog's
birth uses) and never touches the progress slot. Nothing mounts, not for a frame (pinned with a `MutationObserver` in
`dialog-state.transfer-confirm.svelte.test.ts`), and the next F5 opens at once. Then: the source pane's selection drops
(as a Queue press does), the handoff toast says where the job went (no window opens), and the pane gets the keyboard
back (`onRefocus`). **Decision/Why:** mounting the progress dialog with a "background on bind" prop was the smaller
change, but it holds the slot until the id lands and can flash a frame.

**What each follow-up a foreground start has becomes** (pinned in `dialog-state.background.svelte.test.ts` and
`background-operations.svelte.test.ts`):

- **Conflict prompts**: no foreground claim and no foreground id, so `../operation-conflict.svelte.ts` owns any clash
  and asks on the main window, as for any backgrounded job. F2 never means "overwrite silently".
- **Late dialogs never stack.** A background job's archive-password prompt and a refused start's error dialog wait in
  `../../file-explorer/pane/dialogs/when-dialogs-clear.svelte.ts` until nothing else is on screen (no dialog, no
  progress slot held), then show, one per free moment. The person may be typing in a new setup dialog by then: a stacked
  prompt would steal their keys, and its close would refocus the pane under the dialog still up. A held password prompt
  says so in a quiet toast, so the wait is never silent.
- **Sources that left while it queued**: asked on the main window by `../sources-gone.svelte.ts`, under the same
  wait-for-a-free-window rule (`../DETAILS.md` § "Sources that left while an operation queued").
- **A refused start** (the backend says no before anything runs): the error dialog, with no failure to claim. Its Retry
  (and "Copy anyway") starts in the background again, because `startInBackground` rides on the retry props.
- **Archive password**: the backend doesn't retain `archive_needs_password` as a failure, so with no dialog nobody would
  ask. The background module holds the session until the outcome lands and hands that one stop back; `dialog-state`
  borrows the birth slot for the prompt (once the window is free, above), and a person's submit re-dispatches in the
  background again (fresh scan); a cancel settles it without clearing the source selection a second time, since the one
  there now is the person's. A job sent to the background from the progress dialog gets the same watch, which closed the
  same gap there. While Show has the job in the progress dialog, that view stays quiet about the stop
  (`background.watches(id)` filters its error dialog), and the prompt follows once that view has closed. **Whose keys it
  gets** (`UnlockPromptPropsData.arrival`): a prompt within two seconds of the person's own Enter or click that started
  the job, with nothing pressed since, focuses its field (`#lib/ui/own-press.ts`); any other one came by itself, so it
  waits for a click or Tab like every question that does (`#lib/ui/DETAILS.md` § "The started-elsewhere guard").
- **Errors after the start**: the retained failure, the failure toast
  (`#lib/status-corner/operation-failure-watch.svelte.ts`, which speaks for any failure no foreground slot claims, so a
  background start is covered without a second toast), and the corner chip. The two `write-error`s the backend doesn't
  retain are a cancel (the person did it) and the password stop (above).
- **A cancel from the queue window** stays quiet but for a file the person can't see anymore (`raiseCancelKeptToast`):
  an original that couldn't go back to its name, at its hidden scratch name or beside it, and what a trash may have
  deleted for good. While a dialog here shows the job, that dialog says it.
- **A trash's completion toast, Undo and "Go to trash" included**: raised when a background trash completes, through the
  same `announceCompletion` the progress dialog uses (`onCompleted` from the background module). Trash is offered here
  because it's the reversible delete, and that toast is how it's reversed. It replaces the job's handoff toast rather
  than stacking beside it (`../queue/DETAILS.md` § "Backgrounding never opens the window"). A trash that moved nothing
  (every item left while it queued) raises none: there's nothing to undo, and the sources-gone toast says why.
- **A clean ending** (copy, move, compress, attributes) says its counts only while the job's own handoff toast is still
  up, taking its place, since "Sent to the background" would be stale beside a finished job. Once that toast has gone,
  nothing new appears: an ordinary ending is worth no toast (David's call).
- **Pane refresh, cancel's selection restore, duplicate rename editor**: deliberately absent, matching a job sent to the
  background from the progress dialog (the file watcher updates the panes).
- **An ending with more than its counts does speak** (originals a move left, files not confirmed on the disk, an archive
  that still holds files no pane shows, metadata the destination couldn't keep): the foreground's own completion toast,
  since nothing else on screen would say it. `../../file-explorer/pane/dialogs/background-ending.ts` is the rule.
- **Cancel and rollback**: from the queue window's row, like any background job. **Quit gate**: backend-owned, it sees
  the registry, so nothing to do here. **Foreground claim**: none, on purpose (above).

**MCP.** `dialog_confirm` with `background: true` presses the same button: both confirmers take
`{ startInBackground, mcpRequestId }` (`../../file-explorer/pane/dialogs/dialog-props.ts::ConfirmOptions`) and resolve a
`ConfirmPress`. The request id rides the payload into `background.start`, so `startTransferOperation` answers the agent
with the operation's id; the delete one answers `refusedPermanentDelete` instead of pressing, and a press a guard stops
answers `notStarted`, both reaching the agent as `data.refusal`. Flow and contract:
`crates/cmdr-tools/src/actions/DETAILS.md` (the dialogs entry).

### Background by default

`fileOperations.runInBackground` ("Run file operations in the background", default off, #1631) swaps a person's two
starts: Enter and the main button start in the background, and F2 with its button (now "Show progress") opens the
progress dialog. `../background-by-default.ts` is the one reader. It answers for a PRESS (`main` or `other`), so the
main button keeps its verb and everything after the press is the path above, unchanged.

- **Asked only where a person starts something**: the two setup dialogs' `confirmFromUser`, a skipped confirmation, a
  key typed ahead (`pressOfQueuedKey`), and `dialog-state`'s `startTransferProgress` (paste and Duplicate, which have no
  dialog). ❌ Not in `handleConfirm`: an MCP `dialog_confirm` says itself which start it wants, whatever the setting. ❌
  Not in `startBirthOperation`: a permanent delete, Change attributes, a tag rename, and a Retry start there too.
- **A permanent delete never changes**: Enter shows its progress, and F2 stays dead. In the delete dialog, `other` now
  stands for a FOREGROUND start, which `handleConfirm` would run as a delete, so `confirmFromUser` drops it itself.
- **Several archives to extract always run in the background** (`extract-starts.ts`), so that dialog keeps the usual two
  buttons.
- **A dialog reads the setting once, as it opens**, so the buttons can't trade places under a press.
- **A held key must not go on without the dialog.** A held Enter's repeats would open the cursor's file, and the second
  half of a double-click on the button would open the row under it, so any confirm that mounts nothing arms
  `swallowRestOfConfirm` (here and in the delete dialog; `pending-press-keys.ts` swallows its own Enter). A held ⌘V,
  Duplicate, or F8 would start one operation after another, so the auto-repeat of a `FILE_STARTING_COMMAND_IDS` key
  starts nothing (`routes/(main)/global-keydown.ts` § `isHeldStart`), whatever the setting says.
- **A paste onto itself opens no rename editor**, like any background start.
- **"Connect directly" on a refused background paste starts it in the background again**: a paste asked nothing first,
  so there's no dialog to reopen (`../../file-explorer/pane/dialogs/transfer-error-dialog.svelte.ts`).
