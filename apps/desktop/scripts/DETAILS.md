# Desktop scripts details

Depth and rationale. `CLAUDE.md` holds the must-knows; the wrapper architecture and decisions live here. The canonical
instance-isolation reference (per-resource derivation, race-window analysis, debug recipes, acceptance smoke) is
`docs/tooling/instance-isolation.md`.

## The wrapper architecture

`tauri-wrapper.ts` is the single composition point for dev vs prod. Pure helpers in `instance-id.ts` do the work so they
stay testable. For `pnpm dev`, the wrapper resolves an instance ID (from `--worktree <slug>`, the existing
`CMDR_INSTANCE_ID` env, or the default `"dev"`), reserves ephemeral ports, composes the bundle identifier, productName,
data dir, and generated config payload, writes the config to a `$TMPDIR/cmdr-tauri-instance-<rand>/tauri.instance.json`
(NOT in the repo, so a crashed wrapper can't pollute tracked space), writes the tauri-MCP port file BEFORE Tauri
launches (the plugin has no bound-port accessor, so external readers learn the port from the wrapper), and exports
`CMDR_DATA_DIR` and `CMDR_SECRET_STORE=file` for non-prod. Production leaves `CMDR_INSTANCE_ID` unset and runs
byte-identical to before instance isolation existed.

It runs the Tauri CLI as `node <@tauri-apps/cli/tauri.js>` with its own Node (`process.execPath`), ❌ never by spawning
`pnpm exec tauri`: on Windows `pnpm` is a `.cmd` shim that Node won't spawn without a shell (`spawn pnpm ENOENT`,
verified on the Windows 10 22H2 builder, `pnpm tauri build --debug`, 2026-11-18), and a shell would re-quote every
forwarded argument.

### Dev forces the MCP server on (`CMDR_MCP_ENABLED=1`)

For `pnpm dev` launches the wrapper exports `CMDR_MCP_ENABLED=1` unless the env var is already set. Without it, MCP is
silently dead across dev sessions: the FE persists `developer.mcpEnabled: false` (the registry default) as an explicit
saved value on first run, and that saved `false` then beats the debug-build-on default (`cfg!(debug_assertions)` in
`mcp/config.rs`) at every later launch. `mcp/config.rs::from_settings_and_env` reads `CMDR_MCP_ENABLED` ahead of the
setting, so the export wins; `CMDR_MCP_ENABLED=0` still exercises the off path, and `CMDR_MCP_ENABLED=` (set, empty)
skips the export and lets the stored `agents.enabled` and `developer.mcpEnabled` decide, to try the switches themselves.
Release builds ignore the variable entirely (`src-tauri/src/settings/agent_access.rs`, one rule over `E2E_HONORED`). The
deeper fix — not persisting registry defaults as explicit choices — is a known settings-store follow-up (see
`src-tauri/src/settings/DETAILS.md`).

### Dev answers the terminal question for the app (`CLICOLOR_FORCE=1`)

For `pnpm dev` launches, when the wrapper's own stderr is a TTY and neither `CLICOLOR_FORCE` nor `FORCE_COLOR` is
already set, the wrapper exports `CLICOLOR_FORCE=1`. The app's logger can't work this out for itself: the Tauri CLI
spawns the dev app with a piped stderr and forwards the bytes to its own, so `is_terminal()` in the app says false in a
real terminal and can't tell one from `2> log.txt`, and the terminal log would never colorize. The wrapper is the last
process in the chain that still sees the real stderr. Stderr, not stdout, because that's where the app's log lines come
out, so `pnpm dev > log.txt` keeps its colors while `pnpm dev 2> log.txt` doesn't.

The same move happens one layer down: the Tauri CLI hands cargo `--color always`. Dev only, because a build launches no
app, and forcing color on the tools a build runs would put escape sequences into a captured `pnpm build > build.log`.
How the app reads it (and `NO_COLOR` outranking it): `src-tauri/src/logging/DETAILS.md` § "Terminal target column".

### A local release build signs like a release when it can

