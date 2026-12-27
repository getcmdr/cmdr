# Suggested-ops tools (`crates/cmdr-tools/src/suggestions/`)

The agent's four tools over the proposal spine: `list_suggestions` and `get_suggestion_group` (`Access::Read`), and
`propose_suggestions` and `propose_server` (`Access::Propose`). They stage and read; the user approves, and no tool
does. Depth: `DETAILS.md`.

## Module map

- `input.rs`: what `propose_suggestions` accepts, validated into planned shapes that pair each verb with the target its
  executor binds.
- `problem.rs`: `GroupProblem`, the one refusal vocabulary every check below refuses in. It depends on none of them, so
  the checks don't depend on each other.
- `place.rs`: every place a group names, through the location resolver (and onto a proven live sibling).
- `names.rs`: the names a group gives its files (a rename's, a move's or copy's), checked by the engine's own rules on
  the placed group. ❌ Never a second copy of those rules.
- `over.rs`: `propose.rs`' checks over any caller's facts and volumes.
- `propose.rs`: the schema, the handler, and the write path (resolve → check → write). `snapshot.rs`: one bounded stat
  per hand-listed source, frozen as its creation snapshot before the write (its deadline is `propose_rename_plan`'s
  too).
- `server.rs` (+ `server_plan.rs`): `propose_server` and its checks. The saved servers they read, and the checks the
  approval re-runs, are `crates/cmdr-suggested-ops/src/server/`'s.
- `list.rs` / `group.rs`: the two reads and their pure shapers. `audience.rs`: what outsiders may see.
- `tests/`: one file per concern (input contract, write path, read shapers), fixtures in `mod.rs`.

## Must-knows

- **Validation runs to completion before the first write.** One bad group stages none of them. A refusal names every bad
  group at once.
- **A proposal names only places that can run now.** Every place resolves first (`plan_sweep`); a miss refuses the whole
  call in the read tools' miss shape, and a dead volume's signed-in live sibling takes the group, stored there with one
  `via`. ❌ Never store the id asked when a sibling took it. `DETAILS.md` § Where a proposal may point.
- **A selector is resolved once, here, at creation.** Nothing re-resolves it later; the frozen rows are what the user
  reviews and what runs. An empty match is a refusal carrying the pattern, and it stays distinct from
  `SelectorRefusal::NotIndexed` ("I can't see that drive" is not "nothing matched"). A root whose volume has no live
  index reads a sleeping share member's index on disk, read-only, re-addressed (`DETAILS.md` § Where a proposal may
  point).
- **There is no last-opened predicate, and adding one needs an access-time source first.** The drive index has size,
  mtime, and inode, and a predicate that silently matched nothing would be worse than its absence.
- **The planned shapes are the validation.** `SourceShape` carries each verb's target and `PlannedSources` carries the
  naming a hand-listed group needs (a selector supplies its own), so a trash group with a destination, or a rename built
  from a pattern, can't reach the store. Add a verb by adding a variant.
- **Amend lives inside `propose_suggestions`** and only touches `pending`, so the whole surface stages and nothing here
  acts.
- **`propose_server` refuses on a turn the user didn't start, in its own handler** (❌ not in `admit`), and an edit
  can't change where a server is or which account it signs in as: the app's edit would MOVE the stored password there.
  `DETAILS.md` § Proposing a server.
- **What an `sshHost` stands for never goes back to the model**: ❌ not in an answer, a refusal, a title, or `list.rs`'s
  reads. `DETAILS.md` § By a name in the SSH config.
- **A schema here is prefix** (it rides every cached turn): keep it terse, and say the rest once, in the registry line
  or the system prompt.

The store beneath: `crates/cmdr-main-db/src/proposals/CLAUDE.md`. The service between:
`crates/cmdr-suggested-ops/CLAUDE.md`.
