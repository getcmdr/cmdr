# What `tools` still needs from the app

The plan for turning `apps/desktop/src-tauri/src/tools/` into a crate (#2051, step 3): every app module that production
code in `tools` names, how often, and the way out. Counted with the graph behind `module-pairs` (`buildAppModuleGraph`,
tests and comments left out).

**410 references to 50 modules at the start of step 2, 69 to 22 now.**

The ways out:

- **down**: a data type or a pure function; it lives in a crate, and `tools` names the crate.
- **handed in**: needs the running app; a function or a value in `FromApp` (`tools/from_app.rs`), answered by
  `host_wiring/tools/` and connected once at launch.
- **thin layer**: the code in `tools` that names it moves up into the app, and `tools` never sees it.

## Left, largest first

- `network` (14 → 13): mostly `connect.rs`' `AppPorts` (known shares, a place's landing, the reconnect event), which
  moves up whole: a thin layer. Handed in: adding and removing a server, the direct-SMB upgrade with its answer, saved
  shares, the SSH config's names. Down, to `cmdr-saved-servers`: `SshHost`.
- `sync` (7): handed in: one comparison and a proposal. Down, to `cmdr-sync`: `OneShot`, `OneShotEnd`, `SyncError`,
  `NamedKeys`, `Proposal`, `rel_path`.
- `grants` (7): down, to `cmdr-agent-tools` beside `GrantedGround`: `scope.rs`, `lookup.rs`, `AgentCall`. Handed in: the
  agents' operations (`agent_ops`).
- `volume_lifecycle` (6): handed in: `eject_scoped`. Down: `EjectOutcome`, `EjectScope`, `EjectError` with its holders.
- `quit` (4): handed in: the request and the two answers. Down: `QuitOutcome`, `QuitAnswer`.
- `go_to_path` (4): down, to `cmdr-fs` beside `TypedPathHost`: `AppHost`, which only needs a volume for a path and the
  archive check handed in.
- `ai` (4) and `managed_policy` (3 → 1): handed in: the translation. Down, to `cmdr-search` beside `translate`:
  `TranslateResult`, `AiTranslateError`, `ManagedAiRefusal`.
- `saved_servers` (3) and `volume_registry` (15 → 1): go with `connect.rs`' `AppPorts`. Down: `SavedPlaceDial`,
  `SavedPlaceRefusal`, `ServerConnectOutcome`, `ConnectionNews`. Handed in: this Mac's NFS identity.
- `media_index_state` (3): handed in: a volume's photo index state. Down, to `cmdr-index`: its type.
- `logging` (3): `log_error!`, which a crate can't name. Find out first whether a crate's `log::error!` raises an error
  report the same way; if not, hand in `report_error`.
- `platform` (2): down: `PlatformCapabilities`, a plain struct. Handed in: this OS's.
- `multi_rename` (6 → 2): handed in: the app's engine and a loader over given files.
- `analytics` (2): handed in: a rename plan from a cut-off listing. Its event name stays a literal in a `capture("…")`.
- `window_events` (1): twelve typed events to windows, from `actions/dialogs.rs`. Handed in: one function per move
  (open, focus, close), or the events move down beside `cmdr-menu`'s.
- `events` (1): down, to `cmdr-index`: `StepsAheadMs`.
- `drive_indexing` (1): handed in: switch on, rescan, switch off, forget. Down: `EnableIndexingOutcome`.
- `suggested_ops` (4 → 1): handed in: what servers are saved.
- `test_mode` (1), `menu` (1), `crash_reporter` (1): handed in: whether the run is automated, toggling hidden files, and
  a call that contains a panic.

## Beyond the module ties

- **`tauri`**: the pane-driven handlers take an `AppHandle<R>` for managed state, events, and round trips to the
  frontend. Either the crate links `tauri` and stays off `index-crate-isolation`'s list, or `FromApp` grows an emit and
  a round trip and the three `cmdr-ui-state` stores. The first is smaller; the second is what a crate buys.
- **Tests**: `FromApp` connects itself to the app in a test binary (`host_wiring::tools::for_tests`). In a crate, a cell
  either connects its own set or stays in the app.
- **Log targets**: a line with no `target:` takes its module path, which changes with the crate. Give each one its
  present target first.

## Gone

`location` (60), `ui_state` (37), `file_system` (37), `app_text` (25), `file_viewer` (24), `search` (19), `config` (16),
`wire_path` (15), `index_host` (11), `security_log` (10), `operations_host` (9), `volume_listing` (8), `listing_host`
(6), `volumes` (5), `favorite_gate` (5), `downloads` (4), `volume_host`, `redact`, `main_window_visibility`, `intl`,
`favorites`, `background` (3 each), `agent_memory`, `space_poller` (2 each), `timestamps`, `system_memory`,
`permissions`, `fda_gate` (1 each).
