# AI suggestions details

Pull-tier docs for `lib/suggested-ops/`. Must-knows live in `CLAUDE.md`. The backend service:
`crates/cmdr-suggested-ops/DETAILS.md` and `apps/desktop/src-tauri/src/suggested_ops/DETAILS.md`.

## Why the disclosure is shaped this way

We do not trust the agent. A suggestion can be formally valid and factually hallucinated, and nothing in the app can
tell which, so the dialog's job is not to vet the suggestion; it is to lay it out for the user to decide. Everything
here follows from that.

**The AI's words and Cmdr's facts sit side by side, and only the AI's are labelled.** `AgentReason` leads the rationale
with a bold "Why:" on the same line (David's call, 2026-10-26): short to the eye, with a tooltip saying these are the
AI's own words, and a screen reader hears "The AI's reason:" in its place, so the source is named on every channel.
Cmdr's facts go unlabelled: the source and the full destination in a `From` / `To` list right under the header, each
volume as a soft pill with the volume picker's own icon (`VolumePill`, `getIconForVolume`), and the live Size and Last
modified columns. The juxtaposition is the mechanism: a user checks a claim against something the agent could not
invent. An unlabelled rationale would read as a finding, which is exactly the failure this surface exists to prevent.

**Top to bottom is the order a decision is made in** (`SuggestedOpsGroup.svelte`): the action and the title, the file
count, and the pills that change the answer on one header row (wrapping inside a pill when a reason runs long); the
facts; the AI's reason; the file list; then, on one row under it, the undo note on the left and Reject with reason…,
Reject, and the action button on the right.

**"Reject with reason…" tells Ask Cmdr why** (`RejectWithReason.svelte`, #1927), on file groups and server cards alike.
The button opens a `Popover` holding a `TextArea` that takes focus; ⌘⏎ (Ctrl+Enter off the Mac, exactly that combo,
`holdsOnlyPrimaryModifier`) or the popover's Reject sends the reason through `rejectGroup(groupId, reason)`, and Escape
or a click outside closes it without saying no. Its keydown stops propagation, since the dialog reads ⌘⏎ as its own key.
An `InfoTip` beside the button says why a reason helps. Under the field, a note says the reason is remembered and goes
to the AI service with every message, so passwords stay out (`aria-describedby`): the backend takes out what it can
recognize, and a plain word isn't that. When it took something out, `rejectGroup` puts a `ReasonNotice` above the list
(`reasonNoticeFor`), calm where a lost decision's is an alert. The field's `maxlength` is `REJECT_REASON_MAX_CHARS`
(`suggested-ops-copy.ts`), mirroring the backend cap that actually gates it. Where the reason goes and how it's kept
from reading as instructions: `apps/desktop/src-tauri/src/agent/suggestion_answers/DETAILS.md` § What the user's answer
teaches the agent.

**The title leads with the action** (`actionKey`, through the `suggestedOps.groupTitle` frame so a verb-final language
can reorder it, in the accent text color: "Move", "Move to Trash", "Delete", "Add a server"), so what happens reads from
the title alone rather than from the warnings and the button (David, 2026-10-28). It names the action that would really
run (`shownVerb`), so a trash on a drive with no Trash reads "Delete". A sweep opens with a heading for the groups under
it, in words (`sweepWhen`: "Suggested 15 minutes ago", "Suggested yesterday at 14:04", the user's date format for
anything older, with the exact moment in a tooltip), then the sweep's own reason. A lone sweep from the last ten minutes
gets no heading (`sweepHeadingHidden`): the user just asked for it, and the line would say nothing.

**The approval note is a warning the user can close for good.** "The agent suggested the actions below. Apply them only
if you agree." opens the dialog in the house warning look, only while there are suggestions to approve (never over the
empty list or a read that didn't come back), and its × sets `suggestedOps.suppressApprovalNotice`, the same
suppress-switch pattern as the other hints in Settings > Advanced > Hints and warnings, which is where it comes back.
Each group is a `SectionCard`, the settings window's grouping (David, 2026-10-28); the pills inside step back to
`--color-bg-primary` so they read against the card's `--color-bg-secondary`.

**The button names the action** (`approveKey`): "Move 4 files", "Move 5 files to Trash", "Delete 3 files", "Extract 2
archives", and the count is what would actually run (`approvableCount`, from the selection). It never changes wording
with the list's state. An irreversible group's button is the `danger` variant, so the one press that can't be taken back
looks like it.

**Every action button is as wide as the widest one in the dialog** (`SizedLabel`, David, 2026-10-28), so the buttons
line up down the dialog however their labels differ. Each label holds every group's current label stacked in one grid
cell, all but its own `visibility: hidden`, so the browser sizes the cell to the widest at the user's own font and text
size, with nothing measured in script. The dialog hands each group the list (`actionLabels`). Reject is one label
everywhere, so it's the same width without help. (A CSS `subgrid` can't do this: the groups sit in different sweeps and
the buttons in different subtrees.)

**The undo note says why** (`reversibilityKey`): "You can undo this: they go to the Trash", "…: Cmdr can move them
back", "…: Cmdr deletes the copies", or "This can't be undone: …" in the error color. It sits under the list on the
left, beside the buttons, so it's the last thing read before the click and fills the row the buttons leave empty.

**Reversibility is disclosed, never enforced.** The note renders whatever `Reversibility` says, including a permanent
delete. Refusing the group there would be an agent-specific safety behaviour on the execution path, which the guiding
principle rules out: an approved op is a user-started op.

**Decision: a trash on a drive with no Trash is offered as the permanent delete it would have to be** (`runsAs`, David,
2026-10-28). Trashing there can't work (the OS refuses every item and nothing happens), and a user-approved action
shouldn't end in a no-op, so the group says "Delete" in its title, its button is the red "Delete N files", its undo note
says it can't be undone, and a "This drive has no Trash" pill says why. `shownVerb` / `shownReversibility` turn the verb
into what runs, in one place. Approve sends the `runsAs` the review showed, and the backend deletes only when that and
the drive still agree (`apps/desktop/src-tauri/src/suggested_ops/DETAILS.md` § What the review reads beside the agent's
words).

**What's about the destination sits beside it.** "A link sends the files to another drive: …" (a `link` glyph;
`destinationLandsOn`, re-checked at every read: `apps/desktop/src-tauri/src/tools/DETAILS.md` § "An agent's path"),
"Cmdr will create this folder" (after a `folder-plus` glyph), "The target isn't connected", and "Cmdr couldn't check the
target folder" follow the target path in the `To` row rather than crowding the header's pills.

