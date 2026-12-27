# Desktop build / dev scripts

Composition layer for `pnpm dev` / `pnpm build`. Owns the instance-isolation primitive (`CMDR_INSTANCE_ID`) at the
launch boundary and the llama-server fetch.

## Module map

- **`tauri-wrapper.ts`**: what `pnpm dev` / `pnpm build` call. Resolves `CMDR_INSTANCE_ID`, reserves ephemeral ports
  (Vite + tauri-MCP bridge), writes the generated `tauri.instance.json` to `$TMPDIR`, exports env, spawns Tauri.
  Dev-only: `CMDR_VIRTUAL_MTP` appends `--features virtual-mtp` (`docs/tooling/virtual-mtp.md`)
- **`instance-id.ts`**: the wrapper's pure helpers. **`local-release-signing.ts`**: how a local macOS release build
  signs (Developer ID plus the release entitlements and profile when that identity is here, else "Cmdr Dev"; DETAILS)
- **`download-llama-server.go`**: build-time llama-server downloader, invoked from `src-tauri/build.rs`
- **`check-type-drift.ts`** (+ `-lib.ts`): hand-written types drifting from `bindings.ts`. DETAILS § "Type drift"
- **`gen-shipped-locales.ts`** (+ `-lib.ts`): the Rust locale resolver's tables: shipped catalogs with their CLDR
  scripts, plus `cldr-core`'s parent-locale overrides (`pnpm intl:shipped-locales`, `shipped-locales-fresh`)
- **`gen-native-strings.ts`** (+ `-lib.ts`): the catalog subset Rust draws itself (`menu.`, window title,
  already-running alert), plus the Finder menu item's titles. `pnpm intl:native-strings`, guarded by
  `native-strings-fresh`
- **`gen-explorer-labels.ts`** (+ `-lib.ts`): the same item's text for Explorer's handler DLL.
  `pnpm intl:explorer-labels`, guarded by `apps/desktop/src-tauri/src/intl/explorer_labels_test.rs`
- **`gen-boot-guard-lib.ts`**: the old-WebKit block screen's strings, spliced in by `vite.config.js` (nothing
  committed). `src/lib/utils/DETAILS.md` § Old-WebKit boot guard
- **`vite-webkit-floor.ts`**: fails a build Safari 15.4 can't run (regex, API, CSS: `vite-webkit-*-floor.ts`)
- **`svelte-runes-mode.ts`**: forces runes mode on every `src/` component and fails the build on one compiled as legacy
  (`src/DETAILS.md` § Runes mode everywhere)
- **`precompress-demo.ts`**: the demo's `.br` files; **`demo-sample-docs/`**: its sample PDFs' sources
  (`src/lib/demo/DETAILS.md`)
- **`i18n-*.ts`**: catalog lib, single-pass catalog validator (`i18n-check-catalogs.ts`, `pnpm i18n:check-catalogs`),
  per-locale runner (`i18n-check-locale.ts`), generators, key sync, translator tools (DETAILS § "Translator tools"),
  per-OS blocks (`src/lib/intl/DETAILS.md`)
- **`gen-analytics-defaults.ts`** (+ `-lib.ts`): per-version settings-defaults manifest (`pnpm analytics:defaults`,
  `settings-defaults`); DETAILS § "The defaults manifest"
- **`gen-setting-links.ts`** (+ `-lib.ts`): setting names for the website's `/go/settings/` page (`pnpm settings:links`,
  `setting-links-fresh`); DETAILS § "Setting link names"
- **`marketing-shots.ts`** / **`marketing-clips.ts`**: brand stills and website clips via `marketing-launch.ts`;
  `docs/guides/screenshots.md`, `docs/guides/product-clips.md`
- **`capture-runtime.ts`**: capture launch primitives + `createTrackedArtifactGuard` (DETAILS § "The capture guard").
  `capture-countdown.ts`: pre-capture countdown (DETAILS § "The pre-capture countdown"). `screenshot-store.ts`,
  `-ocr.ts`, `-privacy.ts`, `-text-match.ts`, `-placement.ts`: translator PNG store + OCR check. `capture-platforms.ts`,
  `capture-host.ts`, `supplement-coupling.ts`: Linux's own pictures (`src/lib/intl/messages/DETAILS.md`)
- **`e2e-linux.sh`** + `e2e-linux-in-container.sh`, `e2e-linux-fixtures.sh`, `e2e-linux-i18n-shots.sh`: Linux Docker
  E2E; **`check-e2e-slices.ts`**: its CI slices miss no test (`test/e2e-linux/DETAILS.md`); **`e2e-windows.sh`**: the
  Windows smoke (`test/e2e-playwright/DETAILS.md` § "The Windows arm")
- **`style-dump-compare.ts`** / **`style-dump-codemod.ts`** (+ `-lib.ts`): diff two style dumps, report 16px text,
  delete proven-redundant type declarations (`test/e2e-playwright/DETAILS.md` § "The style dump")

Wrapper architecture, decisions, instance-isolation reference: `DETAILS.md`, `docs/tooling/instance-isolation.md`.

## Must-knows

- **Scripts are TypeScript run directly by Node** (`node scripts/foo.ts`), via Node 25 native type stripping. Sibling
  imports MUST carry `.ts` (`from './instance-id.ts'`); no emitting syntax (`enum`/`namespace`/parameter
  properties/decorators). `console` is allowed via `eslint.config.js`. Updating a filename requires updating callers in
  `scripts/check/` and `package.json`.
- **Don't bypass the wrapper.** Raw `cargo tauri dev` / `cargo build` skips env composition AND `beforeBuildCommand`
  (llama-server download + frontend build), launching with the prod identifier or no embedded frontend.
- **`pnpm dev` refuses to run in the main clone** (`--git-dir` == `--git-common-dir`, `isMainWorkingTree`): always dev
  from a worktree. `build` is exempt; override with `--allow-main` / `-m`.
- **Generated `tauri.instance.json` lives in `$TMPDIR`, not the repo**, so a crashed wrapper (`SIGKILL`/OOM) never
  pollutes tracked files and `/tmp` self-prunes. Don't move it into the repo.
- **`download-llama-server.go` copies binaries from the main clone in a worktree when `.version` matches**, ❌ never a
  symlink (dangles inside Linux-E2E bind mounts). Signing is the `sign` subcommand, ❌ never the fetch. DETAILS § "The
  llama-server fetch".
- **`--worktree` slug isn't checked against the dir.**
- **`instance-id.ts` is stdlib-only** (`node:net`/`fs`/`os`/`path`/`child_process`); new helpers need default args so
  existing wrapper callers keep working.
