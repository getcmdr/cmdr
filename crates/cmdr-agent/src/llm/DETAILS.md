# Agent LLM seam details

Pull-tier docs for `crates/cmdr-agent/src/llm/`. Must-know invariants live in `CLAUDE.md`.

## The seam

`AgentLlm::respond(system, tools, messages, cancel)` makes ONE cold, self-contained streaming call. `messages` is the
fully-assembled prompt — context assembly (prefix stability, elision, the envelope) is the runtime's job, not the LLM's.
The call returns an `AgentDeltaStream` (`BoxStream<'static, Result<AgentDelta, AgentLlmError>>`); the terminal
`AgentDelta::End` carries the fully-assembled final `AgentMessage`, including any opaque provider state, for persistence
and replay.

The trait is written as a boxed-future return (`BoxFuture`) rather than `async fn` so it stays object-safe
(`Box<dyn AgentLlm>`) without pulling in `async-trait`.

Two implementations:

- `GenaiAgentLlm` is the app's (`apps/desktop/src-tauri/src/agent_llm/DETAILS.md`): it wraps the AI service the person
  set up, and `FromApp` hands it over as a `ReadyModel`. Nothing here names `genai` or `ai`.
- `FakeAgentLlm` (`fake.rs`) is scripted with `ScriptedTurn`s (one consumed per `respond`, or picked per call from the
  prompt with `by_prompt`, which `latest_user_turn` serves) and records every `messages` slice via `calls_seen()`, so a
  test asserts the exact assembled prompts. `CallRawTool(name, args)` emits a raw tool name to exercise the parse gate.
  `SayThenCall` narrates, then calls: its text and call starts interleave on the wire while its `End` message holds one
  text, then every call (genai's `StreamEnd` order). Each turn's `End` reports zero usage, or what `script_with_usage`
  gives it. Call ids are `fake-call-{index}` PER ROUND, so they collide across rounds on purpose: the tool-line tests
  rely on it (❌ don't make them unique).

## Keeping a cache alive

`AgentLlm::cache_refresh` says how long the slot's prompt cache lives and how to restart that clock without paying for
output; `refresh_cache` does it. The spend pause is the one user (`../chat/DETAILS.md`, "A pause keeps the prompt cache
warm"). The answer comes from `cache_refresh.rs`'s table, keyed on provider, exact model id, and the provider's own
host, and it's `None` for anything the provider doesn't DOCUMENT, because a refresh past the real lifetime pays for a
full write.

- **Claude on `api.anthropic.com`**: five minutes, restarted by every read, counted from the START of the request that
  wrote or read it. `max_tokens: 0` reads the prompt and answers nothing ("Pre-warming the cache" in Anthropic's
  prompt-caching guide, read 2026-12-22). It's refused with `stream: true`, `thinking.type: "enabled"`, structured
  outputs, or a forced `tool_choice`, so it goes out unstreamed (`AiBackend::exec_chat_request`), and Haiku 4.5 has no
  entry: genai turns its thinking on with `enabled`. The other models listed think adaptively, which is allowed.
- **The refresh must be the call's twin**: thinking and effort are rendered into the prompt, so `GenaiAgentLlm::prepare`
  builds both. `refreshing_the_cache_sends_the_same_request_asking_for_no_output` compares the two bodies.
- **GPT-5.6 and later on `api.openai.com`, Responses API**: a 30-minute minimum that a read restarts, and
  `prompt_cache_options.prewarm: true` reads without answering (OpenAI's prompt-caching guide, "Cache lifetime" and
  "Prewarm the cache", read 2026-12-22). genai has no option for it, so it rides `extra_body`. Proven past the lifetime
  on `gpt-6-luna` (`curl`, 2026-12-22): of two 3,917-token prefixes written together, the one prewarmed at 20 minutes
  read back whole at 32, and the untouched one had expired and was written again.
- **No entry**: OpenAI before GPT-5.6 ("typically" 5 to 10 minutes, or around 30), Gemini, OpenRouter (it may route the
  refresh to another host), custom endpoints (a gateway keeps what cache it likes), and local models.

Live, `smoke_anthropic_cache_refresh` on `claude-haiku-5-5` at low effort (2026-12-22): the call wrote 2,944 tokens, the
refresh read 2,944 and wrote and answered none, and the next call read 2,944. `smoke_openai_cache_refresh` on
`gpt-6-luna` the same way: 1,970 written, then 1,970 read, twice.

## Reasoning effort

`ReasoningEffort` (`types.rs`) is a per-call input to `AgentLlm::respond`, inside
`CallSettings { effort, max_output_tokens }` on `TurnParams.call`. The interactive send resolves both from the Effort
picker (`../chat/DETAILS.md` § Reasoning effort and the reply's room); wakes and tests pass `CallSettings::default()`
(`ProviderDefault` in the base 12,000-token slot). `build_options` sets `max_tokens` from the call, never a constant
here. `genai_effort` maps the effort onto genai's levels, which each adapter maps onto its provider's knob:

- `ProviderDefault`: nothing sent, so the provider decides (Claude 5.x adaptive, Gemini dynamic, DeepSeek `high`). The
  exception is OpenAI Responses, which gets `medium` (OpenAI's documented default), because `crate::ai`'s
  `adjust_for_model` fills an unset effort with `low` there.
- `Off` → genai `Zero`: Anthropic `thinking: {type: "disabled"}` on models thinking by default (Fable and Mythos can't
  stop and send nothing), OpenAI `reasoning_effort: "none"`, Gemini no level (its default; Pro models can't turn
  thinking off), DeepSeek `thinking: {type: "disabled"}`.
- `Low` / `Medium` / `High` / `Max`: Anthropic `output_config.effort` (`max` where the model has it, else `high`),
  OpenAI `reasoning.effort` / `reasoning_effort`, Gemini 3 `thinkingLevel` (`HIGH` tops out) and Gemini 2.5
  `thinkingBudget`, DeepSeek `reasoning_effort` (it maps `medium` to `high`).

Caveats for the picker:

- An explicit level sent to a model that doesn't reason (OpenAI `gpt-4.1`, most local models) is a 400 there, so the
  picker must know the model reasons (`chat::effort`, from the model-capabilities fetch in `ai/`).
- `ProviderDefault` is NOT enough on the OpenAI Responses API: it means `medium` there, and the reasoning capture adds
  `reasoning.summary` plus the encrypted include, and a model that doesn't reason 400s on each ("Unsupported parameter",
  verified on `gpt-4.1-mini` and `gpt-4o` via `/v1/responses`, `curl`, 2026-10-27). So
  `CallSettings.model_reasons = Some(false)` sends none of it, and its `capture_reasoning_content: false` keeps
  `adjust_for_model` from filling in `low`. No served OpenAI model hits this today (genai routes only `gpt-5*`,
  `*-codex`, and `*-pro` to Responses, and the chat-tuned `gpt-5*-chat-latest` ids 404, 2026-10-27); it guards the next
  one. Elsewhere `ProviderDefault` sends nothing and ran green live on Claude, `gpt-4o-mini`, Gemini, and Fireworks
  (2026-10-27).
- Reasoning spends the same `max_tokens` as the visible reply and the tool calls, so the picker raises the ceiling with
  the level (`chat::effort::reply_room`). A think that still outruns it ends the turn as `UnfinishedReply`. genai's
  legacy Anthropic `budget_tokens` (24,000 at `High`, pre-adaptive Claude only) exceeds the slot outright.
- Reasoning is billed as output, and genai's `completion_tokens` already counts it (Anthropic `output_tokens`, OpenAI
  `completion_tokens` / `output_tokens`, Gemini candidates plus thoughts), so `pricing.rs` meters it. `map_usage` covers
  the one gap: Gemini reporting thoughts with no candidates.

## `ToolId` and the gate

`ToolId` is a typed tool name with an `Unrecognized(String)` fallback, serialized transparently as its bare wire name
(the genai `fn_name`, the DB token, and the IPC string are one identical value). `mcp_tools!` generates it from the tool
table, one variant per entry; `types.rs` re-exports it (`crates/cmdr-tools/DETAILS.md` § The table). `from_wire_name` is
total: a name outside the table resolves to `Unrecognized` rather than failing, so the raw name stays representable for
the transparent UI and the typed "tool not available" result. Being known says nothing about being allowed:
`initiate_delete` parses as `ToolId::InitiateDelete`, and the gate refuses it by a typed view-membership check, never a
string match (`../tool_gate.rs::refuse_unavailable`). `ToolId::KNOWN` is every table entry and excludes `Unrecognized`
by design. A stored call reloads through the same parse, so an old thread's refused `initiate_delete` line now reads as
that tool, refused. `NothingToSuggest` is the odd one out — a pure SIGNAL whose handler changes nothing, so that a
wake's outcome is observable typed rather than read out of the model's wording.

## Tests

- `types.rs`: `ToolId` serializes as a bare wire name; the `from_wire_name` gate shape; an `AgentMessage` with a
  tool-call-with-reasoning survives a serde round-trip with the blob intact (DB persistence fidelity).
- `fake.rs`: scripted-turn sequencing + `calls_seen` recording; `CallRawTool` yields an `Unrecognized` `ToolId`; a
  `Fail` turn returns its typed error; `SayThenCall` interleaves on the wire and ends text first; `by_prompt` picks from
  the latest user text and the rounds since.
