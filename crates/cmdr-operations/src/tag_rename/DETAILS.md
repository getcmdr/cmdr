# Tag rename: details

## Why a managed operation

A rename can touch thousands of files across a tree or a share, so it gets what every long write gets: a lane, progress
with an honest total, Stop, background, and ONE journal entry that History rolls back file by file. It runs as
`WriteOperationType::Tag`, the type a tag write's rollback already ran as, so the progress dialog, the queue, and the
operations list needed no new kind.

## The two phases

- **Finding (Scanning)**: lists the reach (a pane's watcher-backed listing when one is open, else the volume) and reads
  each folder's worth of tags in one `read_xattr_many` (`AssumePathsExist`), keeping the items that carry the old name
  in any spelling. The total is the found count, so the bar fills over the files that will change. An item whose tags
  can't be read, or whose value doesn't fully decode without showing the old name, is a counted skip (`walk::finding`):
  it may carry the tag, so the outcome says it was left alone. A transport fault (a share that died) stops the walk, so
  a dead share never ends as "found nothing". Spotlight's hits are read the same way, 500 per call: an index can lag a
  fresh write, and `mdfind`'s `cd` query is a superset of the name rule, so the read decides. On a share the OS mounted,
  a link back up its own path that a row calls a folder is left out like any link (`../mounted_walk.rs`, #2224). Any
  other link on a share without a direct connection is walked into, and its target's tag renamed with the rest, undoable
  like them (`../attributes/DETAILS.md` § "Known limits").
- **Writing (ChangingAttributes)**: per found item, a `Verified` read, `finder_tags::renamed`, a write only when the
  bytes change, the journal row, and the pane nudge. A respell to the same bytes writes nothing.

## Counting

`tag_rename_count` runs the finding phase with no events and a `CancellationToken` the dialog cancels when it closes or
the scope changes, checked between folders. It also counts items already carrying the NEW name, and the color the first
of them carries (`target_color`), for the merge warning's color when Finder's registry doesn't know the tag. Same walk,
so the count and the operation can't disagree on what matches.

## Refusals

A volume without xattrs or a routed reach (an archive's insides) refuses as
`AttributesUnavailable { NotSupportedHere }`: a tag is an extended attribute, and the dialog is only offered where the
pane can hold tags, so a person never sees it. Names can't be wrong here: `TagRename::new` is the only door.
