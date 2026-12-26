# What `agent` needs from the app

The map for turning `apps/desktop/src-tauri/src/agent/` into a crate (#2051, step 4): every app module that production
code in `agent` names, how often, and the way out. Counted with the graph behind `module-pairs` (`buildAppModuleGraph`,
tests and comments left out). `tools` (69 references at the start) isn't in the count: it becomes a crate's name when it
moves (`tools-crate-ties.md`).

**102 references to 23 modules at the start (2026-12-26), 0 now.** `agent` names `tools` 68 times, and nothing else of
the app.

The ways out:

- **down**: a data type or a pure function; it lives in a crate, and `agent` names the crate.
- **handed in**: needs the running app; a function in `FromApp` (`agent/from_app.rs`), answered by `host_wiring/agent/`
  and connected once at launch.
- **thin layer**: the code in `agent` that names it moves up into the app, and `agent` never sees it.

## Every module, largest first

The counts are the ones at the start; each line says where its references went.

- `ai` (28): `chat/session.rs` (16), `chat/slot_status.rs` (4), `llm/genai_impl.rs` (3), `wake/snapshot.rs` (2),
  `chat/budget.rs`, `chat/effort.rs`, `chat/runtime/analytics.rs`. Thin layer: the genai adapter, which wraps `ai`'s
  backend; that type can't go down, since only `ai` may build one (consent and policy are asked there). Handed in: the
  slot's model, the configured provider, its readiness, and what it reports about a model. `agent`'s own type:
  `ModelReport`, filled by the wiring.
- `settings` (19): `mod.rs` (3), `chat/session.rs` (6), `chat/spend_pause.rs` (2), `chat/slot_status.rs`,
  `chat/cancel.rs`, `wake/` (6). Down, to `cmdr-main-db` beside the consent: `AskCmdrSwitch`. Handed in: each setting,
  read fresh. Thin layer: which move of a setting calls what (`agent_follows.rs`).
- `test_mode` (11): `chat/session.rs` (5), `chat/slot_status.rs` (2), `chat/e2e_fake.rs` (3), `wake/snapshot.rs`. Handed
  in: whether the fake plays. Into `agent` (`chat/e2e_steer.rs`): what a spec steers in that fake.
- `managed_policy` (7): `chat/session.rs` (3), `chat/runtime/events.rs` (2), `chat/stream.rs`, `llm/types.rs`. Down, to
  `cmdr-search` beside the translation it also refuses: `ManagedAiRefusal`.
- `analytics` (6): `chat/runtime/analytics.rs` (3), `wake/runner.rs` (3). Handed in: one function per event, so each
  name stays a literal in a `capture("…")`, and the count buckets.
- `network` (4), `saved_servers` (2): `suggestion_answers/server/`. Down, to `cmdr-saved-servers`: `SshHost`,
  `AddServerError`, `PlaceEdit`. Thin layer: the saver over the app's stores (`commands/agent/server_saver.rs`).
- `suggested_ops` (3): `suggestion_answers/mod.rs`, `server/mod.rs`, and the saver above. Handed in: the two counters.
- `security_log` (3): `activity/mod.rs` (2), `activity/page.rs`. Handed in: a line as an entry, and the word that one
  was written.
- `location` (2): `line/`. Down already: `cmdr_agent_tools::place::MissToken`.
- `agent_memory` (2): `chat/session.rs`, `chat/runtime/dispatch.rs`. Handed in: the memory store.
- `state_recovery` (2): `store/mod.rs`. Handed in: setting an unreadable `main.db` aside.
- `logging` (2): `wake/runner.rs`. Handed in: raising an error report.
- `timestamps` (2): `activity/page.rs`, `chat/session.rs`. `jiff` says both in one call.
- `operations_host`, `wire_path` (1 each): `suggestion_answers/bridge/`. Handed in: the write engine, and the paths a
  start takes.
- `file_system` (1): the same file. Down already: `cmdr_fs::volume::Volume`.
- `volume_registry` (1): `wake/importance.rs`. Handed in: a volume's root.
- `fda_gate` (1): `wake/snapshot.rs`. Handed in: whether the disk access question is open.
- `config` (1): `mod.rs`. Handed in: the data folder.
- `app_text`, `search` (1 each): `line/`. Down already: `cmdr_fs::app_path::app_text`, `cmdr_search::query`.
- `native_text` (1): `chat/runtime/cmdr_md.rs`. The environment variable is read as an `OsStr`.

## Beyond the module ties

What the graph doesn't count, and the move still has to answer:

- **`tauri`**: `agent` takes an `AppHandle` to emit its events and to reach managed state. `cmdr-` crates carry no
  `tauri` (`index-crate-isolation`), so the emits and the state lookups need a seam of their own, or the crate stays
  outside that rule.
- **Tests that name the app**: `chat/runtime/tests.rs`, `suggestion_answers/`, and `wake/` drive the app's own answers
  (`host_wiring::agent::for_tests`, `ai`, `settings`). They move up beside the wiring, or get answers of their own.
- **Log targets that are module paths** (`cmdr_lib::agent::…`): lines without a `target:` change theirs with the crate,
  so `RUST_LOG` recipes and the report dispatch's filters need a look.
- **Nothing holds the count at zero.** `module-pairs` fails only when a new reference closes a loop.
- **The prompts' path** (`desktop-prompt-lint`, `scripts/lane-markers/`) and the path keys in
  `app-path-native-crossing-allowlist.json` follow the directory.
