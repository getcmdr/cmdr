# What the Home folder row leaves out, and the probe that says it's enough

The Home folder row of an agent's grant says "what any program you run can read". That holds only if everything Full
Disk Access guards in a home folder is left out of the row, or is a row of its own.

**Passed once, on a nearly empty home** (verified on macOS 27.0.1, build 26A434, the probe below run by an account
without Full Disk Access and without a desktop session, 2026-12-24). That home has no iCloud, photos, or app data beyond
developer tools, so a lived-in home still has to pass it before the first grant ships (G6a).

## What's left out

- `~/Library` and `~/.Trash`, whole (`grants::scope::carve_outs`). Full Disk Access guards a long, undocumented, growing
  set inside `~/Library`, and no file task needs it wholesale.
- Desktop, Documents, Downloads, Pictures, Movies, and Music, each a lent row (`grants::scope::lent_folders`). macOS
  asks about these per app.
- Cloud drives sit inside `~/Library`, in a lent row of their own.

## The probe

`nothing_in_the_home_row_is_held_back_without_full_disk_access`, in `crates/cmdr-fs/src/tcc_paths.rs`. It lists every
other folder of the real home, four levels down, and names each one macOS holds back (`EPERM`; a folder's own permission
bits answer `EACCES` and don't count). It changes nothing.

Run it from a terminal that does NOT have Full Disk Access:

```
cargo nextest run -p cmdr-fs --run-ignored only -E 'test(nothing_in_the_home_row_is_held_back)'
```

- **It passes**: the row is honest on this macOS. Write the version and date above.
- **It says the terminal has Full Disk Access**: take it away in System Settings > Privacy & Security, restart the
  terminal, and run it again.
- **It names a folder**: add it to `grants::scope::carve_outs` and to the probe's `LEFT_OUT`, then run it again.

**What it can't see**: a guarded single file in an open folder, and anything more than four levels down.
