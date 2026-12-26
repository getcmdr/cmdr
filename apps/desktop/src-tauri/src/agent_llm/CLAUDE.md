# The assistant's model (`agent_llm/`)

The AI service the person set up, as the assistant's `AgentLlm` (`../agent/llm/CLAUDE.md`). It sits above both `ai` and
`agent`, so neither names the other here.

## Module map

- `genai_impl.rs` + `genai_impl/`: `GenaiAgentLlm` over `crate::ai::AiBackend`, the ONE place `genai` types touch the
  agent. `cache.rs`: the caching ask. `reasoning.rs`: whose reasoning a blob holds.
- `mod.rs`: `report_of`, a model's capabilities in the assistant's words (`ModelReport`).
- `leak_test.rs`: no key or header value reaches a log, a message, or the LLM log. `live_smoke_test.rs`: real providers,
  run by hand.

## Must-knows

- **❌ Never build an `AiBackend` here.** `ai::manager` alone does, and asks the policy and the cloud consent there;
  `../host_wiring/agent/mod.rs` hands the answer in per call.
- **Reasoning is on everywhere and replays verbatim, in wire order, to the model that made it.** Every reasoning part
  genai captures is kept (no dedupe: each adapter picks its own copy) and stamped `{adapter, model}`; a model switch
  drops it. ❌ Don't drop `capture_reasoning_content`: it's genai's opt-in for Anthropic signatures and OpenAI's
  encrypted items. Chat-completions reasoning goes back only to allowlisted hosts (DeepSeek 400s without it, Groq 400s
  with it). Per-provider rules and evidence: `DETAILS.md` § Reasoning round-trip.
- **A nameless tool call is dropped BOTH ways, and arguments always leave as a JSON object.** Qwen sometimes stops with
  a tool call that has an id and no `fn_name`; replaying it 400s that thread forever. Inbound keeps it out of the store,
  outbound drops what old threads already stored (the call plus its result). Keep both halves.
- **Every request asks for caching, in its provider's shape: one `CachePlan` (`genai_impl/cache.rs`).** A wrong ask
  isn't a no-op: a message mark on OpenAI GPT-5.6+ turns on genai's explicit mode, which caches nothing once the last
  message is a tool result. `DETAILS.md` § Prompt caching.
- **Tool declarations are never `strict: true`**: OpenAI strict also demands all-required, which genai doesn't
  enforce, so an optional prop 400s. `tool_declaration_to_genai` leaves strict unset.

The mapping, blob shapes, the reasoning round-trip, error mapping, and live smokes: `DETAILS.md`. Read it before any
non-trivial work here: editing, planning, reorganizing, or advising.
