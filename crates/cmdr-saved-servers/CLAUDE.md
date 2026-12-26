# cmdr-saved-servers

The vocabulary of the servers a person saved, below everything that stores, lists, dials, or proposes one. Types and
pure functions only: the stores and the listing are `apps/desktop/src-tauri/src/network/CLAUDE.md`'s, the saves and
dials `apps/desktop/src-tauri/src/saved_servers/CLAUDE.md`'s. Depth: `DETAILS.md`.

## Module map

- `listing.rs`: the wire types: `ServerTarget` (which server to dial), `SavedServer` / `SavedPlace` (a Servers list
  row), `ServerNameSource`.
- `s3_place.rs`: `S3ProviderChoice`, the `KnownS3Place` a store keeps, and an S3 place's and account's ids.
- `target_ids.rs`: `place_id`, the id a `ServerTarget` names; WebDAV's params; an NFS server's id.
- `save.rs`: what an edit sets, and why an SMB add was refused. `ssh_host.rs`: a host from `~/.ssh/config`.
- `server_fields.rs`: what an unnamed server is called, and where a start folder may sit.

## Must-knows

- **The doc comments of the wire types ship in `bindings.ts`**: editing one is a bindings change
  (`pnpm bindings:regen`).
- **`KnownS3Place` and `S3ProviderChoice` are on disk** (`s3_known_places.json`): a renamed field or variant drops
  people's saved places.
- **One id funnel**: every id here goes through `cmdr_fs::volume`'s `*_volume_id`. ❌ Never compare a typed address with
  a saved one: the stores normalize.
- **A start folder is compared by whole names**, ❌ never by string prefix (`server_fields.rs`).
- ❌ No store, no I/O, no secret. The public surface is capped (`index-crate-isolation`).
