# cmdr-sync details

Total Commander's "Synchronize dirs" for Cmdr, phase 1 of #871: compare-only, both ways, update →, and mirror →; compare
by date and size, size only, or content; saved presets. Out of scope: a two-way sync with a baseline, text and hex
diffs, and keeping old versions.

## Data flow

1. **Walk** (`walk.rs`, host): both roots at once, into one `SyncTree` per side.
2. **Classify** (`classify.rs`): pair the trees by name into `SyncPairs`, one `Verdict` per row. With
   `CompareBy::Content`, rows whose sizes match start `ContentPending`, and the content pass (`content.rs`, host)
   settles each with a `ContentOutcome`.
3. **Plan** (`plan.rs`): the `SyncMode` gives each row its `default_action`; the user's changes set `action`.
4. **Guard** (`guards.rs`): the plan and each side's `SideFacts` give a `GuardOutcome`. Refusals stop the run; warnings
   are groups in the confirmation.
5. **Run**: the write engine's compound `Sync` operation takes the plan: file deletes, then folders only once empty
   (deepest first), then copies, re-checking each source and target just before it acts. A run never deletes recursively
   (§ "Decisions").

Changing `subfolders` or `include_hidden` re-walks; every other option re-classifies the trees in hand, and changing the
mode only re-plans. The contract each step keeps is its module's doc comment, the one place it's written.

## Memory layout

A sync can hold two trees of 1M+ entries each, plus a row per pair, for as long as the dialog is open.

- **`SyncTree`** is two parallel `Vec`s: the `SyncNode`s (name, kind, size, time; 64 bytes plus the name) and their
  links (parent, first child, child count, `ChildState`, and the `left_out` flag in the padding; 16 bytes, which a
  `const` assertion holds). A parallel `Vec` rather than one struct, so `node(id)` hands out a plain `&SyncNode`.
- **A folder's children are one contiguous id run** (`NodeRange`), so a node needs no child list of its own and
  `children()` allocates nothing. The price: a folder's listing lands in ONE `add_children` call, and a second is
  refused (`TreeBuildError::AlreadyListed`). Concurrent listings each land as one call, in any order, on one builder.
- **Ids are a `NonZeroU32` holding the index plus one**, so `Option<NodeId>` and `Option<ItemId>` are four bytes and a
  tree caps at `u32::MAX` entries (refused as `TooLarge`, never wrapped).
- **A pair row (`SyncItem`) is 16 bytes**: its parent row, its left and right node, the verdict, the times' order
  (`time_order`, an `Option<Ordering>` in the byte the padding had), and both actions. Its path isn't stored: its name
  is its node's, the folders above it are its parent rows', and each side's real spelling comes from that side's tree,
  since a folded match pairs `Report` with `REPORT`. A `Vec<String>` per row would cost more than the row and the node
  together.
- **A link's target sits beside the tree** (`SyncTree::link_targets`, a map by id), and only for a link that faces a
  link: links are rare, so a field in every node would cost more.
- **Rows are in depth-first pre-order**, so a folder's subtree is one contiguous run: a grid collapses a folder by
  skipping a run, and the run deletes or copies a whole one-sided folder at once.

Rejected: a `FileEntry` per node (hundreds of bytes each, and fields a comparison never reads), and a name pool behind
`(offset, len)`, which saves roughly 16 bytes a node but makes `node()` return a view type instead of a reference.

## Decisions

