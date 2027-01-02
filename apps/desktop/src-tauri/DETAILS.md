# Details

Depth and rationale for this area. `CLAUDE.md` holds only the must-knows that prevent silent breakage; everything else (architecture narrative, data flows, decision rationale, edge-case catalogs) lives here.

## One process per data dir

Two Cmdr processes on one data dir corrupt the index (two writers seeding the same entry-ID counter).
`instance_lock.rs` makes that impossible: it takes an advisory `flock` on `.instance.lock` in the data, cache,
and log dirs in the `setup` hook, before the logger and before any database opens, and exits with a native
alert if another process already holds any of them. Anything that relaunches the app against a live data dir (an updater path, a capture script, a test
harness) must let the old process exit, or wait out the lock's ~5 s retry window. Mechanism, rationale, and
the retry-window callers: `docs/tooling/instance-isolation.md` § Instance lock.

**The data dirs keep their bundle-id names** (`com.veszelovszki.cmdr`, `config.rs`'s `BUNDLE_ID`), and that's decided
(David, 2026-10-28, [#282](https://github.com/getcmdr/cmdr/issues/282)). macOS itself names several folders after the
bundle id (`~/Library/WebKit/com.veszelovszki.cmdr`, and `~/Library/Preferences/com.veszelovszki.cmdr.plist`, which is
also the MDM managed-preferences domain), so a rename to plain `cmdr/` could only ever be partial: some folders would
move and the OS-owned ones couldn't. Don't reopen it as a cosmetic cleanup.

## What `lib.rs` is, and what it deliberately isn't

`lib.rs`'s `run()` is the wiring: the `setup` hook's startup sequence and the names of the handlers. It is the ONE place
a reader can see startup order, and order here is load-bearing (the soft open-file limit raised before anything opens a
file, its outcome logged once the logger is up; the hosts before any background work, the data-dir claim before the
logger, settings before the menu bar). So the long linear run of `x::init(app.handle())` calls stays:
breaking it into "phases" would hide the sequence behind function names without adding a boundary anybody owns.

Two kinds of block move out. First, anything with a real owner elsewhere:

- `logging::startup::init()`: resolve the log dir, read the two early settings, install the fern tree, sweep legacy files.
- `menu::install::at_startup(app, &settings)`: pin the UI language, build the bar, run the macOS AppKit passes, place `MenuState`.
- `app_lifecycle::{on_window_event, on_run_event}`: the two builder handlers, plus the shared `stop_background_services`
  all three shutdown routes take (main window closed, main window destroyed, process exiting; none implies the others).
  `on_run_event`'s `Opened` arm is where an OS reveal arrives (macOS only); it hands straight off to `reveal/`.

Second, a whole PHASE whose steps are independent of each other, so lifting it hides no sequence:

- `tauri_builder::configure(builder)`: the `cmdr-media://` URI scheme and every plugin, including the three registered
  behind a `cfg` (MCP bridge in debug, Playwright under its feature, Tauri's updater off macOS). Nothing here observes
  app state or cares what registered before it, which is exactly what makes the cut safe. A new order-free registration
  goes here.
- `platform_startup::install(app)`: each OS's own installers (macOS: the system-look observers, mouse navigation,
  Services, the volume watcher and unmount approver, `ptpcamerad`, the updater's state; Linux: the volume watcher, the
  portal accent color, the title-bar revert; Windows: the system-look observers), one arm per OS behind a pinned
  signature. They observe or hook the OS and don't depend on each other; the call sits at the strictest point any of
  them needs, which its doc names. An installer whose position is part of its contract (the E2E activation policy,
  first) stays on the spine.
- The Windows system-look observer (`system_look/platform/windows/setting_changes.rs`) returns at once: its baseline
  read (one `UISettings` activation plus two `SystemParametersInfoW` calls) runs on the settings window's own thread,
  before the window exists, so it never holds up setup and no signal can beat it. The frontend's first look comes from
  its own `get_accent_color` / `get_display_accessibility` calls either way. Cost: 12.6 ms for the first read at startup (verified on Windows 10 22H2 build 19045.6466, an i3-6100U laptop with
  another agent's cargo build running, one debug-build launch, the file log's `Windows look, read in 12.622ms` line,
  2026-11-19). The thread logs it at debug on every launch, so the file log (always at Debug) has it.
- `crate_deps`: the `use foo as _;` markers `unused_crate_dependencies` needs. Lint artifacts rather than structure, and
  a marker satisfies the lint from anywhere in the crate.

The test for moving a block: either it has a module that already owns the subject, or it's a phase whose steps don't
depend on each other. A block whose only home would be "startup, part 4" stays in `lib.rs`.

## The E2E build's launch mock (`open_mock.rs`)

Every action that hands a path to another app records into `cmdr_file_tools::open_mock` under the `playwright-e2e` feature
instead of launching: `open_path` (`crates/cmdr-file-tools/src/default_app.rs`) and `open_in_editor` (`commands/file_actions.rs`), and "open terminal here"
(`crates/cmdr-file-tools/src/terminal/mod.rs`). The suite creates files and opens them, and it can't close a TextEdit or terminal window,
so real launches would pile up unbounded across runs. It has a module of its own rather than colocated with any one of them
because all three share the store the specs read back through `e2e_opened_paths`. Same shape as the clipboard mock
(`clipboard/mock.rs`): compiled only under the feature, so prod and dev binaries never link it, and it never touches
the OS.

## Shared state is handed in

A function that fetches the volume registry itself hides that from its signature, and its tests share the registry with
every other test in the binary. So (#2561):

- **An argument is the default.** `location/last_roots.rs` takes `volumes: &VolumeManager`. Its callers, two commands and
  the launch wiring, pass `get_volume_manager()`; its tests pass `volume_registry::test_support::own_registry()`, so no
  id has to be unique and nothing has to be unregistered.
- **A struct with one owner holds state**, created at launch and handed on. When the same two or three arguments travel
  together, make the functions methods of a struct that holds them.
- **`FromApp` lists stay at a crate's border** (`cmdr-tools`, `cmdr-agent`), ❌ none between modules in the app.
- **Zero globals isn't the goal.** What belongs to the whole process stays one: a system callback, logging, the crash
  reporter, an id counter. ❌ No dependency injection framework, no app object passed around, no trait for a single
  implementation.

Older code changes when somebody works on it anyway. What `app-globals` counts: `scripts/check/checks/DETAILS.md` § "App
globals".

## Which Apple APIs skip the main-thread rule

`CLAUDE.md` requires an `objc2::MainThreadMarker` for AppKit/Cocoa main-thread-only calls. These are thread-safe and
carry no such requirement, so demanding a marker for them would be busywork: NSURL resource values, `NSFileManager`,
`NSUserDefaults`, CFPreferences (the same store's C face), `NSBundle`, `NSRunningApplication`, LaunchServices,
Keychain, IOKit, and Mach. That's what lets `src/dock/` read the Dock's preferences and ask it to restart from the
blocking pool.

## Where the app answers a subsystem's seams (`host_wiring/`)

Two subsystems live below the app and can't reach it: the index (`crates/cmdr-index/`) and storage backends
(`crates/cmdr-fs/src/volume/host/`). Each declares what it needs as traits, and each has ONE file here that answers,
called from `setup()` before anything can start background work or construct a volume: `host_wiring/index.rs` and
`host_wiring/volumes.rs`. Keeping the answers in one file per subsystem is the point: "what does the app owe the
index?" has a single readable answer, and adding a seam over there means adding a line here.

**Decision: a host is a handle plus its wiring.** The handle (`listing_host::listings()`,
`operations_host::operations()`, `index_host::index()`, `volume_host::host()`, `network_host::network()`) is what
everyone calls, so it names no other part of the app; the wiring names whoever answers each question, builds the host, and hands it to the
handle's `install`. Only `lib.rs` uses `host_wiring/` (and `ipc.rs`, for the
listing events it registers). Why: with both in one module, every caller of the handle
depended on everything the wiring touches, and most of the app was one circle (`module-pairs`, #2051). ❌ Don't cut a
use in a handle by adding a global for it: take the value in `install`.

The two differ in shape, deliberately. The index is reached through a process-wide handle (`index_host::index()`), a
concession to the globals it grew up with. A backend instead takes a cheaply-cloned `VolumeHost` VALUE in its
constructor, so a test can build one with fakes and pass it in, and nothing needs an install-and-restore guard;
`volume_host::host()` is only where the app parks the one it built. Each adapter lives beside the subsystem that can
answer it, listed in `crates/cmdr-fs/src/volume/host/DETAILS.md` and `host_wiring/index.rs`.

**Only the frontend event channel needs a running app**, so in a test binary, where nothing installs,
`volume_host::host()` hands out the real wiring and leaves that one seam (plus the app's runtime and state directory)
unanswered. Everything else — the listing cache, the secret store, the index handle, the priority tracker, the settings
module — is process-global and works there. That's what lets an app-side backend test drive a real volume and then
assert on the real listing cache without standing a Tauri app up; a test that wants FAKES builds its own host instead.
In the app a read before the install is a bug: `host()` reports it and answers detached.

**The volume registry is split the same way.** `crates/cmdr-volumes/src/registry/route_sources.rs` declares what its routes ask, and
`host_wiring/volume_routes.rs` answers. That one installs as `run()` starts, not in `setup()`, and a
registry used earlier ends the app
(`crates/cmdr-volumes/src/registry/DETAILS.md` § "What the routes ask the app").

**The file tools take a plain list instead of traits** (`crates/cmdr-file-tools/src/from_app.rs`), which
`host_wiring/file_tools/` answers and connects right after the volume routes. A tool used earlier ends the app too.

## Number types over IPC (`ipc.rs`, specta bindings)

Tauri's IPC serializes through JSON, so the generated `bindings.ts` never sees a JS `bigint`.

- **Large integers.** `u64` / `i64` / `usize` / `isize` reach the frontend as TS `number` (`bigint` appears nowhere in
  `bindings.ts`), because a JS `number` truncates above 2^53. The values we actually send (file sizes, byte offsets,
  unix timestamps, counts) stay far below that ceiling, so `number` is honest here. If a command ever needs a genuinely
  huge integer (a raw inode, a hash, a nanosecond epoch), don't lean on this: give the field
  `#[specta(type = String)]` plus a serde `with` and parse it on the frontend.
- **A non-`Option` float can still arrive as `null` at runtime.** `serde_json` serializes `NaN` / `Infinity` /
  `-Infinity` as JSON `null`, so a Rust `f32` / `f64` return value that goes non-finite reaches the frontend as `null`
  even though `bindings.ts` types it `number`. The types don't express this, so keep the value provably finite on the
  Rust side (guard the division, clamp the result) rather than relying on the TS signature. This is a latent hazard,
  not an observed one: no crash or error report has shown a non-finite float crossing IPC.

**Decision: the specta trio stays pinned at `tauri-specta`/`specta` `=2.0.0-rc.24` and `specta-typescript` `=0.0.11`.**
rc.25 types every plain `f32` / `f64` as `number | null`. For *return* values that's arguably more honest (see the
`NaN` note above), but it applies the same rule to *parameters*, where it's simply wrong: `viewer_get_lines`
(`target_value: f64`) and the four `media_index_*_threshold` commands take non-`Option` floats, and serde rejects a
JSON `null` for those. Adopting rc.25 would trade a latent, never-observed hazard for a live one the frontend could
trigger by passing `null`, plus ~25 sites of null-handling. Renovate is disabled on all three (`renovate.json`);
re-evaluate on the next rc and bump all three together or not at all.

**Decision: the export runs specta-serde's unified mode (`disable_serde_phases()` in `builder()`).** **Why**: phase
mode splits every type carrying a serde codec (`deserialize_with`, `with`) into `X_Serialize` / `X_Deserialize` even
when a `#[specta(type = …)]` makes both identical (`specta-serde` 0.0.11, `field_has_local_difference`), and the split
spreads to every type that nests it: `FileEntry.path`'s listed-row `deserialize_with` turned `FileEntry`, `DiffChange`,
and the `directory-diff` payload into unions (verified on rc.24 by a regen, 2026-12-09). Our wire is one shape
per type, the one the backend sends; unified mode validates that instead, failing the export when a codec field lacks
its `#[specta(type = …)]`.

`bindings.ts` is generated: change this behavior at the `builder()` call site and regenerate with
`pnpm bindings:regen`, never by hand-editing the output.

**A test-only cargo feature must not move the exported surface.** The regen compiles under the feature set every cargo
check lane shares (`cmdr/virtual-mtp`), so it reuses their `target/` artifacts instead of rebuilding `cmdr` to answer a
different question. A command registered only under such a feature therefore has to be held back from its specta
collector while the crate compiles its own tests, which is where `export_bindings_test` writes the file — the
manifest's `typed unless cfg(test)` group in `ipc.rs` shows the shape, and E2E reaches those commands by raw
`__TAURI_INTERNALS__.invoke` rather than through the typed bindings. Runtime dispatch is untouched: that's a separate
`tauri::generate_handler![]` list. Why the lanes share one feature set: `scripts/check/checks/DETAILS.md` § "One feature
set across the cargo lanes".

The Ask Cmdr bulk-rename review commands register in the same builder and type collector as every other typed command.
Their authority and filesystem behavior live with the agent and write-operation modules, not at this registration edge.

## Typed events from Rust

Rust hears a typed event (`tauri_specta::Event`) by its `NAME` through Tauri's untyped `Listener`
(`app.listen_any(VolumesChanged::NAME, …)`), and reads the payload, when it needs one, with `serde_json::from_str`,
logging at `warn` and dropping a payload that doesn't parse. `clippy.toml` bans `Event::listen`, `listen_any`, `once`,
and `once_any`.

**Why**: those four `expect` on deserializing every payload (the `make_handler!` macro in `tauri-specta` `=2.0.0-rc.24`, read 2026-12-01), and a
Rust listener hears webview emits as well as Rust ones. One malformed payload from JS panics the async runtime's worker.
It happened (Linux E2E, 2026-11-26): the E2E harness re-emitted `volumes-changed` with rows missing non-`Option` bools,
a typed listener panicked, and every MCP command after it hung. `VolumesChanged` itself round-trips
(`volumes_changed_round_trips_through_json` in `volume_broadcast/tests.rs`); the payload was the harness's, which now
types its rows as `LocationInfo` (`test/e2e-playwright/synthetic-volumes.ts`).

## Every webview's native setup (`platform::prepare_webview`)

The `cmdr-platform` plugin (`src/tauri_builder.rs`) reaches every webview the app creates, the config's main window and each
one the frontend opens later, so it carries both the init script and an `on_webview_ready` hook that calls
`platform::prepare_webview`, a seam with one arm per OS (`src/platform/mod.rs` pins the signature).

- **Windows** (`src/platform/windows/webview.rs`): WebView2's browser accelerator keys go off
  (`ICoreWebView2Settings3::SetAreBrowserAcceleratorKeysEnabled(false)` through `with_webview`), so `F5`, `Ctrl+R`,
  `Ctrl+F`, `F3`, `Ctrl+P`, `Ctrl+J`, `Ctrl+G`, `Alt+←/→`, `F7`, zoom, and DevTools do only what Cmdr binds, in every
  window and state, even where nothing claims the key. The keys still reach the page, and the editing and movement keys
  stay WebView2's (`Ctrl+X/C/V`, `Ctrl+A`, `Ctrl+Z`, `Home`/`End`, `Page Up`/`Down`), so text fields keep copy, paste,
  undo, and select-all (Microsoft Learn, `ICoreWebView2Settings3`, `ms.date` 2026-10-19, read 2026-11-18). Tauri 2.12.5
  doesn't expose the switch; tauri-apps/tauri#16397 (`browserAcceleratorKeys`, open on 2026-11-18) would replace this
  with a config field.
- **macOS and Linux**: nothing; a bare WKWebView or WebKitGTK webview has no browser keys of its own.
- The switch holds on each window's first page: in a freshly opened Settings and viewer, `F5`, `Ctrl+R`, `Alt+←`,
  `Ctrl+plus`, `F7`, `F12`, `Ctrl+P`, `Ctrl+Shift+P`, and `Ctrl+J` did nothing of WebView2's (verified on Windows 10
  22H2, WebView2 157.0.4341.60, with OS key input, 2026-11-19, `docs/notes/windows-port/real-windows-check-2026-11-19.md`).
  Still unverified: whether `F6` / `Shift+F6` / `Ctrl+M` sit outside it and need the per-key
  `IsBrowserAcceleratorKeyEnabled(FALSE)` in an `AcceleratorKeyPressed` handler (the menu spike's `install` shows the
  wiring: `git show c15f567151:tools/menu-spike/src/win.rs`, deleted with task 63 step 12).

## Which Windows runs Cmdr

Windows 10 22H2 and Windows 11, x86_64 first, ARM64 later (David, 2026-11-04). Windows 10 goes when WebView2 drops it
(Microsoft promises WebView2 updates on 10 22H2 until at least 2028-10). Why: Windows 10 was 25.13% of Windows
desktops (StatCounter, 2026-10; Windows 11 74.29%), and Total Commander's audience likely skews to it. The cost is a few
fallbacks where Windows 11 has extras (EcoQoS, Mica, 24H2 block-clone copies) and a Windows 10 machine in each
release's QA. Hard floor: Windows 7, 8, and 8.1 are out, since WebView2 stopped updating there in 2023-01 and Rust's
tier-1 `x86_64-pc-windows-msvc` has needed Windows 10 since 2024. The macOS floors: `docs/notes/system-requirements-and-es2025.md`.

## Tauri config per platform

`tauri.conf.json` holds what every platform shares; `tauri.macos.conf.json`, `tauri.linux.conf.json`, and
`tauri.windows.conf.json` hold what only that OS reads. Tauri merges the target's file over the shared one as a JSON
Merge Patch (RFC 7396), in the CLI and again in tauri-build and `generate_context!`, and only then applies a `-c`
override (the wrapper's instance config, the release's Finder-extension overlay), so an override still wins (verified on
tauri-utils 2.10.2's config parser and tauri-cli 2.12.4's config loader, source read 2026-11-11).

**`bundle.resources`** is shared, and each platform puts it in its own resource folder: `Cmdr.app/Contents/Resources/` on
macOS, beside `Cmdr.exe` on Windows (`scripts/windows-package/msix.go` copies the same map into the Store package), and
`/usr/lib/Cmdr/` in the deb, the rpm, and the AppImage. It holds `resources/ai/` and the repo root's
`THIRD-PARTY-NOTICES.md`, which the licenses of what we ship ask to travel with the app (about 1.1 MB, 0.1 compressed).
It's a map because a list files a path outside `src-tauri` under `_up_/_up_/_up_/`. ❌ Don't set `bundle.resources` in a
platform file: a merge could drop the notices. `tauri_config.rs` fails when either happens, and `windows-package` and
`vet-nsis` refuse a Windows package without the file.

- **macOS**: the main window's overlay chrome (`titleBarStyle`, `trafficLightPosition`, `hiddenTitle`,
  `acceptFirstMouse`, which tauri-runtime-wry and wry apply only on macOS), `bundle.macOS` (signing identity,
  `minimumSystemVersion`, entitlements, extra bundle files), and `bundle.targets` `app`, `dmg`.
- **Linux**: `bundle.linux` (the `.desktop` template, named for the deb and the rpm; the AppImage takes the deb's; and the
  tray library each recommends, below) and `bundle.targets` `deb`, `rpm`, `appimage`.
- **Windows**: `bundle.targets` `nsis`, an NSIS install per user (`currentUser`, no admin), and the WebView2 bootstrapper
  embedded in the installer (`embedBootstrapper`, about 1.8 MB). Why (Decision/Why, 2026-11-04): NSIS cross-builds,
  installs per user without admin, and is what the updater swaps; an MSI builds only on Windows (WiX v3), so it waits
  until an enterprise asks. `currentUser` (`%LOCALAPPDATA%`) suits a file manager that updates itself. The default
  `downloadBootstrapper` (0 MB) fails an offline-ish install, while `offlineInstaller` (+127 MB) and `fixedVersion`
  (+180 MB) aren't worth their size. The window keeps native decorations, as on Linux: ❌ no custom title bar fighting
  Snap Layouts. `createUpdaterArtifacts` is off there: the updater's signature
  must name the version (`--app-version`), which the bundler's own signing never writes, so the release signs the
  installer itself (`docs/guides/releasing.md` § Windows releases), and a key-less local `tauri build` bundles
  instead of failing at the signing step. `publisher` is the company, since NSIS otherwise derives it from the
  identifier (`veszelovszki`) for the installer and Apps & features. The Store's MSIX is packed outside Tauri
  (`apps/desktop/packaging/msix/CLAUDE.md`). Plus the whole CSP, restated with `http://cmdr-media.localhost`
  where the shared one says `cmdr-media:`: WebView2 serves a custom scheme as `http://<scheme>.localhost` (tauri 2.12.5
  `protocol::origin`, source read 2026-11-18). Restated rather than shared so the macOS and Linux CSP never name a
  plain-`http` localhost origin. `tauri_config.rs` fails when the copy drifts or `useHttpsScheme` appears (it would move
  the origin to `https://`).
- Each platform's targets are exactly what `"all"` expanded to there (tauri-bundler filters the list by the target OS),
  Windows' minus MSI.

Gotcha/Why: a merge patch REPLACES arrays, so `tauri.macos.conf.json` restates the whole main window, and that copy can
drift from the shared one. `tauri_config.rs` fails a test when it does, or when a macOS-only key lands in the shared
file.

Decision/Why: `macOSPrivateApi` stays shared, and the `macos-private-api` feature stays on for every target. tauri-build
fails the build when the `tauri` dependency's features differ from what the effective config asks for, and it checks
the `[dependencies]` entry, or else every `[target.*]` entry, against the one target being built (tauri-build 2.7.4's
`manifest::check`, source read 2026-11-11), so the feature can't differ per target while the key does. The Tauri CLI rewrites `Cargo.toml` to
match in the same way. Both are inert anyway: the feature has been a no-op since Tauri 2.12.1 (`tauri` 2.12.5 crate
docs; `tauri-runtime`'s feature is empty, and wry 0.57 uses the private API unconditionally).

**The Windows app manifest** is `windows/app.manifest`, read only for a Windows target. Under MSVC, `build.rs` has the
linker embed it in every binary (`/MANIFEST:EMBED`, `/MANIFESTINPUT`) and gives tauri-build
`WindowsAttributes::new_without_app_manifest()`: tauri-build's resource reaches the app's bins only, and a test binary
without the Common Controls v6 dependency fails to load (`STATUS_ENTRYPOINT_NOT_FOUND`, verified on the Windows 10
22H2 builder, `cargo nextest run -p cmdr`, 2026-11-18). The GNU target hands it to tauri-build as
`WindowsAttributes::app_manifest`.
It replaces tauri-build's default, so it repeats that default's Common Controls v6 dependency (the native dialogs need
it) and adds `longPathAware` (paths past 260 characters, once the machine's `LongPathsEnabled` policy is on too) and
per-monitor-v2 DPI awareness (`dpiAwareness` `PerMonitorV2`, with `dpiAware` `true/pm` for an OS that predates it).
Element names and namespaces follow Microsoft's "Application manifests" reference (read 2026-11-11).

**macOS link arguments** in `build.rs`: `link_staged_safari_webkit` (main executable only) lets 10.15 and 11 run on a
Safari update's WebKit, and `weak_link_uniform_type_identifiers` (every binary, test harnesses included) keeps the macOS
11 `UniformTypeIdentifiers` framework that `rfd` links from stopping dyld on 10.15. Why and evidence:
`docs/notes/system-requirements-and-es2025.md` § "The WebKit an app gets on older macOS" and § "Effective minimums
imposed by the stack". `desktop-macos-framework-floor` fails a build that loses either.

### The Linux tray library

No Linux package of ours carries or requires the tray library (why, a license question:
`scripts/release-assets/DETAILS.md` § "What the AppImage hands out"). The deb and the rpm recommend it, so a package manager
installs it by default.

tauri-cli has no switch for this. When it finds `tray-icon` among the `tauri` dependency's features in the app's
`Cargo.toml`, it copies `libayatana-appindicator3.so.1` into the AppImage (linuxdeploy then adds all it links), makes it a hard
dependency of the deb and the rpm, and panics on a builder that has no `-dev` package for it. It doesn't read the features of
a dependency inherited from the workspace, so `tauri` is one (`workspace = true`), which turns all three off (verified on
tauri-cli 2.13.1, source read and both ways bundled, 2027-01-02). `tauri_config.rs` fails when the entry goes back, and
`scripts/linux-package.sh vet-appimage` catches a tauri-cli that starts reading it.
