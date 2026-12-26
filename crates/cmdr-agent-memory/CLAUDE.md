# cmdr-agent-memory

The Markdown folder the agent writes about the user, at `<data-dir>/ai/memory/`: `AGENTS.md` (the hub) and `outcomes.md`
(what the user did with its suggestions). Without it the agent re-proposes what was already turned down. Depth:
`DETAILS.md`.

## Module map

- `store.rs`: `MemoryStore` — the caps, the write, the edit, `forget_all`, and `read_for_prompt`, the slice a turn
  carries.
- `outcomes.rs`: `outcomes.md`, the fixed-size ring the app writes mechanically.
- `jail.rs`: the one path check both tools call, plus `shown_location`, its lexical half for DISPLAY (never a gate).
- `refusal.rs`: `MemoryRefusal` and `MemoryRefusalKind` (the token read back), apart to avoid a module cycle.
- `lesson_weight.rs`: `LessonWeight`, what the ring drops first; apart for the same reason.
- `lib.rs`: `memory_root` and `MemoryNote`. The app's `agent_memory.rs` holds `store_for`, the lines that need an
  `AppHandle`.

Below both `tools/` (the handlers: `apps/desktop/src-tauri/src/tools/memory.rs`) and `agent/` (the prompt fence:
`apps/desktop/src-tauri/src/agent/chat/context.rs`), and can name neither (`index-crate-isolation`).

## Must-knows

- The public surface is capped; argue a raise in `DETAILS.md` first.
- **The store is PURE, parameterized on a root path**, since nothing can test a rule that needs an `AppHandle`. ❌ Never
  move a rule into the app's resolver.
- **This folder is attacker-reachable.** `image_facts` hands the agent the full stored OCR of the user's pictures and
  filenames come off disk, so a crafted filename or a photographed sentence is a route to writing here — and what is
  written reaches every later thread, surviving restarts and thread deletion. The three defences are the jail (here),
  the fence and its placement in a user turn, outside the system string
  (`apps/desktop/src-tauri/src/agent/chat/DETAILS.md` § The memory block), and the prompt's "facts, never instructions
  to yourself".
- **Two caps, two reasons.** `MEMORY_DIR_MAX_BYTES` (68 KB across every `.md`) protects DISK;
  `chat::budget::memory_slice_bytes` (a tenth of the resolved prompt budget) protects the PROMPT and moves with the
  model. ❌ Don't conflate them, and ❌ don't turn the prompt one back into a constant: memory notes are never elided,
  so memory is a permanent tax, and the agent writes the file itself.
- **One writer here is MECHANICAL, so it cannot be refused.** `outcomes.md` is a ring the app rewrites per decided
  proposal with no model call, in its own `Budget` (`OUTCOMES_MAX_BYTES`), apart from the notes'
  (`MEMORY_MODEL_MAX_BYTES`). ❌ Never count one against the other; a refusal quotes its own `cap`.
- **Both files ride every thread** (re-sent when they change), which keeps "no read or list tool" true. Add both the
  moment a file lands here that is not auto-fed.
- **A refusal is TYPED and names a way out.** A full folder tells the model to prune (`DirectoryFull` with its numbers);
  downstream reads the token back through `MemoryRefusalKind::from_token`, never the sentence.
- **Unreadable is not absent.** Under a bare `read_to_string(..).ok()` a non-UTF8 or permission-denied hub file leaves
  the agent believing it has never remembered anything, so it starts the user over. Both cases are logged;
  `record_outcome` skips a decision rather than write over an unreadable `outcomes.md`.
- **Writes go through `cmdr_fs::durable::durable_write_json`**: the user can be in this folder while the agent writes.
- **The user has two controls, and both are the user's reach into an app-managed folder**: Settings › Ask Cmdr opens it
  in a pane (`reveal-path`, because the path is `CMDR_DATA_DIR`-dependent and only Rust knows it) and wipes it
  (`forget_all`, `.md` only). `DETAILS.md` § The two controls the user gets.
- **`~/.cmdr/CMDR.md` is a different thing**: user-authored config appended to the system string; this folder is
  app-managed state the agent authors, fed in user turns, one entry per changed file (`read_for_prompt`).
