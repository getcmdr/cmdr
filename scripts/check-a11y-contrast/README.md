# check-a11y-contrast

Design-time contrast checker for the Cmdr desktop app: WCAG 2.2 AA (the primary gate) plus an enforced APCA Lc-45
perceptual floor.

## Why

Our E2E axe-core tests flake on `color-contrast` rules because axe + webkit2gtk + chained `color-mix(var(...))`
sometimes disagree on the effective pixel color. The design tokens themselves are deterministic, though, so we can
verify contrast at build time without a browser.

This tool is tier 1 of a three-tier a11y strategy:

1. **tier 1 (this tool)**: Static analysis of design tokens + scoped CSS. Millisecond runtime, no browser.
2. **tier 2**: Visual regression snapshots (future).
3. **tier 3**: E2E axe-core for structural a11y (ARIA, focus, labels).

## Run

```bash
# Direct
go run ./scripts/check-a11y-contrast

# Via check runner
pnpm check a11y-contrast

# Verbose (warnings from unresolvable values + the full APCA advisory detail)
go run ./scripts/check-a11y-contrast -- --verbose
```

Exit code 0 on clean, 1 on any violation (a WCAG pair below threshold OR an APCA pair below the Lc-45 floor). Unmodeled
`opacity` dimming (see "Opacity (detect, don't compute)" below) is a third, advisory category: always printed, never
part of the exit code. A stale entry in its per-element exemption lists does fail the run, though, and it's the one
thing here you can fix without looking at a single color.

## What it checks

For every element selector in every `.svelte` `<style>` block (and global rules in `app.css`), when the selector sets
both a text color and a background, the tool:

1. Resolves `var(--foo)` chains (including fallbacks `var(--x, #fff)`).
2. Evaluates `color-mix(in srgb, ...)` and `color-mix(in oklch, ...)` exactly.
3. Composites translucent colors over `--color-bg-primary`, or over a file's own surface where `translucentBackdrops`
   (`backdrops.go`) names one: the command menu's rows sit on the menu surface, which the Windows look paints with
   WinUI's light acrylic even on a custom theme's dark canvas. A test fails an entry whose file stops painting it.
4. Computes WCAG 2.2 contrast ratio for light and dark mode separately.
5. Flags pairs below 4.5:1 (normal text) or 3:1 (large text: ≥24px, or ≥18.66px with weight ≥700).
6. **Accent matrix**: for any pair whose resolution depends on `--color-accent` (directly or via a derived token like
   `--color-accent-hover`, `--color-accent-text`, `--color-age-*`, `--color-size-*`), re-evaluates under every runtime
   accent variant `accent-color.ts` can produce (the 8 macOS system accents + Cmdr gold), and reports the worst case.
   The variant name is shown in the violation line as `accent=<name>`. Without this pass, the check would only validate
   the static `app.css` fallback (`#d4a006`) and silently miss issues that surface when the user's macOS accent is Apple
   Blue, Purple, Graphite, etc. See `accent_matrix.go` for the variant list.

The rule walker pairs `color` and `background`, full stop: it has no notion of CSS `opacity`, so a translucent text
color composited via `opacity` is invisible to steps 1-6 above. A separate pass, `AnalyzeOpacity`, flags any such rule
it can't otherwise account for — see "Opacity (detect, don't compute)" below.

In addition to the rule walker, four text scenario synthesizers (plus one non-text pass, below) cover cases where the
text color and the background are set on different selectors — cases the walker can't pair on its own:

- **Row state matrix** (`row_state_matrix.go`): the file-list's selected-row text colors (`--color-selection-fg` and the
  `--color-size-*-selected` mixes, on `.is-selected` descendants) and its unselected-row text colors (today:
  `--color-pane-text-quiet`, shared by the hidden-entry dim and the TCC-restricted row treatment, and
  `--color-pane-text-muted`, the sizes and dates) are both set on a descendant selector while the row bg is set
  elsewhere (the pane, the stripe rule, or the cursor rules). The synthesizer composites the bg the row will actually
  render with — pane tint × stripe × cursor state × accent variant — and pairs each text role in `rowRoleGroups` against
  it. It sweeps twice: the default look, and the macOS Increase contrast look (the `html.increase-contrast` token
  blocks, which raise the pane tints to 15% / 25% and deepen the light reds); the tint share comes from
  `--pane-tint-fg-pct`, never a constant. About 2000 pairs evaluated; worst-case-per-(role, mode, tint, variant, tier)
  reported, the Increase contrast ones tagged `[increase-contrast]`. Mirrors the selection-fg cascade in `app.css`
  (primary → cursor → fallback) for selected roles, so the synthesizer's verdict matches what the runtime actually
  paints.
- **Dropdown ancestor-bg matrix** (`dropdown_states.go`): hand-listed `(descendant-text-var, ancestor-bg-var)` tuples
  for cases where bg comes from an ancestor selector and `[data-highlighted]` (the dropdown options today; designed for
  easy extension). Runs every entry against the accent matrix + both modes. Each tuple supports a `FgExpr` / `BgExpr`
  escape hatch (an arbitrary CSS expression instead of a single var) so a pair can model an `opacity` composite (via a
  `color-mix(..., transparent N%)` term) or a tint-over-surface bg.
- **Query dialog states** (`query_dialog_states.go`): the Search / Select dialogs' fg-on-bg pairs that span selectors or
  fold through `opacity` and the rule walker can't see: the `ToggleGroup` "AI" badge + shortcut hint, the under-cursor
  result row's muted columns on the accent-tinted cursor bg, and the footer shortcut hints (on the dialog surface and on
  the primary button). Reuses the `dropdown_states.go` scenario type and accent-matrix sweep.
