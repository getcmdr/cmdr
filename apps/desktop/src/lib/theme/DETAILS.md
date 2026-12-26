# Theme (frontend): details

Read this before any non-trivial work here. The feature's design decisions (derivation shape, accent precedence, fonts
top level only, built-ins at AA): `crates/cmdr-theme/DETAILS.md` § Design decisions.

## The flow in one window

1. **Before the bundle**: the preboot (`src/app.html`, second inline script) reads `cmdr.theme.v2` from `localStorage`,
   checks `color-mix(in oklch)` and forced colors, picks the mode, re-validates every name and value, and writes
   `--theme-*`, the theme's font tokens, and `data-theme`. That's the no-flash path, at launch and when a child window
   opens.
2. **`initTheme`** (root layout `onMount`): subscribes to `cmdr-theme-changed`, reads `get_active_theme`, and listens to
   `prefers-color-scheme` and `forced-colors`. The main window also reports `{ colorMix, forcedColors }` to Rust
   (`set_theme_support`), at once and on every forced-colors toggle: until then Rust runs no watcher and paints no fill.
   An event that lands before the first read's answer wins over it (it's newer).
3. **Each answer, flip, or toggle → `paint()`**: one synchronous pass. It sets `data-theme-switching` on the root (the
   rule in `app-utilities.css` turns every transition off), removes stale `--theme-*` and theme font tokens (including
   what the preboot wrote), writes the new ones and `data-theme` (`light` / `dark`, the mode painting), with no style
   read in between, then reads one computed style to settle them, and lifts the attribute on the next frame. Then the
   `onThemePainted` listeners run.
4. **The main window writes the cache** on every adopted answer: both modes, the fonts (once: they're top level), plus
   the EFFECTIVE appearance (`system` when a policy overrides a forcing one). The house look (`payload: null`) clears
   it. Forced colors and old WebKit never touch it: they only stop applying it.

The payload is the truth; the cache only avoids a flash, and a stale one is corrected within one IPC round-trip.

## Fonts

- **Written inline, like the inputs, but as the real tokens**: `font` → `--font-system`, `pane-font` → `--font-pane`,
  `pane-font-size` → `--font-size-pane` (px ÷ 16 as rem, so the Text size slider still scales it), `pane-font-weight` →
  `--font-weight-pane`, `mono-font` → `--font-mono`. The key table names each token (`theme-keys.generated.json`), so
  `themeFontProperties` holds no list. Inline beats every look's value (the Windows look's Segoe UI and 12 px too),
  which is the point: a theme's font is the user's choice.
- **Fonts paint only with a mode**: a one-mode theme in its missing mode, forced colors, and old WebKit drop them with
  the colors, so "no theme" is the house look in full.
- **The grammar**: a stack is double-quoted names and bare lowercase generics joined by `, ` (`FONT_STACK`, no
  punctuation that could leave a string); numbers are rem or a three-digit weight (`FONT_NUMBER`); a token is one of the
  key table's font tokens exactly (`FONT_TOKEN`, generated from the key file), so a stale or forged cache can't set a
  house `--font-*` the theme doesn't own. The preboot carries the same regex literals (the token list spelled out in
  ES5), held together by `app-theme-preboot.test.ts`, which names the source to paste when the key table moves.
- **`theme-fonts.ts`** (main window, started by the main layout): every paint calls `syncPaneFont`
  (`lib/font-metrics/DETAILS.md` § Theme fonts and the font ID), and every adopted theme runs the availability probe:
  each named family's Canvas width against `monospace`, `serif`, and `sans-serif`, so a family resolves when it differs
  from any of them. A stack key (`font`, `pane-font`, `mono-font`) warns (`fontNotInstalled`, published as the `fonts`
  notes) only when NONE of its named families resolves, so a stack naming a face per OS is fine on each. No Canvas means
  no warning, never a false one. The payload carries no key positions, so the note points at no line. Decision/Why the
  probe runs here and not in Rust: Canvas measures what the engine really resolves, on every OS, with no `cfg`.

## What other modules read

- `accent-color.ts`: `themeAccent()` is its FIRST source (the theme's color, or `system` to follow the OS whatever the
  App color setting says; `null` under a policy pin on `appearance.appColor`), `paintsDarkNow()` its scheme, and
  `themeFieldColors()` the concrete `#rrggbb` pair `textSelectionFill` needs (its `fieldColors()` can't read a
  `color-mix()` string and would silently pick house values): the `background` and completion's `field-selection-text`,
  the ink `app-theme.css` paints selected field text in (`--color-text-on-selection`). That ink is the theme's `text`
  where some fill clears 3:1 on the field and 4.5:1 under it, else black or white (Retro blue's cyan on blue leaves
  none), so the two never disagree. It recomputes in `onThemePainted`, so the theme writes first.
