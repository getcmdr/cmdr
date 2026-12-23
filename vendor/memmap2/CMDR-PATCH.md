# memmap2 0.9.11, patched

The crates.io release of `memmap2` 0.9.11 (checksum `d1219ed1…798c0`, as `Cargo.lock` pinned it; upstream
`RazrFalcon/memmap2-rs` at `7d76ad31`), swapped in through the root `Cargo.toml`'s `[patch.crates-io]`. It reaches the
app through `gix`, whose crates are the only ones in the tree that map files with it (`Cargo.lock`, 2026-12-23), and
`cmdr-fs` depends on it for the hook below. Everything here is the published package byte for byte, apart from the
change below and what's left out:

- `Cargo.lock`: a path dependency resolves through the workspace lockfile, so it was never read, and `osv` would scan
  its stale pins as if they shipped.
- `.github/`: upstream's own workflows.

## The change: Windows' read-only maps can come from Cmdr

`src/windows.rs` and one `pub use` in `src/lib.rs`, marked `CMDR-PATCH`. `set_read_only_view_source` takes a pair of
functions, and from then on `map` and `map_copy_read_only` of a whole file ask them for the view and its unmapping. When
nothing was set, or the source answers `None`, the map is made as 0.9.11 makes it. Writable, executable, anonymous, and
offset maps never ask. Unix and the other targets compile the release's code.

Why: a read of a mapped file whose drive was pulled raises `EXCEPTION_IN_PAGE_ERROR` on Windows, and recovering from it
without a race takes a view that replaced a placeholder, freed by whoever knows what became of it
(`crates/cmdr-fs/DETAILS.md` § "Mapped-file faults: a dead page reads as zeros", #1475). `gix` has no way to hand it a
view: its crates call `memmap2` themselves, and `gix_pack`'s `File<T>` takes other data only from a caller who opens each
pack by hand, which the object database doesn't.

Two things a view from the source does differently: `Mmap::make_mut` refuses it, since its owner counts on nobody writing
there, and it keeps no duplicate of the file handle, which `memmap2` only uses to flush writes.

## Dropping it

When upstream offers a way to supply the view, or `gix` a way to supply the map. Not proposed upstream yet. A new
version re-applies the marked places; `desktop-rust-vendor-patch-applied` fails when a bump past 0.9.11 makes cargo
resolve crates.io again, and `cmdr-fs` stops compiling for Windows then, since the hook is gone.

## How a security fix upstream reaches us

`osv-scanner` reads `Cargo.lock` by name and version, so its daily run (`.github/workflows/advisories.yml`) names this
copy when an advisory covers 0.9.11. ❗ `cargo-deny` doesn't: it skips every crate without a registry source, and passed
over an advisory planted against this one (0.22.3, 2026-12-23). Renovate ignores `vendor/` too. The weekly dependency
pass looks at each vendored crate by hand. 0.9.12 (2026-10-21) fixes no vulnerability.

## Packaging: capped lints

`Cargo.toml` also ends with `[lints.rust] warnings = "allow"`, which every vendored crate carries and every re-vendor
keeps (`docs/guides/update-dependencies.md`, the vendored-crate step). It changes no code.
