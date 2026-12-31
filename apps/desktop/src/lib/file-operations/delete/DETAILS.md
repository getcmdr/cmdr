# Delete and trash details (frontend)

Depth and rationale. `CLAUDE.md` holds the must-knows; the flow and edge-case catalog live here.

## How delete flows

1. **Shortcut**: F8, Delete, or ⌘⌫ (trash); Shift+F8, Shift+Delete, or ⌥⌘⌫ (permanent delete, Finder's "Delete
   Immediately"). Total Commander users add Shift to the key they trash with.
2. **Command**: `file.delete` or `file.deletePermanently` in `command-registry.ts`, handled in `+page.svelte`.
3. **Selection**: `DualPaneExplorer.openDeleteDialog({ permanent })` builds props from selection or cursor item (same
   pattern as copy/move). Looks up `supportsTrash` from the source volume's `VolumeInfo`. A listing pane reads it in ONE
   revision-checked `getDeleteSelection`: every path (`sourcePaths`, exactly what the confirm deletes), the counts and
   per-item sizes, and only `MAX_VISIBLE_ITEMS` entries whole (`DeleteItems.preview`). The dialog lists 10 and counts
   the rest, so it never holds every item: F8 on 200k rows used to read and ship 200k whole entries first (#1965).
4. **Dialog**: `DeleteDialog` opens with the preview list plus "and N more"; scan preview starts in the background via
   `startScanPreview()`. What it says around the list has its own files: `DeleteRefusal`, `PermanentDeleteWarning`, and
   `HiddenLinksWarning`, the last two in a `DeleteWarningBanner`.
5. **Confirm**: `DeleteDialog` passes back the active `isPermanent` (from the switch);
   `dialog-state.svelte.ts::handleDeleteConfirm(previewId, isPermanent)` transitions to `TransferProgressDialog` with
   `operationType: 'trash'` or `'delete'`.
6. **Backend**: `trash_files_start()` or `delete_files_start()` in `crates/cmdr-operations/src/lib.rs` runs the
   operation.
7. **Progress**: `TransferProgressDialog` shows items/bytes progress with cancel support.
8. **Completion**: toast notification, both panes refreshed, 400 ms minimum display time.

## Shift-hold upgrade

**Decision**: on a dialog opened with F8, holding Shift reads as "permanent for as long as I hold it": the switch, the
confirm button, and the `alertdialog` role all follow the key, and releasing it returns to trash. It makes the
escalation one gesture instead of cancel-and-retry, and it matches what Shift already means on F8 itself.

**A confirm keeps the mode it was pressed in.** It awaits the scan's start (seconds on a huge selection), and reading
the mode after that let a Shift pressed meanwhile turn "Move to trash" into a permanent delete. Online-only content
found by the walk still hands the press back. The Enter or F2 typed before the dialog was up (`queuedKey`) confirms a
trash only: `../../file-explorer/pane/DETAILS.md` § "A key typed while a file command waits".

**Why it's gated to F8 dialogs** (`shiftUpgradesToPermanent = !initialIsPermanent && supportsTrash`, snapshotted at
open): on a Shift+F8 dialog the user is still holding the key that opened it, so acting on that release would demote a
permanent delete they deliberately asked for. Shift therefore only ever upgrades; it never demotes. The switch position
(`switchIsPermanent`) stays separate from the effective `isPermanent`, so flipping the switch by hand outlives a Shift
tap.

**Not on a dialog that opened by itself**, whether a tool started it (`startedBy`) or it follows the person's own work
(`opensOnItsOwn`, the confirmation after "Move into the archive"): Shift can already be down under someone typing. Both
also open under `ModalDialog`'s arming guard, so the Enter ending a sentence never confirms the delete
(`../../ui/DETAILS.md` § The started-elsewhere guard).

**Why the window, not the dialog**: `keydown`/`keyup` are on `window`, and every event re-reads `event.shiftKey` rather
than matching the key name, so a keyup we never saw (a window switch, a native menu eating it) self-heals on the next
keystroke. `blur` clears the hold outright, since a Shift released outside the window never comes back to us.

**Why the CAPTURE phase** (`SHIFT_LISTENER_PHASE`): `ModalDialog`'s overlay opens `handleOverlayKeydown` with an
unconditional `event.stopPropagation()`, which is how every dialog shields the file explorer from its own typing. Focus
sits on that overlay (it takes focus on mount), so a keydown starts inside the dialog and dies at the overlay: a
bubble-phase `window` listener is downstream and never runs. `keyup` isn't stopped, so a bubble-phase listener would see
only releases: the hold could never turn on, the feature would be dead in the app, and the unit tests would still pass.
Capture on `window` runs before anything in the tree can stop the event.

**Test the real path.** `DeleteDialog.shift-hold.svelte.test.ts` dispatches from `document.activeElement` inside the
dialog and lets the event bubble, exactly as a browser does. Dispatching straight on `window` skips the overlay and
turns the suite into a false-positive net; one test asserts the overlay really does eat the keydown, so a future
"simplification" back to `window.dispatchEvent` fails loudly.

## Which volumes have a trash

Each volume exposes `supportsTrash` from its `fsType` (statfs): APFS and HFS+ yes; FAT32, exFAT, smbfs, nfs, afpfs, and
webdav no.

## The trash turned off in Settings

"Use the trash" (`fileOperations.useTrash`, on by default, Behavior › Navigation & file ops) turned off makes Delete
never use the trash. `../../file-explorer/pane/dialogs/trash-preference.ts` applies it in `showDeleteConfirmation`, the
one door every delete entry point opens its confirmation through (F8, the F-key bar, the palette, the menus, the About
card, the MCP `initiate_delete` tool), so no opener reads the setting itself.

- **Decision: rewrite the props, not the engine.** Off, the props open with `isPermanent: true` and, where the volume
  HAS a trash, `trashTurnedOff: true`. The dialog then hides the trash switch, offers no Background start, ignores a
  Shift hold, and says so in its warning banner. A volume without a trash or an archive keeps its own banner instead,
  which already says why. Why: the backend keeps both operations as they are, so the dialog is the one place the mode is
  chosen, and the person sees it before anything goes.
- **Online-only cloud files get the trash-off banner, not their own**: theirs offers a way back to the trash ("make
  these available offline first") that leads nowhere while Settings has the trash off. The scan has nothing to settle
  either, so confirm doesn't wait for the walk, and a walk hit changes nothing.
- ❗ **It runs BEFORE the "Skip confirmation" check**, so a delete that turned permanent always asks
  (`confirmation-skip.ts` never skips a permanent one). Turning the trash off can never make a delete start unasked.
- ❗ **Scope is the Delete command only.** Other trash users keep the trash on purpose: the rename-conflict "move the
  old one to the trash" answer, Ask Cmdr's approved trash groups (`crates/cmdr-agent/src/suggestion_answers`),
  Synchronize folders (its own `sync.noTrashTarget`), and the open-with reaper's safety copy. Each says "trash" on its
  own surface, so turning them into a silent permanent delete would break what that surface promised.
- **Decision: the same warning banner as every other permanent delete, naming Undo.** Why: F8 is the key that usually
  trashes, Undo and Rollback can't restore a permanent delete, and the setting may have been turned off months ago (or
  by someone else), so a reminder has to stand out.
- **Turning it off asks first** (`SettingSwitch`'s `confirmChange`, in `NavigationAndFileOpsSection.svelte`): a native
  question says deleted files can't be brought back, Undo and Rollback included. Cancel, or a question that couldn't be
  shown, keeps the trash. Turning it back on asks nothing.
- **`mcpSettable: false`**: an MCP client that could turn it off would make its next delete one nothing undoes (the same
  reasoning as `operationLog.enabled`).

## S3 buckets that keep versions

S3 has no trash, so a delete there is permanent, but a bucket with versioning on keeps the deleted bytes as older
versions, still billed. `S3VersionsNote.svelte` says so under the banner: one
`getS3BucketVersioning(sourceVolumeId, sourcePaths[0])` at mount (a delete stays in one folder, so one bucket), rendered
when the answer lands, as a `role="status"` line so a late arrival is announced without taking focus.
`bucketVersionsNoteKey` (in `delete-dialog-utils.ts`) picks the words: `enabled` and `suspended` each have their own (a
suspended bucket kept only the versions made while it was on, hence "can stay"), `off` and `null` show nothing.

- ❗ **It never holds the dialog up**, and confirm doesn't wait for it: the note is information, not a gate.
- ❗ **Every failure is silence**: not an S3 volume, the account root, a refusal, a timeout, or a thrown IPC (the call
  runs inside a `then`, so even a mock missing the export lands in the quiet path). The backend asks S3 once per bucket
  per connection and caches it (`crates/cmdr-s3/DETAILS.md` § "Buckets that keep versions"), so asking on every dialog,
  local ones included, costs no request.

## The home folder refuses up front

Deleting, trashing, moving, or renaming the person's own home folder, or a folder holding it, is refused by the engine
(`crates/cmdr-operations/src/delete/DETAILS.md` § "The home folder stays"). The frontend asks BEFORE any confirm UI:

- **The openers ask** `checkHomeFolderGuard` through `file-explorer/pane/navigate/home-folder-guard.ts`
  (`passesHomeFolderGuard`): the delete opener (`file-operation-commands.ts`, the search-results one too), the move
  opener (`transfer-dialog-opener.ts`), a drag-and-drop move (`drag-drop-controller.svelte.ts`), and a FOLDER's rename
  editor (`rename-flow.svelte.ts`'s `activateWhenNotHome`, which waits for the answer; a file opens at once). Refused,
  the error dialog opens in the confirm dialog's place (`DialogState.showHomeFolderRefusal`), or an MCP request gets a
  typed `homeFolder` refusal. So the confirm view never renders, and no Enter can act before the answer.
- **Files alone skip the question** (`holdsFolders: false`): a file is never the home folder, and a symlink to it isn't
  refused either. Only the openers whose rows carry real kinds pass it (the listing and search-results delete and move
  openers); a drop's kinds can be unknown, so it always asks. At 200,000 files the question cost seconds (#1948).
- **The words** are `errors.write.homeFolder*` (one family per action: `homeFolder` for delete, `homeFolderMove`,
  `homeFolderRename`), built by `homeFolderMessage` (`../transfer/refusal-error-messages.ts`), the same the error dialog
  shows when a start skipped every dialog (MCP, an AI suggestion). The path renders in `<code>`, escaped. An instant
  rename refused in a toast says the rename title alone (`mutation-error-messages.ts`).
- **The delete dialog's own refusal mode is a backstop** for an answer that never came: its scan preview refuses too
  (`startScanPreview` answers `{ refusal: { type: 'home_folder', … } }`), `delete-scan-state` keeps it as
  `homeFolderRefusal`, and `DeleteDialog` swaps its body for the words and its footer for Close (Enter and an MCP
  `dialog_confirm` press nothing).

## What a permanent delete can't take whole

The walk's completion names the selected items holding a folder Cmdr can't change, or something locked
(`crates/cmdr-operations/src/delete/DETAILS.md` § "A folder we can't change refuses the whole delete"). In permanent
mode the dialog then shows why in place of the confirm UI (`foldersNotWritableMessage`, the words the error dialog has
too).

- **It names the items**: the first three of each kind and "and N more", since "Can’t delete 1 of 2 items" alone leaves
  the person to find out which one. Names over 40 characters lose their middle (`../transfer/short-item-name.ts`).
- **Cancel is the default button**, so a Return meant for the Delete that was there a moment ago deletes nothing.
- **One locked item alone** is named with its path instead, the error dialog's words (`lockedItemMessage`): the lock can
  sit deep inside the picked folder (`BlockedDeleteSource.lock`), which is also what "Show in Finder" shows.
- **"Delete the other 2"** starts a delete of exactly the paths left (`onDeleteOthers`), with the dialog's own preview:
  the backend takes the others' part of that walk, so a file that landed in one of their folders since stays. It asks
  about each item again right before it removes the first, so one locked since then stops the delete whole. ❗ It's
  offered only when every blocked path is found among `sourcePaths` (`blockedDelete`): one that isn't would be deleted
  as one of "the others".
- **The selection stays** after Cancel: nothing started. A delete on another drive, or one pressed before the walk's
  answer, does start, and its refusal opens the error dialog, which offers no others. The selection stays there too
  (`wasRefusedWhole`), so the person can take the named items out of it.
- **The trash switch stays**, since a trash takes such a folder along (a Locked item it refuses, by name). Flipping it
  brings the confirm UI back.
- An agent's press goes through to the start, whose refusal tells it why.

## In the trash already

F8 there asks about a permanent delete (`trashRoutingForPaths` answers `permanentDeleteAlreadyInTrash` for the very
items), with a banner saying why. The menu bar greys "Move to trash", the right-click menu offers "Delete permanently"
in its place, and `paneOffersTrash` says no, all by `pane/volume/trash-place.svelte.ts`, which asks the backend once per
folder.

## Folders on a share may be links

A network share the OS mounted shows a link to a folder as that folder, so a delete there can take files nobody picked.
The engine refuses such a start (`crates/cmdr-operations/DETAILS.md` § "Links a share hides"); the dialog says it first.
`delete-scan-state` asks `checkHiddenLinks` beside the walk, for a selection with a folder on a volume with no trash.
The question may connect to the share, where that's switched on, so it never holds the walk or the dialog up.

- **The person switched the direct connection off**: the body and the footer change to a refusal, with "Turn on direct
  connection" as the default. It closes the dialog, runs the one "Connect directly" flow, and opens the same dialog
  again once connected (`dialog-state.handleDeleteConnectDirectly`). No connection, no dialog: the flow says why.
- **Nobody can tell** (`serverTooOld`, `sameFolder`, which names the two folders that are one, `signInNeeded`,
  `notReachable`): a warning over the usual dialog, with "Connect directly" where that could help. Delete then carries
  `acceptHiddenLinks`, because the person saw the warning.
- **A Delete pressed before the answer** starts without it, and the engine's refusal opens the error dialog instead
  (`../transfer/DETAILS.md` § "Folders that may be links").
- ❌ **An agent's press never accepts**: it goes to the start, whose refusal tells it why.

## Scan-preview detail

`data-scan-state` on `.scan-stats` (`counting` | `done`) is the only "counting done" signal; tests and MCP wait on it. A
walk that stopped with nothing counted renders no `.scan-stats` (below).

The confirmation dialog starts a scan preview for deep file/dir/byte counts and shows running tallies, the current
scanning directory, and a throughput readout from `ScanThroughput` (`../scan-throughput.ts`). For trash, the scan is
cancelled on confirm. For permanent delete, the scan must complete first (the progress dialog shows the scanning phase
if needed).

**Where it lives.** `delete-scan-state.svelte.ts` (`createDeleteScanState`) owns the walk: the four listeners, the
tallies and throughput, `scanStarted`, and the online-only answer (`onlineOnlyFoundByWalk`, `onlineOnlyAnswer`,
`ONLINE_ONLY_ANSWER_TIMEOUT_MS`, and the agent hold below). It takes its inputs as getters, the
`transfer-scan-state.svelte.ts` shape. `DeleteDialog` keeps `handleConfirm`, Shift-hold, and the `confirmed` flag, so
only the dialog decides whether teardown frees the preview (`scan.freePreview()`).

**Why confirm awaits `startScanPreview`.** The same shape as `TransferDialog`'s own `scanStarted` await: an operation
dispatched before the backend holds the preview finds nothing to claim, so it re-walks the tree concurrently with the
walk `startScan` already began. The preview id is the dialog's own (`crypto.randomUUID()`, minted before the IPC), so
the listeners match the walk from its first event.

**Cancel, ×, and Escape stay live while a confirm waits** (#1950). The IPC carries every source path, so a huge
selection takes seconds. `handleCancel` sets `cancelled`, frees the preview by its id (the backend tombstones one it
hasn't registered yet), and closes; the waiting confirm sees `cancelled` or `destroyed` and deletes NOTHING. Only once
`confirmed` (set right before `onConfirm`) does `handleCancel` do nothing. Pinned by
`DeleteDialog.cancel-pending.svelte.test.ts`.

**A walk that stopped says so** (`countStopped`, #1358). A scan error (the watchdog's timeout included) or a refusal
other than the home folder's leaves the tallies short of the selection. With nothing counted, the dialog shows
`countStoppedNothing` in place of `.scan-stats` (so no `data-scan-state` either); with some counted, it keeps the tally
and adds `countStoppedPartway` under it. A cancel isn't a stop: it only follows a close. _Why:_ on a Windows `subst`
drive and on `\\localhost\C$` the dialog read "0 bytes / 0 files", which reads as "nothing to delete". Why that walk
stopped there is still open (the issue is unreproduced; the walk's `scan_preview` / `scan_watchdog` log lines around the
confirm say which).

**A dismiss can land before the scan is under way.** The start is async (four listener registrations, then the IPC), so
`startScan` reads its props before the first await, and a dialog that closed keeps no listener and no preview it
started. Why a prop read after unmount throws, and the rule both scanning dialogs follow: `../DETAILS.md` § "A dialog's
async start can outlive it".

**Who consumes the walk.** A permanent delete waits for it in the BACKEND (`scan_bridge::await_claimed_preview`) and
consumes the cached result rather than re-walking. Trash consumes nothing: `trashItemAtURL` is atomic per top-level
item, so `trash_files_start` frees the preview outright rather than leaving an ownerless walk running. Scan events still
carry index-derived `expectedFilesTotal` / `expectedBytesTotal`; the scan phase turns a known total into a small
counting bar and a time left (`../scan-progress.ts`), never a write-phase-sized bar, which read as "already deleting".

## Edge cases

- **Dangling symlinks**: `symlink_metadata()` instead of `path.exists()`. A dangling symlink (target deleted) is still a
  valid item to trash/delete.
- **A link to a folder** (a macOS symlink, a Windows junction) lists as a folder, but the title counts it as a file
  (`generateDeleteTitle`): only the link goes, and the scan's count line counts it as one file, so the two agree
  (#1432). The link notice says "link" on Windows, where the listing can't tell a junction from a symlink, and "symlink"
  elsewhere.
- **Locked files**: `trashItemAtURL` refuses a Locked item, and so does a permanent delete. Both say so and suggest
  unlocking via Finder. A delete says it up front (§ "What a permanent delete can't take whole"). For one item its title
  names what's locked and its message has the path, since it can sit deep inside the picked folder (`fileLockedMessage`
  in `../transfer/transfer-error-messages.ts`); any other refused permission names its item in the title too. The trash
  reads it as `TrashRefusalKind::Locked` (backend `delete/DETAILS.md` § "What a batch trash reports").
- **No-trash volumes**: detected proactively via `supportsTrash`. The dialog forces permanent mode and shows a warning.
  If `trashItemAtURL` unexpectedly fails on a "supports trash" volume, the per-item error suggests Shift+F8.
- **Partial failures**: the operation continues; successful items stay deleted/trashed, and a batch trash whose items
  were ALL refused ends as a `write-error` the `TransferErrorDialog` renders. A batch that took some and was refused the
  rest ends as a completion carrying `refused` (`{ itemCount, reason }`, the backend's `strongest_refusal`), and the
  frontend says both halves: the completion toast drops from success to `warn` and keeps its Undo, and a second `warn`
  toast beside it names how many items stayed and why. That sentence is `errors.write.trashRefused.message.<reason>`,
  the error dialog's own wording (`composeTrashRefusedToast` in `transfer-complete-toast.ts`), so the partial ending
  can't drift from the total one. It rides a toast of its own because the completion sentences carry no terminal
  punctuation to append to, and no locale would agree on which mark to add. Several reasons in one batch each get their
  own sentence (`trashRefusedReasons`, off `byReason`).
- **An item that may be deleted for good** (Windows' Shell said "done" and named no Recycle Bin item): its own `warn`
  toast (`may-be-deleted-toast.ts`) names it once and stays until closed, from every ending a trash has (dialog, queue,
  cancel, the rename dialog, a synchronize run that stopped with an error). That trash offers no Undo
  (`TrashedItems.canBePutBack`), and the operation log says why.
- **A cloud drive refused the trash** (cmdr-reports#164; backend `delete/DETAILS.md` § "A cloud drive refuses the
  trash"): OneDrive refuses Cmdr's trash for files Cmdr didn't create, and the backend tries its own fallback first.
  What still stays comes back with `finderMayTrash` (the error's, or the partial completion's `refused`). Where the
  `askFinderToTrash` capability is on, the error dialog renders `AskFinderOffer.svelte` under the message, and a partial
  ending raises `TrashRefusedToastContent.svelte` (persistent, since it carries a choice) in place of the plain refusal
  toast, even beside a progress dialog kept open on its done state (which can't offer it). The click is "Ask Finder to
  delete" plus "Always do this" (`fileOperations.trashThroughFinder`, also in Settings > Advanced > File operations): a
  new trash of exactly those paths with `askFinderToTrash: true` (the dialog through `handleTransferErrorAskFinder`, the
  toast through `askFinderAfterPartialTrash`, in the background while the progress slot is taken). A trash this window
  only ADOPTED offers the same toast (`trash-refused-toast.ts` is the one raise), and its click starts the trash in the
  background from the items' own folder (`askFinderWithoutBirth`), since an adopted view has no birth context. In the
  dialog, "Ask Finder to delete" is the one primary action and Close goes secondary; Enter still closes. Every other
  trash start sends the setting's value (`ask-finder.ts::mayAskFinderUnprompted`). The deliberate click is what makes
  macOS's one-time "control Finder" prompt expected. ❌ The copy never sends anyone to Finder themselves: Cmdr does it.
- **Items already gone** (another app moved or deleted them, often while the pane still showed them; ERR-X84HN): the
  backend counts them as done and completes, with `alreadyGone` (`{ itemCount, totalCount, name }`) on the completion
  (backend `delete/DETAILS.md` § "An item that's already gone is done"). The frontend raises a five-second `info` note
  (`already-gone-toast.ts` + `AlreadyGoneToastContent.svelte`), naming the item for one and counting for several, with
  "Never show this again", which turns `fileOperations.showAlreadyGoneToast` off (back on in Settings > Advanced > Hints
  and warnings). When EVERY item was gone, `planCompletionToasts` drops the "Delete complete: 0 files" sentence and no
  trash Undo is remembered, so the note speaks alone. Both panes refresh on the completion as after any delete, which is
  what takes the stale row away. ❌ Never an error tone, and ❌ never a log above info: warn reaches error-report
  bundles, and an ERROR auto-sends one.

## The two actions' words per OS

Each OS reads its own words for the trash (vocabulary: `docs/style-guide.md` § "Platform vocabulary"). On Windows the F8
action's LABEL is "Delete" (File Explorer's word) while every sentence names "the Recycle Bin"; so wherever a surface
offers both actions, side by side or in turn, the permanent one says "permanently" ("Delete permanently", "Delete the
rest permanently", "Delete 3 files permanently"), or the two read the same. The dialog's switch names the place ("Move
to the Recycle Bin"): "Delete" on an on/off switch would read as deleting on or off.

- Gotcha: a sentence that names a button names its WINDOWS label on Windows. The online-only notes say “Delete
  permanently” there, because the dialog offers only the permanent delete and the trash button already reads "Delete".
- `trash-labels-per-platform.test.ts` holds every surface pair (dialog button, function-key bar, palette, File menu,
  sources-gone button, suggested-ops chip and button, rename-conflict buttons, progress title) to two distinct labels on
  each OS. A new surface offering both actions joins its `PAIRS`.

## Undo and go-to-trash (the trash completion toast)

`TrashCompleteToastContent.svelte` replaces the plain string toast when a TRASH completes and a journaled operation id
is available. It carries two actions and, deliberately, no third.

**Why Undo lives here.** The rollback engine could always reverse a trash: a trash row records the OS's own in-trash
location (`resultingItemURL`), and its inverse is a pinned restore-move back to the source
(`crates/cmdr-operation-log/src/rollback.rs`). What was missing was a surface at the moment it matters. The operation
log can roll a trash back, but nobody has it open three seconds after a mis-keyed F8, and the queue's Rollback button is
a different thing entirely (cancel-an-in-flight-op-and-undo-its-partials, gated on running/paused).

**Edit > Undo move to trash** (`edit.undoTrash`, also in the palette). The toast's Undo is mouse-first and gone after
ten seconds, so the same action has a second home. `raiseCompletionToasts`
(`file-explorer/pane/dialogs/dialog-state.svelte.ts`) records each finished trash with
`rememberTrashForUndo(operationId, { sourcePaths, itemCount, canBePutBack })` and gives its toast the id
`trashCompleteToastId(operationId)`; `undoLastTrash` reverses the newest one through `runTrashUndo` and takes that toast
down so its Undo can't run twice. `runTrashUndo` forgets the trash whichever surface ran it, as it STARTS: a second undo
could only be refused, and what one couldn't put back won't come back on a retry. Decision: session-only, newest only.
An "Undo" that reached back to yesterday's trash would surprise more than it helps, and the operation log already rolls
back any journaled trash. No default key: ⌘Z is the text Undo, owned by the Edit menu's predefined item.

**It behaves like macOS's own Edit > Undo**: always in the menu, greyed out with nothing to undo, and otherwise named
for what it puts back. Every change to the remembered trash pushes `trashUndoTarget()` through `updateUndoTrashMenu`
(`null` greys it out; `one` names it, `many` counts it, `unknown` keeps the plain words) and Rust renders the label
(`menu/DETAILS.md`). `unknown` is the batch the OS refused part of down to ONE item: the completion counts refusals but
doesn't say which item went, so the label won't guess a name. The palette follows the same state: the row is hidden by
the `trashUndoAvailable` condition and named by `trashUndoCommandLabel`. A language rebuild re-pushes through
`resyncTrashUndoMenu`. With nothing remembered, `undoLastTrash` does nothing at all (only a stale click or a rebound key
reaches it then), which is why no "nothing to undo" toast exists.

**A trash the trash no longer holds is said plainly.** The rollback engine reports an item gone from the trash AND from
its old place as a `vanished` skip (`crates/cmdr-operation-log/DETAILS.md` § What counts as already gone), and
`trashUndoOutcome` keeps those apart from items that stayed in the trash: all gone reads "Nothing to put back: the items
were no longer in the trash.", some gone appends "N items were no longer in the trash." Cmdr itself never empties the
trash, so this is the only way the app learns the items are gone.

**Decision: no "delete permanently" button.** The toast renders after every trash, including the ones the user is glad
they can take back, and a one-click irreversible action on a transient surface that appears that often is a misclick
away from the one operation the journal marks never-rollbackable. Permanent stays a choice made in the delete dialog,
where Shift flips it in place. `TrashCompleteToastContent.svelte.test.ts` pins the button set so the third button can't
arrive by accident.

**Undo mechanics** (`trash-undo.ts`). `undoOperations([operationId])` resolves only once every inverse has run, with the
full tally, so there's no polling. Each inverse is a queued managed operation, so it waits out anything already working
the volume and can take a while: hence a PERSISTENT progress toast rather than a transient one, replaced by a fresh
transient toast at the end (`addToast` replaces content and level in place, never dismissal or timeout).

The honesty rule in `trashUndoOutcome` mirrors Ask Cmdr's rename undo: anything left behind outranks what came back. A
refusal is counted apart from `skipped` because it carries no per-item numbers at all (`RollbackRefusal` is a typed
union: unknown op, already rolling back, already rolled back, not rollbackable, volume unavailable). Per-item skips are
the likelier outcome and are not refusals: drift, an occupied restore target, or an unverifiable precondition all leave
an item in the trash on purpose, because a rollback never overwrites. An undo that ended before it got to every item
(`stoppedEarly`: someone canceled it in the queue) is in no count at all, so its toast adds a sentence and is never a
success.

**Go-to-trash mechanics** (`go-to-trash.ts`). Two entries, differing in what they know:

- `goToTrash(explorer)` (the `file.goToTrash` palette command) resolves the trash of the FOCUSED PANE's volume, so
  standing on an external drive opens that drive's trash.
- `goToTrashedItems(explorer, operationId, fromPath)` (the toast button) reads the recorded in-trash path out of the
  journal and lands the cursor on the item, falling back to the volume trash when no location was recorded or the
  journal read throws.

Both first ask `openTrashView` (`open_trash_view`): where the OS draws the trash itself, no folder a pane lists, it
opens there. Today that's Windows' Recycle Bin, opened in File Explorer when the drive keeps one; macOS and Linux answer
`noView` with no I/O and take the pane path above. Asked first in the toast too, since the journaled place of a Recycle
Bin item is a `$R…` name in `$Recycle.Bin`, nothing a pane should land on (#1332, the decision:
`crates/cmdr-operations/src/delete/DETAILS.md` § "Windows: the Recycle Bin").

Neither entry throws. The toast calls `goToTrashedItems` with `void`, so a rejection would escape as an unhandled one
and auto-send an error report for what is usually a slow drive: `get_trash_dir` answers `MutationError::TimedOut` after
2 s. A failed trash lookup shows the shared `locationUnreachableToast` and logs at info.

Reading the journal requires waiting out `write-settled` first: item rows are buffered in memory and flushed in the
finalize barrier, so a read at completion time comes back empty (`../settled-operations.ts`). Rows come back `seq ASC`
across all row roles, so a trashed folder interleaves `searchOnly` leaves among the `rollbackUnit` rows; only the latter
are the user's own top-level items.

**Gotcha: the resolver answers for a VOLUME, not an item.** `get_trash_dir` asks Cocoa
(`URLForDirectory:inDomain:appropriateForURL:create:`), which resolves the URL's volume and therefore refuses a path
that doesn't exist — and the paths asked about are routinely gone (the item was just trashed away). The Rust side walks
up to the nearest live ancestor for exactly that reason; see `crates/cmdr-operations/src/delete/trash.rs`.

**Gotcha: revealing a trashed dotfile throws.** `explorer.moveCursor(pane, name)` throws when the name isn't in the
visible listing, and a dotfile isn't with "show hidden files" off. The navigation has already happened by then, so
`revealFileInBestPane` catches and logs it (`../../file-explorer/navigation/DETAILS.md` § `PaneRevealAPI`): the user is
in the right trash, only the cursor didn't land.

**The adopted path keeps the plain toast.** A window that ADOPTED an operation it never started
(`../../file-explorer/pane/file-operations/adopted-operation.svelte.ts`) has no birth context, so it has no source
folder to fall back to and no business acting on panes it didn't aim. It reports the trash and stops there; the undo
stays reachable from the operation that started it.

**Platform reality.** Linux has no single trash per volume before an item lands (`get_trash_dir` answers none there), so
`goToTrash` has nothing to open; the toast's `goToTrashedItems` lands on the recorded in-trash item when Linux's arm
read it back (`crates/cmdr-operations/src/delete/DETAILS.md` § "Linux: the XDG trash"). Both degrade to their fallbacks
rather than being gated on the platform.

## Cloud storage: when a trash opens the delete dialog

`~/Library/CloudStorage/<provider>/` is Apple's location for third-party File Provider drives, and a provider there
evicts files it has uploaded, leaving a placeholder macOS marks `SF_DATALESS` (Finder: "online-only"). The Trash is a
folder on the boot volume, so trashing one of those DOWNLOADS it first. That download is the whole reason this routing
exists, ❌ not the refusals macOS sometimes gives instead: a 111 kB file cost half a second, a folder holding 50 GB of
evicted content would cost the lot, to fill a folder the person is about to empty. Rationale and evidence:
`crates/cmdr-operations/src/delete/cloud_trash.rs`.

So `openDeleteDialog` (and its search-results twin) asks `trashRoutingForPaths(sourcePaths)` before it opens anything.
The answer has two fields:

- Either delete variant of `routing` → `cloudOnlineOnly: 'all' | 'mixed'`, `isPermanent` forced, `supportsTrash` dropped
  (which is what hides the in-dialog switch). `DeleteDialog` renders the online-only banner in place of the generic
  no-trash one, so a person who pressed Trash reads why they're being asked about a delete, and confirm dispatches the
  same permanent delete Shift+F8 would have. The extent picks between two whole messages
  (`fileOperations.delete.cloudOnlineOnly{Mixed,All}Warning`): they differ in their opening sentence and in the ways out
  they can name, since "deselect all online-only files" would leave nothing selected once everything is evicted.
  `ONLINE_ONLY_EXTENT_BY_ROUTING` in `file-operation-commands.ts` is the one mapping, keyed by `TrashRouting` so a new
  variant is a compile error rather than a banner that quietly stops appearing.
- `folderMayHoldOnlineOnly` → the answer isn't final. `SF_DATALESS` lives on files, so a selected FOLDER can only be
  judged by walking it, and the dialog's scan preview is that walk (`scan_walker.rs`'s `OnlineOnlyWatch`). Its
  `scan-preview-progress` / `-complete` events carry `onlineOnlyFound`, and the dialog flips itself the moment one
  reports a hit: banner in, switch out, confirm button becomes the delete. ❌ Never a second walk for this. ❗ A walk
  hit always renders the MIXED banner: the event is one boolean for the whole subtree, so it says nothing about the
  files beside the evicted one, and a folder with one evicted file among ordinary ones is the ordinary case.

**Confirm waits, but only here.** With `cloudFolderMayHoldOnlineOnly`, `handleConfirm` holds on `onlineOnlyAnswer` (a
spinner rides inside the confirm button meanwhile) so a press landing mid-walk can't settle the question by luck. One
hit is the whole answer, so a progress tick releases it and a 50 GB folder needn't finish counting. If the answer says
online-only, the confirm is HANDED BACK rather than run: the button said "Move to trash" and now means a permanent
delete, and nothing undoes that one. Everywhere else confirm stays exactly as instant as before.

**An agent waiting on that press is told to hold.** Before the wait, a press an agent made (a `dialog_confirm`'s
`mcpRequestId`) sends `holdOperationStartReply(id, ONLINE_ONLY_ANSWER_TIMEOUT_MS)`, which moves the MCP round-trip's
deadline out by that much (the Holds bullet in `crates/cmdr-tools/src/actions/DETAILS.md`). Without it the agent's 10 s
start budget ran out mid-walk while the trash still went ahead, so it got a timeout and no `operationId`. The id can't
be minted earlier: until the walk answers, the press may yet start a trash, a delete, or nothing at all.

**A handed-back press says so** (`handedBackForOnlineOnly` → `fileOperations.delete.cloudOnlineOnlyHandedBack`). The
dialog stays open and changes shape under the person's finger, so without a line saying what happened the press reads as
a dead button. It renders last in the body, directly above the button whose meaning changed, as a `role="status"` region
that announces without stealing focus, and the next press clears it. ❌ Not the `blockedReason` shape onboarding step 3
uses: that's a tooltip on a control the person isn't hovering, and it explains a press BEFORE it happens, while this one
explains a press that already landed.

❗ **An answer that never arrives means the TRASH.** A thrown IPC, a backend timeout, a scan that errored or was
cancelled, and `ONLINE_ONLY_ANSWER_TIMEOUT_MS` all leave the dialog on today's behavior, because attempting a trash and
getting the typed refusal is recoverable while a permanent delete isn't. The timeout is generous on purpose: a real walk
of a big tree legitimately takes a while, and giving up early runs the download this avoids.

Three things belong to the backend and must not be re-derived here (`crates/cmdr-operations/src/delete/cloud_trash.rs`,
DETAILS § "A trash of online-only cloud content becomes a delete"): which locations count, the all-or-nothing rule
across a mixed selection, and symlink resolution (`~/Dropbox` is a link into the same drive).

The question is asked for Shift+F8 too, not only F8: the dialog's own switch could otherwise flip a permanent delete
back to a trash and walk straight into that download.