- **Toast states** (`toast_states.go`): the toast frame's text roles (the message on `--color-text-primary`, the age
  label on `--color-text-tertiary`) on each level's tinted surface, which `ToastItem.svelte` sets on `.toast.<level>`
  while the text colors live on their own selectors. Same scenario type and sweep.

One pass measures marks rather than text:

- **Non-text states** (`non_text_states.go`, `row_mark_states.go`, WCAG 1.4.11): the edges and marks that carry a
  control's shape or state, at 3:1 against what they sit on, in both modes and across the accent matrix. Each scenario
  names its looks: the default, Increase contrast, and Differentiate without color (the
  `html.differentiate-without-color` block in `app.css`, `VarTable.WithDifferentiateWithoutColor`). A look is either
  GATED (3:1, joins the WCAG gate) or MEASURED (a cue kept subtle there by design, printed under `--verbose` only).
  Surface marks: the text field edge (`--color-field-border`), the focus ring and the focused field's edge
  (`--color-focus-ring`, `--color-field-border-focus`, both the accent shaded per accent by `focusRingShadeHex` in
  `accent_contrast.go`), the ring's ink layer (`--color-focus-ink`), and the tab accent bands (`--color-tab-band*`). Row
  marks, swept over pane tint × row state like the row matrix: the marked-file bar (the `--color-selection-fg` cascade)
  and the focused and unfocused cursor hairlines (`--color-cursor-outline*`; the unfocused one dashes under Increase
  contrast and Differentiate without color). An unresolvable token fails rather than skips. These findings stay out of
  the APCA floor, whose Lc scale is for text.

## Opacity (detect, don't compute)

The rule walker pairs a `color` and a `background` declared on the SAME selector; it has no notion of CSS `opacity` at
all, so a rule like `.foo { color: var(--color-text-primary); opacity: 0.6; }` composites a translucent glyph against
whatever is behind it at runtime, and the walker never evaluates the result. This is a real hole, not a theoretical one:
a hidden/restricted file-list row composited to about Lc 44 in dark mode (under the enforced APCA floor) via exactly
this pattern, and nothing caught it for as long as it shipped (fixed in `4cdc00c0a`, converted to the
`--color-text-quiet` token).

Rather than resolve the CSS cascade to compute what an `opacity` rule actually composites against (which needs a
browser, the thing tier 1 exists to avoid), `opacity_check.go` detects the gap instead: `AnalyzeOpacity` reports any
rule with a static `opacity: N < 1` UNLESS it's one of:

