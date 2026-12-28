Build issue #1375: Finder tags, comments, and other extended attributes survive on Windows' NTFS drives, as alternate data streams. David said yes on 2026-12-28: stored the way Macs and NAS devices expect, the Modified date stays the same, and hidden data of other Windows programs isn't treated as tags.
- Names: the mapping macOS's SMB client and Samba's `vfs_fruit`/`catia` use, checked at their sources today, with fixtures for both directions.
- Dates: writing a tag never moves the Modified date, also when the write fails halfway. Which streams count as attributes: decide by a strict rule that can't sweep up `Zone.Identifier` or another program's stream, and write it down. Those stay with whatever carries them today.
- FAT, exFAT, and shares: say honestly per drive that it can't hold them, never per system. A link's own attributes, not its target's.
- ❗ Every write path that replaces, stages, or undoes a file still keeps its streams or says they're lost, as it does on a Mac.
- Un-ignore the Windows contract tests named in the issue, and prove it with the Windows lane (`BUILDER.md`), read to its last job. It gets a strict review. Report at most 30 lines.
