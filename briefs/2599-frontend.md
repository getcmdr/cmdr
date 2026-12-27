Issue #2599, one area: the desktop frontend, `apps/desktop/src/lib` and `apps/desktop/src/routes`, without `lib/file-operations`, `lib/search`, `lib/sync`, and `lib/intl/messages`, which other branches change now. Follow the issue's own list: dead code, needless complexity, duplicates.
- `knip` already finds unused exports. Look for what it can't see: component props nobody passes, options that always have one value, branches that can't be reached, wrappers that only forward, settings and IPC commands nothing uses, the same helper written twice.
- First list what you found (file, line, proposal), then fix only the clear wins, in small commits. Nothing a person sees, hears through VoiceOver, or can press may change.
- Never remove a guard or a rare-case branch because no test reaches it: list it. Leave names, comments, and formatting alone.
- Report: lines removed, what you left and why, decisions with a recommendation as a plain list, at most 40 lines.
