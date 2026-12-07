# notify-debouncer-full 0.7.0, patched

The crates.io release of `notify-debouncer-full` 0.7.0 (checksum `c02b4917…bb302`, as `Cargo.lock` pinned it), swapped
in through the root `Cargo.toml`'s `[patch.crates-io]` (and `fuzz/Cargo.toml`'s). Everything here is the published
package byte for byte, apart from the change below and the files left out:

- `Cargo.lock`: a path dependency resolves through the workspace lockfile, so it was never read, and `osv` would scan
  its stale pins as if they shipped.
- `.cargo-ok`: cargo's own unpack marker.

## The change

All in `src/lib.rs`, each spot marked `CMDR-PATCH`, a backport of what 0.8.0 does (`new_debouncer_opt`'s worker, read
from the crates.io 0.8.0 package, 2026-12-07):

- **The debouncer thread sleeps until there's work** (#1345). 0.7.0's thread slept one tick (a quarter of the debounce
  window unless `tick_rate` says otherwise) in a loop forever, so every debouncer woke 20 times a second at a 200 ms
  window while nothing happened. Now it waits on a `Condvar` with no timeout while `is_idle` (no queued event, rescan, or
  error), the watcher's handler notifies it on the idle-to-pending edge, and `set_stop` notifies it under the lock so a
  drop can't leave it parked. Once woken it ticks exactly as before until the queues drain, so delivery timing is
  unchanged.

Every debounced watch in the app pays less: pane listings off macOS (`notify_stream.rs`), Downloads, `.git`, the
viewer's tail mode, archives, restic snapshots, and the managed-policy watch, on every OS.

Measured (macOS 27, debug build, 2026-12-07): eight idle watches made 142 context switches a second in the whole test
process on crates.io 0.7.0, and 1 on this copy. `cmdr-viewer`'s
`idle_debounced_watches_do_not_wake_and_still_deliver` pins it (Linux reads the same counter from `getrusage`; Windows
has no reader yet, so the cell measures nothing there).

## Dropping it

0.8.0 ships the same wait; it needs `notify` 9, so it moves with #1618 (`vendor/notify/CMDR-PATCH.md` § "Dropping it").
Delete this folder, both `[patch.crates-io]` lines, and its `exclude` entry then. `desktop-rust-vendor-patch-applied`
fails as soon as a bump past 0.7.0 makes cargo resolve crates.io again.
