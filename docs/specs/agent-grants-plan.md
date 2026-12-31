# Agent grants: the build plan

**The problem**: with no window open there's nobody to click, so an outside agent can do nothing useful in Cmdr, and
direct mode, which skips the person, is rightly impossible in a release build. This plan builds the standing permission
a person makes once per agent at the window (a **grant**), the scope every outside agent works in, the dialog,
Settings > AI > Agents, the queue for everything outside a grant, and the signing that makes grants unforgeable on
macOS.

**Issue**: [#1994](https://github.com/getcmdr/cmdr/issues/1994). Umbrella:
[#1213](https://github.com/getcmdr/cmdr/issues/1213), `docs/specs/agent-access-plan.md` § Grants. Builds on
`docs/specs/agent-access-tools-plan.md` (#1993, the path tools) and designs TC4b of `docs/specs/typed-core-plan.md`
(#2103). Evidence: the spike notes in `docs/notes/agent-access/`.

**Status**: planned 2026-12-20 against `a02b0a6098`; two self-review passes and one independent review (against
`43bb4563f8`) folded in (§ How this plan was reviewed). G0, G1, G3, and G11 landed (#2126), then G2a, G2b, G4a1, and
G4a2 (#2127). G5a1 and G4a3 are built (2026-12-23), and so is all of G4b (2026-12-25). David's decisions of 2026-12-20
on the open questions are folded in (§ What's binding, last bullet; § Open questions).

## What's binding

From the card and David's comments on it (2026-12-15 and 2026-12-19). A builder doesn't reopen these.

- **Shape** (card): a grant says which agent, which places, which kinds of action, whether it reads contents, and until
  when. Only a person makes one, at the window. Never grantable: the places macOS reserves for Full Disk Access, what
  the sensitive-content rules name (as a read AND as a transfer source), permanent delete, credentials, settings, and
  grants. Inside a grant, an action Cmdr can say up front is fully rollbackable runs with nobody there; both ends of a
  transfer must be inside. Everything else queues for a person. Reads are scoped too. Organizations can restrict or
  switch off grants and their defaults. Everything a granted agent does is recorded with which agent did it.
- **The design recommendation, approved as written** (David, 2026-12-19, the card's first comment): the request flow
  (the dialog opens by itself, behind the started-elsewhere guard, when the window is focused, otherwise it queues and
  is announced; one pending request per agent), the dialog's layout and strings (§ 2 of that comment), one confirmation
  per agent with "Allow" as the default button, § 3's Settings contents, the menu bar dot plus a throttled notification,
  and "Personal use only" in three places. The 2026-12-20 decisions below replace that comment's title, buttons, "Don't
  allow sticks", Settings placement, and "until someone answers, today's rule".
- **Identity tier (b)** (David): every agent reached through a terminal or an interpreter counts as unverified, signed
  parent app or not. Its grant starts with what Cmdr lends unticked (external drives, network shares, saved servers,
  phones and devices, Desktop, Documents, Downloads, file contents).
- **Phones and devices** (MTP, ADB) are their own row.
- **No extra identity measures**: no default short grants, no re-confirm on a binary change, no pairing code, and no
  per-agent secret in the agent's config (the connect button writes only `cmdr mcp`; a self-declared client name shows
  as an unverified label).
- **Grants start on the agent's first call** (`cmdr setup` and onboarding only turn agent access on).
- **David's decisions of 2026-12-20** (the card's comments of that day; they settle every open question):
  - **The dialog**: title "{agent} wants access. Allow it?" for every identity class, buttons "Allow" and "Don't allow",
    and a "Don't ask again for this app" checkbox placed under "Don't allow". "Don't allow" alone declines this time: no
    record is stored, and the agent can ask again later within its identity class's rate limits (§ 9). With the box
    ticked it's a standing denial (`NotAllowed`).
  - **Settings > AI > Agents**: the agents page sits under AI (it was planned as a top-level Settings > Agents). It
    lists allowed apps and permanently denied apps, and a person can delete each decision there.
  - **No grant means nothing**: every call from a socket agent without a live grant refuses with the typed `needsGrant`
    until the dialog is answered, except one handshake, `request_access`, so the agent can tell its user why it's
    waiting. This replaces the planned "only what any program could see" baseline (§ 3).
  - **Policy keys**: all five (§ 11). **Unsigned and ad hoc agents** (`Unknown`) may hold a grant, with the weak
    defaults. **The unverified-agent copy** with no window: the drafts in § 10, as written.
  - **G2b's local proof**: an agent runs it on David's Mac (Developer ID signing works there without a prompt); it may
    quit David's Cmdr for about ten minutes.

- **The card's comment of 2026-12-21 wins over any text below that says otherwise**:
  - **Return does nothing in a grant dialog an agent opened** (David): no default button there, so allowing takes a
    click. Opened by the person from Settings, "Allow" can be the default. This replaces "Allow as the default button"
    above, in § 10, in G6b, and in "Decided here".
  - **An agent that uses a shell is named after the first program above the shell**, and always counts as weak (David).
    If that's a terminal app, the grant names the terminal and says anything run there can use it. In before the first
    grant is stored: a later change would orphan grants.
  - **The dialog says a grant works even when the agent's own app limits it to one folder** (David writes the words).
  - **G5a1 only records which agent did something.** Undoing its own work unasked moves to G10, with G10's conditions,
    so G5a1's "`operations_rollback`'s unasked rule lands here" is void.
  - **Before G6b, the five apps from #1996 connect to a dev build**, and how each is identified is recorded. If none
    reads as a signed app, everyone gets the cautious defaults. The signed-app wording also says other software could
    borrow it.
  - **G6a, G6b, and G7 ship in one release.**

## Loud rules (every milestone, every agent)

- ❌ **Nothing answers for a person.** No tool, setting, file, environment variable, CLI flag, or MCP call creates,
  widens, or approves a grant. The grant writers take a `ByPerson` token only the grant IPC module can build (G6a).
- ❌ **Identity is a label, never a lock**, and no surface claims more: what the OS proves is shown as proven, a
  self-declared name only as "It calls itself …", and ❌ never in a title or a key. A name anyone can write (an unsigned
  `Info.plist`, a file name) is shown with its path and marked unverified, on every surface (§ 2, § 10).
- **`admit` stays pure and the only thing deciding.** Grants, scopes, and judgements are data it's handed. ❌ No handler
  decides run-or-queue. A tool still declares only what it does (`access`, and from G4a `reach`).
- **A scope judges the physical place**: links followed (a write source's last name not), `..` answered by the volume,
  names compared with the volume's case and Unicode folding, mounts by volume. ❌ Never a text `starts_with`.
- **Fail closed**: an unreadable store, an unknown identity, a check past its deadline, or a fact the host can't supply
  means less access, ❌ never more. A missing fact (`None`) is never read as a pass.
- **An answer about a place outside the scope never depends on what's there.** The walk stops at the scope's edge before
  touching the next name, and no plan, check, or dry run reads past it before a person answers (§ 4).
- **Nothing runs unattended unless it will be journaled and is fully rollbackable before it starts** (the engine's
  `plan_reversibility`, ❌ never a guess), and it runs from exactly the intent that was judged.
- **Every refusal is a typed token in `data.refusal`**, listed in `apps/desktop/src-tauri/src/tools/refusal_tokens.rs`
  (append-only). ❌ No result tells an agent what to say to its user: facts only (`agent-access-plan.md` Decision 10).
- **Ask Cmdr and the debug HTTP door don't change.** `Caller::Agent` and `Caller::External` keep every `admit` cell they
  have; the existing cells pin it.
- **English only** for new strings, each with a good `@key` description; the translator agent does the rest. Approved
  copy is used verbatim; new copy is lead-approved per `docs/style-guide.md` and David reviews it later.
- **Foreground commands only.** Before each commit: `pnpm check --fast && pnpm check svelte-tests-related`, plus
  `pnpm check clippy` (and `clippy-windows` for `cfg(windows)` code) and the Rust tests you touched.
  `pnpm check index-crate-isolation module-cycles` on any milestone that touches a crate's dependencies. plain
  `pnpm check` before `pnpm land`.

## What's there today (read 2026-12-20 at `a02b0a6098`)

- **The socket** (`apps/desktop/src-tauri/src/mcp/socket/`): owner-only folder, peer read at accept into a
  `PeerIdentity` (`peer_is_cmdr`, `IdentityLevel` App / CommandLine / Unknown from `platform/signing.rs::level_from`,
  and an `AgentLabel` of path, identifier, signer), the audit-token pin rechecked after every read (`pinned.rs`). The
  identity is only logged: `serve_connection` builds `CmdrMcpHandler::new(app, Door::Socket)` without it, and every call
  gets `ToolCtx::over_the_socket` (today's off-direct rule). On macOS the agent is `cmdr`'s parent when the peer passes
  `CMDR_REQUIREMENT`; a dev `cmdr-cli` is ad hoc, so in dev every agent reads as the `cmdr-cli` binary itself.
- **The rule** (`tools/policy.rs`): `admit(caller: Caller, access: Access) -> Verdict` (Allow, Ask, Refuse). `Caller` is
  `Copy`: `Agent { origin }` or `External { direct }`. `ToolCtx { caller, cancel, conversation_id, asked }` (33 struct
  literals). An outside client off direct mode: `Sensitive` asks, `ReadContents`, `Memory`, and `DevOnly` refuse, the
  rest (`LightWrite` included) allow, anywhere on disk.
- **The dispatch** (`tools/registry.rs::execute_tool`): `admit`, the schema gate, the path door
  (`tools/agent_path.rs::typed_params`, with `Use::Read`, `WriteTarget`, `WriteSource`; write places get a physical
  walk), the ask gate (`tools/ask.rs::gate`, a plan that reads twice), then the handler. The table is 82 entries in
  `tools/table.rs`.
- **The crate** (`crates/cmdr-agent-tools/`): `CallCtx { initiator, cancel, started, agreed }`, `WriteIntent` (kind,
  volume, sources, destination, policy, the engine's `Reversibility`), the `ContentGate` seam (`write_target` today;
  #1993 M8b1 adds `write_source`, the leave-out check, and `place_identity`). Built tools: `list_dir`, `search`,
  `folder_sizes`, `about_item`, the job tools, `create_folder`, `create_file`, `tag`.
- **The engine** (`crates/cmdr-operations/`): `StartAnswers { on_clash, requires_rollbackable, skips_folder_merges }`,
  `plan_reversibility`, `ExpectedSources`, and an `Initiator` on every start. "Nothing in the engine knows who called
  it" (`approved_op_parity_tests.rs`).
- **The journal** (`crates/cmdr-operation-log/`): `operations.initiator` (user, aiClient, agent, agentEdited), no "which
  agent" column, migrations at v7.
- **The proposal spine** (`crates/cmdr-main-db/src/proposals/`, `crates/cmdr-suggested-ops/`): `NewGroup` with
  `proposer: Initiator` (TC4a), `GroupIntent` for move, copy, extract, compress, rename, trash, delete, and save-server
  (no create, no tag), the store ladder at v18. Validation lives inside the propose tool
  (`tools/suggestions/propose.rs::propose_in_thread`, JSON in). Groups sit with no window and never expire; approve and
  reject need the window. `SuggestedGroupView` doesn't carry the proposer.
- **The activity view** (#198, `agent/activity/`, `apps/desktop/src/lib/activity/`): sources AskCmdr,
  `OutsideClient { client_name }`, Person, Unattributed; `client_name` is always `None`.
- **Background mode** (`apps/desktop/src-tauri/src/background/`): the window is destroyed with no window open, the tray
  has one icon (`icons/tray/menu-bar.png`), a reserved slot for agent rows before Open Cmdr, and commands by registry id
  through `when_frontend_ready` (no payload). Tray labels are raw `menu.tray.*` keys with no plurals.
- **Notifications** (`apps/desktop/src-tauri/src/notifications/`): two IPC commands, nothing in Rust calls the platform
  arm, no click handling, no throttle.
- **Settings**: sections from `apps/desktop/src/lib/settings/settings-registry.ts` plus `TOP_LEVEL_ORDER` in
  `components/SettingsSidebar.svelte`, a block in `components/SettingsContent.svelte`, a title in `section-i18n.ts`;
  checklist `sections/CLAUDE.md`; the list is pinned by `test/e2e-playwright/settings.spec.ts`. Locked rows:
  `SettingRow.svelte` with `settings.managed.rowNote`.
- **Turning agents on**: there's no agent switch. The socket starts when `developer.mcpEnabled` is on
  (`mcp/config.rs::McpConfig::from_settings_and_env`, read in `lib.rs` setup), and `CMDR_MCP_ENABLED` overrides it **in
  every build**, release included (a gap G0 closes).
- **Secrets**: macOS keeps them in the legacy login keychain (`crates/cmdr-secrets/src/platform/macos/keychain.rs`); dev
  builds use `CMDR_SECRET_STORE=file` (`secrets.json`). Nothing uses the data protection keychain. `security-framework`
  3.7.0 has `PasswordOptions::use_protected_keychain()` (needs the crate's `OSX_10_15` feature, off today) and
  `set_access_group`. `sha2`, `hmac`, and `blake3` are already in the workspace.
- **Signing**: `apps/desktop/src-tauri/Entitlements.plist` is a deliberately empty dict, and `tauri.macos.conf.json`
  points every macOS bundle at it, local builds included. Tauri 2.13.1 (bundler 2.11.1) has no provisioning-profile key;
  the profile ships through `bundle.macOS.files`. The release pipeline signs `Contents/Helpers/cmdr` itself
  (`release-pipeline.yml`, "Sign the cmdr command", identifier `com.veszelovszki.cmdr.cli`, no entitlements) and writes
  an overlay before `tauri bundle`; the bundler never re-signs `files` entries. Nothing checks entitlements.
- **The profile**: `~/Downloads/Cmdr_Developer_ID.provisionprofile` is "Cmdr Developer ID": App ID
  `83H6YAQMNP.com.veszelovszki.cmdr`, `com.apple.developer.team-identifier` `83H6YAQMNP`, `keychain-access-groups`
  `[83H6YAQMNP.*]`, all devices, created 2026-12-19, expires 2044-12-14, and it lists ONE certificate, "Developer ID
  Application: Rymdskottkarra AB", which expires 2031-03-03 (decoded with `security cms -D`, 2026-12-20).
- **Managed policy** (`apps/desktop/src-tauri/src/managed_policy/`): ten keys; a new key touches `keys.rs`, `mod.rs`,
  `locked.rs`, `policies.json`, the DETAILS catalog, the website's `public/mdm/` files, and `trust-mdm.ts`, held
  together by `public_docs_test.rs`. `DisableMCPServer` was kept out on 2026-10-05 "until an admin asks".

## What this plan settles

### 1. The caller: every socket connection is an agent with a standing

- **`Caller::Socket { standing: Standing }`**, a third arm beside `Agent` and `External` (which becomes the debug HTTP
  door's alone). `Standing` is `Copy`: `Granted { contents: bool }`, `Ungranted` (never seen, pending, declined this
  time, expired, removed, or grants off), or `NotAllowed` (a standing denial). Only `Granted` reaches a tool; the other
  two refuse every call but `request_access` (§ 4 rules 1–2). `Caller` stays `Copy`, so `admit` still takes it by value
  and stays a pure function of small data (§ 4).
- **`ToolCtx.agent: Option<Arc<AgentCall>>`** carries the rest for socket callers: the `AgentKey`, the `AgentId`, the
  `AgentLabel`, and the call's `ResolvedScope`. The handler builds both from ONE lookup per call (G6a's book), so a
  removed grant stops the agent at its next call. One constructor, `ToolCtx::for_socket(lookup, cancel)`, builds
  `caller` and `agent` together, so no call site can pair them wrongly; a debug assertion in it guards that one place.
- **`request_access` waits on the grant dialog** (§ 9) and answers from a lookup made AFTER the wait, never its pre-wait
  `Ungranted` one. It's the only call that waits; every other un-granted call refuses at once.
- **The identity is the one pinned at accept**: `serve_connection` hands its `PeerIdentity` (as a `SocketPeer`) to the
  handler, which never re-reads a pid. A connection whose agent the kernel can't name at all (no path) has no key: no
  request, no grant, every call refuses `needsGrant` (`request: notRaised`, `why: noIdentity`). Defense in depth at
  accept: the peer's effective uid must equal ours (`getpeereid` on macOS and Linux; Windows keeps the pipe's DACL),
  else the connection closes.
- `Caller::initiator()` is `AiClient` and `guarded()` is `true` for `Socket`, so dialogs it opens arm and the journal
  credits an outside client, plus which agent (§ 8).

### 2. Identity: what the OS proves is the key

- **`AgentKey { level: IdentityLevel, by: KeyBy }`**, with `KeyBy::CodeIdentity { identifier, team: Option<String> }`
  (macOS, a signature chaining to Apple's root) or `KeyBy::Executable { path, signer: Option<String> }` (Windows with
  its Authenticode signer, Linux, and any unsigned or ad hoc macOS agent). Team ID plus identifier survives app updates
  and moves, so a grant needs no re-confirm on a binary change (binding).
- **The level is part of the key.** Claude Desktop launched by LaunchServices (App) and the same binary started by
  another process (CommandLine) are two agents with two grants. Why: a signed app started as a plain child of a terminal
  or interpreter gets CommandLine, so an agent run that way doesn't inherit the App-level grant and its lent places. It
  isn't a lock: an orphan or `launchctl submit` gets parent 1 and so reads as launched by the system, and the exec swap
  and config editing stay open, as the spike says, which is why the level is honest only as a label.
- **The self-declared client name is never part of the key.** Why: a key built from text the client sends would let a
  hostile process mint a new "agent" per request, and re-ask past "Don't allow" forever. It's stored in the label
  (latest seen, sanitized with `fact_text`, at most 100 characters) and shown as "It calls itself …".
- **`AgentId` is a hash of the key** (BLAKE3 over a canonical encoding, 16 bytes as hex). Why: attribution (§ 8) needs a
  stable id before any grant exists and across restarts, with nothing stored.
- **Strong is `CodeIdentity` at `IdentityLevel::App`; weak is everything else** (`CommandLine`, `Unknown`, and any
  `Executable` key, a Windows Authenticode app included) (tier (b)). Defaults, caps, budgets, and copy matching all key
  on this one class. Both can hold a grant; weak starts with the lent rows unticked. `Unknown` (unsigned or ad hoc)
  holds a grant with the weak defaults (David, 2026-12-20, Open question 4), departing from the spike's "no standing
  grant" (`socket-peer-identity-macos.md` § What a grant can honestly promise). `peer.rs`'s doc still says "not yet
  confirmed by David": G6a drops that clause.
- **The displayed name is only as strong as its source.** A bundle's `CFBundleDisplayName` / `CFBundleName` is the name
  only for `KeyBy::CodeIdentity` (the signature seals the `Info.plist`). For `KeyBy::Executable` (ad hoc, unsigned,
  Windows, Linux) anyone can write the `Info.plist` and choose the file name, so the name is the executable's file name,
  ALWAYS shown with its folder path and its signer fact ("not signed", "signed only on this Mac", or "signed by
  {signer}"), and every surface marks it unverified (§ 10). Why: `~/tmp/Claude.app` must not read as "Claude".
- **What the label says per identity** (`AgentView`, G3 fills it, G6b renders it; one row per case, no builder
  improvises):
  - `CodeIdentity` × `App`: the approved strong sentence ("{app}, signed by {signer}. … confirmed this.").
  - `CodeIdentity` × `CommandLine` (a signed CLI, or a signed app started by another process): name from the sealed
    bundle or identifier, plus new copy (lead-approved): "Signed by {signer}, but started by {parent}, so Cmdr can't
    tell who's driving it." No `{runtime}`.
  - `Executable` whose file name is a known runtime (`node`, `python`/`python3`, `bun`, `deno`, `ruby`, `perl`, `sh`,
    `bash`, `zsh`, `fish`; a label choice, never a security decision): the approved weak sentence ("It runs through
    {runtime}, started by {parent}…").
  - Any other `Executable`: new copy (lead-approved): "Cmdr can't confirm who this is. {name} at {folder} is
    {signerFact}, so any program could pose as it." plus "It calls itself “{clientName}”." when present.
- **Dev builds** (`E2E_HONORED`: debug or `playwright-e2e`): the peer counts as our `cmdr` when its executable is the
  running app's sibling `cmdr-cli`, so a dev agent is `cmdr-cli`'s parent as in release. ❌ Never compiled into a
  release build. Why: without it every dev agent is one identity and nothing about grants can be tried.
- **The residual, said plainly** (threat model § 2 gets it in G6a): a program running as the person can borrow a grant
  by posing as its agent (the exec swap, an edited agent config, a real agent run with its own prompt, a replaced
  unsigned binary at a granted path). What it gains is that grant's places and nothing more, which is why weak agents
  start with nothing lent.

### 3. The scope: what an agent may see and touch

- **The rows** (approved, plus tier (b)'s consequence): under "Home folder, drives, shares, and servers", the checkboxes
  Home folder, External drives, Network shares, Saved servers, Phones and devices; under Home folder, the lent folders
  as their own rows: Desktop, Documents, Downloads, "Pictures, Movies, and Music", and "iCloud Drive and cloud storage"
  (macOS; Windows and Linux name their media folders and have no cloud row). Or "Only the folders I pick": a list of
  folders on any volume.
- **Lent** means what Cmdr can reach that a same-user process can't without its own consent prompt: macOS's guarded
  folders (`cmdr_fs::tcc_paths`' per-folder and FileProvider anchors), external and network volumes, saved servers
  (Cmdr's credentials), and phones. The same rows and defaults hold on every OS, for one product; only the store's
  promise differs (§ 7).
- **Every inside place carries its lent class** (`LentClass`): `NotLent` (Home folder outside every lent row, or a
  picked folder outside every lent place), or `Lent(LentPlace)` where `LentPlace` is one lent folder row (Desktop,
  Documents, Downloads, Media, Cloud), `Library` (a picked folder inside the macOS carve-out below), or one volume,
  saved server, or device by its stable id. A picked folder inside a lent place carries that place's class. Why: data
  must not cross from a lent place to ground any same-user process reads (§ 4 rule 8, `leavesLentPlace`). The class goes
  by row and volume identity, the same on every OS.
- **Defaults**: an App-level agent starts with every row ticked, contents on, "Until I remove it". A weak agent starts
  with Home folder ticked, every lent row unticked, contents off, "Until I remove it" (no default short grants).
- **Carved out of the Home folder row on macOS**: `~/Library` and `~/.Trash`, whole. Why: Full Disk Access guards a
  long, undocumented, growing set inside them (`~/.Trash`,
  `Library/{Suggestions,Cookies,HomeKit,Biome, IdentityServices,Daemon Containers}`, `Library/Metadata/CoreSpotlight`,
  `Library/Application Support/{com.apple.TCC, CallHistoryDB,Knowledge}`, and more), well beyond
  `tcc_paths::HOME_RELATIVE_PREFIXES`, and no file task an agent does through Cmdr needs `~/Library` wholesale. A person
  can still pick a folder inside `~/Library` that isn't never grantable; it then counts as lent (`Lent(Library)`), so
  nothing copies out of it unattended. G4a records a no-FDA probe of the list in `docs/notes/agent-access/` with
  `(verified on <macOS>, <method>, <date>)`.
- **No grant, no scope**: a socket caller with no live grant has no `ResolvedScope` at all; every call but
  `request_access` refuses `needsGrant` before the door runs (§ 4). So an agent nobody allowed (or a same-user process
  posing as a new one) reads, lists, and writes nothing through Cmdr (David, 2026-12-20). There's no baseline:
  `ResolvedScope::baseline`, which G1 built, goes in G4a3.
- **Never grantable**, carved out of every scope for listing inside, contents, and both ends of a write: whatever
  `tools/sensitive.rs` classifies (credentials, browser data, message stores including Mail, Messages, and Safari,
  Cmdr's own data dir), and other apps' containers (`~/Library/Containers`, `~/Library/Group Containers`: chat databases
  and private app data no file task needs). A picked folder that is or sits inside one is refused when the person picks
  it. As a write target, the places a program starts from by itself stay refused too (the content gate's `Autostart`,
  whatever the scope).
  - **Names**: a never-grantable item's OWN row still shows in its parent's listing (a repo lists `.git`, `.git` lists
    `config`): any same-user process sees that name, and `sensitive.rs`'s "contents only" meaning stays true. Listing
    INSIDE a never-grantable folder, reading it, and using it as either end of a write refuse `protected`.
  - **A source tree holding a never-grantable item**: an unattended copy leaves it out (M8b1's leave-out) and reports
    it; a move queues (`why: holdsProtected`), since a move that leaves `.git/config` behind would split a repo.
  - **One predicate**: `tools/sensitive.rs::never_grantable(place) -> Option<NeverKind>` (the sensitive classification
    plus the containers) is the only definition. `AppContentGate::write_target` / `write_source` and the host's
    `NeverGrantable` both call it (`write_target` adds `Autostart`; the gates let the containers by, G4a3), with a cell
    that they agree over one corpus.
- **One walk**: the physical place comes from `cmdr_fs::physical_walk::resolve_physical`, the walk the listing gate and
  the local reader's link following share, with the scope as its check, so each place on the way is judged before
  anything opens it, behind the same Full Disk Access gate `list_dir` uses. The request-path step building and the FDA
  gate, today private in `crates/cmdr-agent-tools/src/read/listing/gate.rs`, are lifted into ONE shared function the
  listing gate and the door both call (G4a), and the door's resolved place rides into the call, so `list_dir` and
  `folder_sizes` list the place the door resolved and never walk twice.
- **The walk stops at the scope's edge.** It touches (lstat, open) only names inside the scope or on the way to an
  include root (a picked folder below an outside folder). At the first name that is neither, it stops with `Outside`
  without touching it, so the answer is the same whether that name exists. A link there that would have led back inside
  reads as outside: less access, never an oracle.
- **`ResolvedScope`** (pure data, built per call from the live grant plus the host's current facts): include roots and
  exclude roots, each `{ volume_id, physical path, folding, lent }`, plus `contents` and a host-supplied never-grantable
  predicate. Class rows resolve to the volumes mounted right now, so a drive plugged in later counts at its next call.
  `contains(&PlaceFacts) -> Inside(LentClass) | Outside | Never(kind)`.
- **Folding has one implementation**: `tcc_paths`' private `strip_folded` and `without_data_volume` move to
  `cmdr_fs::name_fold` as the public component-wise comparison (over `fold_name`, with a folding parameter for
  case-sensitive volumes); `tcc_paths` and `cmdr-grants` both call it (G1).
- **A place is inside only on its own volume**: Home folder is a folder on the boot volume, so a share mounted at
  `~/mnt/nas` is a network share, inside only when Network shares is ticked or a picked folder on it holds it.
- **A picked folder binds to its volume's stable identity** from `volume::ids` (the disk or volume UUID through
  `local_volume_id`, the share through `smb_volume_id`, and so on), ❌ never its mount path. Why: a different USB drive
  mounted at the same `/Volumes/X` must not inherit the grant.
- **Recursive readers prune as they descend** (`folder_sizes`, `search`, recursive listings): each folder entered passes
  `contains`, so an exclude root (Documents under a granted Home) or a never-grantable folder is skipped, never summed
  or listed.
- **Scheme volumes** (direct SMB, SFTP, WebDAV, S3, MTP, ADB) aren't canonicalized: links there are the server's, so a
  place is its volume id plus its app path.

### 4. `admit` with grants

`admit(caller, facts: &CallFacts) -> Verdict`, where
`CallFacts { access, reach, pane_inside: Option<bool>, write: Option<WriteJudgement> }`. `Verdict` gains **`PlanFirst`**
(judge this write, then ask again) and **`Queue`**. The `Agent` and `External` arms read only `access`, as today.

For `Socket { standing }`, in order:

0. `GrantRequest` (only `request_access` declares it) → Allow, for every standing: the handshake names no place and
   reveals nothing but the agent's own standing (§ 9). For `Agent` and `External` it refuses `socketOnly`.
1. `NotAllowed` → Refuse `agentNotAllowed`.
2. `Ungranted` → Refuse `needsGrant`. The refusal's facts come from the call's lookup, never from `admit`: `request` is
   `pending` (a request waits for a person), `notRaised` (with `why`: `class`, `records`, or `noIdentity`; § 9), or
   `off` (with `why`: `policy` or `noStore`; § 7, § 11). Every rule below sees only `Granted`.
3. `DevOnly` or `Memory` → Refuse `directModeOff`, as today.
4. `reach` is `Unscoped` → Refuse `unscopedTool`.
5. `reach` is `Pane` and `pane_inside != Some(true)` → Refuse: `paneOutsideGrant` for `Some(false)`, `paneUnknown` for
   `None` (no window, no `PaneStateStore` entry, a walk past its deadline). A navigating pane tool's `pane_inside` also
   covers its destination (§ 5).
6. `ReadContents` → Allow when `Granted { contents: true }`, else Refuse `contentsNotGranted`. (The door already refused
   any input outside the scope.)
7. `LightWrite` with `reach: Pane` (`create_folder_in_pane`, `create_file_in_pane`, `tag_in_pane`) → Allow when what it
   writes by itself is judged inside and `FullyRollbackable` with history on, as rule 8 judges a path tool's; else
   Refuse `needsPerson` (a pane tool has no question to ask with; `create_folder` does). With no name to create, it
   opens a dialog and there's nothing to judge.
8. `LightWrite` or `Sensitive` with `reach: Inputs`, no judgement yet → `PlanFirst`. With a judgement:
   - any place `Never` → Refuse `protected` (with `kind`);
   - any place `Outside` → the plan never ran (below): `Queue` when the verb can queue (copy, move, extract, compress,
     rename, trash), staged as given (§ 6), else (creates, tags) Ask, shown as given;
   - every place inside, `FullyRollbackable`, no place leaves its lent class (a transfer's destination has the same
     `LentClass` as every source, or every source is `NotLent`), no source tree holds a never-grantable item (moves;
     copies leave it out), history on, no journal fault → Allow (unattended);
   - otherwise → `Queue` when the verb can queue, else Ask (`why` names the first failed condition: `leavesLentPlace`,
     `holdsProtected`, `notRollbackable`, `unknown`, `historyOff`, `queueOnly`).
9. `Sensitive` with any other `reach` (settings, quit, eject, indexing, remove a server, open under the cursor) → Ask.
   Never grantable means a grant never runs these; a person still can. (`operations_rollback` is `Unscoped`, so refused
   by rule 4, until G10.) 9b. `LightWrite` with `reach: Nothing` or `Filters` (no tool today; G4a2 built it as Ask) →
   Ask. ⚠️ Spec gap: decide refuse (`unscopedTool`) or a plan. `execute_tool` refuses any `Ask` on a tool with no `ask`
   plan (`needsPerson`), so it can't run unasked; G4a3's "shown as given" path replaces that refusal for creates and
   tags.
10. Everything else (`Read`, `AppState`, `Initiate`, `Propose`, `Session`) → Allow; the door and the `reach` rules keep
    it inside the scope.

**The door refuses any path field outside the scope** (`outsideGrant`, or `protected` for a never-grantable place),
whatever its `Use`, unless the call goes through `PlanFirst`, where the write fields are judged instead. Why: a propose
tool's selector root, a sync's two folders, or a viewer's file outside the scope would otherwise let an agent learn
what's there from the answer. A search scope's include parts are judged; its `!` exclude parts reveal nothing and pass.

**Nothing reads past the edge before a person answers.** When the door's walk says any write field is `Outside` (it
stopped at the edge without touching the name, § 3), the dispatch runs no plan (`plan_path_write` or the crate's
intent), no propose-core check, and no ask-gate plan:

- **Queue** stages the group from the request as given, marked unchecked (§ 6), and answers exactly
  `{ state: "queued", proposalId, why: "outsideGrant" }` whatever is there.
- **Ask** (a create or tag with a place outside the grant) shows the request as given (verb, paths, names as the agent
  wrote them, plus "Cmdr checks this when you say yes", lead-approved), and plans only after the person's yes. With no
  window it refuses as today, before anything is read.
- Why: otherwise `copy ~/Documents/guess.pdf → inside` answers `notFound` when the file is absent and `queued` when it
  exists, a name probe into lent folders through Cmdr's Full Disk Access. After a person's yes, the answer may say
  what's there: a person chose to act on it.

A dry run (`dryRun: true`) of a write with any place outside the scope refuses `outsideGrant` before the plan runs, so
clashes and names outside can't be probed.

The cell that pins all three: a missing and an existing path outside the scope give byte-identical answers, for a read
field, a queued write, an asked create, and a dry run.

### 5. The `reach` column: what a tool can reveal

Every table entry declares `reach` (required, so a new tool can't forget):

- **`Nothing`**: names and touches no place.
- **`Inputs`**: reads and changes only under its declared path fields, which the door checks against the scope.
- **`Pane`**: acts on or reveals a pane; refused unless that pane's folder is inside the scope (rule 5), and its answer
  never names a folder outside. A pane tool that NAVIGATES is judged at its destination too, before it acts, so it never
  moves the person's pane outside and then hides the answer: `nav_back` / `nav_forward` (the history entry it would land
  on), `nav_to_parent` (the parent), `tab` (the tab's folder for switch and new), `select_volume` (by the volume's
  class, or its root for a picked folder on it), and `go_to_latest_download` (its fixed destination `~/Downloads`, a
  lent row). The host computes the destination without touching it (history and tab state are Cmdr's own memory; the
  parent is a path operation) and folds it into `pane_inside`.
- **`Filters`**: names places it wasn't given, and filters every row by the caller's scope itself. Hand-allowlisted in
  ONE list, `EXPECTED_SCOPE_FILTERING_TOOLS`, whose entries are `(name, filter)`: `filter` is `Pending` until the commit
  that implements the tool's filter sets it to that filter's cell name. G4a writes all twelve as `Pending` (behavior for
  socket callers unchanged from today, so G3's and G4a's own `list_volumes` checks still work); each G4b part flips its
  names, with the cell; G6a adds `no_scope_filter_is_pending`, so no grant can exist on `main` while a `Filters` tool is
  unfiltered. A person reads the filter before an entry flips.
- **`Unscoped(reason)`**: can't keep to a scope yet; every socket caller is refused. Hand-allowlisted too. Each one gets
  a follow-up issue to make it scope-aware.

The classification for today's 82 entries (G4a writes it; a name that surprises its builder on reading the handler moves
to `Unscoped` with a reason, never to a looser value):

- **Nothing**: `toggle_hidden`, `switch_pane`, `swap_panes`, `quit`, `set_setting`, `indexing`, `eject`,
  `remove_manual_server`, `open_search_dialog`, `memory_diagnostics`, `cpu_diagnostics`, `tool_details`, `use_tool`,
  `nothing_to_suggest`, `memory_write`, `memory_edit`, `dialog_confirm`, `resolve_conflict`, `queue_move_locked`,
  `connect_to_server`.
- **Inputs**: `nav_to_path`, `dialog` (its file-viewer `path`; opening without one uses the cursor file, so for a socket
  caller the dispatch fills `path` from the focused pane's cursor first and the door judges it like a given one; its
  close never reaches `agent-grant` or `tool-ask`, G6a), `propose_sync`, `list_dir`, `folder_sizes`, `inspect_file`,
  `image_facts`, `folder_importance` (if its answer names nothing beyond its path; else `Unscoped`),
  `propose_rename_plan`, `create_folder`, `create_file`, `tag`; #1993's coming `copy`, `move`, `extract_archive`,
  `trash`, `rename`, `compress`.
- **Pane**: `select_volume`, `nav_to_parent`, `nav_back`, `nav_forward`, `scroll_to`, `move_cursor`,
  `open_under_cursor`, `multi_rename` (no path field; it works on the pane's listing), `select`, `copy`, `move`,
  `initiate_compress`, `initiate_delete`, `initiate_change_attributes`, `initiate_rename`, `create_folder_in_pane`,
  `create_file_in_pane`, `tag_in_pane`, `refresh`, `tab`, `go_to_latest_download`, `list_pane_files`, `sort`, and
  `set_view_mode` (both name a pane; G4a3 moved them here from `Nothing`).
- **Filters**: `search`, `operations_list`, `operations_get`, `operation_status`, `queue`, `list_volumes`, `app_state`,
  `read_resource`, `await`, `connect_volume`, `upgrade_smb_to_direct`, `favorites`.
- **Unscoped**: `compare_folders`, `propose_suggestions`, and `unlock` (they answer past their path fields; G4a3 moved
  them here from `Inputs`), `about_item` (its card names the Library data, repo root, and copy source around its path;
  what gathers it opens the item by path too, see G4b5; opens up in G4c), `ai_search` (runs a search anywhere; `DevOnly`
  refuses it first), `find_copies` and `search_photos` (matches anywhere, unfiltered), `important_folders`,
  `list_suggestions`, `get_suggestion_group` (Cmdr's own sweeps name places anywhere), `propose_server` (it says which
  servers are saved, and rewrites a waiting suggestion by its id; G4a3 moved it here from `Nothing`),
  `operations_rollback` (undoes any operation, writing and naming wherever it touched, until G10).
- **New in G6a**: `request_access` (`reach: Nothing`, `access: GrantRequest`; § 9).

### 6. Unattended writes and the queue

- **The judgement** (`WriteJudgement`): the places' containment and `LentClass` from the door's facts for the write
  fields (the same physical places the door already walked), whether any is `Outside` (then nothing else is filled: no
  plan ran), the intent's `Reversibility` from the plan, whether a source tree holds a never-grantable item (the plan's
  leave-out set), whether the verb can queue, whether history is on (`operationLog.enabled`), and whether grants are in
  queue-only mode. The dispatch builds it; `admit` reads it.
- **Trash isn't a landing** for the lent-class rule: it has no destination field, and the trash a source goes to is on
  its own volume (`~/.Trash` is Full Disk Access guarded; a volume's `.Trashes` is on that lent volume).
- **Allow runs from the judged intent.** The plan's `WriteIntent` rides into the handler as the call's cleared intent:
  after #1993 M8b1 lands, `CallCtx.agreed` becomes `cleared` ("what a person's yes or a grant's check cleared this call
  to run"), and the crate's start path is the same one a yes takes: `ExpectedSources` from the intent, the destination
  held to its `place_identity`, and `requires_rollbackable` set because the verdict was `FullyRollbackable`. A change
  between the judgement and the start refuses (`changedWhileAsking` / `destinationChanged`, M8b1's).
- **Queue** stages one group per call on the spine through a typed core extracted from `propose_in_thread` (the same
  place, name, and snapshot checks the propose tool runs), with `proposer: AiClient` plus the agent (§ 8), and answers
  Ok with a typed queued answer: `{ state: "queued", proposalId, why }`, `why` one of `outsideGrant`, `leavesLentPlace`,
  `holdsProtected`, `notRollbackable` (with the engine's reason), `unknown` (with why), `historyOff`, `queueOnly`. ❌
  Never reported as done. A write the spine can't hold (a destination it refuses, more items than a reviewable group)
  refuses typed (`tooBigToQueue`, or the propose core's own token) instead, but only when every place is inside: an
  outside write is never checked before a person (next bullet).
- **Unchecked groups** (a write with any place `Outside`): staged from the request as given (verb, paths, names,
  policy), `checked: false`, with no snapshot. The only checks before staging are ones that read nothing on disk (the
  schema, the item count against the review cap). The "AI suggestions" row says "Cmdr checks this when you approve"
  (lead-approved). Approval runs the propose core's full checks first, then the start; a failed check shows the person
  why and starts nothing. ❌ Nothing checks, prunes, re-validates, or expires an unchecked group before a person acts on
  it, so its state changes only by a person's hand, and what the agent can learn later (`operation_status` on it) is a
  consequence of that hand.
- **Caps**: at most 16 pending queued groups per agent and 64 overall across every socket agent (`queueFull` past
  either, with `scope: "agent"` or `"all"`), each within the spine's review cap. Why overall: per-agent caps times
  minted keys is unbounded (§ 9).
- **Creates and tags outside a grant ask**, shown as given (§ 4) (the spine carries neither verb; a lone new folder
  isn't worth a review card). Adding `GroupIntent` variants for them is a follow-up if agents hit it.
- **History off means nothing unattended**: no journal, no undo, so every granted write queues (`historyOff`), and
  Settings > AI > Agents says so.
- **A journal fault** (`JournalIncomplete` on an unattended op) switches every grant to queue-only (`queueOnly`) until
  an operation finalizes with a complete journal or Cmdr restarts, with a notice in the window and a security-log line.
  Why: the next op would likely fail the same way (`docs/notes/agent-access/rollbackable-before-start.md`).
- **Halfway**: an unattended op that stops before an irreversible act (#1993 M10a, merged) has its remainder queued as
  one group credited to the agent; `operation_status`'s outcome names it (`queuedAs`). Built in G9a.
- **Removing a grant doesn't stop running operations**: they're rollbackable and in the window's queue to cancel. The
  agent's next call refuses `needsGrant` and raises a request that waits silently (§ 9, `Removed`).

### 7. The grant store

- **macOS release builds: one data protection keychain item holds the whole grant set** (service
  `com.veszelovszki.cmdr.grants`, account `grants-v1-<hash of the data dir>`, access group
  `83H6YAQMNP.com.veszelovszki.cmdr.grants`, accessible after first unlock, this device only, no user interaction). Why
  one item and no signed file: only code carrying our access group can read, write, or delete it (the spike's AMFI
  result), and there is no copy anywhere to replay after a revoke, so the spike's generation counter has nothing to
  guard. The data dir in the account keeps grants per data dir, like the socket's address. Residual: restoring the whole
  keychain database file rolls back every app's secrets at once; out of scope.
- **"Delete all Cmdr data"** (`data_wipe/`) removes the grant store too: the keychain item, or the file and its key.
- **Windows, Linux, and `E2E_HONORED` builds** (debug, `playwright-e2e`): `<data_dir>/agent-grants.json` through
  `cmdr_fs::private_file`, with an HMAC-SHA256 over it under a key in the OS secret store (`crate::secrets`: Windows'
  Credential Manager, Linux's Secret Service, dev's `secrets.json`). The promise is "a grant limits what this agent does
  through Cmdr", and docs never call it tamper-proof (`docs/notes/agent-access/unforgeable-grants-windows-linux.md`).
- **No grant store at all** (grants off: every standing `Ungranted`, no requests, so every agent call refuses
  `needsGrant` with `request: off`, `why: noStore`; one notice per launch in the window and Settings > AI > Agents; a
  security-log line): a macOS build that is neither entitled nor `E2E_HONORED` (a source build, or a local release build
  on a Mac without the Developer ID identity; one with it is entitled, G2b), and a Linux session with no Secret Service
  (headless). Why: on macOS `crate::secrets` is the legacy login keychain there (ACL prompts that hang an unattended
  core, cdhash partitions on self-signed builds), and on headless Linux the key would have to sit beside the file it
  guards. "Never downgrade to the forgeable store" stays true. Since no grant means nothing (§ 3), agents can't use such
  a build at all (Open question 6, resolved: fail closed). Notice copy, lead-approved draft: "Agents can't get access in
  this copy of Cmdr, so their calls won't go through."
- **The backend is chosen by the running code's own entitlements** (`SecCode` for self, its `keychain-access-groups`)
  and the build (`E2E_HONORED`), ❌ never by an error: on macOS, entitled → keychain item; else `E2E_HONORED` → file;
  else none. Why: a fallback on error would let a fault downgrade a release build to the forgeable store.
- **Fail closed**: a MAC that doesn't verify, a parse failure, or a keychain error other than "not found" means no
  grants in effect, one notice in the window ("Cmdr couldn't read what agents may do, so it set that aside. Allow each
  agent again when it asks."), a typed security-log line, and for the file store a timestamped copy kept beside it.
- **Writes**: the in-memory book changes only after the store saved; a save that fails answers the dialog with an error
  and grants nothing.

### 8. Which agent did it

- **The journal** (built, G5a1): a side table `operation_agents (op_id, agent_id, agent_label, verified, client_name)`
  in the operation log (v10), written through the op-log writer around a start. `agent_label` is the OS-proven name;
  `client_name` is the self-declared one, nullable, and every surface shows it as the agent's own claim. Why a side
  table: the engine stays blind to callers (the `Initiator` threads about 27 files; an opaque label doesn't need to),
  and the writer holds a credit that comes before the row, since a queued operation opens its row only when it runs.
  `verified` is a `Strong` identity: the record outlives the key, so a surface reading history has no other way to mark
  a name anyone could have picked.
- **The credit seam**: the crate gains an `OperationCredit` seam (append-only, § "Adding a seam" of the tools plan); its
  write paths make a `Credited` for every start when `CallCtx.agent` is set. The app also keeps an in-memory `AgentOps`
  map (op id to agent id) so "is this op mine?" holds for live ops whatever the journal's timing. Bounded: an entry goes
  when its op settles and the journal row is written, and the map holds at most 1,024 live entries (an op past that is
  credited through the journal only).
- **Proposals**: the agent store's v19 adds `proposer_agent_id`, `proposer_agent_label`, and `proposer_client_name` to
  groups; approval journals the agent beside the proposer's initiator, and "AI suggestions" marks each group "From
  {agent}".
- **The activity view**'s `OutsideClient` source gains the agent's id and OS-proven name beside `client_name` (now the
  claim, filled at last), and a per-agent filter, which Settings' "See what it did" opens.
- **Dialogs an agent opens** (TC4b, G5b): `ToolCtx::stamp` adds a seal, an HMAC under a per-process key over the
  initiator, the agent id, and a fresh random nonce for that dialog; the backend keeps the open nonces, and unsealing
  consumes one, so a seal works once. Write commands unseal it and never read the display field. A missing seal credits
  the person; one that fails to unseal, or whose nonce is spent or unknown, credits `aiClient` with no agent, ❌ never
  `user`. Why the nonce: without it one seal replays on any later write in the process and credits an agent for a
  person's op.

### 9. The request flow

Why so much machinery: any same-user process can mint new `KeyBy::Executable` keys by copying a binary to new paths (the
peer is its own agent when it isn't our `cmdr`), so per-key rules alone let it raise endless dialogs, fill the store,
and starve real agents. The rules below bound each of those by identity class, and every cap refuses new asks, ❌ never
evicts a record.

- **Two identity classes** for every limit below: **strong** (`KeyBy::CodeIdentity` at `App` level) and **weak**
  (everything else). Weak traffic never uses strong's slots or budgets.
- **The first `tools/call`** (or resource read) from an agent with no live grant and no standing denial raises one
  request, if the caps allow: one pending per agent, three pending per class (so pending weak requests never block a
  strong one), and no request while that class's record cap is full (below). The call itself refuses `needsGrant` at
  once (§ 4 rule 2): `request: pending` when a request waits, else `request: notRaised` with `why` (`class` or
  `records`). `initialize` and `tools/list` never raise, and `tools/list` still lists every tool.
- **`request_access`, the one handshake** (no parameters; `reach: Nothing`, `access: GrantRequest`): raises the request
  the same way if none is pending, then waits for the person's answer, bounded by the ask gate's five minutes and the
  client's cancel, and answers Ok with facts only: `{ grant }`, one of `granted` (with `contents`), `declined` (this
  time), `notAllowed`, `pending` (the wait ended unanswered), `notRaised` (with `why`), or `off` (with `why`). A
  `NotAllowed` or `off` agent gets its answer at once and raises nothing. It takes no text from the agent: nothing an
  agent writes reaches the dialog. Why one handshake: the agent can tell its user it's waiting for a person in Cmdr, and
  an agent that knows to wait has one call to wait on instead of retrying refused calls.
- **A pending request lives only while its agent is connected**: it ends 60 seconds after the last connection with that
  key closes, unanswered and unrecorded. Why: a minted key can't park requests that outlive it.
- **Auto-open budget, per class**: the dialog opens by itself (and a notification goes out, G8) for at most one request
  per 10 minutes and three per hour per class. After two "Don't allow"s within an hour in the weak class (with or
  without the box), weak requests stop opening by themselves and stop notifying for 24 hours: they wait silently in
  Settings > AI > Agents' "Waiting for your OK" and the tray row. Strong requests keep the approved flow inside their
  own budget. This budget is the "identity class's rate limits" a declined agent asks again within.
- **Window open, frontend registered, focused, nothing blocking, budget left**: the dialog opens by itself with the
  started-elsewhere guard. A waiting `request_access` answers when the person does, from a lookup made after the wait (§
  1).
- **Otherwise**: the request queues and G8 announces it (inside the budget). When the main window gains focus with a
  request pending, nothing blocking, and budget left, the dialog opens then, agent-raised (guarded: a focusing click is
  exactly the risky moment).
- **Answers**: "Allow" stores the grant. "Don't allow" with "Don't ask again for this app" unticked ends the request and
  stores nothing: the agent's next call raises a new request, which opens by itself only inside the class budget above
  (the decline still counts toward the weak pause). "Don't allow" with the box ticked stores `NotAllowed`, sticky until
  the person deletes it in Settings > AI > Agents. While the box is ticked, "Allow" is disabled, so the box can't ride
  along with a grant. Closing the dialog leaves the request pending. One request shows in one place at a time (the main
  window, or Settings' "Review…").
- **A standing denial on a weak agent covers its copies**: the `NotAllowed` record also matches any later weak key whose
  executable has the same file name (folded) or sits in the same folder. Settings' "Not allowed" card says so
  (lead-approved: "Also covers other copies of {name} and programs in {folder}."). Why: a re-downloaded or re-installed
  copy at a new path is the honest re-ask case, and the copy-and-rename case is what the weak class budget stops.
- **Remove and expiry**: both delete the grant. After a person's Remove the record becomes `Removed { since }`, so the
  agent's next request doesn't open by itself or notify: it waits in "Waiting for your OK" (the person just chose to
  remove it; reopening at once is the wear-down a standing denial exists to stop). Expiry asks again normally. `Removed`
  ends when the person answers that agent's next request.
- **Deleting a decision** in Settings > AI > Agents: deleting an allowed app is the Remove above (`Removed`); deleting a
  permanently denied app forgets its `NotAllowed` record, so its next call raises a request normally (G1's `ask_again`).
- **Record caps, refusing never evicting**: at most 64 `Allowed` records (past it the dialog's Allow is disabled with a
  line, lead-approved: "You've allowed 64 agents. Remove one in Settings > AI > Agents first."); at most 256
  `NotAllowed` and `Removed` records together, weak ones at most 192 of them (past it no new request is raised in that
  class; Settings > AI > Agents says so and offers "Clear the not-allowed list", a person's action). Why separate caps:
  denial records a minting process can grow never crowd out a real grant.
- **The answer is validated in the backend**: the request must be open; the key and label come from the request, ❌
  never the frontend; picked folders are canonicalized, bound to their volume's stable id, and refused when never
  grantable; every choice is clamped to policy. Request ids are random (128 bits), never counters. The calling webview
  must be the `main` or `settings` window, and the request must be the one currently shown in that window (G6a).

### 10. The surfaces

- **The grant dialog**: the approved § 2 layout and strings, plus the phones row and the lent sub-rows, with David's
  2026-12-20 changes: the title "{agent} wants access. Allow it?" for every level (`{agent}` is the name § 2 allows: the
  executable's file name for an `Executable` key, with its folder path and signer fact under the identity sentence), the
  buttons "Don't allow" and "Allow", and the checkbox "Don't ask again for this app" under "Don't allow" (unticked by
  default; while ticked, "Allow" is disabled; § 9). The footer names Settings > AI > Agents. "Allow" is the default
  button for every level (a weak agent's lent rows start unticked, so Return grants only what it could reach anyway).
  Agent-raised: guarded, `opensOnItsOwn`. Person-opened (Settings' Review… and Change…): armed at once. With history
  off, a line under "Changes Cmdr can undo happen on their own" says every change waits for an OK until history is back
  on, since that sentence would otherwise promise what can't happen.
- **Settings > AI > Agents** (a page under AI, David 2026-12-20): the approved § 3's contents, with the allowed apps and
  the permanently denied apps each deletable (§ 9, "Deleting a decision"), "Let agents use Cmdr" (`agents.enabled`),
  "Tell me when an agent waits for my OK" (`agents.notifyWhenWaiting`), and a line when history is off. A card's scope
  summary names what's left out ("Home folder without Desktop, Documents, and Downloads"), never only what's in.
- **Onboarding's switch and `cmdr setup`** are #1996's (with the connect buttons); they set `agents.enabled` and nothing
  else.
- **No window**: the tray's dot (a second template image), the rows, and notifications (§ 4 of the approved design). The
  approved strings assume `{agent}` is OS-proven, and the tray row and notification have no identity sentence beside
  them, so a weak agent gets its own variant that marks the name unverified (David approved these drafts as written,
  2026-12-20; G8 builds them). The history-off line isn't needed there: "waits for your OK" stays true when history is
  off.
  - Tray row: "An unverified agent, “{agent}”, wants to work in Cmdr…"
  - Notification title: "An unverified agent wants to work in Cmdr"; body: "“{agent}” in {folder}. Open Cmdr to allow or
    decline."
  - Queued changes from a weak agent: "“{agent}” (unverified) is waiting for your OK".
- **The contents row for a weak agent** adds a help sentence (lead-approved): "This only limits what it reads through
  Cmdr." Why: unticked, it reads as "this agent can't read my files", and in Home it can, with its own I/O.
- **Queued changes** show in "AI suggestions", each group marked "From {agent}", the header worded for any proposer.
- **"Personal use only"** in the dialog's footer, Settings > AI > Agents, and the tray's first row, under the free
  license only, never blocking.

### 11. Managed policy

The five keys (David, 2026-12-20, Open question 3); each only narrows, per the module's rule:

- `DisableAgentAccess` (bool): no agent socket at all; locks `agents.enabled` off.
- `DisableAgentGrants` (bool): no standing grants and no requests; stored grants stay dormant. Since no grant means
  nothing (§ 3), every agent call then refuses `needsGrant` (`request: off`, `why: policy`): the socket stays up so an
  agent learns why, which is all that separates it from `DisableAgentAccess`.
- `DisableAgentGrantContents` (bool): no grant reads contents; the row shows locked off.
- `AllowedAgentGrantPlaces` (string list of row tokens: `home`, `desktop`, `documents`, `downloads`, `media`, `cloud`,
  `externalDrives`, `networkShares`, `savedServers`, `devices`, `pickedFolders`): rows outside it show locked off, and
  live grants are clamped at use.
- `DisableAgentGrantDefaults` (bool): every row starts unticked for every agent.

### 12. Signing and provisioning

- **The app gets three entitlements, in release only**: `com.apple.application-identifier` =
  `83H6YAQMNP.com.veszelovszki.cmdr`, `com.apple.developer.team-identifier` = `83H6YAQMNP`, and
  `keychain-access-groups` = `[83H6YAQMNP.com.veszelovszki.cmdr.grants]`, in a new `Entitlements.release.plist` the
  pipeline's overlay names, with the profile embedded as `Contents/embedded.provisionprofile` through the overlay's
  `files`. A local `pnpm build` applies the same pair when the Developer ID identity is on the Mac (David, 2026-12-20: a
  locally built release uses the real store), else signs "Cmdr Dev" with the empty `Entitlements.plist`; dev and E2E
  builds keep the empty plist too: a bundle with these keys and no profile is killed at launch.
- **`Contents/Helpers/cmdr` gets nothing**: anything that can drive `cmdr` can't read the key. The pipeline asserts it.
- **None of the three is a hardened-runtime hole**; `docs/security.md` § Entitlements says so when it changes.
- **What David does, and when**: § For David.

## Milestones

Waves run in order; milestones in a wave run in parallel, one agent and one worktree each
(`docs/guides/multi-agent-refactors.md`). The lead lands parallel branches one at a time, each rebased on the last.
**NOW** means it doesn't wait for #1993's remaining write tools (M8b2, M8c, M9a, M9b, M10b, M11).

"G4a" below means all of G4a1–G4a3, "G4b" all of G4b1–G4b5, and "G5a" all of G5a1–G5a3, unless a part is named.

- **Wave 1, NOW**: G0 ∥ G1 ∥ G2b ∥ G11 (G0, G1, and G11 landed). G2b's builder runs the local proof too, on David's Mac,
  where Developer ID signing works without a prompt.
- **Wave 2, NOW** (after G1): G2a ∥ G3 ∥ G4a1.
- **Wave 3, NOW** (after G3 and G4a1): G4a2 ∥ G5a1 ∥ G5a2.
- **Wave 4, NOW** (after G4a2; G5a3 and G5b after G5a1): G4a3 ∥ G5a3 ∥ G5b.
- **Wave 5, NOW** (after G4a3 and G5a1; G6a also after G2a): G4b1 ∥ G4b2 ∥ G4b3 ∥ G4b4 ∥ G4b5 ∥ G6a. ⚠️ G6a lands on
  `main` only after every G4b part (its `no_scope_filter_is_pending` cell enforces it).
- **G4c, NOW** (after G4b5): on its own, whenever there's a hand for it. Nothing waits for it, G6a included.
- **Wave 6** (after G6a's contract commit): G6b ∥ G7 (also after G5a3) ∥ G8, NOW; G9a, which WAITS on #1993 M8b1.
- **Wave 7, WAITS**: G9b (after G9a and #1993 M8b2, M8c, M9a, M9b, each as it lands) ∥ G10 (after G9a and #1993 M10b).
- **Wave 8**: G12 (after everything; reuses #1993 M11's E2E harness).

**Hotspot files**: append-only ones (on a rebase conflict keep both sides and regenerate) are `tools/refusal_tokens.rs`,
`apps/desktop/src/lib/intl/messages/en/agents.json`, the crate's host seam lines, and the two migration ladders (the op
log's v10 is G5a1's, the agent store's v19 is G5a2's, and G9a's unchecked-group column takes the next agent-store
number; anything else takes the next number at land time). Contended ones (rebase onto the latest, re-run their cells,
never resolve by taking one side) are `tools/policy.rs`, `tools/registry.rs`, `tools/agent_path.rs`, `mcp/handler.rs`,
`tools/hosted/mod.rs`, and `crates/cmdr-agent-tools/src/ctx.rs`. ⚠️ **`tools/table.rs` in G4a1** touches every entry
(the `reach` line): land it as ONE mechanical commit, rebased last, at a quiet moment; from then on every new entry must
carry `reach` (the build refuses it otherwise), so tell the #1993 builders in flight.

### G0: one switch turns agents on

- **Scope**:
  - A new setting `agents.enabled` (`mcpSettable: false`; default off in release, on in debug builds, as
    `developer.mcpEnabled` defaults today) starts and stops the agent socket in every build. `developer.mcpEnabled`
    keeps only the HTTP door (debug and `playwright-e2e` builds) and stays hidden where `HTTP_DOOR` is false, so a
    release build shows one switch. Until G7 moves it, that switch sits in Settings > AI > MCP server.
  - Migration, once: a stored `developer.mcpEnabled: true` with no `agents.enabled` sets `agents.enabled: true`, so
    nobody who had agents on loses them.
  - ❌ `CMDR_MCP_ENABLED` is honored only where `E2E_HONORED` holds (both doors there). Today it starts the socket in a
    release build with nobody asked. Why it matters even though `settings.json` is also same-user writable: an
    environment variable can be set for every process at once (`launchctl setenv`), and the codebase already holds
    direct mode to the same rule. Turning agents on or off records the security log's existing MCP on/off event.
  - Agents on means closing the window keeps Cmdr running in the menu bar (the approved switch description): the close
    and exit paths read `mode_on || agents_enabled`, `--background` reads `agents_enabled` as `agents_reach`, and the
    first such close shows background mode's first-close notice (`apps/desktop/src/lib/background/`), so a migrated user
    learns why Cmdr stayed.
  - `DisableAgentAccess` (G11) locks it off, once that key exists; until then this reads no key.
  - **Clarifications (independent review; same scope)**:
    - The environment rule is a pure function with an `e2e_honored` argument, like `direct_mode_from` in
      `tools/policy.rs`, so `a_release_build_ignores_cmdr_mcp_enabled` exercises the release arm from a debug test and
      can fail for the right reason. `E2E_HONORED` (private in `tools/policy.rs`) and `HTTP_DOOR` (`mcp/server.rs`) have
      the same value: make ONE `pub(crate)` constant and have both read it.
    - The close path counts only a STORED `agents.enabled: true` (the person's switch, or the migration's), never the
      debug default and never `CMDR_MCP_ENABLED`. Why: debug builds default the setting on and E2E forces it by
      environment (`scripts/check/checks/e2e-playwright-app.go`, `apps/desktop/scripts/e2e-windows.sh`); counting either
      would change every `pnpm dev` window close and every E2E spec that closes the main window. Cells: a debug default
      with nothing stored quits on close; the env set with nothing stored quits on close; a stored `true` keeps the
      process.
- **Files**: `apps/desktop/src-tauri/src/mcp/config.rs`, `mcp/mod.rs` (split socket and HTTP starts), `commands/mcp.rs`,
  `lib.rs` (setup), `settings/loader.rs`, `apps/desktop/src/lib/settings/definitions/` (the new entry),
  `background/mod.rs` and `launch.rs`, the settings migration's home (find it from `settings/loader.rs`), docs:
  `mcp/CLAUDE.md` and `DETAILS.md`, `background/CLAUDE.md`, `docs/security.md` § The agent socket,
  `docs/tooling/mcp.md`.
- **Landmines**: `start_mcp_server` starts both doors today and `rebind_interactive` serves the settings window's
  toggle: keep "bind new before stop" for HTTP. A release build with `CMDR_MCP_ENABLED=1` must come up with no socket.
  `agents_reach` feeds `background::init` at the end of setup: read the new setting there.
- **Test plan** (red first): `a_release_build_ignores_cmdr_mcp_enabled` (the env is set, `E2E_HONORED` false, nothing
  starts); the migration cells (old key on, both set, neither); the socket follows `agents.enabled` with the HTTP door
  off; closing the window with agents on and background mode off keeps the process (`keeps_process` cell) and spends the
  first-close notice; the settings registry hides `developer.mcpEnabled` without `HTTP_DOOR` (a vitest cell on the
  registry's visibility rule).
- **DONE**: in the dev app (`pnpm dev --worktree <slug>`), `agents.enabled` off: `target/debug/cmdr-cli mcp`, pointed at
  the worktree's data dir (`docs/tooling/instance-isolation.md`), answers `notListening`; on: it lists tools; closing
  the window with agents on leaves the menu bar item; docs updated.
- **Depends on**: nothing. NOW.

### G1: `cmdr-grants`, the vocabulary and the rules

- **Scope**: a new Tauri-free, I/O-free crate `crates/cmdr-grants/` per `docs/guides/adding-a-crate.md` (steps 1–4, 6,
  8; 5 and 7 don't apply: neither the demo nor a fuzz target links it; re-check if that changes):
  - `identity.rs`: `IdentityLevel` (a copy of the app's enum with the same tokens; G3 replaces the app's with this one,
    since G3 edits every file that names it), `AgentKey`, `KeyBy`, `IdentityClass` (strong, weak; § 9), `AgentId::of`,
    `AgentLabel` (name, name source, folder path, signer fact, runtime, parent, client name: display only), and
    `AgentRef` (id, OS-proven name, client name), the plain value attribution carries.
  - `places.rs`: `GrantPlaces` (`Broad(BroadPlaces)` or `Picked(Vec<PickedFolder>)`), `PickedFolder` (its volume's
    stable id from `volume::ids` plus the path on that volume, ❌ never the mount path), `LentFolder` (Desktop,
    Documents, Downloads, Media, Cloud), `LentClass` / `LentPlace` (§ 3), the row tokens policy uses.
  - `grant.rs`: `Grant` (agent id, key, label, places, contents, `Until`, made and changed times), `AgentRecord`
    (`Allowed(Grant)`, `NotAllowed { since, covers }` with the weak copies it covers (§ 9), or `Removed { since }`),
    `GrantSet { version, records }` with serde; at most 64 `Allowed` and 256 `NotAllowed` plus `Removed`, and an insert
    past either cap is refused, ❌ never an eviction.
  - `defaults.rs`: `defaults(level, &GrantLimits)` per § 3.
  - `limits.rs`: `GrantLimits` (the five policy facts) with `clamp` for a choice and for a live grant; only narrows.
  - `scope.rs`: `HostPlaces` (home, the lent folders' physical paths, the macOS carve-outs, the mounted volumes with
    their stable id, class, and folding), `ResolvedScope::for_grant` and `::baseline`, `PlaceFacts`, `contains`
    (returning `Inside(LentClass)`), the lent-class rule as a pure function (`lands_within_lent(sources, destination)`),
    and `NeverGrantable` (a trait the host implements over `sensitive.rs::never_grantable`).
  - `requests.rs`: the pending-request state machine, pure over `(state, event, now)`: one pending per agent, three per
    class, a request ending 60 s after its agent's last connection, the per-class auto-open budget and the weak class's
    24-hour pause, sticky `NotAllowed` and its copy matching, `Removed` (no auto-open), ask-again, expiry, and the
    record caps.
  - `store.rs`: the `GrantStore` trait (`load`, `save`, `promise`), `StoreFault`, `StorePromise` (`CantBeForged`,
    `ResistsCasualEditing`), and an in-memory fake for tests.
- **Also**: lift `tcc_paths`' private `strip_folded` and `without_data_volume` into `cmdr_fs::name_fold` as the public
  component-wise comparison (over `fold_name`, with a folding parameter; `tcc_paths` passes its current behavior and its
  cells stay green), and have `cmdr-grants` depend on `cmdr-fs` for it (§ 3, "Folding has one implementation").
- **Files**: the new crate (`Cargo.toml`, `src/*.rs`, `CLAUDE.md`, `DETAILS.md`); root `Cargo.toml`;
  `crates/cmdr-fs/src/{name_fold,tcc_paths}.rs` (the lift) and `crates/cmdr-fs/DETAILS.md`;
  `scripts/check/checks/index-crate-isolation.go` and `-ceilings.go` (ceilings measured at the end, no headroom);
  `AGENTS.md` § File structure ("grants and scope"); `docs/architecture.md` § Workspace crates.
- **Landmines**: comparisons are component-wise with the volume's folding (case-insensitive APFS, NFC against NFD)
  through the lifted function, ❌ never a third folding implementation; a root `/a/b` doesn't hold `/a/bc`. The `Data`
  volume prefix (`/System/Volumes/Data`) is the same place as `/`. A class row with no mounted volume contributes
  nothing, never "everything". `AgentId::of` must not change across versions: pin it with a golden. Use the lockfile's
  `blake3` and `serde`; no new external dependency.
- **Test plan** (red first): containment cells (inside, outside, a sibling-prefix name, a case variant, an NFD variant,
  the Data prefix, a mount under home on another volume, a never-grantable name inside a picked folder, a picked folder
  on an external drive, a class row with two drives, a carve-out inside an include, `~/Library` and `~/.Trash` outside
  the Home row and the baseline, a picked folder inside `~/Library` that is `Lent(Library)`); a picked folder on drive A
  doesn't hold the same path on drive B mounted at the same mount point; `LentClass` per place and `lands_within_lent`
  (Documents → Documents yes, Documents → `~/x` no, Home → Documents yes, drive A → drive B no); baseline cells;
  defaults per level; every `clamp` narrows and never widens (property test over random choices); `GrantSet` round trip
  and a newer `version` refused; the 65th `Allowed` and the 257th denial record refused, no record evicted; the state
  machine (one pending per agent, three per class with weak never taking a strong slot, a request ending 60 s after the
  last connection, the auto-open budget per class, the weak pause after two denials in an hour, sticky `NotAllowed`
  matching a copy by file name and by folder and not an unrelated weak key, `Removed` not auto-opening, ask-again,
  expiry at its instant); `AgentId::of` golden, plus cells pinning the canonical encoding's field order and every level
  token.
- **DONE**: crate green, `pnpm check index-crate-isolation module-cycles workspace-member-coverage` green, docs name it.
  The live dev-app check is G3's (nothing here runs in the app yet).
- **Built** (2026-12-20, branch `worktree-agent-a9d8449da724b752d`): the crate as scoped, plus the `name_fold` lift
  (`Folding`, `strip_folded`, `without_data_volume`). `ResolvedScope` has one extra method, `leads_inside` (the walk's
  "on the way to an include root", § 3). Corrections to the plan, each in the crate's `DETAILS.md`:
  - `GrantLimits` holds four facts, not five: `DisableAgentAccess` is the socket's switch, not a limit on a grant.
  - Denial slots: weak agents may hold at most 192 of the 256, so minted weak keys can't fill the store and block a
    strong agent's "Don't allow" (§ 9's "weak never uses strong's slots" needs it).
  - `Grant` carries no `agent_id` field; the id is `AgentId::of(&key)`. `HomeRow::{Off, On { lent }}` makes "a lent
    folder without Home" unrepresentable. `HostPlaces` has a separate `BootVolume`.
  - A never-grantable name reports `Never` wherever it is, inside or outside the scope.
  - The scope's rule is "the deepest root decides, an exclude wins a tie", which is how the Cloud anchors inside the
    `~/Library` carve-out stay reachable. `Unknown` may hold a grant with the weak defaults (Open question 4, decided
    (a)).
  - Review round (2026-12-20): scope inputs are a validated `PhysicalPath` and `HostPlaces::new` refuses host slips that
    widen a scope; defaults key on `IdentityClass` (a Windows Authenticode app is weak); `fold_name` is the one
    protected-name folding (`ſ`, `ß`, `ς`, HFS+-ignored code points) and the sensitive gate calls it; `for_agent`
    replaces a public `for_grant`.
  - Surface ceiling: 66 root promises, no module (vocabulary the grant book, `admit`, and the stores all name).
  - Superseded by David's 2026-12-20 decisions: `ResolvedScope::baseline` and its cells go in G4a3 (no grant means
    nothing), and `Answer::DontAllow` splits into a decline and a standing denial in G6a.
- **Depends on**: nothing. NOW.

### G2a: the grant store

- **Scope**: `apps/desktop/src-tauri/src/grants/store/`:
  - `keychain_group.rs` (macOS): § 7's item through `security-framework` (`PasswordOptions::new_generic_password`,
    `use_protected_keychain`, `set_access_group`; turn on the crate's `OSX_10_15` feature in
    `apps/desktop/src-tauri/Cargo.toml`). Not found is `Ok(None)`; `-34018` is `MissingEntitlement`; anything else
    `Unreadable`. G2b's probe ran exactly these calls plus `set_access_control` with
    `AccessibleAfterFirstUnlockThisDeviceOnly` (no flags) for § 7's "after first unlock, this device only": add, read,
    update, and delete all pass with one `PasswordOptions` shape (`unforgeable-grants-macos.md` § Closing the untested
    half).
  - `file.rs`: § 7's file, its HMAC key through `crate::secrets` (name `agent-grants-key`, made on first save).
  - `select.rs`: a pure `select(facts) -> Backend` (`Keychain`, `File`, or `None(reason)`) over injected facts, plus the
    reader of the real facts. macOS: our group in the running code's own `keychain-access-groups` (`SecCode::for_self`,
    signing information) → `Keychain`; else `E2E_HONORED` → `File`; else `None`. Windows → `File`. Linux: a Secret
    Service answers → `File`; else `None` (§ 7).
  - `None` means grants off with the § 7 notice once per launch and a security-log line; G6a's book treats it as an
    empty store that refuses every save.
  - Fail closed per § 7: the notice through `security_notices` (it already carries once-per-launch security notices), a
    `SecurityEvent::AgentGrantsSetAside { reason }` (typed tokens, no paths), the kept copy.
  - The item's account carries a hash of the data dir (§ 7), and `data_wipe/` removes the store.
- **Files**: `grants/store/*`, `grants/mod.rs` (just `pub(crate) mod store` for now), `security_log/` (the event),
  `data_wipe/`, `apps/desktop/src-tauri/Cargo.toml`, docs: `grants/CLAUDE.md` + `DETAILS.md` (new), `docs/security.md` §
  Files only the user can open (the file) and § The agent socket (the promise per OS).
- **Landmines**: the data protection keychain never prompts (G2b saw none). `PasswordOptions` can't set
  `kSecUseAuthenticationUI` (its `push_query` is crate-private in 3.7.0), so "no interaction" means no access-control
  flags on the item, or raw `SecItem*` calls through `security-framework-sys` if a builder wants the key too; ❌ never
  touch the legacy keychain here (its ACL prompt hangs an unattended core: `unforgeable-grants-macos.md` § Gotchas). A
  dev build must never reach the keychain item (it can't: no entitlement; `CMDR_SECRET_STORE=file` keeps `secrets` off
  the keychain too). ❌ A macOS build that isn't entitled and isn't `E2E_HONORED` never writes `agent-grants.json` and
  never calls `crate::secrets` for the key (that's the legacy keychain there). Windows and Linux compile the file store
  only. A full set (64 `Allowed` plus 256 denial records) must fit the item: the signed proof round-trips one.
- **Test plan** (red first): file store round trip; a flipped byte, a swapped MAC, a truncated file, and a missing key
  each load as `StoreFault` and keep a copy; a save that fails leaves the old file; the selection cells over injected
  facts (macOS with the group: keychain; macOS without it, `E2E_HONORED`: file; macOS without it, not `E2E_HONORED`:
  none; an error reading the entitlements: never keychain-by-fallback, logged; Linux with and without a Secret Service);
  the keychain store's pure parts (the query it builds, the status-to-fault map) as cells. A test binary can't carry the
  profile, so the store's real keychain calls are proven by G2b's probe (the same calls in a scratch bundle signed with
  the profile) and by G12's signed check.
- **DONE**: the dev app loads an empty store at launch with no notice; with garbage written into its
  `agent-grants.json`, the next launch shows the notice once, logs the security event, and keeps the copy; "Delete all
  Cmdr data" removes the file and its key. (A grant surviving a restart is G6a's live check: nothing makes one yet.)
- **Depends on**: G1. NOW.

### G2b: signing for the keychain group

- **Scope**:
  - Copy the profile to `apps/desktop/src-tauri/macos/embedded.provisionprofile` and commit it (it ships inside every
    app, so it's public by nature).
  - `apps/desktop/src-tauri/Entitlements.release.plist` with § 12's three keys.
  - The release pipeline's overlay (the step that writes `files` before `tauri bundle`): `entitlements` points at the
    release plist, and `files` gains `embedded.provisionprofile`.
  - Assertions after the bundle step, failing the release (never the users): the app's entitlements hold exactly the
    three keys; `Contents/Helpers/cmdr` has none; the profile's `DeveloperCertificates` contain the signing certificate
    (by SHA-1); the profile expires more than 180 days out.
  - The local proof, run by the builder on David's Mac, where Developer ID signing works without a prompt
    (`docs/guides/apple-signing-and-notarization.md` § "Notarizing a local build", with the overlay applied by hand). If
    a release build can't run beside David's Cmdr, the builder may quit his Cmdr for about ten minutes and must start it
    again after: a Developer ID-signed, notarized, stapled bundle launches; `codesign -d --entitlements -` shows the
    keys; a throwaway probe bundle (scratchpad, never committed) signed with our App ID and the profile adds, reads,
    updates, and deletes an item in the group, a full set (64 `Allowed` plus 256 denial records) included; the spike's
    `kc-evil` and ad hoc probes claiming the group are killed at launch (exit 137); the signed build's designated
    requirement is unchanged by the keys (`codesign -d -r-` against the shipped app), so Full Disk Access and the legacy
    keychain's saved-server passwords, both pinned to it, carry over; launched from a scratch folder with a scratch data
    dir, it lists a protected folder and reads a saved password. ❌ Never replace `/Applications/Cmdr.app` for the
    proof.
- **Files**: `.github/workflows/release-pipeline.yml`, the new plist and profile, `docs/security.md` § Entitlements
  (rewritten: three keys, none a hole), `docs/guides/releasing.md` (the profile and its renewal duty),
  `docs/guides/apple-signing-and-notarization.md` (the profile), `docs/threat-model.md` § 6 and § 11.
- **Landmines**: ❌ never add the keys to `Entitlements.plist`: `tauri.macos.conf.json` points every macOS build at it,
  and a local or E2E bundle with them and no profile dies at launch. The AI binaries must be signed before a local
  notarization (the guide's ❗). The probe's bundle id must match the profile's App ID. Signing needs no click (David,
  2026-12-20); if `codesign` ever prompts for the Developer ID key anyway, stop and report rather than wait.
- **Test plan**: the pipeline assertions run on a dry tag build or the next release; the local proof's steps above, each
  result written into `docs/notes/agent-access/unforgeable-grants-macos.md` § "Closing the untested half" with
  `(verified on <macOS>, <method>, <date>)`.
- **DONE**: the proof run and recorded, the pipeline change landed, the docs say what ships. The first release carrying
  it is David's normal approval (§ For David).
- **Built** (2026-12-20): the pipeline half, `scripts/macos-entitlements` (the assertions, plus repo tests holding the
  plists and the overlay to the spec), and the proof (`unforgeable-grants-macos.md` § Closing the untested half; David's
  Cmdr ran beside it and was never quit). Where the build differs from the scope above: the assertions run after the
  signing material is removed (still before the upload, and stdlib-only Go); the proof's release build was aarch64 only,
  without the Finder extension; "lists a protected folder" is the app's own Full Disk Access probe reading
  `~/Library/Safari/History.db`, and "reads a saved password" is a probe pair across the requirement the ACL pins (the
  person's real saved passwords weren't touched). Added by David: a local `pnpm build` signs like a release when the
  Developer ID identity is on the Mac (Open question 6, § 12).
- **Hardened for the first release** (2026-12-20): a pipeline-shaped, notarized x86_64 build launched on Catalina
  10.15.8, the probe's group round trip passed there, and a published 0.64.0 updated into it with the shipped install
  code and relaunched (`docs/notes/2026-12-20-g2b-catalina-and-update-proof.md`). Every `sign` job now launches the
  archive it uploads (`scripts/macos-launch-check/CLAUDE.md`), warns 180 days before the certificate expires, and the
  updater replaces a same-length profile (it didn't). Apple's expiry rules: `docs/security.md` § When the certificate or
  the profile expires.
- **Depends on**: nothing. NOW. (G12 repeats the proof with the real app's store.)

### G3: the socket caller

- **Scope**:
  - Replace the app's `IdentityLevel` with `cmdr_grants::IdentityLevel` (same tokens) in `mcp/socket/peer.rs`,
    `platform/signing.rs`, `platform/macos.rs`, `platform/linux.rs`, `platform/windows/peer.rs`, and update `peer.rs`'s
    doc on `Unknown` to Open question 4's answer.
  - `mcp/socket/peer.rs`: `PeerIdentity` gives an `AgentKey` and an `AgentLabel` (§ 2) on each OS arm. macOS: for a
    `CodeIdentity` key, the enclosing `.app`'s `CFBundleDisplayName` or `CFBundleName` (sealed by the signature), else
    the identifier; for an `Executable` key, ❌ never the `Info.plist`: the file name, its folder, and the signer fact.
    The leaf certificate's organization for a signer; one more parent hop (the agent's own parent, a label) for "started
    by {parent}". Windows: the file description only when Authenticode-signed, else the exe name, plus folder and
    signer. Linux: the exe name and folder. `AgentView`'s case per § 2's table.
  - The peer's euid check at accept (§ 1): `getpeereid` equal to ours on macOS and Linux, else close.
  - The dev sibling rule (§ 2) as a pure function with an `e2e_honored` argument (like `direct_mode_from`), fed the one
    shared `E2E_HONORED` constant, so a debug test covers the release arm.
  - `mcp/socket/mod.rs::serve_connection` passes an `Arc<SocketPeer>` into `Door::Socket(peer)`.
  - `mcp/handler.rs`: per call, the client's name from `context.peer.peer_info()` (`client_info.name`), the standing
    from `grants::lookup` (returns `Ungranted` for everyone until G6a wires the book), and
    `ToolCtx::for_socket(lookup, cancel)` (§ 1).
  - `tools/policy.rs`: `Caller::Socket { standing }`, `Standing`, `ToolCtx.agent`; `admit`'s `Socket` arms equal
    `External { direct: false }`'s for now (no behavior change in G3). Every match on `Caller::External` (18 files)
    handles `Socket`; `execute_tool`'s "Meta isn't a tool to an outside client" check covers it.
  - `CallCtx.agent: Option<AgentRef>`, filled in `tools/hosted/mod.rs::call_ctx` (the crate gains the `cmdr-grants`
    dependency here, so G4a and G5a, which both read it, don't race for `ctx.rs`).
  - `scripts/mcp-call.sh --socket`: drives the dev app through `target/debug/cmdr-cli mcp` with the worktree's data dir,
    building `cmdr-cli` if missing, so every later DONE runs as an agent would.
  - The connect log line adds `agent_id` in the clear.
- **Files**: `mcp/socket/{peer,mod}.rs`, `mcp/socket/platform/{signing,macos,linux,windows/*}.rs`, `mcp/handler.rs`,
  `tools/policy.rs`, `tools/registry.rs`, `tools/hosted/mod.rs` (`call_ctx`), the 18 `Caller::External` files,
  `grants/lookup.rs` (new), `apps/desktop/src-tauri/Cargo.toml` (the `cmdr-grants` dependency),
  `crates/cmdr-agent-tools/{Cargo.toml,src/ctx.rs}`, `scripts/mcp-call.sh`, docs: `mcp/CLAUDE.md` + `DETAILS.md`,
  `tools/DETAILS.md` § Who's calling. Run `pnpm check index-crate-isolation module-cycles` for the new dependency.
- **Landmines**: the identity is the one from accept, ❌ never re-read by pid. The 33 `ToolCtx { … }` literals gain
  `agent: None`. `IdentityLevel::App` keeps its `allow(dead_code)` on Linux. The sibling rule must not reach a
  `playwright-e2e` build's signed bundle path in a way that widens anything there beyond dev.
- **Test plan** (red first): key cells per arm over injected facts (a trusted signature is `CodeIdentity`; ad hoc is
  `Executable`; the level is in the key; the client name never is); label cells (an ad hoc bundle whose `Info.plist`
  says "Claude" shows its file name, folder, and "signed only on this Mac"; a signed bundle shows its bundle name; each
  of § 2's four `AgentView` cases); a peer with another euid is closed; the sibling rule's pure function with
  `e2e_honored: false` never matches; a socket integration cell (`mcp/socket/tests.rs`) with an injected identity
  reaches `ToolCtx.agent` on every call of a connection; a pin that every `Socket` cell of `admit` equals the
  `External { direct: false }` cell.
- **DONE**: `scripts/mcp-call.sh --socket list_volumes` works on the dev app; the log names the agent with its id and
  `level=commandLine`; the same call from a `python3` subprocess logs a different id.
- **Depends on**: G1. NOW.

### G4a1: the `reach` column

- **Scope**:
  - `reach:` in `mcp_tools!` (required), `Reach`, the generated `tool_reach`, and § 5's classification in
    `tools/table.rs`, as ONE mechanical commit (see Hotspot files).
  - The one `Filters` allowlist, `EXPECTED_SCOPE_FILTERING_TOOLS`, with all twelve names as `(name, Pending)` (§ 5), and
    the `Unscoped` allowlist with a reason per name.
  - Nothing reads `reach` yet: behavior is unchanged for every caller.
- **Files**: `tools/table.rs`, the `mcp_tools!` macro's home, `tools/tests/tool_registry_tests/` (the allowlists),
  `tools/CLAUDE.md` (the `reach` must-know) + `DETAILS.md`.
- **Landmines**: a name that surprises its builder on reading the handler moves to `Unscoped` with a reason, ❌ never to
  a looser value. Tell the #1993 builders in flight that every new entry now needs `reach`.
- **Test plan** (red first): `every_entry_declares_reach` (the macro refuses an entry without it),
  `each_scope_filtering_tool_is_exactly_its_allowlist`, `each_unscoped_tool_is_exactly_its_allowlist`; the tools-list
  fixture unchanged (`reach` isn't wire).
- **DONE**: cells green; `pnpm check --fast` green; no behavior change on the dev app.
- **Depends on**: nothing in code; scheduled after G1 so the table commit lands at a quiet moment. NOW.

### G4a2: `admit` over call facts

- **Scope**:
  - `admit(caller, &CallFacts) -> Verdict` with the full § 4 table, `CallFacts::access_only(access)` for every caller
    that has only an access (Ask Cmdr, the HTTP door, today's call sites), and `Verdict::PlanFirst` and
    `Verdict::Queue`.
  - Every call site moves to the new signature: `tools/registry.rs` (`execute_tool`), `tools/mod.rs`, `tools/meta.rs`,
    `tools/actions/multi_rename.rs` (which decides `ReadContents` inside its handler and matches `Allow | Ask`
    exhaustively: give the new verdicts an explicit arm that refuses), and `agent/tool_gate.rs` (both uses). Ask Cmdr's
    `tool_gate` never sees `PlanFirst` or `Queue`: pin it.
  - The full `Socket` table lives in a private `admit_socket(standing, &CallFacts)`, cell-tested here, but `admit` keeps
    routing `Socket` to the `External { direct: false }` arm (G3's pin stays green) until G4a3 supplies the facts and
    flips the route in one commit. Why: with no facts yet, `pane_inside` is `None`, and rule 5 would refuse every `Pane`
    tool for socket callers.
  - `Access::GrantRequest` (rule 0; no tool declares it until G6a's `request_access`): Ask Cmdr's `tool_gate` and the
    HTTP door refuse it (`socketOnly`).
  - Refusal tokens: `needsGrant`, `socketOnly`, `outsideGrant`, `paneOutsideGrant`, `paneUnknown`, `contentsNotGranted`,
    `unscopedTool`, `agentNotAllowed`.
- **Files**: `tools/{policy,registry,mod,meta,refusal_tokens}.rs`, `tools/actions/multi_rename.rs`,
  `agent/tool_gate.rs`, docs: `tools/DETAILS.md` § The rule.
- **Landmines**: Ask Cmdr's and the HTTP door's cells stay byte-identical (they go through `access_only`).
- **Test plan** (red first): `admit` cells for every standing × access × reach × judgement (pure, over constructed
  facts, including `Ungranted` refusing `needsGrant` and `NotAllowed` refusing `agentNotAllowed` for every access but
  `GrantRequest`, `GrantRequest` allowed for every socket standing and refused for `Agent` and `External`,
  `pane_inside: None` refusing `paneUnknown`, and a `leavesLentPlace` judgement queuing); the existing `Agent` and
  `External` cells unchanged; `tool_gate` never receives the new verdicts.
- **DONE**: cells green; the dev app behaves as before over `--socket` (`scripts/mcp-call.sh --socket list_volumes`).
- **Depends on**: G3, G4a1. NOW.

### G4a3: the door and the pane check

- **Scope**:
  - **The shared walk**: lift the request-path step building and the FDA gate out of
    `crates/cmdr-agent-tools/src/read/listing/gate.rs` into ONE function the listing gate and the door both call (§ 3,
    "One walk"); the listing gate's cells stay green. The walk takes the scope as its check and stops at the edge
    without touching the next name (§ 3).
  - **The door**: for a `Granted` socket caller (only `Granted` gets past `admit`'s rules 1–2), every path field gets
    its physical place through the shared walk (scheme paths as they are; the registry's volume), the never-grantable
    check (`sensitive.rs::never_grantable`, made the one predicate here, with `AppContentGate::write_target` /
    `write_source` calling it and the corpus agreement cell), and `ResolvedScope::contains`. A field outside refuses
    `outsideGrant` (facts `field`, `path` as given) and `Never` refuses `protected` with `kind`, for every `Use`, unless
    the call goes `PlanFirst` (§ 4): then its write fields are recorded as door facts for the judgement. The resolved
    place rides into `CallCtx` so `list_dir` and `folder_sizes` list it without a second walk.
  - **The pane check** for `reach: Pane`: the target pane (the `pane` param, else the focused one) and its folder from
    `ui_state::PaneStateStore`, judged physically; for navigating pane tools, the destination too (§ 5); `None` when any
    fact is missing. `dialog`'s file-viewer open without `path` takes the focused pane's cursor file first (§ 5). ⚠️
    `copy`, `move`, and `compress` also write into the OTHER pane's folder, which a one-pane check doesn't judge:
    require both panes inside for these three, or record why a person's yes covers it (afterwards `operation_status` and
    a `pendingConflict` block name destination paths and clashing names there). `tab`'s `reopen`, `close`, and
    `close_others` navigate too (they land on a closed or neighbouring tab's folder): judge that destination as well.
  - **`PlanFirst` for `LightWrite` + `Inputs`** (the crate's creates and tags): extend
    `crates/cmdr-agent-tools/src/write/intent.rs` as it is (it already plans creates and tags; build on #1993 M8b1's
    shape if it has landed by then). When any write field is `Outside`, no plan runs and the judgement says so (§ 4);
    else run the plan and build the whole `WriteJudgement` (§ 6; queue-only stays `false` until G9a adds the switch),
    ask `admit` again: Allow runs the handler; Ask runs the ask gate, shown as given when a place is outside (§ 4: no
    pre-dialog plan; the ask gate in `tools/ask.rs` gains that path, with its lead-approved line).
  - The dry-run rule (§ 4).
  - The macOS carve-outs of the Home row, with the no-FDA probe of them recorded in `docs/notes/agent-access/` (§ 3).
  - **No baseline** (§ 3, David 2026-12-20): in `cmdr-grants`, delete `ResolvedScope::baseline` and its cells, and make
    `ResolvedScope::for_agent` return `Option<ResolvedScope>`, `None` for every standing but `Granted` (its doc and the
    crate's `DETAILS.md` say so).
  - `CallCtx.scope: Option<Arc<ResolvedScope>>` (`None` for every caller without a grant).
  - **A test-only granted lookup**: a `#[cfg(test)]` constructor that hands `ToolCtx::for_socket` a `Granted` standing
    and a given scope, so cells and G4b's checks run under a grant before G6a can make one. It builds a lookup, never a
    book write, so it doesn't touch the `ByPerson` rule; ❌ never compiled outside tests.
  - `Socket` leaves the `External` arm here, in one commit with these facts in place, for `Granted` only: `Ungranted`
    and `NotAllowed` keep routing to the `External { direct: false }` arm until G6a's flip. Why: no grant can exist
    before G6a's book and dialog, so refusing `needsGrant` from here on would leave every agent on `main` (release
    builds included) unable to do anything until G6a lands.
- **Files**: `tools/{registry,policy,agent_path,ask,sensitive}.rs`, `tools/hosted/mod.rs` (and the content gate's host),
  `grants/scope.rs` (the host's `HostPlaces` and `NeverGrantable`), `crates/cmdr-grants/src/scope.rs` and its
  `DETAILS.md` (no baseline), `crates/cmdr-agent-tools/src/{ctx.rs,write/intent.rs,read/listing/gate.rs}` plus the
  lifted walk's new home in that crate, docs: `tools/DETAILS.md` (§ An agent's path, a new § Scopes),
  `crates/cmdr-agent-tools/DETAILS.md`, `docs/threat-model.md` § 2 residual risk, `docs/security.md` § The agent socket,
  the new note under `docs/notes/agent-access/`.
- **Landmines**: ❌ never `canonicalize` a place the Full Disk Access question guards before the disk-access check: the
  walk runs under the same gate `list_dir` uses (`DiskAccess`, `fda_gate`). The walk has the door's 2 s deadline; past
  it is `pathUnanswered`, never "inside" (and inside the scope only, so the deadline reveals nothing outside).
  `typed_params` gains the scope as a parameter; Ask Cmdr and the HTTP door pass `None` and change nothing (their cells
  stay byte-identical). The `Sensitive + Inputs` routing is pinned by a cell that every such entry names
  `plan_path_write`. A search scope's `!` parts aren't judged (§ 4).
- **Test plan** (red first), under the test-only granted lookup with a Home-row grant and no lent rows unless said: door
  cells over real links on `AppTestDir` (a link out of a granted folder, `..` out, a case variant, a never-grantable
  path, a dangling link whose target is outside, a scheme path, `~/Library/x` and `~/.Trash/x` outside the Home row);
  **the oracle cell**: a missing and an existing path outside the scope give byte-identical answers for a read field, an
  asked create, and a dry run (and the walk never lstat's past the edge, through a counting test hook); the pane check
  (inside runs; outside refuses `paneOutsideGrant`; no `PaneStateStore` entry refuses `paneUnknown`; `nav_back` into an
  outside history entry refuses without moving the pane; `go_to_latest_download` refuses for an agent without
  Downloads); the corpus agreement cell for `never_grantable`; an `an_unscoped_tool_refuses_every_socket_caller` cell; a
  granted create inside runs, outside asks shown as given; `list_dir` walks once (a counting hook); an `Ungranted`
  socket caller still gets today's rule (the pin that G6a's flip replaces).
- **DONE**: through `execute_tool` integration cells under the test-only granted lookup (Home row, no lent rows, no
  contents): `list_dir ~/Documents` refuses `outsideGrant`; `list_dir ~/Documents/nope` gives the same answer; a Home
  folder lists; `create_folder` in a Home folder creates and journals; in `~/Documents` it asks with the request as
  given; `about_item` refuses `contentsNotGranted`; `nav_to_path ~/Documents` refuses. On the dev app, an un-granted
  `scripts/mcp-call.sh --socket list_volumes` behaves as before (no grant can exist live until G6a).
- **Depends on**: G1, G4a2. NOW.
- **Built** (2026-12-23, branch `holiday/1994-grants-door`): as scoped, tests over `tools/grant_rig.rs`; how it works:
  `apps/desktop/src-tauri/src/tools/DETAILS.md` § Scopes. **Still open: a lived-in Mac runs the no-FDA probe**
  (`docs/notes/agent-access/home-row-without-full-disk-access.md`) and the dev-app check of an un-granted `--socket`
  call. Where it differs from the text above:
  - `about_item` refuses `unscopedTool`, not `contentsNotGranted`: rule 4 comes before rule 6. The contents cell uses
    `inspect_file`.
  - **`compare_folders`, `propose_suggestions`, and `unlock` are `Unscoped`** now: the first two go down into folders
    the grant leaves out, and `unlock`'s refusal can name another archive.
  - **Other apps' containers are in the one predicate, but the read and write gates don't act on that kind**, so an
    agent without a grant is refused exactly what it was. For David: whether they should.
  - A create's new name is judged beside its folder (`~` + `Documents`). A write whose `..` steps past the edge refuses
    and asks nobody. A place outside that links lead to is shown in the question.
  - A `volumeId` beside a path has to name the live volume the place is on, else `outsideGrant`.
  - The pane check covers more than § 5 lists: both panes for `initiate_copy`, `initiate_move`, and `initiate_compress`;
    each entry `tag_in_pane`, `create_folder_in_pane`, and `create_file_in_pane` write; every tab a `close` could land
    on; the whole volume for `select_volume`. `tab reopen` and a folder-wide tag rename are `paneUnknown`. The window
    now tells Rust one step of each tab's history (`TabHistory`).
  - `Sensitive` tools over path fields refuse `needsPerson` before anything is looked at, until G9a.
  - A repository's history under `.git`, a backup's snapshots, and a RAR archive with a link beside it that could be a
    later part are outside every grant: what they show can be kept elsewhere. For David: whether a repository wholly
    inside a grant should open.
  - No answer says what a link leads to (`list_dir`, `list_pane_files`, `propose_rename_plan`, `multi_rename`).
- **For later milestones** (found here, not built):
  - **Later**: `compare_folders`, `propose_suggestions`, and `unlock` need a scope before they can leave `Unscoped`.
  - **G6a**: the real lookup reads `grants::scope::read_this_computer`, `AppNeverGrantable::now()`, and
    `ResolvedScope::for_agent` off the main thread, and drops their three `dead_code` allowances. The folder picker has
    to refuse a folder on a mount no volume covers (the scope holds nothing there), and decide what picking `~` itself
    means.
  - **G9a**: judge a rename's new names, and a compress's and an extract's destination name, beside their folder, as
    creates are; and the `sourceVolumeId` / `destinationVolumeId` siblings through the door's volume rule.

### G4b: readers that answer for the scope (five parts)

Every `Filters` tool, plus the `Pane` answers and the content readers, split by reader family so each part is one
builder's work. Each part flips its names in `EXPECTED_SCOPE_FILTERING_TOOLS` from `Pending` to its filter cell in the
commit that implements the filter. Shared rules for every part:

- **Landmines**: the pane check reads the window's mirror (`PaneStateStore`), so a person navigating between the check
  and the act can let one pane tool act on the new folder: a residual the threat model names (it needs the person at the
  window, moving the pane). Recursive readers prune at exclude roots and never-grantable folders as they descend (§ 3).
- **Test plan pattern** (red first): per reader, a fixture scope and a row outside it that must not appear.
- **Live checks**: no grant can exist on the dev app before G6a (which lands after every G4b part), so each part's DONE
  runs as an `execute_tool` integration cell under G4a3's test-only granted lookup, and G6a's DONE repeats one per part
  on the dev app.
- **Depends on**: G4a3 for every part (G4b2 also G5a1). NOW. All five run in parallel; their files are disjoint.

#### G4b1: search

- **Scope**: `search`: the scope becomes the query's include and exclude roots; each hit passes `contains` as a guard; a
  hit the guard drops sets a coverage flag (`someLeftOut`), ❌ never a silently wrong `matchCount`.
- **Files**: `crates/cmdr-agent-tools/src/read/search.rs`, its host seam, docs.
- **DONE**: under a test grant without Documents, `search` for a name that exists only in `~/Documents` finds nothing
  there.
- **As built** (`crates/cmdr-agent-tools/DETAILS.md` § Under a grant), where it differs from the lines above:
  - No `someLeftOut`: a flag that turns on with a match outside says there is one. `coverage.keptToGrant` is there on
    every granted answer and never changes.
  - A granted search answers from the index alone and never walks: how long a walk takes and what it shares with a
    person's search speak of ground outside. The folders inside that the index doesn't cover are listed (`notIndexed`).
  - Folders come without a size, and the size filters match files alone: a folder's total counts what's left out.
  - Folder importance orders the rows as in a person's search (David, 2026-12-25), except that a folder above one left
    out has no score: it counts what's in there too.

#### G4b2: the job tools and `await`

- **Scope**: `operations_list`, `operations_get`, `operation_status`, `queue`: a scoped caller sees only operations
  credited to its own agent (G5a1's `AgentOps` for live ops, the journal's side table for history); another's op is
  `unknownOperation` (or `state: unknown`), ❌ never "not yours", which would confirm it exists. `await`: operation
  conditions own-ops only; the path condition is the door's.
- **Files**: `crates/cmdr-agent-tools/src/jobs/*`, `tools/actions/async_tools.rs`, docs.
- **Test plan**: another agent's op id reads as unknown, byte-identical to an id that never existed.
- **DONE**: under test grants for two agents, `operations_list` shows each only its own creates.
- **Depends on**: G4a3, G5a1.
- **As built** (`crates/cmdr-agent-tools/DETAILS.md` § "Whose operation it is"): `await`'s pane conditions are filtered
  too, since a pane outside answers "does it hold this name". `afterGeneration` refuses under a grant: the counter moves
  with every pane.

#### G4b3: app state and resources

- **Scope**: `app_state`, `read_resource` (the tool AND `mcp/handler.rs`'s `resources/read`, which today bypasses
  `admit`: thread the caller from the handler): `cmdr://state` withholds a pane outside the scope (its path line says
  `outsideGrant`, no file lines, no cursor name) and drops tabs outside; `cmdr://importance` and `cmdr://indexing`
  filter rows; `cmdr://settings` drops path values outside; `cmdr://logs` refuses socket callers;
  `cmdr://dialogs/available`, the dialogs an agent can use, lists neither `agent-grant` nor `tool-ask` for socket
  callers (G6a's rule), while an OPEN one is said by its kind (as built, below). Once G6a flips, an un-granted
  `resources/read` refuses `needsGrant` like any call, so thread the standing, not only the scope.
- **Files**: `tools/read/state.rs`, `tools/resources/*`, `mcp/handler.rs`, docs.
- **DONE**: under a test grant without Documents, with the left pane in `~/Documents`, `cmdr://state` withholds it.
- **As built** (`apps/desktop/src-tauri/src/tools/resources/DETAILS.md` § Under a grant), where it differs:
  - `cmdr://logs` and `cmdr://dialogs/available` change for a caller **with a grant**, not for every socket caller: one
    without gets today's answers until G6a refuses it `needsGrant`.
  - `cmdr://settings` leaves settings out by type (texts and lists), not by looking at the value.
  - The state holds no `generation`, no folder's recursive size, and no volume's space: each counts places outside. No
    `recentErrors` either: that ring is everybody's.
  - **Every open dialog shows by its kind, whoever opened it** (David, 2026-12-25: the agent should know the state of
    the app), `agent-grant` and `tool-ask` included. What it's about shows only where that's the caller's.

#### G4b4: volumes, connections, and favorites

- **Scope**: `list_volumes` (rows for volumes inside the scope only), `connect_volume` and `upgrade_smb_to_direct` (the
  target's class or folder inside the scope, else `outsideGrant`), `favorites` (the list filtered; add and remove
  through the door).
- **Files**: `tools/read/volumes.rs`, `tools/connect.rs`, `tools/actions/favorites.rs`, docs.
- **DONE**: under a test grant of the Home row only, `list_volumes` lists the boot volume only.
- **As built** (`apps/desktop/src-tauri/src/tools/DETAILS.md` § Scopes): a saved server under the ticked servers' row is
  listed and can be connected before it's mounted (`ResolvedScope::covers_unmounted`), or no agent could use one. No row
  says how full a volume is. `favorites` has no list action, so its filter is on the ids it takes.

#### G4b5: pane answers and content readers

- **Scope**:
  - `Pane` answers (`list_pane_files` and the rest): never name a folder outside (rule 5 already refused acting there).
  - Content readers (`about_item`, `inspect_file`, `image_facts`): judge the scope on the file they OPENED (`F_GETPATH`
    on macOS, `GetFinalPathNameByHandle` on Windows, `/proc/self/fd` on Linux), the way `sensitive.rs::resolved_gate`
    judges the resolved place, so a link swapped in after the door's check can't redirect a read.
  - `folder_sizes`' descent prunes exclude roots and never-grantable folders (§ 3).
  - Residual, documented in the threat model: a same-user program racing a rename between the door's walk and the
    `readdir` can make one listing show names from another folder; contents can't follow (the opened-file check).
- **Files**: `tools/read/{pane_listing,inspect/}`, the crate's `about_item` and `folder_sizes`, `tools/hosted/`, docs.
- **Test plan**: a swap between the door's check and the open (a test hook) refuses; `folder_sizes ~` under a grant
  without Documents doesn't count Documents.
- **DONE**: under a test grant without Documents, `folder_sizes ~` reports a total that excludes `~/Documents`.
- **As built** (`apps/desktop/src-tauri/src/tools/DETAILS.md` § Scopes, `crates/cmdr-agent-tools/DETAILS.md` § "The
  index under a grant"), where it differs:
  - Content readers don't ask an opened file where it is; they open it in the folder that was judged, held open, and
    follow no link. That covers a file that isn't there too, which has no handle to ask.
  - **`about_item` stays `Unscoped`** until G4c: Spotlight, code signing, and git open the item by path for themselves,
    so a swapped link would lead them out. Its rows need filtering as well.
  - `folder_sizes` prunes the folders left out, and a never-grantable place where the sum meets it. One deep in a folder
    that's wholly inside is still counted, since the index keeps one total per folder.
  - In a pane sorted by anything but the name, the entries with facts left out come last and no row goes by number. A
    pane with a link in it does the same in every order: a link that leads to a folder stands among the folders.
  - `multi_rename` reads a photo's or a song's fields like a content reader, and has no date for an entry outside.
  - `folder_importance` answers `notShown` for a folder above one left out.

### G4c: `about_item` under a grant

Decided (David, 2026-12-25): it opens up in a step of its own, with only the facts Cmdr reads itself. Until then it
refuses `unscopedTool`.

- **Scope**: for a caller with a grant, `about_item` answers from what Cmdr reads itself: the item's own metadata, read
  off the file opened in the folder that was judged (`Held`, G4b5), and the drive index through the crate's
  `inside::index_reads`. The rows Spotlight, code signing, or git would answer are left out, and nothing asks them. The
  answer says so with one fixed line, the same whatever the item is.
- **Every row that names or counts another place** (the Library data, the repo root, the copy source, a folder's totals)
  passes the scope, or is left out. Its entry then goes from `Unscoped` to `Inputs`.
- **Files**: `crates/cmdr-agent-tools/src/read/about.rs` and its seam, `about/agent_tool.rs` and `about/lookup*`,
  `tools/table.rs`, the reach lists, docs.
- **Test plan**: a folder swapped for a link after the door answers like nothing there; two worlds that differ only
  outside the grant give one answer; a caller without a grant gets what it gets today.
- **Depends on**: G4b5. NOW.

### G5a: which agent did it (three parts)

§ 8, minus the seal. Shared landmines: ❌ the engine learns nothing about agents. ❌ A self-declared name is never
stored or shown as the agent's name.

#### G5a1: the journal side table, the credit seam, and `AgentOps`

✅ Built 2026-12-23. The canonical docs: `crates/cmdr-operation-log/DETAILS.md` and
`apps/desktop/src-tauri/src/grants/DETAILS.md`, both § "Which agent did it". Still open: the DONE line on a running app.

**This part only records.** ❌ It loosens nothing about who may undo what: the unasked rule is G10's.

- **Scope**: `crates/cmdr-operation-log`: migration v10 (`operation_agents`, FK to `operations` with delete cascade: the
  store enforces FKs), the writer message `AttributeOperation`, reads that join the label, a filter by agent id for the
  scoped job reads. The crate's `OperationCredit` seam, called around every start when `CallCtx.agent` is set (every
  write tool and `operations_rollback`, whose reversal is an operation of its own), plus the app's pane `tag_in_pane`
  tool. The app: the seam's answer over the op-log handle, and the bounded `AgentOps` map (§ 8).
- **Files**: `crates/cmdr-operation-log/src/{store,writer,query}*`, its migrations and `DETAILS.md`;
  `crates/cmdr-agent-tools/src/host/operation_credit.rs` (+ the seam lines) and the write paths;
  `tools/hosted/operation_credit.rs`.
- **Landmines**: journaling off (`operationLog.enabled`) means no `operations` row: the attribution then stores nothing,
  quietly. ⚠️ A queued operation has no row yet when its start answers, and a client that disconnects drops its call
  mid-start: a credit made only after the start loses both.
- **Test plan** (red first): migration v9 to v10; a socket caller's create and tag journal its agent; the prune removes
  side rows; `AgentOps` drops an entry on settle and stays within its bound.
- **DONE**: on the dev app, a `--socket` create's journal row carries that agent (read through `operations_get` from the
  HTTP door).
- **Depends on**: G1, G3. NOW.

#### G5a2: proposals carry the agent

- **Scope**: the agent store's v19 (§ 8's three columns), `NewGroup.proposer_agent: Option<AgentRef>`, the propose tools
  filling it from `ToolCtx.agent`, and the bridge crediting the agent after an approved start. "AI suggestions":
  `SuggestedGroupView` gains the proposer and the agent; `SuggestedOpsDialog` marks each group "From {agent}" (with the
  self-declared name as the agent's own claim, and a weak agent's name marked unverified) and words its header for any
  proposer, since "The agent suggested…" assumes the built-in agent (copy lead-approved). Socket agents can propose
  today, so this lands ahead of the queue (G9a).
- **Files**: `crates/cmdr-main-db/src/migrations.rs`, `crates/cmdr-main-db/src/proposals/`, `tools/suggestions/`,
  `tools/propose/`, `agent/suggestion_answers/bridge/`, `commands/agent/suggested_ops.rs`,
  `apps/desktop/src/lib/suggested-ops/`, `en/suggestedOps.json`; docs: `agent/store/CLAUDE.md` + `DETAILS.md`,
  `crates/cmdr-suggested-ops/DETAILS.md`.
- **Landmines**: a store row from before v19 reads as no agent.
- **Test plan** (red first): migration v18 to v19; a proposal by a socket caller stores and reads its agent; the dialog
  marks a socket agent's group and not Ask Cmdr's.
- **DONE**: on the dev app, a `--socket` `propose_suggestions` group shows in "AI suggestions" marked "From" that agent.
- **Depends on**: G3. NOW.

#### G5a3: the activity view

- **Scope**: the activity view's `OutsideClient` source gains the agent's id and OS-proven name beside `client_name`
  (the claim, filled at last), and a per-agent filter, which Settings' "See what it did" opens.
- **Files**: `agent/activity/`, `apps/desktop/src/lib/activity/`, `agent/activity/DETAILS.md`.
- **Test plan** (red first): the activity page lists the name and filters by agent.
- **DONE**: on the dev app, a `--socket` create shows in the activity window from that agent, and the filter shows only
  its rows.
- **Depends on**: G5a1. NOW.

### G5b: TC4b, the sealed stamp

- **Scope**: `typed-core-plan.md` TC4b as written there, with the agent id and a per-dialog nonce in the sealed payload
  (§ 8): `ToolCtx::stamp` adds the seal and records its nonce as open; every write command that takes an initiator gets
  an `_on(engine, sink, …)` seam and unseals, consuming the nonce (missing: `user`; bad, spent, unknown, or from before
  a restart: `aiClient`, no agent); open nonces are bounded (at most 256, oldest dropped, and a dropped one then reads
  as unknown, crediting `aiClient`); the guard keeps reading the display field; the pane writes credit the agent through
  G5a1.
- **Files**: `tools/policy.rs` (`stamp`), `commands/file_system/{write_ops,volume_copy,attributes}.rs`,
  `commands/rename.rs`, `commands/operation_log.rs`, `apps/desktop/src/routes/(main)/mcp-listeners.ts`,
  `apps/desktop/src/lib/ui/started-elsewhere-guard.ts` (docs only), docs: `tools/DETAILS.md` § Who's calling.
- **Landmines**: the key is per process and in memory only; ❌ never logged or sent to the webview except inside a seal.
  The frontend relays the seal opaquely.
- **Test plan** (red first): a forged, an altered, a pre-restart, and a replayed (second use) seal each credit
  `aiClient` with no agent; an intact one credits its agent once; per command, an agent-opened flow credits the agent
  and a person's own credits `user`.
- **DONE**: on the dev app, with the left pane in a folder inside the agent's scope, `--socket` `copy` (the pane tool)
  opens the transfer dialog; a person confirms; the journal and the activity window credit that agent.
- **Depends on**: G5a1. NOW.

### G6a: the book and the request flow

- **Scope**: `apps/desktop/src-tauri/src/grants/`:
  - **First, `cmdr-grants`' request rules** (G1 built them for the old one-button "Don't allow"): `Answer::DontAllow`
    splits into `Answer::Decline` (ends the request, stores no record, still counts toward the weak pause) and
    `Answer::DontAllowForGood` (stores `NotAllowed`, as `DontAllow` does today); `ask_again` stays the delete for a
    `NotAllowed` or `Removed` record. Cells: a declined agent's next call raises a new request; it opens by itself only
    inside the class budget; two declines in an hour pause the weak class whichever kind they were.
  - `book.rs`: the managed `GrantBook` over the store (loaded at setup, before the socket starts), clamped by policy at
    use, expiry checked at lookup, `last_used` kept in memory and saved at most once per 10 minutes.
  - `lookup.rs` (wired for real now): `standing(&key, now)` and `scope(&key, &HostPlaces)` for `mcp` and `tools`.
  - `requests.rs`: § 9 over G1's state machine: raise on the first call, the connection-bound lifetime (the socket's
    connection open and close events feed it), the per-class auto-open budget, open when focused and nothing blocks, the
    wait channel for `request_access` (it answers from a lookup made after its wait, § 1), focus gain shows the oldest
    pending as agent-raised (guarded), announce hooks for G8 (inside the budget).
  - **The flip to "no grant means nothing"** (§ 4 rules 1–2, David 2026-12-20), in one commit with the book live: an
    `Ungranted` or `NotAllowed` socket caller leaves the `External` arm and refuses every call but `request_access`
    (`needsGrant` with its `request` facts from the lookup, or `agentNotAllowed`), resource reads included (G4b3 threads
    the standing). G3's and G4a3's "un-granted keeps today's rule" pins become these cells.
  - **`request_access`** (§ 9): a new table entry, `reach: Nothing`, `access: GrantRequest`, handled app-side in
    `tools/actions/request_access.rs` (it needs `grants::requests`, which the crate can't reach). Its answer is § 9's
    typed `{ grant }`, shaped in that one file.
  - `commands/mod.rs` (IPC) and its child `commands/person.rs`: `ByPerson` lives in the child with a `pub(super)`
    constructor, so only `commands` can build one (Rust can't scope a constructor to a sibling file; ❌ never
    `pub(crate)`); every book writer takes one. Commands: `answer_agent_grant(request_id, answer)` (`answer` is `allow`
    with the choices, `decline`, or `dontAllowForGood`), `list_agents()`, `change_agent_grant(agent_id, choices)`,
    `remove_agent_grant(agent_id)` (deletes an allowed decision), `allow_asking_again(agent_id)` (deletes a permanent
    denial), `review_agent_request(agent_id)`, `clear_not_allowed()`.
  - **The person's door takes the calling window into account.** Every writer command takes Tauri's `Webview` argument
    and refuses unless its label is `main` or `settings`, and `answer_agent_grant` / `change_agent_grant` also refuse
    unless the request or agent is the one currently shown in that window (the backend records where it showed it). Why:
    the viewer and other webviews render untrusted content. This is a narrow exception to `docs/security.md` § "Why
    there's no caller-window authorization guard" (Tauri's capability files don't gate app commands, and Cmdr
    deliberately ships no app ACL manifest), and that section gets a line naming it.
  - **The `dialog` tool can't touch a person's question**: `dialog close` refuses `agent-grant` and `tool-ask` for every
    MCP caller, `cmdr://dialogs/available` omits both for socket callers (G4b3), and the generic `dialog_confirm` path
    refuses `tool-ask`. Why: closing a pending grant dialog leaves it pending, so it reopens on focus (a harassment
    loop), and one agent could close another's request.
  - Events: `agent-grant-requested` (request id, `AgentView`, defaults, locks), `agent-grant-dismissed`,
    `agents-changed`. The contract commit (types, events, IPC stubs) lands FIRST, so G6b, G7, and G8 start from it.
  - `dialog_confirm agent-grant` (`DevOnly`, so refused for every socket caller and absent from release): presses the
    open dialog's Allow in the window, through the frontend like the other `dialog_confirm` types, so the answer still
    arrives through `answer_agent_grant` from `main`; the tool never builds a `ByPerson`. For E2E.
  - The socket door's `initialize` instructions state the facts of grants (until a person allows the agent, every call
    but `request_access` refuses `needsGrant`; `request_access` may wait up to five minutes while a person decides; a
    call outside the places queues or asks; a queued call answers `state: "queued"`; the path tools work with no
    window), separate from the HTTP door's text.
  - Security-log events: made, changed, removed, declined, not allowed, asking again, expired.
  - `DisableAgentGrants` (G11) means no requests and every standing `Ungranted`, so every call refuses `needsGrant`
    (`request: off`, `why: policy`). G2a's `None` backend does the same with `why: noStore`.
  - `mcp/socket/peer.rs`'s module doc: drop "not yet confirmed by David" (Open question 4 is decided).
  - The `no_scope_filter_is_pending` cell (§ 5): this milestone can't land on `main` until every G4b part has.
- **Files**: `grants/{mod,book,lookup,requests,events}.rs`, `grants/commands/{mod,person}.rs`, `ipc.rs` (commands),
  `lib.rs` (managed state), `mcp/handler.rs` (the first-call hook, the instructions), `mcp/socket/{mod,peer}.rs`
  (connection events, the doc line), `crates/cmdr-grants/src/requests.rs` (the split answer),
  `tools/{policy,table,refusal_tokens}.rs` (the flip), `tools/actions/{request_access,dialog,dialog_confirm}.rs`,
  `docs/security.md` (the exception line), `ui_state/dialog_state.rs` (the focus and blocking facts), `security_log/`,
  `scripts/check/checks/` (extend `tools-module-boundary`: `tools` and `mcp` may import `grants::lookup` only), docs:
  `grants/CLAUDE.md` + `DETAILS.md`, `mcp/DETAILS.md`, `tools/DETAILS.md` § The rule, `docs/security.md` § The agent
  socket, and `docs/threat-model.md` § 2 with the residuals: borrowing a grant by posing as its agent (§ 2), a process
  holding macOS Accessibility clicking the dialog like a person, a script in a compromised webview answering it
  (boundary 1's existing residual, now with more at stake), and the store's per-OS promise.
- **Landmines**: a waiting `request_access` holds no lock across the wait; a reload answers it the way `window_reloaded`
  answers a question (`pending`, the request stays pending). The flip changes what every socket agent on `main` can do:
  land it only with the dialog (G6b) and Settings (G7) ready to follow in the same release, or say in the release notes
  that agents wait for the next one. The answer's key comes from the request, ❌ never the payload. Picked folders are
  canonicalized in the backend. The book changes only after the store saved.
- **Test plan** (red first): an un-granted call refuses `needsGrant` at once and raises the request
  (`request: pending`), and a second call raises nothing new; a `NotAllowed` agent's call refuses `agentNotAllowed` and
  raises nothing; `request_access` waits and answers each outcome (allowed, declined, expired, cancelled, the window
  reloaded, `notAllowed` at once, `off` at once), and the call after an Allow runs under the new grant; unfocused queues
  and the handshake keeps waiting; focus gain opens it, guarded; one pending per agent; three per class, weak never
  blocking strong; a request ends 60 s after its agent disconnects; the auto-open budget and the weak pause (counting
  both kinds of decline); a plain decline stores nothing and the next call raises again; "Don't allow for good" sticks
  and its copy matching; ask-again; remove then the next request waits without opening; expiry then the next request
  opens; the record caps refuse and never evict; a payload naming a never-grantable picked folder, a choice wider than
  policy, and a stale request id each refuse; a writer called from a `viewer-*` webview refuses, and from `main` for a
  request shown in `settings` refuses; `dialog close agent-grant` refuses; a removed grant stops the agent at its next
  call while its running op continues; the boundary check fails on a `tools` import of `grants::commands`.
- **DONE**: on the dev app started with `CMDR_MCP_DIRECT_MODE=1`, focused: a `--socket` `list_dir ~` refuses
  `needsGrant` and raises the request; a `--socket` `request_access` waits;
  `scripts/mcp-call.sh dialog_confirm '{"type":"agent-grant"}'` (the HTTP door) allows it with the weak defaults, and
  the handshake answers `granted`; `list_dir ~` now lists; `list_agents` shows the grant, and it survives a restart;
  removing it through the IPC makes the next `--socket` call refuse `needsGrant` and raise a request that waits in
  Settings without opening. One live check per G4b part under that grant (`search`, `operations_list`, `cmdr://state`,
  `list_volumes`, `folder_sizes ~`), each as its part's DONE says. (Ticking a lent row and the two "Don't allow" paths
  are G6b's checks, through the UI.)
- **Depends on**: G2a, G4a3; lands after every G4b part. NOW.

### G6b: the grant dialog

- **Scope**: `apps/desktop/src/lib/agent-grants/`: `AgentGrantDialog.svelte` and its state, listening for
  `agent-grant-requested` and `agent-grant-dismissed`; the approved § 2 layout and strings verbatim except David's
  2026-12-20 changes (§ 10): the title "{agent} wants access. Allow it?" for every level, and the "Don't ask again for
  this app" `Checkbox` under "Don't allow" (unticked on open; ticked disables "Allow"; "Don't allow" sends `decline`
  unticked and `dontAllowForGood` ticked); the footer naming Settings > AI > Agents; the phones row and the lent
  sub-rows (new copy, lead-approved); the identity sentence for each of § 2's four `AgentView` cases, and for an
  `Executable` key its folder path and signer fact under it; the weak contents help sentence (§ 10); Allow disabled with
  its line when 64 agents are allowed (§ 9); `RadioGroup` for the two place modes, `Checkbox` rows, `Select` for until,
  "Add folder…" through the native picker; locked rows with the managed note; the footer's personal-use line (free
  license only, from the licensing store); `isDefault` on "Allow". Agent-raised: `ModalDialog` with `opensOnItsOwn` and
  `startedBy` (the guard: 800 ms of quiet, `keysWait`); person- opened (Review…, Change…): armed. `SOFT_DIALOG_REGISTRY`
  id `agent-grant`, a gallery row. Strings in `en/agents.json` (new namespace: `"agents": true` in
  `scripts/check/checks/desktop-message-key-naming.go`, then `pnpm intl:keys` and
  `node apps/desktop/scripts/sync-locale-keys.ts`).
- **Files**: `apps/desktop/src/lib/agent-grants/*`, `src/lib/ui/dialog-registry.ts`, the gallery, `+page.svelte`
  (mount), `src/lib/intl/messages/en/agents.json`, `src/lib/tauri-commands/` and `bindings.ts` (generated),
  `docs/guides/building-ui.md` first.
- **Landmines**: the agent's self-declared name renders only in its sentence, as a text node; the title's `{agent}` is
  `AgentView.name`. The guard's quiet period starts at open, and ❌ Return before it arms never answers. "Until" offers
  exactly the three approved choices. `{platform, select, …}` strings keep their arms. The history-off line (§ 10) reads
  `operationLog.enabled` live.
- **Test plan** (red first): vitest cells for each level's defaults, each `AgentView` case's sentence (an `Executable`
  key never renders a bundle name, and always renders its path), the title per level, the locks, the personal-use line
  by license, the answer payload per choice (Allow, Don't allow with the box unticked and ticked), the box disabling
  Allow, the guard (a key in the first 800 ms does nothing), the full-list state; an a11y test (`*.a11y.test.ts`); a
  Playwright cell in G12.
- **DONE**: on the dev app, a `--socket` call raises the dialog; a screenshot (`mcp__tauri__webview_screenshot`) shows
  the weak layout with lent rows unticked; Allow with Documents ticked lets `list_dir ~/Documents` through. For a second
  agent, "Don't allow" unticked: its next call raises a new request; for a third, "Don't allow" ticked: its next call
  refuses `agentNotAllowed` and nothing opens.
- **Depends on**: G6a's contract commit. NOW.

### G7: Settings > AI > Agents

- **Scope**: the approved § 3's contents as a page under AI (David, 2026-12-20), ❌ not a top-level section: a
  subsection of the AI section in `settings-registry.ts` (its `subsections`), plus `SettingsContent.svelte`,
  `section-i18n.ts`, and `SPECIAL_SETTINGS_SECTIONS` for the non-registry parts; `TOP_LEVEL_ORDER` doesn't change. "Let
  agents use Cmdr" (moved from Settings > AI > MCP server, where G0 put it); the personal-use line; "Waiting for your
  OK" with Review…; "Allowed" cards (name, Verified / Not verified, last used, "See what it did" opening the activity
  window filtered to the agent, the scope summary, Change…, Remove with no confirmation: deletes the decision); "Not
  allowed" (the permanently denied apps, from the dialog's ticked box) with a delete per row that replaces the approved
  "Ask me again" (`allow_asking_again`; label lead-approved), the weak card's copies line (§ 9), and "Clear the
  not-allowed list" when its cap is full; requests that wait without opening (removed agents, the weak pause) under
  "Waiting for your OK" like any other; "Tell me when an agent waits for my OK"; the empty state; the history-off line
  ("History is off, so every change waits for your OK.", lead-approved); the no-store notice (§ 7). Live on
  `agents-changed`.
- **Files**: `apps/desktop/src/lib/settings/` (definitions, sidebar, content, sections), `en/agents.json` and
  `en/settings.json`, `test/e2e-playwright/settings.spec.ts` (the section list, if it pins subsections), docs:
  `settings/sections/CLAUDE.md` where its checklist applies.
- **Landmines**: Remove and Change… call `grants::commands` (the person's door); ❌ nothing here is MCP-settable. The
  settings window is its own window: the dialog component renders there for Review… and Change…, and one request shows
  in one place at a time. The scope summary names what's left out (§ 10); its composed strings need plural and list care
  (ICU `select` per row, the house list formatting), lead-approved.
- **Test plan** (red first): vitest per state (empty, waiting, allowed weak and strong, not allowed, history off, locked
  by policy); the section list in `settings.spec.ts`; an a11y test.
- **DONE**: on the dev app, the page lists the dev agent after G6b's Allow; Remove makes the next `--socket` call's
  request show under "Waiting for your OK" without opening; "See what it did" shows that agent's creates; a permanently
  denied agent shows under "Not allowed", and deleting it makes its next call raise a request.
- **Depends on**: G6a's contract commit, G5a3 (the activity filter). NOW.

### G8: with no window

- **Scope**: the tray's dot (`icons/tray/menu-bar-attention.png` and `@2x`, a template image derived from the current
  one; David reviews the art later) swapped in with `set_icon_with_as_template` while a request or a queued change
  waits; the rows in the reserved slot, "{agent} wants to work in Cmdr…" (command `agents.reviewRequest`, opening the
  window at the oldest request) and the queued-changes row (command `suggestedOps.show`); the first row "Cmdr – Personal
  use only" under the free license; notifications through a new `notifications::notify` in Rust (the platform arm made
  `pub(crate)`), throttled to one per agent per 30 minutes and three per 30 minutes overall, inside § 9's per-class
  budget (no notification during the weak pause or for a removed agent's request), gated by `agents.notifyWhenWaiting`
  and the OS permission. A weak agent's row and notification use § 10's approved drafts (the name marked unverified).
  The throttle and budget maps are bounded (entries pruned when their window passes, at most 256 agents tracked).
- **Files**: `background/{tray,rows}.rs`, `icons/tray/`, `notifications/{mod,platform}*`, `grants/requests.rs` (the
  announce hooks), the command registry (the new command id), `menu.json` (tray rows), `en/agents.json` (notification
  text), docs: `background/DETAILS.md` § The menu bar item, `notifications/` docs.
- **Landmines**: tray labels are raw `menu.tray.*` keys with no plurals (`background/CLAUDE.md`): add plural support to
  the Rust message lookup, or word the queued-changes row and notification without a count (lead-approved). Clicking a
  macOS notification activates Cmdr: verify it rebuilds the window (`RunEvent::Reopen` or activation); if not, wire it.
  Redraws stay keyed on the menu's shape. Windows and Linux trays show the colored icon: give it a dotted twin, or say
  in `background/DETAILS.md` that those trays rely on the row. When the OS refuses notifications, Settings' switch row
  says so (the existing permission IPC), so a switch that's on never silently does nothing.
- **Test plan** (red first): row-builder cells (no request, one, two agents, a weak agent's unverified variant, queued
  changes, personal vs commercial); throttle cells (per agent, overall, the switch off, the weak pause, a removed
  agent); the maps stay within their bounds; the dot follows the pending count.
- **DONE**: on the dev app with agents on, close the window; a `--socket` call from a new agent shows the dot, the row,
  and one notification; a second call in the same minute sends none; the row opens the window at the dialog.
- **Depends on**: G6a. NOW.

### G9a: unattended writes, the queue, and the halfway remainder

- **Scope**: § 6, for every `Sensitive` + `Inputs` tool:
  - `PlanFirst` in the dispatch: when the door says any write field is `Outside`, run NO plan and build the outside-only
    judgement (§ 4); else run the tool's `ask:` plan (`plan_path_write`, read-only) to get the `WriteIntent` and build
    the full judgement (containment, `LentClass` per place, reversibility, the leave-out set). Ask `admit` again: Allow
    runs the handler with the intent as `CallCtx.cleared` (rename `agreed` to `cleared` in this milestone, across the
    crate and `tools/hosted/`); `Queue` stages the group and answers the typed queued answer; Ask runs the ask gate
    (shown as given when outside, G4a3's path); Refuse refuses.
  - The typed core extracted from `propose_in_thread` (characterize it first with goldens through the tool), with two
    entry points: a `NewGroup` built from a `WriteIntent` (verb from the intent's kind, the placed sources, the
    destination, the policy, `proposer: AiClient`, the agent), and an unchecked `NewGroup` built from the request as
    given (§ 6). One sweep per queued call.
  - Unchecked groups in the agent store (a `checked` column, the next store number at land time), the "AI suggestions"
    row's line for them, and approval running the full checks first.
  - The queued answer shaper in the crate, shared by every write tool.
  - Caps (`queueFull` with `scope: "agent"` / `"all"`, `tooBigToQueue`), history off (`historyOff`), the journal-fault
    switch (`grants::health`, a notice, a security-log line), clearing it on the next complete finalize.
  - The halfway remainder (§ 6; #1993 M10a is merged): after an unattended op settles with items stopped before an
    irreversible act, one queued group for them, credited to the agent, and `operation_status`'s outcome names it
    (`queuedAs`).
  - Refusal tokens `queueFull` and `tooBigToQueue`.
- **Files**: `tools/{registry,policy,ask_plans,refusal_tokens}.rs`, `tools/hosted/mod.rs`,
  `crates/cmdr-agent-tools/src/{ctx.rs,write/*,jobs/status.rs}`, `tools/suggestions/propose.rs` (the extraction),
  `agent/store/` (the column), `apps/desktop/src/lib/suggested-ops/` (the unchecked line), `grants/{queue,health}.rs`,
  the settle hook (`operations_host/terminal_effects.rs`), docs: `tools/DETAILS.md` § The human gate and § Scopes,
  `crates/cmdr-suggested-ops/DETAILS.md`, `agent/store/DETAILS.md`, the crate's `DETAILS.md`.
- **Landmines**: the start runs from `cleared`, ❌ never a re-planned intent; the judgement's places are the door's
  facts for the write fields, and the intent's places must equal them (a cell). A granted run always sets
  `requires_rollbackable`. ❌ No queued call answers like a done one. ❌ An outside write is never planned, checked, or
  staged with anything read from disk before a person acts (the oracle rule, § 4).
- **Test plan** (red first): each condition of § 4 rule 8 flipped one at a time (a place outside, a destination leaving
  its lent class: Documents → `~/x` queues `leavesLentPlace` while Documents → Documents runs; a move whose source holds
  a never-grantable item queues `holdsProtected` while the same copy runs and reports the leave-out; `Not(reason)`,
  `Unknown`, history off, queue-only, a never-grantable source) gives Queue, Ask, or Refuse as the table says; **the
  oracle cell**: a queued write with a missing and with an existing outside source answer byte-identically and the walk
  never touched past the edge; an unchecked group is approved, checked, and refused with its reason in the window, and
  nothing touched it before; the queued group equals the intent; approving it runs and journals the agent; a destination
  swapped for a link between the judgement and the start refuses; both caps; the halfway remainder queues as one group
  named by `queuedAs`; through M8b1's test-only transfer tool and the creates.
- **DONE**: the cells green through M8b1's test-only transfer tool; on the dev app, a granted agent's create runs
  unattended and attributed with history on, asks with history off, and a forced journal fault (a test hook) switches
  grants to queue-only with its notice. No transfer tool is on `tools/list` until M8b2, so the live transfer check is
  G9b's; if M8b2 has landed by then, run G9b's copy check here too.
- **Depends on**: G4a, G5a, G6a, and #1993 M8b1. WAITS on M8b1.

### G9b: every write tool under a grant

- **Scope**: as each of `copy` (M8b2), `extract_archive` (M8c), `move` and `trash` (M9a), `rename` and `compress` (M9b)
  lands: its grant cells, and its `OperationCredit` call. Per-tool cells only; the mechanisms are G9a's.
- **Files**: the crate's `write/*` cells, `tools/tests/`.
- **Landmines**: a tool that never got the cells isn't done, whatever its own milestone says.
- **Test plan** (red first): per tool, inside runs unattended (journaled, attributed, rollbackable), outside queues
  (byte-identical whether the outside source exists), never-grantable refuses, not-rollbackable queues (into an archive,
  a KeepBoth staged clash, Linux trash), leaving a lent place queues (copy, move, compress, extract; trash isn't a
  landing), a dry run reveals nothing outside; a race-born folder on a move stops, and its remainder queues as one
  group.
- **DONE**: the card's done-when on the dev app: with no window, a granted agent copies and renames inside its places,
  journaled, attributed, and rolled back from the window; a copy outside waits in "AI suggestions"; a copy from a ticked
  Documents into the Home folder waits there too.
- **Depends on**: G9a and #1993 M8b2, M8c, M9a, M9b. WAITS.

### G10: rollback under a grant

- **Scope**: `operations_rollback` (after M10b makes it `Sensitive`): for a `Granted` socket caller, an operation
  credited to that agent whose places are all inside the grant rolls back unattended; anything else is today's rule. Its
  `reach` leaves `Unscoped` for `Filters`, moving from the `Unscoped` allowlist into `EXPECTED_SCOPE_FILTERING_TOOLS`
  with its filter cell named, in the same commit. A rollback is a transfer back to where things were, so the lent-class
  rule doesn't apply (it restores, it doesn't land anywhere new); its places must still all be inside the grant.
- **Files**: `tools/{policy,table}.rs`, the crate's `jobs/rollback.rs` (M10b's), cells.
- **`operations_rollback`'s unasked rule lands here** (moved from G5a1, 2026-12-22): today an agent rolls an operation
  back unasked only with no agent identified (the debug door in direct mode) and the operation its own `Initiator`
  kind's; every socket agent needs a person, also for its own operation. With the agent recorded (G5a1,
  `OperationRow.agent`) and under a grant, loosen it to "the same agent id may undo its own, unasked", inside the
  conditions above (`crates/cmdr-agent-tools/src/jobs/rollback.rs` `permitted`), with a cell that another agent's
  operation, a person's, and Ask Cmdr's still need a person.
- **Test plan** (red first): own op inside: runs; another agent's or the person's op: asks; own op with a place now
  outside the grant: asks; a drifted item reports the tally.
- **DONE**: on the dev app, the granted agent rolls back its own copy by id with no window.
- **Depends on**: G5a1, G9a, and #1993 M10b. WAITS.

### G11: managed policy keys

- **Scope**: § 11's keys (all five, David 2026-12-20): `keys.rs`, the typed answers in `mod.rs` (`agents()` returning
  G1's `GrantLimits` plus `access_off`), `locked.rs` (`agents.enabled` locked off by `DisableAgentAccess`),
  `policies.json` (kinds, display names, explain texts), the catalog in `DETAILS.md`, the website's `public/mdm/` files
  and `trust-mdm.ts` effect copy, the Group Policy template regenerated
  (`apps/desktop/packaging/group-policy/CLAUDE.md`). Wiring: G0 reads `DisableAgentAccess` when this lands first, else
  this milestone adds the read; G6a's book reads the limits.
- **Files**: `apps/desktop/src-tauri/src/managed_policy/*`, `apps/website/public/mdm/*`,
  `apps/website/src/lib/trust-mdm.ts`, `apps/desktop/packaging/group-policy/`.
- **Landmines**: "Policy only restricts": a key forced to its permissive value is "not managed". A list value we can't
  read restricts as much as the key can (rule 4): for `AllowedAgentGrantPlaces`, an unreadable value allows no row. ❗
  Key names are settled for good once a release ships them.
- **Test plan** (red first): `public_docs_test.rs`, `registry_values.rs` per kind, parse cells, an unreadable list
  allows nothing, clamp cells through G1.
- **DONE**: with `CMDR_MANAGED_PREFS_FILE` (debug) forcing `DisableAgentGrantContents`, the dev app's dialog shows the
  contents row locked off, and a granted agent's `about_item` refuses `contentsNotGranted`.
- **Depends on**: nothing to start; G1 for the clamp. NOW.

### G12: close-out

- **Scope**: the done-when as an E2E (`apps/desktop/test/e2e-playwright/CLAUDE.md` first), with a stdio MCP client
  spawning `cmdr-cli mcp`: agents on, window closed; a new agent's first call refuses `needsGrant` and queues a request;
  its `request_access` waits; the tray command opens the window at the dialog; Playwright allows Documents and the
  handshake answers `granted`; the window closes; the agent copies and renames inside (journaled, attributed, rolled
  back); a copy outside queues and shows in "AI suggestions" from that agent (unchecked); approving it runs; a copy from
  Documents into the Home folder queues (`leavesLentPlace`); Remove in Settings makes the next call's request wait in
  Settings without opening; a second agent declined once asks again on its next call; a third denied with "Don't ask
  again for this app" refuses `agentNotAllowed` until its decision is deleted in Settings > AI > Agents; a tampered file
  store sets grants aside. The macOS signed-build check (an agent on David's Mac, as G2b's proof): a grant made in a
  Developer ID build lives in the keychain item, and a second process can neither read nor write it. Then the
  conformance review against the invariants below, the docs audit (`docs/guides/multi-agent-refactors.md` § The loop,
  step 5), and #1213's tick and status. A release-notes line for the release that ships it: agents connected through
  `cmdr` now ask once for a standing permission, and until a person allows one, it can't do anything in Cmdr.
- **DONE**: E2E green on macOS and Linux (a part a lane can't run, such as the tray in a container, named with why); the
  signed check recorded in the macOS grants note; durable decisions in `crates/cmdr-grants/DETAILS.md` and
  `grants/DETAILS.md`; this spec ready to wipe.
- **Depends on**: everything above; #1993 M11's harness if it landed.

## Security invariants (the close-out review checks each)

1. **Only a person at the window creates, widens, or approves a grant.** G6a: `ByPerson` is built only in
   `grants/commands/` (a `pub(super)` constructor in its child `person.rs`); the boundary check fails a `tools` or `mcp`
   import of the writers; the writers refuse a call from any webview but `main` and `settings`, and an answer for a
   request that window isn't showing; `dialog close` can't close a grant dialog or a tool-ask; `dialog_confirm` is
   `DevOnly`, presses the dialog's own button, and a release build is never direct
   (`a_release_build_is_never_direct_whatever_the_environment_says`).
2. **On a macOS release build, no other process forges, widens, or replays a grant.** G2a (selection by own
   entitlements, `select.rs` cells), G2b (the probe proof: `kc-evil` killed at launch), G12 (the signed check).
   Elsewhere the promise says less, and docs say so (G2a docs). A macOS build without the entitlement and outside
   `E2E_HONORED`, or Linux with no Secret Service, has no store and no grants (G2a's selection cells).
3. **A grant store that can't be read or verified grants nothing**, says so once, and logs it. G2a's fault cells.
4. **No environment variable turns agent access on in a release build**, and with it on, a caller nobody allowed gets
   nothing (invariant 5). G0's `a_release_build_ignores_cmdr_mcp_enabled` (over the pure function's release arm).
5. **No grant, nothing**: a socket caller without a live grant reaches no tool and no resource but `request_access`
   (`needsGrant`, or `agentNotAllowed` for a standing denial), and `request_access` reveals only the caller's own
   standing. Only a granted caller has a scope, and the Home row holds nothing Full Disk Access guards (`~/Library` and
   `~/.Trash` carved out on macOS). G4a2's `admit` cells, G6a's flip cells, G4a3's door cells
   (`agent_path/scoped_tests.rs`, `granted_tests.rs`) and the no-FDA probe (it passed on a nearly empty home; a lived-in
   one still has to run it).
6. **No path leaves a scope** through a link, `..`, a spelling, a mount present when it's judged, or a different volume
   at the same mount point; a link swapped in later can't redirect a content read (the opened file is judged) or a write
   (the destination's physical identity is held). G1's containment and volume-identity cells, G4a3's door cells over
   real links, G4b5's opened-file cells, G9a's swap cell. The one residual (names of one folder through a rename race)
   is written in the threat model.
7. **Never-grantable places are outside every scope** for listing inside, contents, and both ends of a write, through
   ONE predicate (`sensitive.rs::never_grantable`). G1 cells, G4a3's door cells and corpus agreement cell, G9b per-tool
   cells.
8. **Contents reach a socket caller only under a grant that includes them, only inside it, and never past the
   sensitive-content gate.** G4a2's `ReadContents` cells, G4b's reader cells.
9. **A scoped caller reaches only tools that declare how they keep to a scope**: `reach` is required, `Filters` and
   `Unscoped` are hand-allowlisted in one list each, `Unscoped` refuses, and no grant exists while a `Filters` entry is
   `Pending`. G4a1's structural cells, G6a's `no_scope_filter_is_pending`.
10. **No write runs on a grant's say-so unless** every place is inside the grant, no data leaves its lent class, no
    source tree splits from a never-grantable item it holds, the engine says `FullyRollbackable`, history is on with no
    journal fault, and it starts from the judged intent with `requires_rollbackable`. G4a3's create cells, G9a's flip
    cells (including `leavesLentPlace` and `holdsProtected`), G9b's per-tool cells. (A socket caller without a grant
    writes nothing at all: invariant 5.)
11. **What was judged is what starts**: sources held by `ExpectedSources`, the destination by its physical identity, a
    change between refused. G9a's swap cell (on M8b1's mechanism).
12. **Everything outside a grant waits for a person**, and a queued call never reads as done. G9a's queued-answer cells.
13. **An answer never tells an agent whether something outside its scope exists.** The walk stops at the edge; no plan,
    propose check, ask-gate plan, or dry run reads past it before a person answers; queued outside writes are unchecked
    groups nothing touches before a person; another agent's op reads as unknown. G4a3's and G9a's oracle cells, G4b2's
    job cells.
14. **A missing fact never passes.** `pane_inside: None` refuses (`paneUnknown`); a walk past its deadline is
    `pathUnanswered`; an unreadable entitlement never selects the keychain by fallback. G4a2's and G4a3's cells, G2a's
    selection cells.
15. **Re-asking can't wear a person down, and minted keys can't flood the person or the store**: the key ignores
    self-declared names; one pending request per agent and three per identity class, weak never taking a strong slot; a
    request lives only while its agent is connected; auto-open and notifications have a per-class budget, and the weak
    class pauses after two declines in an hour (either kind); a plain "Don't allow" asks again only within that budget;
    "Don't ask again for this app" sticks and covers a weak agent's copies; a person's Remove doesn't reopen the dialog;
    the record caps refuse new asks and never evict a grant; the queue has an overall cap. G1's state machine and caps,
    G3's key cells, G6a, G8, G9a.
16. **No surface presents an unverified name as proven.** The dialog never shows a self-declared name as the agent; an
    `Executable` key's name is its file name with its folder and signer fact, never an `Info.plist`; the tray row,
    notification, Settings card, and "From {agent}" mark it unverified. G3's label cells, G6b, G7, G8 cells.
17. **An identity can't change after accept**, and a peer running as another user never gets one. The existing pin
    (`pinned.rs` cells), G3's "identity from accept on every call" cell and euid cell.
18. **Every write a socket agent starts is credited to that agent**, and write commands read provenance only from a
    sealed, single-use stamp. G5a1 cells, G5b cells (including the replay cell).
19. **Policy only narrows.** G1's clamp property test, G11's parse cells.
20. **Removing a grant stops the agent at its next call.** G6a's cell.
21. **The `cmdr` helper never holds the key**: no entitlement, asserted by the release pipeline (G2b).

## Open questions for David

All six were decided on 2026-12-20 (1–5 in the card's comments, 6 by David to the lead) and are folded in above:

1. **What "Don't allow" means**: replaced by a two-way answer. "Don't allow" alone declines this time, and the agent can
   ask again within its class's rate limits; with "Don't ask again for this app" ticked it's a standing denial
   (`agentNotAllowed`), deletable in Settings > AI > Agents (§ 9, § 10, G6a, G6b, G7).
2. **Before a grant**: an agent with no grant can do nothing; every call but `request_access` refuses `needsGrant`. The
   planned baseline ("only what any program could see") is gone (§ 3, § 4, G4a3, G6a).
3. **The policy keys**: (a), all five of § 11.
4. **Unsigned or ad hoc agents**: (a), they can hold a grant with the weak defaults.
5. **Copy for a weak agent with no window**: (a), the drafts in § 10 as written.
6. **Builds with no grant store** (resolved): fail closed; local release builds signed with Developer ID use the real
   store. A source build, or a local release build on a Mac without the Developer ID identity, has no store, and every
   agent call there refuses `needsGrant` with `why: noStore` (§ 7). A local `pnpm build` with the identity carries the
   release entitlements and profile (§ 12, `apps/desktop/scripts/DETAILS.md` § A local release build signs like a
   release when it can). No in-memory grants.

## For David

- **Apple portal: nothing now.** The "Cmdr Developer ID" profile already grants exactly what's needed (App ID
  `83H6YAQMNP.com.veszelovszki.cmdr`, team identifier, `83H6YAQMNP.*` groups).
- **G2b, once**: the profile gets committed to the public repo (it ships inside every app; say if you'd rather it
  didn't). An agent runs the local proof on your Mac with no click from you (signing works there without a prompt); it
  may quit your Cmdr for about ten minutes and starts it again after.
- **The first release with G2b**: your normal approval. It's the first Cmdr that macOS refuses to launch without a valid
  profile, so read the pipeline's new entitlement checks in that run.
- **Before you renew the Developer ID certificate (it expires 2031-03-03), and before 2044-12-14**: regenerate the
  profile (Certificates, Identifiers & Profiles → Profiles → "Cmdr Developer ID" → Edit → the new certificate → Generate
  → Download) and hand it to an agent to replace the repo file. The pipeline refuses to release a build whose signing
  certificate the profile doesn't list, so users are never hit, but releases stop until then.
- **Later review** (no blocker): the new dialog rows, the weak-identity sentences (§ 2), the checkbox disabling "Allow"
  while ticked (§ 9), Settings > AI > Agents copy (including the delete label for a permanently denied app), the "Cmdr
  checks this when you approve" and "when you say yes" lines (§ 4, § 6), the no-store notice (§ 7), and the tray's dot
  icon.

## Decided here (technical calls)

Each is in the section that uses it; listed so a reviewer finds them:

- A new Tauri-free crate for the vocabulary and rules (testable without the app, ready for #1997's core); OS stores,
  flows, and UI in the app (§ G1, § 7).
- The key is what the OS proves plus the level; the self-declared name never; the id is the key's hash (§ 2).
- One keychain item on macOS release builds, no signed file or counter; the backend chosen by own entitlements and the
  build, and no store at all where the only option would be the legacy keychain or a key beside its file (§ 7).
- A lent class on every place; an unattended transfer lands only in the same lent place, or comes from unlent ground (§
  3, § 4).
- Nothing reads past the scope's edge before a person answers: outside writes queue unchecked or ask as given (§ 4, §
  6).
- `~/Library` and `~/.Trash` are carved out of the Home folder row on macOS, pickable folder by folder (§ 3).
- `request_access` is its own access (`GrantRequest`), so `admit` stays the only thing deciding that an un-granted agent
  may make that one call (§ 4 rule 0); its answer is facts only and takes no text from the agent (§ 9).
- Until G6a's book exists, un-granted socket callers keep today's rule, and G4a3/G4b test under a test-only granted
  lookup, so `main` never has a socket nobody can use (G4a3, G6a).
- A never-grantable item's own name shows in its parent; inside it nothing does; one predicate defines it (§ 3).
- Identity classes (strong, weak) bound requests, auto-open, notifications, and records; caps refuse, never evict;
  pending requests die with their connection; a standing denial covers a weak agent's copies by file name and folder;
  the "Don't ask again" box disables "Allow" while ticked (§ 9).
- An `Executable` key's name is its file name with folder and signer fact, never its `Info.plist` (§ 2).
- The grant writers check the calling webview's label (`main`, `settings`), a narrow exception to the no-window-guard
  rule (G6a).
- One `Filters` allowlist with a per-entry `Pending` state; no grant on `main` while any entry is pending (§ 5).
- Seals carry a single-use nonce (§ 8); the socket checks the peer's euid at accept (§ 1).
- `reach` as a required column, secure by default (§ 5); `PlanFirst` and `Queue` verdicts keep `admit` pure (§ 4).
- The door refuses any field outside the scope unless the call is judged, and one walk (`physical_walk`) finds every
  physical place (§ 3, § 4).
- The judgement's places come from the door's facts; reversibility from the plan; `agreed` becomes `cleared` (§ 6).
- Creates and tags outside a grant ask, shown as given (§ 4, § 6); history off and journal faults mean nothing
  unattended (§ 6).
- Un-granted calls refuse at once and raise the request; only `request_access` waits on the dialog and looks up again
  after; expiry asks again, a person's Remove waits silently (§ 9).
- Other apps' containers are never grantable; the protected folders under Home get rows so tier (b) can leave them
  unticked (§ 3).
- "Allow" stays the default button for every level (§ 10).
- Attribution through an op-log side table and a credit seam; the engine stays blind (§ 8).
- The dev `cmdr-cli` counts as our `cmdr` by sibling path in `E2E_HONORED` builds only (§ 2).
- `CMDR_MCP_ENABLED` is honored only in `E2E_HONORED` builds; `agents.enabled` is the one switch (G0).

## How this plan was reviewed

Two passes after the draft, each read end to end from one angle, with the fixes folded in above:

- **Security and threat model** (who borrows what, and where a check and an act come apart):
  - A propose tool's selector root, a sync's folders, or a viewer's path outside the scope passed the door (it only
    refused reads), and an answer could tell what was there: the door now refuses any field outside unless the call is
    judged (§ 4).
  - Read scopes had no physical walk of their own: the door now uses `physical_walk` with the scope as its check, behind
    the Full Disk Access gate (§ 3), and `list_dir` and the content readers judge what they actually read (G4b), with
    the one remaining race written down.
  - The borrowed-grant residual, an Accessibility-holding process clicking the dialog, and a compromised webview
    answering it are now said in the threat model (§ 2, G6a).
  - One keychain item served every data dir: its account now carries the data dir (§ 7); "Delete all Cmdr data" now
    removes grants (§ 7, G2a).
  - Self-declared names could have become the stored agent name in the journal and the activity view: they're stored and
    shown only as the agent's claim (§ 8, G5a).
  - Invariant 4 overclaimed ("off until a person turns it on", while `settings.json` stays same-user writable): it now
    says what holds, and G0 says why the environment rule still matters.
  - `CallCtx.agent` was added by two parallel milestones: it moved to G3.
- **Migration and UX honesty** (what an existing user meets, and whether every surface tells the truth):
  - A release build would have shown two agent switches; `developer.mcpEnabled` now hides without the HTTP door, and
    debug keeps today's default (G0).
  - A migrated user's window would stop quitting Cmdr with no word: the first such close shows background mode's notice
    (G0).
  - With history off, "Changes Cmdr can undo happen on their own" would promise what can't happen: the dialog and
    Settings both say every change waits (§ 10).
  - A card's scope summary could read "Home folder" while Documents was left out: it names what's left out (§ 10, G7).
  - "From {agent}" waited for the queue though socket agents can propose today: it moved to G5a.
  - The socket's `initialize` text now says a first call may wait for a person (G6a); notification permission and the
    Windows and Linux trays are covered (G8); onboarding and `cmdr setup` are named #1996's (§ 10); the release notes
    get a line (G12).
  - Live checks that couldn't run were rewritten to ones that can (G2a, G6a, G9a), and a pure crate's (G1) says it has
    none.

Then one independent review against `43bb4563f8` (6 must-fix, 27 should-fix, nits). Every finding is folded in above;
where the fix differs from the review's suggestion, or a part is rejected, the why is here:

- **Must-fix, all six folded in**: lent places laundered through unattended transfers (`LentClass`, `leavesLentPlace`, §
  3, § 4, G9a); the queue and plan as an existence oracle (the walk stops at the edge, unchecked groups, ask as given, §
  4, § 6); rule 4 failing open (`paneUnknown`, § 4); key minting (§ 9's classes, budgets, connection-bound requests,
  copy matching, refusing caps, the overall queue cap); a weak agent's attacker-chosen name (§ 2, § 10, Open question
  5); the G4a/G4b `Filters` contradiction (one list with a `Pending` state, § 5).
- **Moot since 2026-12-20: how an un-granted outside write is handled.** David's "no grant means nothing" refuses every
  un-granted write (`needsGrant`), so neither the review's queue nor this plan's as-given ask applies to it.
- **Rejected: a third `PENDING_SCOPE_FILTER` allowlist** (the review's first option). One list with a per-entry
  `Pending` state keeps one source of truth, and G6a's cell gives the same guarantee as landing G4a and G4b together.
- **Rejected: "Don't allow" covering every agent started by the same parent app.** The parent is as easy to pose as the
  agent (`socket-peer-identity-macos.md`), so it adds no protection against minting, and it would silence a person's
  real terminal agents after one denial. The weak class's budget and pause bound minting; copy matching by file name and
  folder covers the honest re-install case.
- **Rejected in mechanism: Tauri capability files for the grant IPC.** Capabilities don't gate Cmdr's own commands, and
  Cmdr deliberately ships no app ACL manifest (`docs/security.md` § "Why there's no caller-window authorization guard").
  The writers check the calling webview's label instead, the same protection with no new ACL layer (G6a).
- **Changed in mechanism: the halfway remainder** moved into G9a (M10a is merged), and a move with a left-out
  never-grantable item queues while a copy runs and reports it, as the review recommended.
- **Taken with a choice the review left open**: `~/Library` and `~/.Trash` are carved out whole (not "lent unless a lent
  row is ticked"), since the guarded set inside them is undocumented and grows; a person can still pick a folder there.
  macOS builds with no entitlement and headless Linux get no store at all (the review's recommendation). G0's close path
  counts only a stored `true` (a clarification inside G0's scope).