## The file list

Every group shows its files right away (`SuggestedOpFiles.svelte`): the first `INITIAL_ROWS` (10), then "Show 20 more"
and "Show all N" right under the list, then the group's footer row: the undo note and the buttons (the group hands them
in as the `undoNote` and `actions` snippets). The list is a `ColumnList` with `grid` semantics (a Tab stop with a
cursor; its rows hold checkboxes, which the grid keeps from taking focus) over a windowed source whose `count` is the
rows shown. The frame is sized to exactly the shown rows up to `MAX_VISIBLE_ROWS` (20) and scrolls past that, so "Show
all" on 60,000 rows is a 20-row viewport drawing a window, never 60,000 DOM rows.

**Rows read like file rows**: the icon from the shared icon cache (keyed `ext:<ext>` like the backend's
`derive_icon_id`), the name mid-truncated to keep the extension, then the facts. When every op shares one folder
(`sourceFolder` on the group), the folder is said once in the facts and the rows show names only; when they don't, the
facts say "Several folders" and a Folder column appears. A new name follows the old one after an arrow, for ANY verb
whose op carries one (a move or copy that renames on the way, not only a rename), and a screen reader hears "New name"
for the arrow. **A new name that's already taken where the file lands** gets a warning `StatusGlyph` after it,
"Something called “X” is already there" (#774). The live-facts read answers it per drawn row (`newName`: `free` /
`taken` / `unknown`, from one more bounded stat on the target volume;
`commands/agent/suggested_ops_live.rs::new_name_states`). It warns and never blocks: the run answers a collision with
the transfer's conflict prompt, as a clicked move would. A case-only rename that finds the file itself reads free; a
name another op of the group is about to vacate still reads taken, since it is right now.