- **Decision/Why: a run never deletes recursively.** It deletes only the files (and symlinks) the person reviewed, each
  re-checked against its own expectation right before, then removes folders bottom-up and only when empty (a
  non-recursive delete). A folder still holding anything stays and is reported kept, not failed: hidden entries or OS
  junk the walk left out, a file that appeared after the review, a skipped child, a changed file the run left. A type
  replacement follows the same rule: the folder side goes by it, and only once its replacement is complete
  (`crates/cmdr-operations/DETAILS.md` § "Synchronize"). Why: every recursive delete acts on entries nobody reviewed
  (the walk's exclusions never reach the tree, and the world moves between review and run), and "empty, so it goes" is
  the one folder delete that can't take one. So `plan::acts_whole` never answers for a delete; it still decides a COPY
  (a whole-folder copy of a reviewed one-sided tree only adds, since the copy engine merges and never deletes), and
  refuses one over a folder that left entries out. The run's half: `crates/cmdr-operations/DETAILS.md` § "Synchronize".
- **Its own crate**, not a module of `cmdr-listing`: ⇧F2 needs only the classification, and the walk, content
  comparison, and presets aren't a pane listing's concern. `cmdr-listing` depends on this crate, not the reverse.
- **Only wire types derive serde and specta**: `NodeKind`, the options, `SyncSide`, `Verdict`, `SyncMode`, `PlanAction`,
  the guard outcomes, the preset types, and the grid's (`view.rs`). The arenas never cross IPC; the app's session
  answers windows of rows built from them.
- **Flat-namespace names**: `bindings.ts` holds every wire type at the top level, so a generic one carries the prefix
  (`SyncSide`, `SyncWarning`, `SyncRoute`).
- **Folders are `Equal` when both sides have them**: folder dates can't be set on S3, MTP, WebDAV, or ADB, so comparing
  them would report differences no run can fix.
- **Times are seconds, the right side shifted by `time_offset_secs`**, matching `FileEntry::modified_at`. MTP reads a
  device's clock in the Mac's zone, and FAT stores local time, hence the offset and `ignore_hour_shift`.

## Classification

`classify.rs`; ⇧F2 (`cmdr-listing`'s `compare.rs`) shares `pair_names` and `compare_files`, and its `compare_test.rs`
oracle pins them.

- **Pairing is ⇧F2's**: the exact spelling first, then a folded match (`fold_name`: NFC and case) only when the key is
  unique on BOTH sides, so the two directions always agree and `Report` + `report` against `REPORT` pair nothing (a
  case-sensitive volume holds both; folding can't say which one `REPORT` is). Two passes, exact then folded, so the
  answer doesn't depend on listing order; a name a broken listing repeats pairs once. Both passes read the names in one
  escape alphabet, since a share and a Linux disk spell the same rare character their own way
  (`crates/cmdr-fs/DETAILS.md` § "App paths"): unpaired, a mirror would copy that file over its twin and then delete the
  twin. The run respells each landing for the side it lands on (`crates/cmdr-operations/src/synchronize/start.rs`).
- **Sibling order is the listings'**: the left's, then the right-only ones in the right's. The walk sorts a listing
  before `add_children` if the grid wants a display order.
- **Date and size**: the right time plus `time_offset_secs`; within `tolerance_secs` (or an hour ± it with
  `ignore_hour_shift`) is the same time, and then the sizes say `Equal` or `Differs`. Times further apart name the newer
  side whatever the sizes, since a newer time is a fact without them; that's also what ⇧F2 always marked. A time or size
  the rule needs and lacks is `Unknown`. Size only never names a newer side. Content: equal sizes are `ContentPending`
  (the content pass settles them), different ones `Differs`; a symlink pair never goes there, since the content pass
  would read the link's target.
- **Two links that hold the same target are `Equal`, under every rule** (`classify::compare_links`, #2338). **Why**: a
  copied link is a new link, dated when it was made, and a local listing gives it no size, so by date and size a synced
  link would come back on every comparison. Links holding different targets are never `Equal`: a date apart names the
  newer side, else `Differs`. Where a target wasn't read (§ "The walk"), the pair goes by date and size. ⇧F2 reads no
  targets, so it always does.
- **Unread is `Unknown`, all the way down.** A folder whose listing either side failed (or never read: a loop `Descent`
  refused) is `Unknown`, and so is every row under it, from whichever side was read. ❌ Never `LeftOnly` / `RightOnly`:
  those plan a mirror's deletes against files nobody saw.
- **What a cut-off side doesn't list is `Unknown` on the other** (`SyncTree::may_hold_more`, off
  `Volume::listings_end_early`). A RAR, an LZH, or a tar that stopped downloading halfway still lists what came before
  the cut. A phone can name an object in any folder and refuse to describe it, which is why the walk asks once it has
  listed everything. An archive holding files Cmdr can't show (`Volume::unlisted_files`) counts too, all of it: a
  refused name says nothing true about its folder. **Why**: what isn't listed isn't known to be missing, and the other
  side may hold the one copy left. What is listed compares and copies as ever. The row's reason is `folderNotRead`, ❌
  not a warning of its own.
- **A type conflict whose folder side holds anything unseen** (an unread folder, any folder of a cut-off side, an entry
  the filter or `include_hidden` left out, or a folder the walk marked `left_out`) **is `Unknown`, with its subtree.**
  Replacing it would need the whole folder gone, which a run only does when it's empty.
- **Hidden** is a leading dot (`cmdr_fs::entry::is_hidden_by_name`), and a hidden folder leaves with its subtree. The
  walk already drops hidden entries (§ "The walk", which also sees macOS's flag); classify repeats the dot rule so its
  answer never depends on how the tree was walked.
- **The filter** (`cmdr_fs::name_filter`, shared with a copy's "Only some files") is whole-name Total Commander
  wildcards, `*` and `?`, case- and form-insensitive, `*.*` meaning every name. The frontend splits the Filter field's
  house syntax (`*.jpg, *.png, !*.tmp`: commas or semicolons between patterns, `!` to leave out, as the Search dialog's
  scope field) into the two lists (`apps/desktop/src/lib/utils/name-filter.ts`). It takes files and symlinks only:
  folders always recurse, so `*.txt` still finds `docs/a.txt`. (The pane's quick filter matches anywhere in a name; a
  sync mask is whole-name, as in TC.)
- **Subfolders off compares the roots' files only**: folders, and type conflicts against one, are left out, since their
  contents were never read and acting on them would copy or delete unseen entries. This is ⇧F2's shape too.

## Planning a folder

`plan.rs`. Each mode's default plan keeps its promise (`keeps_promise`): compare-only writes nothing; both ways copies
either way and never deletes; update copies left to right, never deletes, and never changes the left; mirror makes the
right an exact copy of the left. A type-conflict copy counts as a delete, since it replaces the other entry. A person's
change may go past it (§ "Picking across modes"). Every row change, the person's own, each row a cascade reaches, and
each folder a copy pulls along, keeps the row's own rules (`row_allows`): ❌ no copy from a side with no entry, ❌ no
delete of an `Unknown` row. `guards::check` holds the whole plan to those rules and refuses a DEFAULT action outside the
promise (`ActionOutsideMode`, a planner bug), and the app's step builder checks the latter once more. A row the person
changed is `action != default_action`; setting a row to its default resets its subtree too.

- **A folder row's action is the folder's intent, and its rows carry the rest.** Setting it cascades down, row by row
  where the row allows it: a copy to rows with an entry to copy, a delete to rows with an entry there, a skip to rows
  the plan acts on. `Unknown` rows keep theirs, and equal rows keep `Nothing`. A cascading copy that meets a type
  conflict replaces it, in any mode, and the other side's rows under it get deleted with it.
- **A copy pulls its folders along**: copying a file into a one-sided (or type-conflicting) folder sets that folder's
  copy too, so the copy has somewhere to land (replacing the entry of another kind there).
- **Whole or partial is derived, not stored** (`acts_whole`), and only for a COPY. A folder row copies as ONE recursive
  item only when the target has nothing there (or holds another kind), every row below carries the same action, and
  those rows cover every entry the tree holds under it, with no folder in there marked `left_out`. Otherwise the run
  creates the folder and copies its rows. A delete is always per row: files by their route, folders only once empty (the
  first Decision), so a skipped child keeps its folder. Deriving it keeps `SyncItem` at 16 bytes and leaves no second
  state to fall out of step with the rows.
- **A type conflict's subtree follows it**: in a mirror the copy replaces the right entry, so the right folder's rows
  delete and the left folder's rows copy; where the mode leaves the conflict (`Undecided`, `Skip`), its subtree takes
  that action, since nothing can land under a name the other side's entry holds. The run treats a replacement as ONE
  unit (`apps/desktop/src-tauri/src/sync/DETAILS.md` § "From plan to run").
- **Update copies a pair that `Differs` only when the left isn't older** (`default_action` reads `time_order`): the left
  newer, or the same time by the comparison's time rule (offset, tolerance, hour shift). A newer right, or no time to
  tell (a side lacks one, or Size only, where the person said times don't count), stays `Undecided`; a copy the person
  forces there counts as older over newer in the review (`SyncItem::target_is_newer`, which `summarize` and the guards'
  warning share). By date and size a `Differs` is always the same time; by content it's whatever the times say, and the
  content pass keeps them, since `time_order` is set at classification and `apply_content` only changes the verdict.
  Both ways leaves a `Differs` undecided whatever the times; a mirror copies it.
- **Decision/Why the times live on the row, not in the verdict or the plan**: `Differs { newer }` would be a wire break
  for every place that reads a verdict as a word (filters, labels, ⇧F2), and a plan that reads the trees would need the
  comparison's options too (the offset, the tolerance, and the hour shift are classify's rule). Classify already applies
  that rule, so it records the answer in the byte `SyncItem` had spare: still 16 bytes, the wire unchanged.
- **Unknown and pending rows never get a copy or delete by default**: `Skip` in a mirror, `Undecided` in the two-way
  modes. `apply_content` re-plans a settled row (keeping the user's change).
- **The walk's own exclusions** (hidden entries, OS junk) never reach the tree; the folder that held one is marked
  `left_out`, so no copy of it is whole, a type conflict against it is `Unknown`, the grid says it holds more
  (`SyncEntry::holds_unlisted`), and a run keeps it (it's never empty).

## Picking across modes

`plan.rs`: a mode is a default plan, and a person's row changes are always allowed, even past the mode's promise.

- **A pick never switches the mode and is never refused for its mode.** `set_action` refuses only what the row can't
  take (`NoEntry`, `UnknownEntry`), a plan word (`NotAChoice`), and any pick in compare-only (`CompareOnly`: nothing
  runs there). Decision/Why: switching the whole plan for one row's pick (F8 on one right-only file in update once
  climbed to a mirror and marked every right-only file for deletion) acts on rows the person never touched. The mode
  stays the person's choice; the warning says when their picks break its promise.
- **`deviation` counts the person's changes that break the promise** (`ModeDeviation`, typed): in both ways and update
  the entries they remove (deletes and replacements), in update their copies to the left, in a mirror the rows they
  changed so the right won't match the left (a skip of a write, any write to the left, a delete of an entry the left
  has). A change that writes nothing where the plan wrote nothing either breaks nothing. `None` while the promise holds,
  which every default plan does. The guards carry it as `SyncWarning::ModeDeviation`, first among the warnings, and the
  dialog shows it on the mode's segment of the Mode control and on the review. A proptest holds the count to exactly the
  changes that break the promise.
- **A mode change keeps every row the person changed** (`replan_keeping_changes`: the new mode's plan, then each change
  put back as it was). A change that equals the new mode's default stops being a change. Compare-only keeps none: its
  plan is the comparison alone.
- **`choices`** is what a click on a row's arrow cycles through: every action the row allows, whatever the mode, from
  the row's own action, in a fixed order (the plan's word, →, ←, × right, × left, skip), the default always in (picking
  it resets). Narrower than `set_action` on purpose: an equal file offers nothing, and an unknown or pending row a skip.
  Compare-only offers only the row's own action. A proptest holds every choice to be taken.

## Guards

The plan's checks, before the confirmation (each refusal and warning is documented on its variant in `guards.rs`):

- Roots that overlap (`RootsOverlap`): one is the other or holds it on the same storage. The host answers it
  (`SideFacts::overlaps_other_root`); the app's open (`facts::roots_overlap`) and the engine's start refuse by the same
  rule.
- A plan holding a row no plan or pick makes (`ActionOutsideMode`): one the row's rules refuse (`plan::row_allows`), a
  write in compare-only, or a DEFAULT action outside the mode's promise (`plan::keeps_promise`, a planner bug). A
  person's change past the promise is a warning, `ModeDeviation`, ❌ never a refusal.

- At most `max_removal_percent` (default 50 %) of one side's entries removed: its delete rows plus type-conflict copies
  onto it (a replacement removes the old entry), against that side's entries in the rows: what the comparison covered,
  after the Files filter and hidden files. 100 turns it off.
  - **Decision/Why**: ❌ never the whole walked tree. With `*.jpg` and no jpgs on the left, a mirror's deletes of every
    jpg on the right read as a small share of a tree mostly made of files the filter skips, so the limit never fired.
  - **A very small side is let past it** (`SMALL_SIDE_MAX_ENTRIES`, ten entries): two deletes of three files pass any
    percentage. All of these have to hold, else the limit does:
    - **The side's TREE holds ten or fewer** (`very_small_size`), ❌ not its rows: a filter that leaves ten of 10,000
      files makes no small folder. Decision/Why hidden entries the walk left out don't count against it: nearly every
      Mac folder has a `.DS_Store`, and no run touches one.
    - **One of those items stays.** Emptying a folder is worth a question at any size. Counted in the tree too: a file
      the filter skips stays, so the folder isn't emptied. What the run copies onto the side doesn't make up for it, and
      hidden entries the walk left out don't count as staying.
    - **Both sides were read whole.** A folder that failed to list is a drive or a share on its way out. On the losing
      side a folder nobody opened (Subfolders off) or a listing cut short may hold any number too.
    - **The other side compares a file or a link** (`Tally::compares_a_file`): with none, the limit is all that stops a
      filter matching nothing on the source, or a drive missing one level down (its mount point an empty folder).
      Decision/Why folders don't count: they pass every name filter, so a `photos/` both sides have would let `*.jpg`
      empty the right one.
  - **What earlier runs set aside counts as nothing** (`is_set_aside_folder`, `.cmdr-sync/` at any depth), in the rows,
    the size, and the two root checks. No run touches it, so as "kept" entries it would carry any delete under the
    limit, and as the source's only content it would pass for a source.
  - **A person's word lifts it, for one plan** (`apps/desktop/src-tauri/src/sync/DETAILS.md` § "Deletes past the
    limit"). It's the only refusal that has such an answer.
- A mirror from an empty root (or one holding only `.cmdr-sync/`), or one whose listing failed, against a right side
  with entries is refused: the classic unplugged-drive accident. It looks at the trees, not the plan, so a filter that
  matches nothing isn't refused here (the removal limit catches that, on a small side too).
- No writes to a read-only side, or into an archive, `.git` trees, or a restic snapshot, judged by what the plan
  actually writes: a compare, or an update with nothing to copy, passes against a read-only target.
- Warnings, in the confirmation's order: the person's changes past the mode's promise (`ModeDeviation`), older copies
  overwriting newer ones (a copy onto a target the verdict calls newer), permanent deletes per side with no trash,
  folders either walk couldn't read, and S3's upload-time dates. The S3 warning shows only when some pair was told apart
  by date (a `leftNewer` / `rightNewer` row, or a `differs` one whose times differ, since they pick update's default),
  as `check` doesn't take the options. Older over newer counts a copy onto a target the verdict or the times call newer
  (§ "Planning a folder").

The run's per-item check (the source and target as planned, just before each write) is the write engine's.

## The view

`view.rs` (contract: its module docs): the dialog's treegrid. The app's session holds one `SyncView` beside the trees
and rows and answers a window of `SyncRow`s at a time.

- **Total Commander's two filter groups, and a row needs both**: a direction (`→` left only or newer, `=`, `≠`, `←`) and
  a presence (duplicates on both sides, singles on one). `≠` takes every verdict with no direction (differs, type
  conflicts, unknown, pending content), so a pair the run won't touch by default still has a button that finds it.
- **A folder shows for what it holds** (a match in its subtree), whatever its own verdict, so a match always has its
  folders above it. Its own verdict counts too: an unreadable folder (`Unknown`) shows under `≠`.
- **The counts ignore the filters** (a button says what it would show) and leave out folders both sides have: those are
  always `Equal`, and counting them would bury the files that differ.
- **The index, not a walk, answers a window**: `visible` (the shown rows' indexes, ascending) is rebuilt on a filter,
  open-state, or verdict change, jumping over a hidden subtree by its precomputed end (`subtree_end`), so a rebuild
  costs the shown rows plus one step per hidden subtree, and a window is a slice. Actions don't move it (the filters
  read verdicts), so `set_action` answers a `span` of visible rows to redraw instead.
- **A row's wire id is its index** (`SyncView::item` checks it), stable for the life of one classification; a
  re-classify builds a new view and the dialog drops its window. The app's session tags each comparison with a
  generation that every row-taking command names (`apps/desktop/src-tauri/src/sync/DETAILS.md` § "Sessions").
- **A row answers what its arrow can do and why it's undecided**: `choices` (§ "Picking across modes") and
  `undecided_reason`, set where the action is `Undecided` or the verdict `Unknown` (a mirror's skipped unknown row shows
  a reason too). An unknown row answers for the topmost unknown row above it (a folder one side couldn't read, a type
  conflict hiding entries, or over a folder nobody could read, a missing date or size, a file the content pass couldn't
  read); a row under a type conflict that passed its `Undecided` down says so. The rows the app reserves (`.cmdr-sync`)
  get their own action as their one choice from the session.
- Every folder starts open, as TC's flat list does; the grid closes what the person closes.
- **Known limit**: siblings come in the walk's listing order (classify's), not sorted, so a disk that lists in `readdir`
  order shows that order; a sort would belong in the walk, before `add_children`.

## The walk

`walk::walk_pair` (contract: `walk.rs`'s module docs). The decisions:

- **`list_directory_with_cancel`, ❌ not `_for_scan`.** The walk is a person waiting at a dialog, not background work.
  `_for_scan` is the index's read: on ADB it believes an empty answer (the phone answers the same for a folder it
  refused, and a believed empty folder is exactly the "empty, so delete the other side" a mirror must never plan), and
  on MTP it yields the pipe to the pane, pacing a walk nobody asked to pace. So no `begin_scan_session` either: SMB's
  scan pool serves only `_for_scan`, and opening it would cost connections for nothing.
- **Bounded per side**: `min(8, max_concurrent_scan_listings, max_concurrent_ops)`, at least one. The ops bound is what
  keeps an MTP phone at one listing: a second would queue behind the device lock with its stall clock running.
  Breadth-first, iterative (❌ no recursion: a deep tree overflows a worker's stack, #1541).
- **A stall limit, ❌ not a total deadline**: 120 s with no answer and no progress tick, the index's per-folder figure.
  A 10k-photo MTP folder lists for minutes while ticking, and a total cap would call it unreadable. The listing runs in
  its own task on the host's runtime and the walk races the JOIN HANDLE (the `cmdr_fs::deadline` pattern), so giving up
  detaches the read and cancels its token, ❌ never drops it mid-round-trip.
- **Hidden entries are filtered here**, not in classification: `SyncNode` carries no hidden flag, and macOS's
  `UF_HIDDEN` isn't in the name. Changing `include_hidden` re-walks. A folder that lost an entry to this, the junk rule,
  or an unplain name is marked `left_out` (`SyncTreeBuilder::mark_left_out`, crate-private).
- **An item no path reaches is `unreached`** (`SyncTreeBuilder::mark_unreached`, on a volume with a `local_path()`): the
  second row of one non-ASCII name, or a file the listing couldn't look up. A mounted share lists both
  (`crates/cmdr-fs/DETAILS.md` § "Two Unicode forms of one name"). It's never entered, its row is `Unknown`, and it
  pairs with nothing. **Why**: paired by name, the row left over read as an extra, and a mirror's delete of that path
  took the file the other row had paired (#2283). A row the OTHER side has left under that name (any case, any Unicode
  form) is `Unknown` too: it may be the unreachable item's only copy, and a mirror deleted it as an extra.
- **Junk**: `OsJunkFiles::Skip` on every listed name, which also covers `._` sidecars (any `._x` file), so
  `list_directory_as_source` isn't needed. A FOLDER with a junk-shaped name is the person's.
- **Symlinks are leaves** (`EntryKind::of`, ❌ never `is_directory`, which a listing sets on a link to a folder). Samba
  lists a Unix symlink as the folder it points to, so where listings don't mark links (`listings_mark_links`, SMB today)
  the walk asks `Volume::entry_kind` about each folder before it enters, as a delete walker does, inside the listing's
  own task (the stall limit covers it). One it calls a link is `Unreadable`, so its rows are `Unknown` and no run copies
  or deletes through it. `Descent` stops a loop on its first lap by node id, with the depth backstop only there. A
  refused folder is `Unreadable`, ❌ never `NotRead`: a classifier must not read a loop as an unvisited folder it may
  copy or delete. A share the OS mounted is a volume over a local path whose listings claim to mark links and don't, and
  whose node ids may be made up per path, so a volume with a `local_path` is asked `entry_kind` per folder too: it
  proves a link back up its own path (#2224), for one `lstat` and one `statfs` a folder on a local disk. **Known
  limit**: a link nothing tells from a folder (on a mounted share without a direct connection, any but one back up its
  own path; over one, see `crates/cmdr-smb/DETAILS.md` § "Which servers name a link") is entered, as F8's own delete
  walk would. With no recursive delete, a run still deletes only files it listed and the person reviewed there.
- **Links that face each other are read after both trees are in** (`walk/link_targets.rs`): one `read_link_target` per
  link, as many at once as the side lists folders, each in its own task under the stall limit. One silent read, a
  connection that's gone, or a volume that reads no links ends that side's reading, and the pairs without a target go by
  date and size. An archive's aren't read (`Volume::links_land_last`): a 7z target can cost a decode. ❌ A target is
  only compared, never followed.
- **Paths are the root joined with listed names** (`AppName::from_listed_text`), the same paths the run rebuilds from
  the tree, so what the walk read is what the run addresses. A row whose name isn't one plain name is left out.
- **A failed or silent listing marks its folder unreadable and the walk goes on**, even when the whole volume left:
  every folder then reads as unknown, which plans nothing, and the guards warn. Only a root that can't be listed is a
  `WalkError` (a missing root, a file, a refusal).
- **Progress**: per side, at most every 100 ms and once at the end: folders and files found, bytes, unreadable folders.

## The content pass

`content::compare_contents` settles each `ContentPending` pair through the one comparer, `cmdr_fs`'s `compare_files`,
which owns how a pair is read and answered (`crates/cmdr-fs/DETAILS.md` § "Comparing two files' contents"). What the
pass adds:

- **Two empty files are `Same` without opening either** (one round trip saved per empty file on a phone). The rule is
  this pass's own: a write clash opens them.
- **Concurrency**: `min(4, both volumes' max_concurrent_ops)`, so an MTP side compares one pair at a time.
- **Cancel answers nothing**: a pair not settled gets no event and stays `ContentPending`.

## The public surface

Capped by `index-crate-isolation` (`index-crate-isolation-ceilings.go`): eight public modules, one per concern, whose
wire types keep their module paths, and the vocabulary's items. Each module's entry points join the count as they land;
a new item beyond those is argued here first.

- **The pure half adds seventeen**: `classify`'s `pair_names` and `compare_files` (public because ⇧F2 shares them),
  `classify`, and `apply_content`; `plan`'s `default_action`, `plan`, `set_action`, `acts_whole` (the run's copies and
  the grid both ask it), and `summarize`, with their wire types `ActionRefusal`, `SyncSummary`, and `SummaryGroup`;
  `guards::check`; and the four preset list ops, re-exported from `cmdr-presets` (Multi-rename keeps the same rules, so
  neither crate owns them). Subtree walking and the guard tallies stay private.
- **The view adds a module and sixteen** (2026-12-05): the grid is a concern of its own, and pure, so the browser could
  draw one. Its five wire types (`SyncShowFilters`, `SyncCounts`, `SyncEntry`, `SyncRow`, `SyncRowRange`), `SyncView`,
  and the ten methods the app's session calls (`new`, `refresh`, `set_filters`, `set_expanded`, `filters`, `counts`,
  `visible_count`, `item`, `span`, `rows`). The filter and count rules and the index stay private.
- **Picking across modes adds four** (2026-12-06): `plan`'s `replan_keeping_changes` and `choices`, which the app's
  session and the view call; `plan`'s `ModeDeviation`, the wire type `SyncWarning::ModeDeviation` carries (it lives in
  `plan` beside the rule it counts); and `view`'s `UndecidedReason` wire type. The count itself (`deviation`) and the
  two rules (`row_allows`, `keeps_promise`) stay crate-private: the guards are their only caller outside `plan`.
- **The host half adds six**: `walk_pair` and what it answers (`WalkProgress`, `WalkError`), and `compare_contents` with
  its input and events (`ContentPair`, `ContentEvent`). The walk takes `CompareOptions` rather than an options type of
  its own (it reads `subfolders` and `include_hidden`). The dialog only ever runs a batch.
- **Ask Cmdr adds one** (2026-12-15, #1922): the one-pair `compare_content`. `find_copies` proves one file against
  candidates spread over several volumes, which a batch (one left and one right volume, rows keyed by `ItemId`) can't
  say; it bounds its own concurrency by both volumes' `max_concurrent_ops`, as the batch does.

## The browser build

`cmdr-listing` links this crate, and the browser demo links `cmdr-listing`, so the pure modules compile for
`wasm32-unknown-unknown` and the crate is in `websiteDemoInputs` (`crates/cmdr-demo/DETAILS.md` § The build). `walk` and
`content` are gated on `cmdr_host`, set by `build.rs` through `cmdr-platform-cfg` (`docs/guides/platform-seams.md` §
"Named cfgs").

## A row's path

`model::rel_path` is the one name a row goes by under its root. The app's run and the agents' `compare_folders` both
name rows by it, so an answer and a run can't call one row two things.
