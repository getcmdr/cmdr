#116, second half: ⌘C and ⌘X on a server or phone pane (MTP, ADB, SFTP, WebDAV, S3, NFS), and ⌘V of that anywhere in Cmdr. The first half (pasting into them) is on `main`. David's answers are in the issue's body, after each arrow, and they are the design:

- **No in-app clipboard.** ⌘C writes a format of our own to the SYSTEM clipboard: a version, the volume's stable identity (never a passing id), the paths, copy or cut. So the newest copy always wins, wherever it was made, and a copy in Finder replaces ours. No password, host key, or token in it. Other apps can read it: put in no more than the pane shows.
- **In other apps** a paste gives something harmless: the names as plain text, one per line. Not a file URL to a path that doesn't exist.
- **⌘X is the same write** with "cut": the paste is then a move, the same engine call as F6. The originals go only as F6 lets them go. After the paste the cut is used up only if the clipboard still holds our entry.
- **The toast** says the files can be pasted within Cmdr only, short, in the words of the messages around it.
- **Search results** that sit on a server or phone: the same thing if it falls out by itself, else leave today's message and say so in the report.
- Files from other apps "downloading in the background" (promised files): not part of this.

**What a paste must survive**: the drive is gone or needs a sign-in (say so, offer what F5 offers), it came back under another id, Cmdr restarted in between, a second Cmdr (dev build) wrote the entry, a broken or forged entry from another app. ❗ The entry is outside input: check every path like a path an agent hands in, and never let it name a local path or a volume the person can't open in a pane. A forged cut must not be able to delete anything without the person seeing what gets moved: decide how with the least fuss, and explain it in the report.

macOS, Windows, and Linux, each with its own clipboard code (see the paste half for where it lives). Start at `apps/desktop/src/lib/file-explorer/pane/file-operations/clipboard-operations.ts` and today's refusal messages; remove the texts nothing uses anymore. The clipboard's mock carries the new format for the tests.

Tests: per kind of volume like the ones beside, the conflict question, a move that fails halfway keeps its originals, every case under "survive". Texts in every language. Docs of the pane and the clipboard.
Report at most 40 lines with every new English text and what to click by hand.
