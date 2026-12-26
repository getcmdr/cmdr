# Settings links: details

Up: `CLAUDE.md`. Issue: [#2420](https://github.com/getcmdr/cmdr/issues/2420).

## The link

`cmdr://settings[/<decoration>…][/<settingId>]`, for example
`cmdr://settings/indexing/drive-indexing/indexing.askForEachDrive`.

- The last non-empty path segment is the exact registry `SettingId`. The segments before it are the setting's page
  spelled out for human eyes, and nothing reads them.
- `cmdr://settings` alone opens Settings, as does an ID this build doesn't know or this OS has no row for.
- A query, a fragment, and a trailing slash are ignored.
- **Refused** (`LinkRefusal`): another scheme or host, a user, password, or port, over 2,048 bytes, or an ID outside
  `[A-Za-z0-9._-]` or over 128 bytes. Percent-escapes in the ID are refused rather than decoded: no real ID needs one.
  A refusal logs its reason and does nothing else (on macOS the OS has brought Cmdr forward by then anyway).

## The flow

`the OS (macOS: an event; Windows and Linux: a launch with --link, handed to the running Cmdr) → open_settings_link → parse → park, or emit open-settings-link → receiveSettingsLink → openSettingsWindow`

- **The main window's frontend listens**: raise the main window, then emit. Raised first because Settings opens over it,
  and because a covered window's page is throttled.
- **It doesn't yet (a cold launch)**: park, and raise nothing. Startup shows the window when it's
  ready, and on Windows it already exists by then, hidden, so a raise would show it unpainted. `window-services.ts` calls
  `drain_pending_settings_link` once `onOpenSettingsLink` is subscribed.
- **The window was sent away in the background** (`main_window_visibility::is_windowless`): rebuild it and park. The park
  remembers which window drained it (`background::windows_sent_away`, which moves as a close starts), so a link can't go
  to a window on its way out.
- **Onboarding is up**: the frontend holds the link until the wizard closes (`apps/desktop/src/lib/settings/DETAILS.md` §
  "Links from outside Cmdr").

**Decision: one parked link, newest wins.** Reveals queue (`reveal/delivery.rs`), since each moves a pane. There's one
Settings window, so replaying an older link would only flash past.

**Decision: its own request type and door**, ❌ never a `RevealRequest`: a reveal is a pane move with paths, and a
settings link must be unable to become one.

**Getting there on Windows and Linux** is `shell_open`'s: `../shell_open/DETAILS.md` § "A link on the command line", with
the hand-off to a running Cmdr and to an older one.

**Refusals on a macOS cold launch leave no log line**: the logger starts in `setup`, after the link arrived.

**The whole trip is pinned** by `apps/desktop/test/e2e-playwright/settings-links.spec.ts`, on macOS and Linux: raw link
text into the door (the `playwright-e2e`-only `e2e_open_settings_link`), then the row in view and its flash. The OS
carrying the link to the door isn't covered there.

## Two schemes

- `cmdr://` is registered, so any page or app can fire it, and it can only show Settings.
- `cmdr-cli://` moves panes, so it stays unregistered (`../cli/DETAILS.md` § "The transport").
- `cmdr://settings` is also an MCP resource name (`crates/cmdr-tools/src/resources/DETAILS.md`). The two never meet: an MCP client
  sends its URI over the agent's own connection, never through the OS, and a link never reaches the resource reader.

## Which builds claim the scheme

- **macOS, a published build only.** `Info.release.plist` holds the `CFBundleURLTypes` claim, and only the release
  pipeline's bundle overlay merges it over `Info.plist` (`bundle.macOS.infoPlist`). The pipeline then fails a release
  whose app claims anything but `cmdr`.
- **No local build does**: not `pnpm dev`, not an E2E or worktree build, not a local `pnpm build`. macOS registers
  bundles it merely sees: `lsregister -dump` on a dev Mac listed a `Cmdr.app` in a worktree's `target/` and one in the
  main clone's, both with the production bundle id (macOS 27.2, 2026-12-23). With the claim in `Info.plist`, each would
  have competed with `/Applications/Cmdr.app` for the links.
- **Windows and Linux: whatever was installed.** The NSIS installer writes the registry key, the deb and the rpm install
  the desktop entry, and the Store package's manifest declares it (`../shell_open/DETAILS.md` § "The link scheme" and §
  "The Linux packages"). Cmdr itself registers nothing, so `pnpm dev`, a worktree build, and a bare `target/` binary
  can't take the links. Neither can a dev MSIX registered beside an installed Cmdr: only the release identity has
  `claimsLinks` (`packaging/msix/identity.json`). An AppImage claims nothing until the person integrates it.
- **Trying a link on a local build off macOS**: `<binary> --link 'cmdr://settings/indexing.askForEachDrive'`, which is
  all the OS does. With that build running, a second one hands it over.
- **Trying a link on a local macOS build**: name the bundle, since `open -a` delivers a scheme nobody claims (the evidence is
  in `../cli/DETAILS.md` § "The transport"): `open -a <path to Cmdr.app> 'cmdr://settings/indexing.askForEachDrive'`.
