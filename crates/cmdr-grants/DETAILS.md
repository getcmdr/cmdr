# cmdr-grants: details

Read `CLAUDE.md` first. The plan is `docs/specs/agent-grants-plan.md` (#1994); this crate is its G1.

## What lives where

- **identity.rs**: `IdentityLevel` (the one the app's socket peer uses, since G3), `KeyBy` (`CodeIdentity` or
  `Executable`), `AgentKey`, `IdentityClass` (strong is `CodeIdentity` at `App`; everything else, `Unknown` included, is
  weak), `AgentId` (BLAKE3 over a length-prefixed canonical encoding, 16 bytes as hex), `AgentLabel` (display only),
  `ClientName` (cleaned: control characters dropped, 100 characters, never empty), `AgentRef` (what a record of the
  agent keeps: id, name, whether that's `verified`, and its own claim).
- **places.rs**: `LentFolder`, `LentClass`/`LentPlace`, `HomeRow` (`Off` or `On { lent }`), `BroadPlaces`,
  `PickedFolder`, `GrantPlaces`, `Allowance` (places + contents, with `is_within`, the relation "narrows" means),
  `RowToken` (policy's words). A volume is `cmdr_fs::volume::VolumeId` (the stable id, never a mount path), stored as
  its plain text through `stored_volume_id`.
- **grant.rs**: `Until`, `Grant` (id derived from the key), `AgentRecord` (`Allowed`, `NotAllowed`, `Removed`),
  `GrantSet` and `Standing` (one lookup, one answer).
- **limits.rs / defaults.rs**: four policy facts (`grants_disabled`, `contents_disabled`, `allowed_rows`,
  `defaults_disabled`; `DisableAgentAccess` isn't a limit on a grant, it turns the socket off). Defaults key on
  `IdentityClass` (the same strength the caps use), so a weak identity gets weak defaults whatever its level: strong
  starts with every row and contents; weak with Home alone and no contents.
- **scope.rs**: see below. **requests.rs**: see below. **store.rs**: `GrantStore` (`load`, `save`, `promise`),
  `StoreFault` (`Unparsable`: bytes that aren't a grant set at all, which a store can't tell from `Malformed`'s typed
  reasons because the serde parse has none), `StorePromise`, `MemoryStore` (public so the app's tests use the same
  fake).

## The scope

- **Paths have one shape** (`path.rs`): `PhysicalPath` is absolute with normal names only, built through one validating
  constructor (empty, relative, and `..` refuse). Home, anchors, volume roots, picked folders, and places all hold one,
  so an empty root can't mean "the whole volume" and `~/Documents/../Library` can't hide behind a name that matches. A
  **local path is the realpath spelling** (on-disk case and form, links followed): APFS opens `Documentſ` as `Documents`
  (verified on APFS, `mkdir` + `test -e`, 2026-12-20), so the caller resolves first and the folding is a safety net. A
  scheme volume's path is the server's, canonicalized by the caller. A case-sensitive Samba share can hold `/a/Public`
  and `/a/PUBLIC`, which a `Folded` include would both match, so the app hands every volume but the boot one in as
  `Exact` (`apps/desktop/src-tauri/src/grants/DETAILS.md` § "The host's places").
- **One folding for protected names**: `cmdr_fs::name_fold::fold_name` (NFC, lowercase, `ſ`/`ß`/`ς` folds, the code
  points HFS+ ignores dropped) is what the sensitive gate, `tcc_paths`, and these scopes all compare through.
- `HostPlaces::new` refuses the host slips that would widen a scope: Home a bare root, a repeated volume id (the boot id
  included), an anchor or carve-out not strictly inside Home.
- The predicate gets the **normalized** place (no `/System/Volumes/Data`), the same spelling the rules see.
  `leads_inside` is false for a never-grantable place.
- `ResolvedScope::for_agent(set, key, now, limits, …)` is the public way in, and answers `None` for every standing but
  `Granted`: the standing and the scope come from one lookup, so a scope can't be built for an agent that doesn't stand
  on a live grant. There's no scope for "everyone else" (David, 2026-12-20: no grant means nothing).

- `HostPlaces` is what the host says is true now: the boot volume (id, folding), Home, each lent folder's physical
  anchors, the carve-outs (macOS `~/Library`, `~/.Trash`), and every other mounted volume (id, class, folding, root).
- A grant resolves to **rules**: an include or an exclude root on one volume. Home On includes Home, excludes the
  carve-outs and each unticked lent folder's anchors, and includes each ticked lent folder's anchors (so cloud storage
  inside `~/Library` is reached). A class row includes each mounted volume of its class. A picked folder is one include.
- **The deepest matching root decides; an exclude wins a tie.** That one rule makes Library excluded, a Cloud anchor
  inside it included again, and a picked folder inside `~/Library` inside.
- `contains` checks `NeverGrantable` first, then the rules. `Inside` carries the place's `LentClass`, which is a fact
  about the place (`HostPlaces::lent_class`), not about the root that matched.
- `leads_inside` says a place is a folder above an include root, for the walk that must touch it to get there.
- `include_roots(volume)` are the outermost include roots that are inside, where a read of the whole volume starts.
  `leaves_out_below(place)` says an exclude root sits below a place, so a sum over it would count what's out. It knows
  the rules' roots only, ❌ not a never-grantable place below: only looking finds those.
  `holding_ground_outside(volume)` names those folders, and the ones above the outermost include roots, for a reader
  that can only look a folder up.
- `covers_unmounted(volume, class, path)` answers for a volume that isn't mounted, a saved server to connect: its row is
  ticked, or a folder on it was picked. ❗ `contains` stays the judge of a place: until the volume is there, none on it
  is inside.
- `lands_within_lent(sources, destination)`: the destination has every source's lent class, or every source is
  `NotLent`.

## The request machine

- Strong and weak never share a pending slot or an auto-open budget; the record slots are one pool whose only guarantee
  is that weak agents can't take the last 64 denial slots (the 64 allowed slots are shared). Caps: three pending per
  class, 60 s after the last connection closes, one auto-open per 10 minutes and three per hour per class, a weak pause
  of 24 hours after two weak denials within an hour, 64 allowed, 256 denials.
- `announce` spends a slot; opening the same request again is free (a notification must not cost the dialog). A request
  raised after a person's Remove is `silent`: it never announces.
- `NotAllowed` also covers a weak agent's copies: same file name (folded) or same folder, weak `Executable` keys only.
- An answer takes the key and label from the request. `Allow` is cut to the limits before it's stored.

## Decisions made in G1 (the plan was silent or off)

- **Weak denials are capped at 192 of the 256**, so a process minting weak keys can't fill every denial slot and block
  strong agents' requests ("weak never uses strong's slots" needs it).
- **`GrantLimits` has four facts**, not five: `DisableAgentAccess` is the socket's switch.
- **`Unknown` may hold a grant**, with the weak defaults (Open question 4, recommended answer).
- **Never wins over Outside**: a never-grantable name reports `Never` wherever it is.
- **`Grant` holds no `agent_id` field**: it's `AgentId::of(&key)`, so the two can't disagree.
- **Time is `UnixMillis` everywhere**, passed in; there is no clock in the crate.

## Public surface

65 root promises, no public module, no handle: it's vocabulary, which the app's grant book, `admit`, the dialog, and the
stores all name. A new item here is argued in this file first.

## Not here (later milestones)

The OS stores (G2a), the identity read at accept (G3), `admit` and the door (G4a), the grant book and IPC (G6a), the
dialog and Settings (G6b, G7), notifications (G8), attribution (G5a), policy parsing (G11).

## Threat notes (for the threat model)

- A weak denial covers copies in the same folder. In a shared bin folder (`/opt/homebrew/bin`, `~/.local/bin`) a planted
  binary beside a real CLI gets denied and covers the CLI too. Fails closed; the plan approved it.
- One hostile weak process holding three connections fills all three weak pending slots, starving real CLI agents'
  requests, and two denials bring the 24-hour weak pause. Strong agents are unaffected.
- `class()` counts a `CodeIdentity` at `App` as strong whatever its team: that relies on G3 producing `App` only for
  Apple-anchored signatures. A Windows Authenticode app is an `Executable` key, so weak.
- `lent_class` calls every boot place outside Home `NotLent`, and a picked folder has no carve-outs (picking `~` grants
  `~/Library` and `~/.Trash`): G6a's pick check should know both.
- Expiry reads the wall clock, so a backward jump extends a grant (setting it needs admin).
