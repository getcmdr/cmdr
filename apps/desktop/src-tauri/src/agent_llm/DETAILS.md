# The assistant's model over genai: details

Read this before any non-trivial work here: editing, planning, reorganizing, or advising. `CLAUDE.md` holds the
must-knows. The seam it answers, the effort levels, and what keeps a cache alive: `../agent/llm/DETAILS.md`.

`GenaiAgentLlm` (`genai_impl.rs`) wraps a configured `crate::ai::AiBackend` (the interactive model slot, resolved per send in `../host_wiring/agent/mod.rs`). It reuses the backend's adapter routing (`remote_model_iden`, the load-bearing Ollama-fallback fix) and its stream-cancel model, via `pub(crate)` seam methods on `AiBackend`: `resolve_model`, `replays_chat_reasoning`, and `exec_chat_stream_request` (the prompt-only helpers can't express a multipart tool loop), plus `endpoint_url` and `exec_chat_request` for the cache refresh.

## `AgentPart` ⇄ genai `ContentPart` mapping

`genai_impl.rs` owns the only translation between the typed part model and genai's wire model. The reasoning `blob` is
opaque everywhere else; its whole vocabulary is owned here. Each blob holds ONE genai reasoning part, in the position it
came: `thought_signatures` (an array), `reasoning_content` (a string), or `custom` (a provider block genai keeps whole),
plus an `origin` stamp `{adapter, model}` (`ReasoningOrigin`). Blobs stored before the stamp existed have no `origin`.

Agent → genai (request / replay), per `agent_part_to_genai`:

