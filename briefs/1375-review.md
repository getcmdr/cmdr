# Strict review: #1375, Finder tags and other Mac attributes on Windows drives

Branch: `holiday/1375-windows-tags`. Its report is the body of its last commit. It writes into people's files on NTFS, so look hardest at what could damage or lose something:

1. **Never the file's own data.** Can any name, however odd (`:$DATA`, a colon, trailing dots or spaces, reserved device names, Unicode look-alikes), make a write or a remove hit the main stream or another program's stream (`Zone.Identifier` above all)? Test the mapping with hostile names from an archive or a server.
2. **A failed write**: the old value back, dates and the read-only flag as before, no half-written stream. What's left after a full disk, a cancel, or a drive that leaves?
3. **Moves**: an attribute that can't be stored is counted, and then the original stays. Is that true on every path in the report, and does "says yes until its first good listing" ever let a move delete an original whose attributes were lost?
4. **`com.apple.quarantine` alone no longer counts as lost.** Make sure that a downloaded app doesn't silently lose its "downloaded from the internet" mark in a move back to a Mac, and that nothing else is hidden with it.
5. **macOS and Linux**: attribute writes answer `NotSupported` now. Follow every caller that told I/O errors apart.
6. **Speed**: listing a big folder on NTFS or a share must not open every file for its streams, unless it did before.

Decided: keep `user.`; other apps' names stay counted as lost. The two documented gaps (NTFS to a server, Compress on Windows) aren't this branch's job, but the docs have to be right about them.

Cloud machine: quick checks only, and `clippy` for Windows on the touched crates. Start the Windows lane on your last commit.
