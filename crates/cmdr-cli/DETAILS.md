# cmdr-cli: details

Up: `CLAUDE.md`. Issue: [#1992](https://github.com/getcmdr/cmdr/issues/1992). Plan: `docs/specs/agent-access-plan.md`.

## What it does

- `cmdr mcp`: connect to `<data_dir>/agent-socket/cmdr.sock` (a named pipe on Windows), then copy stdin to the socket
  and the socket to stdout until Cmdr closes. On stdin's EOF it half-closes the socket, so Cmdr answers what's in flight
  and closes (Unix); a pipe has no half-close, so on Windows stdin's EOF ends the process (MCP's stdio shutdown says the
  client is done then).
- `cmdr <verb>`: check the words, connect to the same socket, make one `tools/call`, print, and exit (§ The verbs).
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
   the next try through either. When a path gets too long, for whom, and what's missing:
   `docs/specs/cli-output-contract.md` § When the data folder's path is too long.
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

`cmdrTooOld` and `cmdrNotResponding` are a verb's alone (§ The verbs).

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

A verb costs about 0.3 ms more than `cmdr mcp`: three rounds of 500 interleaved runs each of `cmdr list --json` and
`echo {} | cmdr mcp` against one stand-in server took 2.7 ms and 2.5 ms at the median (`/bin/echo`: 1.6 ms; Linux
container, release build, 2026-12-30). It reads `verbs.json` and makes one more round trip, `initialize`. The binary
grew to about 970 KB there.

## Why the script still owns `cmdr <path>`

The `sh` script has carried `cmdr <path>` since #95: percent-encoding, `..` as `cd` reads it, the stray-path warning,
`--print-url`, and `script_tests.rs` pinning its round trip with the app's parser. Delegating keeps that byte for byte
while the binary becomes the one entry on PATH. The script in turn hands every line to the binary first, so a link made
before the binary shipped does the same. Neither can send the other in circles: the binary hands back only what isn't
its own, with `CMDR_BINARY_SAYS` set, and the script keeps whatever comes with it. That variable also says whether verbs
run (below), which decides the script's help and what it says about a typo. The help's list of verbs is held to
`verbs.json` by `src/verbs.rs`'s tests. Porting `cmdr <path>` into Rust is card 12 of
`docs/specs/cli-output-contract.md`.

## The verbs

**Off in release builds for now.** Dev builds have them. In a release build `cmdr copy` opens something named `copy`, as
it did before, and `cmdr --help` lists no verb. The environment variable `CMDR_CLI_VERBS` decides over the build: `1`
turns them on, `0` off. `src/verb_switch.rs` is the one place that decides, and says what has to be done before it goes.

What a script may rely on is `docs/specs/cli-output-contract.md`; this is how it's done.

- **`src/verbs.json`** lists every verb with its arguments and flags, and the exit code of each refusal token that has
  one of its own. `cmdr-tools`' tests write it from the tool table and `refusal_tokens.rs`
  (`crates/cmdr-tools/src/cli.rs`), so ❌ never edit it by hand. It's embedded, and its types refuse a key they don't
  know, so a new kind of field fails a test here before it's dropped in silence.
- **The first word decides** (`main.rs`), ❌ never what's in the folder. A word that isn't a verb goes to the script,
  which opens it if it's there and says it's no verb if it isn't. So a typo opens Cmdr at most, and changes nothing.
- **The words** (`command_line.rs`): every one has to have a place, or the line is refused. The one list takes what the
  arguments after it leave. An empty word is an unset variable, so it's refused everywhere. A flag's value that starts
  with a dash needs `=`, since `--on-conflict --dry-run` is a forgotten value. A flag that would do nothing for a verb
  (`--no-wait` on a read) is refused, and so is `--params`, which nothing does yet: ignored, they'd change what an exit
  code means.