For a macOS `tauri build` that bundles, the wrapper reads `security find-identity -v -p codesigning` and the
`signingIdentity` in `src-tauri/tauri.macos.conf.json`, asks `local-release-signing.ts`, and passes what it returns as
one more `-c` overlay (Tauri merges `-c` files in order, so it lands after the caller's):

- **The Developer ID identity is in the keychain**: `Entitlements.release.plist` plus `macos/embedded.provisionprofile`
  as `Contents/embedded.provisionprofile`, the same pair the release pipeline's `sign` job adds. So a locally built
  release uses the real keychain grant store, the one users get (`docs/specs/agent-grants-plan.md` § 7).
- **It isn't**: `signingIdentity` becomes "Cmdr Dev" (ad hoc when that's missing too) with the empty
  `Entitlements.plist`, and one line says the build has no agent grant store. Why not the keys anyway: AMFI kills at
  launch a bundle that claims them without a profile listing its signing certificate (exit 137).
- **Untouched**: `--no-bundle` (CI's compile job and every E2E build sign nothing here), `CMDR_E2E_BUILD`, non-macOS,
  and an `APPLE_SIGNING_IDENTITY` naming another identity (Tauri honors that env over the config).

Proved on 2026-12-20 (macOS 27.2.1, Tauri CLI 2.13.1): `pnpm tauri build --target aarch64-apple-darwin --bundles app` on
a Mac with the Developer ID identity printed the signing line, and the bundle held exactly the three release keys and
the profile. How the signing and the profile fit together: `docs/guides/apple-signing-and-notarization.md` § "Notarizing
a local build".

## The llama-server fetch

`download-llama-server.go` runs from `src-tauri/build.rs` and puts the llama-server binaries where the build expects
them. In a linked worktree, when the main clone's `.version` is the one this script writes, it takes them from there
instead of the network: an APFS clonefile (`cp -c`), falling back to a plain copy, and downloading only when neither is
possible.

- **A copy, never a symlink into the main clone.** The Linux-E2E Docker container bind-mounts only the worktree, so a
  symlink pointing outside it dangles there and breaks the in-container build.
- **Each dylib is one real file, under the one name something loads.** Upstream ships `libllama.0.0.7815.dylib` plus the
  symlinks `libllama.0.dylib` and `libllama.dylib`, and the bundler copies symlinks as files, so keeping all three put
  every library in the app three times (11 MB). `llama-server` and the libraries refer to each other by the middle name
  only (`@rpath/libllama.0.dylib`, rpath `@loader_path`), so `placeUnderLoadedNames` reads the Mach-O load commands and
  renames each file to that.
  - It **refuses a release where a library would ship twice, or where nothing links a library**. The second is how
    backends opened at run time would look. In b7815 they're linked: `libggml` registers Metal, BLAS, CPU, and RPC from
    its own code, and its run-time search (`ggml-backend-reg.cpp`) only looks for `libggml-<name>*.so` files, which the
    release holds none of. (Verified on b7815, macOS 27.2: `otool -L`, upstream's source, and a start from inside the
    bundle that ran a model on Metal, 2027-01-02.)
  - Decision: real files over symlinks recreated after bundling. Why: nothing loads the other names, and the bundler
    signs and archives right after it copies, so there's no step to put links back in.
  - `.version` holds the release plus the layout's name (`Marker`), so a copy in another layout gets fetched again.
- **Signing is a separate subcommand, `sign`**, never part of the fetch. It codesigns each file (the binary and the
  dylibs) with `APPLE_SIGNING_IDENTITY`, hardened runtime, and a secure timestamp, and refuses unless `.version`
  matches. The fetch runs inside every build (from `build.rs` and `beforeBuildCommand`), so it must never see the
  identity: the release workflow's `sign` job calls `sign` after a compile it doesn't run itself
  (`docs/guides/releasing.md` § How a release build is split). The bundler copies these files in as resources and
  doesn't sign them, so unsigned ones fail notarization.
- **`LLAMA_SIGN_KEYCHAIN`** makes `sign` pass `codesign --keychain` explicitly, and `release-pipeline.yml` ALSO puts
  that keychain in the search list: the runner's launchd session can't reach the login keychain's key, and `--keychain`
  on its own doesn't work for a keychain outside the search list.

## The capture binary

No capture orchestrator (`i18n-capture.ts`, `marketing-shots.ts`, `marketing-clips.ts`) builds or picks a binary itself.
`capture-runtime.ts`'s `ensureE2eBinary` asks the check runner (`scripts/check.sh --ensure-e2e-binary`), which reuses
the Playwright lane's stamped binary when it matches the tree, builds it otherwise, and prints its path. The build
command and the fingerprint inputs stay in Go (`scripts/check/checks/e2e-build.go`), so the capture and the lane can't
disagree about staleness, and no entry point (`i18n:shots`, `i18n:shots:no-couple`, `i18n:shots:overflow`,
`marketing:shots`) can launch an old binary.

The Linux capture (`pnpm i18n:shots:linux`) follows the same rule on its own lane: `e2e-linux.sh` builds the Linux
lane's binary in Docker, always, and hands it over in `TAURI_BINARY`. `capture-host.ts` is where the two systems part.

One binary serves both runs. Every E2E build carries the capture instrumentation inert, and the launch turns it into a
capture with `CMDR_I18N_CAPTURE=1` beside `CMDR_E2E_MODE=1` (`src/lib/app-mode.ts`). The lane also runs the capture's
staging on that binary, with no camera and no `CMDR_I18N_CAPTURE`: `test/e2e-playwright/DETAILS.md` § "The i18n
capture's staging in the lane". The license passes need no build of their own either: `CMDR_MOCK_LICENSE` compiles into
`playwright-e2e` builds, and an E2E build never reaches a production server (`src-tauri/src/licensing/DETAILS.md`).

## The pre-capture countdown

Right before a capture spec starts driving the app, it fronts the Cmdr window and covers it in solid orange for three
seconds: a big "3, 2, 1" and a line like "This will take about 25 seconds." Whoever started the run is usually still
typing somewhere, and once Cmdr takes the front a stray letter, Tab, Enter, or Space would land in a pane. So while the
overlay is up, capture-phase listeners on `window` swallow keyboard and pointer input. Menu accelerators the OS handles
natively can slip through; accepted. Test-side DOM injection only, no app code:
`apps/desktop/test/e2e-playwright/capture-countdown-overlay.ts`, shared by `marketing-shots.spec.ts` (in its
`beforeEach`, fronted with `focusApp`) and `i18n-capture.spec.ts` (main pass only, fronted with `focusWindow`).

- **The orchestrator owns it.** `capture-countdown.ts`'s `startCaptureStopwatch` reads the stored estimate, words the
  line, and hands the spec `CMDR_CAPTURE_COUNTDOWN_S` / `CMDR_CAPTURE_COUNTDOWN_LINE`, plus
  `CMDR_CAPTURE_COUNTDOWN_ENDED_FILE`, where the spec stamps the moment the countdown ended. A lane run of the same spec
  sets none of them and never counts down.
- **It can't strand an orange window or dead input.** The spec removes the overlay and its listeners in a `finally`,
  then waits two animation frames so the first shutter can't catch it; and the page removes it by itself five seconds
  past the countdown even if the test process is gone.
- **The estimate** lives at `~/Library/Caches/com.veszelovszki.cmdr-capture/estimates.json`, per kind (`marketing`,
  `i18n`, `i18n-overflow`, `i18n-overflow-worst-case`; the overflow passes run only the main pass, so they'd skew the
  full run's figure). Machine-wide, so a fresh worktree doesn't restart from the seed; deleting it only costs one run
  with the seed. The stopwatch runs from that stamp to the green finish; a failed run, or one with no stamp, never
  calibrates. A run more than 20% off the stored figure replaces it outright (the next run looks like the last, so no
  averaging).
- **Why marketing counts down only after the index settles**: a cold index reconciles for about five minutes
  (`docs/guides/screenshots.md` § "When it waits"). The spec's `beforeEach` runs `waitForIndexedSizes` first, then the
  countdown, so "hands off" comes right before the shoot. ❌ Don't add an orchestrator-side index check instead: right
  after launch the old index reads `fresh` over MCP before the reconcile starts, so such a check passed at once and the
  countdown came five minutes early (2026-10-26). And because the clock starts at the countdown's end, no wait before it
  can teach the estimate the reconcile (that same run stored 324 s for a 25-second shoot).

## The capture guard

`capture-runtime.ts`'s `createTrackedArtifactGuard` is why a half-finished i18n capture can't leave the repo claiming a
full one happened. `i18n-capture.ts` wraps the two tracked artifacts the run rewrites, `capture-report.json` and
`capture-skipped.json`, which is what the message-screenshot couplings read: a partial report would name surfaces the
run never photographed, and the repo would treat that as true. The screenshots themselves aren't guarded (regenerable),
and an overflow pass writes to its own gitignored subdir, so it guards nothing at all.

The shape is snapshot → run → `earn()` only on a complete green finish, with `restoreUnlessEarned()` on `process.exit`
putting the previous contents back (removing a file that wasn't there before). An untouched file is left alone so a
green-but-identical run doesn't churn mtimes, and the snapshot is dropped either way so a second call can't undo a later
write.

`earn()` is also where `i18n-capture.ts` runs `oxfmt` over the two artifacts. The spec writes them with plain
`JSON.stringify(…, 2)`, which oxfmt reflows, so without that step every capture run hands the next `pnpm check` a format
diff in a tracked file nobody hand-edited. Formatting AFTER `earn()` keeps the guard honest: a rolled-back run restores
the old bytes and never reformats anything.

**A DELETED surface leaves the report by hand.** The main pass builds its map from `{}`, but the license and FDA passes
load the committed report and merge into it, so a surface that no longer exists anywhere (a dialog case that was
removed) survives until the next full main capture — and until then the report describes a screen the app can't show.
`message-screenshots-fresh` can't tell a surface the app no longer shows from one it does, so nothing surfaces it.
Deleting the surface's object out of `capture-report.json` is safe and is what the next full run would do. Follow it
with `pnpm i18n:couple`, which moves each of its keys to the next surface it appeared on, or clears the coupling;
without that, the check fails on every `@key.screenshot` still naming the deleted PNG.

**A DROPPED key can leave the report by hand too.** When `message-screenshots-fresh` warns about keys "the capture
report still names but the catalogs dropped", deleting exactly those strings from each surface's `keys` (then
`pnpm exec oxfmt` on the report) is what the next full run would do for them. It doesn't refresh the screenshots, which
still show the old UI, so a UI change that dropped keys still wants a real `pnpm i18n:shots`.

## The defaults manifest

`gen-analytics-defaults.ts` writes `apps/analytics-dashboard/src/lib/server/settings-defaults.gen.json`: what a fresh
install runs with, per released app version, for exactly the keys the heartbeat's config shape can carry. The dashboard
joins it on `app_version` to tell "the user is on the default" apart from "the setting didn't exist in that build".

Four things about it are load-bearing:

- **The registry is PARSED, not imported.** `definitions/appearance.ts` pulls in `#lib/intl`, whose `messages.svelte.ts`
  is rune-compiled, so a bare `node` import can't evaluate the registry. Reading the definition objects off the
  TypeScript AST needs no Svelte toolchain, and it works against a `git show` of a release tag, which is what makes
  `--backfill` able to reconstruct the history from the tags.
- **`next` is not a version.** Between releases `package.json` still holds the LAST shipped version, so keying the
  working tree's snapshot by it would rewrite an entry that describes a release already in the field. `next` holds the
  unreleased state, is never resolved against, and `scripts/release.sh` promotes it under the real version number.
- **`promotedThrough` records every promote, entry or not.** `promote()` writes an entry only when a default moved, so a
  release that changed nothing leaves `versions` exactly as a skipped promotion would; the stamp is how
  `settings-defaults` tells them apart. Promote on a tree whose settings match the release: a later working tree records
  defaults that release never shipped. `--backfill` stamps the newest tag it could read.
- **`stateKeys` comes from the registry's typed tag, never an id's spelling.** Settings marked `kind: 'state'`
  (remembered UI or onboarding state: hint flags, nudge stamps, the onboarding answers) are listed, sorted, so the
  dashboard can count them as a funnel and keep them out of settings adoption. Only the string literal `'state'` counts;
  the parser ignores a computed value. Every write (plain run, `--promote`, `--backfill`) refreshes the list from the
  working tree through `mergeStateKeys`: a key the registry still has follows the registry (untagging reclassifies it),
  and a recorded key the registry no longer has stays, because installs on older builds keep sending a retired flag. The
  list is version-independent: `kind` is a property of the key, not of a release.

The two locale generators emit `#[rustfmt::skip]`, so they own their layout and need no Rust toolchain.

## Setting link names

`gen-setting-links.ts` writes `apps/website/src/lib/setting-links.generated.json`: every setting with a row in the
Settings window, by section, with its English label. The website's page for setting links shows them
(`apps/website/DETAILS.md` § Links to a setting).

- It parses the registry through the defaults manifest's helpers, for the same reason, and throws on an entry it can't
  read, so a setting never drops off the page unnoticed.
- "Has a row" means not `hidden`, and not behind a capability only debug builds have (`DEV_BUILD_CAPABILITIES`). A
  setting that only some OSes show is in.
- A label with a `{platform, select}` block keeps an OS's own wording only where it differs.
- A section name that matches no `settings.section.*` title is an error: the registry holds the name as an id, and the
  page shows it as the title.

## The frontend SBOM plugin

`vite-frontend-sbom.ts` is a Vite plugin `vite.config.js` loads only under `CMDR_FRONTEND_SBOM=1`, in the client build
only. It writes `build/sbom/frontend.cdx.json`: the npm packages whose code the bundle holds, plus the ones a plugin
inlines without a traceable import (today `@iconify-json/lucide`). The release workflow's `sbom` job sets the flag;
every other build leaves it unset, so the shipped app carries no SBOM. `docs/guides/releasing.md` § Provenance and SBOM
attestations.

## Translator tools

What a translator agent runs, beside the brief (`pnpm i18n:brief`), the per-locale check (`pnpm i18n:check-locale`), and
the repo-wide single-pass catalog validator (`i18n-check-catalogs.ts` / `pnpm i18n:check-catalogs`, invoked by the Go
runner's `desktop-i18n-catalogs` check over a single `withCatalogCache` pass across all 12 `i18n-check-*.ts` check
modules). Flags and output: `docs/i18n/termbase.md` § Tooling; the translator-facing rules:
`docs/i18n/translator-instructions.md`.

- **`i18n-apply.ts`** (+ `-lib.ts`, `pnpm i18n:apply`): writes a values file into one or more locales' catalogs and
  stamps each key from its source's current English. It plans the whole batch first and writes nothing when one value
  fails, judging each with the ERROR-class checks' own pure functions (`parityDetail`, `icuError`,
  `platformSelectIssues`, `platformPluralDetail`), so it can't disagree with `i18n:check-locale`. Files are written in
  the shape `sync-locale-keys.ts` writes (`JSON.stringify`, two spaces), through a temp file and a rename.
  `{ "keep": true }` restamps an unchanged translation without a retype.
- **`i18n-apply-terms.ts`** (+ `-lib.ts`, `pnpm i18n:apply-terms`): patches `terms.json`, `concepts.json`, or a
  `concepts-proposed.json` and validates the result with `i18n-check-termbase.ts`'s own validators, refusing only the
  problems the patch adds. Writes through `JSON.stringify` then oxfmt, which reproduces an oxfmt-formatted termbase byte
  for byte (verified on every `terms.json` and `concepts.json`, 2026-11-13), so only the patched lines move. New IDs go
  last: the files aren't sorted, and the homemade scripts that re-sorted them churned hundreds of lines.
- **`i18n-term.ts`** (`pnpm i18n:term`): every concept a word names, with its sense, boundaries, `distinct` neighbors'
  senses, and each language's ruling (`rulingParts` in `i18n-termbase-lib.ts`, the brief's own renderer). `--key` shows
  which concepts a key's English hits and which a `notMatch` keeps out.