- **A disabled or inactive UI component** (`opacityInactiveSelector` in `opacity_check.go`): `:disabled`, `[disabled]`,
  `aria-disabled`, `data-disabled`, `data-gated`, `[inert]` (no focus, no clicks, hidden from assistive tech: style the
  dimming off the attribute itself, so it can't drift from the state), or a `.disabled` / `.is-disabled*` / `*-disabled`
  class — plus the same three shapes for `unavailable` (`.volume-item.is-unavailable`, a device the daemon lists but
  can't use). WCAG 1.4.3 explicitly exempts inactive components, and this is where most of the codebase's `opacity`
  dimming lives.
- **Transient drag-in-progress feedback** (`opacityIsDraggingFeedback` in `opacity_check.go`): a selector containing
  `is-dragging` (the ghosted row at the drag source, for example `.favorite-item.is-dragging`) or `cannot-drop` (a drop
  target signaling a refusal, for example `.drag-overlay.cannot-drop`). Both dim ONLY while a pointer drag is in flight;
  WCAG 1.4.3's "incidental text" carve-out covers momentary UI feedback like this the same way it covers a hover tooltip
  or an animating toast.
- **A hand-verified non-text element** (`opacityDecorativeAllowlist`): an `<Icon>` wrapper, an empty CSS-shape status
  indicator (a colored dot/bar/swatch with no child content), or an aria-hidden punctuation divider with no
  informational content. None of these render a text glyph, so this checker's text-contrast scope doesn't apply. Each
  entry was verified by reading the component's markup, not guessed from the class name — see "Add a new opacity
  exemption" below.
- **Already hand-modeled** by a scenario synthesizer (`opacityModeledElsewhere`), so it isn't double-reported.
- **`opacity: 0`**: renders nothing, so there's no visible glyph to have a contrast ratio against anything (the CSS
  idiom for "hidden until `:hover`/`:focus`/a state class reveals it," not a dimmed-but-readable case). The revealed
  state is a separate rule, evaluated on its own merits.

A reported finding isn't a computed WCAG/APCA verdict like `Finding` (there's no FG/BG/ratio to show): it's a structural
"the walker can't see this" flag. The fix is one of the two the message states: express the dimming as a color token (so
the walker's normal color/background pairing sees it) or hand-model the composited pair in a synthesizer. Converting a
survivor to a color token is what promotes it into the set the WCAG/APCA gate actually verifies — it doesn't just quiet
this check, it makes the pair provably fine (or catches it if it isn't).

**Advisory, not a hard gate** — unlike the WCAG violations and the APCA Lc-45 floor, which stay hard failures.
`AnalyzeOpacity` reports what the walker _can't verify_, not a computed failure: a reported rule might be a real
contrast bug (the file-list row above genuinely was) or might be perfectly fine once you look at what's actually behind
it — the tool has no way to tell the two apart without a browser. Blocking every build on that would be
indistinguishable from blocking on noise, so opacity findings never fail the exit code (for a direct `go run` or through
the check runner). They're always printed, though — every run, in full, with no allowlist or baseline that can quiet an
entry — so they stay visible until someone looks and either converts the rule or hand-models it. See
`scripts/check/checks/desktop-svelte-a11y-contrast.go` for how the check runner surfaces this as a `warn` (yellow, not
red; doesn't fail `pnpm check`) via a `CMDR_A11Y_OPACITY_STATUS_FILE` side channel — `go run` collapses any non-zero
exit to 1, so the exit code alone can't tell "clean" apart from "clean of hard failures, but opacity findings remain."

**A stale exemption entry IS a hard failure.** The two per-element lists (`opacityDecorativeAllowlist` and
`opacityModeledElsewhere`) match on `(file-suffix, selector)`, so extracting a component, renaming a class, or dropping
the `opacity` unhooks an entry, and nothing about that is visible: the element comes back as a plain finding with
nothing pointing at the hand-verified reason that used to cover it. That happened to four entries at once when
`ConnectionDot.svelte`, `UsbSpeedDot.svelte`, and `VolumeChooserMenu.svelte` were extracted out of
`VolumeBreadcrumb.svelte`, and it read as four new a11y regressions. So the run tracks which entries actually excused a
dimmed rule and fails on any that excused nothing, printing each one's `why` text (`StaleOpacityExemptions` +
`ReportStaleOpacityExemptions`). Unlike the findings, this needs no browser to be sure of.

Two details that keep the failure trustworthy:

- An entry whose element also picked up a `:disabled` or `.is-dragging` marker counts as **used**, not stale: the use is
  recorded before those earlier skips. It's redundant today and load-bearing again the moment the other marker goes
  away, so calling it stale would walk someone into deleting a real exemption.
- A rule that no longer dims (no `opacity`, or `opacity: 1` / `opacity: 0`) is **not** a use, even when its selector
  still exists. There's nothing left to excuse.

Fixing one means finding where the element went and repointing the entry, or deleting it. Re-read the markup first: the
`why` text says what was true when someone last looked, and it isn't proof the element is still decorative.

Only literal numeric `opacity` values resolve (`parseOpacity` in `parser.go`); `var(...)`, `calc(...)`, and other
non-literal values are left unparsed rather than guessed (none exist in the codebase today).

**File coverage**: this pass also walks every `.css` file under `apps/desktop/src` (not just `.svelte` components and
`app.css`), since a global stylesheet like `app-field.css`, `app-file-list.css`, or a component-local
`filter-popover.css` is imported directly by `+layout.svelte` rather than scoped to a component and the WCAG rule walker
below doesn't reach it. The WCAG/APCA gate's own file scope is unchanged; only the opacity check sees these extra files.

## The house cascade

`cascade.go` reads `app.css` and the token files it `@import`s (each at the import's place in the source order) into one
list of root custom property declarations, each with its selector's real specificity, its source order, and whether it
sits in the dark `@media`. A var table (`VarTable`) is that cascade resolved for one **look** (`Look`) in both modes:
among the declarations whose selector matches the look, the highest specificity wins, then the latest. So
`:root[data-look='windows']` (0,2,0) beats `html.increase-contrast` (0,1,1) wherever it sits, as in the browser.

The looks (`AllLooks`, 432 of them, times two modes) are every combination of the root switches:

- The `<html>` classes `increase-contrast`, `differentiate-without-color`, and `reduce-transparency`.
- `data-size-colors` (`rainbow`, the default, `app`, `none`) and `data-date-colors` (`app`, the default, `wilting`,
  `none`), incl. the dark Wilting block.
- The platform look: macOS, the Windows look (`data-look='windows'`, from `app-controls-windows.css` and the menus' and
  type sheets), and the Windows look with Mica (`data-window-material='mica'`, `app-window-material.css`).

`HouseLook` is the default one; `VarTable.WithLook` (and `WithIncreaseContrast` / `WithDifferentiateWithoutColor`)
re-resolves a table for another. A hand-built table (`NewVarTable`, in tests) has no cascade, so those return it as is;
a test that needs variant blocks writes them as CSS (`withVariantCSS` in `cascade_test.go`).

A **root token block** is a compound selector on the root element in this grammar: `:root` or `html`, then any run of
`:root`, `.class`, `[attr]`, `[attr='value']`, and `:not(<one of those>)`, with the classes and attributes above (plus
`data-force-old-webkit`, which no modeled look sets, and `data-theme`, presence only, which the theme layer sets). A
rule on any other element (`.file-entry.is-selected { --color-selection-fg: … }`) is a component rule the walker and
synthesizers own. At-rules:

- `@media (prefers-color-scheme: dark)`: dark only. `@layer`: transparent.
- Left out, since no modeled look applies them: forced colors (`@media (forced-colors: active)`, inside
  `@supports (forced-color-adjust: none)`; not themeable, and the theme layer steps aside under them) and the old-WebKit
  fallbacks (`@supports not (color: color-mix(…))` and `[data-force-old-webkit]`; `scripts/check-css-fallbacks/` covers
  them).

**Loud on purpose**: a root block outside the grammar, or inside an at-rule the model doesn't know, fails the run if it
sets a `--color-*` token (`cascade.go: … sets --color-x …; model it in cascade.go`). A silent skip is how a variant goes
unchecked. Such a block that sets only other properties (`:root:not([data-overlay-title-bar])`) is ignored. A new switch
means a new `Look` field, a `rootClasses` / `rootAttributes` entry, and a place in `AllLooks`, `Look.Key`, and
`lookSwitches`.

The resolver also evaluates an `rgb()` over custom properties with a `calc()` alpha (the glass fill,
`rgb(var(--glass-rgb) / calc(0.45 + 0.47 * var(--glass-tint)))`): `var()`s substitute as text, and `calc()` takes
unitless `+ - * /`.

## Theme layer

`theme_layer.go` layers a theme stylesheet (custom themes, #1632) over the house cascade the way the app loads it: the
house sheets first, the theme sheet last, and the theme's `--theme-*` inputs inline on the root.

- **API**: `ParseThemeCSS(name, css)` → `*ThemeSheet`; `house.WithTheme(sheet, inputs)` → a `*Cascade` whose `Table`
  (and `VarTable.WithLook`) resolve the themed look in any look and mode, so every matrix runs on it unchanged.
  `ThemeInputs` maps a mode to its inputs, keyed by public theme key (`background` seeds `--theme-background`), each a
  CSS color (Rust's completed payload, `#rrggbbaa`).
- **Per mode**: a mode with inputs has `data-theme` set and its inputs inline (inline outranks every selector, so a
  sheet can't shadow an input). A mode without an entry has no theme: `data-theme` is absent and the house resolves
  untouched, which is how a one-mode theme behaves in its other mode.
- **Theme selector grammar**: the house grammar with every block gated. Each selector is a root compound that tests
  `[data-theme]` (never negated), bare for both modes or `[data-theme='dark']` / `[data-theme='light']` for one, plus
  any house classes and attributes; blocks declare custom properties only; no at-rule. The theme module sets
  `data-theme` to the mode it paints, which a forcing `appearance` picks whatever the OS scheme says, so the house's
  dark media query follows the OS scheme while the sheet's dark blocks follow `data-theme` (`Cascade.valuesUnder`
  resolves the two apart, as under a forced-dark theme on a light OS). So the variant shapes are `:root[data-theme]`
  (and its `='dark'` twin), `.increase-contrast` (both modes), `.differentiate-without-color`, `.reduce-transparency`,
  `[data-size-colors='…']`, `[data-date-colors='…']`, `[data-look='windows']` (both modes), and
  `[data-window-material='mica']:not(.reduce-transparency)`. Anything else fails the parse, color or not: an ungated
  block would move the house look, and a silent skip is how a variant goes unchecked. No forced colors (the theme module
  drops `data-theme` under them) and no old-WebKit blocks (themes are off there).
- **Specificity traps** the theme sheet must answer with its own variant blocks: `:root[data-theme]` (0,2,0) beats house
  `html.increase-contrast` (0,1,1) and ties the Windows look's `:root[data-look='windows']` (0,2,0), winning on source
  order, so a bare theme block flattens both; Mica's (0,3,0) beats it, so there the theme loses. A
  `:root[data-theme].increase-contrast`, `:root[data-theme][data-look='windows']`, or
  `:root[data-theme][data-window-material='mica']:not(.reduce-transparency)` block restores each (pinned by
  `TestThemeLayerVariantBlocksRestoreWhatABareBlockFlattens`).
- **Fixtures**: `testdata/theme-layer/house.css` (one block per house variant shape) and `theme.css` (one per theme
  grammar shape).

### The real sheet: anchors, parity, and the mix cross-test

`theme_parity_test.go` layers the real `apps/desktop/src/app-theme.css` over the real house, seeded from
`testdata/builtin-themes.resolved.json` (which `cmdr-theme` generates: the house, each built-in, and the edge themes).

- **House anchors** (`theme_anchors.go`, `BuildHouseAnchors`): a sheet declaration whose value is
  `var(--theme-house-<id>, <formula>)` (past any explicit key in front) is an anchor. Across every look and mode where
  it wins, its value per mode comes from the house snapshot, and its reads are the `--theme-*` inputs the formula names,
  through any sheet token it names. It fails on an anchor holding two values in one mode (split the block), one formula
  already landing on the house value everywhere (unneeded), one reading a house token the sheet doesn't set (the live
  accent has no single house value), one anchor on two tokens, or one anywhere but a whole value.
  `TestHouseAnchorsMatchTheSheetAndTheGolden` keeps `crates/cmdr-theme/house-anchors.generated.json`, which completion
  embeds, in step. After a sheet change: `CMDR_BLESS_GOLDEN=1 go test -run TestHouseAnchorsMatchTheSheetAndTheGolden .`
  here, then `CMDR_BLESS_GOLDEN=1 cargo nextest run -p cmdr-theme` (its house entry carries the anchors).
- **House parity** (`TestThemeSheetFedTheHouseInputsReproducesTheHouseLook`): the house inputs, anchors included, land
  on the snapshot EXACTLY for every themeable token in every look and mode. A miss is a formula to fix or an anchor to
  add; there's no tolerance and no per-token exception.
- **Every completed theme resolves** every themeable token in every look it paints
  (`TestEveryCompletedThemeResolvesEveryToken`): completion fills every input the sheet reads without a fallback.
- **The mix cross-test** (`TestCompletionTintsMatchTheSheet`): each mix a Rust contrast pick targets (`tints` in the
  generated file: the status tints, the portal tint, the toast fills, the unbumped control border) paints the same color
  through the sheet's formula, anchors left out, within one step of 8-bit rounding, for every completed theme.

## Theme tier

`theme_tier.go` gates the custom themes (#1632) at WCAG AA in the main run, beside the house look. Every theme in
`testdata/builtin-themes.resolved.json` but the house entry (the built-ins and the synthetic edge themes, all completed
by `cmdr-theme`) is layered over the real house through the real `app-theme.css`, and the run:

- **Proves its inputs first** (`checkThemeTierInputs`): the house entry's anchors are the ones the sheet and the live
  house imply (`BuildHouseSnapshot`, `BuildHouseAnchors`), and house parity holds in every look. Either failing means an
  unblessed sheet or app.css change, and stops the run with the bless steps.
- **Walks every component rule per theme**, as the main run does for the house, and **runs the synthesizers**: the
  row-state matrix, row marks, non-text marks, toasts, the dropdown and query dialog pairs, and every size palette, in
  each mode the theme paints (a forcing `appearance` paints one: Retro blue is checked dark only, and the summary line
  says so), on macOS and under the Windows look (`themeTierLooks`). Increase contrast and Differentiate without color
  ride along as each pass sweeps them. The surface marks skip the Windows look, as for the house: its field edge is
  WinUI's hairline, with the 3:1 on a bottom stroke they don't model.
- **Paints the accent as the app does** (`Cascade.WithRuntimeAccent`): a theme's own accent writes the accent tokens the
  way `accent-color.ts` does, and no accent matrix runs; without one, the App color's matrix runs from Cmdr gold.
  app.css's static accent tokens are the house's first paint only. Parity and the anchors leave this off.
- **Names the theme** in each line (`theme=retro-blue`, `theme=classic-gray, look=windows`).

Gated at AA, component pairs included; the APCA floor stays the house look's (built-ins ship at strict AA,
`crates/cmdr-theme/DETAILS.md` § Design decisions). A failure is fixed in the built-in's TOML, a sheet formula,
completion, or the component (one reading a token the theme layer doesn't derive), never by an exemption.

The row-state matrix's muted role, `--color-pane-text-muted` (sizes, dates, extensions, the trailing action row), runs
for the house look and every theme alike, on every row bg, the focused cursor included, where a theme's `cursor-text`
takes over (`cursorText`). The house value is a mix toward the primary text because the plain `#666666` fell under AA on
the purple-accent cursor over a tint (3.82:1 at worst, on brown; verified with this checker, 2026-12-15).

The row matrix and the row marks read the pane twins, not the window tokens they alias: the quiet role is
`--color-pane-text-quiet`, the stripe `--color-pane-stripe`, and the unfocused cursor fill
`--color-pane-cursor-inactive` (`rowCursorFill`), as `app-file-list.css` and the list views paint them. So a theme with
dark panes in a light window (the `edge-dark-panes-in-a-light-chrome` sweep) is measured on its real pane. The house
aliases keep the house verdicts identical, and a hand-built test table without a twin falls back to its source
(`paneTwinSources`, like `paneBase`).

Two model details the tier needed, both pinned by tests:

- A cascade table holds each mode whole (`VarTable.perMode`), so a theme input set in one mode only (an anchor that
  holds in light and drops in dark) never leaks into the other through the hand-built tables' light fallback.
- A cursor hairline on an opaque cursor fill (a theme's solid bar) is measured with the bar against the pane, the better
  of the two (`hairlineOnOpaqueFill`): the bar is the cue, and the inset hairline sits between it and the pane.

## House snapshot

`testdata/house-snapshot.golden.json` pins every **themeable** color token in every look and mode, resolved to RGBA
(`#rrggbbaa`, translucent tokens not composited), with the accent at Cmdr gold (app.css's static value). It's the
characterization the custom themes layer (#1632) proves parity against: a theme stylesheet fed the house core must
reproduce it.

- **Themeable** (`ThemeableTokens`): a `--color-*` token whose base block lives in `app.css` or
  `app-window-material.css` (the native-control and menu sheets own the rest), minus the not-themeable list
  (`docs/design-system.md` § The theme layer): `tag-*`, the volume tint swatches (`tint-*` but `tint-hover`), `apple-*`,
  `cmdr-gold`, `system-accent`, `checkerboard-*`, and the `overlay*` scrims.
- **Shape**: `tokens.<token>.switches` lists the look switches that change the token (`lookSwitches` names), and
  `tokens.<token>.values` maps a look key (`Look.Key`: the mode, then each non-default switch, like
  `dark+increase-contrast+look=windows`) to its color, keyed by the look's projection onto those switches only, and only
  where it differs from the mode's base (`light`, `dark`). `HouseSnapshot.Value` expands it back; the builder checks the
  expansion reproduces every look. Keyed by token first, so a new token adds an entry without touching the rest.
- **Test**: `TestHouseSnapshotMatchesGolden` regenerates it in memory and compares it as data (the repo formatter
  reflows the JSON on commit), naming each token and look that moved. A diff means the house look moved: bless only an
  intended change, with `CMDR_BLESS_GOLDEN=1 go test -run TestHouseSnapshotMatchesGolden .` in this folder. The check's
  input fingerprint covers this folder, so the golden needs no extra entry.

## Color tiers

The `.size-*` and `.age-*` utility classes set only a `color`, so `size_tiers.go` pairs each tier with everything it's
drawn on, in both modes, under every palette of `appearance.sizeColors` and `appearance.dateColors`:

- **The window's surfaces** (`sizeBackgrounds`: page, cards, raised fills, dialogs, danger and warning rows, a column
  list's cursor row), on macOS and under the Windows look, which re-points the dialog surface.
- **The file list's rows**: every pane tint × stripe × cursor state, at the default and under Increase contrast. The
  None palette is the row matrix's muted role there. A tier's color depends on where it's declared, so `withTierScope`
  mirrors the `.full-list-container` rules in `app.css` (`TestTierScopesMatchAppCSS` holds the two together).

A non-default look tags the line (`[size-colors=none, look=windows]`); an untagged `.size-*` line is Rainbow and an
untagged `.age-*` line App, the base declarations.

**App** mixes the accent in, so it sweeps the accent matrix. The app keeps its tiers readable at runtime, with one pair
of values per place: the accent they mix from, darkened on a light canvas (`--color-tier-accent-*`), and how far they
step toward the muted text (`--tier-floor-*`). `withTierFloors` computes the same pairs (`accent_contrast.go`, twin of
`accent-contrast.ts`), and `TestTierValuesMatchTheAppsValues` pins them to the app's.

**Measured, not gated** (every run prints the count, `-verbose` lists the pairs; verified 2026-12-23): Rainbow on the
file list's rows (`rowMeasured`). Its hues are fixed and tuned for the window's surfaces, where it's gated; on a tinted
pane or under the focused cursor some fall short (3.5:1 at worst). Wilting everywhere (`measured`): its greenish yellow
was tuned for the plain page, and falls to 3.3:1 on a tinted striped row and 3.8:1 on a raised fill.

## APCA floor (perceptual second opinion)

On top of the WCAG gate, the tool runs every evaluated pair through APCA (the Accessible Perceptual Contrast Algorithm,
the method explored for WCAG 3), using the canonical `apca-w3` 0.1.9 (W3) constants. APCA predicts real readability
better than WCAG 2: it's polarity-aware (dark-on-light and light-on-dark differ, which WCAG 2 treats as identical) and
accounts for font size and weight. Output is `Lc` ("lightness contrast"), signed, |Lc| ~0..108. See `apca.go`.

- **Enforced**: any pair below **APCA Lc 45** (APCA's "absolute minimum for any text") fails the check, alongside WCAG.
- **Advisory** (printed only with `-verbose`): the full `|Lc|` distribution, a "blast radius if bar X were the gate"
  table, a zoom sweep (zoom relaxes the size-based target; it does not change `Lc`), and every pair below its
  font-size/weight-aware target. Non-verbose runs print a one-line summary plus the floor verdict.
- **Why a floor, not the full APCA ladder**: APCA's preferred body level (Lc 75–90) would flag most of the app's
  14px/400 text — that 45–60 band is design intent (de-emphasized placeholders, hints, disabled), not a bug. We gate
  only the hard floor and keep the muted band advisory.
- **Status** (verified 2026-06-30): APCA was removed from the WCAG 3 draft (2023) and now develops independently (ARC);
  its core math has been stable since 2022, which is why we enforce one conservative bar and keep the rest advisory.
  WCAG 2.2 AA stays the primary, legally-recognized gate.

## Output

```
apps/desktop/src/lib/ui/Button.svelte:97  .btn-danger:hover:not(:disabled)  mode=light  fg=#d32f2f  bg=#fbeaea  ratio=4.28  need=4.5  delta=-0.22
apps/desktop/src/lib/ui/Button.svelte:68  .btn-primary                      mode=light  accent=purple  fg=#1a1a1a  bg=#a54fa7  ratio=3.54  need=4.5  delta=-0.96
```

Each line is: `file:line`, selector, mode, optional `accent=<name>` (set when the worst case came from the accent
matrix), resolved fg hex, resolved bg hex, actual ratio, required threshold, and the delta.

## Scope and limitations

- **Translucent backgrounds**: composited over `--color-bg-primary`. If the real runtime ancestor is something else, the
  reported bg is wrong by a known-small amount. For most color-mix-with-transparent cases the ancestor IS the page
  background, so this works.
- **OKLCH mixing**: implemented (via OKLab round-trip). The sibling spaces `hsl`, `oklab`, `lch`, `lab`, `xyz` are
  approximated as OKLCH with a warning.
- **Cascade inheritance**: each unique compound-class set is a distinct state. `.foo.bar.baz` inherits from all subset
  entries (`.foo`, `.foo.bar`, `.foo.baz`, `.bar.baz`, etc.) in source order, but ONLY their direct contributions.
  sibling compound rules don't leak each other's inherited defaults.
- **Pseudo-elements**: `::placeholder` is handled. `::before`, `::after`, `::selection` are skipped.
- **Pseudo-classes** (`:hover`, `:focus`, `:not(...)`) share state with the base class. Hover is a transient state, not
  a parallel configuration.
- **`currentColor` / `inherit` / `unset` / `initial` / `revert`**: skipped with a warning (no fixed value to check).
- **Specificity across files**: not modeled. We trust source order within one `<style>` block. Global rules in `app.css`
  are evaluated separately.
- **Modes**: rules inside `@media (prefers-color-scheme: dark)` are tagged so they only contribute in dark-mode
  evaluation.
- **Looks**: the cascade models every root switch (see "The house cascade"), but the checks sweep only some: the row
  matrix and the non-text pass add Increase contrast and Differentiate without color, and the color tiers add every
  palette, the Windows look, and Increase contrast on the rows. The rule walker and the other synthesizers evaluate the
  house look. The theme tier runs its own sweep per theme (see "Theme tier").

## Architecture

```
main.go              Entry, walks `apps/desktop/src/**/*.svelte`, orchestrates
                     the rule walker + scenario synthesizers.
cascade.go           The house token cascade: root token blocks from app.css and
                     its imports, with specificity and source order; `Look`,
                     `AllLooks`, and `Cascade.Table(look)`. Fails on a color
                     block it can't place.
class_looks.go       `VarTable.WithLook` and the class-look shortcuts.
theme_layer.go       A theme stylesheet and its `--theme-*` inputs layered over
                     the house cascade (see "Theme layer").
theme_anchors.go     The house anchor table, derived from the theme sheet and
                     the house snapshot (see "Theme layer").
theme_tier.go        The custom themes through every synthesizer, gated at AA
                     (see "Theme tier").
imports.go           `mustLoadCascade`: app.css + imports to the house cascade.
house_snapshot.go    The themeable-token golden (see "House snapshot").
parser.go            `VarTable` and the Svelte <style> parser
                     (Rule structs).
resolver.go          Resolves a CSS value string (literal / var() / color-mix()
                     with a plain, var(), calc(), or max() share / rgb() over vars with a
                     calc() alpha) to RGBA per mode.
                     Tracks visited var names in `Deps` so callers can decide
                     whether to sweep the accent matrix.
contrast.go          sRGB parsing, hex/rgb()/named literals, sRGB + OKLCH mixing
                     (premultiplied alpha), WCAG 2.2 contrast math.
analyzer.go          Walks parsed rules per mode, tracks cascade state by
                     compound class set, emits Finding per (selector, mode) pair.
                     Uses `evaluateAt` to run worst-case across accent variants
                     when the pair is accent-sensitive.
reporter.go          Pretty prints WCAG violations and optional warnings.
apca.go              APCA 0.1.9 (W3) Lc math, the font-size/weight target
                     ladder, the enforced Lc-45 floor, and the advisory report.
accent_contrast.go   What the app steps per accent to a contrast target (the
                     focus ring, the App tiers' accents and floors), mirrored from
                     `accent-contrast.ts`.
accent_matrix.go     Runtime accent variants (the 8 macOS system accents +
                     Cmdr gold) and the per-variant VarTable override.
size_tiers.go        Color tier classes × window surfaces and file-list rows ×
                     every palette, since they're only `color:` rules with no
                     paired bg (see "Color tiers").
row_state_matrix.go  Selected-row text × (pane tint × stripe × cursor state ×
                     accent variant) bg composition. Models the three-tier
                     `--color-selection-fg` cascade. Sweeps the default and the
                     Increase contrast tiers.
non_text_states.go   Field edges and focus-ring layers at 3:1 (WCAG 1.4.11)
                     on every surface they meet; kept out of the APCA floor.
dropdown_states.go   Hand-listed (descendant-text-var, ancestor-bg-var) tuples
                     for "secondary text on accent-bg" cases. Supports FgExpr /
                     BgExpr for opacity composites and tint-over-surface bgs.
query_dialog_states.go  Search / Select dialog pairs the walker can't pair:
                     ToggleGroup badge + hint, under-cursor result row, footer
                     shortcut hints. Reuses the dropdown_states scenario type.
toast_states.go      Toast frame text (message, age label) on every
                     level-tinted toast surface. Same scenario type.
opacity_check.go     Detects (doesn't compute) a static `opacity: N < 1` the
                     rule walker can't fold into its color/background
                     pairing. Exempts disabled/inactive components, a
                     hand-verified non-text allowlist, and anything already
                     hand-modeled; reports everything else. Also tracks which
                     per-element exemptions excused a real dim, and fails the
                     run on any that excused nothing. See "Opacity (detect,
                     don't compute)" above.
```

Tests:

- `contrast_test.go`: WCAG math, color-mix, OKLCH round-trip, compositing.
- `resolver_test.go`: var() fallbacks, nested color-mix, dark overrides, rgb() over vars with a calc() alpha, a calc()
  share in color-mix.
- `cascade_test.go`: each modeled block shape (scoped palettes, dark-nested variants, the Windows look and Mica against
  the class blocks, source-order ties), the blocks no look applies (forced colors, old WebKit, component rules), and the
  loud failure on an unmodeled color block. `imports_test.go`: imports at their place in the source order.
- `theme_layer_test.go`: each theme grammar shape on the fixtures, the Windows-look, increase-contrast, and Mica
  precedence traps, a mode without inputs resolving as the house (fixtures and the real app.css), inputs outranking the
  sheet, and every selector, at-rule, or input outside the grammar failing.
- `theme_anchors_test.go`: anchor parsing past explicit keys, values and reads on a fixture, and each refusal.
  `theme_parity_test.go`: the real sheet (see "Theme layer"). `theme_tier_test.go`: every completed theme passing, a
  failing theme caught and named on both platform looks, a forcing `appearance` checked in its mode only, a stale anchor
  failing the inputs check, and per-mode tables keeping inputs apart. `fixtures_test.go`: the test-only constructors
  (`ParseCascade`, `ParseAppCSS`, `LoadVarTable`) and the bless writer.
- `house_snapshot_test.go`: the golden diff, the themeable set, and the variant looks reaching it.
- `size_tiers_test.go`: the finding count, every palette and look swept, the raw accent caught (#1865), and the scope
  model held to `app.css`. `accent_contrast_test.go`: the ring, the tier accents, and the floors, the same values as the
  Vitest twin.
- `parser_test.go`: app.css + Svelte parsing, selector extraction.
- `analyzer_test.go`: cascade inheritance, known false-positive cases.
- `accent_matrix_test.go`: variant sweep + per-variant resolution.
- `apca_test.go`: APCA reference values (black-on-white ≈ Lc 106, white-on-black ≈ −108), polarity asymmetry, target
  ladder.
- `opacity_check_test.go`: disabled/inactive exemption, decorative allowlist exemption, `opacity: 0` and `opacity: 1`
  are non-findings, a plain-text opacity dim is reported, a re-declared selector (for example a `prefers-reduced-motion`
  override) dedupes to one finding, and `parseOpacity`'s literal-only contract. Plus the staleness guard: an entry that
  excused nothing is reported, one shadowed by an earlier exemption counts as used, and a selector that no longer dims
  doesn't keep its entry alive.

Diagnostic helpers (skipped by default; gated on env vars):

- `before_after_test.go` (`CMDR_PRINT_BEFORE_AFTER=1`): prints a curated before/after comparison table for the
  selected-row text-role × bg matrix. Useful when iterating on selection colors to see how a change affects every
  meaningful combination.
- `diff_test.go` (`CMDR_PRINT_SELECTION_DIFF=1`, `CMDR_PRINT_RED_CANDIDATES=1`): prints the contrast ratio between the
  selected-row text color and the unselected-row text color across modes + accents (differentiation, not the AA-vs-bg
  question), plus a sweep of candidate red hexes against the worst- case bgs for picking a new selection color.

## Extending

### Add support for a new CSS color function

Edit `resolver.go` → `Resolver.Resolve`. Add a prefix check (for example `rgb-to-hsl(...)`), then implement the
evaluator.

### Add a new CSS named color

Edit `namedColors` map in `contrast.go`.

### Tune thresholds

WCAG AA (current) uses 4.5:1 / 3:1. For AAA, change the constants in `analyzer.evaluate` (7:1 / 4.5:1). The enforced
APCA floor is `apcaFloor` in `apca.go` (Lc 45); the advisory size/weight target ladder is `apcaTiers` there.

### Add an allowlist for intentional violations

Not built yet. If the team decides certain findings are acceptable (marketing badges, subtle hover tints), add a JSON
allowlist alongside this README and filter in `main.go` before calling `Report`.

### Add a new "text from one selector, bg from another" scenario

When the rule walker can't pair a text role with its actual bg (the bg lives on an ancestor or sibling selector that the
walker doesn't traverse), reach for one of the synthesizers:

- For file-list selected-row text colors, add a new entry to `rowSelectedTextRoles` in `row_state_matrix.go`.
- For "secondary text on accent-bg" cases like dropdown options, append a new entry to `dropdownScenarios` in
  `dropdown_states.go`.
- For a Search / Select dialog pair, append a new entry to `queryDialogScenarios` in `query_dialog_states.go`.
- To model an `opacity: N` on the text, set `FgExpr` to `color-mix(in srgb, var(--token), transparent (1-N)%)`; to model
  a bg that's a tint composited over a surface, set `BgExpr` to the equivalent opaque `color-mix(...)`. The synthesizer
  composites translucent fg/bg the same way the rule walker does.
- For a one-off pair (specific descendant + specific ancestor bg) that's not in any bucket, mirror the
  `dropdown_states.go` pattern in a new `<thing>_states.go` and wire it into `main.go` alongside the other
  `Analyzer.AnalyzeXxx` calls.

If the scenario depends on the active accent, you don't need to do anything special — the synthesizers iterate
`AccentVariants` automatically.

If the pair composites through an `opacity: N` on the fg or bg side (rather than only `color-mix(...)`), mirror it in
the scenario's `FgExpr` / `BgExpr` with a `color-mix(in srgb, var(--token), transparent (1-N)%)` term, then add the same
`(file-suffix, selector)` pair to `opacityModeledElsewhere` in `opacity_check.go` so the opacity check doesn't also
report what the synthesizer now verifies.

### Add a new opacity exemption

When `AnalyzeOpacity` (`opacity_check.go`) reports a rule that's genuinely out of scope:

- **Disabled/inactive component** (a new attribute or class shape beyond `:disabled` / `[data-disabled]` /
  `aria-disabled` / `data-gated` / `.disabled` / `.is-disabled*` / `*-disabled` / `.is-unavailable*` / `*-unavailable`):
  extend `opacityInactiveMarkers` or `opacityInactiveClassWords` in `opacity_check.go`. This is a general rule, not a
  per-component allowlist — prefer widening the pattern over adding a one-off entry.
- **Transient drag-in-progress feedback** (a new shape beyond `is-dragging` / `cannot-drop`): extend
  `opacityDraggingMarkers`. Same rule: a general substring pattern, not a per-component entry.
- **Non-text/decorative element**: add an entry to `opacityDecorativeAllowlist`, but only after reading the component's
  markup (never infer from the selector or class name alone). The bar is: does this selector's element render an
  `<Icon>`, an empty CSS-shape indicator with no child content, or an aria-hidden punctuation divider with no
  informational content? If you can't tell, don't add it — leave the rule reported instead; a false exemption hides a
  real contrast bug the way `opacity` itself did before this check existed.
- **Already hand-modeled**: see the synthesizer note just above.

Never widen an exemption just to make a survivor go quiet. A real informational-text case that opacity-dims without
being disabled or decorative is a finding: either convert it to a color token (see `--color-text-quiet`) or hand-model
it in a synthesizer.

The two per-element lists are checked back the other way too: an entry that excuses nothing fails the run, so moving a
component or renaming a class means repointing (or deleting) its entry in the same change. See "A stale exemption entry
IS a hard failure" above.

## Known trade-offs

- No support for `light-dark()`. If Cmdr adopts that token pattern later, add parsing in resolver.go.
- Alpha compositing uses straight RGB (spec-correct for opaque-on-opaque). For chained translucent layers (transparent
  on transparent on solid), we composite once against `--color-bg-primary`. Sufficient for current patterns.
