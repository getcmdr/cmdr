# cmdr-agent-connect details

The config writer behind the later "Connect" buttons in the Agents settings
([#1996](https://github.com/getcmdr/cmdr/issues/1996)). The caller asks `App::config_file` where the file is, calls
`connect` or `disconnect`, and words the answer.

## What each app reads

Checked on 2026-12-28. Where a doc site couldn't be opened from the build machine, its published source on GitHub was
read instead ([5] and [6] too), or only a search engine's excerpt of the page, and the entry says so.

- **Claude (desktop)**: `claude_desktop_config.json` in `~/Library/Application Support/Claude/` on macOS, and in
  `Claude/` under `$XDG_CONFIG_HOME` or `~/.config` on Linux. `mcpServers`, with `command` and `args` ([guide][1], [VS
  Code's reference][2]).
- **Codex**: `config.toml` in `$CODEX_HOME` or `~/.codex`, on every OS. `[mcp_servers.cmdr]`, with `command` and `args`
  (source: [the folder][4], [the fields][8]).
- **GitHub Copilot**: `mcp-config.json` in `$COPILOT_HOME` or `~/.copilot`, on every OS. `mcpServers`, with `type`,
  `command`, `args`, and `tools` ([VS Code's reference][2], [CLI reference][5], [its folder][6]).
- **Cursor, unproven and not offered** (`config_file` answers `None`): `~/.cursor/mcp.json`, on every OS. `mcpServers`,
  with `type`, `command`, and `args` ([docs][7] by excerpt, [VS Code's reference][2] for the path).

[1]:
  https://github.com/modelcontextprotocol/modelcontextprotocol/blob/main/docs/docs/2026-07-28/develop/connect-local-servers.mdx
[2]: https://github.com/microsoft/vscode-docs/blob/main/docs/agents/reference/mcp-configuration.md
[3]: https://learn.chatgpt.com/docs/extend/mcp
[4]: https://github.com/openai/codex/blob/main/codex-rs/utils/home-dir/src/lib.rs
[5]: https://docs.github.com/en/copilot/reference/copilot-cli-reference/cli-command-reference
[6]: https://docs.github.com/en/copilot/reference/copilot-cli-reference/cli-config-dir-reference
[7]: https://cursor.com/docs/mcp
[8]: https://github.com/openai/codex/blob/main/codex-rs/config/src/mcp_types.rs

What's behind them:

- **Claude's file on macOS and Linux**: the MCP project's own guide names the three files and an entry of `command` and
  `args`; VS Code's reference adds `XDG_CONFIG_HOME`. The app reads the file at its start, so it has to be restarted.
- **Claude on Windows is left out.** The guide says `%APPDATA%\Claude\claude_desktop_config.json`, but the Windows app
  ships as an MSIX package. Anthropic's own [desktop page](https://code.claude.com/docs/en/desktop) lists its data under
  `%LOCALAPPDATA%\Claude-Data` and `%LOCALAPPDATA%\Packages\Claude_pzs8sxrjxfjjc` without saying where this file is, and
  user reports say the documented one isn't read
  ([anthropics/claude-code#26073](https://github.com/anthropics/claude-code/issues/26073),
  [hi-godot/godot-ai#1379](https://github.com/hi-godot/godot-ai/issues/1379), both secondary). A test on a real install
  settles it.
- **Codex's file and fields** come from its source, which also ignores an empty `CODEX_HOME` and takes `args` as
  optional. ❗ **Unproven**: that the ChatGPT desktop app and the IDE extension read the same file. [Its docs][3] say so
  by search excerpt only, so the app here is `Codex`, and a button ❌ mustn't name ChatGPT before somebody has read that
  page or seen it work.
- **Copilot's fields**: VS Code calls the file "Copilot Global". `command`, `args`, and `tools` are required; `type` is
  optional, and `stdio` is the spelling both docs take. A server without `tools` isn't documented to offer any.
- **Cursor's fields, unproven**: the table was read as an excerpt, which has `type` as required with the value `stdio`;
  Cursor's own examples leave it out, so with it an entry fits both. VS Code's reference confirms the path. Once
  somebody has read the page itself, `config_file` gets its one line.
- **Variables**: Copilot expands `$NAME` and `${NAME}` in a value, Cursor `${env:NAME}`, Claude Code `${NAME}`, and none
  documents an escape. So `CmdrCommand` refuses a path with a `$` in it.
- **Overrides**: a desktop app doesn't see variables set in a shell's profile, and neither does Cmdr. The caller hands
  in what it knows.

### Comments in JSON

The official docs name one JSON config here whose app takes comments and trailing commas: Copilot's workspace files [5].
Its user file is documented as the same format, without a word on comments, so it's edited with them. For Claude and
Cursor nothing official says so, and reports (secondary) quote `JSON.parse` errors. A file with comments is thus most
likely one the app ignores, and "Connected" would be untrue: it answers `NotPlainJson` and stays as it is. What Cmdr
writes itself is always plain JSON.

## Claude Code

`~/.claude.json` also holds Claude Code's live state, so Claude Code edits it itself
([its MCP page](https://code.claude.com/docs/en/mcp), read on 2026-12-28):

- **Add**: `claude mcp add-json --scope user cmdr '{"type":"stdio","command":"…","args":["mcp"]}'`. The page shows the
  command and names `--scope user` for it. It has no example with both, so the flag's place is unconfirmed.
- **Remove**: `claude mcp remove cmdr --scope user`, in the order the page gives.

For the caller, once there's one:

- **It has to look first.** The page says `claude mcp add` refuses a name that exists and to run `remove` first; it
  doesn't say what `add-json` does. `remove` asks nothing, so a different entry needs the person's yes before it
  (`claude mcp get cmdr` shows it).
- **`CLAUDE_CONFIG_DIR` moves the file.** Claude Code reads it from the environment it's started with.
- **Windows' npm install is a `claude.cmd`.** `Command::new("claude")` finds only a `claude.exe`, and a batch file's
  arguments go through `cmd.exe`, where the JSON's quotes need escaping. Rust's `Command` does that for a path that ends
  in `.cmd`, and refuses what it can't escape. ❌ Never build a command line by hand. From Claude Code 2.1.327, `-` in
  place of the JSON reads it from standard input.

## An edit

`edit/` works on text alone. Each format finds where the entry stands, answers splices, and `finish` applies them and
reads the result back: it has to say what the old one said, entry apart, or the answer is `CantEditShape`.

- **JSON**: comments and trailing commas become spaces, `serde_json` judges what's left (its depth limit included), and
  a scan without recursion finds the spans at unchanged offsets. That's about 130 lines, so no JSONC crate: `serde_json`
  is needed anyway for a strict verdict, and the comma and blank rules of an edit would stay ours.
- **TOML**: `toml` judges, and the events of `toml_parser`, the parser under it (already in the lockfile, same release
  train), give the spans. `toml_edit` was passed over because it prints a whole document back, and then every byte of it
  would need proof, a BOM and mixed line endings first.
- **An entry in TOML can be scattered**: `[mcp_servers.cmdr]`, `[mcp_servers.cmdr.env]` far below, dotted keys, or an
  inline table. All of its lines are the entry: seen, replaced, and removed together. Only dotted keys inside an inline
  `mcp_servers = { cmdr.command = … }` are refused.
- **A new TOML entry goes to the end of the file**, behind one blank line that a removal takes along.
- **The same key twice** in JSON (`mcpServers`, or `cmdr` in it) is refused, since parsers differ on which counts.
- **An empty file** counts as an empty config; one that holds only a comment doesn't parse.

**Adding and then removing gives the original bytes back**, with two exceptions. An `mcpServers` that Cmdr had to add
stays, empty: the key isn't ours. And braces that held only blank lines close to `{}`, since after an add they look the
same as `{}` did.

**What counts as ours**: exactly the fields `App::entry` writes, in any order and layout. An `env`, a `disabled`, or
another path makes it another entry. `disconnect` also asks about a comment inside it, since it would go too; a comment
beside it stays.

## A write, step by step

One call at a time in this process (`ONE_AT_A_TIME`), since a second would take the first one's temp for a crash's
leftover. Another program can still write at any moment, which steps 7 to 9 are for.

1. **Find the file.** A link is followed to its end and stays a link. A dangling one is refused: making its target would
   write where nobody showed us a config. A missing app folder is refused too (`FolderMissing`): Cmdr doesn't make
   another app's folder, and without one the app isn't there or never ran.
2. **Read it once**: bytes, identity, and permissions off one handle.
3. **Decide** (`edit/`). Most answers end here, with nothing written.
4. **Check it can be replaced.** A rename doesn't ask whether the old file is read-only, so an open for writing does. A
   file with a second name (a hard link) is refused, since the other name would keep the old content.
5. **Write the temp** beside it through `private_file`, open to nobody else, then give it the old file's owner, access
   list, extended attributes, and mode, in that order, and sync it. **An owner or group that can't be kept is a
   refusal** (`OwnerNotKept`), ❌ never a silent change: an app running as the old owner could lose its config. Extended
   attributes are best effort. On Linux the access list goes on before the mode, whose group bits would otherwise let
   the group in for a moment. Nothing of the folder's own default access list stays on the temp (`private_file`): such a
   mode would wake its entries, and let in somebody the old file kept out.
6. **Make the backup**, `<name>.cmdr-backup` beside the real file, with the same owner and permissions (on Windows the
   current user's alone). It's written like the temp and then published without replacing anything, so a crash leaves a
   temp, never half a backup. One that's there stays, whatever wrote it.
7. **Look again**: same link target, identity, permissions, and bytes, or `ChangedMeanwhile`. Between this look and the
   rename a change can still slip in; no system offers a rename that checks content.
8. **Put it in place**: a rename on macOS and Linux. On Windows `ReplaceFileW`, which keeps the old file's access list;
   a file another program holds open is `InUse`. ❗ It's given a side name for the old file, which is put back when the
   call fails: without one, error 1176 means the old file is already deleted
   ([its docs](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-replacefilew), read on
   2026-12-28). A new file is published without replacing one that appeared.
9. **Read it back**, or `NotConfirmed`.

A refusal after step 5 removes the temp, and the backup if this write made it: kept, it would be the one backup for
good, of a content that isn't the one the next write replaces. Only when the config itself is gone does it stay. Temps a
crash left are cleared by the next write over the config (`private_file::sweep_crashed_temps`), since they can hold
tokens. ❌ Not while the config is missing: on Windows one of them may be the old file itself.

**A new file is private** (`0600`, or the user alone on Windows): people put tokens into these.

## The public surface is capped

Fourteen root items, no public module (`scripts/check/checks/index-crate-isolation-ceilings.go`): `connect` and
`disconnect`, their answers (`Connected`, `Disconnected`, `Written`, `Backup`), `Problem`, `SeenEntry`, `App`, `Os`, and
`Folders`, `CmdrCommand` with `CommandPathProblem`, and `ClaudeCodeCommand`. Finding out which apps are installed is the
caller's.
