// The lint set this crate is held to lives in the workspace root's
// `[workspace.lints]`, opted into by `Cargo.toml`'s `lints.workspace = true`.
// It's there rather than here so the crates under `crates/` share one definition.
//
// This one can't go with them: it's judged per compilation unit, so as a
// package-wide flag every bin, integration test, and bench would report ~100
// "unused extern crate" errors for deps only the lib uses. It catches
// platform-specific cfg mismatches, and the `use foo as _;` markers it needs
// live in `crate_deps.rs`.
#![warn(unused_crate_dependencies)]

// An unknown target is one outside macOS, Linux, and Windows (`cmdr_host`, set by `build.rs`
// through `cmdr-platform-cfg`). Windows is known: it fails, if it fails, at each platform seam
// still missing its arm, which is the per-seam list the Windows lane exists to show.
// `docs/guides/platform-seams.md`.
#[cfg(not(cmdr_host))]
compile_error!("Cmdr builds for macOS, Linux, and Windows only; see docs/guides/platform-seams.md");

// These host primitives live in `cmdr-fs` so every crate in the workspace shares
// one copy, and are re-exported here at their original paths: poison-free
// locking, the count/noun formatter, thread QoS, the process-memory readers, and
// the SQLite connection factories over the one process-wide page-cache slab.
// `crate::ignore_poison::…`, `crate::pluralize::…`, `crate::thread_qos::…`,
// `crate::process_memory::…`, and `crate::sqlite_util::…` all still resolve.
pub use cmdr_fs::ignore_poison::IgnorePoison;
pub use cmdr_fs::{ignore_poison, pluralize, process_memory, sqlite_util, thread_qos};

mod ipc;
mod ipc_dispatch;

mod logging;

/// "Tell me about this": gathers a file or folder's fact card. See its `CLAUDE.md`.
mod about;
mod adb;
mod agent_follows;
mod agent_llm;
mod agent_memory;
mod ai;
mod ai_effects;
mod analytics;
mod app_lifecycle;
mod app_text;
// Keep running with no window: the menu bar item, the window's rebuild, start at login.
mod background;
// Core Foundation property lists as `plist::Value`, shared by every CFPreferences reader.
/// Test-only: invariants over the `capabilities/` manifests, which no other
/// code references (Tauri reads them at build time).
#[cfg(test)]
mod capabilities;
mod child_window_lifecycle;
mod child_window_state;
// The `cmdr` terminal command: the URL its script sends and the app menu's install link.
// macOS-only, like the `RunEvent::Opened` delivery it feeds (`reveal/`).
#[cfg(target_os = "macos")]
mod cli;
mod clipboard;
mod commands;
mod config;
mod crash_reporter;
mod crate_deps;
mod data_wipe;
/// The dialog gallery's fixture tree (Debug > Soft dialogs). Dev and E2E builds:
/// `dialog-inset.spec.ts` drives the gallery, and the disk-backed dialogs need a
/// real tree to scan. Never in a shipped build.
#[cfg(any(debug_assertions, feature = "playwright-e2e"))]
mod dev_fixtures;
mod device_volumes;
mod diagnostics_snapshot;
// The macOS Dock: reading `persistent-apps` and putting Cmdr in it. No other platform has one.
#[cfg(target_os = "macos")]
mod dock;
mod downloads;
#[cfg(target_os = "macos")]
mod drag_image_detection;
#[cfg(target_os = "macos")]
mod drag_image_swap;
#[cfg(test)]
mod drive_cells;
mod drive_indexing;
mod drives_host;
mod drop_in;
mod error_reporter;
mod events;
mod favorite_gate;
mod favorites;
mod fda_gate;
mod feedback;
mod file_system;
mod file_viewer;
mod fkey_mode;
mod font_metrics;
mod go_to_path;
mod grants;
mod host_wiring;
pub mod icons;
mod index_host;
mod install_id;
// Whether this run is the first of a newly installed version (#1019).
mod after_update;
// Is this copy of Cmdr in an Applications folder? Shared by the Dock pin and the reveal handler,
// which must not disagree about it. macOS-only, like both of them and the `running_bundle()` it
// holds, which the updater asks too.
#[cfg(target_os = "macos")]
mod install_location;
mod instance_lock;
mod intl;
mod licensing;
#[cfg(target_os = "linux")]
mod linux_icons;
mod listing_host;
mod listing_index_sizes;
mod location;
mod main_window_show;
mod main_window_visibility;
// What an organization's MDM profile restricts (telemetry, updates, AI).
mod managed_policy;
mod mcp;
mod media_index_state;
mod menu;
#[cfg(target_os = "macos")]
mod mouse_nav;
mod mtp;
mod multi_rename;
#[cfg(target_os = "macos")]
mod native_drag;
mod native_picker;
mod native_text;
mod net;
#[cfg(test)]
mod network_cells;
mod network_host;
mod notifications;
#[cfg(feature = "playwright-e2e")]
use cmdr_file_tools::open_mock;
mod operation_log_host;
mod operations_host;
mod own_frames;
mod permissions;
mod platform;
mod platform_startup;
mod policy_effects;
mod priority;
mod prod_instance;
mod proxy;
mod quick_look;
mod quit;
mod recents;
mod redact;
mod remote_edit;
mod report_state;
mod restricted_paths;
// Not `#[cfg(target_os = "macos")]`, though every part of the mechanism is: `RevealDelivered`
// has to resolve on every platform for `ipc.rs`'s `collect_events!`, which can't cfg-gate
// inline. The three macOS-only submodules are gated inside (`reveal/mod.rs`).
mod reveal;
mod s3_costs;
mod search;
mod secrets;
mod security_advisories;
mod security_log;
mod security_notices;
mod selection;
mod send_schedule;
// `Cmdr > Services`: what Cmdr tells AppKit it can hand a service, and what the selection is at the
// moment one is picked. macOS only. An outer `///` here would merge with the module's own `//!`
// header and break its intra-doc links (see the `rustdoc` check's hint).
mod server_request;
// A saved SFTP, WebDAV, or S3 server moving to a new address, and everything
// that follows it.
mod server_move;
// Saved servers: listed, saved, edited, dialed. Below `commands` and `cmdr-agent`.
mod saved_servers;
#[cfg(target_os = "macos")]
mod services_menu;
mod settings;
// `cmdr://settings/…` links, on every OS.
mod settings_file;
mod settings_link;
// The IPC side of a mutation's late end: the engine hands it to a callback, this broadcasts it.
mod settled;
// The saved-and-live SFTP and WebDAV servers, as volume rows.
mod server_volumes;
// A second launch (a settings link's too) handing off to the running Cmdr on Windows and Linux,
// and Windows' "Open in Cmdr" and jump list. A platform seam whose macOS arm does nothing.
mod shell_open;
// The queue's progress on the Dock tile, the taskbar button, or the launcher entry.
mod shell_progress;
mod short_id;
mod space_poller;
/// Ask Spotlight which folders this user has been working in. One narrow question,
/// coupled to nothing: see the module's own docs.
mod spotlight;
mod state_recovery;
mod suggested_ops;

