# What `tools` still needs from the app

The plan for turning `apps/desktop/src-tauri/src/tools/` into a crate (#2051, step 3): every app module that production
code in `tools` names, how often, and the way out. Counted with the graph behind `module-pairs` (`buildAppModuleGraph`,
tests and comments left out).

410 references to 50 modules at the start, 410 to 50 now.

The ways out:

- **down**: a data type or a pure function; it lives in a crate, and `tools` names the crate.
- **handed in**: needs the running app; a function or a value in the one set the app connects at launch.
- **thin layer**: the code in `tools` that names it moves up into the app, and `tools` never sees it.

Each module, with its references at the start of step 2 → now:

- `location` (60 → 60): down: types are `cmdr-fs`' and `cmdr-agent-tools`' already, `store_path` joins them; handed in:
  `facts::now`
- `ui_state` (37 → 37): down: the stores, without their Tauri commands
- `file_system` (37 → 37): down: volume types (`cmdr-fs`), tag and attribute outcomes; handed in: tag writes, unlock,
  "Open with" names, `.git` and restic routing
- `app_text` (25 → 25): down: `cmdr-fs`
- `file_viewer` (24 → 24): down: all but `materialize` is `cmdr-viewer`'s already; handed in: `materialize`
- `search` (19 → 19): down: `cmdr-search`, and the machine's calendar (`zone`); handed in: the runs
- `config` (16 → 16): handed in: the data folder
- `wire_path` (15 → 15): down: `cmdr-fs`
- `volume_registry` (15 → 15): handed in: a volume by id, the routing question, connection news
- `network` (14 → 14): down: `saved_server_fields`; handed in: the rest
- `index_host` (11 → 11): handed in: the `Index`
- `security_log` (10 → 10): down: the event types; handed in: `record`
- `operations_host` (9 → 9): handed in: the `Operations`
- `volume_listing` (8 → 8): down: `LocationInfo`; handed in: the listing
- `sync` (7 → 7): handed in: compare and propose
- `grants` (7 → 7): down: `scope` types; handed in: the lookup and the agents' operations
- `volume_lifecycle` (6 → 6): handed in: eject
- `multi_rename` (6 → 6): down: `cmdr-multi-rename`; handed in: the app's host
- `listing_host` (6 → 6): handed in: the `Listings`
- `volumes` (5 → 5): with `volume_listing`
- `favorite_gate` (5 → 5): handed in
- `suggested_ops` (4 → 4): down: `server/`; handed in: the index and the source lookup
- `quit`, `go_to_path`, `downloads`, `ai` (4 each → 4 each): handed in
- `volume_host` (3 → 3): handed in: the `VolumeHost`
- `saved_servers` (3 → 3): down: the outcomes; handed in: the dial
- `redact` (3 → 3): handed in
- `media_index_state`, `managed_policy`, `main_window_visibility`, `background`, `favorites`, `intl` (3 each → 3 each):
  handed in
- `logging` (3 → 3): `log_error!` down; the log folder handed in
- `analytics`, `agent_memory`, `space_poller`, `platform` (2 each → 2 each): handed in
- `window_events`, `events` (1 each → 1 each): thin layer: they emit to windows
- `timestamps` (1 → 1): down
- `crash_reporter`, `drive_indexing`, `fda_gate`, `menu`, `permissions`, `system_memory`, `test_mode` (1 each → 1 each):
  handed in
