# cmdr-symbols

Names for the addresses of a stripped Mac app. The release writes a compact symbol file before it strips `Cmdr`, and the
app reads it when something crashed. No I/O policy here: the app decides when to open the file
(`apps/desktop/src-tauri/src/own_frames/CLAUDE.md`).

## Module map

- **`table.rs`**: the symbol file, written (`encode`) and read (`names_at`).
- **`macho.rs`**: a Mach-O image from memory (the running app) or a file (the release step).
- **`main.rs`**: `cmdr-write-symbols <executable> <symbol file>`, which `scripts/strip-mac-binary.sh` runs.

## Must-knows

- ❌ **Nothing the app calls may panic**: it runs inside the panic hook, where a panic aborts. Reads are bounds-checked,
  and `names_at` takes the checksum BEFORE the decoder sees a byte.
- **The writer reads every function back** before it succeeds. ❌ Don't drop that: it's what makes the decoder safe to
  run in the hook.
- **Names are whole, generics included, as `std` prints them.** The server groups crashes by that text. Cutting generics
  saves 0.5 MB and splits every group.
- **The `LC_UUID` ties a file to its build.** Another build's file names nothing. The release pipeline reads it from
  bytes 8 to 24 (`release-pipeline.yml`, "Check the symbol files match the binary"), so a layout change edits both.
- The public surface is capped by `index-crate-isolation`, and no `tauri` is allowed in the tree.

Layout, sizes, and timings: `DETAILS.md`.