#[cfg(test)]
mod agent_cells;
/// What the evals on real models share.
#[cfg(test)]
mod model_eval;

// Synchronize folders (⌘S): the dialog's sessions and the presets file.
mod sync;
mod system_events;
// What the OS says about how things should look: accent, Display options, Liquid Glass, Text Size.
mod system_look;
mod system_memory;
mod system_strings;
mod tauri_builder;
/// Test-only: invariants over the per-platform Tauri config files, which no other code
/// references (Tauri reads them at build time).
#[cfg(test)]
mod tauri_config;
mod test_mode;
/// The sanctioned way to wait for background work in a Rust test. See `docs/testing.md`.
#[cfg(test)]
pub(crate) mod test_support;
#[cfg(test)]
mod tool_cells;
// Custom themes: the themes folder, safe reads, the last good theme, the commands, the event.
mod themes;
mod ui_state;
/// Why a volume id has no registered volume: not connected yet, or gone.
mod unregistered_volumes;
mod update_schedule;
mod updater;
mod usage;
mod visits_host;
mod volume_broadcast;
mod volume_discovery;
mod volume_host;
mod volume_listing;
// The volumes this run holds, by id, and which one serves a path. Below everything that asks.
mod volume_registry;
mod volumes;
mod whats_new;
mod window_events;
mod window_state;
// Sent text read as a path, below the command edge.
mod wire_path;

use tauri::Manager;

// The Tauri command surface lives in `ipc.rs`, which
// exposes them through a typed `tauri_specta::Builder`. See `ipc.rs` for the
// migration recipe.

