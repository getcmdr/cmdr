# Saved servers

The servers and shares the user saved, below every caller: the server commands (`commands/servers.rs`, thin IPC
over this) and Ask Cmdr read, save, edit, and dial them through the same functions. The stores themselves live in
`network/` (`sftp_known_servers.rs`, `manual_servers.rs`, `known_shares.rs`, …); this module is what a caller does with
them.

## Module map

- Re-exported from `cmdr-network`, which needs them too: the listing (`crates/cmdr-network/src/saved_listing/`: one row per account or host;
  `saved_now` adds each SMB host's address and rows, for a caller that checks against them) and the
  outcome vocabulary every caller branches on (`crates/cmdr-network/src/server_connect_outcome.rs`).
- `saved.rs`: the saved entry a place's volume id names (`saved_by_id`), and its pin (`set_pinned`).
- `saves.rs`: an add without a dial (`save_target`) or an edit (`save_edit`: in place, or a move through
  `server_move.rs`; `save_place_edit`: only the editable fields, the rest as stored). `smb_hosts::edit_host` is an SMB
  host's edit. `nfs_places.rs`: the entry an NFS target describes.
- The wire types, the id a `ServerTarget` names, and the name and start-folder rules are `crates/cmdr-saved-servers/`'s.
- `dial.rs`: one dial per saved place. `test_fixtures.rs`: entries the suites share.

## Must-knows

- **❌ Nothing here names `commands` or `cmdr-agent`**: both sit above it (`cmdr-agent` must not reach into `commands/`).
- **❌ `network` never names this module**: what both need goes down into `network/` (`module-pairs`).
- **The listing reads cached state only, ❌ never the wire**: the Servers list re-lists from it on every `volumes-changed`.
- **Find a saved entry by the listing's own id funnel** (`saved_by_id`, `cmdr_saved_servers::place_id`), ❌ never by comparing
  a typed address: the stores normalize (a WebDAV URL gains its trailing slash).
- **An SMB host is its address AND port**, ❌ never its name or its address alone (`crates/cmdr-network/DETAILS.md` § "SMB hosts in the
  listing").
- **A save refusal writes nothing** (`SavedServerOutcome`), and an address change MOVES the server and its password
  (`server_move.rs`).
- **An unchecked add (Ask Cmdr's, or "Add anyway") contacts nothing until the user connects**: `save_target` for an
  unconnected place, and SMB's `manual_servers::save_manual_server_without_contact` (no discovery injection, no GUID
  probe; `SavedServer.awaiting_first_connect`). `DETAILS.md` § "Saving without contact".
- **The wire types' doc comments ship in `bindings.ts`**: editing one is a bindings change (`pnpm bindings:regen`).

Architecture and decisions: `DETAILS.md`. Read it before any non-trivial work here.
