# Saved servers: details

## Why this module sits below `commands`

- **Decision**: the cores behind the servers commands (the listing, an add, an edit, a dial) live here, and
  `commands/servers.rs` is a pass-through. **Why**: Ask Cmdr (`cmdr-agent`) reads saved servers, dials them
  (`connect_volume`), and saves one a user approved, and `cmdr-agent` must not reach into `commands/`. One copy of each
  core keeps the Add server sheet and the agent from drifting apart: a save the agent's approval makes is exactly the one "Add
  anyway" makes.
- **Decision**: what `network` needs too lives in `network/` and is re-exported here: the listing
  (`crates/cmdr-network/src/saved_listing/`) and how a connect ended (`crates/cmdr-network/src/server_connect_outcome.rs`). **Why**: this module calls
  `network` everywhere, so `network` calling back would tie the two together (`module-pairs`). The wire types and the pure rules sit below both, in
  `crates/cmdr-saved-servers/`. The listing's rules:
  `crates/cmdr-network/DETAILS.md` § "The saved-server listing".

## Saving and editing

- **The listing is also what Edit and Forget act on.** They look a host up by the id the listing gave it
  (`smb_host_group`) and touch exactly the store rows it filed under that host, so "what the row showed" and "what
  Forget took" can't disagree. `edit_host` and `eject_and_edit_host` share `plan_edit`, so they can't read one edit two
  ways (`docs/notes/server-address-move.md` § "SMB: a pending move").
- `save_target` is "Add anyway": it builds the store entry (`entry_of`) and calls the wiring's
  `save_without_connecting`, which writes the store when the place isn't connected. A NEW entry is saved
  `pinned: true` with an EMPTY `last_connected_at` (a save connects nothing); `remember` keeps a stored pin and a stored
  time on a replace. Why the time matters: `crates/cmdr-network/DETAILS.md` § Saved SMB shares.
- `save_edit` finds the saved entry by its id (`saved_by_id`): the same address saves in place, another one MOVES the
  server (`server_move.rs`). An S3 place or NFS export naming another place answers `AccountChanged`, since its address
  IS the place. A place nobody saved any more answers `Unreachable`, ❌ never a quiet re-save.
- A connected place's edit applies live over its session (`crates/cmdr-network/src/live_server_edit.rs`).
- `save_place_edit` is the edit an approved Ask Cmdr card saves: the STORED entry with only `PlaceEdit`'s fields (name,
  root, start folder, NFS uid and gid) set, through `save_edit`. **Why not a `ServerTarget` built from the card**: a
  card carries no key file, SSH-agent switch, "Reconnect automatically", or NFS other groups, and a target that
  defaulted them would quietly reset the user's own choices. An SMB share answers `AccountChanged`: its edit is the
  host's (`edit_host`).
- An NFS place's identity is a uid, a gid, and its other groups (#677). `this_mac_identity` fills the groups from
  `cmdr_nfs::NfsIdentity::of_this_process` (`getgroups`; none on Windows, which asks as `nobody`), each once, without the primary and ❌ never group 0, which `cmdr_nfs::guess_identity` doesn't claim for an
  export's files either.

## Saving without contact

An approved Ask Cmdr suggestion to add a server saves it the way "Add anyway" does, and both contact nothing until the
user first connects it (the approval: `crates/cmdr-agent/src/suggestion_answers/DETAILS.md` § Approving a server). One rule: saving a server
is a store write, and contact starts when the user connects (#777).

- **SFTP, WebDAV, S3, NFS**: `save_target` already contacts nothing for a place that isn't connected: each wiring's
  `save_without_connecting` writes the store, and only a CONNECTED place's edit talks to the server, over the session
  the user opened. Pinned by `saves_test.rs` through `cmdr_network::connect_wiring::dials_filed`, the per-thread count of
  dials any backend filed.
- **SMB**: the add core is `cmdr_network::manual_servers` (below `commands` already), and its contact-free save is
  `save_manual_server_without_contact`: the host and the share its address names, out of the discovery list and the
  GUID probe until its first mount (`crates/cmdr-network/DETAILS.md` § "A manual server saved without contact").