// ── On this file's length ────────────────────────────────────────────────────
//
// What's left is the crate's module map plus `run()`, and `run()` is one strictly
// ORDERED sequence whose order is load-bearing in ways the code says out loud (the
// panic hook goes in before anything in this crate can panic; the E2E data-dir
// guard goes in before anything resolves persisted state).
//
// ❌ Don't shorten it by lifting stretches of that sequence into `startup/*.rs`
// helpers. That buys line count and pays for it by making the ordering constraints
// invisible at the call site, which is exactly the class of silent detachment this
// repo keeps getting bitten by. The cut that IS right is by phase, for phases that
// are genuinely independent of each other: `tauri_builder::configure` holds the
// pre-`setup` registrations, where nothing observes app state or cares what ran
// before it. A new order-free registration belongs there; anything that has to
// happen after another step belongs in the spine below.
//
// The same holds per OS: an order-free installer only one OS has (an observer, a
// watcher, a native hook) goes in that OS's arm of `platform_startup/`, which runs at
// one point on the spine; anything else keeps its own line here.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // A launch as the F-key guard (`fkey_mode/guard.rs`) is a tiny process that waits for its
    // parent Cmdr to go and then restores the keyboard: it must branch off before any setup,
    // so it never opens a window, a log, or a lock.
    if let Some(code) = fkey_mode::guard::run_if_requested() {
        std::process::exit(code);
    }

    // Before anything in this crate can panic. It can't write a crash file until
    // `crash_reporter::init` resolves the data dir; see `crash_reporter/CLAUDE.md`.
    crash_reporter::install_panic_hook();

    // What a path through a `.git` or a backup is read by, so before the routes that ask it.
    host_wiring::drives::install_listing_parts();
    // Before anything can use the volume registry: a use earlier than this ends the app
    // (`volume_registry.rs`). It keeps nothing, so it needs no running app.
    host_wiring::volume_routes::install();
    // The same for what the file tools ask of the app: it looks every answer up when it's asked.
    host_wiring::file_tools::connect();

    // Before anything reads a state file: one set aside earlier would miss the security log.
    state_recovery::install();

    // Before anything opens a file: a Dock-launched macOS app's soft open-file limit is
    // usually 256, which SQLite, watchers, sessions, and walks together outgrow. Logged once
    // the logger is up, below. See `cmdr_fs::open_file_limit`.
    let open_file_limit = cmdr_fs::open_file_limit::raise();

    // Every OS-default dir hangs off the build's own identifier (#820): record it first.
    let context = tauri_builder::ready_for_bridge(tauri::generate_context!());
    config::set_app_identifier(&context.config().identifier);

    // Before any window exists: Windows reads the taskbar button's AppUserModelID when it
    // creates the button (`platform/windows_app_identity.rs`).
    platform::claim_app_identity(&context.config().identifier);

    // Refuse to start an E2E run with no isolated data dir: it would resolve every persisted
    // store to the developer's real prod dir and corrupt it (e.g. a screenshot `favorites.add`
    // bleeding "left" favorites into prod). Must run before anything resolves a data dir.
    test_mode::guard_e2e_requires_data_dir();

    // Type-safe IPC: collect every command and event into a tauri-specta Builder.
    // The same Builder is attached to `tauri::Builder::default()` below.
    // `bindings.ts` is regenerated explicitly via `pnpm bindings:regen` (which
    // invokes the ignored `ipc::tests::export_bindings_test` and post-processes
    // with oxfmt); CI's `bindings-fresh` check fails when it drifts. Don't
    // re-export at runtime. Without the test's header + oxfmt postprocess, that
    // path silently overwrites the committed file with raw specta output on
    // every dev launch.
    let specta_builder = ipc::builder();
    // `invoke_handler()` returns an owned closure (it clones the command map
    // internally), so we grab it here before moving `specta_builder` into the
    // `setup` closure where `mount_events` registers the typed events.
    // Times each dispatch, so a sync command holding the main thread names itself (#1307).
    let invoke_handler = ipc_dispatch::timed(specta_builder.invoke_handler());
    #[cfg(feature = "playwright-e2e")]
    let invoke_handler = commands::e2e::answering_stubbed_ipc(invoke_handler);

    // The `cmdr-media://` scheme and every plugin. Order-free by construction, so
    // it lives in one place off the spine; see `tauri_builder.rs`.
    //
    // First, a restart must not repeat what this launch was asked to open (`shell_open/restart_args.rs`).
    let builder = shell_open::restart_args::drop_one_time_args(tauri::Builder::default(), std::env::args_os());
    tauri_builder::configure(builder)
        .setup(move |app| {
            // Everything the listing engine needs from this app, first: nothing may
            // open a listing before its events and runtime are wired. Mirror of
            // `cmdr_listing::host`, which declares the other side of each seam.
            host_wiring::listing::install(app.handle());

            // Everything a storage backend needs from this app, in one place.
            // Must run before any volume is constructed. Mirror of
            // `cmdr_fs::volume::host`, which declares the other side of each seam.
            host_wiring::volumes::install(app.handle());
            // What every connect, probe, and saved-server list needs, right after what it's built on.
            host_wiring::network::install(app.handle());
            // The gate every drive's index starts and stops through, and what an eject and a mount
            // mean, right after the network they hand shares to.
            host_wiring::drives::install(app.handle());

            // The operation log, detached until `operation_log_host::start` opens it
            // below: anything that journals or rolls back reaches this one handle.
            let operation_log = operation_log_host::install();

            // The write engine, journaling into the log above (passed by value,
            // never re-read). ❗ Startup order is a contract: the operation log,
            // then this, then the leftover sweep below, then `register_volumes`.
            // Its runtime is the volume host's, so after it; unconditional, so a
            // data-dir failure still leaves an app that can copy. Mirror of
            // `cmdr_operations::host`.
            // The OS shell's progress bar, before the engine whose facts feed it.
            shell_progress::install(app.handle());
            // The menu bar item's transfer rows are fed the same facts (`background/tray.rs`).
            background::tray::install(app.handle());

            // What the tools need of the app, before anything can call one.
            host_wiring::tools::connect(app.handle());
            // And what the assistant needs, before anything can ask it.
            host_wiring::agent::connect(app.handle());
            // The card lookup the agents' `about_item` reads. Before the engine, so before any
            // tool's host is built (`crates/cmdr-tools/src/hosted/mod.rs`).
            cmdr_tools::hosted::set_about(std::sync::Arc::new(about::agent_tool::AppAbout));

            host_wiring::operations::install(
                app.handle(),
                operation_log.clone(),
                cmdr_tools::hosted::protected_entries(),
            );

            // Mount the typed `tauri-specta` events onto the app. Required before any
            // `Event::emit` / `Event::listen` resolves a name. Collection: `ipc.rs`.
            specta_builder.mount_events(app);

            // E2E: keep a test run's swarm of windows from stealing the developer's
            // focus. The activation policy is the robust lever — a `Prohibited` app
            // can never become the active application, which defeats every focus path
            // at once (launch-time activation, a child window's `makeKeyAndOrderFront`)
            // regardless of how many windows a run opens. Paired with per-window
            // `orderBack:` so the windows also stay visually behind (see
            // `commands::window_ordering::show_main_window` and `order_window_to_back`).
            // Strictly additive: gated on `CMDR_E2E_MODE`, so production is untouched.
            #[cfg(target_os = "macos")]
            if test_mode::is_e2e_mode() {
                app.set_activation_policy(tauri::ActivationPolicy::Prohibited);
            }

            // Claim the data, cache, and log dirs before anything opens a database AND before the logger: two
            // processes on one index corrupt it silently, and a refused one must not touch the
            // running app's `cmdr.log` either (#812). It exits before the (hidden) main window is
            // ever shown. See `instance_lock.rs`.
            //
            // On Windows and Linux a Cmdr already running on this data dir takes this launch's request
            // (a settings link, a plain launch, on Windows also "Open in Cmdr" and a jump list
            // click) first, and this process ends without touching either (`shell_open/`).
            if shell_open::hand_off(app.handle()) {
                std::process::exit(0);
            }
            let claim = instance_lock::claim_app_dirs_or_exit(app.handle());

            logging::startup::init();
            claim.log(); // what the claim found, now that a logger can record it
            // Asked here, read at the FDA gate below: the OS's permission service can hang, and setup runs
            // on the main thread, so nothing in it may wait for the answer (`permissions/shared_check.rs`).
            let fda_check = permissions::LaunchCheck::begin();
            state_recovery::sweep_leftover_temps_of(app.handle()); // before anything writes one
            open_file_limit.log(); // the raise at the top of `run`

            // Answer later launches, and act on this one's own request once the window listens.
            shell_open::start(app.handle());

            proxy::start(app.handle());

            // Which folders the person opened: their data, so a store of its own. After the
            // instance lock too, since it moves what an older build kept inside its index.
            host_wiring::visits::install(app.handle());

            // Everything the index needs from this app, in one place. Must run before anything
            // can start background work, and AFTER the instance lock: building the index moves a
            // drive index an older build left in the data dir, which is only safe while no other
            // process can have those files open. Mirror of `indexing/host/`, which declares the
            // other side of each seam.
            host_wiring::index::install(app.handle());

            // Snapshot the diagnostics id into a cheap static before anything that might crash,
            // so the panic hook can read it without allocating or locking. Mints both install
            // ids on first launch.
            install_id::init();

            // The security event log, before anything that records into it: the managed policy
            // right below notes itself there at launch.
            security_log::init(app.handle(), data_wipe::has_wiped);
            // The in-app notice for a refused access attempt hangs off the same log (#457).
            security_notices::init(app.handle());

            // Set an unreadable settings, shortcuts, app-status, or license file aside before
            // anything loads one: the store plugin would read it as empty and its next save would
            // overwrite the evidence. After the instance lock (one process renames) and the
            // security log (each recovery is recorded), before the policy and crash reporter
            // below read `settings.json`. The notice waits in a queue until the main window asks.
            // From here on, a list whose save doesn't land nudges the main window too.
            state_recovery::init(app.handle());
            // An import the last session didn't finish comes back out first, so every store below loads
            // the files as they were before it.
            settings_file::finish_interrupted(app.handle());
            state_recovery::recover_plugin_stores(app.handle());
            host_wiring::visits::read_the_switch_again(app.handle());

            // What withdrawing cloud AI consent, or a policy that narrows AI, stops above `ai`: the
            // running Ask Cmdr turns and the card's verdict.
            ai::effects::connect(ai_effects::all());
            // The organization's managed policy, before anything that might send: the crash
            // reporter's next-launch path below is the first. The read is lazy anyway (no caller
            // can see an unloaded policy); this puts its one main-thread `cfprefsd` trip here.
            // What a policy sets off is `policy_effects`' one ordered list.
            managed_policy::init(policy_effects::for_app(app.handle()));
            // The agent grant store: picked from this code's own entitlements, read once, and said once if it
            // can't be trusted (a notice and a log line). Off the main thread.
            match config::resolved_app_data_dir(app.handle()) {
                Ok(dir) => grants::store::start_at_launch(dir),
                Err(e) => log::warn!("No app data dir, so no agent holds a grant this session: {e}"),
            }
            // The selected theme, read off the main thread (it goes through the policy above).
            // Windows ask for it over IPC; fills wait for the main window's support report.
            themes::init(app.handle());

            // Initialize crash reporter early, before anything that might crash
            crash_reporter::init(app.handle());

            // Every `log_error!` from here on reaches Flow B. One before this is in the log all the
            // same, and had nothing to open: the state provider and the opt-in both come later.
            logging::listen_for_errors(error_reporter::auto_dispatcher::on_error_logged);
            // Apart from the tools' and the assistant's connects, so a launch that forgot one still reports it.
            cmdr_tools::from_app::report_a_missing_connect_with(host_wiring::tools::report_error);
            cmdr_agent::from_app::report_a_missing_connect_with(host_wiring::agent::report_error);
            // What a report says about the panes, volumes, and running work. An error before this
            // still gets its report, without that part.
            error_reporter::set_state_provider(report_state::for_app(app.handle()));
            // Stash the AppHandle for the error-report auto-dispatcher (Flow B). The
            // `log_error!` macro doesn't thread an AppHandle through, so we leave one
            // here for it to find. Setting the opt-in flag happens further down, once
            // we've loaded settings.
            error_reporter::auto_dispatcher::set_app_handle(
                app.handle().clone(),
                // Only a landed upload counts, so the next launch doesn't offer the same panic.
                crash_reporter::note_in_session_report_delivered,
            );

            // Log the resolved app data directory (shows -dev suffix in debug builds)
            config::log_app_data_dir(app.handle());

            // Initialize benchmarking (enabled by RUSTY_COMMANDER_BENCHMARK=1)
            cmdr_fs::benchmark::init_benchmarking();

            // Backstop reaper for orphaned directory listings. The primary, fast
            // eviction is the FE-fired `list_directory_end` IPC; this only catches
            // listings whose close IPC was never delivered (a thrown FE handler, an
            // `$effect` teardown that threw), so their entry vector + OS watcher would
            // otherwise pin for the rest of the session. Mirrors the search index's
            // backstop timer and the viewer's window-`Destroyed` net.
            listing_host::listings().start_orphan_reaper();

            // Stash the AppHandle for the viewer's per-session watcher manager
            // threads so they can emit `viewer:file-changed:<sid>` events.
            file_viewer::init_app_handle(app.handle().clone());

            // Finish a "Delete all Cmdr data" that a crash cut short: its tombstones sit beside
            // the data dirs, which nothing reads. Background thread; a few directory reads.
            data_wipe::sweep_interrupted(app.handle());

            // Point preview-in-zip temp-extraction at a per-instance dir under the app
            // data dir (so side-by-side dev/prod/worktree instances never reap each
            // other's live temps), and reap any `.cmdr-viewer-*` orphan left by a crash.
            let data_dir = config::resolved_app_data_dir(app.handle()).ok();
            if let Some(data_dir) = &data_dir {
                file_viewer::init_materialize_dir(data_dir.join("viewer-extract"));
                // "Open with" on a file inside an archive gets its own dir and prefix
                // for the same reason, and its own startup-only reaper.
                file_viewer::init_open_with_extract_dir(data_dir.join("open-with-extract"));
                // The report dialogs' "see everything" files: per instance too, cleared at startup.
                error_reporter::preview_file::init_report_preview_dir(data_dir.join("report-preview"));
                // Promised drops (a browser image) land in a per-drop folder here until the copy
                // out of it ends; per instance, and swept at startup (`drop_in/folders.rs`).
                drop_in::init_drop_folder_root(data_dir.join("drops"));
                // An archive inside an archive unpacks here before it parses; per instance,
                // and any copy a crash left is reaped now (`cmdr_drives::archive_scratch`).
                cmdr_drives::archive_scratch::init_archive_scratch_dir(data_dir.join("nested-archives"));
            }

            // The write engine claims its leftover ledger: points it at the data dir
            // and settles what an earlier run left (a quit or a crash mid-copy),
            // each under the rules its kind gets. After the instance lock above (no
            // other process holds this data dir) and before any copy can start, so
            // nothing we're about to write is in the set we sweep. Unconditional: with
            // no data dir the ledger runs unpersisted and the engine reports it. Runs
            // before the volume registry below by design: a leftover on a share is
            // held and settled when that volume arrives, rather than chased from here.
            // See `operations_host::claim_ledger`.
            operations_host::claim_ledger(data_dir.as_deref());

            // Initialize the volume manager with the root volume
            cmdr_drives::startup::register_volumes(drives_host::drives());

            // Servers' files edited in the person's own apps: goes on with the last run's. After the
            // registry, whose arrivals it follows, and the engine it uploads through.
            host_wiring::remote_edits::start(app.handle(), data_dir.as_deref());

            // The `network` volume: the Servers list and each server's share list. It lists
            // nothing until a pane opens a share list, so registering it dials nothing.
            let servers_relist = cmdr_network::servers_relist::ServersRelist::new(network_host::network().live.registry, network_host::network().host.clone());
            let account_changed = servers_relist.clone();
            cmdr_network::share_list_volume::register(network_host::network(), std::sync::Arc::new(move || account_changed.request()));
            // The Servers list re-lists whenever an input of its rows changes; nothing until a pane shows it.
            events::network_mapping::relist_servers_on_changes(app.handle(), move || servers_relist.request());

            // Network discovery (mDNS) startup is deferred. See the post-`load_settings`
            // block below. Starting mDNS here would trigger macOS's "Cmdr wants to find devices
            // on local networks" prompt at app launch even on first install before the user has
            // shown any interest in networking. We only start at launch for returning users (who
            // already answered the OS prompt at least once, tracked via `network.firstTriggerDone`).
            //
            // For E2E builds, virtual SMB hosts also live alongside discovery. They're only
            // injected once discovery is up.

            // Initialize volume broadcast (must be before watchers so they can emit)
            volume_broadcast::init(app.handle());

            // Teach the MTP session layer how an attached storage becomes a
            // volume. Backends never register themselves, so without this an
            // MTP device would connect and show no volumes at all. Must be
            // before the virtual device and the hotplug watcher below, which
            // are the two things that can connect one.
            mtp::install_connection_manager(app.handle());
            // File MTP as a device provider, so the volume list, eject, and path
            // resolution see its storages. `device_volumes` is the seam.
            mtp::volume_wiring::install_device_provider();
            adb::volume_wiring::install_device_provider();

            // The status-corner indicator subscribes to this rather than polling `main.db`.
            suggested_ops::connect(app.handle(), cmdr_agent::activity::on_suggestions_moved);
            // Every Ask Cmdr turn — a rail send or a wake — streams over this one event, keyed
            // by conversation. Before the agent starts, since a wake can fire from launch replay.
            cmdr_agent::chat::stream::init_turn_event_emitter(app.handle());
            // Same, for the status corner's wake indicator and the one thing a wake says out
            // loud: it staged something to review (crates/cmdr-agent/src/wake/{indicator,staged}.rs).
            cmdr_agent::wake::init_wake_status_emitter(app.handle());
            cmdr_agent::wake::init_wake_staged_emitter(app.handle());

            // Restricted-paths tracker (TCC-gated paths the user has been
            // denied access to). Installs an NSApplicationDidBecomeActive
            // observer that re-probes the set when the user returns from
            // System Settings. See `crate::restricted_paths`.
            restricted_paths::init(app.handle());

            // This OS's own installers: the volume watcher, the system-look observers, and the
            // native hooks (`platform_startup/`). After the volume broadcast above (the watcher
            // emits), before the MTP watcher, the first volume list, and the menu bar below.
            platform_startup::install(app.handle());

            // Register the virtual MTP device (before the watcher so it's in the initial
            // snapshot) when requested. Two activation paths, unified in
            // `activate_from_env_if_requested`: an E2E run (CMDR_E2E_MODE=1) or a dev opt-in
            // (CMDR_VIRTUAL_MTP=1, or =<dir> for a custom backing dir). Non-MTP E2E shards opt
            // out via CMDR_E2E_SKIP_VIRTUAL_MTP_SETUP to avoid racing the shared backing dir.
            // See `mtp/virtual_device.rs::decide_startup_root` and `docs/tooling/virtual-mtp.md`.
            #[cfg(feature = "virtual-mtp")]
            mtp::virtual_device::activate_from_env_if_requested(test_mode::is_e2e_mode());

            // Load persisted settings early so MTP enabled flag is set before the watcher starts
            let saved_settings = settings::load_settings(app.handle());
            // The names the person browses as archives (Settings › Opening files), before
            // anything lists a folder: `is_archive` and every boundary split read them.
            // The frontend pushes every later change (`set_archive_extensions`).
            // Whether it changed doesn't matter here: nothing is listed yet to re-list.
            let _ = cmdr_fs::archive_format::set_archive_extensions(&saved_settings.archive_extensions);

            // Set the FDA gate before the first `emit_volumes_changed_now()` below.
            // The gate suppresses path-based icon fetches in `volumes::list_locations`
            // while the user hasn't decided about FDA. Without it, NSWorkspace icon
            // resolution stacks several TCC prompts (MediaLibrary, AppData, Desktop,
            // Documents, Downloads, ...) on top of our in-app onboarding modal.
            // See `crate::fda_gate` and `crates/cmdr-volumes/src/discovery/DETAILS.md` § "Key decisions".
            // No answer yet reads as not granted, so the gate stays shut and nothing trips a prompt. A launch
            // that reaches the explorer opens it from the frontend (`fda_gate.rs`).
            let os_fda_granted_for_gate = fda_check.answer_now().unwrap_or_else(|| {
                log::warn!(target: "fda_probe", "macOS hasn't answered about Full Disk Access yet; going on without it");
                false
            });
            fda_gate::set_fda_pending(fda_gate::is_fda_pending(
                saved_settings.full_disk_access_choice,
                os_fda_granted_for_gate,
            ));

            // Start the Downloads watcher if the FDA gate is open. It arms on
            // its own thread, so launch never waits on it (#1538). The
            // window-focus listener (registered below in `on_window_event`)
            // re-runs this on every transition, so a failed start here
            // recovers as soon as the user focuses the main window.
            downloads::refresh_runtime(app.handle());
            // The same gate, and the same retry on focus: cloud drives set up while Cmdr runs.
            volume_broadcast::keep_watching_cloud_drives();

            // Register the global go-to-latest-download shortcut (default
            // ⌃⌥⌘J). FDA-gated: `apply_global_go_to_latest_shortcut` no-ops when
            // the gate is closed, and the focus-event listener below
            // re-runs the check on every transition.
            downloads::refresh_global_go_to_latest_shortcut(app.handle());

            // Apply the Flow B opt-in flag *before* any user-visible error path can fire.
            // Default off (opt-in by design: Flow B sends data without per-event consent).
            error_reporter::auto_dispatcher::set_enabled(saved_settings.error_reports_enabled.unwrap_or(false));

            // Apply MTP enabled setting (default: true) before starting the watcher
            mtp::set_mtp_enabled_flag(saved_settings.mtp_enabled.unwrap_or(true));

            // Standard F-keys while Cmdr is active: first undoes a flip a crashed session left,
            // then follows activation. On the main thread (it installs AppKit observers).
            fkey_mode::start(app.handle(), saved_settings.standard_function_keys);

            // Start MTP device hotplug watcher (Android device support).
            // This also auto-connects any devices already plugged in at startup,
            // which probes the USB bus and trips the MacDroid File Provider TCC
            // prompt on macOS systems where MacDroid is installed. Skip while the
            // FDA gate is pending; `start_indexing_after_fda_decision` (deny path)
            // and a fresh launch with the FDA decision already made (allow path)
            // both call `start_mtp_watcher` after the gate has cleared.
            if !fda_gate::is_fda_pending_runtime() {
                mtp::start_mtp_watcher();
            }

            // Follow the ADB server's device list (`host:track-devices`). Talks
            // only to the local server socket, never to USB, so no TCC prompt and
            // no FDA gate; with no `adb` installed the tracker stops itself
            // rather than retrying for the session (`recheck_adb_install` revives it).
            // The configured binary path is seeded FIRST, or the first
            // subscription runs against whatever the environment offered.
            {
                adb::set_adb_binary_path(saved_settings.adb_binary_path.clone());
                adb::set_adb_enabled_flag(saved_settings.adb_enabled.unwrap_or(true));
                if saved_settings.adb_enabled.unwrap_or(true) {
                    adb::start_adb_tracker();
                }
            }

            // Emit initial volume list (after watchers start so MTP devices can connect)
            volume_broadcast::emit_volumes_changed_now();

            // Load known network shares from disk
            if let Some(data_dir) = &data_dir {
                cmdr_network::known_shares::load_known_shares(data_dir);
            }

            // And the two SFTP stores: the approved host keys and the saved
            // servers. Before any volume is built, so the first dial of a session
            // recognizes a server the user already trusted instead of asking again.
            if let Some(data_dir) = &data_dir {
                cmdr_network::load_smb_link_consents(data_dir);
            }
            // "Always require SMB encryption", for the same reason: the first session a
            // launch builds (a saved share's upgrade) must already honor it.
            cmdr_network::smb_encryption::init(saved_settings.require_smb_encryption, cmdr_network::smb_encryption::PolicyRequires(managed_policy::current().smb_encryption_required()), &network_host::network().host, &network_host::network().live);
            if let Some(data_dir) = &data_dir {
                cmdr_network::load_sftp_stores(data_dir);
                // And the WebDAV server list, for the same picker.
                cmdr_network::load_webdav_stores(data_dir);
                cmdr_network::load_s3_stores(data_dir);
                cmdr_network::load_nfs_stores(data_dir);
            }

            // The tools' location resolver remembers every root a volume held, seeded
            // with each saved share's last mount path, so a path a model got before a
            // remount still resolves after it. After the share store above (its seed).
            location::facts::start_root_history();
            // Saved shares recorded before Cmdr kept server GUIDs get one from a
            // credential-free probe, in the background once startup settles.
            cmdr_network::smb_server_guid::schedule_startup_probe(&volume_host::host().runtime(), network_host::network().run);

            // Load persisted recent search history into the in-memory cache.
            search::history::RECENT_SEARCHES.load(app.handle());

            // Same for recent selections (Selection dialog history).
            selection::history::RECENT_SELECTIONS.load(app.handle());
            multi_rename::preset_store::PRESETS.load(app.handle());
            multi_rename::app_files::LAST_SPEC.load(app.handle());
            multi_rename::app_files::FIELD_HISTORY.load_seeded(app.handle(), multi_rename::history::history_seed);
            // Synchronize folders' saved presets (`sync-presets.json`).
            sync::preset_store::PRESETS.load(app.handle());
            sync::last_settings::LAST_SETTINGS.load(app.handle());
            // Cmdr's own open rules (`open-with-rules.json`): pointed at their file, read on
            // first use.
            file_system::tool_wiring::open_rules::attach(app.handle());
            // "Open with"'s remembered "Send to" apps (`send-to-apps.json`): the same, read on
            // first use.
            file_system::tool_wiring::send_to::attach(app.handle());

            // Same for recent paths (Go to path dialog history).
            go_to_path::history::RECENT_PATHS.load(app.handle());
            // Windows' taskbar jump list lists them (and the tasks), so draw it now.
            shell_open::refresh_jump_list();

            // Load manually-added servers and inject into discovery state
            cmdr_network::manual_servers::load_manual_servers(data_dir.as_deref(), &*network_host::network().events);

            // Drag image detection swizzle is installed in RunEvent::Ready (not here)
            // because wry 0.54+ registers the WryWebView ObjC class lazily. It doesn't
            // exist in the runtime until the first webview is created, which happens after
            // setup() returns.

            // Follow a live macOS language or region change, so `'system'` means the
            // language the user reads NOW and the conventions they format in NOW,
            // not the ones they had at launch. No-op off macOS (no equivalent signal
            // exists; see the module doc).
            // The native menus can't follow a language by themselves, so they're rebuilt.
            intl::observe_os_locale_changes(app.handle().clone(), menu::rebuild_menu_bar);

            // Initialize font metrics. Loads the default 12px set plus any other
            // sizes the user has previously picked via the text-size slider.
            font_metrics::init_font_metrics(app.handle(), "system-400-12");
            font_metrics::load_all_metrics_from_disk(app.handle());

            // Sync the runtime `network.enabled` flag from settings so BE-side upgrade paths
            // can gate themselves correctly (default `true`).
            cmdr_network::set_network_enabled_flag(saved_settings.network_enabled.unwrap_or(true));

            // Discovery browses only while something needs it (`crates/cmdr-network/src/discovery_gate.rs`).
            // At launch, returning users who've already answered the OS Local Network prompt
            // get a short warm-up browse, so the Servers view opens on known servers. Fresh
            // installs stay quiet: the first network action is what asks. E2E builds always
            // warm up so virtual hosts are populated before tests run.
            cmdr_network::mdns_discovery::install(std::sync::Arc::clone(&network_host::network().events), volume_host::host().runtime());

            let should_warm_network_at_launch = saved_settings.network_enabled.unwrap_or(true)
                && (saved_settings.network_first_trigger_done.unwrap_or(false) || cfg!(feature = "smb-e2e"));

            if should_warm_network_at_launch {
                cmdr_network::discovery_gate::hold_for(cmdr_network::discovery_gate::LAUNCH_WARM_UP, &volume_host::host().runtime());

                #[cfg(feature = "smb-e2e")]
                cmdr_network::virtual_smb_hosts::setup_virtual_smb_hosts(&*network_host::network().events);
            }

            // Apply direct SMB connection setting (default: true)
            cmdr_network::smb_switches::set_direct_smb_enabled(saved_settings.direct_smb_connection.unwrap_or(true));
            // Apply the in-app-only SMB setting (default: false): Cmdr's own
            // connects make no system mount while it is on.
            cmdr_network::smb_switches::set_smb_in_app_only(saved_settings.smb_in_app_only.unwrap_or(false));
            drives_host::git().set_virtual_portal_enabled(saved_settings.show_virtual_git_portal.unwrap_or(true));
            // The one portal every `.git` browse, IPC command, and watcher
            // subscription shares, reporting repo changes into this window.
            drives_host::git().install_portal(std::sync::Arc::new(events::drive_mapping::TauriGitStateSink::new(app.handle().clone())));
            // Index size updates reach only the listings they touch (`listing_index_sizes`);
            // its open-listing observer is installed with the listing host.
            listing_index_sizes::start(app.handle().clone());
            listing_host::listings().set_scratch_visibility(cmdr_listing::host::ScratchVisibility {
                show_safe_save_files: saved_settings.show_safe_save_files.unwrap_or(true),
                show_staging_temps: saved_settings.show_staging_temp_files.unwrap_or(false),
            });
            cmdr_drives::backend_settings::set_smb_concurrency(saved_settings.smb_concurrency.unwrap_or(10) as usize);
            // Unset keeps the default, which lives beside the clamp.
            if let Some(deletes) = saved_settings.delete_concurrency {
                cmdr_drives::backend_settings::set_delete_concurrency(usize::from(deletes));
            }
            // The SMB share listing's budget; the settings applier pushes later changes.
            if let Some(ms) = saved_settings.network_timeout_ms {
                cmdr_network::smb_client::set_list_shares_timeout_ms(ms);
            }
            if let Some(ms) = saved_settings.share_cache_duration_ms {
                cmdr_network::smb_client::set_share_cache_ttl_ms(ms);
            }

            // Initialize disk space poller (live status bar updates + low-disk-space warning)
            space_poller::init(app.handle());
            space_poller::apply_saved_settings(&saved_settings);
            space_poller::start();
            quick_look::platform::apply_saved_limit(saved_settings.quick_look_size_limit_mb);

            // Start the anonymous beta-analytics heartbeat (launch beat + hourly). Consent-gated
            // and suppressed in dev/CI; see `analytics/CLAUDE.md`.
            analytics::init(app.handle());
            analytics::start();
            // One `app_launched` event per startup, through the same consent gate.
            analytics::events::capture("app_launched", serde_json::json!({}));
            // The session-length ladder, anchored HERE rather than at quit: a crash or a
            // force-quit leaves no moment to report in. See `analytics/session.rs`.
            analytics::session::start();

            // Upgrade existing SMB mounts to direct smb2 connections (background, non-blocking).
            // No `firstTriggerDone` gate here: the function is a no-op when there are no SMB
            // mounts (no network activity, no prompt). When there ARE mounts and direct-SMB is
            // enabled, the pass holds the mDNS browse itself so the Keychain lookup can resolve
            // hostnames — same shape as the manual "Connect directly" and mount-time paths.
            // The macOS Local Network prompt fires once per app and only when an SMB mount is
            // present at launch.
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            cmdr_network::smb_launch_upgrade::upgrade_existing_smb_mounts(network_host::network(), cmdr_drives::let_go_if_unmounted);

            // Every server a share is mounted from joins the Servers list and stays there:
            // the mount table and the stores only, no network. An E2E run leaves the
            // developer's own mounts alone (`may_adopt_preexisting_network_mounts`).
            if test_mode::may_adopt_preexisting_network_mounts() {
                tauri::async_runtime::spawn_blocking(|| cmdr_network::manual_servers::remember_mounted_servers(network_host::network().data_dir.as_deref(), &*network_host::network().live.news));
            }
            // Linux learns of GVFS's shares after this point, so both look again then.
            cmdr_drives::once_late_shares_are_known(|| {
                cmdr_network::smb_launch_upgrade::upgrade_existing_smb_mounts(network_host::network(), cmdr_drives::let_go_if_unmounted);
                if test_mode::may_adopt_preexisting_network_mounts() {
                    std::thread::spawn(|| cmdr_network::manual_servers::remember_mounted_servers(network_host::network().data_dir.as_deref(), &*network_host::network().live.news));
                }
            });

            menu::install::at_startup(app, &saved_settings, platform_startup::refresh_command_label)?;

            // Before the first status check: an older version may have left the license key in
            // license.json in plain text; this moves it into the secret store.
            licensing::move_license_key_into_secret_store(app.handle());
            licensing::start_update_record(app.handle());

            // Set the window title from the licence status. The same call runs again on every
            // status change, so activating a licence mid-session clears "Personal use only"
            // from the Dock's window list without a relaunch.
            licensing::refresh_window_title(app.handle());

            // The organization's own license key, if it manages one, in the background: after the
            // policy above, and never holding up the start.
            licensing::start_managed_activation(app.handle());

            // Is this the first launch after an update? Answered before any share is dialed (the
            // launch sweep waits on mDNS), since the share notices read it. On macOS that launch
            // also re-announces the bundle, so Local Network keeps up with the new binary (#1019).
            let launch = after_update::init(app.handle());
            #[cfg(target_os = "macos")]
            if launch == after_update::LaunchKind::FirstAfterUpdate {
                updater::platform::local_network_refresh::spawn_after_update();
            }
            #[cfg(not(target_os = "macos"))]
            let _ = launch;

            // Native Quick Look controller. Empty on init; populated lazily
            // when the user presses Shift+Space. macOS-only state machine;
            // on other platforms the type is `Mutex<()>` so this compiles
            // everywhere.
            app.manage(quick_look::init_state());

            // Child-window rect memory: in-session for Settings, Debug, and the like; across
            // launches for the viewers' shared frame. See `child_window_state.rs` for the why.
            child_window_state::init(app.handle());

            // The updater's offer, download, and staged update, shared by its commands and the
            // Restart hand-off (`updater/`).
            app.manage(updater::UpdateState::for_app(app.handle()));
            app.manage(settings_file::SettingsImport::default());
            updater::handoff::sweep_at_launch();

            // The UI state mirror that tools and `cmdr://` resources read.
            app.manage(cmdr_ui_state::PaneStateStore::new());
            app.manage(go_to_path::complete::Completions::default());
            app.manage(cmdr_ui_state::SoftDialogTracker::new());
            app.manage(cmdr_tools::ask::ToolAskRegistry::default());
            app.manage(cmdr_ui_state::ArchivePasswordPromptStore::new());
            app.manage(file_viewer::ViewerStepping::default());

            // Start MCP server for AI agent integration
            // Use settings from user preferences, with env vars as override for dev
            // `agents.enabled` starts the agent socket in every build; `developer.mcpEnabled` is
            // the HTTP door's own switch (debug and E2E builds). Background mode reads the same
            // switch fresh for its windowless launch below.
            let mcp_config = mcp::McpConfig::from_settings_and_env(
                saved_settings.developer_mcp_enabled,
                saved_settings.developer_mcp_port,
            );
            let agents = settings::agent_access::agents_enabled(saved_settings.agents_enabled, saved_settings.agents_carry_over);
            mcp::start_mcp_server_background(app.handle().clone(), agents, mcp_config);

            // Initialize AI manager (starts llama-server if model is installed)
            ai::manager::init(app.handle());

            // Reuse the OS FDA result already captured for the gate above; this
            // call is on `/Library/Mail` which is cheap, but a fresh probe here
            // would race the user's decision in System Settings between the two
            // probes (allow path: granted at probe-1, still gating-pending at
            // probe-2 → indexer skips even though it shouldn't).
            let os_fda_granted = os_fda_granted_for_gate;

            // The FDA rule is the app's, so it's resolved here and handed to the
            // index as a plain answer.
            let fda_pending = fda_gate::is_fda_pending(saved_settings.full_disk_access_choice, os_fda_granted);
            // Use tauri's runtime spawn instead of tokio::spawn since setup() runs
            // synchronously before the Tokio runtime is fully available.
            let full_disk_access_choice = saved_settings.full_disk_access_choice;
            tauri::async_runtime::spawn(async move {
                match index_host::index().start_root_at_launch(fda_pending) {
                    Ok(true) => {}
                    Ok(false) => log::info!(
                        "Drive indexing auto-start skipped (indexing enabled: {:?}, FDA choice: {full_disk_access_choice:?}, OS-granted: {os_fda_granted})",
                        saved_settings.indexing_enabled,
                    ),
                    Err(e) => log::warn!("Failed to auto-start indexing: {e}"),
                }
            });

            // Start the importance scheduler: it subscribes to the volume-registration
            // bus, then sweeps the index registry for already-ready volumes, so a
            // volume's folder weights recompute when its index finishes scanning (or is
            // Fresh at launch). Independent of whether indexing auto-starts here — the
            // bus fires whenever any volume registers or any scan completes.
            //
            // ⚠️ The root index above starts on a SPAWNED task, so the sweep here
            // usually sees an empty registry and root reaches the scheduler on the
            // registration bus instead. Everything the scheduler owes a volume
            // therefore hangs off `wire_volume`, which both paths share, never off the
            // sweep alone. See `crates/cmdr-index/src/importance/scheduler/DETAILS.md`.
            let visits = host_wiring::visits::for_scoring();
            if let Some(scheduler) = cmdr_index::importance::scheduler::ImportanceScheduler::start(visits) {
                app.manage(scheduler);
            }

            // Start the media-ML enrichment scheduler: it runs on the policy applied
            // above (off by default), hooks its
            // cancellation into the shared indexing memory watchdog, and subscribes
            // to the same scan-completion bus so images enrich when a local volume's
            // index finishes scanning. Off by default, so no work runs until the
            // toggle is enabled. See `media_index/CLAUDE.md`.
            if let Some(scheduler) = cmdr_index::media_index::scheduler::MediaScheduler::start() {
                app.manage(scheduler);
            }
            // Settle the CLIP model on disk (a swap a crash left half done, leftovers), then
            // update an installed one older than the pinned one in the background; the old
            // one serves until the new one is swapped in.
            commands::media_index::spawn_recover_and_upgrade(app.handle().clone());

            // Keep the search ranker's importance weight map fresh: subscribe to the
            // root volume's recompute-completed notifications and (re)load the
            // path→weight snapshot the search engine blends into result ordering
            // (subscribe-don't-poll). A missing/empty `importance.db` degrades search
            // ranking to match-quality + recency — today's behavior. See
            // `search/DETAILS.md` § importance ranking.
            match config::resolved_app_data_dir(app.handle()) {
                Ok(data_dir) => {
                    // Point the LLM call logger at `{data dir}/llm-logs/` so the tap in
                    // `ai::client` can write there. Enablement is separate (the `logLlmCalls`
                    // setting, dev-default-on); this only records where.
                    ai::llm_log::init(&data_dir);
                    // Note today's local calendar day in `usage.json`, the ledger usage-gated
                    // hints read. Once per launch, and it only writes on the first launch of a
                    // day. The data dir is the isolated one for a dev or E2E instance, so those
                    // runs can't pollute the real ledger. See `usage/CLAUDE.md`.
                    usage::record_launch(&data_dir);
                    search::set_drive_index_dir(config::drive_index_dir(&data_dir));
                    search::start_importance_weight_subscriber(data_dir);
                }
                Err(e) => log::warn!("search importance weights and the launch-day ledger not wired: {e}"),
            }

            // Open the durable operation log on the handle installed above and spawn
            // its writer thread; from here on, the write pipeline's operations journal.
            operation_log_host::start(app.handle(), &operation_log);

            // Open the agent's durable store (`main.db`, peer to `operation-log.db`) and
            // register its handle. The chat runtime and the Ask Cmdr IPC commands are its
            // consumers; opening here runs the migration ladder at startup and keeps the
            // DB current.
            cmdr_agent::start(app.handle());

            // The backend's gates read `settings.json` fresh, and each window's disk save is
            // debounced, so a fresh-read key saves the moment it reaches the shared store, then
            // its owner re-reads. After `cmdr_agent::start`: the wake loop and its readiness exist.
            match config::resolved_app_data_dir(app.handle()) {
                Ok(data_dir) => settings::store_watch::watch(
                    app.handle(),
                    data_dir.join("settings.json"),
                    |app, moved| match moved {
                        settings::store_watch::FreshKeyMove::ActiveTheme => themes::follow_selection(app),
                        settings::store_watch::FreshKeyMove::Background => background::follow_settings(app),
                        settings::store_watch::FreshKeyMove::RemoteEdits => remote_edit::follow_settings(app),
                        _ => agent_follows::settings_move(moved),
                    },
                ),
                Err(e) => log::warn!("the settings store watcher isn't wired: {e}"),
            }

            // Restore the main window's saved position and size. Placement
            // only: the window is still hidden here. The frontend shows it once
            // it mounts, and `main_window_show` shows it anyway if that never
            // happens. Settings and Debug deliberately start fresh each launch;
            // viewers share one persisted frame. Both live in
            // `child_window_state`. See `window_state/`.
            window_state::init(app.handle());
            if let Some(window) = app.get_webview_window("main") {
                // Track BEFORE restoring, so the handlers are live when
                // restore's `Moved`/`Resized` come back. `apply_move` makes
                // those a no-op for the values restore applied (no
                // "restoring" flag: `window_state/DETAILS.md`).
                window_state::track(&window);
                window_state::restore(&window);
                main_window_show::arm_fallback(window);
            }

            // Background mode, last: its menu bar item, and a launch that asked for no window
            // (`cmdr mcp` waking Cmdr, a login launch) destroys the one just placed
            // (`background/launch.rs`). Its Quits get the one way out past the quit gate.
            background::init(app.handle(), app_lifecycle::quit_through_gate);

            Ok(())
        })
        .on_menu_event(menu::handle_menu_event)
        .invoke_handler(invoke_handler)
        .on_window_event(app_lifecycle::on_window_event)
        .build(context)
        .expect("error while building tauri application")
        .run(app_lifecycle::on_run_event);
}
