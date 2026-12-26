# cmdr-saved-servers: details

Must-knows live in `CLAUDE.md`. The listing's rules are `crates/cmdr-network/DETAILS.md` § "The saved-server listing";
saving and dialing, `apps/desktop/src-tauri/src/saved_servers/DETAILS.md`.

## The boundary

**Decision**: a crate of types and pure functions, with no store in it. **Why**: `ServerTarget` is what the Servers
commands, the dials, a stored suggestion's check (`crates/cmdr-suggested-ops/src/server/`), and the agent's tools all
speak, and the last two are crates or becoming ones. The stores read files through the app and keep process-wide state,
so they stay there.

**Decision**: the one store row in here is `KnownS3Place`. **Why**: an S3 target's id is the id of the place it would be
saved as, trimmed the same way (`s3_place`), so the row and the target can't derive two ids. The other protocols' ids
come straight from the connection params.

**It links the S3, WebDAV, and NFS backends** for their connection params: those own how an address is read (a default
port, a normalized export), and a second reading here would be a second id.

## How a connect ended

`connect_outcome.rs` holds what dialing a saved place answers (`SavedPlaceDial`), in the one vocabulary the frontend's
sign-in flow, the servers facade, and the agents' `connect_volume` branch on. The app dials and widens each protocol's
own outcome into it (`crates/cmdr-network/src/server_connect_outcome.rs`). It names `cmdr-sftp`'s host key prompt and
sign-in reason, which is why this crate links that one. `ssh_host.rs` is a host from `~/.ssh/config`; the app reads the
file (`crates/cmdr-network/src/ssh_config/`).

## What a save takes and answers

`save.rs` holds what an approved server card speaks: the fields an edit sets (`PlaceEdit`) and why an SMB add was
refused (`AddServerError`). The app saves (`apps/desktop/src-tauri/src/saved_servers/saves.rs`) and probes
(`crates/cmdr-network/src/manual_servers_reachability.rs`).