- **Paths** (`shell_path.rs`): `getcwd()` goes in front, not `$PWD`, so a path names what `rm` would act on with it.
  Nothing else changes, trailing slashes and `..` included. Refused, since they can't go on exactly: bytes that aren't
  Unicode (the call is JSON), a relative path beside a volume, a drive-relative one on Windows, and a `~` or a scheme
  whose first name is also something in this folder. That last one is `cmdr trash *` where a file is named `~`: the
  shell expands a bare `~` itself, so one that gets here was quoted or came from a `*`. A `~name` is a name. Refused
  too, since Cmdr would read them as another item than `rm` does: a slash after a link or a file (`holds: "item"`, asked
  of the disk only when there's a slash), and for a verb that `takesAway`, a folder named by its dots.
- **`search`'s scope** is split as `cmdr-search`'s `split_scope_segments` does, and spelled as `escape_scope_value`
  does. Both are copied, since that crate would cost the start; change them together.
- **The call** (`forward.rs`): `initialize`, `notifications/initialized`, `tools/call`. The app's `initialize` names the
  experimental capability `answer_code::CAPABILITY`. Without it the app is older than its command (updated, not
  restarted), couldn't say whether a change was done, and is never asked: `cmdrTooOld`. A connection that breaks before
  the call went out is `couldNotConnect` (7), after it `outcomeUnknown` (11).
- **`initialize` gets 10 seconds** (`HELLO_LIMIT`), all told: no person and no disk is behind it, so past that Cmdr
  hangs, and the verb ends with `cmdrNotResponding` (7). A thread of its own reads the connection into a channel, whose
  wait can end on time, so there's no limit to set per system. On Windows the two threads share one overlapped pipe (§
  The byte pump).
- **No limit on the call itself**: a person may take the app's five minutes. A change with no answer after two seconds
  says on stderr that Cmdr may be asking. Ctrl-C takes the question down.