- `settings-applier.ts`: the ONE appearance decision. `themeForcedAppearance() ?? theme.mode`, re-decided on every paint
  and every `theme.mode` change, deduplicated so a repaint that changes nothing sends no `setTheme`. Switching away from
  a forcing theme lands back on `theme.mode`.
- `child-window-material.ts`: `themeWindowFill()` for an opaque window's creation fill (before Rust's first answer, the
  cache stands in). See `src/DETAILS.md` § Window creation fill.

## The author's feedback loop

An author edits the theme file in their own editor with Settings closed; Rust's watcher re-reads each save and publishes
`cmdr-theme-changed` (`src-tauri/src/themes/DETAILS.md` § The watcher). Here:

- **The toast** (`theme-feedback.ts`, started by the main layout): every answer for a `file:` selection whose
  `toastProblems` aren't empty raises or updates ONE persistent warn toast (`THEME_TOAST_ID`): the file's name, the
  first problem with its line, column, and did-you-mean, how many more Settings lists, "Open file" (the themes folder's
  path from `open_themes_folder` plus the name, through `openFileInEditor`, so the user's editor wins), and "Show all
  problems" (Settings at the theme row). A clean answer, or one for the house look or a built-in, clears it.
- **What toasts**: every parse problem but a reserved-key note, and the host's read problems (`emptyFile`, `tooLarge`,
  `notText`, `notAFile`, `unreadable`, `fileMissing`): the latest save didn't fully apply. Status line only:
  `fileRenamed`, `missingAtStartup`, `folderMissing`, `tooManyFiles`, `unknownBuiltIn`: nothing the last save did. "Open
  file" drops out while the file is gone or renamed away.
- **"Reload theme"** (`view.reloadTheme`, `reloadSelectedTheme`): with no file theme selected it says so; otherwise
  `reload_theme`, then a clean answer says "Reloaded" in the same toast slot and problems raise the usual toast. It also
  starts the watcher when the themes folder appeared after the theme was picked.
