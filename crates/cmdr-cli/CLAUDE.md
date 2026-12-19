# cmdr-cli

The `cmdr` command (binary `cmdr-cli`, shipped as `Cmdr.app/Contents/Helpers/cmdr`) plus the library half the app links
to agree with it. `cmdr mcp` forwards MCP between an agent's stdio and the running Cmdr's agent socket; everything else
(`cmdr <path>`, `--help`, `--version`) goes to the bundle's `sh` script (`apps/desktop/src-tauri/src/cli/`).

## Module map

- **Library** (`lib.rs`): `address` (the socket folder, file, and pipe name per data dir) and `launch_mode` (the
  `--background` argument a no-window start carries). The app's `mcp/socket/` binds what `address` names.
- **Binary** (`main.rs`): `locate` (bundle, bundle id, data dir), `reach` (connect, or start Cmdr and wait; typed
  `Unreachable`), `unreachable` (the JSON-RPC error each request gets when Cmdr can't be reached), and the `platform/`
  seam: the byte pump (threads on Unix in `unix.rs`, a current-thread runtime on Windows), starting Cmdr, the script
  hand-off, and the OS data folder.

## Must-knows

- **Starts in milliseconds**: no Tauri, no index, no async runtime off Windows. Don't add a dependency that changes
  that; measure it if you touch the hot path (`DETAILS.md` § Startup cost).
- **Holds no logic and no secrets.** It never parses what it forwards. Who may connect is the socket folder's mode; what
  a caller may do is the app's `admit`.
- **Never `cmdr` in `target/`**: the app's binary is `target/<profile>/Cmdr`, and on case-insensitive APFS they'd be one
  file. The release workflow renames it into the bundle.
- **No `print!`**: stdout is the MCP stream, written through `io::Write`; human words go to stderr.
- **The launch hook is background mode's** (getcmdr/cmdr#1991): this crate defines `BACKGROUND_ARG`; acting on it is the
  app's job (`apps/desktop/src-tauri/src/background/launch.rs`).
- **Typed answers only**: every way `cmdr mcp` fails to reach Cmdr is an `Unreachable` token in `data.reason`.

Architecture, the delegation decision, the launch flow, and what's unverified: `DETAILS.md`.
