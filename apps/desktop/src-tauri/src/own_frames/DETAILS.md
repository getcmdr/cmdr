# Own frames: details

## Where a name comes from

`frames_std_cannot_name` walks the stack (`backtrace()` from execinfo) and names each frame in our image, in this order:

1. **The symbol file**, `Contents/Resources/symbols/<arch>.cmdrsym`, when its UUID is the running image's. A shipped app.
   Format: `crates/cmdr-symbols/DETAILS.md`. The release makes it (`docs/guides/releasing.md` § Symbols).
2. **The symbol table in memory**, which dyld keeps mapped in `__LINKEDIT`, when the executable on disk is no longer this
   image (its `LC_UUID` differs, or can't be read). An unstripped build an update replaced.
3. **Nothing**: a stripped app whose symbol file is missing or damaged. Frames read `Cmdr+0x…`, which `atos` resolves
   against the release's unstripped binary, and the crash reporter puts the panic's source line in front so it still groups
   (`lead_with_the_place`). `std` would call every frame `__mh_execute_header`.

An unstripped build still on disk (dev, test, E2E) returns `None`, and the caller keeps `std`'s names. A frame in a system
library gets its exported name from `dladdr`, or stays a bare address.

## The stale binary (CRASH-6AUVK)

A silent update replaces `Cmdr.app` while the old process runs until its relaunch. `std` then named every frame from the
NEW build: plausible names, all wrong. CRASH-6AUVK (0.62.0, macOS 27.0.1, 2026-12-05) blamed `media_index_find_similar`
and `reqwest` for an `NSOpenPanel` panic; 0.62.0's `lang_start_internal` address lands exactly on
`ConnectingTcpRemote::poll` in 0.63.0's binary (`nm -n` on both releases' `aarch64.app.tar.gz`, 2026-12-05). The open
handle covers a shipped app: an unlinked file stays readable until the process closes it.

- **Why names, not bare offsets**: the server's `top_function` picks the first `cmdr_lib::` frame by name.
- **A stack starts at whoever asked** (`from_the_caller`): with the walker's own frame in front, every panic of a stripped
  build fell into one group (seen on the first stripped build, 2027-01-02).
- **Known gap**: a Linux package upgrade can replace the binary the same way; it'd need the ELF build id compared.

## The copy in the data dir

A native crash is named at the next launch, and by then an update may have put another build in the bundle. So each build
copies its symbol file to `<data dir>/crash-symbols/<uuid>.cmdrsym` at launch, on a background thread, once per version
(1.4 MB), and drops the others'. It does that after the crash reporter has read the last session's crash, which is the one
that may need the old copy. Panics don't: they're named while the process runs.

## Errors: addresses now, names later

`log_error!` captures a stack at every user-visible failure, on any thread. `addresses_std_cannot_name` only walks it, which
costs less than `std`'s capture did, and `../logging/call_stack.rs` names what's waiting on one background thread. So in a
shipped app the backtrace record lands a moment after its error line, and one still waiting when the app dies is lost.

## Tested

`platform/macos_test.rs`, in-process, with a symbol file holding one name for the running image, and with a file on disk
carrying another image's UUID. Not with a child that replaces its own file: launching a never-seen copy of the 0.5 GB test
binary cost 3–5 s of macOS first-launch assessment (macOS 27.2, `time` on a fresh copy vs. a second exec, 2026-12-18),
past nextest's 8 s cap under load. A real stripped app: `crash_reporter/DETAILS.md` § Checking a stripped build.
