# cmdr-network

Finding, saving, mounting, and connecting servers: the app-side half of SMB, plus the saved-server stores and connect
wiring SFTP, WebDAV, S3, and NFS share. No `tauri`; commands and events are the app's. Protocols: `crates/cmdr-smb/` and
its siblings. Frontend: `apps/desktop/src/lib/servers/CLAUDE.md`,
`apps/desktop/src/lib/file-explorer/network/CLAUDE.md`.

- SMB: `mdns_discovery.rs`, `smb_client.rs` (listing), `os_mount/`, `smb_upgrade.rs` (OS mount → direct).
- Per protocol: a saved-server store and a `*_volume_wiring.rs` that dials and registers.
- Rows: `servers_listing.rs` over `saved_listing/`. What the app hands in: `from_app.rs`.

## Must-knows

- **Take what you use as an argument**; `FromApp` is for the border. **Log lines name their target.**
- **The Keychain is read once per key, only for a person** (`read_*_credentials_once`).
- **A secret reaches a dial through `SecretOffer` or the store, ❌ never a `password` param or argv.**
- **Key by `(host, port, username)`, ❌ never the host alone**; a host KEY by `(host, port, algorithm)`. ❌ Never write
  to `~/.ssh` or run `ssh`.
- **Compare servers by `server_identity::same_server*`, ❌ never by string**, and ❌ never send a server-keyed map over
  IPC.
- **NFC-fold every SMB server and share name**, ❌ never a password or a path inside the share.
- **Identity reads `fresh_discovered_hosts`, ❌ never `cached_discovered_hosts`**; mDNS browses only under a
  `DiscoveryLease`.
- **Mounts**: `UIOption = NoUI` always; build volumes through `smb_mount_gate`, or required encryption is bypassed; ID
  and anchor come off ONE `statfs` row; bound every mount read (`MOUNT_READ_LIMIT`) and subprocess (`output_within`).
- **Re-register via `register_replacing_predecessor` or `install_retiring_incumbent`**, ❌ never a bare overwrite: it
  cuts transfers. Drop a session only through `disconnect_place_inner`.
- **What a person switched off stays off**: sessions land through `register_session_unless_switched_off`; agents and the
  indexer dial through `connect_directly_unless_switched_off`.
- **Read a refusal by status AND step (`RefusedAt::of`).**
- **❌ No type here may be constructible from a backend type**: a `From` impl welds a cycle.
- **Forget takes only its own SMB entries**, by `smb_secret_scope`; ❌ never a port-less key blind.
- **Saved lists go through `server_list_file::{read, save}`** with `lenient_entries`, ❌ never `unwrap_or_default`.
- **Only a person's yes adds an SMB link consent**, and only Cmdr's own mounts, a named Add, or a favorite save a share.

The public surface is capped (`index-crate-isolation`). Depth for each rule, architecture, and decisions: `DETAILS.md`.
Read it before any non-trivial work here.
