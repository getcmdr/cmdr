# Mac app size budget: details

## The parts

- **`app`**: every file in `Cmdr.app`.
- **`machine-code`**: the executable's `__text` section.
- **`unwind-tables`**: `__eh_frame`, `__gcc_except_tab`, and `__unwind_info`.
- **`data`**: every other section that takes file space.
- **`resources`**: every file in the bundle but the main executable: llama.cpp, the icon, the notices, the symbol file,
  the `cmdr` command, and the Finder extension.
- **`dmg`**: the disk image people download.

The executable's own link data is in `app` alone. Sizes are in bytes, and MB is 10^6, as in the size note.

## Who's behind the growth

`cmdr-write-symbols` credits each function to a crate by its name: the first of our crates in it, since a library's
generic code is there because of a type of ours, else the first library, else `std`; C counts as `c`. So a generic that
one more crate uses shows up under that crate. `crates` in the budget is from when a number last moved.

It's read from symbols, not the linker map the size note used, so its totals include padding, and the two don't match to
the byte.

## Decisions

- **2%, on six numbers.** One total hides a doubled DMG behind a smaller binary. 2% is about 2.5 MB, which a real
  feature rarely needs and a mistake passes at once.
- **arm64 only.** It's what most people download, and a second release build a night would double the job.
- **A nightly, not a check-runner lane.** It needs a macOS release build, which no PR can wait for.
- **Its numbers should come from the nightly's runner**, the release's image: another Xcode links a slightly different
  binary. Its ad hoc signature differs from a release's by well under 1 MB.
- **The release has no bypass, and a rerun can't pick up a raised number**: it builds the tag's tree, so a fix means a
  new tag. Hence the nightly: look at its last run before tagging.
