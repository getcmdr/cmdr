# Licensing details (frontend)

Depth and rationale. `CLAUDE.md` holds the must-knows; decision detail and the full flow live here. Backend depth is in
`src-tauri/src/licensing/DETAILS.md`.

## Key decisions

**Decision**: Ed25519 offline verification for all license types; the 7-day server check only learns a revocation,
expiry, or renewal. **Why**: A file manager must work without internet, and a paid license must not depend on our server
existing. A perpetual license stays valid offline forever, and a time-limited one runs to a known date; the rules live
in `src-tauri/src/licensing/DETAILS.md` § Offline policy. That's also why the license dialog never calls a perpetual
license "Not yet verified": no server answer is needed to keep it.

**Decision**: Activation uses a verify/commit split (`verifyLicense` read-only, then `commitLicense` persist), with
server validation in between. **Why**: The old flow stored the key before server validation. If the server rejected it
and the user force-quit, the invalid key persisted. Now `verifyLicense` checks the signature without writing,
`validateLicenseWithServer` checks with the server (passing `transactionId` explicitly since the key isn't stored yet),
and `commitLicense` only runs when we want to keep the key. Invalid keys never touch disk.

**Decision**: Expired commercial licenses revert to Personal behavior (not locked out). **Why**: The app is usable for
free. Locking out a paying user whose subscription lapsed would be hostile. Instead the app quietly downgrades and shows
a one-time renewal modal; the user keeps working.

**Decision**: `licenseState` is a plain object (not `$state`) despite living in a `.svelte.ts` file. **Why**: The store
is consumed by layout-level code that reads `cachedStatus` and `shouldShowModal` imperatively, not reactively. Runes
would add reactivity overhead for state that only changes on explicit user actions (activate, dismiss). The About window
and modals read the cached value on mount.

`licensing-dialogs.svelte.ts` is the reactive half, made once by `routes/(main)/+page.svelte`: which license dialog is
up in the main window, and whether the title says "Personal use only".

## i18n migration

All licensing copy moved into `messages/en/licensing.json` (keys `licensing.about.*`, `licensing.commercialReminder.*`,
`licensing.expiration.*`, `licensing.dialog.*`, `licensing.error.*`, `licensing.section.*`), resolved through
`#lib/intl` (`tString` for plain/interpolated strings, `<Trans>` for sentences with inline components). It's a
behavior-preserving move: en output is byte-identical, pinned by `licensing-i18n-parity.test.ts`.

- **The About window keeps David's first-person voice** (the beta note "Tell me on GitHub. I read every report!").
  Translators are told to preserve that warmth via the `@key` description, not a positional flag.
- **Prices and proper names stay literal in the base string.** `$59, paid once`, `Falcon-H1R-7B`, `TII`, brand names,
  and the `CMDR-XXXX-XXXX-XXXX` format example are flagged do-not-translate in their `@key` descriptions; there is no
  price param (the amount is copy, not data).
- **Dates are formatted at the call site, then passed in as preformatted `{date}` STRING params** (the same
  single-source rule as `#lib/intl`), never via ICU `{date, date}`. Each component keeps its local `formatDate` helper.
- **Inline-component sentences use `<Trans>` with a tag snippet whose name differs from any param** to avoid the
  handler-overwrites-param collision: the contact-email lines use a `<supportEmail>` tag wrapping the `{email}` param
  (tag `supportEmail`, snippet bound `supportEmail={email}`), the expiration modal uses `<strong>`, the dismiss button a
  `<break>` line break, and the About/enter-key prompts a `<github>` / `<getLicense>` link tag.

## Activation outcomes (`handleActivate`)

`handleActivate` calls `verifyLicense()` first (nothing stored), then `validateLicenseWithServer(transactionId)` passing
the transaction ID explicitly, then decides whether to call `commitLicense()`:

1. Server confirms active (commercial) → `commitLicense()` + `onSuccess()`.
2. Server says expired → `commitLicense()` + inline error with expiry date (key IS valid, just expired).
3. Server says invalid (returns `personal` type) → DON'T commit. Nothing stored. Tracks `serverInvalidRetryCount` for
   escalating messaging. Cancel and X just close (no cleanup needed).
4. Network error (`newStatus` is null) → `commitLicense()` + a fallback `LicenseStatus` from `LicenseInfo`, calls
   `onSuccess()` with `pendingVerification` set.

## `pendingVerification` flag

Tracked in `licensing-store.svelte.ts`. Derived from backend state on startup: `hasLicenseBeenValidated()` returns false
when `last_validation_timestamp` is absent (license committed locally but never server-verified). Also set directly
during activation on the network-fallback path. Cleared when `triggerValidationIfNeeded` completes successfully.
Survives restarts because the backend state persists. When set, the validity row shows "Not yet verified" (yellow) with
a 7-day hint. `isPendingVerification()` reads false for a commercial perpetual status whatever the flag says: that
license is valid on its signature alone, and calling it unverified forever (a Mac that never reaches the server) would
be both alarming and untrue.

## The organization's license

`getManagedLicenseState()` is `active`, `expired`, `waitingForServer`, `notWorking`, or null (nobody manages it); the
backend decides and activates (`src-tauri/src/licensing/DETAILS.md` § The organization's license).

- **Settings > License** says "Managed by your organization", plus one sentence for `waitingForServer` and `notWorking`,
  and shows no button and no Personal list.
- **The license dialog** opens on its details view with the same words and no "Use a different key". If the organization
  takes the license over, or gives it up, while the dialog is open, it closes: what it offered no longer holds. When the
  organization's license only changes, the open dialog reads everything again, so no old line stays beside a new one.
- **Live**: `managed-license-changed` makes the store, the title bar, and the palette's label
  (`licensing-dialogs.svelte.ts`) and the Settings section ask again. It never opens a popup.

## When updates end

A commercial license includes updates until a day; the backend owns the rules (`src-tauri/src/licensing/DETAILS.md` §
Update window) and answers them as `getUpdateTerms()`, null when there's nothing to say (Personal, a subscription).

- **The question** (`UpdateChoiceDialog`) opens from an update check, at most once per version
  (`#lib/updates/DETAILS.md` § Held by the license). Nothing is preselected and Return presses nothing: a background
  check can open it under someone's typing, so the keyboard waits too (`opensOnItsOwn`). Closing it changes nothing.
- **Settings > License** shows until when updates are included, or that they're included forever, and nothing while it's
  unknown. Once a version was held back it adds the same two choices, which switch both ways: "Stay" at once, "Update"
  on its own button while the version that runs is covered, since a stray arrow key picks a radio, and macOS can't take
  an installed version back. Then the update's status shows under the choice (`#lib/updates/DETAILS.md` § Held by the
  license). Opening it asks the server about a renewal. When the version that runs isn't covered, it says so, and "Stay
  on this version" doesn't promise the license back; `startsNext` names a version that's already installed.
- **The license details, About, and the monthly reminder** say when this version isn't covered. The reminder then offers
  a renewal instead of the price of a new license, by its button alone.
- **Renewing** is `RENEW_URL`, next to the choices and wherever the license shows. `RenewOffer` asks about this version
  once it isn't covered, and about new ones before. The organization's license gets `licensing.updates.managedRenew` and
  no link, and the choice says the same: only IT can renew it.
- **The last day is a day, not an instant**: format it with `formatLastDay`, ❌ never `new Date(day)`, which reads as
  the day before west of Greenwich.
- **After an activation** the dialog reads the status again: the server's answer says the key is good, and only the
  backend knows whether it covers this version.
- `update-terms-changed` makes the store, the title bar, and Settings ask again, so a renewal shows with no click.

## Other gotchas

- **Commercial reminder timing**: tracked in `license.json` via `firstRunTimestamp`. Shows 30 days after first launch,
  then every 30 days.
- **Trial persistence via Keychain**: uses IOPlatformUUID (hashed). Survives reinstalls. Fresh trial on a new Mac.
- **Self-service deactivation**: "Use a different key" in `LicenseKeyDialog` calls `resetLicense()`, clearing all
  license data (key, short code, cached status, validation timestamp) and reverting to Personal.
- **`errorHelpHint` state**: holds context-specific help text from `getFriendlyError()` for non-server-invalid errors
  (signature failures, network issues), rendered in the separate secondary `<p>`.
- **A failed activation speaks.** Every error goes through `showError` (and every success through `clearError`): the
  error and its hint render inside a `role="alert"` region that's mounted, empty, with the key field (an alert inserted
  with its text may go unspoken), re-keyed by `errorSeq` so the same error on a retry speaks again. The field carries
  `aria-invalid` and `aria-describedby` → the error line, so moving back to it re-reads why.

