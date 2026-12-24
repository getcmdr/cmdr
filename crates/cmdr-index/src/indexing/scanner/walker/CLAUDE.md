# Local guarded walker

The hang-tolerant engine every local walk runs on, plus `bulk_read` (`getattrlistbulk`, macOS). It exists because a
disconnected File Provider mount blocks `readdir` forever: a condemned read is ABANDONED (subtree pruned, dir left
unmarked, a replacement worker spawned), so a hung dir costs one worker for one timeout, never the scan. The scan driver
and the exclusion policy are `../CLAUDE.md`.

`mod.rs` is the caller-facing surface (`DirTask`, `DirVisitor`, `WalkConfig`, `WalkStats`, the readers); `engine.rs`
runs the walk (`walk`, the workers, the watchdog, `SubtreeBudget`, `WALK_THREADS`); `bulk_read.rs` is the macOS reader,
`bulk_read/tag_pass.rs` its Finder tag read.

## Must-knows

- **Never rayon.** Workers are 8 MB-stack OS threads: File Provider reads descend XPC chains that overflow rayon's 2 MB
  stack.
- **Workers are jobs on the shared `WALK_THREADS` pool**; the watchdog runs on `walk`'s caller. ❌ Don't spawn threads
  per walk: that was up to ~19,000 creations in half an hour. DETAILS § "The engine".
- **The guard measures PROGRESS, not elapsed time.** Every read publishes what it has delivered through `ReadProgress`,
  and only a read that STOPPED PRODUCING is abandoned. ❌ Never re-cap total duration: elapsed time can't tell a
  200,000-entry dir from a dead mount, and that cap once dropped 661,411 rows.
- **A reader that can't report progress is still bounded** by the fallback timeout — that path is the exception, ❌ not
  the model to copy.
- **Subtree give-up after `DEFAULT_GIVE_UP_AFTER` (32) consecutive failed reads**, sticky per dir and reset by a
  successful sibling. Throttle, not exclude: ❌ no path denylist.
- **`bulk_read` degrades, it doesn't drop.** It decodes through `cmdr_fs::attr_buf` (❌ no offset table here); a missing
  attribute yields `stat: None` and the caller falls back to `symlink_metadata`, and a record that can't become an entry
  re-reads the directory with `read_dir`, as does an `EINTR` (❌ never resume the fd: it may skip a batch). ❌ Never
  report a value the decoder answered `None` for.
- **Each batch publishes through `ReadProgress` as it arrives** — that IS how the watchdog knows this read is working.
  ❌ Don't buffer a whole directory before reporting.
- **The park point (`park.rs`) is `#[cfg(test)]`, ❌ never `feature = "testing"`**: the app turns `testing` on for every
  dev build, and its one consumer is this crate's vanish pin. It parks BEFORE a directory is opened; ❌ don't move it
  inside a read. DETAILS § "The test-only park point".

The engine's design, the progress-timeout rules, the give-up budget, and the bulk-reader parse: `DETAILS.md`. Read it
before any non-trivial work here: editing, planning, reorganizing, or advising.
