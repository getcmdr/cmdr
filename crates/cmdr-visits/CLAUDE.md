# cmdr-visits

Which folders the person opened in Cmdr, how often, and when: one small `visits-{volume_id}.db` per drive in the app
data dir. The person's own data, which no scan can bring back, so it's a store of its own and no index owns it.

- `lib.rs`: `VisitStore`: `note` and `save`, `visits`, `set_counting` (the person's switch), the three forgets,
  `follow_moved_drive`, and the launch-time move of older visits.
- `file.rs`: the file: its format, opening, setting a damaged one aside.
- `older_builds.rs`: moves visits out of the `importance-{id}.db` that builds before 0.59.0 kept them in.
- `testdata/visits-0.66.0.db`: written by 0.66.0's own code.

## Must-knows

- ❗ **`forget_folder`, `forget_drive`, and `forget_everything` are the only things that delete visits, and only for a
  person's own request.** ❌ Never because an organization turned counting off, for clearing, rebuilding, or evicting an
  index, nor for an agent's tool. The index can't: it has no name for these files and no dependency on this crate, and
  gets counts through `cmdr_index::importance::VisitCounts`.
- ❗ **The file format is frozen**: older builds open this same file after a downgrade. ❌ No table change, no new
  schema version, no move. An addition has to be one 0.66.0 ignores. `tests.rs` holds this.
- **Not a cache.** ❌ Never delete to recover: a damaged file is set aside as `{name}.unsound-{n}`, and only a forget
  takes those.
- ❗ **Counting off means no visit is written once `set_counting` returns**, also none noted before. ❌ No write that
  adds a visit without asking `is_counting`.
- **A visit is told (`note`, instant, in memory), then written (`save`, blocking).** What a disk refuses waits for the
  next save, and quitting saves what's left (`save_before_quitting`, capped).
- **Older visits move over in the background**, and every method waits for it (30 s cap). The host holds the data dir's
  instance lock first.
- **Nothing stays open between calls**, so a forget and "Delete all Cmdr data" never meet a held file. ❌ Don't cache a
  connection.
- **Visits reach no agent, log, or report**: `docs/security.md` § "Folder-importance visit signal".

Why, the merge rules, and what a visit costs: `DETAILS.md`. Read it before any non-trivial work here.
