# Browser demo: details

## What it is

A playable demo on getcmdr.com/demo: the real Svelte frontend on a mocked backend, so a visitor tries the keyboard flow
without installing anything. Issue #302 holds the research and David's decisions (option (b): the real listing engine in
WASM; lives at `/demo`; phones get the same page; a placeholder shortcut map until David reworks it; a later
landing-page embed in an iframe, loaded on click).

Every IPC call goes through `invoke()` from `@tauri-apps/api/core`, which talks to `window.__TAURI_INTERNALS__`. The
demo replaces that object (Tauri's own `mockIPC` and `mockWindows`, without their event emulation), and nothing in the
app knows it runs in a browser.

## Isolation

- The app-side footprint is exactly: the first import in `hooks.client.ts`, the `__CMDR_DEMO_BUILD__` define plus the
  two aliases and the demo `fs.allow` in `vite.config.js`, the global in `app.d.ts`, and `vitest.config.ts`'s `false`
  for the flag plus the same `boot-absent.ts` alias (so a test importing `hooks.client.ts` loads no demo module).
- Why no `if (demo)` branches: a branch makes the demo stop showing the app it advertises, and every one is upkeep on
  the app side. Everything the demo needs goes through a seam the app already has: an IPC answer, a store seed (the
  shortcut map, onboarding done), a typed refusal.
- Enforced by `cmdr/demo-isolation` (`apps/desktop/eslint-plugins/demo-isolation.js`): outside `src/lib/demo/`, no
  `__CMDR_DEMO_BUILD__` (except its declaration in `app.d.ts`) and no import of `#lib/demo` or a relative `lib/demo/`
  path (except `hooks.client.ts`'s import of the boot module). It has no opt-out on purpose.

## Boot order

- `hooks.client.ts` imports `#lib/demo/boot.js` as its FIRST import, so ESM evaluates it before any other app module.
  `invoke` reads the internals at call time, so the mock only has to exist before the first call.
- `boot.ts` installs itself at module evaluation behind `if (__CMDR_DEMO_BUILD__)`, so a test that imports it directly
  (not through the aliased `#lib/demo/boot.js`) doesn't install the mock.
- Decision: a static import, never `if (__CMDR_DEMO_BUILD__) await import(...)`. The app bans top-level `await`
  (`no-restricted-syntax`) because WebKit can run an importer before an awaiting module finishes, which would let app
  modules call `invoke` before the mock exists. The demo runs in Safari too.

## Keeping the demo out of the app

- `vite.config.js` aliases exactly `#lib/demo/boot.js` to `boot-absent.ts` (an empty module) in every build without
  `CMDR_DEMO_BUILD=1`, the dev server included.
- Why the alias and not just the guard: with the guard alone, Rolldown dropped `installDemoBackend` but kept
  module-level data the demo modules compute (the whole demo file tree was in a normal `build/`'s `app.*.js`, verified
  on Vite 8.3.5 / Rolldown, 2026-11-04, by grepping `build/` for `/Users/you`). The alias keeps every demo module out of
  the graph whatever it computes.
- Verify after touching the boot path: `pnpm build` in `apps/desktop`, then grep `build/` for `__cmdrDemo` and
  `/Users/you`. Both must be absent.

## Backend and webviews

Tauri's model is one Rust process and many webviews: every window's `invoke` reaches the same state, and `emit` reaches
every window. The demo keeps that shape, so secondary windows share its state, as on desktop.

- `backend.ts` (`createDemoBackend`): the answer tables, the in-memory stores (`plugins.ts`), the WASM engine, and the
  event fan-out. Exactly one per page, in the top frame, exposed as `window.__cmdrDemoBackend`.
- `webview.ts` (`installWebview(backend, label)`): one frame's `__TAURI_INTERNALS__`. It answers what belongs to its own
  window (`plugin:window|inner_size`, focus, title, size limits) from its own `window`, keeps its own event listeners,
  and forwards everything else to the backend.
- Events: `plugin:event|listen` / `unlisten` stay in the webview (the listener's callback lives in that frame);
  `plugin:event|emit` and `emit_to` go to the backend, which hands them to every attached webview. A webview delivers to
  each listener whose target the event reaches (`emit` reaches all; `emit_to(label)` reaches `Any` listeners and that
  label's), with `{ event, id, payload }`, as Tauri does. Why not the mocks' `shouldMockEvents`: it keeps listeners per
  frame with no way to reach another frame, and has no `emit_to`.
- The wire is JSON both ways (`overTheWire`): no object is shared between the app and the backend, so the app mutating
  an answer (a store value, a listing row) can't change the backend's state, as with Tauri's serialization.
- `boot.ts` picks the role: a frame whose parent holds `__cmdrDemoBackend` is a secondary window and installs only a
  webview, labeled by its `window.name`; any other frame (top, or framed by a page without a backend, or by a
  cross-origin page, where reading the parent throws) creates the backend and installs the `main` webview.
- A window-plugin question about ANOTHER window (main asking for Settings' size) carries that window's `label`, so the
  webview forwards it to the backend instead of answering for itself.

## Channels

A Tauri `Channel` argument (the About card's `onEvent`) crosses the wire as `__CHANNEL__:<id>`, a callback in the frame
that made it, so two frames can hold the same id. `channels.ts` makes it page-wide:

- The webview tags every channel in an outgoing payload with its label (`__CHANNEL__:<label>:<id>`, `tagChannels`).
- An engine sends each message back as a `demo://channel` notice (`{ channel, message }`, then
  `{ channel, end: true }`). The backend hands it to the webview of that label (`DemoWebview.deliverChannel`), which
  runs the callback as Tauri's IPC does: `{ message, index }` numbered per channel from zero, then
  `{ end: true, index }`, so the `Channel` delivers in order and unregisters itself. A frame gone since hears nothing,
  as with Tauri.
- Notices ride the engine's events, a task late and in order (§ The listing seam).
- Today's one user is "Tell me about this" (`crates/cmdr-demo/DETAILS.md` § Tell me about this): the card's identity and
  Kind rows from the in-memory volume, no verdict. Pinned by `channels.test.ts`, `webview.test.ts`, and the website
  suite's About cell.

## Secondary windows

- `windows.ts` (`createWindowHost`, owned by the backend) answers the app's window plumbing:
  `plugin:webview|create_webview_window` opens an in-page panel (a same-origin `<iframe name="<label>">` of the route
  under the demo's base, with the window's OS buttons: § Window buttons), and `get_all_windows`, `close`, `destroy`,
  `set_focus`, `set_effects`, `start_dragging`, `internal_toggle_maximize`, plus Cmdr's `close_child_window` and
  `raise_child_window`, work against those panels. Opening one that's already open raises it, through the app's own
  `getByLabel` + `raiseChildWindow` path.
- `settings`, `shortcuts`, `queue`, and every `viewer-*` label open (`isOpenable`; the viewer's labels are
  `viewer-<timestamp>`, several at once). The queue runs on the write engine's commands and events (`list_operations`,
  `operations-changed`, pause, resume, cancel, reorder, the tree view). Every other label (`debug`) gets Tauri's
  refusal: the creation promise rejects with a string, which reaches the opener as `tauri://error`, so the app's own
  failure handling runs and no panel appears.
- The viewer runs on the WASM engine's viewer (`crates/cmdr-demo/src/viewer.rs`), so the route is unmodified: its
  commands route to the engine like the listing's, its native-menu plumbing (`viewer_set_word_wrap`,
  `viewer_set_search_input_focused`, `viewer_set_history_state`) is silent, and a closing panel calls the engine's
  `closeViewerWindow` (the app's window-destroyed hook), freeing its sessions and media tokens. An engine event with a
  target (`viewer-media-load`) reaches that window only. The engine's `demo://open-url` notice goes through the same
  `openInBrowserTab` as every other link (§ Links); `demo://media-token-dropped` never reaches a listener.
- Verified in headless Chromium (2026-11-04, local `build:demo`): F3 on `notes.md` renders its Markdown; text mode, ⌘F
  search with its match count, hex, and a 38 MB generated `Cmdr.dmg` in streaming text all work, and Esc closes the
  panel, with `__cmdrDemo.unanswered` empty throughout.
- Keys: Esc is the window's own (Settings calls `close_child_window`); ⌘W is the native menu's Close Window, which the
  browser keeps for its tab, so the panel takes ⌃W, the demo's browser-safe stand-in for ⌘W (`browser-shortcuts.ts`).
- Focus: a native window keeps its focused element while another window is key, but a page has one focus, so the host
  remembers what had focus in the main window when a panel took it and puts it back when the last panel closes. It also
  sends `tauri://focus` / `tauri://blur` / `tauri://destroyed` to the windows involved, as Tauri does.
- Look: plain app tokens (`--color-bg-primary`, `--radius-window`, `--shadow-lg`, `--z-modal`), injected once as a
  `<style>` under `.cmdr-demo-window`. Decision: for a Mac visitor, no title bar of the demo's own (a Windows or Linux
  visitor's panels get their OS's: § Window buttons). Every Cmdr Mac window is an overlay window with a hidden title, so
  the panel is the page edge to edge, its lights over the page where its `trafficLightPosition` puts them (§ Traffic
  lights), and the page's own drag strip (`data-tauri-drag-region`) moves it. Why: a demo bar pushed the page down and
  put the lights in a spot no real window has (David saw them oversized in Settings). The strip works because
  `drag-regions.ts` ports Tauri's injected `drag.js` into every frame: a press there sends `start_dragging` (plus the
  press's screen position, which a page needs), and a double click released in place sends `internal_toggle_maximize`,
  the panel's zoom. The panel follows the mouse in screen coordinates, listening in both its frame and the page, since a
  held button's moves can stay with the frame. It opens centered, sized to the window's width and height clamped to the
  viewport (fits at 960×600), and can't be dragged past an edge. Opening, dragging, and zoom all keep it under the menu
  bar (`--cmdr-demo-window-top`), as macOS keeps windows under its own.
- Verified in headless Chromium (2026-11-04): ⌘, opens Settings; Esc, ⌃W, and the red light close it, and the cursor
  keys move the main pane's cursor right after; dragging moves and clamps it; a "Size colors" change in Settings
  recolors the main window's sizes through the fan-out. Keyboard shortcuts opens from the command palette, closes with
  Esc, and its "Edit shortcuts" link opens Settings at that section as a second panel (a child window opening another
  through the shared backend).
- The production CSP (`apps/website/nginx-demo-security-headers.conf`) needs `frame-src 'self'` for the panels: any
  stricter `frame-src` blocks their iframes. It also needs `blob:` there for a PDF (§ Viewer media).
- Known gap: clicking the main window while a panel is open moves DOM focus there but sends no `tauri://focus` /
  `tauri://blur`, and the panel stays on top (on desktop, main would become key and come forward). Fixing it means
  listening for `focusin` outside the panels and lowering them; nothing in the app reacts badly to the missing events
  today.

## Viewer media

- A picture or PDF opens in the viewer's media mode (0) only when the engine's sniff sees its real bytes; on the
  generated filler it opens as text, with modes 1–3 alone. The bytes come from `demo-contents.ts`, which `fetch`es each
  asset by its Vite URL.
- Gotcha: Vite inlines an asset under 4 KB as a `data:` URL, and the demo's CSP (`connect-src 'self'`) refuses to fetch
  one, so the 583-byte sample PDF silently fell back to filler. Every media import is `?url&no-inline`, pinned by
  `demo-contents.test.ts` (vitest never inlines, so it reads the imports' queries).
- The page hands the engine's bytes to `<embed>` as a `blob:` URL (`backend.ts`'s `mediaUrl`), so the browser's own PDF
  viewer draws it. Chrome's viewer needs `blob:` in `frame-src` besides `object-src`; Firefox's pdf.js needs only
  `object-src`.
- Verified against `pnpm build:demo` served with the production CSP (2026-11-05): F3 on `Documents/Annual report.pdf`
  offers PDF (0) and renders the page in Chrome 156 and Firefox 157 (Playwright's, with `pdfjs.disabled` off: it ships
  pdf.js disabled); headless Chromium has no PDF viewer, so it shows "Couldn't load plugin" there.

## Light and dark

- On desktop, `setTheme` (`plugin:app|set_app_theme`, `settings-applier.ts`'s `applyTheme`) sets the window's appearance
  and WebKit's `prefers-color-scheme` follows, so every `@media` rule and `matchMedia` query switches. A page can't set
  `prefers-color-scheme`, so the backend keeps the theme and pins it in every webview (`DemoWebview.setTheme`, also on
  attach, so a panel opened later starts on it), and `color-scheme.ts` pins the query in that frame: each `@media` rule
  naming the feature gets an always-true or always-false condition instead (new stylesheets too, through a
  `MutationObserver`), `matchMedia` answers scheme queries with a list that fires `change` on a flip, and `:root` gets
  `color-scheme`. System (`null`) puts the rules back, so the browser follows the OS live.
- Verified in headless Chromium against `pnpm build:demo` (2026-11-05): Dark and Light from Settings repaint the main
  window, the Settings panel, the menu bar, and the lights; System with the OS flipped to dark follows it.

## Platform

- On desktop, a backend init script defines `window.__CMDR_PLATFORM__` in every webview before any app module runs
  (`apps/desktop/src/lib/platform/DETAILS.md`). `webview.ts` stands in for it per frame through `platform.ts`, which
  defines the same read-only global, so the main window and every panel read one answer.
- Decision: the visitor's own OS, from the user agent (Mac → `macos`, Windows → `windows`, anything else → `linux`), not
  a fixed `macos`. Why: the platform picks the shortcut modifiers, and they have to match the keyboard under the
  visitor's hands; ⌘ on a PC keyboard is the Windows key, which the browser and the OS keep. The demo is the one place
  that reads the user agent for this: a page has no other signal, and app code never does.
- Capabilities follow the platform (`visitorCapabilities`): a Mac visitor gets the Mac app's, everyone else none, as the
  desktop answers for Windows and Linux. No `appMenu` off macOS: their bar is their own OS's, whose File menu ends with
  Quit, so Quit is a palette command too, as on their desktop. A page can't quit its tab, so the bar's Quit (Exit) draws
  greyed, as a Mac visitor's does, and the palette's answers `quit_app` with the `ui.demoDesktopOnly.quit` toast.
  - Decision: no `overlayTitleBar` off macOS. Why: the desktop app keeps the OS's own decorations on Windows and Linux
    (no `titleBarStyle` outside `tauri.macos.conf.json`), so its pages draw no title line, and the demo draws the OS's
    title bar ABOVE each page (§ Window buttons) instead of buttons over it. Regression anchor: while the demo drew
    macOS lights over every visitor's windows, a page without the capability started its toolbar under them, and the
    lights took the queue's "Pause all" clicks (the website suite's queue cell caught it, 2026-11-13).
- Conventions follow the platform too (`visitorConventions`): the desktop's own row for the visitor's OS, menu model
  included (task 63 step 11 of `docs/specs/windows-port-plan.md`), and the desktop-neutral Linux row for a Linux visitor
  (a page can't tell GNOME from KDE). So a Mac visitor gets `systemMenuBar` (the macOS bar), a Windows or Linux one
  `windowMenuBar` (D5's in-window bar).
  - Decision: `contextMenus: 'native'` is pinned for everyone. Why: the demo answers each `show_*` popup itself
    (`context-menu.ts`) and has no `open_context_menu_in_page`, so Windows' `inPage` row opened no right-click menu at
    all for a Windows visitor (caught in review of #1264; `platform.test.ts` and the website suite's right-click spec
    pin it). It follows the visitor once the demo answers the in-page lane.
- The look follows the platform with no pin: `getLook()` is the copy platform, the visitor's OS, so `data-look` keys the
  menu tokens (`app-menu.css`) and the control tokens (`app-controls*.css`) to it. A Windows visitor's bar, menus,
  buttons, fields, and dialogs wear Windows 11's (the 40 px bar included: `--cmdr-demo-window-top` reads the look's own
  `--spacing-menu-bar-height`, plus the main window's title bar above it off macOS, so the window, the status corner,
  and the toasts start under whichever chrome is there).
- The main volume wears the name the desktop gives it on the visitor's OS (`volumes.ts`'s `MAIN_VOLUME`):
  `Macintosh HD`, `C:` (an unlabeled system drive, as `WindowsDrive::display_name` reads it), or `Root` (Linux's
  `get_main_volume` row), with its file system. The engine's tree takes the same name for a transfer's summary
  (`listing.ts`). Paths stay POSIX for every visitor; what Windows paths would take is in
  `docs/specs/windows-port-plan.md` task 63 step 11.
- The website's full demo suite runs once per visitor OS (`apps/website/playwright.config.ts`: `demo` is a Windows
  visitor, `demo-mac` a Mac one, `demo-linux` a Linux one), since keys, copy, and chrome differ between them.

## The menu bar

- **What**: a strip at the top of the page (`menu-bar.svelte.ts`, first in `<body>`, so the app's flex column starts
  under it) that draws the visitor's own OS's menu bar, as the desktop builds it there, and sends what its items send:
  the macOS bar for a Mac visitor, D5's in-window bar for a Windows or Linux one. It's the app's own in-page bar
  (`#lib/ui/MenuBar.svelte`, the one Windows and Linux draw; `lib/ui/DETAILS.md` § Command menus) in the flavor the
  visitor's `menuModel` picks (`mac` or `desktop`), mounted with `DEMO_MENU_CLASS` for a Mac visitor only
  (`demoMenuClass()`), so the demo holds no menu drawing or key handling of its own. It sets `--cmdr-demo-window-top` on
  `:root` to `var(--spacing-menu-bar-height)` (30 px on the Mac look, 40 on Windows'), for the demo chrome that sits on
  the main window. The app's status corner and top toast stack sit against the page's top edge (the window's, on the
  desktop), so `menu-bar-style.ts` moves both down by it; without that the bar covers the copy's progress chip and eats
  its click (the website spec's queue cell caught it).
- **Decision**: the bar is the desktop's own, through WASM. `crates/cmdr-menu` holds the bar as data and the enabled
  fold; `cmdr-demo`'s `DemoMenuBar` stores the menu-state pushes the app already sends the native menu
  (`activate_window_menu`, `set_commands_refused_over_dialog`, `update_menu_accelerator`, `update_sort_menu`,
  `update_view_mode_menu`, `sync_menu_show_hidden`, the live labels) and answers the bar and a click from them, built
  for the visitor's OS (`new DemoMenuBar(platform)`, `crates/cmdr-demo/DETAILS.md` § The JS API). **Why**: a TS copy of
  the bar would drift on the first new item, and a click that sent anything other than the native event would need its
  own handler in the app.
- **Words**: each row's catalog key through `getMessage`, its `{token}`s replaced literally, as the desktop's
  `menu_t_with` does. The Mac app menu's title is the literal `Cmdr`.
- **Live**: the engine calls `onChange` after every push and bar click (`menu-engine.ts`), the demo's
  `menu-bar-changed`, and the bar re-reads `bar()` into its `$state` (the file is `.svelte.ts` for it); an open menu
  redraws in place.
- **Language**: the strip redraws the moment the top frame's language lands: the component resolves each label through
  `getMessage` in its markup, which reads the catalog's locale-version rune, as `followWindowTitle` keeps a native title
  in step. Decision: not on the `set_ui_language` push the desktop's menu rebuilds on. Why: Rust reads its own catalog
  synchronously, but the push reaches the demo before the webview's new catalog chunk loads, so a redraw on it would
  draw the old words.
- **Shortcuts**: the spec's accelerators in the visitor's OS's spelling (a Mac's glyphs, `Ctrl+T` elsewhere), or the
  pushed rebind, so the browser-safe map (`browser-shortcuts.ts`) shows: a Mac visitor's Tab > New tab reads ⌃T, and a
  Windows visitor's New tab shows no key, since Chromium keeps `Ctrl+T`. A menu item with a host default (a fixed-key
  command's seed) reaches the bar the same way: the store pushes it at load.
- **Clicks**: `execute-command`, `settings-changed`, `view-mode-changed`, and `menu-sort` go to the main window, as
  `handle_menu_event`'s `emit_to("main")`. With a panel in front, Close tab closes it and an edit goes to its frame
  (`document.execCommand`, best effort: browsers refuse a scripted paste).
- **Keys**: the component's, in the visitor's flavor. On a Mac, ⌃F2 focuses the bar (macOS's own shortcut for it), the
  bar stays usable while a dialog is up, as macOS's does, and OS rows (Services, Hide, Quit, Undo, Minimize) draw
  greyed. Elsewhere a lone Alt or F10 focuses it, Alt plus a title's underlined letter opens a menu, and a modal surface
  makes it inert, as Windows' in-window bar is. Then ←/→, ↑/↓, Enter, Space, Home/End, and Esc walk it; every key the
  bar or an open menu has is kept from the app. A greyed row never picks.
- **Look**: a Windows visitor's is `app-menu.css`'s Windows 11 tokens as they are (`data-look`, § Platform); a Linux
  visitor's the neutral `:root` one. A Mac visitor's is those tokens set to macOS 27's values on `DEMO_MENU_CLASS`
  (`menu-bar-style.ts`), from the app's glass tokens (`app.css` § Frosted-glass material), sized against macOS 27's bar
  and an open menu, plus the bold app title and the bar's own hairline and stacking. A draft David reviews.
- Verified in headless Chromium against `pnpm build:demo` (2026-11-04): View > Show hidden files lists `.zshrc` and the
  check follows; View > Command palette opens it; Go > Home runs; View > Sort by > Size checks Size once the sort lands;
  Tab > New tab adds a tab and reads ⌃T; Cmdr > Settings opens its panel, File's items grey while it's in front, and Tab
  > Close tab closes it; the keyboard path from ⌃F2 reaches the palette; nothing lands in `unanswered`.

## Right-click menus

- **What**: the native popups the app opens (`show_file_context_menu`, the breadcrumb's, a tab's, the date header's Sort
  by, the function key bar's, the viewer's text, a queue row's, a Servers row's), drawn in the visitor's OS's rows and
  look (`context-menu.ts`: macOS 27's for a Mac visitor, Windows 11's in-page ones for a Windows visitor, as D5 has them
  there) on the app's own in-page context menu (`#lib/ui/ContextMenu.svelte`, the flavor the bar has) with the bar's
  look and keys. The app already cancels the browser's own menu (`#lib/context-menu-ownership.ts`), so a right-click
  reaches the same `show_*` command it does on desktop.
- **Decision**: the rows are the desktop's own, through WASM. `crates/cmdr-menu`'s `context` holds every popup's rows
  and what a pick asks for; `cmdr-demo`'s `context_menu.rs` answers each `show_*` command with them and stashes what the
  menu went up over, as `commands/menu.rs` stashes it in `MenuState` (`crates/cmdr-demo/DETAILS.md` § The JS API).
  **Why**: the same as the bar's; a TS copy drifts on the first new item, and a pick that sent anything but the native
  event would need its own handler in the app.
- **Routing**: the backend asks `menu.opensPopup(cmd)` before the menu-state pushes. Each webview passes its label and
  where its pointer last went down (`InvokeOrigin`, tracked in `webview.ts`), so the backend draws the menu in the TOP
  frame at the pointer, offset by the panel's iframe for a secondary window, or at the `anchor` the app names for a
  keyboard-opened menu (which then starts on its first enabled row). Top frame on purpose: a native popup isn't clipped
  to its window, and one renderer serves every window. The command answers `null` once the menu is up, as the native one
  returns while its menu tracks.
- **Picks**: `menu.contextClick(id)`, then `menu-click.ts` sends it: an event to `main`, `queue`, or the viewer the menu
  went up over, or the `add_favorite` command (the desktop calls it directly, for its add gate). A row the last popup
  didn't offer enabled does nothing, in the engine as in the page.
- **Left out**: every OS-filled group (Open with, Share, the tag colors, the provider's actions, Services): a browser
  has no OS to ask. The image-search group stays hidden (no media index).
- **Keys**: ↑/↓, Home/End, → into a submenu, ← or Esc out, Esc closes, Enter / Space pick, Tab closes (off the Mac, a
  row's underlined letter picks it too); every key is kept from the app while the menu is up. The header line is
  `aria-hidden`, never a stop, and names the menu for a screen reader (`aria-label`). A click outside, the page losing
  focus, or a resize closes it.
- **Shared with the bar**: the component, `menu-click.ts` (performing a pick), and `menu-bar-style.ts`'s look, injected
  once per document.
- Verified in headless Chromium against `pnpm build:demo` (2026-11-04): right-clicking `Documents` draws the folder menu
  named by its header, with the live shortcuts (F5, ⌥⌘C) and no OS-filled group; ↓ lands on Selection, hovering it opens
  the submenu beside it, and Selection > Select all selects the whole pane; no page error.

## Window buttons

Each window's OS buttons are the visitor's OS's: a Mac visitor's are the traffic lights (§ Traffic lights), anyone
else's a title bar (`title-bar.ts`). `windows.ts` picks one per window from the visitor's platform
(`createWindowHost(emit, onClosed, platform)`), behind one `WindowButtons` shape (`root`, `setActive`, `setZoomGlyph`),
so key-window tracking and zoom don't care which.

- **Windows and Linux**: the desktop app keeps the OS's own decorations there, so a window is the OS's title bar (its
  title, minimize, maximize, close) with the page under it, and the main window's in-window menu bar under that. The
  demo draws that bar: first in the page's column for the main window (`order: -1`, so it stays above the menu bar
  whatever mounts first, and over a modal's backdrop, as the caption sits outside the client area a dialog dims), and
  first in each panel. It sets `--cmdr-demo-title-bar-height`, which `menu-bar.svelte.ts` adds to
  `--cmdr-demo-window-top`; `windows.ts`'s `desktopTop` measures that `calc()`.
- **Looks** (a draft David reviews): Windows 11's caption (32 px, the title at the left in 12 px, 46 × 32 px buttons, a
  tinted hover, close's red `#c42b1c` with a white glyph, dimmed when inactive); a desktop-neutral Linux bar (37 px, the
  title centered in bold, three 24 px round buttons on the right), since a page can't tell GNOME from KDE. Dark mode
  through `@media (prefers-color-scheme: dark)`, which `color-scheme.ts` pins per frame.
- **What each does**: a panel's close closes it, maximize is the panel's zoom (filling the desktop under the main
  window's chrome, and back; the glyph and label turn to Restore), a press on the bar moves it, and a double click
  maximizes it. The main window's maximize is the browser's full screen; its minimize and close stay inert, and every
  panel's minimize too (no taskbar to restore from). Labels: `menu.window.minimize` (the traffic lights' word),
  `ui.demoWindow.maximize`, `ui.demoWindow.restore`, `ui.modalDialog.close`. No Tab stops, as on both OSes.
- The main window's title is `tauri.conf.json`'s, a panel's the `title` its opener sends.

## Traffic lights

On desktop the OS draws the close, minimize, and zoom buttons over each window's overlay title bar, at the
`trafficLightPosition` the app gives that window, and the app only leaves them room. In a browser nothing draws them, so
`traffic-lights.ts` does for a Mac visitor, from the demo's own DOM: the main window's as a fixed group at its top-left,
each panel's absolutely placed over its frame (`windows.ts`).

- Placement has one source, the app's own numbers: the main window's `trafficLightPosition` is read from
  `tauri.macos.conf.json` (imported), and a panel's from the `create_webview_window` options its opener sends (Settings
  (20, 29), Keyboard shortcuts (14, 18), viewer and queue (9, 17), as `LogicalPosition` serializes, `{ x, y }`).
  `lightsInset` turns one into the close button's corner: `x` as is, `y - 9` for the top (tao grows the title-bar
  container to the button's frame plus `y`, and AppKit pins the button to the container's bottom).
- Measured, not guessed (macOS 27.0.1, Cmdr 0.59.0, 2026-11-04): `screencapture -l` of the running app's windows at 2x,
  the lights' edges found by a pixel scan: main and viewer (9, 17) draw at (9, 8), Settings (20, 29) at (20, 20). Every
  window's lights are the same size, so the only per-window difference is the inset: 14 px each, on a 23 px pitch (9 px
  gaps). AppKit also rendered a standard window's buttons offscreen at 2x in light and dark, key and inactive, hovered
  and not (a Swift script swizzling the key-appearance and mouse-in-group getters, then `cacheDisplay`); the fills,
  rims, glows, and glyph shapes and colors in `STYLE` are sampled from those renders.
- Verified against `pnpm build:demo` in headless Chromium at 1x and 2x (2026-11-04): main (9, 8), Settings (20, 20),
  Keyboard shortcuts (14, 9), each 14 px on a 23 px pitch, measured from the panel's outer edge (its hairline is an
  overlay, so it doesn't push the page or the lights in); Settings' own drag strip moves its panel.
- Light: a vertical fill that brightens toward the bottom, a dark rim strongest at the sides, a soft tinted glow below.
  Dark: a bright rim at the top and bottom and a bloom near the bottom, no glow. Inactive: light grey or dark grey with
  the matching rim. Hovering the group lights all three and shows every glyph, even on an inactive window, as macOS
  does.
- Glyphs: × and −; zoom shows full-screen arrows (inward ones while full screen, or while a panel is zoomed), as every
  Cmdr window is resizable and so full-screen capable, and Settings' real green light shows them.
- Active state: lit for the key window while the page has focus (`document.hasFocus()`, read a task after `focus` /
  `blur`, since focus moving into a panel's iframe blurs the top window), grey otherwise. The window host tracks the key
  window as it raises and closes panels.
- What each does. Main: zoom toggles the browser's full screen (inert where the page can't, as in a frame without
  `allow="fullscreen"`). The app's own window calls reach the same place: `webview.ts` answers `is_fullscreen` and
  `set_fullscreen` with the browser's full screen (`browser-full-screen.ts`), so a Mac visitor's Toggle full screen and
  Escape's exit work with no demo awareness in the app and no Tauri window call; close and minimize stay inert
  (`aria-disabled`), since a page can't close or hide its tab. Panel: close closes the window; zoom fills the desktop
  under the menu bar (capped at the window's `maxWidth`) and back; minimize stays inert, as there's no Dock to restore
  from. Labels reuse `ui.modalDialog.close`, `menu.window.minimize`, and `menu.window.zoom`. The lights aren't Tab stops
  and never take focus, as on macOS.
- The main lights sit under the menu bar: their `top` adds `--cmdr-demo-window-top`, which `menu-bar.svelte.ts` sets.

## Framed by another page

The landing page may embed the demo in an iframe. Nothing may assume a full browser window: sizes come from the frame's
own `window.innerWidth` / `innerHeight`, focus from `document.hasFocus()`, and the backend lookup on `window.parent` is
guarded (a cross-origin parent throws). Checked at 960×600 and framed by another origin (headless Chromium, 2026-11-04).
Testing an embed locally: Chrome's local-network checks block a public-looking page (a Playwright `route.fulfill`
origin) from framing `localhost`; serve the parent page from a real loopback server.

## Build and serve

- `pnpm build:demo` (in `apps/desktop`, or at the repo root, which runs this one): `pnpm -w build:demo-wasm` (the engine
  into `crates/cmdr-demo/pkg/`, gitignored), then `CMDR_DEMO_BUILD=1 vite build` with SvelteKit `paths.base = '/demo'`,
  output in `apps/desktop/build-demo/` (gitignored; eslint and oxfmt skip it). Never into `build/`: Tauri embeds that
  dir, and the adapter wipes its output dir on every build.
- `pnpm dev:demo`: the same engine build, then the dev server under `/demo/`. Pass `CMDR_VITE_PORT` for a port other
  than 1420. The first load after a config change can sit on the spinner while Vite re-optimizes dependencies; reload.
- `virtual:cmdr-demo` is an alias (demo builds only) to the engine's JS glue; `demo-wasm.d.ts` types the subset
  `listing.ts` uses, so the typecheck passes without the generated package. `server.fs.allow` gets the `pkg/` dir, since
  SvelteKit's allow list doesn't reach `crates/` and the glue fetches its `.wasm` from there.
- The static host needs an SPA fallback to `index.html` for paths under `/demo/`, as adapter-static's `fallback`
  assumes.
- Hosting on getcmdr.com, the demo's CSP, and the Playwright smoke (`apps/website/e2e/demo-smoke.spec.ts`: boots without
  a page error, is indexable, lists the home folder): `apps/website/DETAILS.md` § Browser demo. The CSP blocks
  off-origin fetches, `eval` / `new Function`, and inline scripts added after the build, though the smoke's server sends
  no CSP.

## Tests

- One colocated `*.test.ts` per module. They pin what breaks the demo silently: the tree's parents and its 1,200 photos
  (the engine refuses a bad tree at boot), the sample files' rules (§ The sample home folder), the browser-safe map
  (real command ids, the canonical combo vocabulary, no clash in an overlapping scope, no browser-reserved combo left),
  every bindings command answered or left out with a reason (`coverage.test.ts`), every raw `invoke` and Tauri API the
  app sources use the same (`ipc-calls.test.ts`), no TS answer for an engine command (`engine-commands.test.ts`), the
  backend's routing order (TS tables, then `handles()`, then `unanswered`), the webview's JSON wire and event targets,
  the window panels' open/close/raise/refuse/zoom, the traffic lights' actions and key-window state, the Cmdr gold seed,
  and the boot role pick. The lights' look is QA'd against AppKit's renders in a real browser (§ Traffic lights).
- vitest aliases `#lib/demo/boot.js` to `boot-absent.ts`, `$app/paths` to `apps/desktop/src/test-app-paths-shim.ts`, and
  `virtual:cmdr-demo` to `apps/desktop/src/test-demo-wasm-shim.ts`; `listing.test.ts` mocks the last with a fake engine.
  `test-setup.ts` stubs `@tauri-apps/api/event` app-wide, so `webview.test.ts` unmocks it to test the real one.
- The real `.wasm` and the iframes' pages loading are covered outside vitest: `desktop-rust-demo-wasm` runs the engine's
  smoke, `apps/website/e2e/demo-smoke.spec.ts` boots the built demo (`demo.spec.ts` drives the rest, against a demo of
  the same sources: `apps/website/DETAILS.md` § Browser demo), and the headless QA above.

## Answering a command

**Every bindings command is accounted for** (`coverage.ts`): answered by a TS table, an engine's list
(`engine-command-names.ts`, which `crates/cmdr-demo/src/engine_command_names_test.rs` holds equal to the crate's own
lists), or a page host (`WINDOW_HOST_COMMANDS`, `DRAG_COMMANDS`), or left out in `notInDemo` with the reason a browser
can't. `notInDemo satisfies Record<Unanswered, string>`, so a new command in none of them fails `svelte-check`, and
`coverage.test.ts` fails in `svelte-tests-related` (it imports `bindings.ts` at runtime, so a bindings change reaches
it). Why: a pane-boot command (`live_volume_path`) once shipped unanswered, the app read the rejection as "not ready",
and every pane said "didn't respond in time"; only the nightly demo suite would have caught it. A `notInDemo` command
takes the unanswered path quietly.

**Every call outside the bindings is accounted for too** (`ipc-calls.test.ts`), so the same holds for them:

- It globs every app source as text (a runtime `import.meta.glob`, so `svelte-tests-related` reaches it from any app
  file) minus tests, `lib/demo/`, `lib/ipc/`, and the debug window (the demo refuses to open it).
- **Raw `invoke('…')`**, bare or a member call (`core.invoke('…')`), and `app.html`'s boot-guard `send('…')`:
  `ipc-calls.ts`'s `findRawInvokes` reads each wire name, which must be answered (`isWireAnswered`: the engines, the
  page hosts, a webview, `plugins.ts`, `rawAnswers`, or a bindings answer) or left out in `wireNotInDemo` with its
  reason. An `invoke` whose command isn't a literal (`invoke(command)`, a `${…}` template) fails, unread, unless it's a
  forwarder listed in the test's `FORWARDERS` (the boot guard's own `send`), whose callers are read instead.
