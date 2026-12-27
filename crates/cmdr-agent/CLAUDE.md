# `cmdr-agent`

The in-app AI agent: **Ask Cmdr** (chat rail) plus the proactive wake loop.

## Module map

- `src/llm/`: the `AgentLlm` seam (trait, deterministic fake). `src/llm/CLAUDE.md`. The impl:
  `apps/desktop/src-tauri/src/agent_llm/CLAUDE.md`.
- `src/from_app.rs`: what the app hands in, connected at launch by `apps/desktop/src-tauri/src/host_wiring/agent/`.
- `src/store/`: the assistant's tables in `main.db`. `src/store/CLAUDE.md`. The file itself:
  `crates/cmdr-main-db/CLAUDE.md`.
- `src/suggestion_answers/`: what the user's answer to a suggestion does. `src/suggestion_answers/CLAUDE.md`. Proposing:
  `crates/cmdr-suggested-ops/CLAUDE.md`.
- `src/tool_gate.rs`: the dispatch into `crates/cmdr-tools/`, shaping what `admit` decides into tool results.
- `src/line/`: what the rail's tool line says about a call (subject, outcome, preview, repeat mark).
  `src/line/CLAUDE.md`.
- `src/compact/`: tool results as the prompt carries them; the stored JSON stays whole. Contract: `src/compact/mod.rs`.
- `src/wake/`: the proactive pipeline and the thread driving it. `src/wake/CLAUDE.md`.
- `src/activity/`: the activity view's merged history and its own table's write sites. `src/activity/CLAUDE.md`.
- `src/chat/`: `run_turn` + `ChatRuntime` plus pure context assembly. `src/chat/CLAUDE.md`.
- `src/prompts/`: the authored prompts as Markdown, read from disk in dev builds. `src/prompts/CLAUDE.md`.
- `src/home_eval/`: the cleanup eval (test builds). `DETAILS.md`.
- `src/types.rs`, `src/outcomes.rs`, `src/private_text.rs`, `src/fence.rs` (untrusted text), `src/pricing.rs` (exact
  ids: a new model is `priced = false` until it gets a row, never a silent $0 or an older price; prices drift, re-verify
  at release). ❌ `pricing::assumed_cost` is for the spend pause only, never stored or shown.

## Must-knows

- **What it needs of the running app goes through `src/from_app.rs`**, answered in the app's `host_wiring/agent/`.
  `DETAILS.md` § What the app hands in. A test that needs the app: § Where a cell lives.
- **The agent can start anything. A person finishes anything sensitive** (invariant 7). `cmdr_tools::policy::admit`
  decides, from `TurnParams::origin`, ❌ never the opener's shape: `crates/cmdr-tools/DETAILS.md` § The rule. The one
  exception: `LightWrite`.
- **`Access::Memory` writes only the memory folder**, held by `crates/cmdr-agent-memory/`'s jail plus a hand-authored
  allowlist: ❌ never tag a tool `Memory` without adding its name there. Memory reaches every thread (in a user turn,
  never the cached prefix), so it is an injection surface: `crates/cmdr-agent-memory/DETAILS.md`.
- **The egress line is structural, and the cloud AI disclosure names every item on it.** Names, paths, and metadata
  reach the provider on every turn; contents only through `search_photos` / `image_facts` (image-derived text) and
  `inspect_file` (text windows, `find` lines, PDF pages plus title and author, spreadsheet rows, archive entry names,
  EXIF incl. GPS; never bytes), plus `multi_rename`'s media fields and `read_resource`'s masked settings and redacted
  logs. A card's facts (download host, signer, owner, git, Cmdr's copy history, a picture's index tags and text) leave
  only through `about::model::for_model`. Widening the line is a copy change AND a `CLOUD_AI_CONSENT_VERSION` bump
  (invariant 8).
- **Ask Cmdr has a plain on/off (`askCmdr.enabled`); cloud consent is `ai/`'s.** `ask_cmdr_send_message` refuses with a
  typed `AskCmdrOff` before a thread exists, and the slot's resolution refuses `NoCloudConsent` on Cloud without "Allow
  cloud AI", or `Managed` when the organization's policy refuses it (`session::admit_send`). Consent itself:
  `apps/desktop/src-tauri/src/ai/DETAILS.md` § Cloud AI consent.
- **The interactive slot layers a model over shared `ai/` config.** `resolve_agent_llm` reads `askCmdr.interactiveModel`
  fresh; provider on/off, keys, and base URLs stay single-sourced in `ai/` (D49). Empty override ⇒ the `ai/` model.
- **IPC is wired.** `cmdr_agent::start` registers `ChatRuntime`; `apps/desktop/src-tauri/src/commands/agent/` is the
  thin surface. `run_turn` runs on a worker thread (it holds a non-`Send` connection across awaits) and streams over
  `chat::stream`, one conversation-keyed event a wake shares. Register a new command in the `ipc.rs` manifest. Frontend:
  `apps/desktop/src/lib/ask-cmdr/CLAUDE.md`.
- **Reading a past chat**: `docs/tooling/logging.md` § Ask Cmdr chats.

Layout rationale, the proposal tier, the **invariants register** (where a bare `(invariant 6)` citation resolves), the
principles, and the **decision log** (where `agent decision D49` resolves): `DETAILS.md`. Read it before any non-trivial
work here.
