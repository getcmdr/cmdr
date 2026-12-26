# Agent LLM seam (`agent/llm/`)

The provider-agnostic `AgentLlm` boundary the whole chat runtime and UI test against.
`AgentLlm::respond` makes one cold, self-contained streaming call; `refresh_cache` keeps its cached prompt alive. Depth:
`DETAILS.md`.

## Module map

- `types.rs`: the typed message-part model (`AgentMessage`/`AgentPart`/`AgentToolCall`/`ReasoningState`/…), pure data +
  serde, no `genai`/`ai` dependency.
- `mod.rs`: the `AgentLlm` trait + `AgentDeltaStream`.
- `cache_refresh.rs`: which prompt caches can be kept alive, and how.
- `fake.rs`: the deterministic, zero-network `FakeAgentLlm` (scripted turns; records every `messages` slice).

## Must-knows

- **❌ No `genai` and no `crate::ai` here.** The impl over them is `apps/desktop/src-tauri/src/agent_llm/CLAUDE.md`, handed in at launch.
- **Never flatten a message to `content: String + reasoning: String`.** A turn is an ordered list of typed parts, and
  opaque reasoning state is **provider-tagged and rides on the part that owns it** (`ReasoningState` on the tool call,
  or a standalone `Reasoning` part). That lossy flat shape is exactly what breaks a multi-step tool loop on step 3
  (the genai reasoning-replay gaps). The
  `ReasoningState.blob` is opaque outside the adapter: persist and replay it untouched, never inspect or reshape it,
  and it NEVER crosses to the frontend.
- **A model that doesn't reason must say so: `CallSettings.model_reasons = Some(false)`.** An explicit effort 400s on
  it, and on the OpenAI Responses API so does asking for reasoning back, even under `ProviderDefault`.
  `DETAILS.md` § Reasoning effort.
- **`ToolId` comes from the tool table (`crate::tools`).** A raw provider tool name resolves through
  `ToolId::from_wire_name`, and a name outside the table becomes `Unrecognized(raw)`, which is a refusal, not an error.
  ❌ Known doesn't mean allowed: `../tool_gate.rs` decides that with `admit`, never a string match on the name.
- **`ToolId` and errors classify by variant/HTTP status, never by message string**. Provider
  errors are status-classified upstream in `crate::ai` and mapped variant-to-variant in the adapter.
- **❌ No `cache_refresh.rs` entry without the provider's own page** giving both the lifetime and an output-free
  refresh, with its source and date. No entry means no warming. `DETAILS.md` § Keeping a cache alive.

The seam, the effort levels per provider, and the cache table: `DETAILS.md`. Read it before any non-trivial work here:
editing, planning, reorganizing, or advising.