- Both scans skip comment lines (`//`, `*`, `/*` at a line's start), so a doc comment quoting a call isn't one.
- **Tauri JS APIs**: `findTauriApiImports` reads every value imported from a `@tauri-apps/*` package: static, a
  destructured `await import(…)`, or an `import(…).then(({ … }) => …)`. Any other shape fails, unread: a namespace
  import, a dynamic import kept whole, a `.then` taking the module whole. Each must be in `TAURI_API_CALLS`, with the
  wire commands calling it sends, each answered or left out the same way.
- **The one gap**: an API that hands back a window or webview handle (`getCurrentWindow`, `getCurrentWebview`,
  `WebviewWindow`, in `TAURI_API_HANDLES`) sends a command per METHOD, which no import names. Those stay with the
  runtime net below. Each list's entries must still be used (the test fails on a stale one).

1. Find what's unanswered at runtime: a command no table, engine, or `notInDemo` knows (a handle's method, or a call the
   tests above missed) logs `[demo] no answer for …` as a console error and lands in `window.__cmdrDemo.unanswered`
   (command → call count). `demo.spec.ts`'s `afterEach` fails any test that left one there, but only for what a spec
   reaches.
2. A listing command belongs to the engine (`crates/cmdr-demo`): ask there, don't answer it in TS.
3. Look up its return type in `bindings.ts` (the `__TAURI_INVOKE<...>` or `typedError<Ok, Err>`).
4. Void command (returns `()`): add its bindings name to `silentCommands` in `answers.ts`. `VoidCommand` rejects a
   command that returns a value. A void the demo shouldn't acknowledge goes in `notInDemo` instead; either way the
   fallback answers it `null`. Any OTHER unanswered command rejects with a string, as Tauri rejects a command it lacks:
   a `null` posing as an answer crashed the search dialog once. Which are void (`Promise<void>`, or a `Result<(), E>`
   whose success is `null`) is `virtual:cmdr-demo-void-commands`, which
   `apps/desktop/scripts/vite-demo-void-commands.ts` reads off `bindings.ts` at build time (registered in
   `vite.config.js` for the demo build only, and in `vitest.config.ts`).
