# Open-with rules (frontend)

Cmdr's own rules for which apps open, view, and edit files with given extensions (#729, #2093): the Settings card's
helpers and the toast for a rule whose app is gone. Backend: `crates/cmdr-file-tools/src/open_rules/`, which owns the
list, its file, and every check. The card itself is `apps/desktop/src/lib/settings/sections/OpenRulesCard.svelte`. Each
role has its opener: Open in `apps/desktop/src/lib/file-explorer/pane/opening/default-app-open.ts`, View in
`view-in-app.ts` beside it, Edit in `apps/desktop/src/lib/text-editor/open-file-in-editor.ts`.

## Module map

- The IPC is `#lib/tauri-commands` (`open-rules.ts`, plus `openFileIgnoringRules` and `viewInApp`), gated on
  `hasCapability('openWithRules')`.
- **`rule-editor-model.ts`**: pure. A rule's apps by role, the extensions field, an app chooser's rows.
  **`refusal-message.ts`**: words a typed `OpenRuleRefusal`.
- **`open-rules-settings-link.ts`**: the card's anchor and the Settings deep link. **`RuleAppMissingToastContent`**: the
  app-is-gone toast's body. **`rule-set-bridge.ts`**: the menu's "Cmdr rule for .ext files" toast.
  **`enter-browses.ts`**: which of a rule's types Enter browses inside, and Open in app's live key.

## Must-knows

- **A rule has up to three apps: `open`, `view`, `edit`, at least one set.** With none for a role, files go where they
  would with no rule: the default app, Open in app, or the app in "Edit files in". F3 stays Cmdr's viewer.
- **The backend validates and owns the list; the frontend only normalizes and renders.** Every write answers the whole
  new list, and the card renders THAT, never its own guess. ❌ No second validator here.
- **A rule's app being gone opens NOTHING**, whatever its role, never another app in its place. The toast's "Open in
  {app}" is the only way past it, one file at a time.
- **An Open app never gets Enter on a type Enter browses** (`.zip` set to Browse): only Open in app (⇧⏎) and Open use
  it. The rule toast and the card's row say so, naming the LIVE key (`enter-browses.ts`), ❌ never a literal ⇧⏎.
- **Refusals are typed (`kind`), words are ours.** ❌ Never read a message from Rust.
- **`open-rules-changed` carries the whole list**: Settings follows it, so the context menu's "Cmdr rule for .ext files"
  shows up live.

Flows and decisions: `DETAILS.md`.