**Sizes read exactly as the file panes show them**: the size column's own `formatSizeForDisplay` with the pane's options
(`listing.sizeUnit` and the 1000/1024 base), not `<Size>`, which forces the dynamic unit. A user who picked "MB" for
their panes sees MB here too.

**Size and Last modified are what the disk says now** (`rowFacts` in `suggested-ops-copy.ts`):

- **Live, unchanged**: the value, plain.
- **Live, moved since the suggestion**: a warning `StatusGlyph` beside the value, its tooltip "When suggested: X / Now:
  Y". A suggestion that recorded nothing has nothing to have changed FROM, so it never flags.
- **Gone**: "Moved or deleted" in the warning color, and its box unticked and disabled (David, 2026-10-28): it can't
  run. The review keeps the op (`missing`, with its stored status, since its window may scroll away), so the count
  leaves it out and approve sends it turned off as one more flip over the base. The engine re-checks every source
  anyway.
- **Couldn't check (or not checked yet)**: the creation snapshot in tertiary text behind a clock `StatusGlyph` labelled
  "From when the AI suggested this". No value at all says "Unknown". ❌ Never a zero: it reads as an empty file.

**A row another suggestion took over** (#1524; status `superseded` or `handledElsewhere`, the store's rule in
`crates/cmdr-main-db/src/proposals/DETAILS.md` § Two groups naming one file): its name cell says why ("A newer
suggestion covers this file" / "Another suggestion already changed this file"), and its box is unticked and disabled.
`isRetiredOp` (`suggested-ops-selection.svelte.ts`) is the one test: `flippedOn` answers `false` for it in every mode,
so the count, the header box, and the wire all leave it out. An `allExcept` counts down from
`totalOpCount - retiredOpCount`, and a taken-over row the disk also calls gone counts once. The store never moves such a
row whatever the wire says, so this is about honest counts, not safety. The live-facts re-check never touches a row's
status (it only fills `liveFacts` / `missing` / `takenNames`; the status comes with the page, so it changes on a
reload), so a taken-over row whose file comes back stays unticked (test "leaves a taken-over row unticked and counted
once through every re-check"). That same lag is why the count reads from `review.seenCounts` (the header's counts at
`seenRevision`) while the group changed under the review: a takeover elsewhere moves the fresh counts at once, but the
rows on screen still read pending until the reload, and the re-check calls them gone, so counting from the fresh ones
took them out twice (test "counts files another approval took over once while the change waits for its reload").

**A refused approval whose files are all gone** answers `sourcesGone`, worded apart from `nothingToRun` ("couldn't
read"): the backend tells the two apart from the stats themselves
(`../../../src-tauri/src/agent/suggestion_answers/DETAILS.md` § The approval bridge).

**Decision: the snapshot is the fallback, not the column.** The columns used to show only the creation snapshot, headed
"Size when suggested", which was honest but answered the wrong question: the user is deciding about the file as it is
NOW. The snapshot stays as the comparison point and the fallback, always labelled when it's what's on screen.

## The cursor, its keys, and where the dialog was

Each group's list has a cursor (#1929): ↑/↓ and the page keys move it, a click puts it on a row, and the list answers
the panes' own keys through the shortcuts system (`rowActionForKey` in `suggested-ops-row-actions.ts`, ❌ never raw key
checks, so a rebind applies). The pane commands act on the PANE cursor and are refused behind a dialog anyway, so the
list claims the keys itself and calls the path-based helpers:

- **Enter (`nav.open`) or a double-click**: close the dialog, then show the file in a pane (`revealPathInBestPane`,
  handed down from `+page.svelte` as `revealPath`, the same reveal as Ask Cmdr's tool lines). **Decision (David,
  2026-12-11): reveal closes the dialog.** The place memory below is what makes that cheap.
- **F3 / F4 / ⇧⏎** (`file.view` / `file.edit` / `nav.openInDefaultApp`): `openFileViewer`, `openInEditorOrExplain`, and
  `openWithDefaultAppOrExplain`, on the group's `sourceVolumeId`. The dialog stays up.
- **Space (`selection.toggle`)**: ticks or unticks the cursor row, through `toggleOp`, so a gone or taken-over row stays
  off.
- **A gone file opens nothing**: a toast says so (`suggestedOps.rowGone`).

**Where the dialog was survives a reveal and a restart** (`suggested-ops-place.svelte.ts`, persisted as
`suggestedOpsPlace` in `app-status.json`, debounced). Per group: the cursor row's PATH with its index as a hint, and the
list's scroll; plus the group last worked in. ❌ Never the index alone: rows load in windows and groups change as
they're decided. On open, a new group's first page loads around the remembered index (`loadFirstWindow`), then
`resolveRememberedIndex` puts the cursor on the path if that page has it, else on the old index, clamped (the nearest
row left). The list grows to show the row (`shown`), restores its scroll once, and the group last worked in takes focus.
A gone group is pruned on the next save; an unreadable place is an empty one, so an open never fails. Tests:
`suggested-ops-place.test.ts`, `suggested-ops-row-actions.test.ts`, `SuggestedOpsDialog.cursor.test.ts`.

## Scale: windows, live facts, and the wire

A group of 60,000 ops is legitimate, so nothing may grow with it.

**Where it lives.** `suggested-ops-reviews.svelte.ts` holds `suggestedOpsState` and the review registry (`GroupReview`,
`newGroupReview`, `reviewOf`, `rowSource`) at the bottom of the stack; `suggested-ops-live-facts.svelte.ts` (the rounds
below) and `suggested-ops-trigger.svelte.ts` (opening, paging, selection, decisions) both import it, never each other
(`import/no-cycle`). The trigger re-exports the registry, so the dialog, the gallery, and their mocks keep one import
path. What each approval answer means (`isRefusalToStart`, `isServerRefusal`, `decisionNoticeFor`) sits beside its
wording in `suggested-ops-refusal.ts`.

**The windows.** Each group has its own `GroupReview` in `suggestedOpsState.reviews`. `COUNT(*)` gives the total and
only the rows the list draws are fetched (`OP_WINDOW_SIZE`, centred on the request so scrolling either way stays
inside). `ColumnList` reports the drawn range through `onRangeChange` → `showRange`, which pages, then checks. A page is
fetched when ANY row of the range is missing (`windowHolds(start, end)`), ❌ never on `start` alone: that left the
bottom of the list blank whenever the range ran past the held page's end (regression test "holds every drawn row…"). One
page is in flight per group; a scroll made meanwhile is turned away, so a page that lands follows the range if it moved
(the list won't report the same range twice). A row whose window isn't loaded renders `ColumnList`'s placeholder and
`opAt` answers `null` rather than a neighbouring row. Opening the dialog reads every group's first page side by side
(`Promise.all`), so seven groups cost one round trip of latency, not seven.

**Live facts** are read for the drawn rows only, once per op per ROUND (`ensureLiveFacts` →
`liveSuggestedOpFacts(groupId, offset, limit)`, one call per contiguous span of rows not yet asked about): one bounded
stat per row the user actually sees, through the backend's shared stat budget. A page that lands after the list drew its
rows still gets them (the review remembers its last `range`).

A new round (`recheckLiveFacts`) starts whenever the held answers may be stale: on every `refreshSuggestions` (an
approval, a refusal that gave a group back, any `suggestions-changed`), and on every `write-settled` while the dialog is
open, since an approved group's files only move when its queued write runs, after the claim announced itself, and a pane
rename moves files too. The last answer stays on screen until the new one lands (no blink back to the snapshot label),
and an answer from an older round that lands late is dropped: `factsRequested`'s per-group set IS the round. Gotcha/Why
(#1524, ERR-BD64C): facts were asked once per dialog open, so a group whose files an earlier approval in the same open
dialog had renamed kept reading ticked, sized, and dated, even under its own "couldn't read any of these files" refusal.
The answer is typed:

- **A source that can't be asked at all** (`sourceNotConnected`, `sourceGone`) sets the review's `sourceUnreachable`:
  the group stops asking, and one line above the list says why its sizes and dates are from suggestion time, rather than
  a clock glyph on every row standing in for an explanation. "Show the new version" clears it and asks again.
- **Anything else** (a store refusal, an unknown group, a throw) un-marks the span, so the next scroll asks again, and
  is logged rather than surfaced: the labelled snapshot is an honest answer while the live one is missing.

**The wire, and the selection.** A group's selection (`OpSelection`) records only what the user flipped by hand, over
one of three bases:

- **`fromStored`** (a review opens here): the stored ticks. An op an earlier review turned off (its approval then
  refused to start) arrives `excluded` and opens unticked, so a reopened review keeps the user's "no" without loading
  every op to find it. A row's box flips into `exclude` (a pending op turned off) or `include` (an excluded op turned
  back on); the count is `liveOpCount - exclude + include`.
- **`allExcept`** (after the header's select all): every op row but `ids`, counted down from `totalOpCount`.
- **`only`** (after the header's select none): just `ids`.

Approving sends the base and the flipped ids, so the wire stays small in every direction at any group size: "all but
three", "only these three", and "what I left last time, plus one" of 60,000 are each a few ids. The header reads mixed
whenever the count sits between none and all; a group reopened with earlier "no"s starts mixed.

**Decision: select all / none exists, as flips over a base** (David, 2026-10-26). It replaced a deliberate "no deselect
all", whose reason was the wire: a one-mode "ids turned OFF" set would have had to enumerate 60,000 ids to say "none".
The `only` base removes that cost, so the affordance is cheap.

## A group that changes under an open review

The agent may re-propose a pending group while the user reads it. Two signals raise the group's `changedUnderReview`,
and the rows stay exactly where they are; the notice offers "Show the new version" (`reloadGroup`).

- **The event**: `suggestions-changed` with `reason: 'amended'` and that group's id.
- **The revision**: a re-read that finds the group's `revision` past the review's `seenRevision` (the revision whose
  rows are on screen). The counts are no signal: the user's own refused-to-start approval moves `liveOpCount` without
  changing the group. It catches a change while the subscription is down. Both stay.

❌ Never swap the rows silently: the user is midway through a decision keyed to row positions. Approve waits for the
reload (`canApprove`), and sends `seenRevision` with the selection, so even a race between a click and an amendment
refuses as `listChanged` rather than running rows nobody read. `reloadGroup` moves `seenRevision` to the new revision as
it loads the new rows.

**Decision: the notice keys on `reason`, never on `groupId` alone.** An amendment and the user's own approval carry the
SAME id. Keying on the id would raise "The AI changed this" the instant the user approved something. A test pins it.

**Decision: a reload keeps the selection.** An op the user turned off stays off if the new version still has it.
Clearing the set would quietly turn their "no" into a "yes" on the next approve, which is the unsafe direction. A stale
id (an op the new version dropped) costs nothing: the backend ignores ids outside the group's live set.

**A re-read never blanks the dialog.** Only the first read (no sweeps yet) shows the loading line; a refresh after an
event or a decision updates the groups in place, so no list loses its scroll position.

## The badge, and why it is a separate module

`suggested-ops-badge.svelte.ts` is mounted for the whole session; the dialog's state only exists while a review is open.
Folding them would leave the corner reading a store nothing populates until the dialog opens, so the indicator would sit
at zero forever.

It does two things that look redundant and are not:

- **Seeds once at startup**, because suggestions never expire. A group proposed last week is waiting before this session
  emits anything.
- **Subscribes**, because after that first read only being told moves it. ❌ Never poll.

A count it cannot read is logged and dropped rather than propagated: an approval that already succeeded must not fail
because a badge could not refresh. Neither half throws: window services start the badge with `void`, where a rejection
escapes as an unhandled one and auto-sends an error report.

## When a read or an answer doesn't happen

Every command wrapper throws a `SuggestedOpsFailure` (`suggested-ops-failure.ts`, a `TypedFailure`), ❌ never
`throwIpcError`. `SuggestedOpsError` is tagged by `type` and carries its cause in `detail`, with no `message`, so the
generic path kept only the variant name; the failure's message carries both.

- **A page read that throws sets that group's `windowError`.** The list says the files couldn't load and offers Try
  again, which calls `ensureOpWindow` for the same rows. The list only asks for rows when its range moves, so without it
  the rows would sit on their placeholder for good.
- **An Approve or Reject that throws re-reads FIRST, then sets `decisionNotice`.** The store is the only thing that
  knows whether the decision landed. The notice sits above the list, not in the group, because after the re-read the
  group may be gone.
- **The notice keys on the typed variant.** `approvalDidntFinish` means the approval worker died, so whether the claim
  committed is unknown: "check the operation queue before you approve it again". Every other variant is a refusal that
  lands before the claim transaction commits, so "try again" is safe
  (`agent/suggestion_answers/bridge/mod.rs::approve_and_execute`).
- **An Approve the engine refused to START gives the group back.** `refused`, `nothingToRun`, and `couldNotStart` all
  mean nothing ran and the group is `pending` again (`apps/desktop/src-tauri/src/agent/suggestion_answers/DETAILS.md` §
  "The approval bridge"). The reason shows under the group's buttons and sits in `refusals` by group id until that group
  is answered again or the dialog next opens. `refused` carries the `WriteOperationError` itself, so
  `suggested-ops-refusal.ts` words it through `getUserFriendlyMessage` with the verb mapped to the transfer wording.
  Only the two suggestion-only refusals carry `suggestedOps.refusal.*` copy.
- **Closing leaves the review state in place; the next open drops it** (`forgetLastReview`). Clearing `reviews` in the
  tick that unmounts the dialog pulls each row's op out from under its cells mid-teardown (Ark's checkbox reads
  `checked` on the way out), and the throw takes the main window down to its crash panel. Regression anchor:
  `SuggestedOpsDialog.close.test.ts`; the E2E dialog-inset sweep first caught it as a wedged app.
- **A re-read drops a gone group's review only after the flush that unmounts its rows** (`refreshSuggestions` awaits
  `tick()` first), for the same teardown read: approving a group used to crash the window the moment its move started.
  Regression anchor: `SuggestedOpsDialog.approve.test.ts`; E2E caught it as every spec after `suggested-ops-named-move`
  failing on the crash panel.
- **A row never loses its op while it tears down, whatever drops the review.** The two bullets above each kept ONE path
  from dropping a review in the flush that unmounts its rows; Debug > Soft dialogs opening one seeded state over another
  found a third (its seed swaps the whole store in one step), crashing with
  `undefined is not an object (evaluating 'op.status')`. The guard lives in `ColumnList` (`heldRowOf`,
  `apps/desktop/src/lib/ui/DETAILS.md` § ColumnList), so every list has it: a cell reads the row it drew. No user path
  is known to reach it today. Regression anchor: `SuggestedOpsDialog.rows-vanish.test.ts`.
- **Decision: Approve stays enabled while a group's rows are loading or couldn't load** (David, 2026-09-25, #155). Its
  count comes from `COUNT(*)`, so the button says exactly how many ops it approves even before any row shows. ❌ Don't
  gate Approve on the op window.

## The gallery preview

Debug > Soft dialogs opens the dialog store-seeded (`dialog-gallery/fixtures/store-seeded.ts`, `suggestedOpsFixtures`):
the patch sets `open`, `sweeps`, and pre-filled `reviews` (windows and live facts), so every row state shows without a
backend. The invoices move files three of its five under new names, so a move's `old → new` rows show beside ones that
keep their name. "Server cards" shows an SFTP add at a new address and a NAS host's edit with its shares line; "Server
cards given back" shows the same two refused. Seeded live facts show at once; the first drawn range re-asks them through
the `rowSource`, which answers the same facts, so nothing changes. Rows past a seeded window (the 60,000-file "Raw
camera files") page through the patch's `rowSource` (`suggestedOpsState.rowSource`, `null` in the app), which answers
`page` and `liveFacts` from the fixture: the real store has no fixture group and answers a total of 0, which emptied the
list on the first scroll past row 200 (regression test in `dialog-gallery/fixtures.test.ts`). Approve and Reject reach
the real store, which has no such group, so the dialog re-reads and shows what's really waiting; the row says so.

## A server card

A group carrying `server` (`addServer` / `editServer`, zero ops) is the same header → facts → reason → actions, with no
file list. The backend: `apps/desktop/src-tauri/src/agent/suggestion_answers/DETAILS.md` § Approving a server.

- **The header** keeps the server's name as the title, and where a file group shows its count it says "Add a server" or
  "Change server settings". The reversibility pill reads from `serverSettings` (`reversibilityKey`).
- **The facts are what the click saves** (`SuggestedServerFacts.svelte`, rows inside the group's own `<dl>`, so they
  read like From / To): Type (the Servers list's protocol label), then each `fields` row under the servers sheet's own
  label where it has one. An edit's changed rows show `old → new` (a screen reader hears "changes to"), unchanged rows
  plain, and an absent value says "Not set". `addressIsNew` puts an "A new address" pill beside the address: a fact Cmdr
  read now, beside an AI that may call it "your NAS". An SMB edit says under the facts how many saved shares on that
  host it changes (`sharesAffected`, counted when the card was read). Unlabelled, like every Cmdr fact; an add the AI
  picked by a name in the person's SSH config says "Matches testbox in your SSH config" there, under the real address,
  account, and key file, and an SFTP add with no key file says Cmdr will ask how to sign in. Only the rationale goes
  through `AgentReason`.
- **One input: the reason for a no** (David, 2026-12-23, #2038). Everything else on the card is read-only by design, so
  a password field can't appear, and none of the draft's fields could hold one
  (`crates/cmdr-main-db/src/proposals/DETAILS.md`). `RejectWithReason` takes the group's id and which kind of card it's
  on, never a text from the card: the AI or a stranger's server wrote those, and a prefilled or suggested reason would
  reach the agent's memory as the person's own words. The sample in the field is Cmdr's own, one for each kind of card.
  The backend takes addresses and passwords out of what was typed:
  `apps/desktop/src-tauri/src/agent/suggestion_answers/DETAILS.md` § A server's lesson.
- **Nothing pages.** The review exists for `seenRevision` and the change notice only; `ensureOpWindow` returns at once
  for a server card, so no window, no live facts, no selection. `canApprove` is true while it hasn't changed under the
  review, so Approve stays enabled (there's nothing to load).
- **The button** is "Add server" or "Save changes" (`approveKey`), and `approveGroup` routes it to
  `approveSuggestedServer` with the revision the user read.
- **A refusal gives the card back** under "Why this wasn't saved". It sits in `refusals` as `{ kind: 'server', answer }`
  (its `refused` carries a `SavedServerOutcome`, not a write error, so it can't share the file kinds). A refused save
  and an SMB add's `AddServerError` read through the servers sheet (`readSavedServerOutcome`, `wordConnectRefusal`), one
  sentence carrying its own fix; `serverChanged`, `sshConfigChanged`, `alreadySaved`, and `nameTaken` have their own
  two-line copy. The message is escaped whole: it renders through the same `{@html}` boundary as a write error.
  `listChanged` raises the change notice, as for a file group.
- **No "partial" note yet**: the backend's `saved` answer carries no note (`ServerSaveNote` has no producer), so the
  card has nothing to show after a save; the group leaves the list.

## What isn't here yet

- **`interrupted` groups**: re-approving one mints a NEW group with a fresh preflight, which is spine machinery rather
  than dialog work. Deliberate, not missing.
- **The degraded-state actions**: `WakeReadiness` types Ask Cmdr off / AI off / cloud AI not allowed / Full Disk Access
  / no-API-key as distinct states, each with its own answer. The indicator renders a count today and should render the
  closable ones with their specific action.