5. Value command: add an entry to `appAnswers` (app state) or `volumeAnswers` (volumes, paths, and the tree), keyed by
   its bindings (camelCase) name. The answer is the `ok` value (`RawAnswer<K>`); a `typedError` command's error branch
   is `refuse('openPath', { type: 'unsupported' })`, typed against that command's error, which `invoke` rejects with as
   it does for a Rust `Err`. Opening a folder or package uses exactly that: the app's own refusal for a platform with no
   opener. Opening a demo FILE (Enter) is the backend's: it sends `open-file-viewer` to the main window, so the demo's
   default app is Cmdr's own viewer. Whether a path is a file is the live volume's answer (the engine's
   `stat_paths_kinds`), ❌ never the boot tree's `demoEntries`: a set built from the tree once refused every copy, move,
   and rename the visitor made (the viewer itself already read them, through the volume the write engine wrote to;
   `viewer_test.rs`'s copied-renamed-moved cell pins that half).
6. Commands outside the bindings (generic `<R: Runtime>` ones called through raw `invoke`, see `lib/ipc/DETAILS.md`) go
   in `rawAnswers`, keyed by their snake_case wire name, typed by hand against the wrapper's return type, or in
   `wireNotInDemo`.
7. Plugin commands (`plugin:<name>|<command>`) go in `plugins.ts`, or in `own-window.ts` when they're about the calling
   window; a new Tauri API import goes in `TAURI_API_CALLS`.

Gotcha: a new value command on the pane's boot path breaks the demo QUIETLY when the app's wrapper turns a rejection
into a fallback. `liveVolumePath` maps any failure to `notReady`, so before the demo answered `live_volume_path`, every
restored tab opened as "Couldn't reach ~ … didn't respond in time", with no page error and only the debug-level
`no answer` line to show for it. Only the full demo suite (`apps/website/e2e/demo.spec.ts`, nightly and on release)
catches it, so after adding a command the pane boot calls, build the demo and run `pnpm check website-demo-e2e`.

Answer as a fresh, personal-use Cmdr on a Mac with nothing extra would: no index (folder sizes are real anyway, from the
engine's fold: `crates/cmdr-demo/DETAILS.md` § Folder sizes), no AI, no network hosts, no updater (`getManagedPolicy`
says updates are disabled), no tags or custom folder icons. Icons: macOS draws the live ones and the demo can't ask it,
so `getIcons` answers every id with the app's bundled generic folder or document (`static/icons/default-*.png`), through
`$app/paths`' `asset()` so they resolve under `/demo`.

- Gotcha: the unanswered fallback answers `null`, which is only right for a void command. A value command left
  unanswered gets a `null` the app's types say can't happen: `getRecentSearches` did, and the search dialog's render
  threw on it, so ⌘F flashed the dialog and its boundary closed it. Answer every value command the app asks for.
- Search: ⌘F is the WASM engine's (`crates/cmdr-demo/DETAILS.md` § Search), so no TS table answers a search command
  (`engine-commands.test.ts` pins it). TS answers only `cloudAiConsentStatus` (no consent), which with `getAiStatus`
  unavailable keeps the dialog's AI mode off.
- Go to folder (⌘G / Ctrl+G) and its recent paths are the engine's too, by the desktop's own rules
  (`cmdr_fs::go_to_path`; `crates/cmdr-demo/DETAILS.md` § Go to path), so a typed path navigates, a missing one lands on
  its nearest folder with the app's toast, a folder's name offers what the pane's folder holds (the page counts no
  visits, so no visited rows), and recents last the visit, the Selection dialog's too. So are "Calculate folder sizes"
  (every size is already the fold's exact one, so it answers at once with nothing to count, as a Mac with a full index
  does) and Settings' operation-log toggle (live on the engine's log).

