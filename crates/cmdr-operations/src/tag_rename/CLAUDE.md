# Tag rename

`Operations::start_tag_rename`: a managed, journaled, undoable rename of one Finder tag on every item carrying it within
a reach (a folder, a folder and everything inside, or Spotlight's hits). `Operations::tag_rename_count` is the dialog's
count: the same finding walk, no write. The per-file rule and the name rule are `cmdr_fs::finder_tags`'s
(`crates/cmdr-fs/DETAILS.md` § "Finder tag names"); the undo is `cmdr-operation-log`'s tag restore.

## Files

- `start.rs`: the up-front refusal (a volume without xattrs, a routed reach) and the managed lifecycle. `walk.rs`: find
  (Scanning) then write (ChangingAttributes). `count.rs`: the count.

## Must-knows

- **Write from a fresh read, never the finding read** (`Verified`, right before the write): another app can retag in
  between, and the write would replace that.
- **A file whose tags can't be read or fully decoded is a counted skip, never "untagged"** (#541), in the finding read
  too (`walk::finding`). A transport fault stops the walk: a dead share must not read as "nothing carries it".
- **Record a chunk of files before writing the first** (`journal::IntendedWrites`): a crash would lose their undo.
- **Tell the panes after each write** (`row_xattrs_may_have_changed`): a tag changes no size, so a re-stat can't show
  it.
- **A link is never followed; another drive inside is never entered.**
- **Cancel keeps what changed** (`RollbackSupport::AttributeChange`); History undoes it.

Depth: `DETAILS.md`.