- **`i18n-pile.ts`** (+ `i18n-pile-lib.ts`, `pnpm i18n:pile`): the reference-pile recipes of
  `docs/i18n/reference-pile/how-to-mine.md` as one lookup: macOS joined by key, every TBX sense with its definition, the
  gettext catalogs by `msgid` with mnemonics ignored, Total Commander in reverse only (it has no English side). Reads
  whole files (the 63 MB German TBX parses in about half a second), no index.
- **`i18n-pile-fetch.ts`** (`pnpm i18n:pile-fetch [--lang …]`): fetches the GNOME and KDE desktop catalogs the
  `linuxGnome` / `linuxKde` branches cite (Seahorse, gnome-keyring, GNOME Settings; `kconfigwidgets6`, `kxmlgui6`,
  KWallet, KWalletManager, System Settings, the keyboard and shortcuts KCMs, `plasma-desktop._json_` for KCM names) into
  the pile's `<folder>/gnome-desktop/` and `kde-desktop/`, which `i18n:pile` reads as Linux evidence. Three translator
  waves had `curl`ed them by hand; an error page never lands (`looksLikePo`).
- **`i18n-values.ts`** (`pnpm i18n:values`): read-only, the current values of `--keys` / `--keys-file` / `--stale` in
  one or more locales, branch by branch beside the English, marking stale keys and branches still in English; an overlay
  prints its base beside it. Replaces the `dump.ts` / `node -e` dumps translators wrote when a per-OS brief was too big
  to read.