- **The status line** in Settings > Appearance holds every detail: `lib/settings/sections/DETAILS.md` § The theme row.
- **Frontend problems** (a font that isn't installed, a low-contrast pair) are `FrontendThemeProblem`s
  (`theme-problems.ts`), produced in the main window, where the panes paint.
  `publishThemeNotes(selection, source, problems)` carries them to the status line through `localStorage` (the `storage`
  event reaches every other window); each source replaces its own list, and a list about another selection reads as
  empty.
- **MCP**: `set_setting` on `appearance.appColor` or `theme.mode` while the theme decides it (`settingSetByTheme`) is
  refused with `refusal: 'setByTheme'`, in the question's planning (`crates/cmdr-tools/src/ask_plans.rs`) and in the
  main bridge, since the write would change nothing on screen.

Decision/Why the notes travel through `localStorage`, not IPC: they're frontend findings about what the frontend
painted, Rust has no use for them, and a window opened later reads the current list at once.

## The contrast probe

A user theme warns, never blocks (the built-ins are gated at AA in CI instead, `scripts/check-a11y-contrast/`'s theme
tier). `theme-contrast-probe.ts`, started by the main layout, measures after every paint (a first apply, a save, a
scheme flip), off the critical path (after the next frame, then on idle), in the main window only, where the panes
paint. A paint that lands before a queued probe runs replaces it.

- **The pairs**: pane text, muted text (sizes and dates), cursor text, marked text plain, under the cursor, and under
  the other pane's cursor, error text on its tint, and the control outline (3:1; the rest 4.5:1).
- **Stand-ins, in the real panes**: a row state may be nowhere on screen and the list is virtualized, so each row pair
  builds a hidden `.full-list-container > .file-entry` with its state classes (`is-focused`, `is-selected`,
  `is-under-cursor`) and appends it to each real `.file-pane`: the shared row rules (`src/app-file-list.css`), the
  pane's own background, and its volume tint all apply for real. A cell paints in the token its real cell reads
  (`--color-selection-fg`, which the row rules swap per state; `--color-pane-text-muted`, the pane's own muted text), or
  inherits the row's color for a name. The page pairs go in `.page-wrapper`. Insert, read, remove: one synchronous pass,
  so no frame shows them. The worst pane wins.
- **Reading**: computed `color` (or `border-top-color`) and every ancestor's `background-color`, composited from the
  first opaque one down (over the theme's window fill if none is), by `computed-color.ts`, which reads what engines
  serialize a resolved `color-mix()` as (`color(srgb …)`, `oklch(…)`, `rgb()`). Ratios stay unrounded; Settings shows
  them rounded down (`theme-problem-copy.ts`), so a 4.47 reads "4.4:1, under 4.5:1".
- **Never a false pass**: panes not mounted yet (the theme paints before them at launch) → wait for them
  (`MutationObserver`, until they appear or the next paint); a color it can't read (a wide-gamut space) → that pair is
  left out and logged, never counted as passing.
- **Keys and lines**: each pair names the tokens it reads; its keys are the public keys feeding them, from the key file
  (`keysFeeding`). The line is the first of those keys the file set, the painting mode's section before the top level
  (`KeyStatus.at`). A built-in's lines would point into its own TOML, so it gets none.
- **Delivery**: `publishThemeNotes(selection, 'contrast', problems)`; an empty list when nothing paints clears it.

Decision/Why stand-ins over the real rows: reading a real row needs one in every state (a marked file under the other
pane's cursor rarely exists), and a real row carries modifiers (hidden, restricted, a portal) that would measure another
pair. The stand-ins sit in the real panes, so everything but the row itself is real.

## Decisions

- **Decision/Why names come from the payload**: completion adds inputs the key file doesn't list (`danger-text`, the
  `house-*` anchors), and all of them must reach CSS. The grammar check is what keeps a name safe; the key file stays
  the source for CSS coverage tests (`src/app-theme.test.ts`).
- **Decision/Why the module owns the scheme listener**: the accent recompute must read the new theme. Two listeners on
  the same media query fire in registration order, which no one controls across modules, so one owner paints and then
  calls back.
- **Decision/Why `data-theme` carries the mode**: the preboot and the module set the same value, and it shows in the
  inspector which mode paints. `app-theme.css` keys its dark blocks on it (`:root[data-theme='dark']`), never on
  `prefers-color-scheme`: a forcing `appearance` picks the mode itself, and WebKitGTK may not flip the scheme on
  `setTheme`, so a scheme-keyed dark block would paint light formulas over dark inputs.
- **Decision/Why the preboot needs no `hasColorMix` flag**: it probes `CSS.supports` itself. Under the dev override
  `VITE_CMDR_FORCE_OLD_WEBKIT` it still paints the cache, and the module drops it on its first paint.

## Tests

- `theme.test.ts`: apply, clear, per-mode re-pick, forced `appearance`, a policy override, forced colors live, old
  WebKit, rejected values, one-mode themes, the transition class, listener order, the cache's writer and lifetime,
  support reports, and every answer. Pins that only `--theme-*` and font tokens land inline, and the font mapping.
- `theme-fonts.test.ts`: the availability probe on a stand-in engine (one family resolves → quiet; none → one note per
  key; generics only → quiet; no Canvas → quiet).
- `apps/desktop/scripts/app-theme-preboot.test.ts`: runs the real preboot (present, absent, corrupt, tampered, below
  16.4, forced colors) and holds it to `theme-values.ts` and `theme-cache.ts`. `scripts/app-boot-guard.test.ts` sweeps
  every inline script for ES5.
- `theme-restricted-windows.test.ts`: the viewer's and queue's capability files stay as they were.
- `routes/window-route-coverage.test.ts`: the root layout alone calls `initTheme`.
- The contrast probe: `theme-contrast-probe.test.ts` (stubbed computed styles: pass, fail, compositing, the worst pane,
  missing panes and unreadable colors left unchecked, keys and lines, scheduling), `computed-color.test.ts`,
  `theme-problem-copy.test.ts` (ratios rounded down), and the E2E in `test/e2e-playwright/themes.spec.ts` (Retro blue
  lists none; a pale `text-muted` lists its line).
- The loop: `theme-feedback.test.ts` (what toasts, in place, the clears, Reload theme), `theme-notes.test.ts`,
  `ThemeProblemToast.a11y.test.ts` (every problem's words and the toast body, axe-clean and keyboard-reachable),
  `lib/settings/sections/ThemeStatusLine.svelte.test.ts` (every variant's English, file text as text), and
  `AppearanceSection.theme.svelte.test.ts` (the locked rows and the policy note winning).
- `accent-color.test.ts`, `child-window-material.test.ts`, `settings-applier-appearance.test.ts`: the three readers.
