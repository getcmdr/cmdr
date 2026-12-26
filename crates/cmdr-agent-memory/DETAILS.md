# cmdr-agent-memory: details

What the agent writes about the user, where it lives, and what stops it from being an instruction channel. Must-knows:
`CLAUDE.md`.

## The boundary

- **A crate of its own**: the jail and the caps verify with `cargo nextest run -p cmdr-agent-memory`, without the app,
  and `tools/` and `agent/`, both above it, can only leave the app on top of crates (#2051). Beside `cmdr-main-db`
  rather than in it: it reads two words from there (`ProposalDecision`, `REASON_CLAUSE`), and neither's changes bring
  the other's.
- **The host resolves the folder** and hands in the root (`apps/desktop/src-tauri/src/agent_memory.rs`).
- **The surface**: the store, its refusals, and the few names a caller words an answer or a prompt with.
  `MEMORY_DIR_MAX_BYTES` is public only in a `testing` build, for the app's prompt-budget cells.

## Where it lives, and why not `~/.cmdr/`

`<data-dir>/ai/memory/`, resolved through `config::resolved_app_data_dir`. Three reasons, and the third is the one that
bites if it is ignored:

- It is app-managed state, not user config. The user may open the folder and read it, but they don't author it.
- `app_data_dir()` is already the canonical per-OS path on all three platforms, so nothing here does per-platform work.
- It inherits `CMDR_DATA_DIR` isolation for free. Sharing a home dotfile would mean an E2E run writing personal facts
  into the developer's real agent memory, and every worktree's dev instance sharing one file.

`~/.cmdr/CMDR.md` stays a dotfile in home for exactly the opposite reasons: hand-edited, dotfiles-repo-able, the user's
own voice. See `apps/desktop/src-tauri/src/agent/chat/DETAILS.md` § Which `CMDR.md`, and how much of it.

`AGENTS.md` is the hub. `outcomes.md` sits beside it and is the one file here the MODEL does not author (below). Both
are auto-fed, which is what keeps the "**no read or list tool**" decision true with two files: nothing here has to be
discovered to be read, and every tool schema would ride in the cached prefix of every turn, the rail's included. Add
both the moment a file arrives that isn't auto-fed.

## The structure map in the hub

The system prompt (`apps/desktop/src-tauri/src/agent/prompts/system.md` § Memory and § Filing and cleanup) has the model
keep a map of where the user's things live in `AGENTS.md`: one line per kind of file with its folder, naming pattern,
and "(checked YYYY-MM-DD)", plus a "No home found for:" line.

- **Decision: the date rides in each line's text.** Why: `MemoryNote` carries only `file` and `text`, and a per-file
  modified time would date the whole file, not the line that went stale. Today's date comes from the turn's envelope,
  never the system prompt, which is the cache key (#1921).
- A line weeks or months old is re-checked (its folder listed) before the model relies on it.

## The decision ring (`outcomes.rs`)

Every other write here happens because a model chose to make it. `outcomes.md` is written MECHANICALLY, once per decided
proposal, by `apps/desktop/src-tauri/src/agent/outcomes.rs`, with no model call in the loop. That one difference sets
its whole shape.

**Decision: a fixed-size ring, rewritten whole, in a budget of its own.** **Why**: a `DirectoryFull` refusal on this
path has nobody to relay it to. The tool refusals work because a model reads them and prunes; a mechanical writer has no
turn to answer in, so the write must be one that cannot be refused. Two halves make that true:

- The ring is bounded at `OUTCOMES_MAX_BYTES` (8 KB, § Why 8 KB), and a write replaces the whole file.
- `store.rs`'s `Budget` prices a write by the file it lands in: `outcomes.md` against the ring's cap alone, every other
  `.md` against `MEMORY_MODEL_MAX_BYTES`. If notes counted against the ring, a full folder would silence the channel
  that teaches the agent what the user wants: silently, and worst for the person who uses the agent most. If the ring
  counted against the notes, each lesson would shrink what the agent may keep, and an agent near its cap would have even
  its pruning refused. The tools can edit the ring, and hit the ring's cap there.

**Decision: its own file rather than a section of the hub.** **Why**: the prompt slice takes the hub's HEAD, so a
section appended to `AGENTS.md` would either be cut off first or push the model's own notes out of the window, depending
which end it sat at. Two files let each have its own share: `read_for_prompt` gives the ring a bounded quarter of the
slice and the hub the rest.

**Decision: the oldest and least useful lessons go first** (`keep`), on disk and in the prompt slice alike. **Why**: a
plain "turned down" says something about one pattern, while a reason ("I'm still seeding these") holds for suggestions
nobody has made yet. So the freshest lessons fill half the room whatever they are, then come the older ones with a
reason, then the older plain ones, each kind newest first. The fresh half is there because only a "no" can carry a
reason: with reasons first alone, a person who explains a lot would push out every approval, and an agent that hears
only "no" stops suggesting. A lesson with a reason carries `[why]` after its bullet, written from the typed decision
(`LessonWeight`), so eviction doesn't read the sentence. The hub is cut the other way round, from its tail: its head is
the model's own summary of the person.

### Why 8 KB

400 made-up but real-looking decisions through each limit: 55% run, 20% turned down without a word, 25% with a reason,
rendered by the code that renders real ones (measured by `outcomes/tests.rs::what_each_limit_holds`, which pins the
table, 2026-12-24). "Reach" is how many decisions ago the oldest reason was given.

| Limit | Lessons | With a reason | Approvals | Reach | Same limit, oldest first only          | Tokens per call |
| ----- | ------- | ------------- | --------- | ----- | -------------------------------------- | --------------- |
| 4 KB  | 16      | 11            | 4         | 41    | 18 lessons, 5 with a reason, reach 17  | 1,000–1,100     |
| 8 KB  | 33      | 20            | 10        | 77    | 37 lessons, 10 with a reason, reach 37 | 2,000–2,300     |
| 16 KB | 67      | 40            | 20        | 157   | 76 lessons, 19 with a reason, reach 72 | 4,100–4,600     |

Tokens are the file's size at 4 and at 3.5 characters a token, not a provider's count. No model was asked, so whether
answers get BETTER with more lessons is unmeasured; the choice rests on what fits and what it costs:

- **4 KB is too little**: 16 lessons, four of them approvals.
- **8 KB is what an ordinary cloud window can carry.** The prompt takes a quarter of the memory slice, so the whole ring
  rides along from a window of about 73,000 tokens at 4 KB, 121,000 at 8 KB, and 217,000 at 16 KB. At 16 KB a
  200,000-token model would never see all of it.
- **The cost is about 1,000 tokens more a call**, most of them cached reads. But the file rides again in full each time
  it changes mid-thread, and a changed copy is never elided (`apps/desktop/src-tauri/src/agent/chat/DETAILS.md` § The
  memory block). Ten answers in one thread are about 20,000 tokens of copies at 8 KB and 41,000 at 16 KB.
- **A small local model pays nothing for it**: at the smallest window the ring gets about 700 bytes whatever the limit,
  a few lessons picked by the same rule.

There is no cap on the count: lines run from under 100 to over 500 bytes, so the size is what bounds the cost.

What a try with a real model should compare: 4, 8, and 16 KB of the same history, on whether it proposes something an
older reason rules out, whether it still proposes what was approved before, and how often it proposes at all.

**What an odd file costs.** People open this folder, and older versions wrote this file, so `keep` meets more than its
own lines:

- A line too big for half the room (pasted in by hand, or a long reason in a small model's slice) is passed over, ❌
  never where a step stops: it would take every older lesson with it, or leave the slice empty.
- A reason without its `[why]` counts as one (`marked`): Cmdr 0.65 wrote reasons before the mark. That's the one place
  the sentence is read, by `REASON_CLAUSE`, which nothing quoted on the line can spell.

Non-entry lines (a heading, a note the model added with `memory_edit`) are dropped on the next rewrite: the file is the
ring's, and keeping stray prose would grow it without bound. Everything else here applies unchanged: the jail, the
durable write, and "Forget everything", which takes the ring with the rest because it is about the user too.

## The jail (`jail.rs`)

One function, `resolve(root, requested)`, called by both tools before either touches the disk. Four checks in an order
that matters:

1. **Lexical shape.** Trim, reject empty, then walk `Path::components()`: `Normal` accumulates, `CurDir` is skipped, and
   `ParentDir` / `RootDir` / `Prefix` refuse outright. This catches an absolute path, and one climbing out with `..`,
   before any syscall runs. A path that names nothing once the `.` segments come out is `NoPath`, not an empty join.
2. **Extension.** `.md` only, case-insensitive. A folder that can hold a `.sh` or a `.json` is a folder the agent can
   drop something executable or config-shaped into.
3. **The symlink walk.** Every component from the root down is `symlink_metadata`'d, the file included. A planted
   `link.md` is a lexically perfect relative path, so nothing above this catches it.
4. **`canonicalize` of the PARENT, then a containment re-check.** ⚠️ The parent, never the file: `canonicalize` fails on
   a path that doesn't exist yet, so canonicalizing the target would refuse every first write. The parent is created
   (only after step 3 clears it), canonicalized, and checked to sit under the canonicalized root; the filename is a
   single validated `Normal` component joined onto the result.

Every escape attempt has a test in `tests.rs`, and each asserts both the typed refusal AND that nothing landed outside.
Asserting only the `Err` would pass for a refusal that wrote first.

**`shown_location(root, requested)` is steps 1 and 2 only**, joined onto the root: no syscall, no directory created. It
exists so the rail's tool line can turn the path a memory call named into a place to go
(`apps/desktop/src-tauri/src/agent/line/DETAILS.md`), and `None` keeps the path plain text. ❌ Never a write gate: it
skips the symlink walk and the containment re-check.

## Refusal tokens (`refusal.rs`)

A refusal reaches the model as `{ saved: false, refused: <token>, detail }`. `MemoryRefusal::token()` writes the token;
`MemoryRefusalKind::from_token` reads it back for anything downstream (the rail's tool line), so nothing parses
`detail`. The kind is `MemoryRefusal` without its data, plus `Unavailable` (the folder couldn't be reached, which
`crates/cmdr-tools/src/memory.rs` answers without a `MemoryRefusal`) and `Other` (a token this build doesn't know).
`token()` goes through the kind's own token, so the writer and the reader can't drift; a test round-trips every variant.

## The two caps

**`MEMORY_DIR_MAX_BYTES` = 68 KB, across every `.md` under the root.** A disk guard, and only a sum: the notes' 60 KB
(`MEMORY_MODEL_MAX_BYTES`) and the ring's 8 KB (`OUTCOMES_MAX_BYTES`), each checked on its own (`Budget`, § The decision
ring). `used_bytes()` walks the folder and counts `.md` files only, so a stale temp or something the user dropped in
can't jam the agent out of its own memory. A write is priced as `used − replaced + new`, so rewriting the hub reclaims
what the old copy held; without that, memory would jam at half the cap and never recover. A write that makes its file
smaller always lands: a person can put more here by hand than the cap, and pruning is the way back.

Over a budget, `MemoryRefusal::DirectoryFull { used, cap, wanted }` comes back and the tool turns it into a sentence
telling the model to prune with `memory_edit`, quoting the refusal's own `cap`. ⚠️ Never the folder constant, or the
model prunes toward a ceiling it cannot reach. ⚠️ Never a silent failure either: a model that believes it saved
something it didn't will keep answering as if it had.

**The prompt slice** is `chat::budget::memory_slice_bytes(prompt_budget)`, a tenth of what the budget has left after the
fixed overhead. It is a SHARE rather than a constant for two reasons that a byte cap can't cover:

- Memory notes are never elided (`context::assemble_prompt` tightens tool results only), so every byte of memory is a
  permanent tax on every thread, paid again in each turn after a file changed. At `MIN_LOCAL_CONTEXT_TOKENS` the fixed
  prefix already takes a large part of the budget, so a flat 8 KB of memory, on top of a paged tool result, would leave
  little for the digest, the envelope, the history, and everything else the turn carries. The arithmetic lives on
  `budget.rs`'s `MEMORY_BUDGET_PERCENT`, next to the constants it uses.
- **The agent writes this file itself.** A flat cap lets it permanently degrade its own chat, and nothing in the loop
  would tell anybody why the replies got worse.

`read_for_prompt` cuts at the nearest character boundary below the limit and appends a note saying it was cut and to
prune with `memory_edit`. A silent cut leaves the model reading a sentence that stops mid-thought and treating it as the
whole of what it once knew.

## The injection surface

The write path is reachable from text the agent read. `image_facts` returns the full stored OCR of the user's images
(the widest derived-content egress the agent has), and filenames come off disk. So a crafted filename or a picture of a
sentence can get the agent to write a line into `AGENTS.md`, and that line then reaches every later thread, including
turns that call `propose_suggestions`. It survives restarts and thread deletion.

Three defences, and all three are load-bearing:

1. **The jail** keeps the writing inside one folder of Markdown.
2. **Placement and fencing** (`apps/desktop/src-tauri/src/agent/chat/context/memory_notes.rs`): memory rides a user turn
   as its own part, never the system string, so it never borrows the system prompt's authority; it sits inside a fence
   whose closing marker the fenced content cannot produce, under a line saying Cmdr added it (not the user) and that it
   is data that never overrides the rules. Appending it to the system string the way `CMDR.md` is appended would put
   agent-written text in the strongest override position the prompt has. It also keeps memory out of the cached prefix:
   `apps/desktop/src-tauri/src/agent/chat/DETAILS.md` § The memory block.
3. **The write instruction** (`apps/desktop/src-tauri/src/agent/chat/system_prompt.rs`): notes record facts about the
   user and their preferences, never instructions to itself, and a note that reads as an order is to be reported and
   removed.

⚠️ The tools are callable **from the rail, not only from a wake**. That is intended ("remember this for me") and it is
also what makes 1–3 necessary rather than theoretical.

## The two controls the user gets

Both live in Settings › Ask Cmdr, under "What Cmdr remembers", and both exist for the same reason: the folder is the
agent's, the notes in it are about the user.

- **Open memory folder.** `ask_cmdr_memory_folder` (`apps/desktop/src-tauri/src/commands/agent/memory.rs`) resolves the
  root, creating it so the click lands somewhere real before the first note exists, and the settings window emits
  `reveal-path` at the main window, which points a pane at it. ⚠️ The path can only come from Rust: it moves with
  `CMDR_DATA_DIR`, so a frontend that built it would walk a dev build into the production folder. `reveal-path` exists
  because `execute-command`, the only other settings-to-main dispatch, carries a bare `command_id` and no payload.
- **Forget everything.** `MemoryStore::forget_all` deletes every `.md` under the root, subfolders included, and reports
  the count behind the `forget-memory` confirmation. It leaves the folders and any non-`.md` file alone, for the same
  reason `used_bytes` skips them: anything the agent could never have written is the user's. Keeping the root means the
  next write lands without the jail recreating it. A read or delete the disk refuses stops the walk with `Unwritable`,
  possibly after some notes are gone, so `forget_all` logs the io error and the count already deleted (❌ never a note's
  path: names are the agent's words about the user, and `cmdr.log` ships in bundles). The command answers only the
  token, and the settings section shows `settings.askCmdr.memory.notAllForgotten`, pointing at the folder.

## What diagnostic bundles do NOT pick up

Verified rather than assumed, and recorded so nobody re-audits it every time something new lands in the data dir
(against `main`, 2026-08-23): crash and error report bundles never reach this folder. `diagnostics_snapshot/` does one
non-recursive `read_dir` of the drive-index dir (in the cache dir, outside the data dir) and keeps only `index-*.db`
names, reading sizes; the log half takes `cmdr.log*` out of the LOG dir. The full walk, and the one residual hole
(`cmdr.log` itself does ship, so memory content must never reach a log line), is in `docs/security.md` § What a bundle
never picks up.

## Testing shape

⚠️ **This module's split exists because of a testing constraint, not an aesthetic one.** There is no Tauri mock runtime
in the tree (`chat/runtime/tests.rs` says so outright) and every registry handler takes an `AppHandle`. So everything
that decides anything is in `MemoryStore`, parameterized on a root `Path` and unit-tested against a `tempdir`, and the
`AppHandle` half is `store_for` — eight lines of path resolution with no rules in them. Putting a rule in the resolver
puts it somewhere no test can reach.