## Acknowledgements dialog

Credits every third-party package Cmdr ships. Opened from the Cmdr menu on macOS (`app.acknowledgements`), Help on
Linux, and from the command palette.

Its lists come from `third-party-packages.gen.json`, generated by the `third-party-notices` check alongside the
repo-root `THIRD-PARTY-NOTICES.md`: `vendored` from the hand-kept `scripts/check/checks/third-party-vendored.json` (the
icon sets, fonts, code snippets, and the prebuilt `llama-server`, which no lockfile knows about), `rust` from
`Cargo.lock`, and `npm` from `pnpm-lock.yaml`. One list covers the macOS, Windows, and Linux builds, so each shows a few
crates only another one ships. **Never hand-edit the JSON**: the check regenerates it and fails CI on drift, so a new
credit goes into the vendored list (`scripts/check/checks/DETAILS.md` § "Vendored credits"). Full license texts, and a
vendored credit's author, license link, and changes, live only in the notices file. The JSON carries names, versions,
licenses, and URLs for every list alike, so all three render with the same row markup.

The dialog loads the JSON on open through `load-third-party-packages.ts`, and tests stub that module, ❌ never the JSON
itself: vitest's mock of the dynamically imported JSON misses once another dynamic import ran earlier in the file, and
the a11y suite then scanned the real ~1,100 rows until it timed out in CI. The a11y case asserts the four stubbed rows,
so a mock that misses again fails loudly instead of slowly.

