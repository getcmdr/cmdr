# cmdr-agent-connect

Adds, replaces, and removes ONE entry, `cmdr`, in an agent app's own MCP config (#1996): Claude (desktop), Codex, and
GitHub Copilot; Cursor isn't offered yet. For Claude Code it only builds the command that does it. No `tauri`, no
user-facing text, and nothing calls it yet.

❗ These files belong to other apps, and people wrote in them, tokens included. Review a change here as data-safety
code.

## Module map (`src/`)

- `apps.rs`: each app's file per OS, format, and entry fields. `command.rs`: the program the entry starts, and Claude
  Code's arguments. `problem.rs`: every refusal, typed.
- `edit/`: bytes in, bytes out, no disk. `json.rs` and `toml.rs` find spans, `members.rs` edits inside braces, and
  `mod.rs` decides and reads the result back.
- `write.rs`: the only module on the disk: `connect`, `disconnect`, the backup. `platform/`: owner and replace per OS.

## Must-knows

- **An edit is splices into the original text.** ❌ Never print a parsed value back (`serde_json`, `toml_edit`): it
  loses comments, a BOM, or line endings. `edit::finish` rereads the result and refuses unless only our entry differs.
- **A `cmdr` entry that isn't exactly ours is never touched without a yes**, and the yes is the `SeenEntry` the person
  was shown: a yes to that text. ❌ Never turn it into a `bool`, or an entry that changed since is lost unseen.
- **An app's facts come from its own docs, dated in `DETAILS.md`.** Unclear, or read as a search excerpt only, means
  `None` (Claude on Windows, Cursor), ❌ never a guess.
- **The order of a write is the safety**: a private temp, the old file's owner and permissions, the backup, the last
  look, the replace, the read back. The backup gets its name only when it's whole. `DETAILS.md` § "A write, step by
  step".
- **Every `Problem` but `NotConfirmed` means the config is as it was**, with no temp left. Keep that.
- **`SeenEntry::text` can hold a token**: show it, ❌ never log it. No `Problem` carries a path or content.
- **No code or test looks at a real home folder or the environment**: folders come in as arguments, and tests use
  `TestDir`. They step in at a `Step`, ❌ never with a sleep.
- **One call at a time** (`ONE_AT_A_TIME`): a second one would clear the first one's temp as a crash leftover.
- The public surface is capped (`index-crate-isolation`): argue a new item in `DETAILS.md` first.

Sources, formats, and decisions: `DETAILS.md`. Read it before any non-trivial work here.
