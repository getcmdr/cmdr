Strict review of `holiday/1996-config-writer`: a crate that edits other apps' settings files. The builder's brief is `briefs/1996-config-writer.md`, its report the branch's last commit.
- ❗ The rule to break: every byte that isn't our own `cmdr` entry stays, and no failure at any step leaves the file missing, half written, readable by others, or older than it was. Try hostile and odd files (duplicate keys, comments, BOM, CRLF, no newline at the end, huge, deep, `cmdr` inside strings or other objects, TOML in every table style, links, hard links), a crash between any two steps, the app writing at the same moment, and Windows' `ReplaceFileW` when it fails.
- A fuzz or property test for "add, then remove, gives the same file" and "everything else unchanged", if there's none.
- The command for Claude Code: no shell, no way for a path to become another argument.
- Check each app's facts again at its own docs; what only search excerpts say gets marked in `DETAILS.md` as unproven, and its app doesn't get offered.
- Open questions: all three recommendations are fine. Report at most 30 lines.
