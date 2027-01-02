# tauri 2.13.1, patched

The crates.io release of `tauri` 2.13.1 (`.crate` checksum `f32140a0…d220cf`, as `Cargo.lock` pinned it; upstream
`tauri-apps/tauri` at `e8a79864`, path `crates/tauri`), swapped in through the root `Cargo.toml`'s `[patch.crates-io]`.
Everything here is the published package byte for byte, apart from the change below and the one file left out:

- `Cargo.lock`: a path dependency resolves through the workspace lockfile, so it was never read, and `osv` would scan
  its stale pins as if they shipped.

## The change: async commands are boxed in release builds too

`src/ipc/mod.rs`, `InvokeResolver::respond_async_serialized`, marked `CMDR-PATCH`. Upstream boxes a command's future in
debug builds only (for compile time) and spawns it as its own type in release builds, so Tokio's task harness and
Tauri's reply code are compiled again for every async command. Upstream's `TODO` there asks whether release should box
too. Here it always does: the `#[cfg(debug_assertions)]` split is gone, and so is the gate on
`respond_async_serialized_dyn`.

Why: Cmdr has hundreds of async commands. Their reply code was 8.0 MB of its machine code, and a stripped build with
this change and no exported symbols was 14.5 MB smaller than one with neither (`docs/notes/app-size-2027-01-02.md`, the
two weren't measured apart). The cost is one heap allocation per async command call, next to a JSON parse and a
hop through the webview.

Nothing else differs: same order, same runtime, and a panic in a command still unwinds into the same task.

## The upstream proposal (a draft, ❌ not sent: David approves upstream PRs)

Title: `perf(core): box async command futures in release builds too`

> In debug builds, `respond_async_serialized` boxes the command's future, so the spawn and reply code is compiled once.
> Release builds spawn each command's own future type, and the `TODO` asks whether they should box too.
>
> For an app with many async commands, boxing makes a real difference to the binary: in ours (a file manager, aarch64
> macOS, thin LTO), the per-command copies of Tokio's task harness and `return_result` were 8 MB of machine code. It
> costs one allocation per call, which is small next to deserializing the arguments and crossing the webview.
>
> This drops the `cfg` split, so debug and release take the same path. If you'd rather keep today's default, a Cargo
> feature would work for us too.

Needs upstream's change file in `.changes/` (`"tauri": "patch:perf"`), and a measured per-call cost before it goes out.

## Dropping it

When a Tauri release boxes async commands in release builds (or offers a feature that does): delete this folder, its
`[patch.crates-io]` line, and its `exclude` entry. A Tauri bump before that re-vendors: unpack
the new `.crate`, re-apply the marked place, and keep the lint block below. `desktop-rust-vendor-patch-applied` fails as
soon as a bump past 2.13.1 makes cargo resolve crates.io again.

## How a security fix upstream reaches us

`osv-scanner` reads `Cargo.lock` by name and version, so its daily run names this copy when an advisory covers 2.13.1.
`cargo-deny` doesn't: it skips every crate without a registry source. The weekly dependency pass looks at each vendored
crate by hand.

## Packaging: capped lints

`Cargo.toml` also ends with `[lints.rust] warnings = "allow"`, which every vendored crate carries and every re-vendor
keeps (`docs/guides/update-dependencies.md`, the vendored-crate step). It changes no code.
