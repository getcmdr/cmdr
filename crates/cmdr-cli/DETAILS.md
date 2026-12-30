# cmdr-cli: details

Up: `CLAUDE.md`. Issue: [#1992](https://github.com/getcmdr/cmdr/issues/1992). Plan: `docs/specs/agent-access-plan.md`.

## What it does

- `cmdr mcp`: connect to `<data_dir>/agent-socket/cmdr.sock` (a named pipe on Windows), then copy stdin to the socket
  and the socket to stdout until Cmdr closes. On stdin's EOF it half-closes the socket, so Cmdr answers what's in flight
  and closes (Unix); a pipe has no half-close, so on Windows stdin's EOF ends the process (MCP's stdio shutdown says the
  client is done then).
- Anything else: `exec` the bundle's `Contents/Resources/bin/cmdr` with the same arguments and `argv[0]` set to the
  script's path, so the script finds its bundle exactly as when a link points at it.
- An agent's whole config is the command `cmdr mcp` (or the binary's full path, for a GUI agent whose PATH lacks
  Homebrew's or `/usr/local/bin`).

## Which Cmdr

`locate.rs`, the same precedence the script uses: `CMDR_BUNDLE_ID` wins, then the bundle this binary sits in
(`current_exe` through symlinks, then `Contents/Helpers` inside a bundle with an `Info.plist`, whose
`CFBundleIdentifier` is read from the XML), then `com.veszelovszki.cmdr`. The data dir is `CMDR_DATA_DIR`, else the OS
folder Tauri's `app_data_dir()` builds on plus the id (`~/Library/Application Support`, `$XDG_DATA_HOME` or
`~/.local/share`, `%APPDATA%`). The socket's path is `cmdr_cli::address`'s, which the app binds through, so the two
can't name it differently.

## Reaching Cmdr (`reach.rs`)

1. Connect. A missing or refused socket is `NotListening`; a path past `sun_path` is `AddressTooLong`; on Windows a pipe
   served by another user is `NotOurs` (a pipe name is machine-wide). An address the OS refuses this process (`EPERM`,
   `EACCES`, or access denied on a pipe) is `Blocked`, and nothing gets started: a sandbox around the shell wouldn't let
   the next try through either.
2. The socket folder isn't a folder this user owns: `NotOurs`, whoever answers in it.
3. Nobody listening, and this bundle's main executable is already running (`proc_listallpids` + `proc_pidpath` against
   `Contents/MacOS/<CFBundleExecutable>`): `NotAccepting` at once, since the setting is off.
4. Otherwise start Cmdr: `open -g -a <bundle> --args --background` (`-b <id>` when `CMDR_BUNDLE_ID` is set).
   LaunchServices hands `--args` only to a fresh launch. A bare build outside a bundle starts nothing (`CantStartHere`):
   it would otherwise start the installed Cmdr for whatever data dir it was pointed at.
5. Poll the socket every 50 ms for up to 20 s. Then `NotAccepting` if Cmdr runs by now, else `DidNotStart`.

Off macOS there's no bundle with this binary in it yet, so step 4 answers `CantStartHere` (`cmdrNotRunning`).

**Decision: an in-band typed error, not an exit.** When Cmdr can't be reached, `cmdr mcp` stays up and answers each
request with JSON-RPC `-32603`, a sentence, and `data.refusal` (`noDataDir`, `addressTooLong`, `cmdrNotFound`,
`cmdrDidNotStart`, `notAcceptingAgents`, `cmdrNotRunning`, `couldNotConnect`, `socketBlocked`), the same shape a tool
refusal has. Most clients show a bare exit as "the server crashed"; an answer to `initialize` reaches the agent and its
person.

**A sandboxed shell** gets one of two answers. `socketBlocked` names the full address to allow (the socket's path, or
the pipe's name, which nobody could guess from its hash). `cmdrNotFound` covers `open` being blocked as well as finding
no app, since `open`'s exit doesn't tell the two apart, so its sentence says to open Cmdr by hand first. On Windows,
access denied can also mean Cmdr runs as administrator and this command doesn't, which is why the sentence says
"probably".

### What the app does with the argument

A launch carrying `BACKGROUND_ARG` (read with `asks_for_background`) comes up with no window, its menu bar item showing,
whenever agents can reach it, background mode on or off, and keeps running until Quit; the MCP server, so the socket,
starts at setup without waiting for a window. The rules and their why:
`apps/desktop/src-tauri/src/background/DETAILS.md` § "A launch with no window".

## The byte pump (`platform/`)

- **Unix**: a `UnixStream` and one extra thread for stdin. Each chunk to stdout is flushed at once.
- **Windows**: a current-thread tokio runtime with overlapped named-pipe I/O. A synchronous pipe handle serializes a
  blocked `ReadFile` against a `WriteFile` on the same file object, so two threads on one handle deadlock. After
  connecting, `served_by_this_user` compares the server process's token user SID with ours and fails closed.

## Startup cost

Measured on an Apple silicon Mac (macOS 27.2, release build, 2026-12-19): 200 runs of `echo {} | cmdr mcp` against a
socket that answers one line took 8.9 ms each on average, against 7.6 ms for `echo {} | /usr/bin/true` through the same
shell. So `cmdr mcp` costs about 1.4 ms over spawning a process, connect and round trip included. The binary is about
610 KB.

## Why the script still owns `cmdr <path>`

The `sh` script has carried `cmdr <path>` since #95: percent-encoding, `..` as `cd` reads it, the stray-path warning,
`--print-url`, and `script_tests.rs` pinning its round trip with the app's parser. Delegating keeps that byte for byte
while the binary becomes the one entry on PATH; the script in turn forwards `mcp` to the binary, so a link made before
the binary shipped also gets `cmdr mcp`. Porting `cmdr <path>` into Rust belongs with the generated verbs
(getcmdr/cmdr#1995), when the CLI grows past `mcp`.

## The verbs (`verbs.json`)

`src/verbs.json` lists every `cmdr <verb>` with its arguments and flags. `cmdr-tools`' tests write it from the tool
table (`crates/cmdr-tools/src/cli.rs`), so ❌ never edit it by hand. The binary doesn't read it yet, and no verb runs:
that's card 3 of `docs/specs/cli-output-contract.md`.

## Bundling and signing

The release workflow builds `cmdr-cli` per arch in `compile`, joins the two with `lipo` in `sign`, signs it with the
Developer ID, the hardened runtime, a timestamp, and the identifier `com.veszelovszki.cmdr.cli`, and adds it to the
bundle through the same `tauri.overlay.json` that adds the Finder extension (`bundle.macOS.files`, `Helpers/cmdr`). The
bundler then signs the app around it, and notarization covers it with the app. The app checks that identifier and Team
ID when a peer connects (`apps/desktop/src-tauri/src/mcp/socket/platform/macos.rs`). `Contents/Helpers` is Apple's place
for helper tools (Resources must hold no code), and `Contents/MacOS/cmdr` would collide with `Contents/MacOS/Cmdr` on a
case-insensitive volume.

## Unverified

- The signed, notarized bundle with `Helpers/cmdr` comes out of the first release built with this workflow; the steps
  mirror the Finder extension's, which notarizes today.
- Windows and Linux: the pump and the pipe check compile (`clippy-windows`) but haven't run; neither OS ships the binary
  yet.
