Strict review of #116's second half: ⌘C and ⌘X out of server and phone panes, on the system clipboard, and ⌘V of that anywhere in Cmdr. The task was `briefs/116-copy-out.md`; the builder's report is the branch's last commit.

The clipboard is written by any app on the computer, and a cut ends in deletes. So:

1. **A forged entry**: from another app, a web page (what can a browser put on the clipboard?), a copied document. Which paths, which volumes, how many items, how long, which Unicode; `..`, empty parts, a root, a drive that's local after all, a path inside an archive on a server. What can it make Cmdr do before the person has seen anything: connect somewhere, sign in, read, ask a server for a listing?
2. **The digest that lets our own cut move without a dialog**: can another entry pass for it, does a second paste, a restart, a second window, or a second Cmdr break it, is it dropped when the clipboard changes hands?
3. **The dialog for any other move**: does it name what goes and from where clearly enough, is an early Enter or Space really dropped, and does "Skip confirmation" or an agent's tool have a way around it?
4. **The cut's end**: only after everything moved, only our entry; a move that was canceled, half done, or skipped by a clash; a cut pasted into its own folder.
5. **What the entry tells other apps**: names and paths only. The volume's id is a SHA-256 of its stable id: can that be guessed back into a host and a user name? If yes, give it a key of this installation's own.
6. **What still has to work**: Finder's files into Cmdr and out, text, pictures, "paste content as a file", clipboard managers, Universal Clipboard, a copy inside a text field. On Linux, ⌘C on a local file leaves an earlier server copy in place: the builder calls it a limit. Fix it if it's small, since a paste would then move or copy the wrong files.
7. The six new texts, in every language.

Fix what you find, a failing test first. Checks: the crates and Vitest files it touches, `clippy`, `clippy-windows`, `svelte-check`, both `eslint-typecheck`s, `--fast`. Name each lane, never `pnpm check rust`. Report at most 45 lines, verdict first, with what to click by hand on a Mac and on Windows.