The footnote's link opens the `THIRD-PARTY-NOTICES.md` inside this build in a viewer window
(`get_third_party_notices_path`), so it matches the version and works offline. Without the file (the browser demo), it
opens the one on GitHub.

Shape decisions worth keeping:

- **Loaded with a dynamic import on open**, not at startup. It's ~172 KB of JSON nothing else needs, so Vite code-splits
  it and the app doesn't carry it into first paint.
- **Every link is a `LinkButton` with an `href`**, and every click is intercepted (`preventDefault` +
  `openExternalUrl`). `LinkButton` owns the app's only sanctioned `cursor: pointer` and the one
  `svelte/no-navigation-without-resolve` opt-out, so feature code never hand-rolls either; the `href` stays for screen
  readers and right-click "Copy link" while the opener plugin does the actual opening. Rows override only
  `text-decoration` (underline on hover, not at rest): hundreds of permanently underlined names read as noise.
- **Fixed size, no `resizable`.** `containerStyle` pins `width: 644px` (min = max) and `height: 80vh`. `fillBody` makes
  the panel a flex column, and the body is a three-part column inside it: David's thank-you note and the two jump
  buttons on top, the THIRD-PARTY-NOTICES link pinned at the bottom, and only `.packages-scroll` between them scrolling.
  Scrolling the whole body instead would push the note and the notices link (the legally load-bearing pointer) out of
  sight the moment you move the list. `.packages-scroll` pulls itself out by `--spacing-sm` and pads the same amount
  back, so `.packages`' negative margin lands its margin box exactly on that padding box: the striped rows keep the
  dialog's left edge, the scrollbar rides just inside the panel edge, and nothing overflows sideways. It also reserves
  its scrollbar gutter and pulls its right edge out by the bar's width, up to the panel edge, so a classic bar can't pan
  the list sideways: `#lib/ui/DETAILS.md` § "Scrollbar gutters".
- **One grid spans every list.** `.packages` is `grid-template-columns: minmax(0, 1fr) auto auto` (name takes the slack,
  version and license size to content); each `ul` and each `li` is `grid-template-columns: subgrid` spanning `1 / -1`.
  That nested subgrid is what makes the crate list and the npm list share identical column widths; a per-list grid would
  measure them separately and they'd drift.

The three lists render from one `{#each}` over a `sections` array, vendored credits first (a few rows, so they show on
open, while the two jump buttons cover the long lists below), rather than a snippet called per list: `{@render}` of a
void snippet trips `@typescript-eslint/no-confusing-void-expression`, and a separate child component would need covering
in `licensing.a11y.test.ts` too (`a11y-coverage` requires every `lib/` component to be exercised). The section headings
are bound into a `headings` record by section key so either jump button can `scrollIntoView` its heading
(`behavior: 'auto'` under `prefers-reduced-motion: reduce`); `jumpTo(key)` returns the handler, so the two buttons
differ only by key. They share one full-width 50/50 grid row above the scroll region, which reads as a pair of section
tabs, which is what they are.

**Testing gotcha**: the package list arrives from an `import()` that settles over an unknown number of macrotasks, so a
fixed count of `tick()`s silently leaves the dialog in its loading state. Both test files poll for `.package-list li`
instead.
