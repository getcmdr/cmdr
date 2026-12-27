Strict review of `holiday/qa-b41-followup` (base: `holiday/b42`; review only its own commits, don't rebase). Queue rows name a lone item; a permanent delete that meets several locked files names them and offers "Delete the others"; small texts.
- ❗ "Delete the others" is a delete for good. It must take exactly what the person selected, minus what is locked, looked at again right before: a file that got locked, unlocked, replaced by another of the same name, or added to a folder in between; a folder that holds a locked file deep inside; look-alike names; a link. Nothing deleted that the dialog didn't cover, and never a half-deleted folder without saying so. Try to break it with tests.
- Open question of the builder, settled by the lead: yes, keep the selection when the error dialog names locked items on other drives, since nothing was deleted. Build it if it's small.
- Names in queue rows never reach logs, error reports, or an agent's answer that didn't have them before.
- Read the English texts once as a person would; "in big.zip" also when the zip sits inside another.
- Report at most 30 lines, with what to click.