- **`i18n-repo-lib.ts`**: git, the main clone (from `--git-common-dir`, so a worktree finds the pile without anyone
  naming the main clone's path), the per-language, per-run working directories under `_ignored/i18n-work/`
  (`newWorkDir`, `latestWorkDir`: the brief writes `keys.txt` there and `i18n:apply` reads `values.json` from the
  newest), each tag's pile folders (`pt` → `pt-BR`), `--changed-since`'s merge-base English, and one-key-per-line list
  files. Every i18n CLI goes through it.

Decision: `i18n:apply` takes several locales (`--lang a,b` / `all`) but writes all or none. **Why:** one translator
working a 13-locale batch needed 13 calls (the worktree guard refuses a shell loop), while a fan-out's parallel
translators still each pass only their own tag, so they can't race; all-or-none keeps a multi-locale run from landing
half. An overlay in the same call as its base (`es-419` with `es`) is planned after it, against the base's planned text,
in whichever order they're named: checked against the text on disk, a fresh fork got the old `sourceHash` and read as
stale, and the identical-to-its-base rule judged the wrong words. Decision: a per-OS entry may omit branches, which keep
what that OS reads now. **Why:** the `macos` branch stays as it is unless it's wrong
(`docs/i18n/translator-instructions.md`, Per-OS values), and the homemade scripts each retyped it, or rebuilt it from
helpers, to change the other two.

Two i18n checks read a reasoned allowlist JSON beside them: `i18n-term-consistency-allowlist.json` (accepted splits) and
`i18n-quoted-labels-allowlist.json` (a quote naming another app's control on one OS branch,
`docs/guides/i18n-translation.md` § "A quote must copy the label it names, unless it names another app's"). Decision: an
entry exempts one finding by key, OS branch, and quoted label, never a whole key. **Why:** the same key's other branches
still quote Cmdr's own labels, and a key-wide mute would hide a later real mismatch there.

## Key decisions

- **Pure helpers in `instance-id.ts`, side effects in `tauri-wrapper.ts`.** The sanitizer, identifier composer,
  port-file writer, and config-payload builder are all unit-testable in isolation. The wrapper is ~200 lines of obvious
  orchestration. Touching either side without breaking the other is the goal.
- **Generated `tauri.instance.json` lives in `$TMPDIR`, not the repo.** A crashed wrapper leaves the file behind;
  tracked space is sacred and `/tmp` self-prunes on macOS, so `.gitignore` needs no entry.
- **The dev-title worktree label rides a Vite `define`, not IPC.** For dev launches the wrapper exports
  `CMDR_WORKTREE_LABEL` (the `--worktree` slug, `"main"` for a `-m` main-clone run, or the worktree directory name for a
  plain dev launch from a worktree); `resolveWorktreeLabel` in `instance-id.js` is the pure resolver. `vite.config.js`
  bakes it into the `__CMDR_WORKTREE_LABEL__` compile-time constant (mirroring `__CMDR_E2E_BUILD__`), and
  `src/lib/app-mode.ts`'s `decorateMainWindowTitle` wraps it around the dev title bar, e.g.
  `(colorful-tags) DEV MODE - … - DEV MODE (colorful-tags)`. Skipped under E2E (so E2E titles stay unmarked by a label)
  and never set for prod. A dev-only cosmetic, so no Rust/IPC surface.
- **Ephemeral Vite + tauri-MCP ports are picked by the wrapper** via `net.createServer().listen(0)`, NOT by the
  consumers, because the wrapper knows the data dir and can write the port file BEFORE the consumer spawns. The race
  window (close → spawn → bind) is mitigated per-consumer: Vite uses `strictPort: true` so any collision is loud, and
  the Tauri-MCP plugin gets a post-bind connect-check on the Rust side that warns on mismatch.

## Type drift

`check-type-drift-lib.ts` compares each exported hand-written type with the wire type of its name in `bindings.ts`:
fields, values, union members, and what may be absent. Three lists hold what a name alone can't decide:

- `RENAMED`: the frontend's name for a wire type it mirrors. Still compared.
- `FRONTEND_TYPES`: types the frontend made up, like a wrapper's handle, or a command's answer and refusal in one value.
  Rust sends no such type.
- `UNEXPORTED`: types Rust sends by a command the bindings can't describe, each with the reason. ❗ These CAN drift
  unseen. Today that's the error report preview, whose manifest holds free-form values and elided fields.

An alias of a type imported from the bindings (`export type X = WireType`) needs no entry: nothing in it is written by
hand. **Prefer that, or a re-export, to a second copy of the fields.** A type a generic or streaming command sends gets
into the bindings through `.typ::<…>()` in `src-tauri/src/ipc.rs`, so it's no reason for an entry either.