## Writes

- Every write, queue, path, and undo command goes to the real write engine in the WASM module
  (`crates/cmdr-demo/DETAILS.md` § Writes), on the same in-memory volume the panes list, so a copy lands in the other
  pane through `directory-diff`, the queue window controls it, and the operation log rolls it back. Gone on reload, like
  the rest of the demo's state. Verified in headless Chromium (2026-11-04): F7, F5, a conflict answered Skip, Shift+F6,
  F6, F8, the queue's pause and resume, and a roll back (`apps/website/e2e/demo.spec.ts`).
- The volume is writable and has no Trash (`volumes.ts`: `mountIsReadOnly: false`, `supportsTrash: false`, as the
  engine's `Volume::has_trash` answers), so F8 takes the app's permanent-delete confirm, as on a network share.
- `listing.ts` expands `~` in every path argument (`path`, `paths`, `parentPath`, `sources`, `sourcePaths`, `destPath`,
  `destination`, `from`, `to`, `dir`), as the desktop's commands do for `root`: the dialogs name the home folder `~`.
- TS answers only what isn't the engine's: `estimateOperationCost` is `[]` (only an S3 transfer has a bill).
- There's no ⌘Z for an operation in the app either: undo is the operation log's Roll back (⌘⌥L).
- Multi-Rename (⌃M) runs the real engine in the WASM module over the same panes and write engine, so a rename lands in
  the pane, the queue shows it, and Roll back undoes it. No media reads (a mask with an EXIF or tag field shows its rows
  couldn't be read), and Results is disabled (`resultsAvailable: false`, tooltip: it needs the desktop app);
  `crates/cmdr-demo/DETAILS.md` § Multi-Rename. ⌃M needs no browser shortcut entry: no macOS browser takes it
  (Playwright's synthetic keys can't prove browser chrome leaves it alone, so that's a by-hand check). Real media reads
  in the demo are out of scope (David, 2026-11-05).
- Not answered yet: tags (`toggle_tags`) and the new folder dialog's AI name suggestions (`get_ai_status`).

## Drag and drop

On desktop, `start_drag_paths` hands the files to AppKit, which owns the mouse from then on and reports what it does
through wry's drag-drop events (`tauri://drag-enter`, `-over`, `-drop`, `-leave`) plus the swizzle's `drag-modifiers`.
`drag-session.ts` is that OS session for a page: its answer to `start_drag_paths` follows the pointer that's still down
and sends the same events to the main window. So the app's drag controller
(`file-explorer/drag/drag-drop-controller.svelte.ts`) runs unchanged: the hit test, the cursor label, auto-scroll, the
self-drag identity, and the real transfer dialog on the in-browser write engine.

- Events: `drag-modifiers` then `tauri://drag-enter` on the first move (or the release), `-over` per move, `-drop` where
  it lets go. Positions are client px, which is what the controller reads Tauri's as. Modifiers come off the pointer and
  key events (Option copies, ⌘ or Shift moves, as on desktop) and go out on enter and on each change.
- Leaving the page sends `-leave`, coming back `-enter` again (the controller's re-entry fingerprint keeps it a
  self-drag). Letting go outside the page is a clean no-op: nothing out there takes the files. Escape cancels, kept from
  the app as AppKit keeps it; so does `pointercancel`, a window `blur`, and a button that was already up when the
  session began (a quick flick).
- While it runs, the page's mouse events are kept from the app (`mousedown` through `contextmenu`, plus the release's
  own `click` a task later), as an OS drag loop keeps them from the webview.
- Touch: the app arms a drag on a held touch and keeps the page from scrolling under it, generic code for any touch
  browser (`file-explorer/drag/DETAILS.md` § Touch drags); the session follows that pointer like a mouse.
- The drag image: the app writes a PNG for the OS session (`tempDir`, `join`, `plugin-fs` `writeFile` / `remove`).
  `plugins.ts` joins paths for real and takes the writes and drops them, since nothing reads them; `plugins.test.ts`
  fails if a second app module starts using `plugin-fs`, which would need its own answer. The swizzle's state
  (`prepare_self_drag_overlay`, `clear_self_drag_overlay`, `set_self_drag_resolved_op`) is silent.
- Files dragged in from the computer: § Files dropped in from the computer.
- Verified in headless Chromium against `pnpm build:demo` (2026-11-04): a mouse drag of `notes.md` from `~` to the other
  pane's `~/Downloads` shows "Move to Downloads" and opens Move 1 file, which lands it; with Option it's Copy; dropping
  onto the Documents row moves it there; an iPad-emulated touch held 450 ms then dragged does the same, and a quick
  swipe starts no drag; `__cmdrDemo.unanswered` stays empty.

## Files dropped in from the computer

`os-drop.ts` answers a browser's HTML drag events for files from outside the page (#957). A browser hands over `File`
objects with no path, so the bytes land on the in-memory disk first, then the app hears wry's drop events with the
staged paths. The controller runs unchanged: hit test, transfer dialog, conflict handling, write engine. No `if (demo)`.

- While over the page: `drag-image-size` (large, so the app's overlay stays hidden, as for a Finder drag on desktop: the
  browser draws the OS's own drag image), `drag-modifiers`, `tauri://drag-enter` with `/.drops/incoming` (names aren't
  readable before the drop; a demo-disk path keeps the Move-or-Copy verdict the staged paths get), `-over` per
  `dragover`, `-leave` when the `dragenter`/`dragleave` count drops to zero. `dragover` and `drop` are always cancelled,
  so the browser never opens a dropped file or follows a dropped link in place of the demo.
- On `drop`: `readDrop` takes `webkitGetAsEntry()` entries at once (the `DataTransfer` empties when the handler
  returns), walks folders (folders before their contents, `readEntries` until an empty batch), and falls back to the
  flat `files`. `importDropped` sends the shape (no bytes) to the engine's `importPlan`, reads bytes only for the
  accepted files, lands each through `importFile`, hands the batch off (`importHandOff`), then `tauri://drag-drop`
  carries the staged top-level paths.
- The staging folder goes when its transfer ends, or once nothing can take it: `backend.ts` passes the app's
  `set_file_operations_blocked { blocked: false }` on to the engine's `importReleaseOffered`. The lifecycle and why it
  isn't the dialog's close: the engine DETAILS below.
- The engine side, the staging folder, and the 10 MB per-visit budget: `crates/cmdr-demo/DETAILS.md` § Files dropped in
  from the computer. A cut-short drop shows the `ui.demoDrop.overBudget` toast (from `backend.ts`), after the part that
  fit lands.
- **Decision/Why: Move, the app's standard.** The staged files sit on the demo disk, so the controller picks Move, as it
  does for a Finder drag from the Mac's own disk, and the transfer leaves no staged copy behind (Option still copies).
  Collisions go through the transfer dialog's conflict handling, as for any drop.
- Verified in headless Chromium against `pnpm build:demo` with a synthetic `DataTransfer` drop (2026-11-05): pinned by
  `apps/website/e2e/demo.spec.ts` (a drop lands through "Move 1 file", a second drop of the same name shows the clash,
  an 11 MB drop shows the toast and lands nothing, a dismissed 10 MB drop leaves the full 10 MB for the next).

## Links

- Every external link the app opens goes through `openExternalUrl` (`plugin:opener|open_url`): About, the feedback
  dialog, onboarding's "Star the repo on GitHub" (`GITHUB_REPO_URL` in `lib/beta-links.ts`), and Markdown links. The
  demo answers that one IPC (`opener.ts`, wired in `plugins.ts`) with a new browser tab, `noopener,noreferrer` so the
  opened page can't reach back into the demo. The backend lives in the top frame, so a link clicked in a panel opens
  from there too.
- Only `http:`, `https:`, and `mailto:`. Anything else (`file:`, `javascript:`, a System Settings URL, a string that
  isn't a URL) gets a plain-string refusal, as the plugin refuses a URL outside its scope, and opens nothing.
- Risk: the tab opens a few microtasks after the click (the invoke is a promise chain), which Chromium and Firefox count
  as the same user gesture; a stricter popup blocker may still hold it.

## Dialogs, the clipboard, and favorites

What a visitor reaches that the desktop hands to the OS, answered the way a page can (`browser-dialogs.ts`,
`answers.ts`, `relayed.ts`):

- **Questions** (`confirmDialog`, through the dialog plugin's `plugin:dialog|message`) open in the app's own modal
  (`question-dialog.ts` + `QuestionDialog.svelte`, on `ModalDialog` and `Button`) over the frame that asked, as the
  native alert sits over its window: the asking webview answers it itself (`own-window.ts`). Every button of the
  plugin's set shows, with its custom words, the confirming one last and default (Return), and the clicked button's name
  comes back as the plugin answers it; Escape answers the cancelling one. `confirmWithCheckbox` answers `unsupported`,
  the app's own Linux path, so it asks the plain question that way and leaves the option unchecked.
  - **Decision: not the browser's `confirm` / `alert`.** **Why**: they block the whole page (the demo's other windows
    and its timers), offer two buttons only (a Yes/No/Cancel lost its No), show OK and Cancel whatever the app's words,
    and a `sandbox` on the hero's iframe without `allow-modals` would make every one answer Cancel silently.
- **File and folder pickers** (`plugin:dialog|open`, `save`) and **Settings' "Open log file"** (`revealLogFile`, in
  `answers.ts`): no page equivalent over the demo's pretend files. The visitor gets an info toast
  (`ui.demoDesktopOnly.*`), the app a picker's cancel (`null`) or the reveal's success.
- **Copy path** and the other text copies (`copy_to_clipboard`): `navigator.clipboard.writeText`, inside the click's
  gesture. A browser refusal rejects with a string, as Tauri does. Reading the clipboard stays out
  (`readClipboardTextToGoTo`): a page reads it only behind a permission prompt, so Go to path opens without its prefill.
- **Favorites** (`favorites.ts`): in memory, seeded with the four the volume list always had, with the desktop store's
  rules (`src-tauri/src/favorites/store.rs`: a re-add moves the folder to the end, a letter has one owner across the
  favorites and the disk row, whose default is `C`, a reorder never drops an entry). Each edit sends `volumes-changed`
  with the new list and its `shortcuts` map to every window, as `emit_volumes_changed` does, so Add to favorites shows
  in the favorites menu and the volume picker at once.
- **A viewer's setting write** (`persist_restricted_window_setting`: Word wrap, the binary warning) goes to the main
  window as `persist-restricted-setting`, which persists it, as the desktop forwards it.
- Verified in headless Chromium against `pnpm build:demo` (2026-11-19): see `apps/website/e2e/demo.spec.ts`.

## The listing seam

- `listing.ts` (`startListingEngine`) imports the engine module, `await`s its `init()`, and builds one `DemoListing`
  over `demoEntries` (`{ volumeId, root, entries }`, the shape `crates/cmdr-demo/src/tree.rs` reads). Loading starts at
  boot, so the `.wasm` downloads while the app starts; the first listing command waits for it.
- Routing: the backend tries its TS tables first, then `DemoMenuBar.handles(cmd)`, then `DemoListing.handles(cmd)`, then
  `unanswered`. So a new engine command needs no TS change, and a TS answer for an engine command would shadow it.
- `demo.invoke(cmd, args)` takes the Tauri (snake_case) name and the camelCase IPC args, and resolves or rejects exactly
  as `invoke` does. `listing.ts` expands `~` in `path` / `paths` first (`demoPath`): the engine has no home folder.
- Engine events (`onEvent(name, payload)`, Tauri names) go to the backend's fan-out a task late, in order. Why the
  delay: the in-memory read can finish inside `list_directory_start_streaming`, but the pane expects that command's
  answer before the listing's first event, as Rust's spawned read guarantees. The viewer leans on it too: a media body
  read sends `viewer-media-load` `Done` from inside the call, and delivered synchronously it would land while the
  viewer's `$derived` `mediaSrc` (`routes/viewer/viewer-media.svelte.ts`) is evaluating, which Svelte 5 refuses
  (`state_unsafe_mutation`). ❌ So never make the `setTimeout` in `listing.ts` synchronous.
- A failed engine load logs once (`[demo] the listing engine did not load`) and every listing command then lands in
  `unanswered`.
- The engine answers `path_exists`, `destination_exists`, and `stat_paths_kinds` from the live volume; `volumes.ts`
  keeps `getSyncStatus` (nothing syncs) and `storedSpellings` (the demo volume stores every path as given).
- Brief mode's column widths come from the engine too (`cmdr-brief-columns`): it answers `has_font_metrics`, the
  frontend measures and sends `store_font_metrics` / `extend_font_metrics` as on desktop, and
  `get_brief_column_text_widths` shrink-wraps each column. So the demo has no TS answer for any of the four. Verified in
  headless Chromium (2026-11-04): Documents' columns fit their names, `旅行の計画.txt` included, and the 1,200-photo
  folder lays out five fitted columns.

## Archives

The demo doesn't browse archives (`crates/cmdr-demo/DETAILS.md` § "Where the demo differs from the app"), and tells the
visitor with one notice, `ui.demoArchive.notBrowsable`, whichever way they try:

- **Enter, a double-click, or the context menu's Open**: `plugins.ts` seeds `behavior.archiveEnter.zip` to `open`, so
  the app sends the row to `open_path`. The backend's answer for an archive is the notice, where any other file opens in
  the viewer. Why the seed: the registry's `ask` would offer a Browse that can only end on an error screen.
- **A listing** (Browse picked in Settings, a typed path): the engine sends `demo://archive-refused` and the backend
  raises the same notice. The pane still shows the volume's own "that's a file" screen under it.
- "An archive" is the app's `zip` Enter format (`enterFormatOf`), over the engine's `isArchiveName`: a document package
  (`.docx`) is flagged `isArchive` too, but the app opens those, so it keeps going to the viewer.
- The notice reuses the "Opening…" toast's id and lands a task after `open_path` is asked. Why: the app raises
  "Opening…" beside the launch, once its app-name lookup answers (microtasks here), and the notice has to replace it,
  never be replaced by it.

## The sample home folder

One invented person, Alex Example, and a few running threads that cross folders: a trip to Lisbon, a flat with no
heating, a plant app that's half finished, a kitchen band, and a cat that isn't theirs. It should read like a real,
slightly messy home, and give each feature something to do:

- **Search**: `cat` turns up in five folders. By filename only: neither the app nor the demo searches contents yet.
- **Sizes**: `Documents/Old laptop/…/Sort this later/old-laptop-disk.img` (14.6 GB) sits at the end of a deep folder, a
  4.2 GB rehearsal recording in `Music/Kitchen band`.
- **Compare folders** (⇧F2): `Projects/plant-watcher` against `Backups/plant-watcher 2026-09`, with files newer, missing
  on either side, and one the same (`Cargo.toml`: same bytes and date, since the compare goes by date).
- **Multi-Rename**: `Music/Kitchen band/Takes`. **Scrolling**: `Pictures/Camera roll`, 1,200 photos. **Hidden files**:
  the dotfiles and `.config`. **Duplicates**: `IMG_4417 (1).heic` and its like in Downloads. **Versions**: the letters
  in `Documents/Flat/Letters`. **Brief's column widths**: `旅行の計画.txt`.
- **The viewer**: Markdown whose links lead on, CSV, JSON, a log, code, SVG, PDF, and the repo's screenshots.
- **An archive**: `Taxes 2025/Receipts.zip` is a real zip, though the demo can only show its raw bytes (§ Archives), so
  `notes.md` doesn't mention archives.

Rules, most of them pinned by `demo-tree.test.ts` and `demo-contents.test.ts`:

- **Invented through and through**: no real people, brands, products, songs, or recipe texts, and mail only at
  `example.com`. Whatever looks official says FAKE in its real bytes; generated filler isn't enough, since a filename
  alone (`Tax return 2025.pdf`) would pass for a real one. A new kind of document needs its word in the test's pattern.
- **`notes.md` is the start page**, the file a visitor opens first: it promises only what works in the demo. Try each
  line in a browser after changing one.
- **A text type gets real words** (`.txt`, `.csv`, `.json`, …): the filler is random bytes, which reads as junk in the
  viewer. A big file therefore takes a type nobody expects to read (`.sqlite`, `.img`, `.wav`).
- **A fixed "now"** (`DEMO_NOW`, 2026-11-20), so dates read the same for every visitor. The story's dates hang on it, as
  do the assets' (the boarding pass is for 2026-10-14, the newest invoice from 2026-11-01).
- **The website's E2E reaches some rows by position** (`apps/website/e2e/demo.spec.ts`), so `notes.md` is the home
  folder's only visible file, and Downloads starts with `Cmdr.dmg`, then a big file, with no folders.
- **Small to download**: the words and `demo-bytes.ts`'s documents ship in the page's JS, under a budget the test holds.
  A new document is better off as `fakePdf(…)` (its text plus about half a kilobyte, made in the page) than as an asset
  (about 50 KB). `fakePdf` stamps FAKE itself and takes ASCII only.
- **Sample PDFs** (`assets/sample-*.pdf`): made-up one-pagers with a "FAKE" watermark (an annual report, a lease, a tax
  return, a boarding pass, and the newest invoice, which the copy in Downloads shares), mapped by path in
  `demo-contents.ts`. Their pages are compressed, so the stamp is only readable in the source, which
  `demo-contents.test.ts` checks. Chrome prints each from its `sample-*.html` source in `scripts/demo-sample-docs/`,
  which share `sample-docs.css` there. The sources live outside `src/` because `css-unused` reads `src/`'s `.css` but
  not `.html`, so it would call every class in them unused. After editing one, regenerate them all from `apps/website`
  (which has Playwright):
  `node -e "const {chromium}=require('@playwright/test'),path=require('path'),fs=require('fs'),s=path.resolve('../desktop/scripts/demo-sample-docs'),o=path.resolve('../desktop/src/lib/demo/assets');(async()=>{const b=await chromium.launch(),p=await b.newPage();for(const f of fs.readdirSync(s).filter(f=>/^sample-.*\.html$/.test(f))){await p.goto('file://'+path.join(s,f));await p.pdf({path:path.join(o,f.replace(/\.html$/,'.pdf')),format:'A4',printBackground:true})}await b.close()})()"`.
  The viewer shows each as a `blob:` `<embed>`, which the demo's CSP allows in both `object-src` and `frame-src`
  (`apps/website/nginx-demo-security-headers.conf` says why).

## Placeholders David decides

- `browser-shortcuts.ts`: the browser-safe shortcut maps, one arm per visitor OS (§ Platform picks it). On macOS the
  browser takes ⌘T, ⌘W, ⌘⇧T, ⌘N, and ⌘1–⌘9 before the page sees them, so those commands move to ⌃ (a placeholder map),
  the search dialog's new query (⌃N) and numbered modes (⌃1–⌃3) too. On Windows and Linux the arm is computed: the
  registry's defaults for that OS minus `BROWSER_WITHHELD`, the keys Chromium (its reserved commands) and Firefox (its
  `reserved="true"` keys: new private window `Ctrl+Shift+P`, quit) never hand a page, both cited in the module. A
  command left with no key takes its `STAND_INS` key where one fits (placeholders): the search dialog's new query
  `Alt+N`, the command palette `F1`, the queue `Ctrl+Shift+O`. The rest get none: New tab, Close tab, Reopen closed tab,
  and Ask Cmdr's New chat on both, plus Next and Previous tab on Linux (the bar's `Alt+T` / `Alt+W` mnemonics and
  Linux's terminal key leave no safe stand-in; the Tab menu and palette still reach them). A key the browser merely has
  a meaning for but lets the page cancel (`Alt+←`, `F1`, `F5`, `Ctrl+1`) stays.
  - Two seams, so every hint (menus, the palette, the function bar, the dialog's own chips) shows the remapped combo: a
    rebindable command's seeded in `shortcuts.json` as `shortcut:<id>`, the delta the Settings editor writes (so
    Settings shows its reset arrow), and a fixed-key command's handed to every frame's store by `boot.ts` as host
    defaults (`lib/shortcuts/DETAILS.md` § Host defaults), since the store drops a fixed-key command's customization.
    Never from the file: there, a hand-edited desktop `shortcuts.json` could rebind a fixed-key command.
    `browser-shortcuts.test.ts` fails on any command, fixed-key or not, left on a withheld key.
  - Safari's reserved keys don't matter off macOS (no Safari there). Firefox's are read off its source, not tried in a
    browser; Chromium's quit on Linux is inferred from `IsReservedCommandOrKey` (the module says how).
- `plugins.ts` seeds `settings.json` as a user who just finished the current wizard (`onboarding.completed` and
  `onboarding.upgradeNudgeShown`, the two flags `startup-gates.ts::completeOnboardingWizard` writes): a visitor came to
  try the panes. The full wizard is no first impression here: step 1 is Full Disk Access, which a browser can't grant,
  and its Allow path needs a restart. It also seeds the app color on Cmdr gold. The registry default is `system`, and
  the desktop default stays so; the seed is the demo's only lever. Settings still offers "System theme color", which in
  the demo is the virtual Mac's accent, the blue `getAccentColor` answers. Since the seed differs from the registry
  default, App color shows its reset arrow, and reset picks that blue.
- `plugins.ts` also seeds a 125% zoom (`appearance.textSize`, the app's own zoom setting): a browser tab is smaller than
  the Mac display the 100% default suits. Settings shows 125% with its reset arrow.
- The viewer and the queue read those seeds too: `getRestrictedWindowSettings` answers from the same `settings.json`
  store (`restrictedWindowSettings`), as the desktop's loader reads the file. Unanswered, they ran on the registry
  defaults (100%, the system color).
