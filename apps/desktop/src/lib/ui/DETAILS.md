# UI primitives details

Pull-tier docs for `lib/ui/`: architecture, component APIs, and decision rationale. Must-know invariants and gotchas
(the rules that prevent silent breakage) live in `CLAUDE.md`.

## Key files

- **`ModalDialog.svelte`**: Central modal container: overlay, dragging, Escape, focus, MCP tracking
- **`started-elsewhere-guard.ts`**: the arming guard behind `ModalDialog`'s `startedBy` and the inline rename editor's.
  `tool-raised.ts` says when a sheet a tool raises indirectly should use it. § The started-elsewhere guard
- **`modal-resize.ts`**: `ModalDialog`'s edge-and-corner resize geometry as pure functions (`resizeStep`, the limits,
  which bands show)
- **`modal-drag.ts`**: where `ModalDialog` may be dragged: the clamp that keeps the title bar grabbable
- **`scrollbar-width.ts`**: `trackScrollbarWidth`, the live `--spacing-scrollbar-width` on `:root`, installed once per
  window by `routes/+layout.svelte`. § Scrollbar gutters
- **`focus-trap.ts`**: `use:trapFocus` action: Tab wrapping (in reading order), focus-leak guard, Escape fallback, trap
  stack
- **`access-keys.ts`**: a dialog's Alt+letter access keys where the platform has them: allocation, the labeled-control
  search, the underlines (keytips where the Highlight API is missing), and the press. § Platform conventions
- **`keyboard-cues.ts`**: when access-key underlines show, for dialogs and the command menus alike (Win32's keyboard-cue
  rule, GTK's held Alt, Windows' always-on setting). § Command menus
- **`MenuBar.svelte`** / **`ContextMenu.svelte`** over **`command-menu/`**: the command menus, `cmdr-menu`'s rows drawn
  in the page (the in-window bar with its flyouts, Windows' right-click menus, the browser demo's macOS bar and menus).
  § Command menus
- **`own-press.ts`**: whether what comes up now still answers the person's own press. § The started-elsewhere guard
- **`dialog-registry.ts`**: `SOFT_DIALOG_REGISTRY` array: single source of truth for all dialog IDs
- **`markdown-link-click.ts`**: `handleMarkdownLinkClick`, the click delegate every `{@html}`-rendered markdown block
  hangs on its container (`ErrorPane`, the What's new popup). Tauri blocks raw `<a>` navigation, so without it a link in
  rendered markdown is inert; it resolves the anchor from the click target and routes the URL to `openExternalUrl`, or
  to `openSystemSettingsUrl` for the `x-apple.systempreferences:` scheme Tauri's opener swallows. It does NOT allowlist
  URLs, so it belongs on trusted markdown only
- **`Button.svelte`**: Styled button with variant and size props; `isDefault` marks a dialog's default button
- **`dialog-keys.ts`**: Return and ⌘. per the platform's convention (`enterPressesFocusedButton`, `returnPressesTarget`,
  `ownsReturn`, the default-button lookup). See § Platform conventions
