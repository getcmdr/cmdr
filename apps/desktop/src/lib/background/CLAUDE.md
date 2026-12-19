# Background mode (frontend)

The main window's part in background mode: the one-time "Cmdr keeps running in the menu bar" note. The backend owns the
mode, the window's destroy and rebuild, and the menu bar item (`apps/desktop/src-tauri/src/background/CLAUDE.md`).

## Module map

- `background-close.svelte.ts`: the note's state, opened by `background-close-asked`, plus its init and cleanup, wired
  in `apps/desktop/src/routes/(main)/+layout.svelte`.
- `BackgroundCloseDialog.svelte`: prop-driven and inert. Gallery row `background-close`.
- Elsewhere: the settings rows (`apps/desktop/src/lib/settings/sections/BackgroundSection.svelte`), and
  `backgroundMainReady` in `apps/desktop/src/routes/(main)/window-services.ts`, which tells a rebuilt window's backend
  it's listening.

## Must-knows

- **The backend closes the window anyway two seconds after asking**, unless `backgroundCloseSheetShown` arrives first.
  So `initBackgroundCloseSheet()` runs synchronously at mount, beside `initQuitPrompt()`. ❌ Never make the close wait
  on the frontend: a wedged webview would leave a close button that does nothing.
- **The once-ever flag (`behavior.backgroundCloseSheetShown`) is spent when the note goes UP**, like every hint flag;
  the backend reads it fresh to skip asking next time.
- **Escape and the × mean "Got it"**: the person already chose to close, so dismissing the note lets the close go on.

More: `DETAILS.md`.
