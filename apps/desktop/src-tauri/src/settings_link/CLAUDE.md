# Settings links

`cmdr://settings[/<decoration>…]/<settingId>` opens Settings at one setting, from a support reply, the docs, or the
website. On every OS.

## Module map

- `mod.rs`: `open_settings_link(app, raw)`, the ONE door (raw link text in, on any thread, at any moment), the park for a
  link nobody can act on yet, the `OpenSettingsLink` event, and `drain_pending_settings_link`.
- `parse.rs`: the strict parser and its typed refusals. `claim_tests.rs`: which builds claim the scheme, and what a claim starts.
- The other half is `apps/desktop/src/lib/settings/settings-link.ts`: ID → page and row, and the wait for onboarding.

## Must-knows

- **Any web page can fire one, so a link can only SHOW Settings.** ❌ Never let one change a value, open a path, or run
  a command, and ❌ never share a parser with `cmdr-cli://` (`../cli/`), which moves panes and stays unregistered.
- **The last path segment is the setting ID, and it alone counts.** ❌ Never validate, use, or show the decoration
  before it: a stale one must work the same.
- **❌ Never log a link's text**, the ID included: a web page chose it. Refusals log their typed reason.
- **An OS only carries raw text to the door**: macOS as an event, Windows and Linux as the argument after `--link`
  (`../shell_open/CLAUDE.md`, which keeps it from being read as anything else). ❌ No parsing, raising, or parking in a platform arm: the door knows
  whether the window may be raised yet, a cold launch included.
- **A cold launch's link arrives before `setup` on macOS**, so the park is a `static`, ❌ never managed state
  (`../reveal/DETAILS.md` § "How a cold-launch reveal arrives").
- **Only an installed Cmdr claims the scheme.** On macOS the claim lives in `Info.release.plist`, ❌ never `Info.plist`**: macOS registers a build folder's bundle too, and a
  worktree build would take the links from the installed Cmdr.

The link format, the flow, and the decisions: `DETAILS.md`.
