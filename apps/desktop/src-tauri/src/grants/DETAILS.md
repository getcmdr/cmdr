# Agent grants: details

## Which agent did it

Every operation a socket agent's tool starts is credited to it twice: in the history, for good
(`crates/cmdr-operation-log/DETAILS.md` § "Which agent did it"), and in `AgentOps` (`crates/cmdr-agent-tools/src/granted/ops.rs`, this app's in `agent_ops.rs`), in memory, while
it's live.

- **The path**: the tool makes a `Credited` (`crates/cmdr-agent-tools/src/host/operation_credit.rs`) → the seam's app
  half (`crates/cmdr-tools/src/hosted/operation_credit.rs`) → `AgentOps::credit` and the log's writer. The
  pane `tag_in_pane` tool, which starts its operation in the app, calls `credit_to_caller`. A pane tool that opens a dialog
  starts nothing itself: what the person then starts is credited to no agent until #1994's sealed stamp (G5b).
- **Why a map beside the journal**: a queued operation has no row until it runs, and with history off none comes, yet
  "is this operation mine?" has to hold from the start.
- **When an entry goes**: once the queue no longer holds the operation AND the journal stored its credit, so whoever
  misses the entry finds the row. The engine's `operations-changed` drives it (`host_wiring/operations/events.rs`), and the
  call checks once itself when it's done starting, for one that ended before anyone looked. While the call is still
  starting it (`Stage::Starting`), an operation's absence from the queue means nothing. A failed operation the queue
  keeps listing is over. The event runs inside the queue's announcement, so letting go never waits for the journal: when
  its writer is too far behind to be asked, the entry stays and the next change asks again.
- **Bounded at 1,024** (`MAX_LIVE`): past it an operation is credited in the history alone, and `agent_of` answers
  `None`, which a reader takes as "ask the journal", ❌ never as "nobody's".
- **`AgentRef.verified`** is a `Strong` identity. Anything else is stored as unverified, also a signed app started from
  a terminal: its name is sealed, but not who's driving it.

## The host's places

`crates/cmdr-agent-tools/src/granted/scope.rs` turns this computer's facts into what a grant is resolved against, from one snapshot: `read_ground` answers a
`HostPlaces` (home, the lent folders, the carve-outs, the mounted volumes) and the `Ground` (which volume a native place is
on, and whether its links are this computer's). `AgentScope` pairs a `ResolvedScope` with its `Ground`. How a call uses it:
`crates/cmdr-tools/DETAILS.md` § Scopes.

- **Reading them touches nothing a scope leaves out**: the volume facts, the mount table, and the host's own folders.
- **A missing fact is no ground, so no scope**: no real home, no mount table, or two volumes under one id.
- **Lent folders** (`lent_folders`): a Mac's sit at fixed places; Windows and Linux people move theirs, so the OS's own
  answer counts there (known folders, `user-dirs.dirs`). A lent folder that's a link is held by both its name in home and
  its real place, so neither way in goes around an unticked row. One that isn't strictly inside home (a disabled XDG
  folder is home itself) is no part of the Home row.
- **Carve-outs** (`carve_outs`, macOS): `~/Library` and `~/.Trash`, whole. The probe that has to back this on a Mac, and
  whether it ran: `docs/notes/agent-access/home-row-without-full-disk-access.md`.
- **A mount inside home is its own volume**, whichever folder it's under. One in the mount table that no registered volume
  covers is a stranger's: inside nothing, never the disk below it. A cloud drive's folder is the boot disk's.
- **Names compare exactly on Linux and on every volume but the boot one, folded on a Mac's and Windows' boot disk.** Exact
  on a folding drive can only refuse a spelling, never let one in; the boot disk has to fold because an unticked
  `documents` is Documents. On a case-sensitive boot disk that refuses an odd twin, which costs nothing.
- **The way to a drive leads through the boot disk** (`/Volumes`, `/media`), which no rule names there, so
  `AgentScope::leads_inside` also lets a walk pass a folder that a granted volume is mounted below. It passes through:
  the folder itself, and everything else in it, stays outside.
- **A path spelled through `/System/Volumes/Data`, or a picked `/private/tmp` folder spelled `/tmp`, reads as outside**
  although it's inside: the walk goes name by name, and `/System` or `/tmp` leads nowhere allowed. It fails closed.
- **`AgentScope` answers the crate's `GrantedGround`** by name alone: a path no volume holds is outside, and `roots_on` is
  empty for a volume nobody has and for one with nothing inside, alike. `leaves_out_below` says a folder has one below it
  that's out, for a reader that would otherwise repeat a sum over it. `covers_away` and `holds_on` answer for a volume that
  wasn't connected when the scope was built (`list_volumes`, `connect_volume`).
- **Never grantable** isn't decided here: `crates/cmdr-tools/src/sensitive/never.rs` hands in the answer.

## The store (G2a)

- **Facts, then a pure pick.** `store/select.rs` takes `Facts` (OS, entitlement fact, `E2E_HONORED`, Secret Service
  answered) and returns `Keychain`, `File`, or `None(reason)`. `GroupFact::Unreadable` behaves like `NotHeld` (never
  keychain by fallback) and is logged.
- **Entitlement read**: `SecCode::for_self` plus `SecCodeCopySigningInformation` with `kSecCSRequirementInformation`
  (the flag that returns the entitlements dictionary), looking for our group in `keychain-access-groups`. An unsigned
  binary (`errSecCSUnsigned`) is `NotHeld`. It's a hint for the pick, not the lock: AMFI refuses the keychain to code
  without the group whatever this says (`-34018`).
- **Keychain item**: service `com.veszelovszki.cmdr.grants`, account `grants-v1-<first 8 bytes of SHA-256 of the data
  dir, hex>`, group `83H6YAQMNP.com.veszelovszki.cmdr.grants`, accessible after first unlock this device only, no
  flags. One `PasswordOptions` shape for add, read, update, and delete (G2b's probe,
  `docs/notes/agent-access/unforgeable-grants-macos.md` § Closing the untested half). Not found is `Ok(None)`;
  `-34018` is `MissingEntitlement`; anything else `Unreadable` (read, delete) or `SaveFailed` (write). The payload is
  the set's JSON; a full set (64 allowed, 256 denials) is under 400 KB.
- **A test binary can't carry the profile**, so the real keychain calls are proven by G2b's probe and G12's signed
  check. The cells fake the item behind `ItemOps`, and one real cell asserts an unentitled binary is
  refused on read, write, and delete under a random test account. A logged-in session answers `-34018`; a session with
  no data protection keychain (`launchctl managername` says `System`) answers `-25291` to all three and stores nothing
  (verified on macOS 27.0.1, an ad hoc probe making the same calls, 2026-12-27).
- **File format**: `cmdr-grants-v1 <hex HMAC-SHA256>\n<set JSON>`. The MAC covers the exact body bytes. The key
  (`agent-grants-key`, 32 random bytes) lives in `crate::secrets`, made on the first save. A missing key beside an
  existing file is `NotVerified`. A verified body that doesn't parse (another version, past a cap) is `Unparsable`;
  both move the file aside. The promise is `ResistsCasualEditing`, never "tamper-proof".
- **Launch**: `start_at_launch` opens off the main thread (the Linux Secret Service probe and the keychain can take a
  moment) and sets a `OnceLock` the grant book reads (`opened()`, `None` until done, which reads as no grants).
- **The notice**: `AgentGrantsSetAside` in the security log maps to `AccessNotice::AgentGrantsOff` (no store) or
  `AgentGrantsSetAside` (a fault). Launch facts fire before any window listens, so `security_notices` also holds them
  (`held_at_launch`, `take_launch_security_notices`) for the main window to replay; the toast id makes an event that
  also arrived replace itself.
- **Data wipe**: `WipeHost::forget_agent_grants` deletes the keychain item (only when this code is entitled for it).
  The file goes with the data dir and its key with the secret store's keys.
