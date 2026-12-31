# cmdr-cli

The `cmdr` command (binary `cmdr-cli`, shipped as `Cmdr.app/Contents/Helpers/cmdr`) plus the library half the app links
to agree with it. `cmdr mcp` forwards MCP between an agent's stdio and the running Cmdr's agent socket, `cmdr <verb>`
makes one tool call over the same socket, and everything else (`cmdr <path>`, `--help`, `--version`) goes to the
bundle's `sh` script (`apps/desktop/src-tauri/src/cli/`).

## Module map

- **Library** (`lib.rs`): `address` (the socket folder, file, and pipe name per data dir), `launch_mode` (the
  `--background` argument a no-window start carries), and `answer_code` (how an exit code rides an answer). The app's
  `mcp/socket/` binds what `address` names.
- **Binary** (`main.rs`): `locate` (bundle, bundle id, data dir), `reach` (connect, or start Cmdr and wait; typed
  `Unreachable`), `unreachable` (the JSON-RPC error each request gets when Cmdr can't be reached), and the `platform/`
  seam: the byte pump (threads on Unix in `unix.rs`, a current-thread runtime on Windows), starting Cmdr, the script
  hand-off, and the OS data folder.

- **Verbs**: `verbs` (reads `verbs.json`), `command_line` (words to params), `shell_path` (paths made whole), `forward`
  (the calls), `wait` + `ctrl_c` (a job until it's over), `run` (exit codes), `sentences`, `sizes`, `plain`, `notes`,
  `said`, and `help` (what a person reads). `verb_switch` keeps them out of release builds for now. The contract:
  `docs/specs/cli-output-contract.md`.

## Must-knows

- **A wrong command line reaches nobody**: everything is checked before the connection. ❌ Never skip, repair, or guess
  a word, and ❌ never read a missing or empty path as this folder (`list` alone does, by its `orHere`).
- **Exit 0 is Cmdr's to say** (`crates/cmdr-tools/src/exit_code.rs`), ❌ never this crate's. No code reads as 11, and a
  wait that ends any other way than "over" has a code that isn't 0.
- ❗ **Ctrl-C cancels the job and ends the process by the signal**, ❌ never with `exit(130)` on Unix: a script goes on
  after that. No other signal cancels anything.
- ❗ **Nothing goes to a terminal but through `plain::shown` or `plain::json_line`**: a file's name is anyone's text.
- **A verb gets no way around the app's gate**, and no flag that answers a question for a person.

- **Starts in milliseconds**: no Tauri, no index, no async runtime off Windows. Don't add a dependency that changes
  that; measure it if you touch the hot path (`DETAILS.md` § Startup cost).
- **Holds no secrets, and no rule about files.** `cmdr mcp` never parses what it forwards. Who may connect is the socket
  folder's mode; what a caller may do is the app's `admit`.
- **Never `cmdr` in `target/`**: the app's binary is `target/<profile>/Cmdr`, and on case-insensitive APFS they'd be one
  file. The release workflow renames it into the bundle.
- **No `print!`**: stdout is the MCP stream or a verb's answer, written through `io::Write`; human words go to stderr.
- **The launch hook is background mode's** (getcmdr/cmdr#1991): this crate defines `BACKGROUND_ARG`; acting on it is the
  app's job (`apps/desktop/src-tauri/src/background/launch.rs`).
- **Typed answers only**: every way `cmdr` fails to reach Cmdr is an `Unreachable` token in `data.refusal`, the key
  every Cmdr refusal uses.

Architecture, the delegation decision, the launch flow, and what's unverified: `DETAILS.md`.