- **The wait** (`wait.rs`, `run.rs`): an answer that leaves jobs going names them in its `_meta`
  (`answer_code::WAIT_KEY`, from `exit_code.rs`), with the code for when they're all over (`cancel`) or none for the
  job's own. For each, `cmdr` asks `operation_status` with `untilProgress`, again after every answer, until Cmdr's code
  isn't 10. One ask may take its own wait plus 30 seconds, twice over for a computer that slept; past that Cmdr hangs,
  and it's 11.
  - ❗ **Every way out but "Cmdr calls it done" has a code of its own**: a question or a pause 10, `--timeout` 10, a job
    Cmdr has forgotten 11, a broken connection 11, a refusal to say how it's going 11 (its own token's code would say
    that nothing changed). `src/run/tests.rs` goes through them.
  - **What the call left out before the job began** (an archive's links) comes with the answer too, as a sentence
    (`leftOut`) and the code that stands in for the job's 0 (`exit`), so a person hears it before the wait. The job's
    outcome has it as well, for a later `cmdr job <id>`.
  - `cancel` waits until what it cancelled has stopped. Cmdr forgets a queued job that's cancelled, so there `unknown`
    counts as stopped. The one look that repeats on a timer is at a job that was paused: Cmdr answers at once about it,
    and it stays paused until it has stopped, which takes milliseconds.
  - Progress is one line that changes on a terminal's stderr, and nothing elsewhere. `--jsonl` has it on stdout.
- **Ctrl-C** (`ctrl_c.rs`, `platform::on_ctrl_c`): it ends the process until Cmdr was asked for something. Then the
  first one cancels the job (`queue cancel`, which keeps what arrived) and the command stays until it has stopped; the
  second ends the process. With the call still out, it gets a second to answer, so a job that just began is cancelled
  too; a question doesn't answer by then, and is taken back.
  - ❗ **`Talk::take_back` stays until Cmdr has read it** (`notifications/cancelled`, then a `ping`, whose answer says
    that what came before it was read). Cmdr checks who sent a message as it reads it, so one from a process that has
    ended is dropped.
  - **Any other end takes the question down too**, a `kill -9` included: a verb says in its `initialize` that it leaves
    with its input (`answer_code::LEAVES_WITH_ITS_INPUT`), so Cmdr stops its call as the connection ends, where `rmcp`
    lets another client's go on for five seconds. ❌ Never a signal handler for it here: it can't catch every end.
  - **One that comes with the last answer** still ends with 130 (`CtrlC::is_over`): a 0 would let `&& rm a` run.
  - ❗ **The command ends by the signal itself** on Unix, not with a 130 of its own: a shell stops the script around a
    command only if the signal is what ended it, so `cmdr move a b; rm -r c` stops there as it does with `mv`. Windows
    has no such thing, so there it's the code.
  - Unix holds SIGINT back on every thread and one waits for it, so nothing runs inside a signal handler. A process that
    was started to ignore it (`nohup`, a script's `&`) goes on ignoring it.
  - **On a job it only watches** (`cmdr job <id> --wait`) Ctrl-C ends the wait alone: the job may be a person's, started
    in the window.
- **Decision: a closed terminal or a `kill` leaves the job going.** Nobody asked for less than all of it, `&&` runs
  nothing after a command that a signal ended, and a copy cut short is the one that loses something. `cmdr jobs` finds
  it again.
- **The code** (`run.rs`): an answer's comes in its `_meta`, a refusal's from its token through `verbs.json`. An unknown
  token is 3, an answer with no code 11, and an answer that couldn't be printed never 0.
- **Without `--json`** a change, and a job, is a sentence with what stayed below it (`sentences.rs`). ❗ Whatever makes
  the code more than 0 is said there, and a kind, reason, or error it doesn't know shows as the words of its token, ❌
  never as nothing. Its test goes through every verb that changes something, so a new one needs words. A read
  (`plain.rs`) is a table where the verb has `rows` in `verbs.json` (a column takes the first of its fields that a row
  has, so a folder with no size says why), else a `field: value` line each. `…Human` stands in for the raw number. An
  empty table is nothing on stdout and a line on stderr.
- **Sizes are written as in Cmdr's window** (`sizes.rs`, which mirrors `apps/desktop/src/lib/units/byte-size.ts`): two
  decimals, in the units Cmdr names in its `initialize` (`answer_code::SIZE_UNITS`). An answer's `…Human` size is for a
  model and always in MiB, so plain output writes the raw number beside it anew and keeps the `≥` or `~`. The live
  progress line rounds as the window's live sizes do.
- **Names are anyone's text.** `shown` escapes control characters, line separators, and direction marks in everything
  plain, notes and refusals included, so a name never ends a line, moves the cursor, or turns the text around. `--json`
  writes the same characters as `\uXXXX`, which reads back the same. A backslash stays as it is: a name with `\n`
  spelled out looks like one with a newline, and plain output is no format to parse.
- **stderr says what stdout leaves out** (`notes.rs`), with `--json` too: a cut page and the `--offset` that goes on,
  and Cmdr's own notes about what a read didn't cover.
- **Cmdr's sentences name tools and fields**, since they're written for MCP. `said.rs` says the verb that was typed for
  its own tool, another tool's verb by `words` in `verbs.json` (a tool with no verb is "Cmdr" or a word from
  `rules.rs`), and a field as its flag or argument. A tool with a plain word for a name (`copy`) is only one in
  backticks. ❗ What the refusal's facts name stays to the letter (`names_in`): a folder can be called `list_dir`. The
  facts of a `--json` refusal keep Cmdr's own names, and so do the notes of a `--json` answer. The sentence itself (a
  refusal's `message`, a miss's `detail`) is the reworded one there too, so stderr leaves it out.
- **Help** (`help.rs`) is made from `verbs.json`, so it needs no Cmdr, and wins over anything wrong with the line. A
  verb has words of its own where the schema's are for a model or for several verbs
  (`crates/cmdr-tools/src/cli/verbs.rs`).
- `cmdr read` and `cmdr ocr` show a file's text with its newlines escaped, on one line. `--json` has it whole.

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
- Windows and Linux: the pump, the pipe check, and a verb's turns on the pipe compile (`clippy-windows`) but haven't
  run; neither OS ships the binary yet. (The verbs' own tests run on Linux, over a real socket.)