- `Text(s)` and `Envelope(s)` → `ContentPart::Text(s)` (the envelope is a user turn's rendered context, replayed verbatim; `../agent/chat/DETAILS.md` § Anatomy of one call).
- `MemoryNotes(notes)` → `ContentPart::Text(notes.render())`, the fenced memory block (`../agent/chat/DETAILS.md` § The memory block).
- `AboutCard(card)` → `ContentPart::Text(card.render())`, the fenced card (`../agent/chat/DETAILS.md` § The handed-over card).
- `ToolCall{call_id, tool, arguments, reasoning}` → `ContentPart::ToolCall{call_id, fn_name = tool.as_wire_name(),
  fn_arguments = arguments, thought_signatures = blob.thought_signatures}` (the signatures only when the reasoning may
  replay, below), except that a nameless call
  (`ToolId::is_nameless`) maps to nothing, and `fn_arguments` that isn't a JSON object goes out as `{}`. See
  "Degenerate tool calls" below.
- `ToolResult{call_id, content}` → `ContentPart::ToolResponse{call_id, fn_name, content = JSON string}` (a bare string
  passes through unquoted so it round-trips; a structured value serializes to JSON text). `AgentToolResult` carries no
  tool name of its own, so `build_request` first indexes the whole assembled transcript by `call_id`
  (`tool_names_by_call_id`) and looks `fn_name` up from the originating `ToolCall`. Gemini's `functionResponse.name`
  keys on the function name rather than the call ID, so an unnamed result degrades tool calling there; every other
  adapter correlates by call ID and ignores the field. A result whose call already fell out of the assembled window
  resolves to `None` (unnamed beats wrongly named).
- `Reasoning(state)` → the genai part its blob holds (`ThoughtSignature`, `ReasoningContent`, or `Custom`), when
  `ReasoningOrigin::may_replay` allows it, else nothing. It allows a stamped blob only to the exact `{adapter, model}`
  that produced it, an unstamped one only within its `ProviderTag` family, and nothing at all to a chat-completions
  endpoint that doesn't take reasoning back (§ Reasoning round-trip).

genai → agent (parse), per `genai_content_to_agent_parts(content, origin)`, stamping every blob with `origin`:

- `Text` → `Text`; `ToolResponse` → `ToolResult`.
- `ThoughtSignature`, `ReasoningContent`, `Custom` → one `Reasoning` part each, in wire order. Nothing is deduped: genai
  leads a captured answer with its reasoning parts AND mirrors their signatures onto the first tool call, and each
  adapter picks its canonical copy on replay (Anthropic and OpenAI Responses read the leading parts and ignore the
  mirror; Gemini reads each call's own signature and skips a leading one that repeats it). Replaying exactly what came
  back is right for all three; any dedupe here would have to know which copy each adapter reads.
- `ToolCall` → `AgentToolCall`, with `tool = ToolId::from_wire_name(fn_name)` and its own `thought_signatures` kept as
  its reasoning. A call with a blank `fn_name` is dropped instead.
- `Binary` → dropped (no tool result carries bytes).
- After the parts, `build_agent_message_from_stream_end` adds the stream's `captured_reasoning_content` as a LEADING
  `Reasoning{reasoning_content}` part, for a chat-completions endpoint that takes it back, when the content holds no
  `ReasoningContent` already: genai's chat-completions streamer keeps reasoning text out of `captured_content`.

Stream events → `AgentDelta` (`map_stream_event`): `Chunk` → `Text` (empty chunks skipped); `ReasoningChunk` /
`ThoughtSignatureChunk` → `ReasoningTick` (content never surfaced); `ToolCallChunk` → `ToolCallStarted`, **once per
call id** (`map_stream`); `Start` / `Heartbeat` → `KeepAlive` (shown as nothing; it resets the runtime's stall check,
`../agent/chat/DETAILS.md` § Constants table); `End` → `End{stop, usage, message}` built from the captured content, stop reason,
and usage; a stream error → mapped `AgentLlmError`.

Gotcha: genai's OpenAI streamer (verified on genai 0.6.5, reading its OpenAI adapter's streamer source, 2026-10-22) emits a
`ToolCallChunk` for EVERY argument fragment, each carrying the merged call's id. Passed through raw, a call whose
arguments stream in several fragments started several times, the rail keyed two tool lines on one id, and Svelte's
`each_key_duplicate` took the whole window down (`ERR-FRMAR`, local Ministral 3B on llama-server). The rail's
`applyToolStarted` is idempotent per call id too, as a second guard.

## Prompt caching

A caching provider bills a repeated prompt prefix at a fraction of the price, so every request asks for caching and
`chat/` keeps the bytes stable (`../agent/chat/DETAILS.md` § Budget enforcement, § The memory block). Providers want the ask in
different shapes, and the wrong one isn't a no-op, so `genai_impl/cache.rs` picks ONE `CachePlan` per request:

- **`Breakpoints` (the default): the last message carries `CacheControl::Ephemeral`** (5-minute TTL). That's the
  rolling breakpoint: each call caches the whole prompt, and the next one (the same bytes plus one round) reads it back,
  which Anthropic finds through its block lookback. A 1-hour TTL costs twice the write, so the 5-minute default stays
  until a thread's pauses are measured. **On Anthropic the system string also goes out as a marked system-role
  message** (genai lifts it into the request's `system` field; its own `system` slot can't take a marker). Memory never
  sits there, so this caches the tools plus the system prompt across every thread. Two of Anthropic's four
  breakpoints. Everyone else on this plan ignores the marks: OpenAI before GPT-5.6 caches automatically (genai drops a
  message mark there), Gemini caches implicitly, DeepSeek automatically.
- **`Automatic`: OpenAI's own GPT-5.6 and later get no marks**, and the intent rides the request level
  (`with_cache_control`), which makes genai send nothing, so OpenAI's automatic caching covers the growing prefix,
  tool results included. ❌ Don't mark messages there: any mark switches genai 0.7.1 to explicit mode
  (`prompt_cache_options: {mode: "explicit"}`, which turns OpenAI's own breakpoints off), and a breakpoint can sit only
  on a text block, so once the last message is a tool result the call caches nothing. Live on `gpt-6.1-terra`
  (2026-10-29), call 2 of a tool loop read 0 tokens and wrote 0. Which models: `gpt-N.M…` from 5.6 on without a maker
  prefix, mirroring genai's private `OpenAIModel::requires_explicit_cache`.
- **`TopLevel`: OpenRouter routing to Claude gets one top-level `cache_control: {type: "ephemeral"}`** (genai's
  `extra_body`). That route goes through genai's OpenAI adapter, which drops message marks, and Claude caches nothing
  unmarked, so every round re-billed the whole chat (#801). The top-level field is OpenRouter's automatic mode for
  Claude: the breakpoint lands on the last cacheable block and moves forward as the thread grows (OpenRouter's
  prompt-caching guide, "Anthropic Claude", checked 2026-10-29). Who gets it is `ai::client::routing::
  wants_top_level_cache_marker` (host `openrouter.ai`, model `anthropic/…` or `~anthropic/…`), carried as
  `AiBackend::wants_top_level_cache_marker`. Other OpenRouter models cache on their own (OpenAI, DeepSeek, Grok, Gemini
  2.5 implicit) or take per-block marks only, and an unknown top-level field risks a 400 elsewhere, so it stays off.

What the cache did comes back in `AgentUsage`: `map_usage` reads genai's `prompt_tokens_details` (`cached_tokens` →
`cache_read_tokens`, `cache_creation_tokens` → `cache_write_tokens`; every adapter normalizes to those, OpenRouter's
`cache_write_tokens` included), both shares of `prompt_tokens`, which stays the whole input. `agent::pricing` prices each
share at its own rate and the meter stores both (`../agent/chat/DETAILS.md` § Crash / persistence model, case (d)).

Live check: `live_smoke_test.rs`'s `smoke_*_cache_reads` run the tool loop with a cacheable prefix and assert every call
after the first reads from the cache and prices under its uncached cost (`RUST_LOG=info` and `--no-capture` print each
call's split). Verified 2026-10-29 with the real keys:

- **`claude-sonnet-5-5`** (`Breakpoints`): call 1 wrote 3,345 tokens; calls 2 and 3 read 3,345 and 3,493 back and wrote
  only the new round (148, 162). Metered $0.0015 and $0.0014 against $0.0078 and $0.0080 uncached.
- **`gpt-6.1-terra`** (`Automatic`): calls 2 and 3 read 2,032 and 2,116 and wrote 84 and 105 (call 1 read too: the
  same prefix from a run minutes earlier, inside the 30-minute TTL). Metered $0.0004 and $0.0003 against $0.0023 and
  $0.0022.
- **OpenRouter to Claude** (`TopLevel`, verified 2026-11-05, `smoke_openrouter_claude_cache_reads`): every call read
  the prefix back, 3,345, 3,493, and 3,493 tokens (call 1 too: the same prefix from a run minutes earlier), and call 3
  wrote only the new round (162). Metered $0.0009, $0.0012, and $0.0015 against $0.0072, $0.0078, and $0.0081
  uncached.

Tests: `genai_impl/cache.rs` (which plan each model gets), `genai_impl/tests.rs`
(`the_automatic_plan_marks_no_message`), `replay_fixtures.rs`
(`anthropic_marks_the_system_string_and_the_last_message_for_caching`, `openrouter_claude_asks_for_caching_at_the_top_level`,
`other_chat_completions_endpoints_get_no_top_level_marker`), `ai/client_unit_test.rs`
(`only_openrouter_claude_asks_for_caching_at_the_top_level`).

## Degenerate tool calls

A provider can end a stream with a tool-call stop reason and still hand back a call carrying an id and nothing else.
Observed from Qwen (`qwen3.7-plus` via DashScope's OpenAI-compatible endpoint, 2026-09-03, captured in the app's
`llm-logs/`): `call_id` set, `fn_name` empty, `fn_arguments` the empty string, `finish_reason: tool_calls`. Replaying
that identical request nine times produced a well-formed stream every time, so it's an intermittent provider emission
rather than a genai assembly bug; genai 0.6.5's `capture_tool_call` merges the normal DashScope chunk shape correctly.

Left alone it wedges a thread permanently. `ToolId::from_wire_name("")` gives `Unrecognized("")`, which dispatch
refuses (correctly), and the next turn replays the assistant part verbatim as `"arguments": ""`. DashScope answers that
with a 400 (`InternalError.Algo.InvalidParameter: The "function.arguments" parameter of the code model must be in JSON
format`), and since the broken part is persisted, every later message in that thread re-sends it and 400s again.

Three guards, and all three earn their place:

- **Inbound** (`genai_content_to_agent_parts`): a blank `fn_name` never becomes an `AgentPart`, so it never reaches the
  store. This is the one that prevents the problem.
- **Outbound** (`agent_part_to_genai` + `build_request`): a nameless call already in a persisted transcript is dropped
  from the replay, along with the tool result answering it (`answers_a_nameless_call`), because an orphan tool response
  is rejected in its own right; a message left with no parts is then filtered out of the request. This is the one that
  unwedges threads persisted before the inbound guard existed.
- **Arguments** (`object_arguments`): `fn_arguments` always goes out as a JSON object. It covers the near-miss where the
  name survives but the argument chunks don't; an empty object reaches the tool's own validation, which the model can
  recover from, instead of 400ing the whole request.

Downstream, `runtime/turn.rs` treats an assistant message with no parts as `UnfinishedReply` rather than an answer, so
what's left after the inbound drop fails honestly and persists nothing instead of showing a blank bubble.

## Reasoning round-trip

Reasoning is on for every provider. A multi-step tool loop only stays coherent (and, on some providers, only stays
legal) when each call carries the reasoning the model produced earlier in the turn back in the exact shape the
provider issued it. `build_options` sets `capture_reasoning_content`, which genai also reads as the opt-in for
Anthropic's thinking signatures and the OpenAI Responses `reasoning.encrypted_content` include, so it's load-bearing,
not cosmetic. What each provider needs (verified on genai 0.7.1, reading its adapter sources plus the live and fixture
runs below, 2026-10-27):

- **Anthropic** (native Messages API): every `thinking` block (its `thinking` text plus `signature`) and every
  `redacted_thinking` block (its `data`) of the assistant turn, in order, ahead of the text and `tool_use`. Claude 5.x
  thinks adaptively by default with the text omitted, so a block comes back as an empty `thinking` plus a signature,
  and goes back the same way. genai captures both kinds from the stream (`ThoughtSignature` + `ReasoningContent`
  pairs, `redacted_thinking` as a `Custom` part) and rebuilds them on replay. Anthropic
  accepts a turn with its thinking dropped, so a model switch losing it is safe. Upstream 0.7 does all this unpatched,
  so the Anthropic thinking-capture patch once planned for genai isn't needed (verified on genai 0.7.1,
  `anthropic_replays_signed_omitted_and_redacted_thinking_in_order` plus a live `claude-sonnet-5-5` tool loop at High,
  2026-10-29).
- **OpenAI Responses** (`gpt-5*`, `*-codex`, `*-pro`): each `reasoning` item's `encrypted_content`, sent back as a
  top-level `{type: "reasoning", encrypted_content}` input item ahead of the `function_call`. Requests run `store:
  false`, so the encrypted copy is the only one (`include: ["reasoning.encrypted_content"]`). genai captures it as
  a `ThoughtSignature` and sends it back as that input item.
- **OpenAI chat-completions** (`gpt-4.1`, o-series on Azure OpenAI): stateless. OpenAI keeps the reasoning server-side and
  returns none, so nothing round-trips and nothing has to.
- **Gemini** (native API): the `thoughtSignature` on each `functionCall` part, back on that same part (Gemini 3
  validates the first call's signature in the current turn), and one on a text part back on that text. genai 0.7 keeps
  each call's own signature and skips the leading duplicate on replay.
- **DeepSeek** (V4, `api.deepseek.com`): thinking is on by default (`high`), the text comes back as
  `reasoning_content` beside `content`, and with `tools` in the request, EVERY earlier assistant turn's
  `reasoning_content` must come back, or the API 400s (verified on DeepSeek's thinking-mode guide,
  api-docs.deepseek.com/guides/thinking_mode, 2026-10-27). genai's chat-completions streamer keeps that text out of
  the captured content, so `build_agent_message_from_stream_end` rejoins it. The host routes to genai's DeepSeek
  dialect (`ai::client::routing::chat_dialect_for_host`), which also sends `thinking: {type}` for the effort. Not yet run
  live (no DeepSeek key); Fireworks' DeepSeek V4.1 below speaks the same format.
- **Mistral** (`magistral-*`): reasoning streams as `thinking` content chunks and must go back as a leading `thinking`
  chunk; a `reasoning_content` field 422s (extra fields forbidden). The host routes to genai's Mistral dialect, which
  does both. Not yet run live: our free key gets no requests on `magistral-*` (§ Tests), `smoke_mistral_tool_loop`.
- **Groq**: returns reasoning in `reasoning`, and 400s an assistant turn carrying `reasoning_content` ("property
  'reasoning_content' is unsupported", verified on `openai/gpt-oss-120b`, live tool loop, 2026-10-27). Reasoning stays
  out of the replay.
- **Fireworks**: takes `reasoning_content` back (verified on `deepseek-v4p1-flash`, live tool loop, 2026-10-27), so
  DeepSeek and Kimi there keep their continuity.
- **OpenRouter**: continuity rides `reasoning_details` (signed, encrypted, and summary blocks), wanted back verbatim
  and in order; `reasoning_content` is accepted beside them (OpenRouter's reasoning-tokens guide, "Preserving
  Reasoning", checked 2026-10-27). genai captures them on both paths (the streamed pieces merge into blocks since 0.7.3, upstreamed from
  Cmdr's jeremychone/rust-genai#360); they arrive as `Custom` parts and go back as `reasoning_details`. Unverified live (the key has no credits).
- **Everything else on chat-completions** (Together, xAI, Qwen/DashScope, Perplexity, Ollama, LM Studio, custom, and
  Cmdr's own llama-server): unverified, so they keep what they always got, no reasoning back. Wrongly sending it is a
  400 that wedges the loop (Groq); wrongly withholding it costs continuity, except on a provider that requires it.

Which chat-completions endpoints get reasoning back is ONE allowlist by host, `ai::client::
replays_chat_reasoning_for_host` (DeepSeek, Mistral, Fireworks, OpenRouter), carried as `AiBackend::replays_chat_reasoning` into
`ReasoningOrigin::takes_reasoning`. Off means the agent neither persists nor replays chat reasoning for that endpoint.
To add a host, run its live tool loop (`live_smoke_test.rs`) and anchor the result here.

**Replay goes only to the model that made it.** A signature is one provider's continuation token: Claude's sent to
OpenAI as `encrypted_content` (or one Claude's to another) is a 400. Every blob carries the `{adapter, model}` it came
from, and a thread that switches model mid-way drops the old model's reasoning. Blobs persisted before the stamp
replay within their `ProviderTag` family, as they always did.

## Error mapping

Provider transport errors are classified by HTTP status once, upstream, in `crate::ai` (`ai_error_for_status`:
401/403 → auth, 404 → not found, 413 → request too large, 429 → rate-limited, or `ModelNotInPlan` when its request-limit header is zero, 503/529 → `Overloaded` with its `Retry-After`, any other 4xx but 408 → `BadRequest`, the rest → `ServerError`). The seam keeps a 404 (`ModelNotFound`) and a rejected request (`BadRequest`) apart from the catch-all `Provider` (5xx, network, unreadable or empty answers): the rail words all three alike, but the wake loop backs off on the first two as settled (`../agent/wake/DETAILS.md` § Three) and analytics counts them apart (#1090). `Overloaded` is the one transient kind the runtime retries (`../agent/chat/DETAILS.md` § A busy provider); `genai_impl/tests/overloaded.rs` pins a real 503 through genai's Gemini adapter. `RequestTooLarge` is the plan-too-small case and `ModelNotInPlan` the plan-without-this-model case (§ Tests); the rail words both with the provider's name and the wake loop treats both as settled, like a spent quota. `genai_impl` maps that `AiError` to the seam's `AgentLlmError` variant-to-variant
(`impl From<AiError>`), so there is no message-string matching anywhere. `AiError::Managed` stays typed as
`AgentLlmError::Managed(refusal)` (the runtime's `ManagedByOrganization`), never a `Provider` string
(`../ai/DETAILS.md` § Managed policy). `AgentLlmError::NoKey` /
`NotConfigured` / `BudgetExhausted` are pre-flight/runtime states the runtime raises, not transport errors.
`AgentLlmError::NotAnAiApi` (the runtime's `NotAnAiApi`, the rail's "doesn't answer like an AI service" line) is an
endpoint that answered with a web page or plain text. A stream that ends having said nothing at all (keep-alives aside)
ends with that check's answer (`map_stream`'s `silent_check`, raced against Stop by the same `take_until`); the
mechanism and its limits are canonical in `../ai/DETAILS.md` (the `client.rs` entry), the gateway shapes pinned in
`genai_impl/tests/gateway_shapes.rs`.

A stream error goes through `map_genai_error` with the backend's credentials (`map_stream`'s `scrub`, from
`AiBackend::scrub()`), so a provider text that echoes the key or a custom header value reaches the rail and the log
scrubbed, and `map_stream_event` logs that scrubbed error itself, since genai's own line for it is dropped
(`../ai/DETAILS.md` § Custom headers). `gateway_shapes.rs` also pins that the gateway's headers ride the chat POST
and the silent-stream check, beside one adapter `Authorization`.

## Tests

**Lazy tool loading, live** (verified on these models, `smoke_*_deferred_tool`, 2026-11-02; each is one turn on the real
prefix): `claude-haiku-5-5`, `gpt-5.5`, and `gemini-3.6-flash` read `tool_details`, then `use_tool`, with no problem on the
way, and each provider takes the stored `use_tool` back on replay. `gpt-4.1-mini` and Ministral 3B on Cmdr's llama-server
skip `tool_details` and guess. What they do: `../tools/DETAILS.md` § Lazy loading.

- **`gemini-3.8-flash`** (the Gemini preset's default): reads `tool_details`, then `use_tool`, with no problem on the
  way (verified `smoke_gemini_default_deferred_tool`, 2026-11-03). The model was under "high demand" that night: a
  tiny `generateContent` 503'd, and the three-call turn took 372 s, so a single call can come close to the rail's
  120 s stall limit (`chat::context::STREAM_STALL_TIMEOUT`) while Google is overloaded. A 503 is now retried (`../agent/chat/DETAILS.md` § A busy provider), and `ask_cmdr_turn` counts busy retries and stalls per preset and model; the default stays `gemini-3.8-flash` unless those numbers show a pattern (decided 2026-11-04, #921).
- **Mistral**: the host takes the prefix, the tool-search pair, and a stored `use_tool` back (verified on
  `ministral-14b-latest`, `MISTRAL_MODEL=ministral-14b-latest smoke_mistral_deferred_tool`, 2026-11-03). Like Ministral
  3B locally, it skips `tool_details`, guesses `sortBy`, and gets it right on the gate's second try. That's why
  `ministral-14b-latest` is the preset's default: `mistral-small-latest` stays unproven, since our key's free workspace gets
  `x-ratelimit-limit-req-minute: 0` on it (and on `mistral-medium-*`, `magistral-small-*`, `devstral-small-*`), so even
  a five-token request 429s, while the Ministral models and `open-mistral-nemo` answer (probed five times,
  04:04–04:25 UTC, 2026-11-03). Proving `mistral-small-latest` needs a key on a paid plan. That zero-limit 429 is its own typed kind (`AiError::ModelNotInPlan` → `AgentErrorKind::ModelNotInPlan`, wire `modelNotInPlan`), so the rail says the plan lacks the model instead of "busy or out of quota".
- **Groq's free tier**: refuses every turn, because its 8,000-tokens-a-minute cap is below the fixed prefix (HTTP 413,
  "Request too large … Limit 8000, Requested 9,077", 2026-11-03). That 413 is its own typed kind
  (`AiError::RequestTooLarge` → `AgentErrorKind::RequestTooLarge`), and the rail names the provider and says the
  plan's limit is the problem. We keep the core prefix rather than trim it under 8,000, which would cost every other
  provider a `tool_details` round trip (#895).

- `genai_impl/tests.rs`: the make-or-break genai round-trip (a tool-call-with-reasoning survives agent → genai → agent
  with the blob untouched — the test that goes red the moment the mapping flattens); every reasoning part survives in
  wire order; replay only to the producing model; effort mapping; `AiError` → typed `AgentLlmError`; stop reason and
  usage mapping; tools are never strict.
- `genai_impl/tests/replay_fixtures.rs`: two-round tool loops through the REAL genai adapters against a loopback server
  playing back provider-shaped streams (Anthropic signed, omitted, and redacted thinking; OpenAI Responses encrypted
  items; Gemini call signatures; chat-completions `reasoning_content`, plus a host that takes none). Each asserts round
  two's request body, the bytes the provider validates.
- `live_smoke_test.rs`: `#[ignore]`-gated, one real `respond` call per Tier-1 cloud provider + the local slot, plus a
  real multi-round `list_dir` tool loop with reasoning on per reasoning dialect (`smoke_*_tool_loop`), run manually with the
  matching env key (never in CI's critical path). Verify current model ids from each provider's models endpoint at run
  time — never from training data. The Anthropic base URL must carry `/v1/` (the app's own default); without it genai
  404s.
