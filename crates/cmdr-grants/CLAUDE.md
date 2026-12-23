# cmdr-grants

Who may do what: an agent's identity, what a person's grant says, the scope that resolves to, the pending-request state
machine, and the store seam. Pure data and pure rules: no `tauri`, no I/O, no clock, no random (`index-crate-isolation`
holds it). The app (grant book, `admit`, stores, dialog) is #1994's later milestones, `docs/specs/agent-grants-plan.md`.

## Module map

- **identity.rs**: `AgentKey` (level + what the OS proved), `AgentId::of` (a pinned hash), `AgentLabel`, `ClientName`.
- **places.rs, grant.rs**: `Allowance`, `Grant`, `AgentRecord`, `GrantSet` (caps enforced on every way in), `Standing`.
- **limits.rs, defaults.rs**: managed-policy `GrantLimits::clamp` (only narrows) and the dialog's starting choice.
- **scope.rs**: `HostPlaces` (the host's facts), `ResolvedScope::for_agent` (`None` without a live grant), `contains`,
  lent classes.
- **requests.rs**: the `Requests` machine (pending, budgets, answers). **store.rs**: `GrantStore`, `MemoryStore`.

## Must-knows

- ❌ **Nothing here answers for a person.** The machine takes a person's `Answer`; who may call it is the app's
  `ByPerson` token (G6a). ❌ No default, env var, or policy creates or widens a grant.
- ❌ **The self-declared client name is never part of a key.** `AgentId::of` is pinned by a golden.
- **A path is a `PhysicalPath`** (absolute, canonical, built by one validating constructor), and a local one is the
  realpath spelling. Folding (`name_fold::fold_name`, the one protected-name key) is a safety net, not a way to name a
  place.
- **A place is judged by volume identity plus a component-wise path**, through `cmdr_fs::name_fold::strip_folded` (❌ no
  text `starts_with`, ❌ no third folding). The deepest include or exclude root decides; an exclude wins a tie. A class
  row with no mounted volume contributes nothing.
- **A `Never` place wins over every scope**, inside or outside: the answer is about the name, never about what's there.
- **Fail closed**: an unknown volume is lent as itself, an unreadable place list is `Some(empty)`, a stored set past a
  cap or of another version fails to load.
- **Caps refuse, never evict.** 64 `Allowed`; 256 denials, of which at most 192 weak (so minted weak keys can't crowd
  out a strong agent's "Don't allow"). A person's Remove always works (it drops the record when the slots are full).
- **A refused `Requests` step changes nothing.** Callers clone, step, save `set()`, then adopt.
- Types over checks: a lent folder without Home isn't representable (`HomeRow`), a grant's id is derived from its key, a
  boot volume is a separate type from mounted ones.
- The public surface is capped; argue a raise in `DETAILS.md` first.

Decisions, the rule tables, and what's left for later milestones: `DETAILS.md`.