- **`CloseButton.svelte`**: The round × (toasts, inline notices). Required `ariaLabel`; an optional `children` snippet
  draws under the × (the toast's countdown ring). It never positions itself: the caller pins it via `class` plus a
  `:global(...)` rule, and the class doubles as a selector contract (`.toast-close` for `toast-focus.ts` and E2E).
- **`Select.svelte`**: Presentational Ark `Select`: items-driven single-pick, the house dropdown (native-`<select>`
  replacement)
- **`TextInput.svelte`** / **`TextArea.svelte`**: The house text fields (single-line / multi-line); chrome in `app.css`
  § "Text fields", shared prop types in `text-field-types.ts`
- **`KeyValueList.svelte`**: An editable list of name + value rows (headers, variables) over `TextInput`, controlled,
  with per-row errors and optional masked values; props in `docs/design-system.md` § "Key-value list"
- **`FindBar.svelte`**: The house find bar (field, polite counter, Previous / Next / Close, owner snippets). With
  **`find-bar.ts`** (`stepMatchIndex`, the wrap-around step every owner shares) and **`find-in-dom.ts`** (find over a
  live DOM tree's `data-find-region` text, painted through the CSS Custom Highlight API). See § FindBar
- **`Combobox.svelte`**: Presentational Ark `Combobox`: text-field-with-suggestions, async list, free text (model
  picker)
- **`portal-target.ts`**: Where `Select` / `Combobox` menus portal: `document.body`, or the overlay a modal layer
  provides (`providePortalTarget`, called by `ModalDialog` and `OnboardingWizard`). See § Select
- **`Popover.svelte`**: Generic positioned floater: frosted glass, auto-flip, focus trap, Esc-scoped close
- **`Menu.svelte`**: The house menu surface: portaled glass, sections of rows, submenu, footer; renders nothing while
  closed. See § Menu
- **`menu-controller.svelte.ts`**: `createMenu(deps)`: open state, the cursor, keys, pointer mode, submenus, reorder. ❗
  Never named `menu.svelte.ts` (§ Menu says why)
- **`menu-types.ts`**: `MenuItem` / `MenuSection` / `MenuRowContext` / `MenuIcon`, in a `.ts` so non-Svelte controllers
  resolve them as real types
- **`anchored-placement.ts`**: the pure placement math `Menu` and `Popover` share: below / above / roomier side
  (`prefer` and `align` turn both around) with a height cap, viewport clamp, and the submenu's right-or-left flip. See §
  Menu
- **`deferred-active-descendant.svelte.ts`**: `aria-activedescendant` that lands one frame after its element takes focus
  (VoiceOver reads only the container otherwise), plus `afterNextFrame`, a frame with a timeout fallback, and
  `focusLaidOut`, the one way a list or menu surface takes focus (§ Menu, "Focus"). The menu uses it per surface, the
  file lists through `list-focus.svelte.ts`; its `onLand` option tells a file pane when the cursor row landed, so the
  pane's "Left pane, Documents" announcement queues behind the row. See § Menu
- **`menu-navigation.ts`** / **`menu-reorder.ts`**: the pure halves: which row is next and what a key means; the drag
  and ⌥↑/⌥↓ index math
- **`FilterPopover.svelte`**: `Popover` + a labelled section header; the query dialogs' Size / Modified / Search-in
  surface
- **`Chip.svelte`**: The chip family: filter (popover trigger + × clear), toggle (`aria-pressed`), insert (momentary
  action), or recent pill (badge + truncate)
- **`LinkButton.svelte`**: Link-styled `<button>` (default) or `<a>` (with `href`); the only sanctioned
  `cursor: pointer`
- **`CopyBox.svelte`**: Copyable monospace text, a command or a path (+ Copy button)
- **`CopyButton.svelte`**: the quiet icon-only Copy, for a line that summarizes what it copies; check glyph for 2 s
- **`LiveAnnouncer.svelte`**: a live region with `announce(message)`, polite unless `politeness="assertive"`, mounted
  empty with its owner (a region inserted with its message says nothing); the same text twice is heard twice. File
  panes, the command palette, the Settings sidebar, and the toast stack (one of each politeness) speak through them.
  Callers debounce bursts
- **`LoadingIcon.svelte`**: Animated spinner with progressive status text
- **`AlertDialog.svelte`**: Single-action confirmation dialog built on `ModalDialog`
- **`ProgressBar.svelte`**: Reusable progress bar (just the bar, no labels or layout)
- **`Size.svelte`**: Canonical inline byte-count renderer: human-friendly + rainbow tier color
- **`InfoTip.svelte`**: info glyph parking a long explanation in a tooltip; plain `text` or a rich `children` snippet;
  `tone="warning"` swaps in the warning triangle where there's something to act on
- **`ColorSwatch.svelte`**: a round color sample (`color`, `null` for "no color"; `selected` rings it), the look the
  Settings tint picker and the menu's color grid share. Decoration only: the cell around it names the color
- **`MenuSwatches.svelte`**: the color grid inside a menu's submenu; only `Menu.svelte` mounts it. See § Menu
- **`StatusGlyph.svelte`**: `InfoTip`'s non-interactive twin: a 12px glyph marking a condition on the thing beside it,
  its one sentence serving as both accessible name and tooltip
- **`SectionCard.svelte`**: macOS-style grouped card with optional label above; used for Debug/Settings groupings
- **`WindowEmptyState.svelte`**: a child window's whole-list empty state (queue, AI activity): glyph, title, body, and
  an optional action; `role="status"` for a refused read. `docs/design-system.md` § Empty states
- **`ToggleGroup.svelte`**: Generic segmented-control primitive: tabs ARIA shape or Ark toggle-group ARIA shape
- **`Switch.svelte`**: Presentational Ark `Switch`: the track-and-thumb on/off control; `SettingSwitch` wraps it
- **`Slider.svelte`**: Presentational Ark `Slider`: single-thumb track with ticks, snapping, a readout, and end labels;
  `SettingSlider` wraps it
- **`NumberInput.svelte`**: Presentational Ark `NumberInput`: framed field with −/+ steppers and a unit;
  `SettingNumberInput` wraps it
- **`ColumnList.svelte`**: The house list of rows in measured columns: one shared grid template, a single cursor,
  virtual scrolling (scaled past the browser's height cap), listbox, table, grid, or treegrid semantics. Math in
  `column-list-layout.ts` (the scaled scroll in `scaled-scroll.ts`, shared with the panes), DOM reads in
  `column-list-tracks.svelte.ts`, types in `column-list-types.ts`, the cursor keys in `list-cursor.ts`, a tree's ← / →
  in `tree-cursor.ts`. See § ColumnList
- **`DateLabel.svelte`**: Canonical inline modified-date renderer: format + per-component age-tier coloring
- **`ShortcutChip.svelte`**: Canonical keyboard-shortcut renderer: live `commandId` mode (clickable) or literal `key`
  mode
- **`StatusBadge.svelte`**: Uppercase stability pill (ALPHA / BETA) for early-stage features; fed by
  `feature-status.json`
- **`toast/`**: Centralized toast notification system: store, container, item

## Not part of this module: soft sheets

`OnboardingWizard.svelte` (in `#lib/onboarding/`) is the canonical soft-sheet implementation: ~90% viewport coverage,
frosted backdrop, no drag / Escape / × button, body owns the close gesture. It's NOT a `ModalDialog` variant — sheets
break almost every `ModalDialog` constraint (full-bleed sizing, no title bar, no Escape, no draggable). Adding sheet
variants to `ModalDialog` would dilute its contract; sheets get their own shell and their own `--sheet-*` design tokens
(see `docs/design-system.md` § "Soft sheets"), while focus trapping comes from the same shared `use:trapFocus` action (§
"Focus trapping"). They still plug into the same dialog registry (`'onboarding'`) so MCP tracking works through the same
id-based surface.

Reach for a sheet when you have a multi-step flow the user must commit to. Reach for `ModalDialog` for everything else.

## A slot-fed dialog holds its last props

A host renders a dialog under `{#if slot}` and passes `prop={slot.field}` (or the slot itself, read as `card.x` inside).
Each prop is a live getter into the slot, so once a close nulls the slot, any re-run of the dialog's code reads through
`null` and throws into the `DialogBoundary`, which closes the dialog (in `DialogManager`, every pane dialog). Two
re-runs land in the close's own flush, BEFORE the `{#if}` tears the dialog down:

- **A portaled part.** Ark's `Portal` mounts with `tick().then(() => mount(...))`, outside the parent effect tree, so
  its root has no order relative to the `{#if}` and can update first (sveltejs/svelte#19526; the maintainers call it out
  of the reactivity contract, so it won't be "fixed"). That covers every `Select` and `Combobox` (their content is
  always mounted) and an OPEN `Menu`. It only throws if the portal's template reads the slot, directly or through a
  derived.
- **A closing dialog's deriveds re-checked for dirtiness** (svelte 5.60, `file-operations/DETAILS.md` § "A dialog's
  async start can outlive it").

The fix is `held-slot.svelte.ts`: `heldSlot(() => slot)` returns `current`, the live slot while set and the last
non-null value after it clears, released one `setTimeout(0)` later (a slot can hold a 50k-path selection). The host
renders `{#if slot}{#if held.current}<Dialog prop={held.current.field}>`. It's a getter, ❌ not a `$derived`, so the
release really drops the value.

Where it's wired, and the sites checked and left bare (verified on svelte 5.60.2, the `*.slot-close.svelte.test.ts`
tests below, 2026-12-14):

- **Held**: `TransferDialog` in `pane/dialogs/DialogManager.svelte` (its destination `Select` reads `sourcePaths`),
  `AboutThisDialog` in `routes/(main)/+layout.svelte` (a "More" pick nulls the card while its menu is open; pinned by
  `about-this/AboutThisDialog.slot-close.svelte.test.ts`, which also shows the bare slot throwing), and the dev
  `dialog-gallery/DialogGallery.svelte` (the plan, which renders both).
- **Bare, safe**: `SignInSheet` (no portal reads the request; `servers/SignInSheet.slot-close.svelte.test.ts` fails if
  one starts to), `MultiRenameDialog` and `SyncDialog` (read their slot once at init, into their own state), every other
  `DialogManager` dialog and `SelectionDialog` (no portal inside), and the compare window's result (never goes back to
  `null`).

A new slot-fed dialog with a `Select`, `Combobox`, or `Menu` inside: hold its slot, or test it with
`test/fixtures/nullable-slot-host-fixture.svelte`.

## ModalDialog

Props:

| Prop                   | Type                          | Notes                                                                          |
| ---------------------- | ----------------------------- | ------------------------------------------------------------------------------ |
| `titleId`              | `string`                      | Used for `aria-labelledby`                                                     |
| `title`                | Snippet                       | Rendered as `<h2>` in the title bar (left-aligned)                             |
| `children`             | Snippet                       | Dialog body                                                                    |
| `footer`               | Snippet?                      | Action buttons, rendered in a right-aligned `.modal-footer`                    |
| `footerLeading`        | Snippet?                      | Content pinned left on the footer row; buttons stay right-aligned              |
| `footerNote`           | Snippet?                      | One quiet line on its own row under the buttons (a hint)                       |
| `dialogId`             | `SoftDialogId?`               | Auto-calls `notifyDialogOpened`/`notifyDialogClosed` on mount/destroy          |
| `onclose`              | `() => void`?                 | Renders × button; also called on Escape                                        |
| `onescape`             | `() => void`?                 | Escape runs this instead of `onclose` (needs `onclose`; × unchanged)           |
| `blur`                 | `boolean`                     | `true` → 0.6 opacity + `backdrop-filter: blur(4px)` overlay                    |
| `containerStyle`       | `string`                      | Inline style appended to the dialog element (for sizing, colors)               |
| `role`                 | `'dialog'` \| `'alertdialog'` | Default `'dialog'`                                                             |
| `announceTitleChanges` | `boolean`                     | The `<h2>` becomes a polite live region: a status dialog's NEW titles are said |
| `growDownward`         | `boolean`                     | Default `false`. Pins the top edge so a growing body extends downward          |
| `align`                | `'center'` \| `'top'`         | Default `'center'`. `'top'` drops the panel 10vh from the overlay top          |
| `fillBody`             | `boolean`                     | Default `false`. Fixed-height frame; the body absorbs the slack                |
| `resizable`            | `boolean` \| `'horizontal'`   | Default `false`. Drag any edge or corner; `'horizontal'` locks height          |
| `restoreHeight`        | `number \| null`              | A height the caller remembered; taken once vertical resizing is on             |
| `onResizeEnd`          | `(size: DraggedSize) => void` | A resize drag ended at this size (`null` on an axis it never set)              |
| `ownsKeyboard`         | `boolean`                     | Default `false`. Forwards EVERY key to `onkeydown`, Escape included            |
| `overlayClass`         | `string`                      | Extra class on the overlay, for a shared dialog's stable test hook             |
| `closeOnOverlayClick`  | `boolean`                     | Default `false`. Scrim click dismisses (see § "Scrim clicks")                  |
| `topmost`              | `boolean`                     | Default `false`. Renders at `--z-modal-top`, above every other modal           |
| `keyScope`             | `CommandScope?`               | Its Alt+letter commands keep their letters (§ Platform conventions)            |

**The panel surface is `--color-bg-dialog`**, not `--color-bg-secondary`. It's the opaque twin of the settings window's
backdrop, deliberately one step off `--color-bg-secondary` (the `SectionCard` fill), so a card, a details box, or any
other grouped block inside a dialog reads as raised the way it does in Settings. A dialog that wants a recessed content
well (the query dialogs' result list) drops to `--color-bg-primary`. Don't set a background on a dialog's own strips:
they sit on the panel.

**The title bar's `<h2>` is a flex ROW** (`align-items: center`, `--spacing-sm` gap), so a `title` snippet can hand it
the words plus a trailing `StatusBadge` or icon as siblings and get the spacing and vertical alignment for free. Don't
re-wrap them in a caller-side flex span, and don't rely on inline flow: inline, a badge shares the title's text baseline
and its padded background hangs below the words.

**Layout convention.** Title and body text are LEFT-aligned; action buttons are RIGHT-aligned, written in macOS order
(primary action last), which Windows and KDE show reversed (§ Platform conventions). Pass buttons via the `footer`
snippet: `ModalDialog` renders them in a `.modal-footer` that owns the right-alignment, gap, and the dialog's bottom
padding, so callers don't hand-roll a button-row. The buttons sit in one `.modal-footer-actions` row, and no label ever
wraps, in any language. The panel's `min-width` rises to what the buttons take on one row
(`modal-resize.ts::panelMinWidth` over `footerRowWidth`, which adds up the buttons and is re-measured when one resizes,
comes, or goes), so a long translation widens the dialog. A `min-width` beats the caller's `width` and `max-width`, so
this holds against any `containerStyle` and any drag, up to the window's own width less a margin: past that, the buttons
wrap onto more rows, each whole and right-aligned, since a floor wider than the window cut off the outermost ones (the
German rename question). **Why**: French's "Revenir en arrière" dropped the progress dialog's Rollback onto a row of its
own under the fixed 580 px. When the footer can't also hold a `footerLeading` control beside them, the whole group drops
to its own row below it, still right-aligned (the trash dialog's switch + Cancel + Background + "Move to trash" squeezed
each label onto two lines before). A dialog that hand-rolls its buttons in `children` gets none of this, so put them in
`footer`, and a left-side group (the rename conflict's Cancel + Continue renaming, the error report's dev-only Save to
disk) in `footerLeading`; the floor covers the `footer` row only, so keep a leading group short.
`cmdr/dialog-buttons-in-footer` enforces it: inside a `ModalDialog` body, two or more full-size `Button`s in one parent
(seeing through `{#if}` / `{#each}`) are a hand-built row. `size="mini"` toolbars and a lone in-body button pass. A
layout the footer can't express opts out per element with its reason (`SuggestedOpsDialog`'s per-card actions,
`CommercialReminderModal`'s equal-width pair). Pinned by `ModalDialog.svelte.test.ts` § "footer floor" (the arithmetic)
and `dialog-resize.spec.ts` § "Dialog footer" (the progress dialog, plus each dialog whose row moved into the footer,
opened through the gallery, with every button's longest translation). The title bar's padding, the footer's, and the
body's side inset all come from ONE token (`--spacing-dialog`), so title, body, and buttons line up flush at the same
inset and nothing crowds the title or the action row. **The body inset is not opt-outable**: there is no `padded` prop,
and a body section must never re-add a horizontal inset of its OWN, in any token (that's a double inset; the offenders
that drifted in all paid it with `--spacing-xl`, which is why grepping for `--spacing-dialog` found none of them). A
block that genuinely needs to reach the panel edge cancels the inset locally with a negative inline margin, so the
exception is visible at the one place it applies instead of the rule being off for the whole dialog.
`dialog-inset.spec.ts` measures it: it walks the dialog gallery and compares the CONTENT edges (rect + border + padding,
so a padded `<p>` can't pass on its box alone) of each title and its first body section.

**The body wraps unbreakable tokens, and only those** (`overflow-wrap: break-word`). A path, a URL, or a long filename
has no break opportunity inside its last segment, so without it the string overflows the inset and runs to the panel
edge; `break-word` breaks a word only when it ALONE outgrows the line, so no word in any dialog splits mid-word in any
language or at any zoom. **Gotcha/Why: ❌ never `anywhere`, here or per site.** It also gives every flex or grid item a
one-character minimum width, so a squeezed row broke short labels mid-word ("Yo / u" in the operation log's head at 125
% zoom, "Modi / fied" in the rename-conflict cards; #700). The price of `break-word` is that it leaves min-content
alone: a long path or name in a flex or grid item widens its row past the panel edge unless the item shrinks on its own
terms. The house pattern for such an item is `min-width: 0` (or a `minmax(0, …)` track) plus `text-overflow: ellipsis`,
`useShortenMiddle`, or wrapping at the item's own width. The one per-site `anywhere` left is a string with no words in
it (the host-key fingerprint). A label that must stay on one line (a pill, a button, a status word) sets
`white-space: nowrap`, as `Button`, `Chip`, and `StatusBadge` do. `dialog-wrapping.spec.ts` pins both halves: it opens
every gallery state at 125 % zoom and fails on a split word or on content past (or scrolling sideways inside) the panel.
A dialog with a button layout the footer can't express (a grid of choices, equal-width buttons) keeps its buttons in
`children` behind the rule's opt-out, right-aligns them itself, and keeps them from wrapping itself too (the clash
prompt's grid sizes to `max-content`); genuinely centered content (spinners, progress bars, numeric readouts, hero
panels like `AboutWindow`) stays centered.

**The panel must never become a containing block for `position: fixed`.** The drag offset rides on `left` / `top`
against the panel's own `position: relative`. ❌ Don't move it to a `transform`, and don't add `filter`,
`backdrop-filter`, `perspective`, `contain: paint|layout`, or `will-change` of any of those to `.modal-dialog`. Each
makes the panel the containing block for fixed-position DESCENDANTS, which re-bases any floating layer rendered inside
the dialog from the viewport onto the panel's border box: it lands down-right by exactly the panel's top-left offset.
`transform: translate(0px, 0px)` counts, so an undragged dialog breaks them just as thoroughly as a dragged one.
`Popover` is what's exposed (it positions `fixed` from `getBoundingClientRect()` and deliberately doesn't portal, so a
host dialog's Escape handler can find it in its own subtree); `Menu` portals to `document.body`, and `Select` /
`Combobox` portal into the overlay, outside the panel, so all three are immune. `will-change: transform` is the tempting
"smooth out the drag" change that reintroduces it. jsdom has no layout, so no unit test can catch this — a Playwright
assertion comparing the popover's rect to its anchor is the only real guard.

The same trap sits one level up: `blur` puts `backdrop-filter` on the OVERLAY, which is also an ancestor. No blurred
dialog hosts a `Popover` today (the query dialogs, the only `Popover` consumers, don't set `blur`), and unlike the panel
transform this one can't just be dropped — the filter IS the feature. So if a blurred dialog ever needs a popover, that
one has to portal.

**The title bar always stays grabbable.** A title-bar drag stops the panel where its top would pass the overlay's top
(which already sits below the window's own title bar and traffic lights), where less than the title bar's full height
would stay above the bottom, or where less than 100px of it would stay inside either side. The pointer itself roams
free, the way a macOS window stops at the menu bar while the cursor keeps going: a webview can't confine the cursor, and
warping it fights the user. The clamp runs on the RAW offset (pointer minus grab point) on every move, so the panel
picks the pointer back up exactly where it stopped. Two more paths could strand the title bar, and both are covered: a
resize band's pointer is held inside the overlay, so the north edge can't carry the title out; and a `ResizeObserver` on
the overlay and the panel re-clamps after the window shrinks or the panel grows. **Why**: a dialog dragged up under the
window's title bar had nothing left to grab, and stayed clipped until it closed. The geometry is pure
(`modal-drag.ts::clampDragOffset`), pinned by `modal-drag.test.ts`; `ModalDialog.svelte.test.ts` § "drag limits" drives
it end to end. With no layout to measure (an overlay of zero size, as under happy-dom), nothing is clamped.

**`resizable` is the answer to a path that doesn't fit**, so every dialog rendering one takes it (delete, copy/move,
progress, transfer error, operation log, go to path, new file/folder, alert, and the query dialogs). It puts a grab band
on each exposed edge and, when both axes are free, on each corner — `'horizontal'` simply renders fewer bands, which is
also what keeps the height content-driven. A dialog never remembers the size it was dragged to; it reopens at its
`containerStyle` size. Four things make the drag work:

- **Each band straddles the panel edge** (4px out, 3px in), the way a macOS window's resize zone does, so the pointer
  finds it without hunting and a scrollbar at the body's right edge stays grabbable. The overhang is why the panel
  itself no longer clips: `overflow: hidden` moved down to `.modal-content`, which is also where the rounded-corner clip
  for `resizable` and `fillBody` now lives. ❌ Don't put `overflow: hidden` back on `.modal-dialog` — it cuts every band
  in half.
- **The opposite edge stays put.** The panel is CENTERED, not absolutely placed, so growing it by N also slides its
  layout box by N/2 and the drag offset has to pay that back. Vertically the share depends on the alignment: a centered
  panel drifts by half its growth, while `growDownward` and `align="top"` pin the top edge and drift by none, so
  dragging their top edge has to move the whole growth. The geometry is pure (`modal-resize.ts::resizeStep`), pinned by
  `modal-resize.test.ts`; `ModalDialog.svelte.test.ts` drives the bands end to end.
- **Size and offset are written as inline PROPERTIES from an effect**, never into the `style` attribute: that attribute
  is `containerStyle`'s, and re-rendering it mid-drag would snap the panel back to its opening size on the next pointer
  frame. The effect only ever SETS width and height — removing them would take `containerStyle`'s own sizing with them.
- **The floors are the panel's `min-width` (360px, raised in `containerStyle` when content needs more, as the progress
  readout's fixed columns do, and by the footer's button row; all three meet in `panelMinWidth`) and a measured height
  floor**: the title bar plus footer plus 60px of body. The panel carries no CSS `min-height`, so every dialog still
  opens at its natural height instead of padding out to a number.
- **Withdrawing vertical resizing sets the dragged height aside.** When `resizable` stops being `true` (the progress
  dialog's tree giving way to a conflict prompt), the panel goes back to its natural height (`containerStyle`'s own, if
  it has one, read back through a detached element's style, never parsed by hand), and the user's height returns with
  `true` if the panel's current `max-height` still fits it. **Why**: the body that used the height is gone, and so are
  the bands that could undo a tall, mostly empty panel.
- **A caller can remember a height across dialogs** (`onResizeEnd` out, `restoreHeight` in; the progress dialog keeps
  one in `app-status.json`). It's taken ONCE, the first time the panel is vertically resizable and the user hasn't
  dragged it yet, fitted between the panel's floor and its current `max-height`; it may arrive late (it's read from
  disk). A drag in this dialog, or a height set aside above, always wins over it.

The bands carry their direction in `data-direction`, not in a class per edge, so `.resize-band` stays statically
matchable for Svelte's CSS scoping and the `css-unused` check. Their `cursor` is the single source for which arrow a
direction shows: the drag reads it back off the band and puts it on `<body>` for the duration.

**`growDownward`** is for a dialog whose height changes while it's open (a mode switch revealing extra controls). The
overlay centers with flex, so a taller body would push the title up and re-center everything under the user's eyes. With
this on, `ModalDialog` measures where centering put the dialog at mount and pins that top edge with
`align-self: flex-start` + `margin-top`; a `ResizeObserver` then only pulls the dialog UP when growth would run it past
the overlay's bottom, and a window resize re-centers on the current height. Pair it with a transition on whatever
expands (`TransferDialog` slides its compress-only block) so the growth reads as a reveal rather than a jump.

**`fillBody` + `align` + `ownsKeyboard` are the query-dialog shape.** `QueryDialog` (search and the two selection
dialogs) is a full-bleed, top-anchored, fixed-height panel whose results region scrolls while every other strip keeps
its intrinsic height, and it owns Enter (its `⏎` ownership swap) plus a capture-phase Escape that defers to an open
filter popover. Those three props exist so it gets the standard chrome without forking it:

- `fillBody` makes the panel a flex column whose `.modal-content` clips (so full-bleed bands clip to the 22px radius)
  and the body a flex column that takes the slack; the caller caps the height via `containerStyle`. `resizable` covers
  the same ground for a body that scrolls as a whole; combined, `fillBody` wins the body and `resizable` contributes
  only the bands and the size floors, so the inner region does the scrolling and there's never a scrollbar inside a
  scrollbar.
- `ownsKeyboard` skips this component's Escape-closes and Enter-on-a-focused-button rules and forwards the event, after
  still calling `stopPropagation()` (which shields the file explorer behind the scrim). `onclose` keeps driving the ×
  button, the focus-trap escape fallback, and the MCP close registry, so nothing about closing changes.
- `overlayClass` exists because that one component renders under three different `dialogId`s: a selector keyed on
  `data-dialog-id` can't name "the query dialog", and the E2E suite plus the overlay-dismissal safety net need one that
  can. It's a structural hook, not a styling escape hatch.
- `topmost` exists because every modal shares `--z-modal`, so two open at once stack by DOM ORDER. That's fine between
  dialogs the same subtree raises, and useless for one the APP raises over whatever the user was already answering. It
  adds `--z-modal-top` (350) to the overlay, so both the panel and its scrim cover the dialog underneath. Two callers,
  and they only stay unambiguous because they're ordered against each other in the markup: the old-macOS notice
  (`routes/(main)/+page.svelte`, over the onboarding wizard) renders inside the layout's `{@render children}`, and the
  quit prompt (`lib/quit/`) after it, so the quit prompt wins. ❌ Don't add a third without deciding where it sits in
  that order and pinning it; unordered topmost dialogs are back to racing, and the guarantee stops meaning anything.
  Pinned by `lib/quit/QuitConfirmationDialog.svelte.test.ts`, `lib/ui/AlertDialog.svelte.test.ts`, and
  `routes/(main)/startup-gates.test.ts`; measured in the real app by `test/e2e-playwright/quit-gate.spec.ts`.

**`footerLeading`** puts a control on the SAME line as the action buttons, pinned left (`margin-right: auto` on the
wrapper, so the buttons stay hard right at any leading width). Use it for a modifier on the primary action, the way
`DeleteDialog` rides its "Move to trash" switch beside the confirm button; it renders only when `footer` does.
**`footerNote`** is one quiet line on a row of its own under that line (`flex-basis: 100%` in the wrapping footer), for
a hint ("AI is off, so…" on the Tell me about this card): as a second line inside `footerLeading` it centered the
buttons against two lines and pushed Close off the actions' row. Pass it only when there's something to say; an empty
note still takes its row.

**Edge and corner.** The dialog's corner is `--radius-dialog` (22px, a notch rounder than a stock window's
`--radius-window`), and its edge is TWO hairlines the way macOS draws a panel: a darker `border` outside plus a lighter
`inset 0 0 0 1px` ring just inside it, both alpha so the pair works over any surface. The inset ring rides the
padding-box corner, so it stays concentric with the border at any radius; keep it in the same `box-shadow` as the drop
shadow rather than adding a second declaration.

The drop shadow is `--shadow-dialog`, three stacked layers (wide soft cast, mid falloff, tight contact shadow), all
offset down only. It's separate from `--shadow-lg`, which is tuned for popovers and menus, and it goes much deeper in
dark mode where a light-mode-strength shadow would be invisible against the canvas.

On mount, once a tick has passed and nothing inside claimed focus, the dialog focuses the first field a person can type
into (`focus-trap.ts::focusFirstField`: an enabled, writable text `<input>` or `<textarea>`), else the overlay, which
carries `tabindex="-1"` so Escape/keydown events are captured either way. ❗ Never a button, checkbox, or radio: on
Windows and Linux Enter on a focused button activates that button instead of the dialog's default action (a dialog that
wants that, its safe answer focused, says so with `autoFocus={enterPressesFocusedButton()}`; a modified Enter, like a
dialog's own ⌘↩, still reaches `onkeydown`). So a dialog opened from a context menu or a shortcut takes keys at once,
and one with fields never opens on a field it has locked ("Edit server…" opened on the scrim because its sheet focused
the disabled Address). A dialog that wants a specific field focuses it itself, or calls `focusFirstField` on the part it
means. The overlay also carries `use:trapFocus` with Escape's action (`onescape ?? onclose`) (see § "Focus trapping"
below), so every `ModalDialog` consumer gets Tab containment and the Escape fallback for free. `trapFocus` deliberately
doesn't move focus on mount.

### Platform conventions

`ModalDialog` follows the platform's dialog habits by asking `convention()` (`#lib/platform`, `../platform/DETAILS.md` §
Conventions), ❌ never the OS. Each value is read once as the dialog mounts (conventions never change in a session).
Pinned on all five desktop rows, a11y included, by `ModalDialog.conventions.svelte.test.ts`, whose macOS block snapshots
the Mac markup and keys, so a convention change can't move them unnoticed.

- **Button order** (`dialogButtonOrder`, read through `dialog-keys.ts::affirmativeButtonFirst`): consumers write the
  footer in macOS order (Cancel first, primary last). On `affirmativeFirst` (Windows, KDE) `.modal-footer-actions` gets
  `flex-direction: row-reverse`, so the same buttons read primary first, still hard right, and
  `data-focus-order="reverse"` makes the focus trap walk them in that order (`focus-trap.ts::inReadingOrder`). A toast's
  `ToastActions` row follows the same rule (§ Toast system). The flip is per direct child of the row, so ❌ don't wrap
  several buttons in one element (it flips as one, and Tab with it). Win32 and Qt order the extra buttons the same way
  reversed, so no per-dialog branch is needed. Screen readers' browse mode still reads DOM order; Chromium's
  `reading-flow` could align it later (WebView2 only, unverified). A dialog an AGENT started (`startedBy` set) passes
  `entersInDomOrder`: its first Tab from the parked scrim lands on the first control in DOM order, the dismissing
  button, so Tab then Return never answers yes on an affirmative-first desktop. Every other dialog, the person's own
  guarded ones included (`opensOnItsOwn`: Locked items, a transfer's conflict or error), keeps the reading order
  (`ModalDialog.conventions.svelte.test.ts` pins both).
- **Alignment**: trailing (right) on every desktop: the Win32 guide, Qt's `KdeLayout`, and GNOME all right-align
  (sources and read dates for this and the button order: `docs/notes/windows-port/platform-conventions.md`).
- **Cancel keys** (`cancelKeys`): Escape on every row; on the Mac (`escapeOrCommandPeriod`) ⌘. too. `ModalDialog`
  prevents ⌘. (unprevented, AppKit reads it as `cancelOperation:`, a full-screen exit like Escape's) and presses it
  again as a synthetic Escape from where it landed, so whatever answers Escape (a popover in the body, an `ownsKeyboard`
  dialog, `escapeAction`) answers ⌘. too.
- **Return and the default button** (`enterActivates`; `dialog-keys.ts`). A dialog marks its default button with
  `Button`'s `isDefault` (`data-dialog-default`), at most one, and none where people should read first. Plain Return
  goes to the dialog's `onkeydown` first; a dialog that acts on it calls `preventDefault()` (❌ forgetting it presses
  the default button too, a double confirm). Unclaimed, `ModalDialog` presses the enabled default button. Per row:
  - `focusedButton` (Windows, Linux): a focused button takes Return as its own press, as today.
  - `defaultButton` (macOS, Apple's HIG): Return presses the default button only. On the default button it presses it;
    on any other FOOTER button (the dialog's answers) it does nothing at all: no press, no `onkeydown`, no fall-through
    to the default. Space presses the focused one. A button in the body (a recent path's row, a suggestion chip, Copy)
    keeps its own press, since it stands for the list row or token that Return commits on a Mac.
  - Everywhere: a control that owns Return keeps it (`ownsReturn`: a textarea, contenteditable, a combobox or `Select`
    trigger, a list, grid, tree, or menu, a link, a disclosure), so Return in a note is a new line.
  - Decision/Why (David, from Apple's HIG): someone who Tabbed to Cancel and pressed Return meant to cancel. A Mac
    Return on Cancel that pressed the default started a Move with "overwrite all" and moved files to the trash; that
    held in every dialog, not only where the default is `danger`, so the rule has no destructive special case.
  - Safety baseline: the app before the Windows port, where Return on a focused button pressed that button only. No
    keyboard path may confirm a data-changing action that baseline wouldn't have. Pinned per dialog class through
    `test-return-safety.ts`: `TransferDialog.return-safety.test.ts` (copy, move),
    `DeleteDialog.return-safety.svelte.test.ts` (trash, permanent), `rename-dialogs.test.ts` (the rename clash, the
    extension change), `questions.return-safety.svelte.test.ts` (rollback, locked sources), and
    `TransferProgressDialog.conflict.test.ts` (the decision prompt).
  - A11y: `isDefault` adds `Enter` to the button's `aria-keyshortcuts` (VoiceOver has no other "default button" cue on
    the web); the access key joins it (`Enter Alt+S`).
  - Decision/Why: the dialog owns WHICH button is default, the convention owns what Return does with it, so one marker
    serves all five rows. Decision prompts (`../file-operations/decision-keys.ts`) keep their own Enter (the safe
    answer), which never comes from a focused button (`isButtonLike`).
- **The per-dialog Return table** (each decided on purpose; "focus" is `autoFocus={enterPressesFocusedButton()}`, so the
  safe answer takes focus only where Return presses the focused button):
  - No default, safe answer takes focus off the Mac (Apple's HIG: no default button where people should read first, ❌
    not even Cancel): the quit prompt (Keep working), the tool question (Decline), the rollback question (Cancel), the
    data wipe's question (Cancel), the settings import's review (Cancel). On the Mac Return does nothing there; Escape
    and ⌘. take the safe way out.
  - Default, `danger`: permanent delete, Delete AI model, Forget memory, the rename clash's "Overwrite" when the volume
    has no trash. Return from the body confirms, as before; on another footer button the Mac rule above applies.
  - Default, focus off the Mac only: the unopenable archive's Make a zip, or its Cancel where no zip is on offer, the
    data wipe's done Quit, Sources gone's Continue, the stale drive's Close, the viewer's Copy and "Save as file", the
    finished transfer's Close. Same Return as before.
  - Default, marking the button their Return already pressed: the alert's OK, trash, copy and move, new file, new
    folder, unlock, go to folder, license activate and try again, sign in, crash report Send, the MTP and ptpcamerad
    Retry, the rename clash's Continue or Move-to-trash overwrite, the extension change's Use, and Change attributes'
    Change (only once a control is touched; `ChangeAttributesDialog.return-safety.svelte.test.ts`).
  - Default on one step only: the add-server sheet's "already saved" step marks and focuses "Open it", which changes
    nothing, so Return never writes over the saved server.
  - No default, unchanged: locked sources (Move anyway clears a Locked flag, so Return mustn't press it), the What's
    new, reminder, expiration, the update choice (a background check opens it, so a stray Return mustn't choose), Move
    to Applications, SMB link consent, acknowledgements, About, About this, and suggested-ops dialogs (Return pressed
    nothing there before either), multi-rename and the bulk-rename review (Return in a field starts; their own rules),
    the query dialogs (`ownsKeyboard`), the error report and feedback (⌘↩ sends).
  - Default on one step only: Synchronize folders' review step marks Start (Return starts what's listed there); its list
    step has none, since Return there is the treegrid's and ⌘↩ opens the review (`apps/desktop/src/lib/sync/DETAILS.md`
    § Keys).
  - Decision prompts (`letterKeysAnswer`: the transfer conflict, the operation conflict, the transfer error): Enter is
    their safe answer (Skip, Close) from anywhere but a button; on a Mac footer button it does nothing. The onboarding
    wizard is no `ModalDialog` and keeps its own keys.
- **Access keys** (`accessKeys` is `underlinesAfterKeyboardUse` on Windows, `underlinesWhileAltHeld` on every Linux
  desktop, `none` on the Mac; `access-keys.ts`): Alt plus a control's letter presses it (a button, a checkbox) or
  focuses it (a text field, via its `<label>`). Letters come from the labels as rendered (word initials first, unique
  per dialog, case-insensitive), so every language gets its own and no translator places a marker; a label with no
  Latin, Greek, or Cyrillic letter (Chinese, Japanese) takes a free `a`–`z`, as Windows does. Each control also gets
  `Alt+X` in its `aria-keyshortcuts`, after any key the dialog named itself (`F2 Alt+B`), unless that's already an Alt
  key. The key goes to the dialog's `onkeydown` FIRST: one it claims (`defaultPrevented`) never presses a control.
  `keyScope` reserves the dialog's own Alt+letter commands' letters (the multi-rename sheet's options, About this's
  Stop), which are its access keys already, so nothing else is given them. A `letterKeysAnswer` dialog (bare letters
  answer it, shown on its buttons) gets none: one key scheme per dialog, and its report offer stays keyless on purpose.
- **When they show** is the platform's cue rule (`keyboard-cues.ts`, § Command menus has the rule): on Windows once the
  keyboard is in use in the dialog (from the start in one a key opened; after Alt, F10, Tab, an arrow, or an Alt chord
  in one a click opened) and then for the dialog's life; on Linux while Alt is held; always under Windows' "Underline
  access keys" (the `underline-access-keys` class). Shown letters repaint when the labels change under them.
- **How they show**: the letter underlined in the label, as Win32, GTK, and Qt draw it, painting the picked occurrence
  (`accessKeyRangeIn`: its first word-initial occurrence, else its first, the allocator's own order) under the
  `cmdr-access-key` highlight. A label without its letter (Chinese, Japanese) carries it after the label all the time,
  "保存 (B)", as GTK and Qt apps write a CJK mnemonic: an `aria-hidden` `.access-key-suffix` span appended to the
  label's element, kept out of the label text the allocator reads, and removed with the dialog.
- Decision/Why: underlines through the CSS Custom Highlight API, ❌ never by wrapping the letter in markup. The label is
  a consumer snippet whose text nodes Svelte owns; a `Range` paints over them without touching them. The suffix is the
  one DOM write, appended last so Svelte's anchors stay before it. Without the API (an old WebKitGTK) a keytip badge
  under each control stands in (`.access-key-tip`), the only place keytips still draw; WebKitGTK's `::highlight()` with
  `text-decoration` is unverified on a Linux machine (Chromium and WKWebView support it).
- Gotcha: Alt plus a numpad key never names an access key (`accessKeyLettersOf`): Windows types a character by its code
  that way (Alt, 0, 2, 3, 3 for é), one Alt keydown per digit, and a label like "Delete 3 items" can hold the digit `3`
  as its key once its letters are taken. Without the guard, typing é in a dialog field could press it.
- Decision/Why: Windows moves to underlines (D5 in `docs/specs/windows-port-plan.md`, David, 2026-11-18, reversing the
  earlier keytips): they match the in-page menu bar's, and Windows' "Underline access keys" setting governs them.
- Gotcha: a lone Alt in a dialog is the in-page bar's to ignore (it's inert under a dialog), and on Windows the window's
  `SC_KEYMENU` guard keeps it from Windows' own menu loop (`apps/desktop/src-tauri/src/platform/windows/keymenu.rs`;
  unverified on Windows for dialogs).

### Scrim clicks

Every click inside the panel bubbles to the overlay's `onclick`, so `handleOverlayClick` checks that the click landed on
the scrim itself BEFORE it reads `closeOnOverlayClick` or `onclose`. The order matters: the click on × or on a button
that closes the dialog arrives after the host has already torn down what the dialog's props derive from, in the same
event dispatch and before Svelte unmounts anything. Reading `onclose` then re-evaluates its getter against that
torn-down data. The Selection dialog's `onclose` comes off a `config` derived from the pane snapshot the page nulls on
close, so every commit click threw (ERR-3ZQDK, ERR-D9XF2). Pinned by
`lib/selection-dialog/SelectionDialog.svelte.test.ts` § "closing from inside the dialog", through
`test/fixtures/selection-dialog-host-fixture.svelte`.

**That mount focus is conditional: the scrim skips it when focus already sits inside the overlay.** Child components
mount BEFORE their parent, so a field that autofocuses in its own `onMount` (`NewEntryNameField`, in the New folder and
New file dialogs) resolves its post-`tick()` `.focus()` first, and an unconditional scrim focus would take it straight
back — the F7 dialog opened with a dead name box that needed a click before typing (#84). A dialog that focuses a
control from ITS own `onMount` (`GoToPathDialog`) runs AFTER the scrim and was never affected; `Button`'s `autoFocus`
lands later still, one task on (`setTimeout`, since a covered window gets no animation frame).

**Gotcha: `.modal-overlay:focus` must keep `outline: none`.** The scrim is `inset: var(--titlebar-height) 0 0 0`, so
three of its four edges sit outside the viewport and only the TOP ring edge is visible: the UA focus ring reads as a
mystery 3px line spanning the whole window, tucked under the title bar (~2px above the content, the ring's offset). It
shows up whenever `:focus-visible` matches the programmatic focus, which WebKit decides from the last input modality: a
dialog raised right after load with no click yet (the post-update "What's new" popup) gets it, while the same dialog
reopened from a menu click doesn't. That intermittence is what makes it look like a rendering artifact.

**Why: a UA focus ring uses `-webkit-focus-ring-color`, which follows the macOS SYSTEM accent, never `--color-accent`.**
So on a machine whose OS accent is Green while `appearance.appColor` is `cmdr-gold`, the ring paints `#61bb46`
(`--color-apple-green`, the exact `NSColor.controlAccentColor()` green) in an otherwise gold UI, and the color is no
help in tracing it back to a focus ring. Any element we focus programmatically and don't style owes itself the same
`outline: none` (verified on macOS 15 / WKWebView, from a user screenshot of 0.38.1, 2026-08-12).

### Scrollbar gutters

**Every scroller inside a dialog reserves its gutter (`scrollbar-gutter: stable`) and gives it back from its spacing.**
With a mouse connected, macOS shows classic scrollbars, and WebKit lays out a scroller inside the `position: fixed` flex
overlay as if its bar weren't there: the content ran 17 px wider than its box and panned sideways, and the right inset
shrank from 20 px to 3 px (#889). It reproduces in plain DOM and survives every centering, `display`, and containment
variant tried; only a reserved gutter avoids it, because then the bar never changes the content box.

- **The scroller owns the inset** (`.modal-body.scrolls`, onboarding's `.step-shell`): `padding-right` is the inset
  minus `--spacing-scrollbar-width`, so the content's right edge sits on the title's inset with or without a bar.
  `.scrolls` marks the modes whose body IS the scroller (`bodyScrolls`: `growDownward` or `resizable`, minus `resizable`
  - `fillBody`); a body that doesn't scroll gets no gutter.
- **The scroller sits inside the body's inset** (What's new `.scroll-area`, Acknowledgements `.packages-scroll`): it
  pulls its right margin out by the bar's width, so the gutter lands in the inset. `.packages-scroll` already overhangs
  8 px for its striped rows, and 8 + 17 doesn't fit in 20, so it stops at the panel edge (`min()`): the stripes end at
  the bar and their text sits 5 px inside the title's inset.
- **The token** comes from `trackScrollbarWidth` (`scrollbar-width.ts`): an off-screen unstyled probe, read as
  `offsetWidth - clientWidth`, re-read by a content-box `ResizeObserver`. macOS flips the scrollbar style live (a mouse
  plugged in or out, "Show scroll bars" changed) and WebKit re-lays-out the scrollers that can scroll, which is why the
  probe holds an oversized filler: an empty one followed a flip to overlay but not back to classic. (Verified on macOS
  27 WKWebView, `AppleShowScrollBars` changed with its `AppleShowScrollBarsSettingChanged` distributed notification,
  both directions, 2026-11-04.)
- **Measured on 2026-11-04 at 125 % text, classic bars**, content right inset from the panel edge, title at 21:
  `delete-all-data`, `alert/path-past-display-cap`, `suggested-ops/servers` went from 21 with `scrollWidth` 17 px over
  `clientWidth` (content under the bar) to 21 with no sideways scroll; What's new's text stayed at 25 (its 4 px
  breathing room) and Acknowledgements' stripes moved from under the bar to its edge. Overlay bars read the same as
  before the fix. The E2E lanes pin overlay bars, so this is covered only by the unpinned runs in
  `test/e2e-playwright/DETAILS.md` § "The scrollbar pin".

## The started-elsewhere guard

A tool can open a dialog or the inline rename editor while a person types in the rail. `ModalDialog` takes focus as it
appears, so the Enter that ends their sentence would confirm a copy they never read. `started-elsewhere-guard.ts` is the
one answer, active when a host passes `startedBy` (`ModalDialog`, `InlineRenameEditor`). That comes from the opening
event's `guard: true`, which the backend sets for the agent and for an outside client off direct mode
(`crates/cmdr-tools/src/policy.rs`), and which `mcp-listeners.ts` reads failing closed. A direct-mode client's dialog
opens as before.

`opensOnItsOwn` is the same guard for a dialog that appears by itself whoever started the work behind it, like a running
operation's question. It names nobody, so its line only says the keyboard waits. `letterKeysAnswer` lets a bare letter
through once armed, with no click or Tab first, for a dialog with no field whose letters are its answers. It only drops
the gesture rule: the quiet window still applies.

`tool-raised.ts` decides `opensOnItsOwn` for a sheet a tool only raises indirectly, several async steps away, like
`SignInSheet`, `UnlockDialog`, and `BulkRenameReviewDialog`: the rail holds focus, or a tool navigated in the last 30 s.
Decision/Why: this reads two facts over threading an initiator through navigation and connecting, since both are wrong
only in the safe direction (a person's own sheet takes one click or Tab before it takes text). A background job's
password prompt knows better, so there `UnlockDialog`'s `arrival` decides instead: `own-press.ts` tells whether the
person started that job a moment ago and has pressed nothing since.

- **It starts unarmed.** It arms once `ARM_QUIET_MS` (800) have passed with no key activity anywhere and no key down.
  Every keydown and keyup restarts the clock, repeats and IME composition included, since a modifier sends no repeats
  and a held Shift would otherwise arm.
- **Unarmed, every key but Escape is swallowed**, in the capture phase on `window`, ahead of the dialog's handlers, the
  focus trap, and the field. Primary-button presses in scope are ignored for the first `PRESS_IGNORE_MS` (300).
- **Arming doesn't let text in.** Someone who pauses and carries on typing would edit the destination, and Enter would
  commit it. Until a click or Tab, only Enter, Escape, Tab, and bare modifiers get through, focus stays parked on the
  overlay (an autofocusing child comes back to it through `focusin`), and `beforeinput` is refused for paste and
  dictation.
- **A click works from 300 ms on, armed or not.** The muted button says the keyboard can't reach it yet. It isn't
  `disabled`, and `dialog_confirm` isn't input, so neither is filtered.
- **A key held from before the guard exists** only shows in later events: an unseen modifier in an event's state, or a
  repeat of a key it never saw go down. Either disarms it and is swallowed.
- **Keys that lie.** A blur clears what's down (its keyup won't arrive), macOS sends no keyup for a key released under
  Command (a Meta keyup clears those), and Caps Lock is "down" for as long as it's on, so it isn't tracked.
- **A dialog** also passes `shiftUpgradesToPermanent = false` when it's `DeleteDialog`. **An editor**: the first Tab
  only unlocks text (a later one cancels as ever), a click away cancels instead of saving a name nobody chose, an arrow
  doesn't chain (a step saves the name it leaves, unasked), and focus goes back where it came from, ❌ never the pane
  (`rename-flow.svelte.ts`). `../file-explorer/rename/DETAILS.md` § Ending a rename session.
- **Look**: `data-armed` on the overlay or the field is the state to read. The primary or danger button trades its fill
  for tokens that hold AA, since opacity wouldn't. A `role="status"` line says who started it, and while unarmed, that
  the keyboard waits. No motion, so `prefers-reduced-motion` has nothing to change.

Gotcha/Why: `ModalDialog` reads `startedBy` once at init. A host's prop getter can read state that's gone by the time
`onMount`'s `await` comes back (a dialog's `question` prop).

Timing is David's to QA by hand, ❌ never from captured frames. The state machine is pure and fake-timer tested.

## AlertDialog

`AlertDialog.svelte`: the one-action alert (`ModalDialog` + a single primary button, `role="alertdialog"`). Props:
`title`, `message`, optional `path`, optional `buttonText` (defaults to "OK"), `onClose`. Enter and the button both
close it. For an alert with a second way out, `children` goes under the message, `action` is a button before the default
one, and `onkeydown` hears its letter (`TransferCanceledAlert.svelte`). `showAlert(title, message, path?)` on the pane
dialog state is how the app raises one.

**A path goes in `path`, never inside `message`.** When an alert is ABOUT a path (too long, gone, unreadable), that path
is the payload the user has to act on: it renders under the message in a `CopyBox`, so it's monospace, selectable, and
copyable, instead of being a wall of unbreakable text mid-sentence. Passing `path` also switches the panel from
`WIDTH_PX` (420px) to `PATH_WIDTH_PX` (630px, 1.5×): the payload is one long unbreakable string, so every extra pixel is
one less wrapped line.

**The path display is capped at 1000 characters, middle-truncated**, keeping the filename (the tail carries the
meaning). macOS tops out at 1024 bytes per path, so the cap only bites a pathological string that would otherwise
stretch the dialog into a wall of text. Copy still carries the WHOLE path: the cap protects the layout, and the
clipboard has none.

## Focus trapping (`focus-trap.ts`)

`use:trapFocus` is the one mechanism that keeps keyboard focus inside a modal surface. `aria-modal="true"` is
assistive-tech semantics only — the browser happily tabs focus out of an overlay, into a background where the global
shortcut dispatch is suppressed while the dialog flag is up. That's a full keyboard lockout (the command palette's
Tab-Tab bug: Esc, ⌘⇧P, and Tab all dead, mouse-only recovery). The action does three jobs:

1. **Tab wrapping**: Tab on the last tabbable wraps to the first; Shift+Tab mirrors. The tabbable list is queried fresh
   on every keypress, so dialogs whose controls mount and unmount (the onboarding wizard, filter popovers) stay trapped.
   It excludes `[disabled]`, an explicit `tabindex="-1"`, and anything under `[hidden]` — a control can be natively
   focusable AND out of the tab order, and Ark's `Select` ships both shapes (a visually-hidden `<select tabindex="-1">`
   mirroring the value, and a `[hidden]` `tabindex="0"` listbox when closed). Focusing either is a silent no-op in a
   real browser, which strands the wrap on something the user can't see. There's no computed-style filtering, though:
   jsdom/happy-dom return `null` for every `offsetParent`, which would empty the list in tests. The list is in READING
   order: a `[data-focus-order="reverse"]` row (`ModalDialog`'s footer where the affirmative button goes first) lists
   its children last to first. With such a row inside, the trap moves EVERY Tab itself (the browser's mid-list step
   would walk the row backwards), skipping what `checkVisibility()` says isn't rendered and all but one radio per group,
   as the browser would. A control with a use of its own for Tab carries `data-own-tab` while it has one ("Go to folder"
   completing a path): the trap leaves a plain Tab there to it, never ⇧Tab. When nothing came of it, the control hands
   it back with `focusNextStop`.
2. **Leak guard**: a document-level capture `focusin` listener pulls focus back if it lands outside the container anyway
   (a programmatic `.focus()` from background code). The pull-back is deferred by one microtask so a closing dialog's
   own focus-restore (`onDestroy` → `restoreFocus(...)`) wins — the action's destroy unregisters the trap before the
   microtask runs. Focus in a command menu over the dialog (the Mac bar, a context menu: § Command menus) stays: the
   menu gives it back on a pick or Escape.
3. **Escape fallback**: if Escape fires while focus is outside the container (the broken state the guard exists for),
   `onEscape` runs. When focus is inside — the healthy state — the action stays out of the way and the dialog's own
   Escape handler works as usual.

Traps **stack**: with several mounted (a `FilterChipPopover` inside `QueryDialog`), only the most recently mounted one
enforces; closing it hands enforcement back down. That's what gives nested popovers their "Esc closes only the popover"
semantics on the leaked-focus path. A trap with `enabled: false` is parked: still mounted, skipped when finding the top
one (`Popover`'s `passive`, whose field sits outside it).

Usage: `use:trapFocus={{ onEscape: <close callback> }}` on the dialog's outermost element (the one carrying
`role="dialog"`). Omit `onEscape` only for dialogs that must swallow Escape (the onboarding wizard). All listeners run
in the capture phase, so inner `stopPropagation()` calls (which every dialog makes to shield the file explorer) can't
starve the trap.

**Enforced by**: `cmdr/dialog-needs-focus-trap` (ESLint) — any element with a static `role="dialog"` /
`role="alertdialog"` must carry `use:trapFocus` on the same element. Opt out with an
`<!-- eslint-disable-next-line cmdr/dialog-needs-focus-trap -- <reason> -->` comment above the element; nothing opts out
today, and the case that used to (an in-pane, non-modal SMB credential form, where trapping Tab would have walled off
the other pane) is gone: every credential ask is the modal sign-in sheet now. Components passing `role` to `ModalDialog`
as a prop don't repeat the directive — the primitive owns it. Tier-2 Playwright coverage lives in
`test/e2e-playwright/focus-trap.spec.ts`; the action's unit tests sit next to it in `focus-trap.test.ts`.

## Focus restore (`focus-restore.ts`)

Every overlay that remembers where focus was at open and puts it back at close (`ModalDialog`, the command palette, the
onboarding wizard, a toast, and the `Menu` consumers' `restoreFocus`) goes through `captureFocusOrigin()` /
`restoreFocus(origin, { leaving })`, ❌ never a bare `.focus()` on the remembered element.

- **The home.** `DualPaneExplorer` registers itself (`registerFocusHome`). An origin inside it is remembered as "the
  home", and restoring it calls the explorer's refocus (`focusActivePane`: the focused pane's list, with
  `preventScroll`). A bare `.focus()` on the remembered list would scroll the view off the cursor (the listbox is taller
  than its scroller), and after the palette's "Switch pane" or ⌥F1 → `Tab` it would land on the pane that's no longer
  focused. A remembered list that unmounted meanwhile (a view toggle) still restores, because the origin is the home,
  not the node. `focusHome()` is the same move for code with no origin (the Ask Cmdr rail's Escape).
- **A home control that keeps focus** (`FocusHome.keepsFocus`: pane chrome) is remembered as itself (`home-control`), so
  a menu opened from the volume button goes back to that button on close, the menu-button pattern. When it's gone by
  then (a navigation re-rendered the path), focus goes home.
- **Focus that already moved on stays.** When focus sits in another OPEN menu (`isFocusInOpenMenu`, which asks the menu
  stack; a closing menu leaves the stack before it restores), another dialog, or the toast stack (`[data-toast-stack]`,
  where "Move focus to the notifications" put it while the palette was still up), restoring does nothing: closing the
  old volume chooser after `Tab` re-opened it on the other pane once stole focus from the new one (2026-10-15 VoiceOver
  spike). A dialog passes its own element as `leaving`, since focus is still inside it while it closes. Same for a home
  element the home says keeps focus (`FocusHome.keepsFocus`, pane chrome in the explorer): the palette runs its command
  BEFORE it unmounts, so "Move focus to the pane controls" would otherwise be undone by the palette's restore.
- **`isFocusAdrift()`** (focus on `<body>` or on the home's root) is what the file lists check to re-home focus when
  they mount, unmount, or land a new folder's cursor row (`file-explorer/views/list-focus.svelte.ts`). False in a window
  with no home.
- **Stranded focus comes home** (`#lib/stranded-focus.ts`, main window): when ANY focused element leaves the page and
  focus falls to `<body>`, `focusHome()` runs. Gotcha/Why: the corner hourglass is a tab stop inside `{#if visible}`;
  clicked, then unmounted when indexing ended, it left arrows reaching no pane until `Tab`. It triggers on `focusout`
  (checked in a task, so a closing overlay's own `restoreFocus` in the same flush wins and the guard finds focus off
  `<body>`), with a `keydown` fallback for an engine that fires nothing on removal (happy-dom fires nothing; the WebKit
  behavior is unverified, so the fallback is load-bearing until someone checks). It stays out while a dialog, menu, or
  command menu is mounted (`[role=dialog]`, `[role=alertdialog]`, `[data-menu]`, `[data-command-menu]`), while the
  window isn't focused, during Quick Look, and in a window with no home. `focus-watchdog.ts` still warns for what it
  can't fix.

## Dialog registry

`dialog-registry.ts` exports `SOFT_DIALOG_REGISTRY` (a `const` array) and the derived `SoftDialogId` union type. Using a
`dialogId` not in the registry produces a TypeScript error. The registry is sent to the Rust backend at startup so the
MCP "available dialogs" resource stays in sync.

To add a new dialog:

1. Add an entry to `SOFT_DIALOG_REGISTRY` in `dialog-registry.ts`.
2. Pass the new id as `dialogId` to `ModalDialog`. MCP tracking is then automatic.
3. Add a row to the dev dialog gallery so it's design-reviewable (`dialog-gallery-coverage` fails until you do). How to
   write the row: `../dialog-gallery/DETAILS.md` § Adding an entry.

`notifyDialogOpened` / `notifyDialogClosed` take a `SoftDialogId`, not a `string`. That's the seam a dialog can slip
through untyped: `OnboardingWizard` calls them directly and never touches `ModalDialog`, so a loose type there would let
an unregistered dialog exist that MCP knows nothing about.

`bulk-rename-review` is an Ask Cmdr-owned modal mounted beside the rail, rather than a pane command dialog. Its review
rows are display-only; the frontend returns opaque proposal and row ids to the backend for preflight or apply.

### Reading the inventory (`open-dialogs.svelte.ts`)

The same paired announcement feeds a reactive `SvelteSet` that anything can ask: `isAnySoftDialogOpen()`,
`blockingSoftDialog()` (the topmost one that blocks a file operation), and `isDialogOpen(id)` for one named dialog. The
last one is how an ambient affordance steps aside for the dialog it points at, without the hosting component threading
its own visibility flag down: `#lib/onboarding/`'s FDA badge hides while the onboarding wizard's own FDA step is up.
Reads only. ❌ Marking a dialog open from anywhere but `ModalDialog` (or the two hand-registrars, `OnboardingWizard` and
`rename-editor-presence.ts`) breaks the set's exhaustiveness.

### Generic close (`dialog-close-registry.ts`)

The MCP `dialog` tool's generic `close` action closes any registered soft dialog by id. `dialog-close-registry.ts` holds
a `Map<SoftDialogId, () => void>` that `ModalDialog` keeps pointing at its CURRENT `onclose` from an `$effect` (every
soft dialog goes through it, `QueryDialog`'s three ids included). The backend emits `mcp-close-dialog { id }`; the
main-window router (`listener-setup.ts`) calls `closeDialogById(id)`, which runs the dialog's own close, unmounting it
(→ `notifyDialogClosed` → the backend `SoftDialogTracker` → the tool's `SoftDialogDisappeared` ack). A dialog rendered
without an `onclose` isn't in the map, so `closeDialogById` returns `false` and the tool reports an honest failure
rather than silently closing nothing. `unregisterDialogClose` only clears an entry that's still its own registration, so
a rapid remount can't have the outgoing instance evict the incoming one.

The effect is what makes a CONDITIONAL `onclose` safe. `TransferProgressDialog` withdraws its close while a conflict is
on screen, so the arrow is a `$derived` with a fresh identity per flip; a register-on-mount / unregister-on-destroy pair
would unregister by an identity the map no longer holds and leave the entry behind, and MCP would answer `true` for a
dialog that isn't open. The effect re-registers on each change and its cleanup covers destroy.
`ModalDialog.svelte.test.ts` pins both directions.

## Tooltip (`../tooltip/tooltip.ts`)

Global tooltip system via Svelte action. Apple-style frosted glass appearance, 400ms show delay, auto-flips above/below
viewport.

### Why the native `title` attribute is banned

`cmdr/no-title-attribute` rejects a `title` on any literal HTML element. Four reasons, in the order they matter here:

1. A native title never appears on keyboard focus, only under a hovering mouse. In a keyboard-first app that makes the
   hint invisible to the primary input. The action binds `focus` / `blur` alongside `mouseenter` / `mouseleave`.
2. The engine's delay (roughly 1-2 s) can't be tuned, so a native title lands about a second after ours. Two hints one
   span apart in the same row, appearing a second apart, reads as a bug.
3. It's OS chrome: it ignores our dark/light tokens, type, and reduced-motion preference.
4. Screen readers announce `title` inconsistently. The action wires `aria-describedby` to the live tooltip element,
   appended to any description the trigger already carries (`Button`'s `aria-describedby`) and put back on hide.

A native title also can't be dismissed with Esc or carry `shortcut` / `overflowOnly` / rich content.

The action strips any `title` it finds on its node (on both init and `update`), so the two can never double up; the rule
is about elements that never got the action, not about conflicts.

**When converting, keep the element's `aria-label`.** The action sets `aria-describedby`, which DESCRIBES a named
element rather than naming it, so dropping the label on an icon-only control would leave it anonymous. Where the title
was the only accessible name and no label exists, add one.

Exempt inside the rule: `iframe` / `embed` / `object`, whose accessible name IS the title (axe's `frame-title`), and
`abbr` / `dfn`, where the title is the term's expansion rather than a hover hint. A `title` prop on a COMPONENT
(`<SettingsSection title={…}>`) is an ordinary prop and never flagged.

Usage:

```svelte
import { tooltip } from '#lib/tooltip/tooltip'

<!-- Plain text -->
<span use:tooltip="Simple tooltip">...</span>

<!-- Rich HTML (supports <br>, <span class="...">, etc.) -->
<span use:tooltip={{ html: 'Line one<br>Line two' }}>...</span>

<!-- Lazy rich HTML: built when the show delay ends (and on a live update while shown), so a per-row tooltip
     costs nothing until hovered. An empty result shows nothing. -->
<span use:tooltip={{ html: () => buildRowTooltip(entry) }}>...</span>

<!-- Text + keyboard shortcut badge -->
<span use:tooltip={{ text: 'Save', shortcut: '⌘S' }}>...</span>

<!-- Only show when text overflows -->
<span use:tooltip={{ text: longText, overflowOnly: true }}>...</span>

<!-- Live rich content: the caller owns a hidden host, the action adopts its CONTENT child on show -->
<span use:tooltip={{ contentEl: tooltipContent }}>...</span>
<div hidden>
  <div bind:this={tooltipContent}>
    <ProgressBar value={progress} size="sm" />
    <span>{label} · {eta}</span>
  </div>
</div>

<!-- No tooltip (pass undefined or '') -->
<span use:tooltip={undefined}>...</span>
```

`TooltipParam` type: `string | { text?, html?, shortcut?, overflowOnly?, contentEl? } | null | undefined`.

The tooltip element has `white-space: pre-line` and uses global CSS classes, so `<span class="size-mb">` etc. work
inside `{ html }` tooltips. The `html` variant renders via `innerHTML`; only use with trusted content.

### Showing one without a hover (`showTooltipNow`)

`showTooltipNow(node, param)` puts a tooltip up immediately: no hover, no focus, no 400 ms delay. `hideTooltipFor(node)`
takes it down again, and only if that node is the one showing. The element joins the normal bookkeeping, so its own
`mouseleave` / `blur`, the next keypress, and any other trigger's show all dismiss it the usual way.

It exists for one shape of problem: the app has something to say in answer to a press the user just made, and the answer
belongs on the control they pressed. The onboarding wizard's missing-API-key warning is the case that motivated it.
Neither event path can fire there — the pointer is already sitting on the button, so no `mouseenter` is coming, and a
keyboard press has just set `hoverSuppressed` — which is why the function clears that flag: this is the app speaking,
not a hover the user didn't ask for.

❌ Never reach for it to show something a hover or focus would have shown anyway. An unrequested tooltip is a popup; it
earns its place only as a direct answer to an action.

**A refusal is `{ tone: 'warning' }` plus `{ transient: true }`**: the house's in-place, one-off "that didn't happen".
The `tone` param draws the box in the warning pill's colors (`cmdr-tooltip-warning`: `--color-warning-bg-solid`, a
`--color-warning` hairline, `--color-warning-text`, opaque), set by the action like `cmdr-tooltip-rich` and dropped when
the next tooltip takes the singleton. `transient` adds dismissals beyond the usual ones (any key, another show): the
next `pointerdown` or `wheel` anywhere (capture phase), and `TRANSIENT_TOOLTIP_MS` (8 s), paused while the pointer rests
on it (WCAG 1.4.13). A wheel, not `scroll`, because a list scrolling itself (a reload, the cursor kept in view) isn't
the person acting. The anchor rarely holds focus (a list row under `aria-activedescendant`), so its `aria-describedby`
goes unheard: the caller says the same words through its `LiveAnnouncer`. Decision/Why a tooltip and not the surface's
status line: a refusal is about the last press, not a lasting state, and text in a status line outstays it and shifts
the controls beside it. The Synchronize folders dialog's refused row keys are the first caller (`#lib/sync/DETAILS.md` §
The session); Debug > Components > Tooltips shows one.

An open tree row (`role="row"` or `treeitem` with `aria-expanded="true"`) can carry a tooltip: `hasOpenPopup` reads
`aria-expanded` as an open popup only on other roles, since a tree row's children open in place.

### Live rich content (`contentEl`)

For a tooltip whose content updates while it's shown (a ticking counter, a `ProgressBar` whose width transition must
survive), pass `contentEl: HTMLElement`. Precedence is `contentEl` > `html` > `text`/`shortcut`. On show the action
**reparents** that element into the shared tooltip; on hide / destroy / param swap it moves it back. Because the DOM
node persists, Svelte keeps updating it in place: transitions glide instead of resetting, counters don't flicker, and
all the existing tooltip machinery (delay, positioning, glass styling, a11y) comes along.

Rules for callers:

- **The element must stay owned by a hidden host you render.** Wrap the live content in a `<div hidden>` host and pass
  the inner content element (not the host) as `contentEl`: `<div hidden><div bind:this={content}>…</div></div>`. The
  action borrows the inner element while shown and returns it to the hidden host on hide, so your reactive bindings keep
  working. Don't hand it a one-off element you then drop. **Pass the content element, not the hidden host itself — an
  adopted element keeps its own `hidden` attribute and would render invisible inside the tooltip.**
- **Give the content a stable `min-width` (no `ResizeObserver`).** The action positions once after attaching, then can't
  see later content mutations, so growing text would push out of the tooltip without repositioning. Fix the width with
  CSS on the content element (a fixed `min-width`, like `IndexingStatusIndicator`'s 200px tooltip column) so the
  measured size stays steady as counters tick.
- **`aria-describedby` reads the tooltip's text**, so the content must carry the real label (and ETA) as text, not only
  a decorative bar.

The reparenting is singleton-safe: the shared tooltip element is app-wide, so if another trigger's tooltip shows (or the
live update path re-renders) while your element is adopted, the action returns yours to its host first instead of
orphaning it. If the host unmounted mid-show, the element is just detached (guarded by `isConnected`). Covered by
`tooltip.test.ts`.

**Gotcha (detached trigger → corner tooltip)**: the show is deferred by a 400ms timer. A virtual-scroll row recycled
while hovered is removed from the DOM **without** firing `mouseleave`, so the timer would otherwise survive and later
fire against a detached node — whose `getBoundingClientRect()` is all-zero, dumping the tooltip in the window's top-left
corner. Two guards prevent this and must both stay: (1) the action's `destroy()` cancels a pending timer it owns
(tracked via `timerNode`), since `activeElement` is still null during the delay window; (2) `showTooltip` /
`positionTooltip` bail when `isTriggerDetached(el)` (`!el.isConnected`). Don't replace the `isConnected` check with a
zero-rect heuristic — happy-dom reports zero rects for every connected element, so it false-positives the whole test
suite. Covered by `tooltip.test.ts`.

**While a menu is open, only its rows show tooltips.** Tooltips sit at `--z-tooltip`, above every layer, so a file row
behind the open volume switcher once drew its tooltip right over the menu. `showTooltip` drops a show whose trigger is
outside `[data-menu]` / `[data-menu-submenu]` while one is in the document, read at show time so a show pending when the
menu opened is dropped too. This matches macOS, where an open menu owns the screen. Covered by `tooltip.test.ts` §
"while a menu is open".

**Pressing a trigger hides its tooltip, and a trigger with its popup open shows none.** Clicking the volume chip once
opened its menu with the chip's "APFS" tooltip still drawn over it: the pointer never left the chip, so no `mouseleave`
came. A `pointerdown` on the trigger hides its tooltip (and drops a pending show); keyboard activation is already
covered by the global keydown dismiss. `showTooltip` also drops a show whose trigger says `aria-expanded="true"`, read
at show time, so a menu button needs no `isOpen ? '' : text` param of its own. Covered by `tooltip.test.ts` § "when its
trigger is pressed".

### InfoTip

`InfoTip.svelte` packages the commonest `contentEl` shape: an info glyph whose whole job is to hold the long version of
a nearby label. `text` gives it a plain string (its `backticked` parts drawn as code, `code-text.ts`), a `children`
snippet gives it real paragraphs and lists (rendered into the hidden host described above, so the caller keeps owning
the markup and its rhythm). `label` is required, since the glyph carries no visible text.

Reach for it wherever a surface would otherwise lead with a paragraph nobody asked for: onboarding's step 4 puts one on
each of its four `SettingRow`s (through `labelTrailing`) and leads with a half-line instead. `cmdr/prefer-ui-primitive`
enforces it: a `<button>` whose only meaningful child is `<Icon name="info">` is this component, whatever the class
says.

`align` picks between two geometries, and the default is right unless the tip is a flex item in a row taller than one
line:

- `inline`, the default: a length `vertical-align` drops the glyph onto the optical middle of the text it follows. ❌
  Padding can't do this; the reasoning is in the component's own comment.
- `radio-row`: for a `RadioGroup`'s `itemTrailing` slot. `.radio-row` is a flex container as tall as a label plus its
  description, so `align-items: center` hangs the glyph a couple of pixels below the words it belongs to. The variant
  top-aligns it and gives it `RadioGroup`'s label line box (`--font-size-sm`) plus the item's own `--spacing-xs`
  vertical padding, landing it on the LABEL's line. `content-box` keeps that padding outside the line box. `StepAi`'s
  local-model option is the caller. ❌ Don't reach for it in a row whose first line isn't `--font-size-sm` text with
  `--spacing-xs` above it: the numbers are `RadioGroup`'s, and nothing checks the match.

`tone` is `info` (the default) or `warning`, chosen by whether the explained thing asks anything of the reader, ❌ not
by how serious it sounds. The warning glyph takes `--color-warning-text` rather than the brand `--color-warning`, which
misses the non-text contrast floor on tinted surfaces.

Not every info glyph is an `InfoTip`. A non-interactive one marking a row's state is `StatusMarker`; a purely decorative
one leading a banner or dialog header is a bare `<Icon>` in a `<span>` (`AdbHint`, `TransferErrorDialog`).

Adopted content also widens the tooltip: `setTooltipContent` stamps `cmdr-tooltip-rich` whenever it takes a `contentEl`,
and that class raises the box from the 320px label measure to 460px. Several paragraphs at label width wrap into a
column of stubs; 460px at 12px is about 75 characters, the top of a comfortable reading measure. The class is the
action's to set, ❌ never a caller's, and it's in `css-unused`'s allowlist (`desktop-svelte-css-unused-allowlist.go`)
with the tooltip's other runtime classes.

### StatusGlyph

`StatusGlyph.svelte` marks a condition on the thing beside it: a TCC-restricted folder in a `FullList` / `BriefList` row
and in `VolumeBreadcrumb`'s volume rows, a symlinked subtree in `SelectionInfo`'s status bar. Those four are its
callers. One `label` serves as both the accessible name and the tooltip, because a marker's meaning and its explanation
are the same sentence; the restricted one comes from `restrictedFolderTooltip()` in `#lib/system-strings.svelte`, which
stays the single definition of that string.

**It is a `<span>`, never a `<button>`, and that's why it's a separate component from `InfoTip`.** These sit in recycled
virtual-scroll rows, where one tab stop per row would wreck the keyboard model of a 10,000-entry list. Pick by whether
the glyph is an affordance: openable on Tab as well as hover means `InfoTip`; readable-only means this; meaningless on
its own (a banner's or a dialog header's leading mark, as in `AdbHint` and `TransferErrorDialog`) means a bare `<Icon>`.

Decisions, and what each settled:

- **Exposed to AT (`role="img"` + `aria-label`), ❌ not `aria-hidden`.** Three of the four markers were `aria-hidden`,
  which threw the information away twice over: the glyph vanished, and so did the tooltip, since `use:tooltip` wires
  `aria-describedby` and an `aria-hidden` element carries none. "This folder is restricted" is real information.
- **Size is fixed at 12px, ❌ not a prop.** All four sites are the app's small-text surfaces. Making it settable is how
  the eight info glyphs in the tree reached four different sizes.
- **It inherits the row's color at `opacity: 0.7`**, replacing 0.7 / 0.6 / an explicit `--color-text-tertiary` across
  the four. Inheriting is what makes it brighten along with a selected or cursor row instead of sitting as a fixed gray
  on a highlight. Gotcha: `pnpm check a11y-contrast` can't fold `opacity` into a computed color, so it reads the glyph
  at full strength and would not warn if the dimming ever took it under the non-text floor.
- **`label` names the condition, `tooltip` explains it**, and `tooltip` defaults to `label` for the markers where those
  are the same short sentence. The split exists because the name is read out on EVERY row carrying the marker: the
  restricted glyph names `fileExplorer.restrictedFolder.label` ("Restricted folder") and parks the
  grant-Full-Disk-Access instruction in the tooltip, because a file list whose every restricted row read out that
  paragraph was miserable to arrow through. The status bar's symlink hint is the opposite case and keeps its whole
  sentence as the name: it appears once, and a screen-reader user never hovers, so a tooltip alone would never reach
  them.
- **`tooltip={null}` for the breadcrumb alone.** Its whole volume row already carries the same string, and the row is
  the honest target there: the italic dimmed label needs the explanation as much as the glyph does. The accessible name
  stays either way, so that site is no longer the odd one out.

The tooltip's detached-trigger guards are what make this safe in a virtual list at all; see the Tooltip section above.

### Dismiss on keypress

Any non-modifier keydown hides the tooltip app-wide, the way OS-native tooltips behave: a tooltip parked over the file
list obstructs the rows the user is arrowing through. Two document-level listeners in `tooltip.ts`
(`installGlobalDismissListeners`, installed lazily on first action use because prerendering evaluates the module in Node
where there's no `document`) carry the whole behavior:

- **Hiding alone isn't enough for the panes.** The mouse doesn't move while arrowing, but arrowing past the last visible
  row scrolls the list, so a different row slides under the motionless pointer and fires `mouseenter`, and the tooltip
  reappears over a file the user never pointed at. So a keypress also sets `hoverSuppressed`, which blocks hover-shows
  until a real `mousemove` clears it.
- **Suppression gates the hover path only.** Tab fires `keydown` before the `focus` it causes, so gating the focus path
  too would silently kill keyboard-focus tooltips.
- **Bare modifiers don't dismiss** (`BARE_MODIFIER_KEYS`): holding ⌥ to read the favorites tooltip's own "⌥↑ / ⌥↓ to
  reorder" hint must not wipe that hint. Matches macOS.
- The keydown listener is on the **capture** phase, so a feature handler calling `stopPropagation()` can't strand a
  tooltip on screen. Escape needs no special case; it's just another key.

Covered by `tooltip.test.ts` § "hides on keypress". Its `beforeEach` dispatches a `mousemove` because `hoverSuppressed`
is module state that outlives a single test.

### Hoverable (WCAG 1.4.13)

The pointer can move onto a shown tooltip and it stays (`.cmdr-tooltip.visible` takes `pointer-events`; hidden, it stays
click-through). Leaving its trigger, or the tooltip, starts a 250 ms grace (`HIDE_GRACE_MS`); reaching either cancels
it. **Decision**: a trigger entered DURING the grace waits for it (`waitingTrigger`) and then shows on what's left of
its own 400 ms. **Why**: a row's tooltip sits over the next row, so the pointer crosses that row on the way, and an
instant hand-over made the tooltip unreachable. A press on the tooltip dismisses it, so the next click lands on what it
covered. Covered by `tooltip.test.ts` § hoverable; its `afterEach` presses a key so no grace outlives the fake clock.

## Button

Variants: `primary` | `secondary` (default) | `danger`. Sizes: `regular` (default) | `mini`.

**A label never wraps.** Every `.btn` sets `white-space: nowrap` and resets `overflow-wrap` to `normal`, so a squeezed
button grows instead, the way a macOS button does, and its container decides where it goes (a dialog footer, a toast's
`ToastActions` row). The reset matters inside a toast, whose inherited `overflow-wrap: anywhere` gives a label a
one-character minimum width: a squeezed Swedish row broke "Inställninga / r…" mid-word.

**The key that presses it: `keyHint`.** A fixed key (`keyHint="F2"`) or a command's live binding
(`keyHint={{ commandId: 'nav.back' }}`, which draws nothing while the command has no binding). The button then lays out
as a flex row: the content in `.btn-label`, the chip in `.btn-key-hint`, both centered on the cross axis, and the chip
never wraps under the label (see above). The slot is `aria-hidden` (read into the name, the key garbles it: "Skip S"),
so put the key on `aria-keyshortcuts` in ARIA's spelling (`"Alt+C"`, `"S Enter"` for a button Enter also presses); the
prop doesn't derive it, since a display glyph (`⌥C`, `⏎`) isn't ARIA's form. A dialog's default button sets `isDefault`
instead of spelling `Enter`: it adds `Enter` itself and tells `ModalDialog` what Return presses (§ Platform
conventions).

- **Why a prop, ❌ not a chip in `children`**: an inline chip flows with the text, so `vertical-align` puts it on the
  text's baseline (it read low, the F2 on Background), and a narrow button wrapped it under the label (the clash
  prompt's "Overwrite all smaller"). Every button that showed a key had grown its own `inline-flex` wrapper to fight
  this, at three different gaps. `cmdr/key-hint-via-button-prop` (`eslint-plugins/`) rejects a `ShortcutChip` anywhere
  inside a `Button` or a raw `<button>`; `Button.svelte` itself is the one opt-out.
- **Tests read a label without the chip** through `../file-operations/test-button-label.ts`; the E2E `clickButtonByText`
  drops `aria-hidden` text the same way.

⚠️ Props are declared one by one, so a native attribute only reaches the `<button>` if `Props` names it: `aria-label`,
`aria-describedby`, `aria-keyshortcuts`, and the disclosure pair `aria-expanded` + `aria-controls` do, anything else
needs adding. The pair is for a button that shows and hides a region, with a name that stays the same open or shut (the
queue rows' tree toggle, `../file-operations/queue/DETAILS.md` § "The inline tree"). `aria-describedby` is for the
button repeated once per row, where it keeps the NAME short ("Roll back") while still telling a screen reader which row
the button belongs to; the operation log's rows point it at the row's own head button. `aria-keyshortcuts` names the
bare letter a decision prompt answers with (`../file-operations/decision-keys.ts`), whose visible chip is `aria-hidden`
so it stays out of the name. `tabindex={-1}` is for a button inside a composite widget whose arrow keys reach it instead
of Tab (the operation queue's grid rows, `../file-operations/queue/DETAILS.md` § Keyboard): still clickable, out of the
Tab order.

**`disabled` vs `ariaDisabled` ("blocked").** `disabled` is the inert one: no click, no focus, `pointer-events: none`.
`ariaDisabled` renders the same dimmed look and `not-allowed` cursor but keeps the button focusable, in the tab order,
and still firing `onclick`, so the handler can say what's missing (`aria-disabled="true"` tells assistive tech the same
thing). Reach for `ariaDisabled` whenever the block is something the user can clear, and pair it with `tooltipContent`
naming the precondition; the onboarding wizard's footer does exactly this while the terms checkbox is unticked
(`lib/onboarding/DETAILS.md` § "Terms acceptance"). A `disabled` button in that spot is a dead end: it swallows the
click that would have explained itself, and a keyboard user can't even land on it. The hover rules exclude both states.
A button that's only busy for a moment and gets pressed again right after (Pause and Resume) takes `ariaDisabled` too,
with a handler that drops the second press: WebKit takes the focus off a button that turns `disabled`, so the next Space
reached nothing.

`tooltipContent` (a `TooltipParam`) applies `use:tooltip` to the `<button>` itself. It has to live on the button, not on
a wrapper: `focus` doesn't bubble, so a wrapping element never sees keyboard focus and the tooltip would be mouse-only.

Every button is a capsule: `border-radius: var(--radius-full)` on `.btn`, both sizes, matching the shape macOS gives an
alert's action buttons. `--radius-full` (9999px) rather than `50%`, which curves against the box and goes oval on a wide
button.

Every variant shares one box: each has a 1px border, and primary's is `transparent`, so a primary beside a secondary or
danger button matches it to the pixel (borderless, it sat 2px narrower and shorter, and the AI suggestions dialog's
mixed footer misaligned). The accent fill paints under the transparent border, so the look is unchanged. In
forced-colors mode the browser paints that border in the system button color, which is deliberate: it gives the primary
the same visible outline its siblings get there. ❌ Don't add a variant with `border: none`.

`.btn-primary` renders `color: var(--color-accent-fg)` on `background: var(--color-accent)`. Both are derived at runtime
by `lib/accent-color.ts`:

- `--color-accent`: the active macOS system accent (or Cmdr gold if the user picked "App" color).
- `--color-accent-fg`: picked dynamically as `#000000` or `#ffffff` (whichever wins WCAG contrast on the active accent
  via `readableFgOn` in `lib/utils/srgb-mix.ts`). Apple Purple is the only system accent today that takes white text;
  every other system accent reads black. The static `app.css` value (`#1a1a1a`) is a first-paint fallback only.
- `--color-accent-hover`: lightens by 15% (light mode) or 10% (dark) for accents that take black text, and **darkens**
  by the same amount for accents that take white text (Purple). That keeps the readable-fg contrast on hover.

The contrast checker (`scripts/check-a11y-contrast`) mirrors all of this in its accent matrix and runs against the 9
runtime variants. **Don't restyle `.btn-*` colors from a scoped feature component**: `pnpm check btn-restyle`
(`scripts/check/checks/desktop-svelte-btn-restyle.go`) will flag it. If you genuinely need a one-off variant, add the
rationale via a `/* allowed-btn-restyle: <reason> */` comment.

## Select

`Select.svelte`: the house dropdown. Presentational, items-driven single-pick built on Ark UI's `Select`. Every
native-`<select>` replacement in scope (settings via `SettingSelect`, viewer encoding / view-mode, transfer volume,
debug panels) renders through it so the macOS-y look lives in one place.

**Scope rule — exactly two value-picker primitives.** `Select` (pick one of a fixed list) and `Combobox` (pick from a
list OR type your own, async list) are the ONLY value pickers; both are Ark-based so keyboard a11y and ARIA come for
free. Converge any new picker onto one of them — don't hand-roll a native `<select>` or a bespoke listbox. Deliberately
NOT value pickers: popovers/menus (`Popover`/`FilterPopover`, context menus, the swatch picker) are a different
primitive, and `CommandPalette` is a bespoke fuzzy+recents launcher — forcing either onto Ark buys risk, not
maintainability.

Props:

- `items: SelectItem[]` — `{ value, label, description?, group?, iconUrl?, disabled?, lang?, separatorBefore? }`.
  `separatorBefore` draws the context menus' separator line above the item (`--color-menu-separator`, so both menu kinds
  match) and starts a fresh unlabelled `ItemGroup` from it: a listbox may hold only options and groups, so the line
  itself is `aria-hidden` and the group carries the split for a screen reader. The Theme dropdown sets it on "Open
  themes folder", setting the action apart from the themes. A `disabled` item stays listed but dimmed, and pointer and
  keyboard skip it (Ark reads `disabled` off the item); say why in its `description` (the AI service picker lists a
  service the organization refuses this way). `description` renders as quieter inline text after the label (used by
  `SettingSelect`); `group`, when present on any item, buckets items under Ark `ItemGroup` / `ItemGroupLabel` headings
  (used by the viewer's `EncodingPicker` for Unicode / Western); `iconUrl` puts a 16px image before the label. Icons are
  decorative (`alt=""`), so a label must never lean on one to be understandable. As soon as ONE item carries an icon
  every row reserves the slot, keeping labels in a single column, and the trigger shows the selected item's icon so the
  button reads like the row it came from. The one caller today is the settings row that picks a terminal app
  (`../settings/sections/TerminalAppSelect.svelte`), which hands over app icons the backend read out of each `.app`
  bundle as base64 WebP data URLs. `lang` (a BCP 47 tag) marks a label written in another language than the UI's: it
  lands on the row and, while selected, on the trigger's value text, so a screen reader switches voice (WCAG 3.1.2). The
  Language picker sets it on every endonym, through `EnumOption.lang` and `SettingSelect`.
- `value: string` — the selected item's `value` (empty string → nothing selected, shows `placeholder`). Fully
  controlled: the trigger shows only this prop, so a pick the parent doesn't adopt leaves the real selection showing.
  That's what makes action rows work ("Open themes folder", "Choose an app…": `onChange` runs the action, the value
  stays). Ark's root writes each pick into its own `$bindable` value, which would stick as a local override, so `Select`
  binds through a getter plus a no-op setter (`ignoreArkValueWrite`). Pinned by `Select.svelte.test.ts`.
- `onChange: (value: string) => void`.
- `onHighlightChange?: (highlightedValue: string | null) => void` — fires on keyboard / pointer highlight.
  `SettingSelect` uses it to apply on highlight.
- `disabled?`, `placeholder?` (default `Select...`), `ariaLabel` and `ariaDescribedBy?` (both land on the trigger).
  `Checkbox`, `Switch`, `RadioGroup`, and `NumberInput` take the same `ariaDescribedBy?`, which a settings row points at
  its disabled or managed note (`../settings/components/DETAILS.md` § Managed rows).
- `contentClass?: string` — extra class on the `.select-content` element (`SettingSelect` sets `custom-highlighted` to
  suppress the checked state on other items while its "Custom…" row is highlighted).

**macOS pop-up-button look.** The trigger is borderless and hugs its content: value text + a rounded chevron square
(`chevrons-up-down`), not a full-width bezel. The menu is a frosted-glass surface (shared `--color-bg-glass` /
`--color-border-glass` tokens with tooltips and filter-chip popovers; blur dropped under `html.reduce-transparency`).
The checkmark marks the current value on the LEFT (`.select-item-text` is the flex label cell after it); the accent fill
follows the keyboard / pointer highlight (`[data-highlighted]`), so a checked-but-not-highlighted row is plain with just
its checkmark, matching macOS.

**macOS overlap positioning (the menu opens _over_ the trigger).** Zag positions the _positioner_ just below the trigger
(`bottom-start`, `gutter: 0`, `flip: false`, `slide: true`); we then translate the _content_ (a child of the positioner,
so the transform never fights zag's own) to land the checked row's label on the trigger's value text, clamped to the
viewport so it stays on screen. The shift is an inline `transform` on the content (`contentStyle`), which does NOT
trigger a zag reposition, so there's no feedback loop. The geometry is the pure, unit-tested `computeOverlapShift`
(`select-positioning.ts`); `Select.svelte` only measures rects and applies the result.

The reveal is driven by the open state through an `$effect` on `isOpen` (set from `onOpenChange`), NOT zag's
`onPositioned` — that callback never fires in this zag version (1.41.x), which is why an earlier `onPositioned`-only
wiring left the menu stuck at `opacity: 0`. The effect retries the measurement across a few `requestAnimationFrame`s
(content mounts and zag places it asynchronously after open) and a `setTimeout` fallback guarantees the content can
never stay invisible if rAF is throttled (unfocused window) or the rows aren't found. The measurement is self-correcting
(it folds the residual gap into the already-applied shift). Content is `opacity: 0` until the first measurement lands,
so it never flashes at the default below-trigger spot. The measurement reads the trigger value via
`rootEl.querySelector` (always in the subtree) and the content via its own `bind:ref` (`contentEl`), so it works
wherever the menu portals.

**The menu always portals, and the caller never chooses where (`portal-target.ts`).** Because the menu opens _over_ the
trigger, a bottom-of-list selection pushes the top rows well above the trigger, into whatever chrome sits there.
Rendered inline, the menu would be a descendant of its scroll container: an ancestor `overflow` clips it, and an
ancestor `mask-image` fades its top rows regardless of z-index (no z-index escapes an ancestor mask). The settings
page's `.settings-content-wrapper` has both. When each caller had to opt in, the one hand-rolled settings `Select` (the
AI provider row) forgot, and its top rows went unclickable. So Ark's `Portal` always moves the `Positioner` out, to one
of two places:

- `document.body` by default. Zag still anchors to the trigger, and the design tokens live on `:root`, so body-level
  content keeps full theming.
- The overlay of the nearest modal layer that calls `providePortalTarget` (`ModalDialog`, `OnboardingWizard`). Body is
  wrong twice over inside a modal: `--z-dropdown` (100) sits under `--z-modal` (300), so the menu would paint behind the
  scrim, and `use:trapFocus`'s leak guard would yank focus straight back out of the open menu, because zag focuses the
  content element on open. The overlay carries both the rung and the trap, and still escapes the panel's
  `overflow: hidden`. A new modal layer with its own trap owes the same one-line call.

The target is a getter that Ark's `Portal` reads once, when it mounts (a tick after its own effect), by which point the
provider's `bind:this` has landed; `Portal` never re-reads it. Nothing about the viewer window stands against portaling:
capabilities gate IPC, and a portal is plain DOM. `Combobox` portals the same way. Tests find a portaled menu through
its trigger's `aria-controls`, never by nesting under the mount target.

**The `--z-dropdown` rung goes on `.select-content`, and zag lifts it onto the positioner.** Zag styles the positioner
`position: absolute` + `isolation: isolate` with an INLINE `z-index: var(--z-index)`, so the positioner is the box that
stacks and the content is a static child inside its context. When zag places the menu, it reads the content's computed
`z-index` and writes it inline on the positioner as `--z-index` (`@zag-js/popper` `get-placement.mjs`). ❌ Never define
the rung in a positioner class rule: zag's inline `--z-index` outranks it, the positioner lands on `z-index: auto`, and
anything on a real rung paints over the menu (a window's drag strip; the viewer's image stage when the menu renders
inline). The trap hides from E2E: WKWebView starves `requestAnimationFrame` in the unfocused windows E2E opens, and zag
places the menu from a rAF, so there the write never happens and a class rule reads correct (verified in the macOS E2E
app by reading the positioner's inline style before and after running frames on timers, 2026-09-10). `Combobox` follows
the same rule on `.combobox-content`. The settings bug's other half was the drag strip's own rung: `../../DETAILS.md` §
"Window drag strips".

A real hit test guards it: `viewer-media.spec.ts` runs frames on timers (`runAnimationFramesOnTimers`), puts a
full-window sentinel on `--z-sticky`, opens the view-mode menu across the image, and checks every row with
`elementFromPoint` (`selectRowHits`).

**Stable class contract (load-bearing, don't rename):** `.select-trigger`, `.select-item`, `.select-content`,
`.option-description`. `SettingSelect`'s `handleCustomSubmit` focuses `.select-trigger` via `querySelector`, and the
a11y-contrast checker (`scripts/check-a11y-contrast/dropdown_states.go`) keys on the literal
`.select-item[data-highlighted] .option-description` selector + the `--color-accent` / `--color-accent-fg` tokens. The
highlighted item colors must stay on those accent tokens or the contrast matrix breaks. No entrance animation; any
future polish anim must gate behind `prefers-reduced-motion`.

## TextInput and TextArea

The house text fields. Every raw `<input type="text|password|email|search|url|number">` and `<textarea>` in the app
renders through one of them (`cmdr/prefer-ui-primitive` enforces it), which is the whole point: a field's border,
radius, padding, caret, selection, and focus ring are defined once and restyled once.

Props, variants, and the "when to reach for what" table: `docs/design-system.md` § "Text input and text area". This
section is the decisions behind them.

**Decision: the chrome is global CSS, not scoped to a component.** The `.text-field*` classes live in `app.css` § "Text
fields" rather than inside `TextInput.svelte`. Svelte scopes a component's `<style>` to that component, so two
primitives can't share one, and a `TextArea` that re-declares the frame would drift from `TextInput` the first time
either is touched. Four tokens (`--radius-input`, `--spacing-input`, `--font-size-input`, `--shadow-focus-solid`) sit
above the classes so the Ark-backed fields can read the same contract. Precedent: `.spinner*`, `.cmdr-tooltip*`, and
`query-ui/filter-chips/filter-popover.css` are all global for the same reason.

**Decision: `TextArea` is a sibling, not a `multiline` prop.** A textarea has `rows` and `resize` and no `type` or
leading icon, and `bind:this` has to resolve to `HTMLTextAreaElement` for the call sites that focus and select
imperatively (`FeedbackDialog`, `ErrorReportDialog`, `AskCmdrComposer`). Folding both into one component would leave
half the props meaningless at every call site and force a union element type on all of them. They share the stylesheet,
which is what actually keeps them identical.

**Decision: the value is one-way + `oninput`, not `bind:value`** (load-bearing, don't "fix" it). Svelte refuses
`bind:value` next to a dynamic `type`, and `type` genuinely varies at runtime: `SettingPasswordInput` flips `password` ↔
`text` as the field gains and loses focus so an unfocused field can show a masked preview with the last four characters.
A ladder of static-`type` branches would remount the input on that flip and drop the focus that triggered it. `value`
stays `$bindable`, so `bind:value` keeps working; the semantics match Svelte's own (the field follows whatever the
caller renders, and a caller that silently rejects a keystroke without changing `value` keeps the typed text, same as a
raw `value={x}` + `oninput` today).

**Decision: the shared prop types live in `text-field-types.ts`, not a `<script module>`.** Same reason as
`menu-types.ts` (see § Menu): a type imported from a `.svelte` file resolves to `any` under the plain-TypeScript lint
service, so every non-Svelte consumer of these props would silently lose its checking.

**Decision: the frame is a flex row, so affixes are real siblings.** The wrapper carries the border, background, radius,
padding, and the `:focus-within` ring; the leading icon and the trailing snippet are flex children of it. That's what
replaced the settings sidebar's hand-tuned `left: calc(var(--spacing-2xl) + var(--spacing-xs))` icon offset, which was
positioned against the CONTAINER rather than the input and had a comment explaining the arithmetic. Trailing buttons
size to the text line (20 px square), not to the frame, so a clear button can't stretch the field taller than every
other one.

**`:focus-within`, not `:focus-visible`**: the ring must show for mouse focus too (`docs/design-system.md` § Focus
indicators), and it has to fire when focus lands on the inner control while the ring is drawn on the frame.

**`chromeless` inherits the host's type scale** (`font: inherit` on the control). That's what lets the command palette's
Spotlight-style `--font-size-lg` query line and a dense inline field share one primitive: the host owns the surface AND
the size, the primitive owns the caret, selection, placeholder, and passthrough.

**Two inline editors deliberately stay raw**, each carrying an `eslint-disable-next-line cmdr/prefer-ui-primitive` with
its reason:

- `file-explorer/rename/InlineRenameEditor.svelte`: sizes to its row's name slot (`height: 100%`, `font: inherit`, 2 px
  side padding), paints a severity-colored 2 px border with a live glow plus a shake animation on the element itself,
  and its `.rename-input` class is a load-bearing hit-test hook (`FilePane`'s click and background-double-click guards
  and the E2E suite query `.closest('.rename-input')`). The framed primitive's padding alone would break row height.
- `file-explorer/navigation/VolumeBreadcrumb.svelte`'s favorite-rename field: a dense dropdown row that inherits the
  row's font and carries a RESTING accent border to read as "editing", where the primitive's border turns accent only on
  focus.

The litmus for a future raw field: migrate when the primitive reads same-or-better; keep it raw (and note it here) when
the field's geometry is dictated by a row it must fit inside.

**Stable class contract (load-bearing, don't rename):** `.text-field` (the frame) and `.text-field-control` (the
`<input>` / `<textarea>` inside it). The Playwright suite selects fields by `input.text-field-control` scoped to a
dialog or region, and the settings window's focus-restore (`routes/settings/+page.svelte`) reaches its sidebar search
through `.search-container input.text-field-control`. The state classes (`-invalid`, `-warning`, `-readonly`,
`-disabled`, `-chromeless`, `-radius-*`) land on the FRAME, not the control, so a test asserting one walks
`input.closest('.text-field')`.

**`Combobox` and `NumberInput` don't delegate.** Both render Ark UI's own input component, not a literal `<input>`, so
wrapping `TextInput` around them would mean giving up Ark's collection, keyboard, and ARIA wiring. They read the four
text-field tokens instead. When the field look changes, change the tokens; if you change a `.text-field*` class in a way
the tokens don't carry, mirror it in both.

## FindBar

- **Presentational, keys stay with the owner.** The viewer hears Enter / ⇧Enter / Escape at its window
  (`routes/viewer/viewer-keyboard.ts`); the Ask Cmdr rail hears them on its own element
  (`../ask-cmdr/ask-cmdr-find.svelte.ts`).
- **The root's `.search-bar` class is a contract**: the viewer's copy handler lets a copy inside it through, and the
  viewer's E2E specs find the field by it. Its button chrome is `:global`, so an owner's snippet buttons (the viewer's
  toggles and Stop) wear it too.
- **Strings default to `ui.findBar.*`**; the viewer passes its own `viewer.search.*` labels and counter (`status`
  snippet: spinner, percent, "(partial)", an invalid regex), which already carry their translations.
- **`find-in-dom.ts` never mutates the searched tree.** Wrapping hits in `<mark>` would split text nodes a component
  still holds and updates (a streaming answer), garbling the next update; a highlight range touches nothing. Ranges die
  when their nodes re-render, so the owner re-runs the find on content change. Where the API is missing (WebKit before
  Safari 17.2: macOS 10.15 and 11), the current match's region gets `data-find-current`, which the owner outlines, and
  the other hits go unpainted (the count and the scroll still work). Case folding is per code point and keeps the
  string's length, so an offset in the folded text is an offset in the DOM text.

## Combobox

`Combobox.svelte`: presentational text-field-with-suggestions built on Ark UI's `Combobox`. Pick from the list OR type
your own; the list can be empty (cold start) or load async, and the field stays usable throughout. The AI model picker
(settings + onboarding), the NFS export, and the SFTP address are the consumers.

**The value model is the whole point (and a trap to get wrong).** This is NOT a value-bound select. Ark's default
`selectionBehavior: "replace"` runs `stringifyMany` on every `value` change, which DROPS any value not in the collection
and writes `inputValue = ""` — blanking the field on an empty / mid-fetch list and on a custom name not in `/models`. So
the component drives the displayed text off `inputValue` (controlled separately from `value`, never derived from
collection membership), sets `selectionBehavior="preserve"`, and passes `allowCustomValue` so a typed value is accepted
on close. `value` is left uncontrolled.

**`preserve` has a flip side that bit us (issue #29): it also stops a list selection from updating the input text**, so
wiring only `onInputValueChange` (the typing event) made clicking a suggestion a silent no-op. The component bridges
Ark's selection event (`onValueChange` → `onInputValueChange(value[0])`) to restore click-to-select while keeping the
custom-value / empty-list protection. Don't drop that handler. `Combobox.svelte.test.ts` pins the click path.

Props:

- `items: ComboboxItem[]` — `{ value, label }` suggestions.
- `inputValue: string` + `onInputValueChange: (inputValue: string) => void` — the controlled displayed text. The
  consumer holds the saved / typed model string here.
- An item may carry `description` (a quieter second line) and `disabled` (listed, not pickable; say why in
  `description`).
- `filterAsTyped?` narrows the list to labels holding the typed text and shows no popup when none does, for a field
  where most typing isn't about the list. Opening by click or arrow shows the whole list again.
- `onPick?: (value: string) => void` takes a pick instead of `onInputValueChange`, for a consumer that writes its own
  text. It fires on every pick, the same row twice included.
- `id?`, `invalid?`, `describedBy?`, and `bind:inputElement`, for a labelled form field.
- `loading?: boolean` — OUR in-field spinner overlay (a `<Spinner size="sm">` positioned over the input); Ark has no
  loading prop.
- `disabled?`, `placeholder?`, `ariaLabel`, `emptyText?` (shown as a non-actionable `role="option"` row when `items` is
  empty so the `role="listbox"` content satisfies axe's `aria-required-children`).

Return on a highlighted row picks it and marks the event handled, so a dialog acting on Return checks
`defaultPrevented`.

Open state is Ark's, with `openOnClick` (`filterAsTyped` mirrors its open events only to hold the popup back while
nothing matches): clicking the text opens it, the chevron `Combobox.Trigger` toggles it, typing opens it
(`openOnChange`). Don't reintroduce a controlled `open` driven from the input's focus — the trigger focuses the input on
click, so a focus-open handler races the trigger's toggle and flashes the popup shut. Same standardized Lucide chevron
as `Select`. No `Portal`, no entrance animation. Covered by `Combobox.svelte.test.ts` (the empty-list / custom-value /
list-arrives-after-fetch invariants, plus the click-select path) and the `Combobox` block of `overlays.a11y.test.ts`.

## Popover

Generic positioned floater anchored to a trigger element. Frosted-glass material (the tooltip's), small radius, hairline
border, soft shadow. Places itself with the menu's rule (`placeOffAnchor`, § Menu: below, above, or the roomier side
capped with its own scroll); re-runs on a window resize and whenever its own or its anchor's size changes, so a list
that shrinks while searched stays by an anchor below it. Owns a focus trap (Tab cycles inside, focus returns to the
anchor on close) and an Esc-scoped close that `stopPropagation`s so a host dialog's capture-phase Escape doesn't also
fire. Click-outside closes (on `mousedown`, so a drag that starts inside and ends outside doesn't). Controlled: the
parent owns `open`.

Props:

- `anchor: HTMLElement` (required): trigger element for positioning + focus return. A host may clear the state it reads
  the anchor from inside `onClose` (the tag editor and tag filter do): `Popover` keeps its own copy (`anchorEl`), ❌
  never reads the prop outside an effect.
- `open: boolean` (required): controlled visibility.
- `onClose: () => void` (required): fired on Esc / click-outside.
- `ariaLabel?: string`: region label (default "Options").
- `passive?: boolean`: opens without taking focus, and its trap stays off while passive, for a popover that follows a
  field the user types in (the Multi-rename mask's token editor). Flipping to `false` focuses the first field unless
  focus is already inside. Default `false`.
- `alsoInside?: HTMLElement`: a mousedown in it isn't "outside" (the field a passive popover follows).
- `align?: 'start' | 'end'` and `prefer?: 'below' | 'above'`: which edges line up, and the side to take when both fit.
  "Filter by tag…" hangs off a pane's bottom right corner, so it takes `end` and `above`. `gap?: number` overrides the 2
  px. When its content changes size, a popover is placed again on the side it's on while that fits, so a list getting
  shorter as someone types never jumps across the anchor.
- `surface?: 'glass' | 'solid'`: `solid` swaps the frosted glass for opaque `--color-bg-secondary`, for fields and
  numbers that must read cleanly over anything. Default `glass`.
- `children: Snippet`: the floating content.

Opening (or a passive popover turning active) focuses the content's first focusable element, unless focus is already
inside.

The rendered element carries the `.ui-popover` class. Host dialogs that must defer Escape to an open popover detect it
by that class (the query dialog's capture-phase guard checks `dialogElement.querySelector('.ui-popover')`); the E2E
overlay-dismissal helper and `search-filters.spec.ts` use it as a stable selector too. Don't rename it without updating
those.

## Menu

The house menu, the in-app PICKER primitive (the command menus, `cmdr-menu`'s rows drawn in the page, are § Command
menus; right-click menus are otherwise native/muda): a portaled, glass, keyboard-first popup built from SECTIONS of
rows. Data in, callbacks out — the caller hands over sections and gets `onSelect` / `onReorder` back, holds no highlight
index, and writes no key handler. Four consumers: the volume switcher
(`file-explorer/navigation/VolumeChooserMenu.svelte`, the rich one — grouped sections, a submenu, a disclosure section,
and all five snippets), the favorites menu (`file-explorer/navigation/FavoritesMenu.svelte` — a reorderable section, the
digit accelerators, assigned letter shortcuts at the right, and inline editors), the archive Enter popup
(`file-explorer/pane/opening/enter-menu.svelte.ts`, three flat rows), and the drive status menu
(`file-explorer/navigation/DriveStatusButton.svelte` — plain actions under rows that only inform).

Whether a NEW menu belongs to muda or to this one is decided in `docs/guides/building-ui.md` § Building a menu.

❗ **Deliberately NOT Ark-backed.** Ark's `Menu` machine is trigger-driven and doesn't reliably open
(mounted-already-open) or close (controlled `open=false`) when driven programmatically, which every caller here needs.

❗ **The controller is `menu-controller.svelte.ts`, never `menu.svelte.ts`.** macOS filesystems are case-insensitive, so
the specifier "./menu.svelte" (quoted, not backticked: it names a file that must never exist, and `docs-dead-links`
reads a backticked path as a reference) resolves to the sibling `Menu.svelte` COMPONENT locally and to the controller on
a case-sensitive CI runner: one import, two different modules on the two platforms. (Verified 2026-09-16 on vite 8: the
import returned the component and `createMenu is not a function`.) No `.svelte.ts` module may case-collide with a
sibling component.

**Building one**: `createMenu(deps)` takes `getSections` (read live on every access, so the menu tracks the caller's
state), `onSelect`, and the optional `onReorder`, `onDisclosureChange`, `onKey`, `isEditing`, `onOpenChange`,
`restoreFocus`, `keepOpenWithin`. Hand the result to `<Menu {menu} ariaLabel minWidth>`; it renders nothing while
closed, so there's no `{#if}`.

**A pick says how it was made.** `onSelect(item, source)`'s second argument is a `MenuActivationSource`: `'pointer'` (a
click, or a drag that never crossed the threshold), `'keyboard'` (Enter or Space on the highlighted row), or
`'accelerator'` (the row's digit was typed), or `'shortcut'` (the row's letter was typed). The primitive is the only
thing that knows — by the time a consumer sees the pick, all four have collapsed into one call — and the favorites
menu's `favorite_opened.via` is what asks. A consumer that doesn't care declares one parameter and ignores it. ❌ Don't
rebuild the answer by sniffing `onKey`: it drifts the moment the keyboard contract grows a case.

**Consumer surface**: `openUnder(el)`, `openAt(point)`, `openOffRect(rect)`, `toggleUnder(el)`, `close()`,
`highlight(value)`, `handleKey(event)`, `destroy()`, plus the reactive `isOpen` / `highlightedValue`. Everything under
`menu.surface.*` is `Menu.svelte`'s own wiring (hover, drag, submenu, row measurement); consumers never touch it.

**Snippets decorate, they don't re-implement.** The default row (accelerator column, checkmark column, icon, label) is
there; `label` replaces the row's text (an inline rename field), `trailing` fills its right end (badges, an eject
button), `below` adds a sub-line (the disk-space bar), and `footer` sits under the last section. Each takes one
`MenuRowContext = { item, section, index, highlighted, dragging }`. The fifth, `disclosureTrailing`, fills a disclosure
row's right end (a shortcut chip) and takes the `MenuSection`.

**A section can fold behind a disclosure row** (`MenuSection.disclosure = { expanded, label, icon?, tooltip? }`), which
takes the place of its `heading`. The row is a full row the cursor lands on (value `disclosureRowValue(sectionId)`,
`role="menuitem"` with `aria-expanded`), drawing a chevron in the checkmark column so its label lines up with the rows
it folds, then the label and a count of the section's rows. Enter, Space, or a click flips it, → opens it, ← folds it
(each a no-op when already so), and ← on a row inside an open section jumps back to its disclosure row, so ←, ← folds
from anywhere in it. A flip keeps the menu open, puts the cursor on the disclosure row, and calls
`onDisclosureChange({ sectionId, expanded })`. ❗ The CALLER owns `expanded` (and persists it, if it should outlive the
menu), the way it owns reorder: the controller keeps no copy, and the menu shows whatever the next `getSections()` says.
A folded section's rows aren't rendered, aren't walked, and claim no digit `accelerator`, but they keep their `shortcut`
letter (`itemByAccelerator`): a letter is bound to the row itself, so it works out of sight, while a digit names a
position the reader can't see. Opening or folding re-fits the surface, since revealed rows can be wider. The chevron
rotates on `--transition-base`, and not at all under reduced motion; the rows appear without animation, the way a native
menu's do. First consumer: the volume switcher's favorites (`file-explorer/navigation/DETAILS.md` § The switcher's
favorites section).

**A row can only inform** (`MenuItem.informs`): a line of facts between the actions, for a menu that explains before it
offers. The cursor stops on it, so a screen reader reads it, but a pick does nothing, the pointer never lights it, and
it isn't greyed the way a `disabled` row is. It draws no leading columns, and `label` draws whatever it needs, several
lines included. A menu holding one drops the checkmark column from every row, so its text lines up at one edge.
Top-level rows only. First consumer: the drive status menu.

**A submenu row is a full row, minus the snippets.** Its leading columns come from the SAME `rowLead` snippet the
top-level row uses (checkmark, glyph), so the two can't drift, and it honors `disabled` (greyed, `aria-disabled`,
skipped by the keys and by the pointer's cursor), `icon`, `tooltip`, and `check`. So a submenu holds actions and toggles
alike; picking a toggle still only activates, and the consumer flips its own state.

**A checkmark says why it's there** (`MenuItem.check: MenuItemCheck`), because that decides what VoiceOver hears. The
role and state come from one `rowA11y` helper (`menu-row.ts`) that top-level rows, submenu rows, and color cells call:

- `{ kind: 'toggle', checked }`: an on/off setting (the row-menu toggles in `file-explorer/navigation/row-menu.ts`). The
  row is a `menuitemcheckbox` with `aria-checked`, ON OR OFF, so an off toggle says "unchecked" rather than reading as
  an action. `checked` lives inside the kind, so an off toggle and a plain row can't share a shape.
- `{ kind: 'choice', checked }`: one of a set with exactly one on (a volume's color): a `menuitemradio` with
  `aria-checked`, on or off.
- `{ kind: 'current' }`: the row you're on (the switcher's volume). The row stays a `menuitem`, drawn checked, with
  `aria-current="location"`.
- No `check`: a plain `menuitem`, no `aria-checked`.

❗ **`current` is deliberately not a `menuitemradio`.** Checkbox and radio menu items have presentational children, so
the eject button a switcher row hosts in its `trailing` snippet would vanish for assistive tech; axe's
`nested-interactive` flags it (`navigation.a11y.test.ts` caught it). Same reason ❌ a `toggle` or `choice` row must not
host its own controls. Both owners qualify for `menuitemcheckbox`: a top-level row sits in a section's `role="group"`
inside the `role="menu"`, and a submenu row directly in the submenu's `role="menu"`. Two fields exist for submenus:
`separatorBefore` draws a rule above the row (a top-level list splits into sections instead), and `keepsMenuOpen` closes
only the submenu on a pick, leaving the parent row under the cursor (an eject, so several drives go in a row; a rename,
which happens in the row). `accelerator` is top-level only. A submenu whose every row is disabled still opens,
cursorless, because its greyed rows are the answer to "why can't I?".

**A submenu can hold a color grid.** `groupHeading` on a row names it and the rows up to the next rule as one
`role="group"`, and `swatch` (a CSS color) turns a row into a cell: consecutive ones lay out `SWATCH_COLUMNS` to a line,
each drawn by `MenuSwatches.svelte` as a `ColorSwatch` whose `label` is its tooltip and spoken name. `submenuGroups`
(`menu-navigation.ts`) is the one split both the surface and the keys read. The arrows follow what's on screen: ↑ and ↓
go by line, keeping the column inside the grid and landing on a line's first color from outside it; → and ← walk the
line. ← in the first column still closes the submenu, and → at the end does nothing. The submenu scrolls to its cursor
when it's taller than the window. First consumer: a volume's color in the volume switcher.

**Right-click is the second door to a row's submenu.** It opens it the way a hover does, so right-click and `→` show the
same rows from one list. A right-click on a row without a submenu does nothing.

**The glyph column is all-or-nothing per surface**, like the accelerator and checkmark columns: once any row on a
surface (the menu, or the open submenu) has an `icon`, the rows without one get a blank `menu-icon-placeholder`.

**What the primitive owns**:

- **Keyboard**: arrows wrap and skip headings, separators, disabled rows, and empty placeholders; Home/End; Enter and
  Space activate; ArrowRight opens a submenu and ArrowLeft closes it, and once the submenu has its own cursor (`→`, or
  the pointer hovered one of its rows) the arrows walk ITS rows and Enter takes the row they landed on; ⌥↑/⌥↓ reorder
  inside a `reorderable` section. ❗ A submenu a HOVER opened is cursorless and leaves ↑/↓ to the parent list (which
  closes it as the cursor leaves its row); `→` enters it. Otherwise ↓ after a hover jumps into the submenu. A bare
  cursor key only: ⌘↓ / ⌃↓ / ⌥↓ belong to somebody else and pass through.
- **Accelerators**: a row carrying `accelerator: '1'` opens when that digit is typed, from anywhere in the open menu
  (with a submenu up too), matched across every section. `acceleratorChar` reads `event.code` (`Digit0`–`Digit9` /
  `Numpad0`–`Numpad9`), so the PHYSICAL key decides and an AZERTY layout, where a digit needs Shift, still works: Shift
  is allowed, ⌘/⌃/⌥ are not. It's a class-of-key matcher, which `cmdr/no-raw-key-match` accepts. ❗ A DISABLED row
  claims nothing (`itemByAccelerator` skips it), so its digit activates nothing — and is still swallowed, because an
  open menu owns the keyboard. An optional `shortcut` letter uses `event.key` instead, so it follows the user's keyboard
  layout; its visible label is a small `ShortcutChip` keycap at the right end of the row. Order of business: `onKey`
  first, then the digit or letter, then the arrows and Home/End; `isEditing()` suspends all of it.
- **Escape closes the open submenu if there is one, otherwise the menu**, down ONE path. The switcher used to disagree
  with itself here: its routed handler closed only the submenu while a second document listener closed the whole
  dropdown, so which happened depended on how the key arrived. The primitive has no second listener, and this matches
  macOS.
- **Every key while open.** `onKey` gets the first look, then the menu's own handling, and anything left over is
  swallowed (`stopPropagation`), which is what keeps the panes behind it inert. A key `onKey` CLAIMS is swallowed the
  same way: otherwise it's the one class that reaches the app's central dispatch and fires twice, invisible only while
  `isHeaderMenuOpen()` happens to know about every menu built on this primitive. ❗ A swallowed key is never
  `preventDefault`ed, so ⌘Q and the menu-bar accelerators still mean what they mean. The two are different mechanisms:
  `stopPropagation` ends DOM bubbling, which is the double-fire path, and leaves the key's meaning to the OS.
- **`isEditing()` suspends all of it**, untouched and unswallowed, so an inline editor keeps every keystroke.
- **Focus**: focus sits on the surface that owns the cursor, and that surface's `aria-activedescendant` names the cursor
  row. The top-level surface (`tabindex="-1"`) takes focus on open and calls `restoreFocus` on close. Once the submenu
  is ENTERED (`menu.submenuEntered`: `→`, or the pointer reached one of its rows), its own surface takes focus; a
  hover-opened, cursorless submenu is only shown and never does. Every way the cursor leaves an entered submenu (`←`,
  Escape, a `keepsMenuOpen` pick, a hover back on the parent, the pointer leaving it, the menu closing) runs through the
  controller's one `setSubmenu`, which calls `beforeSubmenuLeave` FIRST, so `Menu.svelte` refocuses the parent surface
  while the submenu node still exists. Decision/Why: focus moves between two `role="menu"` surfaces, as native submenus
  do, ❌ not `aria-owns` from the parent menu to the submenu (WebKit's reparenting for `aria-owns` under VoiceOver is
  the less-trodden path). Every one of these focus moves goes through `focusLaidOut` (read layout, then
  `focus({ preventScroll: true })`). Gotcha/Why: a node focused before layout has no WebKit accessibility object yet, so
  WebKit posts focus on the web area and then ignores every `aria-activedescendant` move on it; VoiceOver went silent on
  the drive-index badge menu, the first archive popup, and the file list after a Brief/Full toggle until focus left and
  came back (`axprobe watch` and VoiceOver 10, macOS 27.0, 2026-10-15, fixed in `f58df3754`). A second `focus()` on the
  already-focused node posts nothing, so the fix has to be at the first one. Keys never depend on any of this: they
  route through a document-level CAPTURE listener that lives only while open, the model `enter-menu.svelte.ts` proved
  deterministic against focus timing. A submenu row's `mousedown` is `preventDefault`ed so a click doesn't focus the
  row, which unmounts after a pick.
- **What the screen reader is told**: every row has a document-unique id from `$props.id()` (top-level
  `menu-<uid>-row-<value>`, submenu `menu-<uid>-subrow-<value>`, a value URI-encoded since an id ref can't hold a
  space). The submenu surface is named after its parent row (`aria-label`), and the parent row carries `aria-controls`
  naming it while open. Each surface's `aria-activedescendant` lands one frame after it takes focus
  (`deferred-active-descendant.svelte.ts`): VoiceOver reads only "menu Volume switcher" when the two arrive together,
  and the row when the attribute follows (heard in a spike of this model, macOS 27.0, VoiceOver 10, 2026-10-15). A
  keyboard-opened submenu whose every row is disabled is entered cursorless, and its surface names its first row, so
  VoiceOver reads the greyed reason. `Menu.vsr.test.ts` pins the speech against the ARIA model.
- **Pointer**: hover moves the cursor unless keyboard mode is on; a pointer move over 5 px leaves keyboard mode AND
  hands the cursor to the row it happened over (❗ otherwise there would be two: `:hover` paints again the moment
  keyboard mode drops, and no `mouseover` is coming for a row the pointer never left); a click activates; a right-click
  opens the row's submenu; a pointer-down outside closes.
- **Reorder**: drag past a 4 px threshold, the drop-line cue at the insertion gap, and `onReorder` once, on drop.
  Because the cursor is a VALUE rather than an index, it rides along with the moved row for free. ❗ A drag's drop
  target is decided against the rows' MIDPOINTS, which only the DOM knows, so `Menu.svelte` registers `getRowMidpoints`
  through `menu.surface.bindSurface`. Without that registration the controller reads an empty list,
  `pointerReorderTarget` answers "no target" for every row, and a drop silently puts the row back where it started —
  which is what shipped for two milestones, because every drag TEST called `bindSurface` itself. The regression anchor
  in `Menu.svelte.test.ts` deliberately doesn't.
- **Placement**: fixed, and always inside the viewport, decided by the pure `anchored-placement.ts` (unit-tested;
  `Popover` uses the same `placeOffAnchor`). Below the anchor when the surface fits there, above it when only that fits,
  else the roomier side with `max-height` to that room and its own scroll; clamped horizontally. An element anchor
  passes its whole RECT, so a flip lands on the anchor's TOP edge; a point anchor (`openAt`) is a zero-size rect with no
  gap. A rect anchor (`openOffRect`) has no gap either, and is for a list row that the menu must not cover: the Enter
  menu passes its cursor row, since a point at the row's bottom edge puts a flipped menu over the row. Off a rect the
  surface's own border counts into its height (`scrollHeight` leaves it out), so a flipped menu ends at the row's top,
  ❌ not a pixel or two over it. `getBottomLimit` lowers the floor below (the switcher stops above its pane's footer).
  ❗ The surface is measured by `scrollHeight`, ❌ never `offsetHeight`: on a resize the last pass's cap is still on,
  and `offsetHeight` would read the capped height and never flip back. The cursor scrolls into view. A submenu
  (`placeBesideRow`) hangs off its parent row's rect with a 5 px overlap, flips left when the right has no room, slides
  up to keep its bottom on screen, and caps at the viewport; it mounts hidden for one measuring pass first.
- **`maxWidth`** caps the surface (the "Open with" menu, 360 px); the caller's `label` cuts the text and carries the
  tooltip. **`refitKey`**: a menu whose rows arrive after it opened passes something that changes with them, and the
  surface is measured and placed again.

**A menu inside a menu** (a control sitting in a row opens its own; it's not a submenu — a separate consumer owns it).
The primitive handles the pair, so neither consumer wires anything:

- **The one that opened last owns the keyboard**, through a module-level stack of open menus in
  `menu-controller.svelte.ts`. Both hold a document-level capture listener, and `stopPropagation` never stops a listener
  on the same node, so without the stack one Enter would activate a row in EACH menu and one Escape would close the
  pair. The menu underneath reports every key unhandled until it's on top again, and gets the keyboard back when the
  inner one closes or is destroyed.
- **The inner menu's surface is not "outside" the outer one.** It portals to the body, so containment can't see it, and
  it never left the outer menu: it names its host in `data-menu-nested-in` and the outer's pointer-down handler reads
  that back. The outer menu stays up while the inner one is used and after a pick, the rule the switcher's eject button
  follows (`keepOpenWithin`).
- Everything else already worked: the inner menu's anchor is a `<button>` in a row, so `isOwnControl` keeps the click
  off the row, and a pointer-down anywhere else in the outer list closes the inner one the ordinary way.

**Test hooks are a contract**, like `.ui-popover` and the `.select-*` classes: other suites select on these, so ❌ don't
rename one without updating them. They're `data-*` attributes rather than CSS classes, because a class is styling and
gets renamed on a whim. `Menu.svelte.test.ts` asserts each one, so none of them rots into decoration.

- `data-menu` on the surface, `data-keyboard-mode` on it while the keyboard is driving, `data-menu-submenu` on the
  submenu surface (which the focus watchdog counts as a keyboard home, since it's the surface's sibling).
- `data-menu-instance="<id>"` on every surface, and `data-menu-nested-in="<id>"` on one whose ANCHOR sits inside another
  menu's surface, naming that menu. It's the link a nested menu is recognized by (below); a top-level menu carries no
  `data-menu-nested-in` at all.
- `data-menu-disclosure="expanded" | "collapsed"` on a disclosure row, and `data-menu-disclosure-count` on its count.
- `data-menu-section="<id>"` on a section, `data-menu-heading` on its heading (an E2E spec reads the group names from
  it), `data-menu-empty` on an empty section's placeholder.
- `data-menu-row="<value>"` on every row (submenu rows too), plus `data-highlighted`, `data-checked` (the checkmark is
  drawn: an on toggle or the current row), `data-disabled`, and `data-dragging` as bare present-or-absent marks. Submenu
  rows carry `data-highlighted`, `data-checked`, and `data-disabled`, and a submenu rule is a `role="separator"`.
- `data-accelerator="<char>"` on a row that declares one, so a spec presses a digit and asserts against the row that
  claimed it rather than counting positions. The row also carries `aria-keyshortcuts`.
- `data-drop-cue="above" | "below"` on the row bordering the drop gap, carrying `data-drop-slot="<n>"`, the insertion
  slot the drop would use.

**Surface rules this primitive enforces**, so no consumer re-decides them (they came out of the volume picker, and the
switcher's port is what moved them here):

- **CSS triangles for arrows and chevrons, ❌ never font characters.** `▾` and `›` render at inconsistent sizes across
  fonts and OS versions; the border trick is pixel-exact.
- **An element with its own action sits OUTSIDE its parent's click area** — a sibling, not a child, so `stopPropagation`
  never has to fight a parent handler. The row's `isOwnControl` check is how that holds here.
- **Fixed positioning for anything that must escape the scroller.** A submenu inside the `overflow-y: auto` surface
  would be clipped, so it's placed from the parent row's `getBoundingClientRect()`.
- **macOS-native feel**: the submenu overlaps its parent by ~5px, hovering the ROW (not just the arrow) opens it, and
  its cursor appears only on direct interaction.
- **A popup's trigger drops its tooltip while the popup is up**: pass `''` to `use:tooltip` then, and the directive's
  `update` hides it.

**Gotchas**:

- **A row's own controls act for themselves.** A click on a `<button>` / `<a>` / `<input>` inside a row never activates
  the row, so no call site needs `stopPropagation`.
- **A pointer-down outside closes the menu and still reaches what it landed on** (there's no click-catching backdrop).
  It's a deliberate break from the macOS menu, which swallows that click.
- ❗ **"Outside" excludes this menu's own SUBMENU**, which is a sibling of the surface in the portal rather than a
  child, so `surfaceEl.contains` says no. It gets its own `submenuEl.contains` exemption. Without it a pointer-down on a
  submenu row closed the menu and the click behind it then reached a closed controller and picked nothing — the row
  looked live and did nothing at all.
- ❗ **"Outside" excludes the anchor's whole control cluster, when the caller names one** (`keepOpenWithin`). The anchor
  element alone is exempt by default, which is wrong for a chip whose other controls sit BESIDE it: the switcher's
  header eject button closed the list out from under itself, and ejecting is meant to LEAVE the list open so several
  drives can go in a row.
- **The accelerator column is all-or-nothing per menu.** It renders only where at least one row declares one, and then
  EVERY row reserves it (a blank `menu-accelerator-placeholder` for the ones without), the way the checkmark column
  already works: without the placeholder, an unnumbered row's label would sit one column left of its neighbors.
- **The single-cursor rule**: an open submenu takes the parent row's highlight (`parentHighlightSuppressed`), and a
  submenu opened by hovering its parent row shows no cursor until the pointer or the keyboard reaches into it.
- **A submenu's cursor is a VALUE too** (`submenuHighlightedValue`), so render against it per row. ❌ Never a boolean:
  that lights every row of a multi-item submenu, which a one-row submenu hides until a second row arrives.
- ❗ **The submenu's focus `$effect` keys on the node AND `submenuPosition`**, for the same Portal reason plus one more:
  the submenu stays `visibility: hidden` until placed, and `focus()` on a hidden element silently does nothing. And the
  surface's open effect never refocuses while focus is already in this menu: in the spike a re-run stole focus straight
  back out of the submenu.
- ❗ **The measure-and-focus `$effect` depends on `surfaceEl`, ❌ never on `menu.isOpen` alone.** Ark's `Portal` mounts
  its children inside a `tick().then(…)` of its own, so an effect keyed on open state alone runs its only pass before
  the node exists, bails, and never re-runs: the surface keeps the `visibility: hidden` it starts with while the menu
  holds focus and eats every key. jsdom wins that race and WKWebView loses it, so unit tests stay green and the app
  shows nothing (three E2E shards red on `[data-menu]` never becoming visible, 2026-09-16). Anything else that measures
  a portaled node keys off the node, not the flag.
- **`MenuItem` lives in `menu-types.ts`, NOT the component's module script** (unlike `SelectItem`): non-Svelte
  controllers import it, and a type imported from a `.svelte` file resolves to `any` under the plain-TypeScript lint
  service.
- **One level of submenu**, and no type-ahead, virtualization, or radio items: nothing needs them, and each is addable
  without moving the seams (a radio would be a third `MenuItemCheck` kind, for rows hosting no controls).
- **VoiceOver reads every house menu, submenus included** (macOS 27.0, VoiceOver 10, dev builds at `1e669900c` and
  `f58df3754`, real keys with the spoken text polled through VoiceOver's AppleScript bridge, 2026-10-15). Volume
  switcher: ⌥F1 "Macintosh HD APFS current location menu item, group Volumes group (2 of 4)" (the deferred active
  descendant at work: without it, only "menu Volume switcher"); → "testshare on 100.64.0.10 expanded submenu", ↓
  "Connect directly now selected menu item (2 of 4)", ↓ "Use Cmdr's fast direct connection selected checked menu item (4
  of 4)", ← "… collapsed submenu", Escape twice back to the list's cursor row; ⌥F1 then `Tab` keeps focus on the moved
  chooser. Favorites (⌃D): "Applications collapsed submenu Favorites group (1 of 2)", ↓ "Desktop collapsed submenu".
  Archive Enter popup: "Browse like a folder menu item menu Open archive or bundle", ↓ "Open in app menu item".
  Drive-index badge menu: "Rescan now menu item menu Drive index status", ↓ "Turn off indexing for this drive menu
  item", Escape back to the badge. A submenu that never takes focus itself stays silent on every ↓. The viewer's
  right-click menu (native muda, not this primitive) was heard by ear in David's VoiceOver guide run on `main` at
  `8feba4c02` (2026-10-15). Full log: `docs/notes/accessibility-audit-2026-10.md` § VoiceOver listening runs.

## Command menus

The menus whose rows come from `cmdr-menu` (`crates/cmdr-menu/DETAILS.md` § "The menus as a page draws them"), drawn in
the page: the in-window bar and its flyouts (D5's `windowMenuBar`, task 63 of `docs/specs/windows-port-plan.md`),
Windows' right-click menus (`contextMenus: 'inPage'`), and the browser demo's macOS bar and menus. One implementation
for all of them; the look is `app-menu.css`'s tokens (`../../DETAILS.md` § Menu look tokens).

- **Where**: the main window (`apps/desktop/src/routes/(main)/MainMenuBar.svelte`, rows followed by
  `main-menus.svelte.ts`) and the viewer (`apps/desktop/src/routes/viewer/ViewerMenuBar.svelte`) draw their menus under
  `pageDrawsMenuBar()` (every menu model but macOS's system bar); the Debug > Components catalog shows them on any
  platform. A bar or button with no rows draws nothing (the browser demo answers none: its own strip is the page's bar).
- **Bar, hidden bar, or button** (`command-menu/menu-layout.ts`'s `menuLayout`, from the menu model, the `hiddenMenuBar`
  convention, and the `appearance.menuBar` setting, followed live): `bar`; `barOnAlt` (Windows with the setting off:
  `<MenuBar revealOnly>` draws nothing until a lone Alt, F10, or Alt+letter hands it the keyboard, and hides again as it
  lets go, plus the button); `mainMenu` (GNOME by default, any Linux desktop with the setting off: the button alone, and
  F10 opens it). The button (`MainMenuButton.svelte`) sits last in the right pane's tab row (`DualPaneExplorer`'s
  `tabRowEnd` into `TabBar`'s `trailing`, after the status corner, which moves there while the button shows:
  `#lib/status-corner/DETAILS.md` § Layout model) and the viewer's toolbar. Its rows are `primaryMenuRows`: every bar
  menu as a submenu, and on `primaryMenu` (GNOME) GNOME's standard group copied from the bar's own rows (Settings,
  Keyboard shortcuts, About) with File's Quit dropped. It runs on the context-menu controller (`opener` keeps a press on
  the button its own, so a second press closes); like the bar, it leaves focus in a text field being edited
  (`focusHolder`), goes inert under a dialog but not over the inline rename, and stops its click from reaching the tab
  row (which would focus a pane or open a tab). The viewer's View menu carries Show menu bar too, so a viewer whose bar
  is hidden gets it back from its own button.
  - Gotcha/Why: a hidden bar's titles have no layout until Svelte draws them, so Alt+letter opening a menu in the same
    keydown placed it at 0,0; `openMenu` flushes first when `revealOnly`.
- **A shown chord fires** (`command-menu/bar-keys.ts`): no native bar registers anything off macOS, so the page runs
  every Ctrl or Alt chord a row shows. A bare key a row shows (Tab, F5, `*`, `+`) stays the page's, as a native bar only
  ever displayed those (`apps/desktop/src-tauri/src/menu/CLAUDE.md`). Regression anchor (review of #1271): firing Switch
  pane's Tab in Settings swallowed every Tab there, so keyboard focus couldn't move. The main window's dispatcher does
  it through the commands. The viewer (`ViewerMenuBar.svelte`) and every window that used to wear the main bar
  (Settings, the queue, Keyboard shortcuts, Debug, through the root layout and `command-menu/window-bar-keys.ts`, which
  draw no bar) pick the row whose `ariaKeyshortcuts` the keypress is, through `pickMenuBarItem`, the handler a native
  accelerator reached: Ctrl+W closes them, Ctrl+, opens Settings, a file-scoped row stays a no-op outside the main
  window. A key the page took (`defaultPrevented`), the browser's own edit keys (cut, copy, paste, select all, undo,
  redo), and in a text field typing and the native text keys stay the page's. `bar-keys.test.ts` proves it for every row
  the backend shows, from `crates/cmdr-menu/src/page/bar_keys.tsv` (written by the Rust side), in all three windows'
  roads.
  - Gotcha/Why: the listener must come after the page's own: the root layout's `onMount` runs after the page attached
    its handlers, and `ViewerMenuBar`'s `<svelte:window>` renders after the viewer page's.
- **Public API**:
  - `<MenuBar menus onPick ariaLabel flavor? keyScope? inert? takesWindowKeys? revealOnly? class?>`: `menus` is
    `get_menu_bar`'s answer kept live by the caller (`followMenuBar` from `#lib/tauri-commands` runs the ordering
    contract), `onPick(id, via, textField)` gets the row's menu id with focus already back where it was, the field it
    was opened over (below), and `via`: `click` for a pointer click, `key` for Enter, Space, or a row's letter (send
    both through `pickMenuBarItem`). The main window's text-field gate runs a file-moving row only when it was clicked,
    so ❌ never collapse `via`: the menu's own keys typed from a field (a stray Alt, then `f`, then `l`) once opened
    File > Delete (review of #1281). The context menu's `onPick(id, via)` and `MainMenuButton`'s say the same.
    `keyScope` reserves the window's own Alt+letter keys (the viewer's `'Viewer window'`). `inert` adds to the dialogs
    it follows itself (`isAnySoftDialogOpen()`, the `desktop` flavor only): pass the palette and the explorer overlays.
  - `createContextMenu({ onPick, flavor?, accessKeys?, onClose? })` (`command-menu/context-menu.svelte.ts`) and one
    `<ContextMenu {menu}>` per window; `menu.open({ rows, at, fromKeyboard, anchorElement?, label? })` with the rows
    `open_context_menu_in_page` answered, its `anchor` or the pointer as `at`, and `onPick` sending
    `pickContextMenuItem(token, id)`. `onClose({ picked })` fires on every close, before `onPick` when a pick closed it.
    The desktop's windows don't call this themselves: `#lib/context-menu/` owns the one per window.
  - `focusHolder` on `open` (a text field's edit menu): that element keeps DOM focus the whole time, the rows never take
    it, the cursor is its `aria-activedescendant`, every key stays out of it, and a close restores nothing (focus never
    left). Gotcha/Why: a restore sent a field inside the explorer (the rename editor) to the focus home's list, which
    cancelled the rename; caught by the Linux in-page E2E group. A press anywhere on a surface is `preventDefault`ed on
    `pointerdown`, so the page sees no `mousedown` and focus never moves. The house `Menu`'s outside-press check counts
    `[data-command-menu="context"]` as its own, so a field inside one survives a pick.
  - The bar does the same on its own (`MenuBarController.fieldHolder`): taking the keyboard from a text field (a click
    on a title, Alt+letter, F10), it leaves focus in the field, opens every menu with it as `focusHolder`, makes the
    keyboard's title the field's `aria-activedescendant` (drawn as focused, `.is-keyboard`), keeps every key it doesn't
    use out of the field, and restores nothing on letting go. Regression anchor (review of #1271): a bar menu took focus
    from the inline rename, whose blur cancelled it, so Edit > Paste from the bar had no field left to act on.
  - A pick carries its target: `onPick(id, via, textField)` hands on the field the bar (or `MainMenuButton`) was opened
    over, captured as it took the keyboard, and the caller passes it to `pickMenuBarItem`, which tells the backend
    (`origin`) and runs an Edit row on that field alone. ❌ Never re-read the target from focus at pick time: something
    else moving focus while the menu is up (#1464: an explorer effect pulled it into the file list) would hand Edit >
    Cut or File > Delete to the files. `apps/desktop/src-tauri/src/menu/DETAILS.md` § The bar a page draws.
  - `.is-keyboard` marks the keyboard's title whenever the bar is active with no menu open, field or not: Chromium
    doesn't count a modifier-only keydown as keyboard use, so after a lone Alt `:focus-visible` drew no ring (verified
    on Windows 10 22H2, WebView2 157.0.4341.60, by screenshot, 2026-11-19). Letting go with Escape or a second Alt puts
    focus home when there's nothing to give back (focus was adrift on `<body>`), else a title kept focus in a bar that
    had let go and no key worked.
- **Module map** (`command-menu/`): `rows.ts` (pure: labels, the live-row walk, access keys, the Mac shortcut glyphs),
  `menu-stack.svelte.ts` (the open surfaces and their cursors, the submenu delay), `menu-bar.svelte.ts` and
  `context-menu.svelte.ts` (each owner's keys, focus, and dismissal), `MenuSurfaces.svelte` / `MenuSurface.svelte` (the
  portaled surfaces, placement, roving focus, ARIA), `bar-change.ts` (one `menu-bar-changed` applied).
- **Flavors** (`MenuFlavor`, ❌ never the OS): `desktop` where `menuModel` isn't `systemMenuBar` (Windows, Linux), `mac`
  for the demo's macOS bar. `desktop`: lone Alt tap or F10 takes and gives back the bar, Alt+a title's letter opens it,
  a letter picks the row it underlines, a radio choice wears a bullet, shortcuts are text, a hovered submenu waits
  Windows' 400 ms `MenuShowDelay`. `mac`: ⌃F2, no letters, a checkmark for a radio choice, glyph-per-cell shortcuts,
  submenus at once.
- **Keys** (one capture listener on the window per owner, so they reach the menu wherever focus is, and every key the
  open menu has stays out of the app): ←/→ along the bar (opening the neighbor while a menu is open), ↓ / Enter / Space
  open (↑ opens on the last row on `desktop`), ↑/↓ walk the live rows wrapping, → enters a submenu and ← leaves it,
  Home/End, Enter / Space pick, Esc backs out one level then hands focus back (`focus-restore.ts`, so a pane's list goes
  through the explorer's own refocus), Tab leaves. The keyboard walks the deepest surface with a cursor: a submenu the
  pointer only hovered open has none, so ↓ walks its parent and closes it, as on Windows.
- Gotcha: a lone Alt keydown is never `preventDefault`ed or stopped: the page must still see its keyup, and Windows'
  `SC_KEYMENU` guard (`apps/desktop/src-tauri/src/platform/windows/keymenu.rs`) relies on the page acting on that
  release. A lone Alt doesn't count once another key came between press and release, AltGr (Ctrl+Alt) never does, and
  window blur resets it (WebView2 sends no keyup then). Alt+Space, Alt+F4, and Shift+F10 pass through untouched.
- **Keyboard cues** (`keyboard-cues.ts`, for dialogs too): `afterKeyboardUse` (Windows): a surface opened from the
  keyboard shows them, one a click opened shows them after the first key, then for its life; `whileAltHeld` (Linux):
  while Alt is held alone; the `underline-access-keys` class shows them always, followed live. The bar at rest
  underlines while Alt is held; each time it takes the keyboard it starts a session by the platform's rule, its flyouts
  sharing it. A key the menu handles counts as use (`reveal()`).
- **Letters**: titles from `allocateAccessKeys` over the titles as shown minus the window's reserved ones; each
  surface's rows allocated alone, greyed rows included so a letter doesn't move when a row's state does. A label without
  its letter carries " (B)" after it, `aria-hidden`. The underline is a class toggle (`cues-shown`), never a DOM
  rewrite.
- **Placement** (D5's accepted limit: nothing passes the window's edge): a flyout below its title (`placeOffAnchor`), a
  context menu at the point flipping on either axis (`placeAtPoint`), a submenu beside its row flipping left
  (`placeBesideRow`); each scrolls on the roomier side when it fits neither. 4 px off the edge.
- **Dismissal**: a click elsewhere, the window losing focus, a resize (context menus), a scroll of what the context menu
  was opened on (`anchorElement`), and a dialog opening close it without moving focus. Under a dialog the bar follows
  its flavor: `desktop` goes `inert` (and closes), as Win32 disables an owner window's bar; `mac` stays usable, as
  macOS's own bar does over a sheet, with the refused rows greyed by the backend (`set_commands_refused_over_dialog`).
  `focus-trap.ts` leaves focus in a command menu alone (`[role="menubar"], [data-command-menu]`), which gives it back
  itself on a pick or Escape, and `#lib/focus-watchdog.ts` counts the same pair as a keyboard home.
- **The bar and focus the app moves** (`menu-bar.svelte.ts` `onFocusIn`): it lets go only when focus leaves something it
  owns for somewhere outside the window's focus home (a text field a ⌘ command opened). Focus that never came from the
  bar (a click on a title with focus on `<body>`) and focus the app puts back in its home (the explorer's lists) leave
  it on the keyboard; the second it takes back once per session.
  - Gotcha/Why: `DualPaneExplorer`'s "focus after initialization" effect re-runs on state its refocus reads, and on a
    fresh page it re-homed focus to the list right after the first ⌃F2's title took it, so the bar closed itself and the
    first ⌃F2 did nothing; a click on a title with focus adrift opened and closed in one frame. Pinned by
    `MenuBar.svelte.test.ts` § "MenuBar and the app moving focus on its own".
- **Look**: `forced-color-adjust: var(--color-forced-adjust)` on the surfaces and the bar, inside the floor's
  `@supports` guard: `none` on the Windows look under `forced-colors: active`, whose tokens already speak system colors
  (`../../DETAILS.md` § Menu look tokens). A pointer row shows the hover fill; a keyboard row
  `--color-menu-row-bg-focus` plus WinUI's system focus visual (2 px outer ring, 1 px inner, only on the focused row):
  on Windows no fill, from `MenuFlyoutItem_Partial.cpp`'s `Focused` state
  (`docs/notes/windows-port/menu-look-tokens.md`). ❗ Unchecked against Notepad: David's look check decides it. No
  motion: WinUI switches states instantly.
- **The demo** draws its visitor's own OS's menus: for a Mac visitor it puts `DEMO_MENU_CLASS` on its bar and menus and
  sets the tokens to macOS 27's there (`../demo/menu-bar-style.ts`); a Windows visitor's wear these Windows tokens.
- Decision/Why: a component of its own, ❌ not `Menu.svelte` extended. The house `Menu` is a picker over SECTIONS (rich
  rows, reorder, rename, disclosure) whose focus is `aria-activedescendant` on the surface, tuned for VoiceOver; D5 asks
  the command menus for roving focus, nested submenus, a bar, access keys, and a platform's own look. The two share the
  placement rules (`anchored-placement.ts`), the letter allocator, and the focus restore.

## FilterPopover

A thin composition of `Popover` plus a labelled section header, for the query dialogs' Size / Modified / Search-in
filter popovers. It's a separate component (not a `variant` prop on `Popover`) so the generic `Popover` stays free of
filter-specific markup. The header is a `<span>` heading over a radio grid by default, or a real `<label for=…>` when
`labelFor` is set (the Scope textarea). The `.popover-section` / `.popover-label` / grid classes live in
`query-ui/filter-chips/filter-popover.css` (a shared global stylesheet, because the grid classes also style the popover
children, which a component-scoped `<style>` can't reach).

Props: `anchor`, `open`, `onClose` (like `Popover`), plus `label: string` (header text), `ariaLabel: string`,
`labelFor?: string` (renders `<label for>`), `sectionClass?: 'size-grid-section' | 'scope-popover'` (widens the
section), `children: Snippet`.

## Chip

The house chip family: one shape (border, `--radius-sm`, hover, the global focus ring, transitions) and one "on" signal,
the accent TINT (`--color-accent-subtle` fill + `--color-accent` border + primary text). A pressed toggle and a filter
chip carrying a value look the same, on purpose. ❌ No solid accent fill on a chip: that's the primary button and
`ToggleGroup`'s chosen cell, and a chip strip beside a `ToggleGroup` would read as a second segmented control. Variants:

- `filter` (default): a popover trigger. Default state shows just the label ("Size"); a chip carrying a value shows
  "Size: > 100 MB", tinted, and a CONFIGURED one adds a decorative `×` clear marker. Carries `aria-haspopup="dialog"` +
  `aria-expanded`. Activates on click / Enter / Space; Backspace on a focused configured chip clears it (the `×` is
  mouse-only, by design — a nested `<button>` would trip axe's `nested-interactive`).

**`value` drives the TINT, `configured` drives the `×`, and they must stay apart.** The tint answers "is this
constraining the results", the `×` answers "did you set it, can you unset it". The scope chip is the one that needs the
first without the second: an empty scope box still means the pane's current folder, so the chip always constrains, but
the user usually didn't choose it and there'd be nothing to clear. Collapsing the two drew that chip exactly like an
unset Size or Modified slot, and a user reported search as broken when it was only scoped to a folder (`ERR-FCAXU`). The
style hook is `.is-filled`, ❌ never re-derive it from `configured`.

- `toggle`: an on/off option. `aria-pressed={pressed}`, the tint while pressed (`.is-pressed`, a hook of its own so
  `.is-filled` keeps meaning "a filter carrying a value"). A glyph face (`Aa`, `1×`, `.ext`) is `glyph`, and the type
  then requires its full name as `ariaLabel`. The multi-rename search options are the consumer.
- `insert`: a momentary action (insert this text): a plain button, no `aria-pressed`, no popover ARIA, never tinted. The
  multi-rename placeholders are the consumer.
- `recent`: a denser history pill with a leading mode badge (via the `leading` snippet) and a middle-truncated label.
  Activates on click; `onContextMenu` handles right-click "remove from history". No popover ARIA, no clear.

**`mono`** sets the label in `--font-mono`, for literal syntax (`[N]`, `Aa`, `.*`, `^$`, `.ext`, `1×`); words stay sans.

**`glyph` paints the label from CSS `content: attr(data-glyph)`, not a text node.** A chip named by an `ariaLabel` must
hold its visible words (WCAG 2.5.3, label in name), and "1×" or ".ext" are words "First match only" doesn't contain. As
a glyph the face is an icon whose words are the name. The same goes for the `leading` snippet: a text badge ("Aa") is a
visible word too, so draw it from `data-glyph` (the Debug catalog's `demo-badge` does).

**`size="field"`** stands a chip as tall as the text fields beside it, by their frame's own recipe (`app-field.css`:
font × tight leading + two input paddings + the border), and at least square. Only for a chip in a row of fields (the
multi-rename search options); the default `strip` size is the one below.

**The strip size (every variant but `recent`) is sized to `ToggleGroup`.** Same padding (`--spacing-xs` /
`--spacing-md`) at the same `--font-size-md` + `line-height: 1`, so a chip and a segmented control in the same strip
resolve to the same height (24px: 4 + 14 + 4 plus 1px of border each side). The filter-chip strip relies on that — it
puts the Type `ToggleGroup` and the chips shoulder to shoulder. If `ToggleGroup`'s cell padding moves, move this with
it. The `recent` variant keeps its own tighter padding on purpose: it stacks in a history list, not beside segmented
controls.

Props (see the tint/`×` split above before touching `value` or `configured`): `variant?`, `size?`, `mono?`, `pressed?`,
`label` (required), `glyph?` (then `ariaLabel` is required), `value?`, `configured?`, `isOpen?`, `disabled?`,
`highlighted?`, `onActivate` (required), `onClear?`, `onContextMenu?`, `ariaLabel?`, `tooltipContent?` (a
`TooltipParam`), `leading?` (Snippet), `chipElement?` (bindable button ref). Variant and size classes render through
`class:` directives (`chip-filter`, `chip-recent`, `chip-field`) (not a `chip--{variant}` interpolation, which the
`css-unused` checker can't resolve, and the `--` form trips its var-definition regex against `:not(...)`).

## LinkButton

Use this for anything that should look and behave like a link. Renders a `<button>` by default (in-app actions like
"Open settings", "Show format help"), or an `<a>` when you pass `href` (for external URLs like `mailto:`, `https://`
that your `onclick` intercepts and routes through `openExternalUrl()`). It is the **only** place in the app that opts
back into `cursor: pointer`; Cmdr globally sets `cursor: default` on `html` and `<a>` for native macOS feel
(`app.css:363-366`), and stylelint blocks `cursor: pointer` everywhere else (`.stylelintrc.mjs:38`). Don't roll your own
link-styled button or anchor with raw CSS; the cursor opt-in stays in one place by convention.

Hover keeps the resting accent-text color (the lighter `--color-accent-hover` doesn't meet 4.5:1 contrast on white). The
underline is enough affordance.

For a link that unfolds a disclosure below it, pass `aria-expanded` and `aria-controls` (button mode only): the pair is
what tells a screen reader the link opens something and whether it's open right now. Onboarding's step 1 "Why?" is the
example.

For a link that switches a view on and off in place, pass `aria-pressed` (button mode only): it reads as a toggle
button, and pressed it drops the underline for an accent wash that bleeds into the margin, so the text doesn't move.
Multi-rename's "N problems" in its summary line is the example.

The `href` mode wraps its `<a>` in an eslint disable/enable block (the rule reports on the `href` attribute's line, so a
next-line disable above `<a` misses it) for `svelte/no-navigation-without-resolve`. That rule wants SvelteKit's
`resolve()`, which is for internal routes; we route external URLs through `openExternalUrl()` after
`event.preventDefault()` in `onclick`. The `<a href>` is decorative: it gives screen readers the right semantics and
preserves "right-click → Copy link." For SvelteKit-internal navigation, don't use `LinkButton`; use `<a>` with
`resolve()` directly.

## LoadingIcon

Progressive status text driven by props (mutually exclusive, evaluated top-down):

0. `phase.kind === 'readingTags'` → "Reading tags…" (a pane sorted by tags shows its list only once every row's tags are
   read), with a `ProgressBar`, "1,234 of 200,000", and the time left. ABOVE finalizing: on a first load the backend
   sends it after `listing-read-complete`, so finalizing would otherwise win. The label alone sits in a polite
   `role="status"` live region (said once per wait); the count and ETA tick often and live in the bar's value text, so a
   screen reader never chatters. A quiet line under the readout says why ("This happens because your files are sorted by
   tags.", `ui.loadingIcon.readingTagsWhy`; `reason="filter"` says it’s the tag filter), above the Esc hint; static, in
   its own polite `role="status"`, so it's said once. The bar is `ProgressBar` with `instant` (no width transition): tag
   chunks land in bursts (a local folder reads one in milliseconds), and a 0.15 s transition retargeted every few ms
   crawled, so the readout said 17,000 of 50,005 while the bar sat near the start (verified live in Chromium,
   2026-12-20). The bar and spinner already respect `prefers-reduced-motion`. The ETA is `reading-tags-eta.ts`:
   `ScanThroughput` + `scanProgress` + `createEtaSmoother` (the operations' own estimators), worded by
   `fileOperations.transferProgress.etaRemaining` and `formatDuration`; none in the first 2 s or under 1% done. The pane
   also draws this over its settled rows during a held re-sort (`file-explorer/pane/DETAILS.md` § "A re-sort held for
   tags").
1. `finalizingCount` set → "All N file/files loaded. Sorting your files, preparing view..."
2. `phase` set (the listing's typed `ListingPhase`, otherwise a restic backup's `loadingIndex`) → "Loading the backup
   index: 48 MB of 312 MB" plus a `ProgressBar` of the bytes. Above `loadedCount` because the progress events of a phase
   still carry a `loadedCount` of 0. A `readingArchive` phase words it "Reading the archive: 48 MB of 312 MB". Either
   archive phase with `totalBytes: null` shows the bytes alone over an indeterminate bar.
3. `loadedCount` set → "Loaded N file/files..."
4. `openingFolder` true → "Opening folder..."
5. Default → "Loading..."

`showCancelHint` adds "Press [Esc] to cancel and go back" (the key rendered as a literal `ShortcutChip`) below the
spinner. The container wears the shared `.wait-reveal` (`wait-reveal.ts`): invisible until 800 ms into the wait, then a
200 ms fade (none under reduced motion), the same rule `RemoteConnectView` follows, so a fast load never flashes it.
`mountedAfterMs` says how far into the wait it mounted (the pane's cover mounts it at 100 ms), so it still lands at 800.

## ProgressBar

Reusable progress bar component: just the bar, no labels or layout. Consumers arrange their own labels around it.

Props:

| Prop            | Type           | Notes                                                                                         |
| --------------- | -------------- | --------------------------------------------------------------------------------------------- |
| `value`         | `number\|null` | 0–1 fractional progress; `null` = unknown total, an indeterminate (busy) bar                  |
| `size`          | `'sm' \| 'md'` | Bar height + radius. `sm` = 4px / `--radius-xs`, `md` = 8px / `--radius-sm`. Default `'md'`   |
| `ariaLabel`     | `string?`      | Accessible label for screen readers                                                           |
| `ariaValuetext` | `string?`      | The amount shown beside the bar ("1.2 GB of 3 GB"); without it a reader says only the percent |
| `animated`      | `boolean?`     | Whether the bar is MOVING. Default `true`; `false` drops the shimmer                          |
| `instant`       | `boolean?`     | No width transition, for a source that ticks every few ms (default `false`)                   |

Uses `role="progressbar"` with `aria-valuenow` / `aria-valuemin` / `aria-valuemax`. Fill transitions via
`transition: width 0.15s ease-out`, except with `instant`: bursts of ticks retarget the transition faster than it runs
and the bar crawls behind its number (the "Reading tags…" bar).

The shimmer (a highlight stripe sweeping the fill) says "this is moving", so it's gated twice: the whole `::after` lives
inside `@media (prefers-reduced-motion: no-preference)`, and it only attaches to `.fill.animated`. Pass
`animated={false}` for a bar that's stopped where it is (a paused operation) — a sweeping bar under a "Paused" label
contradicts itself.

`value={null}` is the indeterminate bar, for work whose total is unknown (an unpack of a lone `.gz`): ARIA drops
`aria-valuenow` / `-valuemin` / `-valuemax` (a reader says "busy", not "0 percent"; `ariaValuetext` still carries the
count), and a 35% segment slides across the track. Under reduced motion it holds still as a faint full-width fill. An
empty bar under a climbing count reads as stuck, so don't pass `0` for "unknown".

Consumers: `IndexingStatusIndicator` (size `sm`, in the indexing tooltip), `TransferProgressDialog` (size `md`, dual
bars for size + file count), `#lib/status-corner/OperationChip` (size `sm`, `animated` off while paused).

## Toast system (`toast/`)

Centralized toast notifications with stacking, levels, and two dismissal modes.

- **Store** (`toast-store.svelte.ts`): Module-level `$state` array. `addToast(content, options?)` accepts a `Snippet` or
  plain `string`. Optional `id` for dedup (replace in place, which also re-stamps `postedAt`). Max 5 visible.
- **How long a transient toast stays**: `DEFAULT_TOAST_MS` (four seconds), or `NEXT_STEP_TOAST_MS` (15) when its words
  name a next step (`next-step-toast.ts`): something to do BESIDES pressing the same thing again, like "Close that app,
  then try again" or "Turn it on in Settings". Someone who looked away would otherwise miss both what happened and what
  to do. A bare "Try again in a moment", a wait, a confirmation, or an optional tip isn't one, and neither is a hint
  that answers a key press at once with the right key, row, or pane ("Use F5 to copy them", "Select a server to edit
  it"): nobody looked away yet, and it'd cover the pane for 15 seconds. Spread `nextStepToast(id)` into the options, ❌
  never a number at the call site. The id is what was tried, so the try that works takes the message down: its own word
  under the same id, or `retireNextStepToast(id)` where success is silent. Where the words come from a typed reason, a
  `…NamesNextStep` function or record beside them says which reasons count. Decision (David, 2026-12-25): ❌ not "until
  closed", which would annoy for messages like these.
- **Container** (`ToastContainer.svelte`): Mounted once in `(main)/+layout.svelte`, always (empty while no toast is up).
  Fixed top-right, stacks vertically, with the two live regions beside it. Reads "Keep notifications until I close
  them". The top stack starts below the status corner's measured bottom (`--titlebar-status-corner-bottom`,
  `lib/status-corner/DETAILS.md` § Layout model), so no toast covers the copy's progress chip.
- **Item** (`ToastItem.svelte`): Frame (a `role="group"` named by what it says), level icon, close button, age label,
  auto-dismiss timer for transient toasts.
- **Speech** (`toast-speech.ts`), **keyboard reach** (`toast-focus.ts`), and **placement** (`toast-placement.ts`): the
  sections below.
- **Level icon** (`ToastLevelIcon.svelte`): the 28px flat SVG badge per level. **Age** (`toast-age.ts`): the age label's
  wording and wake-up schedule.

The frame: the level icon at the leading edge, the content beside it, and the close button pinned to the top-right
corner the same distance from both edges. Surface, hairline, and icon colors, corner, inset, and shadow are the
`--color-toast-*`, `--radius-toast`, `--spacing-toast`, and `--shadow-toast` tokens in `app.css`, hand-picked hex per
scheme. The content column is at least as tall as the icon with its text centered in that height, so a one-line toast
sits level with its icon while a longer one starts at the icon's top. Contrast of the frame's text on every level's
surface: `scripts/check-a11y-contrast/toast_states.go`.

The corner and the body contract. `ToastItem` floats a `.toast-corner` at the top right of the content box, holding the
age label when there is one plus room for the close button pinned over it. The body's first line wraps around it, and
everything below, buttons included, runs to the right inset. Text only wraps around a float in plain block flow, so
every toast body keeps this contract:

- **One root element, in block flow.** A flex or grid root is its own formatting context, which a float can't reach
  into, so the whole body would sit narrowed beside the corner. `toast-body-layout.test.ts` enforces it for every
  `*ToastContent.svelte` / `*ToastBody.svelte`, which is why a component passed to `addToast` keeps that suffix.
- **The frame stacks the root's rows.** Each row is a block `--spacing-xs` below the previous one (zero-specificity
  rules in `ToastItem`). A row that sets its own `margin-top` sets its whole distance from the row above, so the
  `ToastActions` row says `--spacing-md`. Rows below the first can be flex (a buttons row, the downloads lesson); keep
  the first row plain text with any glyph inline, so its lines wrap around the corner.
- **A string toast's line breaks are rows**: a message that lists several things puts each after a `\n`, and the frame
  stacks them `--spacing-xs` apart, so a wrapped line reads as part of its own item. The first line stays inline beside
  the corner.
- **The corner counts toward a toast's width only beside inline text.** A toast sizes to its content, and browsers leave
  a float out of a BLOCK sibling's max-content width, so a short string in a block row got a box as narrow as its text
  and broke mid-word around the corner ("Copie / d 1 / file.", verified in Playwright WebKit 26.6 and Chromium,
  2026-10-10). A string toast's `.toast-message` is therefore an inline sibling of the corner. A component body's first
  row is a block, so a body whose first row is shorter than the box can still hit this; keep such first rows long, or
  render the line inline.
- **Decision: CSS floats do the wrapping.** `@chenglou/pretext` lays out plain text lines in JS, and a toast body is
  rich markup (chips, links, `<Trans>` sentences, buttons) that it can't lay out, while a float costs no JS at all.
- **A long unbroken run breaks inside the box.** `.toast-content` sets `overflow-wrap: anywhere`, inherited by every
  body: a toast naming an S3 account by its `<access key id>@<account id>` label once ran far past the right edge.
- **The toast widens for its buttons; text never widens it.** `ToastActions` is `width: max-content`, so its one-line
  width is also its minimum, and `.toast` sets `min-width: min-content`, which beats its 360px `max-width` (and an
  inline `widthPx`). So a toast whose labels don't fit in 360px grows leftward until they do. Text can't drive this:
  `overflow-wrap: anywhere` gives it a near-zero minimum. The row's width is capped by `--spacing-toast-actions-max`
  (the window less the stack's gutters and the frame's chrome, an `app.css` token); only past that does the row wrap,
  moving whole buttons down. Why: a squeezed hand-rolled row broke a Swedish toast's labels mid-word ("Inställninga /
  r…", 2026-10-22), and fixing labels per toast per language doesn't scale.
- **The action row follows the platform's button order.** Bodies write `ToastActions` buttons in macOS order (dismissive
  first, primary last), each a direct child of the row. On `affirmativeFirst` (Windows, KDE) the row gets `row-reverse`
  (plus `justify-content: flex-start`, which is the right edge there, so a wrapped line stays right-aligned) and
  `data-focus-order="reverse"`; `toast-focus.ts` orders each toast's stops through `focus-trap.ts::inReadingOrder`, so
  the keyboard walk visits the buttons as they show. One rule with dialog footers (§ Platform conventions, Button
  order); `toast-button-order.test.ts` pins it per desktop.

Age label: once a toast has been up a minute, "2m ago" / "1h ago" sits on the content's first line. Decisions:

- **Nothing under a minute.** A seconds count ticks on a surface the eye keeps catching, and a transient toast is gone
  in four seconds anyway. It counts whole minutes, then whole hours, rounded down.
- **`aria-hidden`.** A label changing every minute is noise to a screen reader, and the toast's spoken text leaves it
  out too.
- **No polling.** One timer per toast, armed for the next whole minute (or hour) and re-armed when it fires.
- **It counts from `postedAt`, which a same-id re-add re-stamps.** Replaced content is fresh news; "5m ago" on it would
  be wrong.

Countdown ring: a transient toast draws a thin ring around its X that empties exactly when the dismiss timer fires, so
the user can tell a toast that's leaving from one that stays (persistent toasts get no ring). Decisions:

- **It tells the truth about the timer, not about the natural clock.** Under the pointer the ring freezes (the toast
  won't go while hovered); on leave it drains its remainder over whatever the timer was re-armed for, so it still hits
  zero as the toast goes even when the one-second grace tail decides. A same-id re-raise refills it.
- **CSS draws it.** `ToastItem` only sets the circle's inline dash offset (the share already emptied), its
  `animation-duration`, and a `data-state`; a keyed `{#key ringRun}` restarts the animation. No per-frame JS. It's
  `aria-hidden`, like the age label.
- **It runs under reduced motion too.** It's a slow, linear status indicator, not movement across the screen.

Five levels. Pick by what kind of feedback the toast carries, not by how the message reads:

- **`default`** (gray, the fallback): factual neutral status with no action needed and no value judgement. In-progress
  indicators that get replaced on completion (`Connecting directly…`), "nothing happened" reports
  (`No mounted shares from ${host}` after a disconnect that had nothing to disconnect). Rare in practice — most toasts
  carry some signal.
- **`info`** (blue): notices the user should attend to, including action confirmations. Restart hints
  (`Restart Cmdr to apply…`), instructional cues triggered by a wrong move
  (`To copy files out of an archive, use F5 to copy or F6 to move.`), soft explanations of unexpected UI state
  (`Your file disappeared from view because hidden files aren't shown.`), background activity the user opted into
  (`Error report sent`), routine action confirmations (`Copied N items`, `N items ready to move`), the Quick Look
  Space-key educational hint, and "operation completed but nothing actually changed" outcomes
  (`Copy complete: skipped all 5 files, nothing was copied`).
- **`success`** (green): one-shot confirmations that something meaningful succeeded. Host removed, share disconnected,
  password forgotten, direct SMB upgrade succeeded, transfer completed with at least one file actually transferred.
- **`warn`** (amber): the user tried something that didn't go through, but no operation failed and no data is at risk.
  Soft refusals and limits hit: `Tab limit reached`, `Can't remove discovered hosts`, `Share 'X' not found on Y`,
  `No files on the clipboard. Copy files first with Ctrl+C.`, `No recently closed tabs in this pane.`, rename-conflict
  notices that don't abort the rename.
- **`error`** (red): an attempted operation actually failed. Examples: `Couldn't remove ${host}`,
  `Direct connection failed: …`, `Couldn't delete saved password`. An error toast offers "Send error report…" (see
  `report` below).

Tiebreaker: when unsure between two adjacent levels, pick the lower-intensity one. Frequent feedback should be quiet;
the user can read the text. Color is for the few cases where attention is warranted. Note that `default` is rare on
purpose — if the toast carries any meaning at all (an attempted action, a refusal, a completed operation), one of the
other four levels usually fits.

Common mistakes to avoid: don't pick `default` for soft refusals (those are `warn`); don't pick `success` for "completed
but nothing changed" outcomes (those are `info`); don't pick `info` for in-progress spinners (those are `default`);
don't pick `warn` when an op actually failed (that's `error`); don't pick `error` for soft refusals like "tab limit
reached" (that's `warn`).

Toast action buttons use `Button` mini primitives inside `ToastActions` (`toast/ToastActions.svelte`), the one
right-aligned action row every toast shares (the frame's own "Send error report…" too), with the default action at the
far right (macOS default-button-bottom-right convention) and the alternative to its left. `toast-body-layout.test.ts`
fails a `Button` or `ReportOffer` in a toast body outside one; a snippet's buttons count as held by the body that
renders the snippet. Don't hand-roll bespoke `<button>`s in toast content components. `DownloadToastContent` is the
reference.

Pick the variant by what you want the user to do, not by button position:

- **`variant="primary"`** (filled accent) is reserved for a genuinely affirmative action the user likely wants and that
  moves them forward: "Jump to file", "Keep it on", "Open System Settings", "Restart". At most one per toast, at the far
  right.
- **`variant="secondary"`** (bordered) for everything else: the dismiss/cancel alternative ("Turn it off", "Later",
  "Stop showing these"), AND a lone soft opt-out even when it's the only button ("Disable these notifications", "Don't
  show again"). A muted opt-out rendered as a filled accent button reads as a loud "do this!" on a warn or educational
  toast, which is the opposite of the intent, so keep those secondary. Reserve the filled accent for actions worth
  nudging toward.

Dismissal: `transient` (4s timeout + nav-dismiss, default) or `persistent`.

When an interaction inside a toast removes it, `ToastItem` returns focus to the connected element that held it before
focus or the pointer entered the toast (during a keyboard walk, the walk decides instead: § Keyboard reach). Tracking
pointer-down matters on macOS, where WebKit can blur the explorer when a button is clicked without focusing that button.
It restores only when focus fell to `<body>`, so a dialog or field opened by the toast action keeps the focus it
claimed. This applies to the X and inline actions; timeout or programmatic removal of a toast that the user did not
interact with moves nothing.

A press on a toast's text (anything but a control) is cancelled on `mousedown`, so focus stays put: the frame isn't
focusable, and WebKit otherwise drops focus to `<body>`, where every pane key dies until Tab. Text selection is off
app-wide, so the cancel costs nothing.

### Origin pane and scoped dismissal

A toast carries an optional `originPane?: 'left' | 'right'`. It marks a toast as describing THAT pane's directory or a
pane-local action (rename validation/errors, navigate/paste refusals, paste-as-file feedback). Undefined means
app-global: the toast belongs to no pane and no pane's navigation can dismiss it (updater, transfer, downloads,
indexing, licensing, and — deliberately — the clipboard set/cut confirmations, which describe the SHARED clipboard the
other pane consumes, and the SMB reconnect toast, whose own `loadDirectory` would otherwise wipe it instantly).

Two dismissers, both skip persistent toasts:

- `dismissTransientToastsForPane(pane)` removes only transient toasts with `originPane === pane`. This is what pane
  navigation (`listing-loader.ts` `loadDirectory`) and per-keystroke rename validation (`rename-flow`
  `handleRenameInput`) call. A background navigation in one pane (for example an SMB reconnect retry) therefore can no
  longer eat the other pane's or the app's feedback — the incident this design fixes.
- `dismissTransientToasts()` removes every transient regardless of origin. Only the debug panel calls it now.

To make tagging impossible to forget, pane-owned code adds its toasts through `addToastForPane(pane, content, options)`
(which injects `originPane`) rather than `addToast`. `FilePane` closes over its `paneId` to feed the pane-local
controllers it owns (rename flow); DualPaneExplorer-level focused-pane actions (paste refusals, paste-as-file, the
tab-limit refusal) resolve the focused pane at call time. Plain `addToast` stays for app-global toasts. `originPane` is
independent of `toastGroup` (an eviction axis) — don't conflate them. On a same-id re-add, `replaceExisting` keeps the
FIRST toast's `originPane` (consistent with its partial replace of other fields).

`ToastOptions` extras for component-content toasts that have their own action buttons:

- `closeTooltip?: string`: tooltip text shown on hover/focus over the X button. Set this when the toast also has its own
  buttons (for example, an inline "Cancel"), so users can tell what each control does. Without it, no tooltip renders.
- `onDismiss?: () => void`: fires only when the user clicks X (or the inline "Send error report…" link). Auto-dismiss on
  timeout and programmatic `dismissToast()` calls do NOT trigger it. Use this when the caller needs to remember "the
  user closed this," for example to avoid re-adding a toast that's tied to long-running background work.
- `toastGroup?: string`: opt into a per-group cap so a burst of homogeneous notifications can't push unrelated toasts
  off the screen. When set, the new toast counts against a per-group cap BEFORE the global cap of 5 applies. On a full
  group, the oldest transient in that same group is evicted first (FIFO-in-group), even if the global cap hasn't been
  hit. Persistent toasts in the group block group-level eviction the same way they block global eviction.
- `maxInGroup?: number`: per-group cap. Defaults to 5 when `toastGroup` is set, ignored otherwise. A higher value than
  the global cap (5) is silently clamped by the global cap kicking in second.
- `widthPx?: number`: per-toast max-width override (default 360). For a toast whose content needs more room (the
  downloads toast carries a keyboard illustration, so it opts into 432). The container is right-aligned
  (`align-items: flex-end`) and its own `max-width` only keeps a gutter from the window's left edge, so a wider toast
  extends leftward while default-width toasts keep hugging the screen edge. Plumbed `ToastOptions` → `Toast` →
  `ToastContainer` → `ToastItem` (inline `max-width`).
- `report?: ReportIncident | false`: what the toast's "Send error report…" reports (`#lib/error-reporter/DETAILS.md` §
  Report offers). The store resolves it into `Toast.report`: an explicit incident wins (any level, so a slowness toast
  can offer one too); `false` means none; left out, an `error` STRING toast offers one with its own text as the note,
  and every other toast offers none. The frame renders `ReportOffer` under string content and hands a component the
  incident as its `report` prop, which the component places in its own `ToastActions` row with `onOpen` dismissing the
  toast. `addToast`'s options are typed per content (`ToastOptionsFor`): a component toast at `error` level must pass
  `report` (`ComponentToastOptions`), because the frame can't word a note for content it can't read. That's the gap this
  closes: a component error toast used to offer nothing, silently. A toast about error reporting itself (the "Couldn't
  send error report" toast) passes `false`, so it doesn't offer to re-run the flow that just didn't work. A component
  toast that never errors types its level `NonErrorToastLevel`.
- `once?: boolean`: a once-ever toast (a hint whose `…Seen` flag is spent as it goes up, so however it closes, it never
  comes back). The frame says "You'll only see this once." (`ui.toast.onceNote`): `ToastItem` provides a slot by context
  (`toast/toast-once-note.svelte.ts`), every `ToastActions` row in it registers and draws the note ABOVE its buttons, so
  it's read before a choice; with no row registered, the frame draws it under the body. Always right-aligned, like the
  row, so it sits in the same spot on every once-ever toast. Bodies never place it themselves. **Decision: a note, ❌
  not a "Don't show again" button label.** The flag is spent already, so the ×, a timeout, and every action button end
  it just the same; a label on one button would suggest the others mean "later". Pair it with `dismissal: 'persistent'`:
  a hint seen once mustn't time out while someone looks away. Every once-ever hint toast sets it (the list is Settings >
  Advanced > Hints and warnings, `settings/definitions/advanced.ts`). The once-ever OFFERS (`#lib/nudges/`) don't:
  "You'll only see this once" under an offer reads as sales pressure, and "No, thanks" is already final.

### Hold behavior (pointer and keyboard focus)

A transient toast is HELD while the pointer is on it or keyboard focus is inside it, and let go once neither is true. It
hides at `max(mountedAt + timeoutMs, letGoAt + HOVER_LEAVE_GRACE_MS)`, with the grace tail at 1 second. Holding doesn't
pause or extend the natural clock; it only guarantees that tail once let go, so a toast can't vanish out from under a
pointer or a focused button, and can't snap away the instant either drifts off.

In practice: the hold starting (`pointerenter`, or `focusin` from outside the toast) clears the timer; the hold ending
(`pointerleave`, or `focusout` to somewhere outside the toast, with the other still off) re-arms it for whatever is left
of the natural window, or the tail, whichever is longer. A 4-second toast held from t=1s to t=20s therefore goes at
t=21s (the tail decides); the same toast held t=0.5s–1s still goes at t=4s (the natural deadline decides). Focus counts
because keyboard and screen-reader users reach the buttons by focus, never by hover (WCAG 2.2.1).

Decision: don't turn this into a paused countdown. Handing a long-held toast its leftover seconds back makes it linger
once the user is clearly done with it, and pausing costs a pile of bookkeeping (elapsed time, captured remainder,
whether the toast ever had unheld visibility) that the `max()` rule replaces with a deadline and a timer.

`HOVER_LEAVE_GRACE_MS` lives in `toast/toast-store.svelte.ts` so a future tuning lands in one place. Persistent toasts
have no timer and the hold handlers no-op for them.

"Keep notifications until I close them" (`behavior.notifications.keepUntilClosed`, Settings > Behavior > Notifications)
turns every timer off: `ToastContainer` hands each toast `persistent` dismissal while it's on. Only how a toast LEAVES
changes; the store's `dismissal` still says what kind it is, so pane navigation keeps clearing a pane's own stale
transients.

### Speech (`toast-speech.ts`)

The toasts are no live regions. The stack speaks through two `LiveAnnouncer`s that `ToastContainer` keeps mounted from
the start, side by side and outside the stack: a polite one for `default` / `info` / `success`, an assertive one for
`warn` / `error`. Decisions:

- **Always mounted.** A region inserted together with its first message announces unreliably in WebKit, and a toast's
  frame mounts together with its words.
- **Siblings, never nested.** Per-toast `role="alert"` inside an `aria-live="polite"` container gave one toast two
  politeness levels; a frame that is itself a region would also speak twice.
- **The words come off the rendered body** (`toastSpeech`): text only, buttons and links left out (focus names them
  where they are), `aria-hidden` left out (the age label). A link inside a sentence stays in, or "configurable in
  <Settings > Keyboard shortcuts>." would say "configurable in ."; "inside a sentence" means its row has words of its
  own outside any control, so an action row never qualifies. So a component toast speaks like a string one. Each post
  and each same-id re-raise speaks again; it's news even with the same words.
- **One message per region per turn.** `LiveAnnouncer` keeps only the newest message asked within a frame, so toasts
  raised together are joined before they reach it.
- A component body may still carry its own `role="alert"` for news that lands in place without a re-raise
  (`CrashReportToastContent`'s "couldn't attach"); no polite region wraps it.
- Guarded by `ToastContainer.vsr.svelte.test.ts` (virtual screen reader). What VoiceOver says is V9 in David's guide.

### Keyboard reach (`toast-focus.ts`)

`Tab` is the pane switch in the main window, so nothing could reach a toast's buttons (Undo trash) from the keyboard.
"Move focus to the notifications" (`app.focusNotifications`, ⌃F6 on macOS like "Move focus to the floating window", ⌘⇧F6
elsewhere, in the palette) moves focus into the stack. Then:

- **Where it lands**: the first control that isn't a close button, newest toast first (Undo, not ×). Only when no toast
  has anything but its close button does it land on the newest toast's ×.
- **The walk**: ↑ / ↓ (and ← / →), `Tab` / `⇧Tab` cycle every toast's controls, newest toast first, and wrap around at
  both ends; Home and End jump to the ends. Focus stays in the stack, the way it does in a dialog, until Escape or the
  last toast closes. The walk claims those keys, and `toastStackOwnsKey` keeps them plus Enter and Space from the
  command dispatcher (`routes/(main)/global-keydown.ts`), so Enter presses the focused button and Tab doesn't switch
  panes. Modifier shortcuts still run, and a click elsewhere still leaves.
- **Order within a toast**: the close button first, then the actions. It's pinned to the top-right corner, on the first
  line, so DOM order (which both the walk and VoiceOver's own navigation follow) matches reading order (WCAG 2.4.3).
- **Frames are no stops.** The toast's text reaches a screen reader as the name of the `role="group"` its buttons sit
  in, and every toast has at least its ×. ❗ Never give a frame a `tabindex`: WebKit makes ANY element with one
  mouse-focusable, so a click on a toast's text would pull focus off the file list.
- Escape returns focus where the command found it (`captureFocusOrigin`), or home when that element is gone (the
  palette's input, when the command ran from the palette).
- Closing the focused toast carries the walk on where a fresh ⌃F6 would land, or leaves the stack once no toast is left.
  A pointer user's close still returns focus the way it always did (above).
- With no toast up, the command says "No notifications" through the polite region and moves nothing.
- The focus watchdog counts `[data-toast-stack]` as a keyboard home, and `restoreFocus` leaves focus there (the palette
  runs the command before it unmounts and restores).

### Placement (`toast-placement.ts`)

The stack sits at the top right, over the right pane's first rows. While it would cover the row the keyboard is on (the
focused element's `aria-activedescendant` target, the file list's cursor row, or else the focused element), it moves to
the bottom right, if that's clear (WCAG 2.4.11). Decisions:

- **Nothing moves in the common case.** Only a stack that would actually cover the cursor row moves.
- **It stays wherever it's clear** instead of snapping back as the cursor moves on, so arrowing down from the top rows
  doesn't bounce it; it goes back to the top once the last toast goes, and stays put when both edges would cover the
  row.
- **Never over an open dialog.** While one is up, the stack keeps clear of its panel (every child of an `aria-modal`
  layer, so an open menu too), first by the same change of edge. Where neither edge has room, only the toasts that would
  lie over it are held back: hidden in place, their clock stopped, with their whole time left once there's room again. A
  toast at the edge usually stays. **Except one that answers that dialog** (`answersDialog`): Search, AI search, and
  "Send error report" say only by toast that something didn't work, and Search leaves no room beside it, so a held one
  would come minutes later. Set it for a toast raised from a dialog that stays open and says nothing itself. It may lie
  over the panels open when it was posted, not over the next dialog. The live regions still speak a held one at once,
  and the keyboard walk skips it. **Why:** toasts once covered a copy dialog's "Copy" button and ate the click. ❌ Not a
  lower z-index, which would let a toast time out unread behind the dialog, and ❌ not beside the dialog, where a normal
  window has less than a toast's width.
- **Event-driven, only while toasts are up**: focus moves, the focused element's `aria-activedescendant` changing,
  scroll, resize, the stack's own size, and dialogs opening, closing, moving, and resizing, coalesced to one measurement
  a frame. At the bottom, newest still sits nearest the window edge.
- **At the bottom it sits above the function key bar**, measured (`bottomChromeInset` reads every
  `[data-toast-bottom-inset]` element), so a hidden bar costs nothing and a bigger text size lifts the stack with the
  bar. Mark any new bottom chrome the same way. Toggling the bar fires no event, so `ToastContainer` follows
  `appearance.showFunctionKeyBar` and calls the watcher's `remeasure`.

## CopyBox

`CopyBox.svelte`: monospace copyable text with a one-click Copy button and 2-second "Copied!" feedback. A terminal
command in three of its four call sites, a filesystem path in the fourth, and the name says the JOB (hand the user a
string to copy verbatim) rather than one payload. Handles clipboard internally (`copyToClipboard` with
`navigator.clipboard` fallback). Parent controls spacing via its own wrapper. Used in `PtpcameradDialog`,
`MtpPermissionDialog`, `ErrorPane`, and `AlertDialog`.

Props: `text` (displayed and copied), `displayText` (rendered INSTEAD of `text`, for a caller that shortens a long
string; Copy still carries the whole `text`, because the cap protects the layout and the clipboard has none), and
`copyAriaLabel` (defaults to the terminal-command wording, which is what three of the four callers want; a path caller
passes its own, since "Copy command to clipboard" would be a lie to a screen reader).

## Size

`Size.svelte`: canonical inline byte-count renderer. Takes `bytes: number | null | undefined` (nothing for no count).
Always human-friendly (`"1.02 MB"`), always carrying its tier class
(`size-bytes`/`size-kb`/`size-mb`/`size-gb`/`size-tb`). Respects the `appearance.fileSizeFormat` setting (binary vs.
decimal) and follows "Size colors" in every window, via the `data-size-colors` attribute on `<html>`: with None, the
tier classes draw plain.

Use this in Svelte templates: `<Size bytes={entry.size} />`. For HTML string contexts (tooltips, error messages, prose
that goes through `{@html}`), use `colorizeSize(formatByteSizeTiered(bytes))`: `colorizeSize` lives in
`#lib/file-explorer/selection/selection-info-utils.ts` and wraps the size in the tier span its `TieredSize` names.

Free-space displays (volume picker, status bar, usage-bar tooltip, transfer-dialog destination info) intentionally DON'T
tier-color the numbers — for "free space" big-is-good, and red GB would falsely signal "low space". They use the plain
formatters from `disk-space-utils.ts` with `#lib/units`'s `formatByteSize` for the inner formatter. The usage-bar itself
stays color-coded (driven by `getDiskUsageLevel`, which is the right signal for free space).

The `<Size>` component always renders the friendly dynamic form regardless of the user's `listing.sizeUnit` choice
(bytes / dynamic / kB / MB / GB). That setting governs the file-list size column where apples-to-apples comparison
matters; tooltips, dialogs, breadcrumbs, and inline `<Size>` callouts read more clearly with the self-describing dynamic
format. The file-list column renders `formatSizeForDisplay` directly (passing the active unit) because it also needs the
mismatch-warning + cursor-row neutralization treatment.

## ColumnList

Every dialog that lists files or records in columns renders `ColumnList`: Search and Selection (`QueryResults`) today,
Ask Cmdr's rename review (`table` semantics, content-sized rows), the Multi-rename preview (`grid` semantics, a windowed
source), and a `treegrid` mode for item trees (the Operation log's, issue #1033). One look, one cursor model, one width
contract. The name says what it is: a list (one cursor, listbox semantics by default) laid out in columns. Ark UI has no
table or data grid, and its `Listbox` owns selection and keys itself, which is exactly what this leaves to the parent.

### Consumer contract

- **Pass the props through `columnListProps({ ... })` and spread them**, and type a `bind:this` ref as `ColumnListApi`.
  The type-aware linter can't instantiate a generic Svelte component, so it reads every prop as `any` and flags each
  inline callback (`rowKey`, `onRowContextMenu`, `isGroupHeading`); the helper is an identity function typed
  `ColumnListProps<T>` that infers `T` from `rows`, so the callbacks are typed where the linter can see them.
- **Columns** (`ColumnListColumn<T>`): `id`, `label` (header text and what the header demand measures; empty means a
  decorative column whose header is `aria-hidden`), optional `labelHidden` (screen-reader-only header) or `header`
  snippet (a consumer-styled label), `width`, optional `demand`, `align: 'end'`, `emphasis` (weight 500, measured at
  that weight), `tone` (`secondary` / `tertiary` at rest), `clip` (default on: ellipsis; off for cells holding controls,
  whose focus rings would be cut), `class` (a consumer hook on every cell), and the `cell` snippet, which receives
  `{ row, index, isUnderCursor }`.
- **Rows**: a plain array, or a `ColumnListWindowedSource<T>`: `count`, a reactive `getRow(index)` (return `undefined`
  for a row not loaded yet, which draws an `aria-hidden` placeholder), and `onRangeChange({ start, end })`, called (in
  `untrack`) whenever the drawn range moves, so the consumer fetches those rows. The range is reported ONCE per move, so
  ❗ the consumer must cover ALL of `start`–`end`, not just `start`: AI suggestions once checked only `start`, and the
  bottom of the drawn range sat on blank placeholders whenever it ran past the held page's end. `rowKey` keys an array's
  rows; a windowed source is keyed by index.
- **`onReachEnd`** is for a consumer that grows the list as it's scrolled (the query dialogs' paging): it fires when the
  rows IN VIEW (not the overscan) come within `REACH_END_ROWS` (10) of the end, which a list short enough to fit meets
  at once, and again on every scroll or count change while that holds, so the consumer keeps one request in flight. It
  stays quiet before the list has a layout (`reachesEnd`), so jsdom never pages. Overscan was the wrong yardstick: at 20
  rows it covers a whole 30-row first page, so every list would ask for more the moment it opened.
- **A cell always reads its OWN row, even while it tears down** (`heldRowOf`). Each block reads its row through its
  drawn item (`{ index, key }`), checks the row at that index still has its key (`liveRowOf`), and hands its cells the
  last row it drew when it doesn't. Ark's checkbox reads its props on the way out, and a block keyed by its row but
  reading by INDEX found `undefined` (a dropped window, an emptied list) or the neighbour that shifted in: the AI
  suggestions and bulk rename reviews each crashed the main window that way from Debug > Soft dialogs. So a consumer's
  `getRow` may answer `undefined` honestly, and ❌ no consumer keeps its own copy of drawn rows for teardown. Regression
  anchor: `ColumnList.teardown.svelte.test.ts` (jsdom reproduces the windowed case; the array cases showed in WebKit).
- **Two rows with one `rowKey` are both drawn, and logged** (`drawnPass`). Svelte throws on a repeated `{#each}` key,
  and a production build's throw names neither the list nor the key, so the dialog around the list closed with a report
  nobody could trace (ERR-XVTB2: Search's results held one path twice). The repeat is drawn under a key of its own
  (`DrawnItem.key`), while `rowKey` stays the row's and is what `liveRowOf` compares; `FE:columnList` logs the list's
  `ariaLabel` and the key once. A repeat is still the consumer's bug to fix: that block loses its reuse across a
  re-sort. Regression anchor: `ColumnList.duplicate-keys.svelte.test.ts`.
- **Cursor**: the parent owns the index. `cursorIndex` paints `.is-under-cursor` (and `aria-selected` in a listbox or
  grid). The list reports every move it makes through `onCursorChange(index)`: a click on a data row, a `grid`'s own
  cursor keys, and `mouseenter` when `hoverMovesCursor` is on. Writing it back to `cursorIndex` is what makes them one
  cursor. **Decision/Why: hover is opt-in.** Search turns it on (the mouse and the arrows share the cursor); the
  Multi-rename preview leaves it off, because its cursor drives the range examples and they mustn't jump while the
  pointer passes over. `onRowClick(index)` fires after the cursor move, `onRowDoubleClick(index)` on a double-click
  (after the click's cursor move), and `onRowContextMenu({ index, row, event })` `preventDefault`s for you.
- **Remembering where a list was**: `onScroll(scrollTop)` reports each scroll, and the `ColumnListApi`'s
  `scrollToOffset(px)` and `focus()` put a list back (AI suggestions, `suggested-ops-place.svelte.ts`).
- **Cursor keys** (`list-cursor.ts`, pure, tested): ↑/↓ step, PageUp/PageDown page by `visibleRowCount() - 1` (the file
  panes' step, so a row of context stays), Home/End go to the ends, and group headings are stepped over (a windowed row
  still loading takes the cursor). Bare keys only: ⇧↓, ⌘↓, ⌥↓, ⌃↓ are somebody else's and pass through, which is why
  it's a class-of-key matcher rather than registry commands (as `menu-navigation.ts`). A parent that owns its keys
  elsewhere asks `cursorTarget(event, from, { wrap, textField })`: the index the key lands on, -1 when no row can take
  it, or `null` for any other key. It claims (`claimKey`) and writes the cursor itself, then calls
  `scrollIndexIntoView(index)` (computed from the row height, so it works for rows outside the drawn window). `wrap`
  loops ↑/↓ at the ends (Search); `textField` leaves Home/End to the field the keys come from, as the editable-combobox
  pattern has them. Consumers: Search's query field (`wrap`, `textField`), Ask Cmdr's rename review (the focused preview
  button's row), and the Multi-rename preview (a `grid`, which answers them itself).
- **Semantics**: `listbox` (default) for lists you move through and act on: rows are `option`s with `aria-setsize` /
  `aria-posinset`, so a virtualized list still announces its true length. `table` for previews and rows that hold
  controls (an `option` can't contain a checkbox or a text field): `table` / `row` / `columnheader` / `cell`, with
  `aria-rowcount` and per-row `aria-rowindex` (the header is row 1). `grid` for a table that is its own Tab stop with a
  cursor: the root is `role="grid"` with `tabindex="0"` and takes focus itself (rows never do), rows are `row`s with
  `aria-selected` on the cursor row, cells `gridcell`s under their `columnheader`s. It answers the cursor keys (claimed,
  then `onCursorChange` and a scroll into view) and hands every other key to `onKeydown` before it bubbles on (the
  Multi-rename preview's ⇧↑/⇧↓). It names the cursor row (`{id or $props.id()}-row-{index}`, drawn rows only) as its
  `aria-activedescendant` a frame after it takes focus (`deferred-active-descendant.svelte.ts`: VoiceOver reads only the
  grid otherwise), so VoiceOver reads the row as the cursor moves. **Decision/Why: grid, not listbox,** for a preview
  with columns: a listbox's option reads as one run of text ("a.pdf b.pdf"), while a grid keeps the column headers and
  the row count. Its focus ring (`:focus-visible`, the accent) sits inside the edge, since a consumer's rounded well
  clips what overhangs.
- **`treegrid`**: a `grid` whose rows form a tree, for a tree too big to hold (the Operation log's item tree). The props
  are a union on `semantics` (`ColumnListTreeProps`): a treegrid takes a WINDOWED source only, a required
  `rowAria(row) → { level, expanded?, setSize, posInSet, describedBy? }`, and no group headings. The root is
  `role="treegrid"`; each loaded row carries `aria-level` (1-based), `aria-expanded` only when `expanded` is set (a row
  that can open), `aria-setsize` / `aria-posinset` among its siblings, and `aria-describedby` naming an element the
  consumer renders in the row (a skip reason, where it came from: what a pointer user reads in a tooltip).
  **Decision/Why: no `aria-selected` in a treegrid.** A grid marks its cursor row selected, but a tree row with a
  checkbox would then read "selected" whatever its box says; the active descendant marks the cursor, the checkbox its
  state. **Decision/Why: the tree stays the consumer's.** `ColumnList` knows nothing of folders: the source hands it a
  flattened window (built in Rust, never in TS), the first column's snippet draws the indent and disclosure (a pointer
  target, not a Tab stop), and ← / → reach the consumer's `onKeydown`, which asks `tree-cursor.ts` (`treeCursorKeyOf`,
  `nextTreeCursor`: → opens a shut folder or steps into an open one, ← shuts an open one, steps to the parent the
  consumer locates, or answers `leave` on a top-level row). ↑ ↓ PageUp PageDown Home End stay the grid's.
- **A grid keeps focus on itself, never on a cell control** (`grid` and `treegrid`). A `mousedown` on a focusable thing
  in a cell (input, label, button, `[tabindex]`) is `preventDefault`ed and the grid focused, and a `focusin` on one
  hands focus straight back, for an engine whose label click focuses its input anyway. Why: a focused cell control drops
  the grid's `aria-activedescendant`, and a focused checkbox toggles on the same Space the consumer answers, so it would
  flip twice. The click still lands: the row takes the cursor and the control acts. Give such a control `tabindex={-1}`
  too (`Checkbox`'s `tabindex` prop). Pinned in `ColumnList.svelte.test.ts` (treegrid block).
- **A cursor moved onto a row still loading** (End into a windowed source) has no active descendant until the row lands,
  then names it at once: `activeDescendantId` is reactive on `getRow`, so VoiceOver reads the row as a change.
- **Named by a combobox**: a listbox given `id` takes it, and every option gets `{id}-option-{index}`, so a field
  outside the list (Search's query field) can `aria-controls` it. The exported `activeDescendantId(index)` returns that
  id only while the row is drawn (a data row, not a heading), since an `aria-activedescendant` naming an unmounted row
  reads as nothing.
- **Group headings**: `isGroupHeading(row)` marks a row as a heading and `groupHeading` renders it across every column.
  In a table it's a `row` with one `rowheader` (`aria-colspan` = column count). A listbox can't hold one (options and
  groups only), so there it's `aria-hidden` and each option's own label must carry the context. The cursor index counts
  heading rows; the parent's arrow keys skip them.
- **Hook classes**: `headerClass` / `rowClass` / column `class` exist so a consumer keeps its own stable selectors
  (`QueryResults` keeps `.column-header`, `.result-row`, `.result-name`, which E2E and the contrast audit key on).
  Consumer styling belongs inside its cell snippets, which carry the consumer's own scoped CSS.

### Column widths

- **Width kinds** (`column-list-layout.ts`): `fixed` (`px`, or `ch` of the row font), `fit` (shrink-wraps its widest
  cell or header; shows `fallback` until measured), and `share` (splits what the other tracks leave with the other
  `share` columns, never below `minPx`).
- **Decision: max-min fairness among `share` columns.** Each has a demand (its widest cell, uncut). Water-filling: every
  column whose demand fits in an even share of what's left takes exactly its demand, the rest split the remainder as
  `minmax(<min>px, 1fr)` tracks. When every column fits, the LAST `share` column turns flexible so the spare width lands
  there. Why: the column you're reading is the one that's cut off, so spare width goes wherever text is still hidden. A
  `share` column without a `demand` always wants more (a plain even split). Search's two-column case and its history:
  `#lib/query-ui/DETAILS.md` § Column widths.
- **The flexible column is a `minmax(<floor>px, 1fr)` track, never a computed pixel width.** Only the branch decision
  reads the container width; CSS resolves the remainder, so the right edge stays flush on every frame of a resize. `ch`
  tracks count against the shared width at one `ch` = the regular measurer's `'0'`.
- **Demands come from the row DATA through each column's `demand`**, with a 2 px measurement pad (pretext's canvas and
  the DOM disagree by a fraction of a pixel on WKWebView; same constant as
  `file-explorer/views/measure-column-widths.ts`). Measuring needs an array source (it walks the first `MEASURE_ROW_CAP`
  rows, so the columns stay put while scrolling); a windowed source shows every `fit` column's fallback and an even
  `share` split.
- **The layout cannot oscillate**, and any change here has to keep it that way. Every input comes from the data, CSS, or
  the dialog, never from the tracks: the row data, the cells' computed fonts, the row's padding and `column-gap`, and
  the viewport's `clientWidth`. ❌ Never measure DOM text: `useShortenMiddle` writes shortened text into cells.
- **Two measurers, keyed on computed font strings** read off the first drawn data row: an `emphasis` cell's font and a
  regular cell's. A text-size change rebuilds them. Each is probed once (`candidate('0')`) before adoption, because
  pretext needs Canvas 2D and only fails on first use; without canvas the list stays on the unmeasured template.
- **Digits measure as the font's widest digit** (`measure.tabular`): `tabular-nums` can't be modeled in canvas.
- **Header and rows are separate grid containers**, so both declare `--font-size-md` (`ch` tracks resolve against the
  grid owner's font) and get the template as ONE inline string.
- **Tracks ease between layouts** (`--transition-slow`, off under `prefers-reduced-motion`), except the first measured
  layout, so opening a dialog doesn't animate the columns in.

### Virtual scrolling

- **Fixed row height from tokens**: by default the dialog type's one line plus the row's vertical padding
  (`--font-size-md` × `--font-line-height-normal` + 2 × `--spacing-xxs`, 23.6 px at the default text size), as a `calc`
  on `.column-list-row`. The `rowHeight` prop overrides it with any CSS length (taller thumbnail rows), inline on every
  row. A hidden probe row carries the same height; its `getBoundingClientRect().height` (fractional, since
  `offsetHeight` rounds and the drift adds up over 200k rows) is the pixel height the window math divides by, and a
  `ResizeObserver` on it re-windows on a text-size change.
- **The window** (`visibleRange`): the rows in view plus `OVERSCAN_ROWS` (20) on each side, with top and bottom padding
  on the inner box standing in for the rest, so the scrollbar spans the whole list. Before the row height or viewport is
  known (the first frame, or the test DOM) it draws the first `FALLBACK_ROWS` (100), so a short list renders whole and
  behaves exactly like an unvirtualized one.
- **Past the browser's height cap, the scroll is scaled** (`scaled-scroll.ts`: `scrollMapping`, `windowStart`,
  `revealScrollOffset`; `windowPlacement` here). The file panes' Full and Brief views use the same module. WebKit stores
  layout lengths as 1/64 px in an int32, so it clamps any box past 2^25 px (33,554,432) without a word: at the default
  23.6 px row, rows past about 1,421,000 sat beyond the scrollbar (verified on macOS 27.0.1 WKWebView, a Swift probe
  padding a scroller to 47.2M px read `scrollHeight` 33,554,432, 2026-11-07). Above `MAX_SCROLL_EXTENT_PX` (32M, under
  the cap with room) the content is the cap, and one scrolled pixel moves `ratio` virtual ones, mapped so the scroller's
  last position shows the last row. The window computes in virtual pixels; the drawn rows sit at
  `start × rowHeight − (virtualTop − scrollTop)` in the content, a negative top margin when that's above the top (a
  padding can't go negative), and the bottom spacer keeps the content at the cap. `revealScrollTop` takes the ratio and
  rounds a scaled answer toward the row (WebKit keeps whole-pixel scroll positions, so the wrong rounding would clip up
  to `ratio` px of it), so `scrollIndexIntoView` and End reach row 1,999,999 of 2,000,000. Below the cap the ratio is 1
  and the spacers are exactly `start × rowHeight` and `(count − end) × rowHeight`, as always. Costs of the scaled mode:
  the wheel moves `ratio` rows per row's worth of scrolling (1.5 at 2M rows), and the rows move within the content while
  scrolling, so the viewport sets `overflow-anchor: none` (an anchoring engine would scroll back against it). ❗ Scaled
  spacers snap to the 1/64 px layout unit: a float difference a hair off zero once printed as `1.4e-8px`, which CSS
  rejects, so the old spacer stayed and the content doubled. Pinned in `column-list-layout.test.ts` and
  `ColumnList.svelte.test.ts` ("past the browser height cap").
- **Virtual rows can't grow**: content taller than the row height spills over its neighbors rather than growing the row,
  because every row's position is `index × height`. A consumer whose rows need more either raises `rowHeight` for every
  row, or, for a short list, turns virtualization off.

### Content-sized rows (`virtualized={false}`)

- **For short lists whose rows grow** (badges, a wrapped quote, a text field), like Ask Cmdr's rename review: every row
  is drawn, each as tall as its content, with no spacers. The default row height (or `rowHeight`) becomes the row's
  `min-height`, and a hairline (`--color-border-subtle`) separates data rows, since rows of varying height lose the
  rhythm a fixed height gives.
- **Decision: a mode, not a guessed taller `rowHeight`.** A rename row is one line or five depending on its badges and
  evidence, so any fixed height either wastes most rows' space or clips the tall ones. Windowing over measured heights
  would serve both, but costs a height cache and scroll anchoring that no consumer needs yet: the lists that grow are
  the ones that stay small (a rename review is about 100 rows per batch).
- `scrollIndexIntoView` scrolls the row's element (`scrollIntoView({ block: 'nearest' })`), since no arithmetic knows
  where row N sits. ❌ Don't use it for a large or windowed source: it draws the whole `count`.

## DateLabel

`DateLabel.svelte`: canonical inline renderer for a file's modified date. Wraps `formattedDate(modifiedAt)` from
`lib/settings/reactive-settings.svelte.ts` so it picks up the current `appearance.dateTimeFormat` and
`appearance.dateColors` automatically. Each segment carries its own age-tier class (year / month / day / time) so the
active date palette colors components independently; literals (separators) and tier-less segments render plain. Empty
input (`null` / `undefined`) renders nothing.

Props:

| Prop         | Type                          | Notes                                           |
| ------------ | ----------------------------- | ----------------------------------------------- |
| `modifiedAt` | `number \| null \| undefined` | Unix timestamp in seconds (matches `FileEntry`) |

Use this anywhere you'd otherwise reach for `formatDateTime` or hand-roll a date string. The one consumer that opts out
is `FullList.svelte`: it renders the segments straight into its own virtual-scroll grid cell, but it uses the same
`formattedDate(...)` data directly. Keep it that way.

The wrapper sets `font-variant-numeric: tabular-nums` and `white-space: nowrap` so dates align vertically in lists.

See the parent `lib/settings/CLAUDE.md` § "Date display" for the full one-source-of-truth chain (`formatDateForDisplay`,
the per-component tier rules in `age-tier-utils.ts`, and the HTML-string variant for tooltips / MCP responses).

## ShortcutChip

`ShortcutChip.svelte`: the one component that renders a keyboard shortcut anywhere in the UI, so the look stays uniform
and new call sites can't hand-roll a divergent style. Two mutually exclusive modes:

| Prop        | Type            | Notes                                                                                               |
| ----------- | --------------- | --------------------------------------------------------------------------------------------------- |
| `commandId` | `CommandId?`    | Dynamic mode. Renders the command's shortcut (the first, or `index`), reactively.                   |
| `index`     | `number?`       | Which binding a `commandId` chip shows, from 0; past the last it renders nothing (the palette's 3). |
| `key`       | `string?`       | Literal mode. A key no command owns (`⏎`, the typed key, a global hotkey). Never clickable.         |
| `clickable` | `boolean?`      | Default `true` in `commandId` mode; ignored (forced non-clickable) in literal mode.                 |
| `size`      | `'sm' \| 'md'?` | Visual density. `md` (default) is the standalone pill; `sm` tightens padding/radius for dense rows. |

Exactly one of `commandId` / `key` must be set (a dev-time error otherwise).

**Truthfulness rule.** A `commandId` chip is a _claim about live app behavior_ ("pressing this does X"), so it reads the
reactive store and updates live when the user rebinds. It renders **nothing** when the command has no binding — callers
embedding it in prose conditionalize the surrounding sentence on `commandHasShortcut`. Toasts use live chips too
(`../shortcuts/DETAILS.md` § Shortcuts as text). A `key` chip is just typography. Keeping both modes in one component is
what guarantees the uniform look, while the prop split keeps the rule mechanical: customizable → `commandId`; fixed →
`key`.

**Clickable variant.** In `commandId` mode (and `clickable` not set to `false`) the chip is a real
`<button type="button">` wrapping the `<kbd>` and an `sr-only` "Customize the {command name} shortcut", so its name is
"⌃J Customize the … shortcut", and a "Customize this shortcut" tooltip. ❌ No `aria-label`: it would have to hold the
visible key too (WCAG 2.5.3, label in name). Clicking deep-links to Settings > Keyboard shortcuts
(`openShortcutCustomization`). Set `clickable={false}` when the chip sits inside another interactive control (palette
rows, F-key bar buttons) where a nested click target would double-activate (it's a competing click target, not a
focus-nesting problem — don't "fix" it with focus management; the non-clickable chip is the fix). Non-clickable chips
render a bare `<kbd>`.

**Lazy-import constraint (load-bearing, don't break it).** The chip must NOT statically import
`openShortcutCustomization`. That helper pulls in `@tauri-apps/api/webviewWindow` and window-positioning, which (1) must
stay out of the literal-mode chip's module-eval surface so the chip is importable in the capability-restricted viewer
window with zero Tauri surface, and (2) would reject at runtime in the viewer (no window-creation permission). The chip
loads it via dynamic `import()` inside the click handler only. Keep it that way.

**Visual.** Neutral pill modeled on the Settings `.shortcut-pill` (`--color-bg-tertiary` background, 1px
`--color-border`, `--radius-sm`, `--font-size-xs`), NOT the tooltip's accent chip (`.cmdr-tooltip-kbd` stays its accent
look — different context). The clickable variant adds an accent border + `--color-accent-text` on hover; cursor stays
`default` per the app-wide convention (only `LinkButton` opts into `cursor: pointer`). `size="sm"` shrinks padding to
`0 var(--spacing-xs)` and the corner radius to `--radius-xs` for dense rows where several chips sit side by side — the
command palette (up to three chips per row) is the first consumer.

**The pill defends itself against inherited text layout: keep both `white-space: nowrap` and `text-indent: 0`.** A chip
is `inline-flex`, so its bare key string becomes an ANONYMOUS block flex item, and `text-indent` inherits straight into
it. A hanging-indent list up the tree (`text-indent: -1.6em`) therefore dragged `⌘⇧P` out of its pill and across the
sentence beside it, leaving an empty box behind — seen on the onboarding beta step. Chips render inside arbitrary prose
written by other people, so the reset belongs here rather than in every caller.

The `shortcut-<commandId>` anchor-id convention (shared with the Settings section the deep link targets) lives as the
exported `shortcutAnchorId(commandId)` in `lib/settings/settings-window.ts` so it can't drift.

**Where literal chips render the fixed interaction keys (Class B).** Beyond the live `commandId` sites, literal-mode
chips give the uniform key look to fixed (non-customizable) interaction keys: the run button's `⏎`, the scope popover's
`⌥C` / `⌥V`, the recent-items dropdown's `↑↓` / `Enter`, the viewer's binary-warning `⇧Space` / `Enter`, `LoadingIcon`'s
`Esc` cancel hint, and the `PtpcameradDialog` `Ctrl+C`. These keys are static by nature (no registry command, never
clickable); the chip only unifies their appearance. The network browser's refresh hint is NOT one of them any more: it
names `pane.refresh`, so the hint moves with a rebind (non-clickable, because the whole status bar is already a refresh
button).

**Class B sites kept un-migrated (deliberate exceptions):**

- **`ModeChips` / `ToggleGroup` `.tg-hint` glyphs** (`⌥A` / `⌥F` / `⌥R`): these are quiet mono text baked into a
  segmented-control cell (tertiary on a resting cell, `--color-accent-fg` on the active one). A boxed chip reads heavier
  than the surrounding cell label and fights the control's calm rhythm, so the hint style stays. (Pre-decided in the
  plan.)
- **The `QueryDialog` footer action-button hints** (`.shortcut-hint` / `.shortcut-on-primary`, e.g. `Go to file ⏎`,
  `Show all in main window ⏎`): the key reads as a suffix fused into the button's own label ("Go to file" + "⏎" is one
  phrase). Boxing it fragments the label from the key and the neutral pill clashes on the accent primary button. Kept as
  integrated microcopy, same call as the F-key bar's.
- **`ViewerStatusBar`'s shortcut line** (`W wrap · F tail · ⌘A select all · …`): a dense single tertiary line of six
  key+description pairs. Boxing each key would make the calm status bar loud and risk overflow; the run-on prose form is
  the right treatment here.
- **`KeyboardShortcutsSection`'s "Press ESC to clear"**: lives inside the Settings shortcuts editor, which is out of
  scope for chip migration (it IS the editor).

The litmus test for a future Class B site: migrate when the chip reads same-or-better than the current treatment; keep
the current treatment (and note it here) when the boxed pill genuinely reads worse in a dense or label-fused context.

## StatusBadge

`StatusBadge.svelte`: the small uppercase stability pill (ALPHA / BETA) rendered next to a feature's title. One prop:
`status: 'alpha' | 'beta'` (the `BadgeStatus` type from `#lib/feature-status`). Don't hardcode the status at call sites:
derive it via `getBadgeStatus(featureId)` from `#lib/feature-status`, which reads the repo-root `feature-status.json`
(single source of truth shared with the website; see `docs/feature-status.md`). Stable features return no badge from
that helper, so a graduated feature loses its pill with a one-line JSON edit.

Visual: same token recipe as `ToggleGroup.svelte`'s `.tg-badge` (the "AI" chip): `--font-size-xs` mono, weight 600,
`--color-accent-subtle` background, `--radius-xs`, uppercase via CSS. The class is `feature-status-badge` (NOT
`status-badge`: the Debug window has a `:global(.status-badge)` for the drive-index panel that would leak onto it). The
tooltip text is the canonical definition from the JSON's `statusDefinitions` (exported by `#lib/feature-status`), shared
with the website's pills so the two surfaces can't drift.

Consumers: `QueryDialog`'s title strip (via `QueryDialogConfig.badge`, set by the Search + Selection wrappers) and the
command palette's result rows (via the optional `Command.status` field).

## SectionCard

The canonical "grouped card" primitive that mirrors macOS System Settings on Tahoe: an optional label sitting on its own
line above a rounded card with a soft background. Use it anywhere you'd reach for "a section with a faint, rounded
background" — Settings panels, the Debug window's Components catalog, anywhere we want the native macOS grouping look.

Props:

| Prop       | Type               | Notes                                                                                         |
| ---------- | ------------------ | --------------------------------------------------------------------------------------------- |
| `label`    | `string?`          | Rendered as a sentence-case `<h3>` above the card. Omit for an unlabelled grouping.           |
| `id`       | `string?`          | Set on the outer `<section>` element. Use for scroll-to anchors (`#components-foo`).          |
| `gated`    | `boolean?`         | Default `false`. `true` dims the card (see below) to signal a closed gate (e.g. FDA-pending). |
| `tone`     | `SectionCardTone?` | Default `'neutral'`. `'info'` / `'warning'` / `'error'` tint the fill and border (see below). |
| `children` | Snippet            | Slot for whatever goes inside the card                                                        |

`gated` emits `data-gated="true"` on the outer `<section>` and the card owns the dimming rule
(`.section-card-wrap[data-gated='true'] .section-card { opacity: .5 }`), so consumers stop hand-rolling a wrapper div
for it (`NotificationsSection`'s FDA-gated Downloads card). It owns only the visual cue — inner controls keep their own
`disabled` state. Omitted when `false` (no attribute), so `[data-gated]` selectors and tests stay clean.

`tone` emits `data-tone` on the inner `.section-card` and swaps the fill and border: `info` → `--color-info-bg` /
`--color-info-border`, `warning` → `--color-warning-bg-solid` / `--color-warning`, `error` → `--color-error-bg` /
`--color-error-border`. Each uses the OPAQUE tint token, because a toned card usually sits on a modal panel and a
translucent fill lets the window behind bleed through. The tone colors the SURFACE only: text inside keeps its normal
color, so a tinted card stays a block you read rather than a wall of colored type. The transfer dialog's conflict block
is the reference use (`warning`, with the summary sentence in `--color-text-primary`).

Spacing between adjacent `SectionCard`s is built in (`var(--spacing-xl)` bottom margin); consumers don't have to manage
it. Stack them top-to-bottom and they read correctly. Inside a flex/grid column that already sets a `gap`, zero it
(`.dialog-body > :global(.section-card-wrap) { margin-bottom: 0 }`) so the two don't add up.

Anatomy:

- Label: `<h3>` styled at `var(--font-size-sm)`, weight 500, `var(--color-text-secondary)`, sentence case (style guide).
- Card: `var(--color-bg-secondary)` background, `var(--radius-lg)` corners, `var(--spacing-lg)` padding, 1px
  `var(--color-border-subtle)` border in both themes.

This is intentionally minimal: it's a wrapper, not a layout. Inner content is whatever you want — a grid of buttons, a
label-and-control row, a paragraph of text. For a Settings-style label-left + control-right row inside the card, compose
with the existing setting components (or, later, a dedicated `SectionRow` primitive when the pattern needs codifying).

## Component catalog

Every primitive listed above also has a section in the in-app, dev-only Components catalog at
`apps/desktop/src/routes/dev/components/+page.svelte`. The catalog renders matrices of states (all `Button` variants ×
sizes × states in one grid, every toast level, every loading message, etc.) so agents and humans can see the visual
contract of a primitive at a glance. It's reachable in the running app via Debug window (`⌘⇧D`, dev builds) →
"Components", or directly in a browser tab at `http://localhost:<port>/dev/components`.

When you add a new primitive to `lib/ui/`:

1. Add a row to the "Key files" table above.
2. Add a dedicated section in this file describing the API and key decisions.
3. Add a section file at `apps/desktop/src/routes/dev/components/sections/<Name>.svelte` showing the primitive's states
   flat (no toggles, just everything visible at once). Import it from the catalog page and add a sidebar entry in
   `apps/desktop/src/routes/debug/DebugPage.svelte` under the "Components" parent.
4. Add a Vitest behavior test (`<Name>.test.ts`) and a tier-3 a11y test (`<Name>.a11y.test.ts`) colocated next to the
   component.

## ToggleGroup

Generic segmented-control primitive used by Settings (`SettingToggleGroup`), the search / selection mode chips, and the
transfer dialog's Copy / Move / Compress row. One visual contract, two ARIA shapes selected via the `semantics` prop.

Pick the shape from the user's perspective, not the visual:

- `semantics: 'tabs'` when the active option drives a UI mode (the user hears "tab 2 of 4, Filename, selected"). Renders
  `<div role="tablist">` with `<button role="tab" aria-selected>` children. Arrow keys cycle through interactive options
  skipping disabled ones; the active option carries `tabindex=0` and the rest `tabindex=-1`, so Tab from a sibling input
  lands on the active option directly.
- `semantics: 'toggles'` when the active option picks a stored value (the user hears "toggle button, kB, pressed").
  Wraps Ark UI's `ToggleGroup.Root` + `ToggleGroup.Item` in single-select mode.

Both shapes share visual chrome (`.tg-root`, `.tg-item`, `.tg-badge`, `.tg-label`, `.tg-hint`) so they render
identically.

**Badge and hint recolor on the active cell.** A resting cell paints the hint `--color-text-tertiary` and the badge
`--color-text-primary` on a `--color-accent-subtle` pill. The active cell fills with `--color-accent`, where tertiary
gray drops to as little as 1.04:1 across the runtime accents, so both take `--color-accent-fg` there (4.91:1 worst case,
Apple Purple; 7.3:1 light / 10.8:1 dark on the static gold fallback). The badge additionally restates the cell fill
(`--color-accent`, `--color-accent-hover` on hover) rather than letting its 15%-alpha tint composite invisibly, so it
loses the pill look on the active cell and the contrast checker's same-element walker can see the pair that renders.
Both pairs are also pinned by hand in `scripts/check-a11y-contrast/query_dialog_states.go`, which sweeps all nine
accents; the generic walker can't pair a descendant's color with an ancestor's background on its own.

Props:

| Prop        | Type                      | Notes                                                                      |
| ----------- | ------------------------- | -------------------------------------------------------------------------- |
| `semantics` | `'tabs' \| 'toggles'`     | Picks the ARIA shape (see above)                                           |
| `value`     | `string`                  | The currently active option's value                                        |
| `options`   | `ToggleGroupOption[]`     | Per-option config (see below)                                              |
| `onChange`  | `(value: string) => void` | Fires on activation; does not fire when clicking the already-active option |
| `ariaLabel` | `string`                  | Accessible name for the tablist / toggle-group root                        |
| `disabled`  | `boolean?`                | Default `false`. Short-circuits all clicks and disables every option       |
| `fullWidth` | `boolean?`                | Default `false`. Spans the container with equal-width cells                |
| `stretch`   | `boolean?`                | Default `false`. Fills the container; cells grow from their natural widths |

`stretch` adds `.is-stretch`: `display: flex; width: 100%` and `flex: 1 1 auto` on every cell, so each keeps its label's
width plus an equal share of the extra, at the normal height. In a container that hugs its content it renders at its
natural size. Settings' `SettingToggleGroup` turns it on so a card can size its groups to the widest one
(`lib/settings/components/DETAILS.md` § Toggle groups share a width). Squeezed below its natural width by a capping
container, a stretch group shrinks its cells and truncates their labels with an ellipsis rather than overflowing.

`fullWidth` adds `.is-full-width` to the root: `display: flex; width: 100%` plus `flex: 1 1 0` on every cell, so cells
share the width evenly regardless of label length, and `padding-block: 0.5em` so a standalone row reads lighter than an
inline control (`em`, so the cell height tracks the label's font size). Default off, because a segmented control
normally sizes to its labels and sits inline beside other controls. Turn it on when the group is a standalone row that
should line up with the fields below it, as `TransferDialog`'s Copy / Move / Compress row and the query dialogs'
`ModeChips` row do. Cells only split evenly down to their own content size (`min-width: auto` on a flex item), so a long
option like "AI Ask anything ⌥A" keeps its width and the shorter cells give way.

**A warned cell** (the option's `warning`) wears a `triangle-alert` sign after its label, on its own pill
(`.tg-warning`: `--color-warning-text` on `--color-warning-bg-solid`), so the sign keeps its warning color and contrast
on the accent-filled active cell, where a bare warning glyph would vanish into the fill. The warning text is the sign's
accessible name (so a screen reader hears it after the label); say the same in the option's `tooltip` for sighted
people. First user: the Synchronize folders dialog's Mode control (`lib/sync/DETAILS.md`).

`focus()` (through `bind:this`, typed as `ToggleGroupAPI` from `toggle-group-types.ts`) moves focus to the active cell,
or the first enabled one, and returns whether a cell took it (`false` for a disabled group). For a caller that sends a
key into the group, like the range editor's ↓.

The group's ends are fully rounded: `--radius-full` on `.tg-root`, and the first and last cells round their own outer
corners to match. **Gotcha/Why:** not `overflow: hidden` on the root, which clipped a focused cell's inset ring at the
rounded ends and its `--shadow-focus` glow at every segment edge.

**Focus ring.** A focused cell draws a 2px accent outline inset by 2px (inside the cell, so neighbors and the pill's
border never cover it) plus the `--shadow-focus` glow. On the active cell the accent ring would vanish into the accent
fill, so it's drawn in `--color-accent-fg` and inset by 4px, the fill framing it on every side; that pair is gated at
3:1 for every accent in `scripts/check-a11y-contrast/non_text_states.go`. Under Increase contrast the global
`html.increase-contrast :is(button, a, [role='button']):focus-visible` ink shadow replaces the glow, outside the cell
against the inset ring. It wins on specificity, (0,3,1) against the cell rule's (0,3,0), so ❌ never raise the cell
focus rule's specificity, nor set `box-shadow` in the active-cell one (0,4,0), or the ink layer is gone.

`ToggleGroupOption` shape:

| Field          | Type       | Notes                                                                                                 |
| -------------- | ---------- | ----------------------------------------------------------------------------------------------------- |
| `value`        | `string`   | Identity                                                                                              |
| `label`        | `string`   | Visible text                                                                                          |
| `badge`        | `string?`  | Small uppercase pill rendered before the label (for example `AI`)                                     |
| `hint`         | `string?`  | Mono text after the label (for example `⌥A`); `aria-hidden`                                           |
| `disabled`     | `boolean?` | Per-option disable. Combine with `tooltip` for "visible-disabled" affordances                         |
| `tooltip`      | `string?`  | Tooltip text; stays active on hover/focus even when `disabled` is set (the "Coming soon" idiom)       |
| `keyShortcuts` | `string?`  | The key that picks it, in `aria-keyshortcuts` syntax (`Alt+F`), so a screen reader hears `hint`       |
| `ariaLabel`    | `string?`  | Overrides the accessible name, only to ADD words (for example "coming soon"), ❌ never for a shortcut |

**A cell's accessible name is its content; the shortcut rides on `keyShortcuts`.** axe-core (4.14+,
`label-content-name-mismatch`, WCAG 2.5.3) requires an `ariaLabel` to contain the cell's visible text as one contiguous
run of words, and it counts the `aria-hidden` hint as visible and glued to the label (`Filename⌥F` reads as
`filename f`). So "Filename mode (Alt+F)" fails, and any `ariaLabel` on a hinted cell would too. Leave `ariaLabel` off
and the name is "Filename" (the hint is `aria-hidden`), which also holds in every language by construction.

When to add a wrapper (like `SettingToggleGroup`) versus using `ToggleGroup` directly: wrap when the options come from a
single source of truth that the consumer already owns (the settings registry, a config object). Otherwise, use the
primitive directly.

## Checkbox

A presentational wrapper over Ark's `Checkbox`. Props: `checked` (bindable), `disabled`, `indeterminate`, `ariaLabel`,
`required` (`aria-required` on the control; a visible asterisk elsewhere is decoration only), `onCheckedChange`,
`tabindex` (on the hidden input; `-1` for a row whose own key checks it, like the operation queue's Space), `children`
(an inline label right of the box). Ark's root is a `<label>`, so the label text toggles the box for free.

**The indicator's size is fixed and its glyphs are toggled with `visibility`, never `display`.** The root is
`inline-flex`, so the line it sits on takes its baseline from the first flex item's first child, the indicator. An empty
indicator has no baseline to give, the browser synthesizes one from the border box instead, and the two differ: the
whole control and the prose around it hopped ~6 px every time the box was ticked (measured in the onboarding terms
block). A 12 px indicator with both glyphs absolutely centred inside gives checked, unchecked, and indeterminate one
identical layout.

**A LABELED checkbox grows its hit area; a bare one must not.** `:has(.checkbox-label)` adds `--spacing-xs` of padding
cancelled by an equal negative margin, so the clickable band grows and nothing moves. A bare box (dense list rows, grids
that own their label) keeps its exact footprint on purpose: an overhang there reaches into the neighbouring row and
steals its clicks.

**Ark's hidden input is a real 1×1 element parked inside the root, and `.focus()` on it scrolls.** Anything that reveals
a checkbox by scrolling and then focusing it MUST pass `focus({ preventScroll: true })`, or the focus scroll cancels the
deliberate one and the reveal silently does nothing. The onboarding terms checkbox hit exactly that; see
`lib/onboarding/DETAILS.md` § "Terms acceptance".

`aria-label` goes on the INPUT for the same reason it does on `Switch` (a dangling `aria-labelledby` when there are no
`children` would leave the control unnamed).

**A controlled tri-state box moves its props a microtask after `onCheckedChange`, never inside it.** Ark (zag 1.49.2)
drops a controlled `checked` set in the same tick as its own change: a box cycled from unchecked back to mixed stayed
checked (verified in happy-dom, `ChangeAttributesDialog.svelte.test.ts`, 2026-12-17). A caller that owns the state
(`indeterminate` from a model, `onCheckedChange` ignoring the boolean) updates it with `queueMicrotask`, as the Change
attributes dialog does.

## Switch

The track-and-thumb on/off control, a presentational wrapper over Ark's `Switch`, and the ONLY switch in the app: every
on/off toggle renders through it, so the geometry (36×20 track, 16 px thumb, 16 px travel) lives in exactly one place.
There is one size; nothing takes a `size` prop.

Props mirror `Checkbox` minus `indeterminate`: `checked` (bindable, default `false`), `disabled`, `id`, `ariaLabel`
(accessible name when there's no visible label), `onCheckedChange`, and `children` (an inline label right of the track).
Plus a `data-*` pass-through: any `data-…` prop lands on the hidden `<input>`
(`<Switch data-test="media-net-optin" data-volume-id={volume.id} />`). That's deliberate about WHERE: the styled track
is `aria-hidden` decoration, so a test hook belongs on the input, which is also what a query resolves to and what a
click toggles. Nothing else spreads through, so the API stays a fixed, reviewable shape.

Ark renders the semantic control as a visually-hidden native `<input type="checkbox">` inside a `<label>` root; the
styled track (`.switch-control`) and thumb (`.switch-thumb`) are decorative. The thumb is a literal `white`, not a
token, so it reads against the accent-filled track in both themes. The off track is a plain `--color-bg-tertiary` fill
with no outline.

Gotcha for tests and automation: because `aria-label` sits on the input, `document.querySelector('[aria-label="…"]')`
resolves to the INPUT, not the root, and the input has no `data-state` and no `.switch-control` child. Walk up with
`.closest('[data-scope="switch"][data-part="root"]')` before reading state off the track (both image-index E2E specs
do).

**Two ARIA attributes go on that INPUT, and both are ours to set** (`Switch.test.ts` pins them):

- `role="switch"` — Ark ships a bare checkbox, so without it a screen reader announces "checkbox", not "switch, on". The
  role is valid on a checkbox input and takes its state from the native `checked`.
- `aria-label={ariaLabel}` — Ark points the input's `aria-labelledby` at `Switch.Label`, which doesn't exist when the
  caller passes no `children`. A dangling `aria-labelledby` leaves the control with NO accessible name, and `aria-label`
  on the wrapping `<label>` root names the label, not the control it labels. `aria-labelledby` still wins when a visible
  label IS rendered, so setting both is safe. `Checkbox` has the identical trap and the identical fix.

Neither is caught by the axe tier-3 audits (they check that a labelling mechanism is PRESENT, not that it resolves), so
the pinning tests are the only guard. That's the main reason nothing may hand-roll Ark's `Switch` again: a copy starts
life without both attributes and nothing fails.

`SettingSwitch` (`lib/settings/components/`) is the registry-wired wrapper: it resolves the label from the setting
definition, subscribes to external resets, and writes through `setSetting`. Use it for anything registry-backed; use
`Switch` directly in feature code that owns its own state (`DeleteDialog`'s "Delete permanently", `AdvancedSection`'s
auto-rendered booleans, `NotificationsSection`'s go-to-latest toggle, and the per-volume toggles in
`MediaIndexNetworkVolumes`, whose live-apply runs custom IPC rather than a plain `setSetting`).

❌ Don't re-declare `.switch-control` / `.switch-thumb` from a feature component. Svelte's `:global(...)` escapes the
component boundary, so a scoped file redefining the primitive's own class names restyles every switch in the window,
with the winner decided by bundle order rather than by anything visible in either file. A settings section once carried
such a copy (missing `flex-shrink`, `[data-focus]`, and `[data-disabled]`) and nothing flagged it.

Switch vs `Checkbox`: a switch says "this is on/off right now", a checkbox says "this option is selected". See
`docs/design-system.md` § "Checkbox and radio group".

## Slider

Single-thumb slider over Ark's `Slider`, and the only slider in the app: track, range, thumb, and focus ring live in one
place. Props: `value` / `onChange` (plain numbers, not Ark's array), `min` / `max` / `step` / `disabled`, `ariaLabel`,
plus the four decorations every caller wanted separately:

- `ticks: number[]` — marks at those positions, lit on an EXACT value match. There's no cumulative "fill up to here"
  mode: under an accent-filled range it's invisible anyway, and one tick rule beats two.
- `snapTargets: number[]` — magnetic snapping while dragging: within two steps of a target, the thumb lands on it
  exactly. `SettingSlider` feeds it the registry's `sliderStops`, the same array it passes as `ticks`.
- `endLabels: [string, string]` — quiet captions UNDER the two ends ("Faster" / "Smaller"). Under, not flanking: a
  flanking pair eats horizontal room the track needs in a settings row and in the transfer dialog.
- `valueLabel` + `valueLabelPlacement` — the live readout, `trailing` (right of the track, `min-width: 4ch` so the track
  doesn't twitch as the number's width changes) or `above` (over the track's left end, for a named step like "Sometimes
  used").

`ariaValueText` names the value when the raw number means nothing (bucket index → bucket name). `onDoubleClick` fires on
a double-click anywhere on the thumb or track; every caller with a default passes a reset to it. `thumbProps` spreads
onto the thumb, which is where `data-test` hooks ride.

**A pointer drag pins the geometry.** On pointer-down (capture phase, so before Ark moves the value) the wrapper's px
width and the readout's font size go inline until the pointer lets go (`pointerup` / `pointercancel` / `blur` on the
window). Why: the text-size slider changes `--font-scale`, which resized its own `rem` width and readout mid-drag; the
track slid under the cursor, Ark read a new value from the moved track, and the size jumped in a loop (#1603). Pinning
alone isn't enough: the container must right-align the wrapper, since its own width may still change (`SettingRow` does,
as `flex-end`, which overflows to the left when the container shrinks). Nor is the page enough: the settings page's
scale-driven min/max window size made macOS resize the window mid-drag, so `routes/settings/+page.svelte` holds it while
a pointer button is down. Keyboard steps don't pin.

❌ Never render `Slider.HiddenInput`: nothing here posts a form, and a focusable input inside the thumb trips axe's
nested-interactive and unlabeled-input rules. The readout, ticks, and end labels are all `aria-hidden` too, since the
slider already announces its own value and bounds. The `Slider` block of `text-inputs.a11y.test.ts` pins both.

The range fill animates on `--transition-base`, dropped under `prefers-reduced-motion` (WKWebView honors that one).

There is no paired number field. A slider is a coarse choice, so the readout is a label and the value can only be
dragged; a setting that wants an exact typed number uses `NumberInput` instead (Brief mode's column-width limit does).

## NumberInput

Framed numeric field over Ark's `NumberInput`: −/+ steppers around a centered input, with an optional quiet `unit` label
after it. Props: `value` / `onChange` (numbers, not Ark's strings), `min` / `max` / `step` / `disabled`, `ariaLabel`,
`unit`, `size`.

`size: 'compact'` (default `regular`, a text field's height) shrinks the input and steppers to a `--font-size-sm` line
plus a hairline of padding, about 21px against a radio option's 25px row, with a `--radius-md` corner. Use it wherever
the stepper sits inline with a radio option or label text, where the full field towers over the words beside it; every
Settings stepper does (`SettingNumberInput` is always `compact`). `TextInput`'s `size: 'compact'` is the same box, so a
field and a stepper on neighboring rows match. Frame, focus ring, and stepper behavior stay the same.

The component owns two behaviors so no caller has to: it clamps every emitted value into `[min, max]`, and it SWALLOWS
an emptied field (`NaN`) instead of committing it, leaving Ark's `clampValueOnBlur` to restore a real value when focus
leaves. Committing that `NaN` would write a broken number straight into `settings.json`.

The steppers' accessible names come from `ui.numberInput.decrease` / `.increase` ("Decrease {label}"), interpolated with
`ariaLabel`, so a primitive can never ship unlabeled stepper buttons.

`SettingNumberInput` (`lib/settings/components/`) is the registry-wired wrapper and owns the `duration` conversion: the
store stays in milliseconds while the field edits in the setting's `constraints.unit`.

## Ark UI

Uses `@ark-ui/svelte` as the headless component library for complex interactive components (Dialog, Tabs, Select,
Checkbox, Switch, Slider, Radio Group, etc.). Chosen over Bits UI and Melt UI for: 45+ components (vs ~20-25), clean
tree-shaking (1.33 MB unpacked), Zag.js FSM robustness (prevents invalid states), full focus/escape control (disable FSM
defaults with `={false}`, implement custom logic in callbacks), and scoped CSS selectors
(`[data-scope="dialog"][data-part="content"]`) that work with vanilla CSS. Team-maintained by Chakra UI team. Simple
elements like `<Button>` are our own thin wrappers (a button needs no headless library).

## Adding a component-level a11y test (tier 3)

Cmdr runs a three-tier a11y strategy; see `docs/design-system.md` § "Automated contrast checks" and
`apps/desktop/test/e2e-playwright/accessibility.spec.ts` for tiers 1 and 2. Tier 3 runs axe-core against a component
mounted in Vitest/jsdom, covering structural a11y (ARIA, labels, focusable-when-enabled) in milliseconds. Contrast is
tier 1's job; focus traps and Escape-return-focus are tier 2's.

Helper: `#lib/test-a11y` exports `expectNoA11yViolations(container)`. Same axe ruleset as E2E, minus `color-contrast`
and `region` (both misfire in jsdom; see the helper's comments).

- **`label-content-name-mismatch` (WCAG 2.5.3, label in name) runs for real**: the helper hands axe a canvas whose
  glyphs read as text for the audit, since the unit DOM's canvas returns no pixels and the rule's icon-ligature probe
  threw into `incomplete`, passing for free while E2E failed the same markup. A `aria-label` must contain the element's
  visible words in order (axe drops punctuation and parentheticals before comparing).
- **Fixing a mismatch, in order of preference**: name by content (drop the `aria-label`; an `sr-only` span carries any
  purpose the visible text lacks, as `ShortcutChip` and `SuggestedOpsIndicator` do), start the label with the visible
  words ("Undo all 3 batches, 2,500 files renamed in this run"), or paint a glyph face from `data-glyph` (`Chip`'s
  `glyph`). ❗ axe counts `aria-hidden` text that's on screen, so `Button`'s `keyHint` chip is a visible word: a keyed
  `Button` with a letter key takes no `aria-label` at all (the queue rows, the Background button).
- **A known gap opts out per audit**, naming its issue: `expectNoA11yViolations(el, { skipLabelInName: '#450' })`.
  Remove the opt-out with the fix.

Two file layouts satisfy `a11y-coverage`, and both are equally enforced:

- **Colocated**: `ComponentName.a11y.test.ts` next to the component. Right for a primitive with a rich state matrix.
- **Directory-level**: any `*.a11y.test.ts` in the component's own directory that imports the component. Right for a
  directory of many components with one or two states each; `svelte-tests` costs about the same for one test file as for
  91 test bodies (`docs/testing.md` § "What a test actually costs"), so one file per directory is dramatically cheaper
  than one per component. Name it after the directory (`sections.a11y.test.ts`). When one file can't hold the directory
  (mocks that can't be reconciled, or the 800-line `file-length` mark), split by what divides them and say why in each
  file's doc comment: `presentational` vs `stateful` in `lib/indexing/`, `presentational` vs `dialog` in
  `lib/query-ui/`. Never raise the `file-length` allowlist to keep one file.

The check resolves "imports the component" from parsed import statements, so a name in a comment or a `describe()` title
buys nothing, and `SearchSection.svelte` never satisfies `Section.svelte`. A component whose import it can't resolve
reads as a coverage gap.

Template (the colocated shape; a directory-level file is the same with one `describe` block per component):

```ts
import { describe, it } from 'vitest'
import { mount, tick } from 'svelte'
import MyComponent from './MyComponent.svelte'
import { expectNoA11yViolations } from '#lib/test-a11y'

describe('MyComponent a11y', () => {
  it('default state has no a11y violations', async () => {
    const target = document.createElement('div')
    document.body.appendChild(target)
    mount(MyComponent, {
      target,
      props: {/* default props */},
    })
    await tick()
    await expectNoA11yViolations(target)
  })
})
```

Write one test per meaningful state (default, disabled, error, open/closed, etc.). For components that hit Tauri IPC,
mock `#lib/tauri-commands` at the top of the file. Set `CMDR_A11Y_DEBUG=1` to log pass/violation counts per call when
investigating why a test passes silently.

Current coverage: 73 `.a11y.test.ts` files, most of them directory-level, covering dialogs, file explorer panes,
settings components and sections, search, command palette, toasts, crash/licensing/onboarding, and MTP dialogs. Skipped
tests (marked `it.skip` with a `TODO:` + axe rule ID) flag real a11y findings the team hasn't fixed yet. Do NOT remove
those skips without fixing the underlying component. Each skip has a concrete fix noted in the test file.

## Key decisions

**Decision**: Custom `ModalDialog` with manual overlay + drag logic instead of the native `<dialog>` element. **Why**:
Native `<dialog>` doesn't support drag-to-reposition, and its `::backdrop` is not style-customizable enough for the blur
effect. The trade-off is manually managing focus trapping and Escape handling: the overlay `tabindex="-1"` + `focus()`
on mount captures keydowns, and the shared `use:trapFocus` action (§ "Focus trapping") keeps Tab inside. Don't rely on
the mount-focus alone — an overlay-tabindex-only setup leaks Tab to the underlying app.

**Decision**: Dialog registry is a `const` array with `satisfies` (not an `enum` or `Record`). **Why**:
`as const satisfies` gives a union type for `SoftDialogId` that TypeScript can narrow, while also letting the array be
iterated at runtime to register with the Rust MCP backend. An `enum` can't be iterated without extra transformation, and
a `Record` would split the ID from its metadata.

**Decision**: `containerStyle` prop for one-off sizing instead of CSS custom properties or class names. **Why**: The
project's stylelint config blocks custom properties that don't match the `(color|spacing|font)-` prefix convention.
Inline style strings bypass this restriction for layout-only overrides (width, max-width) that don't belong in the
design token system.

**Decision**: Toast content accepts both `string` and `Component<any>` (Svelte component). **Why**: Simple notifications
are strings. Interactive toasts (update restart, AI download) need buttons and state, so they're full Svelte components.
The toast item renders strings as `<span>` and components via `{@const}` + render. No wrapper needed. Every component
toast gets its own id as `toastId` (on top of any `props`), so a body's own buttons close it with
`dismissToast(toastId)`. Only forwarding it when `props` was passed once left four props-less toasts (the "Show in
Finder" and Dock offers among them) with buttons that ran their action again on every click while the toast stayed up;
`ToastItem.test.ts` pins it.

**Decision**: Toast dedup uses an optional `id` key with in-place replacement rather than preventing duplicates.
**Why**: The update toast and AI toast need to update their content as state changes (e.g. download progress) while
keeping the same slot in the stack. Replacing in place avoids the visual flicker of remove-then-add. A replace takes the
new content, level, dismissal, timeout, `props`, close tooltip, and `onDismiss` (each reset when the re-add omits it)
and keeps the first raise's `originPane`, so a re-fired toast shows its new values (the low-disk toast re-raises per
volume with fresh byte counts) and can change how it leaves (a drag-out's persistent in-progress toast finishes as a
transient completion toast). `ToastItem` restarts the transient clock on every re-raise, keyed off the re-stamped
`postedAt`, and a toast re-raised under the pointer still waits for the pointer to leave.

## Key gotchas

- The Svelte 5 snippet named `title` shadows any prop also named `title`. In `AlertDialog` this is handled by
  destructuring as `title: dialogTitle`.
- `containerStyle` exists because stylelint blocks non-standard CSS custom properties (any not matching
  `(color|spacing|font)-` prefix). Use it for one-off sizing instead of CSS vars.
- `blur` prop applies `backdrop-filter` which triggers GPU compositing; use sparingly.
- The overlay starts at `inset: var(--titlebar-height) 0 0 0`, **not** `inset: 0`, so the scrim never covers the macOS
  overlay title bar — the OS window-drag region stays live while a dialog is open. Any new full-window backdrop (a
  bespoke overlay outside `ModalDialog`, like the command palette or query dialog) must do the same. `--titlebar-height`
  is per-window (29px default in `app.css`; the viewer overrides it to its taller toolbar via a `display: contents`
  wrapper in `viewer/+layout.svelte`).
- When the toast stack is full (5 toasts) and all are persistent, new toasts are silently dropped. This is intentional:
  persistent toasts represent important state (update ready, AI installing) and should not be evicted by transient
  feedback.

## Dependencies

- `#lib/tauri-commands`: `notifyDialogOpened`, `notifyDialogClosed`
- `apps/desktop/src/app.css`: all CSS variables used here must be defined there

## i18n

User-facing copy in these primitives lives in the `ui.*` catalog (`#lib/intl/messages/en/ui.json`), resolved through
`tString()` / `<Trans>`; `cmdr/no-raw-user-facing-string` is enforced on `lib/ui/`. Defaulted copy props (`AlertDialog`
`buttonText`, `Select` `placeholder`, `Popover` `ariaLabel`, `Combobox` `emptyText`) keep the prop optional and fall
back to the catalog value via a `$derived`, so a consumer can still override. `LoadingIcon`'s cancel hint is a `<Trans>`
with an empty `<key></key>` tag: the snippet renders `<ShortcutChip key="Esc" />` and ignores (renders) its children.
Runtime + key rules: [`#lib/intl/CLAUDE.md`](../intl/CLAUDE.md).
