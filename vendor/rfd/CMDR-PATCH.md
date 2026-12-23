# rfd 0.18.0, patched

The crates.io release of `rfd` 0.18.0 (checksum `c4b9d485…bed93`, as `Cargo.lock` pinned it; upstream
`PolyMeilex/rfd` at `2d35d7d0`), swapped in through the root `Cargo.toml`'s `[patch.crates-io]`. It reaches the app
through `tauri-plugin-dialog` 2.9.0. Everything here is the published package byte for byte, apart from the four changes
below and the one file left out:

- `Cargo.lock`: a path dependency resolves through the workspace lockfile, so it was never read, and `osv` would scan
  its stale pins as if they shipped.

## Change 1: Save panel filters on Catalina

Only `src/backend/macos/file_dialog/panel_ffi.rs`, marked `CMDR-PATCH`: the Save panel's filters go through a new
`set_allowed_types`. On macOS 11+ (`objc2::available!`, a constant `true` for an arm64 build), it sets
`allowedContentTypes` exactly as 0.18.0 did. On 10.15 it sets the extensions through the older `allowedFileTypes`, which
is what every Open panel in 0.18.0 already uses. The format picker's options keep their `Filter` and go through the same
function.

0.18.0 links `UniformTypeIdentifiers.framework` (macOS 11+) for the Save panel's `UTType` filters, so Cmdr loaded it
hard and dyld refused to start the app on Catalina. `apps/desktop/src-tauri/build.rs` weak-links the framework
(`weak_link_uniform_type_identifiers`), which gets the app open; this patch is the other half, since with the framework
absent `UTType`'s class lookup panics (`class UTType could not be found`). Verified on the Catalina test Mac (10.15.8,
2026-12-04) with a probe binary showing a two-filter Save panel, weak-linked the same way: crates.io 0.18.0 panicked,
this copy showed the panel. Open panels with filters worked on both.

The same change is upstream on the `vdavid/rfd` fork (`macos-10.15-save-filters`), to be proposed to `PolyMeilex/rfd`.

## Change 2: a nil panel reads as a cancel

Upstream PR `PolyMeilex/rfd#361` as of 2026-12-05, applied verbatim apart from the import line Change 1 already
touches: `file_dialog.rs`, `panel_ffi.rs` (`new_open_panel` / `new_save_panel`, and every `Panel::build_*` returning
`Option`), `message_dialog.rs`, and `modal_future.rs` (no modal resolves to the default result, as a cancel does).

`+[NSOpenPanel openPanel]` and `+[NSSavePanel savePanel]` CAN return nil, and objc2-app-kit 0.3.2's bindings panic on
it, which took the app down: CRASH-6AUVK (0.62.0, macOS 27.0.1, 2026-12-05), after an update had replaced `Cmdr.app` on
disk under the running process. `rfd` issue #111 has a deterministic repro of that trigger. objc2 already marks both
nullable (`madsmtm/objc2@b92857d`), unreleased as of 2026-12-05.

## Change 3: telling a refused panel from a cancel

A new `src/panel_refusal.rs`, re-exported from `lib.rs` as `rfd::take_panel_refused()`, plus one call in each of
`new_open_panel` / `new_save_panel` (all marked `CMDR-PATCH`). A nil panel sets a process-wide flag; the function reads
and clears it. Cmdr's own addition, not upstream.

Change 2 makes a nil panel end like a cancel, so the picker silently didn't appear (CRASH-466RV, 0.62.0, the same
silent-update trigger). Cmdr asks right after a picker answers nothing (`apps/desktop/src-tauri/src/native_picker.rs`)
and, when it was refused, says a restart fixes it. A flag keeps the public API untouched: an `Option` result can't carry
a third state without changing every signature `tauri-plugin-dialog` calls. Goes with Change 2, or earlier if upstream
grows a typed way to say the panel was refused.

## Change 4: Escape answers a translated Cancel

`src/backend/macos/message_dialog.rs`, marked `CMDR-PATCH`: the second button of an `OkCancelCustom` alert gets the Escape
key equivalent. AppKit gives it only to a button whose title is the English "Cancel", so a translated one left Escape
dead. The app's `confirmDialog` (`apps/desktop/src/lib/utils/confirm-dialog.ts`) asks through this. Cmdr's own addition,
not upstream; `apps/desktop/src-tauri/src/commands/confirm_dialog.rs` does the same for its own alert.

## Dropping it

Each change goes when an rfd release carries it (and `tauri-plugin-dialog` reaches that release); with all four gone,
delete this folder, its `[patch.crates-io]` line, and its `exclude` entry. Keep the weak link in `build.rs` for as long
as Catalina is the floor. `desktop-rust-vendor-patch-applied` fails as soon as a bump past 0.18.0 makes cargo resolve
crates.io again.

## Packaging: capped lints

`Cargo.toml` also ends with `[lints.rust] warnings = "allow"`, which every vendored crate carries and every re-vendor keeps (`docs/guides/update-dependencies.md`, the vendored-crate step). It changes no code.
