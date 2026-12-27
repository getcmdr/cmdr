# #2019: ⌃O opens an "Open with" menu, and each app can have a letter

Branch `m1/2019`, four commits on top of `ab8e9abd1c`. Built and tested by machine; nobody has pressed ⌃O in the real app yet.

**What changed**
- ⌃O opens a menu at the cursor row: remembered apps (last used first), macOS's other suggestions, "Other…". Digits 1–9 pick a row, 0 is "Other…", and an app's letter picks it. → offers "Set shortcut key…" and Remove. It's in the File menu under Open, and in the palette. macOS only, and the key can be changed.
- Lettered apps stay remembered and don't count toward the five. A taken letter moves at once. Old settings files load as they are.
- An app that's gone stays, dimmed; picking it shows a message and launches nothing. All launches go through `launch_with`.

**What I decided**
- The menu opens at once, and a key typed before the apps arrive is kept and pressed then.
- A folder inside an archive, a backup, or a repo's history is refused when you pick an app, with the reason.
- `launch_with` used to do nothing when no selected row had a file on this Mac. It now says so, in the right-click menu too.
- Left out: a "(default)" mark, letters on the Settings card, and usage stats. The design page didn't open for me, so I built from the issue text.

**New English texts** (also in all 13 translations, plus two `es-419` variants; the reference pile isn't on this account)
- "Open with" · "Shows apps to open the selected files with. Press a digit or an app’s letter to pick one."
- "Open 3 files with" (also folder/folders, item/items) · "{appName} (not installed)"
- "Other apps can’t open a folder from inside an archive, a backup, or a repo’s history. Copy it out first."

**Checks**
- Green: `clippy`, `bindings-fresh`, `svelte-check`, `svelte-tests-related`, both `eslint-typecheck` lanes, `jscpd-rust`, `rustfmt`, `rustdoc`, `module-pairs`, `module-cycles`, `demo-wasm`, `index-crate-isolation`. `--fast` too, with two warnings that need nothing from this change (a German text from before it, and a docs reminder).
- `rust-tests`: 25,314 passed; only the known Dock test failed. It ran before the last edit, a lint attribute that `clippy` has since compiled.
- Not run: `clippy-windows` (no Docker) and E2E. As a stand-in I compiled the app's Windows/Linux version of this menu on macOS, which found one lint stop, now fixed. Watch that lane in CI.

**Click through**: ⌃O opens and ⌃O closes, with no flicker · ⌃O then a letter, fast · a digit, 0, Enter, Esc · set, move, and clear a letter · Remove · an uninstalled app · a long app name (cut, full name in the tooltip) · several files, a folder, a mix · a file and a folder in a zip · search results · cursor on the last row · rebinding the key.

**Least sure**: ⌃O arrives through both the File menu and the window. The shared guard should drop the second press, but only the real app proves it. Next, the wording of the translations.

**Question**: Should the Settings card "Remembered apps" show letters too? I'd wait until someone asks, since the menu shows and edits them.
