#!/usr/bin/env node
/**
 * One-shot orchestrator for the i18n screenshot-capture loop.
 *
 * Mirrors the manual single-spec recipe (see `test/e2e-playwright/DETAILS.md`)
 * but wraps the whole lifecycle so capture is a single command:
 *   1. warn if another Cmdr is up (we never kill a foreign instance), and wait
 *      for the front position to clear.
 *   2. get the E2E binary for the current tree from the check runner
 *      (`ensureE2eBinary`), which builds it only when the one on disk is stale.
 *      It's the Playwright lane's own binary: every E2E build carries the capture
 *      instrumentation, inert until the spec enables it (see
 *      `messages.svelte.ts`), so there is no capture build of its own.
 *   3. create a fresh fixture tree, and start the stopwatch behind the main
 *      pass's three-second hands-off countdown (`capture-countdown.ts`).
 *   4. launch the binary (E2E mode plus `CMDR_I18N_CAPTURE=1`, which marks the
 *      run with the yellow `SCREENSHOT` title bar; unique socket) and wait for
 *      its socket.
 *   5. run ONLY `i18n-capture.spec.ts` (via the `i18n-capture` shard kind),
 *      which drives the surfaces, records keys, and writes the screenshots +
 *      `screenshots/capture-report.json`.
 *   6. stop ONLY the app WE launched (its pid), always, even on failure.
 *   7. on a green finish, copy the PNGs into the main clone's folder, the
 *      machine-wide store, so they outlive a worktree (`screenshot-store.ts`).
 *
 * On Linux the same run happens inside the E2E container, started by
 * `pnpm i18n:shots:linux` (`e2e-linux.sh --i18n-shots`), and keeps only the pictures
 * of texts that read differently there. What each system answers differently:
 * `capture-host.ts`.
 *
 * Usage:
 *   pnpm i18n:shots                        # capture, then write the `@key.screenshot` couplings
 *   pnpm i18n:shots:no-couple              # capture only; `pnpm i18n:couple` writes the couplings later
 *   pnpm i18n:shots:overflow               # pseudolocale OVERFLOW pass (= --locale en-XA)
 *   pnpm i18n:shots:overflow --worst-case  # WORST CASE: pseudolocale + 150% zoom + min window size
 *
 * The `--locale <tag>` axis (default `en`) switches the capture to an OVERFLOW
 * pass: it generates the locale (en-XA), the driver switches the app to it, the
 * screenshots land in a SEPARATE `screenshots/overflow/` dir, and a DOM clip scan
 * writes `overflow/overflow-report.md`. An overflow pass never touches the
 * coupling artifacts (`capture-report.json` / `@key.screenshot`) and runs only
 * the main capture pass. See `docs/guides/i18n.md` § Pseudolocale.
 *
 * `pnpm i18n:shots` is the single entry point for a fresh end-to-end refresh;
 * reach for it after a UI change. Every entry point goes through step 2, so none
 * can run a stale binary: the runner owns the build command and the stamp that
 * decides whether a rebuild is due, and the Playwright lane asks it the same
 * question.
 *
 * Extending to more surfaces: add a staging block to `i18n-capture.spec.ts`
 * (stage → setSurface → rerender → screenshot → dump) and re-run this. No change
 * here is needed.
 */

import { spawn, spawnSync } from 'node:child_process'
import type { ChildProcess, SpawnSyncOptions } from 'node:child_process'
import { readFileSync, readdirSync, rmSync, statSync, writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import {
  waitForFrontPositionToClear,
  waitForSocket,
  warnIfForeignCmdr,
  createTrackedArtifactGuard,
} from './capture-runtime.ts'
import { startCaptureStopwatch } from './capture-countdown.ts'
import { captureHost } from './capture-host.ts'
import { mergeOcrText, readWithTesseract, refreshOcrText } from './screenshot-ocr.ts'
import { publishScreenshots, screenshotStoreDir } from './screenshot-store.ts'
import { keepPlaced, placeSupplementKeys, trimToOwnText } from './supplement-coupling.ts'
import { readCatalogs } from './couple-screenshots.ts'
import { BASE_LOCALE, resolveMessagesRoot } from './i18n-catalog-lib.ts'
import type { CaptureReport } from './screenshot-placement.ts'
import type { SupplementPlatform } from './capture-platforms.ts'
import type { CaptureKind } from './capture-countdown.ts'
import { pinUiLanguage } from '../test/e2e-shared/pin-locale.ts'

const here = dirname(fileURLToPath(import.meta.url))
const desktopDir = join(here, '..')
/** What this system photographs and how it launches the app (`capture-host.ts`). */
const host = captureHost(process.platform, process.env)
/**
 * Where this run's artifacts land, mirroring `i18n-capture-config.ts`'s split so
 * an overflow pass is judged against its own directory rather than the coupling
 * one. Used by the completeness check at the end of the run. A system beside macOS
 * keeps its whole set in a folder of its own (`capture-platforms.ts`).
 */
const screenshotsBaseDir = join(desktopDir, 'src', 'lib', 'intl', 'messages', 'screenshots', host.supplement?.id ?? '')

/**
 * `--locale <tag>` axis. Default `en` is the normal coupling capture (writes
 * `@key.screenshot` via `i18n:couple`). Any other tag (e.g. `en-XA`, the
 * pseudolocale) is an OVERFLOW pass: the driver switches the app to that locale,
 * screenshots land in a SEPARATE `screenshots/overflow/` dir, and a DOM clip scan
 * writes `overflow/overflow-report.md`. An overflow pass never touches coupling
 * artifacts and runs only the `main` capture pass (the mock-license/FDA passes
 * are coupling-only). `pnpm i18n:shots:overflow` is this with `--locale en-XA`.
 */
const localeIdx = process.argv.indexOf('--locale')
// `argv.at(localeIdx + 1)` is `string | undefined`: undefined when `--locale` is
// the last arg, so the guard below stays meaningful (not a dead branch).
const localeArg = localeIdx >= 0 ? process.argv.at(localeIdx + 1) : 'en'
if (localeArg === undefined || localeArg.startsWith('--')) {
  throw new Error('`--locale` needs a tag, e.g. `--locale en-XA`')
}
const captureLocale = localeArg
const isOverflow = captureLocale !== 'en'
// `--worst-case` (only meaningful in an overflow pass) stresses layout the
// hardest: on top of the pseudolocale, the driver sets the UI zoom to its max
// (150%) AND resizes each captured window to its minimum allowed size before the
// shot + clip scan. Output lands in a SEPARATE `overflow/worst-case/` dir so it
// never overwrites the default-size overflow shots. This is the maximal-overflow
// scenario a translator must fit. `pnpm i18n:shots:overflow --worst-case`.
const wantWorstCase = process.argv.includes('--worst-case')
/** Which stored estimate the countdown shows and calibrates: each pass shape runs a different length. */
const captureKind: CaptureKind = wantWorstCase ? 'i18n-overflow-worst-case' : isOverflow ? 'i18n-overflow' : 'i18n'

/** This run's screenshot dir and report path, matching the spec's own three-way split. */
const screenshotsDir = wantWorstCase
  ? join(screenshotsBaseDir, 'overflow', 'worst-case')
  : isOverflow
    ? join(screenshotsBaseDir, 'overflow')
    : screenshotsBaseDir
const reportPath = join(screenshotsDir, 'capture-report.json')
if (wantWorstCase && !isOverflow) {
  throw new Error(
    '`--worst-case` only applies to an overflow pass; use it with `--locale en-XA` (or `pnpm i18n:shots:overflow --worst-case`)',
  )
}
// An explicit socket override (rare); otherwise each pass derives its own unique
// per-launch socket in `launchAndCapture` so a parallel dev/E2E session in
// another worktree can never collide and relaunches don't race a stale bind.
const SOCKET_OVERRIDE = process.env.CMDR_PLAYWRIGHT_SOCKET

function run(cmd: string, args: string[], opts: SpawnSyncOptions = {}) {
  const res = spawnSync(cmd, args, { cwd: desktopDir, stdio: 'inherit', ...opts })
  if (res.status !== 0) {
    throw new Error(`${cmd} ${args.join(' ')} exited ${String(res.status)}`)
  }
}

// A fresh, isolated data dir for the capture run. The app resolves its
// tauri-plugin-store (settings, license, favorites) and all other persisted
// state from `CMDR_DATA_DIR` (see `src-tauri/src/settings/loader.rs` /
// `config.rs`); with no override it falls back to the OS default, which is the
// DEVELOPER'S REAL PROD STORE. Captures must NOT depend on personal settings:
// a translator screenshot is canonical only from DEFAULT settings, and a
// settings-gated surface (the Quick Look hint, suppressed in David's real
// store) must render. So every launch gets the same fresh mktemp dir, removed
// on exit. Created lazily on first launch; reused across the multi-launch
// passes so they share one default-settings baseline.
let captureDataDir: string | null = null
function ensureCaptureDataDir() {
  if (captureDataDir == null) {
    captureDataDir = host.makeDataDir()
    // Where a capture writes a managed policy for the surfaces that photograph one. Absent until
    // then, which reads as no policy. On `process.env` so the app and the spec both inherit it.
    process.env.CMDR_MANAGED_PREFS_FILE = join(captureDataDir, 'managed-prefs.plist')
    // Default settings except the language, which is pinned: the app resolves it
    // from the machine's preference list, so a capture on a non-English Mac would
    // photograph every coupling screenshot in that language. The overflow pass
    // switches locale on the RUNNING app and is unaffected.
    pinUiLanguage(captureDataDir)
    console.log(`[i18n-capture] isolated data dir at ${captureDataDir} (default settings, language pinned to en)`)
  }
  return captureDataDir
}
function cleanupCaptureDataDir() {
  if (captureDataDir == null) return
  try {
    rmSync(captureDataDir, { recursive: true, force: true })
  } catch {
    /* best-effort; /tmp self-prunes */
  }
  captureDataDir = null
}
process.on('exit', cleanupCaptureDataDir)

/**
 * The files a coupling run rewrites that git tracks. A supplement reads its own images, so its text
 * is one; its skip list isn't (`screenshots/.gitignore`), since it repeats the macOS one.
 */
const TRACKED_ARTIFACTS = ['capture-report.json', host.supplement === null ? 'capture-skipped.json' : 'ocr-text.json']

/**
 * Only a run that finishes green keeps its rewrite of the files in
 * `screenshots/` that git TRACKS. The PNGs beside them are gitignored and
 * regenerable, and an overflow pass writes to its own gitignored subdir, so it
 * guards nothing and those files are the whole tracked surface. Mechanism and why
 * on `exit`: `capture-runtime.ts`.
 */
const trackedArtifacts = createTrackedArtifactGuard(screenshotsBaseDir, isOverflow ? [] : TRACKED_ARTIFACTS)
process.on('exit', () => {
  const restored = trackedArtifacts.restoreUnlessEarned()
  if (restored.length > 0) {
    console.warn(
      `[i18n-capture] run did not finish green, so its rewrite of ${String(restored.length)} tracked artifact(s) was rolled back. ` +
        'A partial report would make the couplings claim surfaces this run never photographed.',
    )
  }
})

let appProc: ChildProcess | null = null
// Stop ONLY the app process THIS script launched, never a broad
// `pkill -f 'target.*Cmdr'`: that pattern matches any worktree's running Cmdr
// (dev or E2E) and would clobber a parallel session. We spawn the binary
// ourselves, so `appProc.pid` is the exact process to signal. Best-effort and
// idempotent (SIGTERM a gone pid throws ESRCH, which we swallow).
function killApp() {
  if (appProc?.pid == null) return
  try {
    process.kill(appProc.pid, 'SIGTERM')
  } catch {
    /* already gone */
  }
  appProc = null
}
process.on('exit', killApp)
process.on('SIGINT', () => {
  killApp()
  process.exit(130)
})

/**
 * Stops the app and waits for it to actually be gone (up to `timeoutMs`).
 *
 * Every pass relaunches against the same data dir, and only one Cmdr may hold that dir's instance
 * lock at a time (`src-tauri/src/instance_lock.rs`). Overlapping two launches still works (the new
 * process retries), it just stalls the next pass for the length of the retry window, so we wait
 * out the SIGTERM instead. If the wait times out we carry on and let the lock's retry cover it.
 */
async function killAppAndWait(timeoutMs = 10000): Promise<void> {
  const proc = appProc
  killApp()
  if (proc?.pid == null || proc.exitCode !== null || proc.signalCode !== null) return
  await new Promise<void>((resolve) => {
    const timer = setTimeout(resolve, timeoutMs)
    proc.once('exit', () => {
      clearTimeout(timer)
      resolve()
    })
  })
}

/**
 * Formats the tracked artifacts a green run just rewrote.
 *
 * The capture spec writes them with plain `JSON.stringify(…, 2)`, which oxfmt
 * reflows (a short `keys` array collapses onto one line), so without this every
 * run hands the next `pnpm check` a diff in a file nobody hand-edited. Same
 * reason the coupler formats its coverage report.
 *
 * Called AFTER `earn()` on purpose: a run that didn't finish has its old bytes
 * put back, and reformatting before that would rewrite what the guard is about
 * to restore. An overflow pass never gets here (`main` returns earlier), which
 * is right: its output is gitignored.
 */
function formatTrackedArtifacts(): void {
  const paths = TRACKED_ARTIFACTS.map((name) => join(screenshotsBaseDir, name))
  const fmt = spawnSync('pnpm', ['exec', 'oxfmt', ...paths], { cwd: desktopDir, stdio: 'inherit' })
  if (fmt.status !== 0) {
    console.warn(
      '[i18n-capture] oxfmt did not exit cleanly on the tracked artifacts; run `pnpm exec oxfmt` on them manually.',
    )
  }
}

/** One launch with a mock the app reads at startup, and the surfaces only that launch can stage. */
interface MockPass {
  env: Record<string, string>
  label: string
  surfaces: string[]
}

/**
 * PER-LAUNCH mock passes. Each carries an env the app reads once at startup,
 * and the spec (keyed by `CMDR_I18N_CAPTURE_PASS`) captures only that pass's
 * surface and MERGES into the report the main pass wrote. The E2E binary
 * honors both mocks: `CMDR_MOCK_LICENSE` compiles into `playwright-e2e` builds,
 * and `CMDR_MOCK_FDA` into every build. `CMDR_MOCK_LICENSE` values per
 * `app_status.rs::get_mock_status`.
 *
 * `surfaces` is what each pass MUST end up contributing to the report. It's the
 * completeness contract: these launches are the only way their surfaces can be
 * captured, so a pass that silently doesn't run is otherwise invisible in a
 * green report. Keep it in sync when a pass gains or loses a surface.
 */
const MOCK_PASSES: MockPass[] = [
  // License states (paid About, perpetual About, commercial reminder, expired).
  { env: { CMDR_MOCK_LICENSE: 'commercial' }, label: 'license:commercial', surfaces: ['about-commercial'] },
  { env: { CMDR_MOCK_LICENSE: 'perpetual' }, label: 'license:perpetual', surfaces: ['about-perpetual'] },
  { env: { CMDR_MOCK_LICENSE: 'personal_reminder' }, label: 'license:reminder', surfaces: ['commercial-reminder'] },
  { env: { CMDR_MOCK_LICENSE: 'expired' }, label: 'license:expired', surfaces: ['expiration'] },
  // FDA-variant onboarding step 1 (the default macOS launch already grants FDA,
  // so these drive the not-yet-granted / denied banner copy).
  ...(host.hasFullDiskAccess
    ? [
        { env: { CMDR_MOCK_FDA: 'notgranted' }, label: 'fda:notgranted', surfaces: ['onboarding-fda-notgranted'] },
        { env: { CMDR_MOCK_FDA: 'denied' }, label: 'fda:denied', surfaces: ['onboarding-fda-denied'] },
      ]
    : []),
]

async function main() {
  // Coexisting with a running Cmdr is safe (PID-scoped teardown, window-ID-scoped
  // capture); just warn, since a busy screen can spoil separate-window shots.
  warnIfForeignCmdr('[i18n-capture]')
  await waitForFrontPositionToClear('[i18n-capture]')

  if (isOverflow) {
    // Generate the target locale BEFORE getting the binary: the frontend's catalog
    // glob (`messages/*/*.json`) is eager and resolved at BUILD time, so the locale
    // dir must exist on disk when the binary is compiled or the runtime can't
    // switch to it. Only `en-XA` (the pseudolocale) is generable today, and the E2E
    // build fingerprint covers its gitignored dir, so a binary that predates it
    // reads as stale below.
    if (captureLocale === 'en-XA') {
      console.log(`[i18n-capture] overflow pass: generating ${captureLocale} catalog…`)
      run('node', ['scripts/gen-pseudolocale.ts'])
    } else {
      console.log(
        `[i18n-capture] overflow pass in ${captureLocale}: assuming its catalog is already on disk ` +
          `(only en-XA is auto-generated). A tracked locale dir is a build input, so the binary carries it.`,
      )
    }
  }

  // The E2E binary for this tree, the one the Playwright lane runs: the check
  // runner reuses the stamped binary when it matches and builds it otherwise, so
  // this can't launch a stale one. It carries everything the special surfaces
  // need: `playwright-e2e` (the capture sink, E2E IPC, the `CMDR_MOCK_LICENSE`
  // mock) and `virtual-mtp` (the fake device behind the MTP surfaces).
  const binary = host.binary('[i18n-capture]')

  // Fresh fixtures so the panes have predictable content for the screenshot.
  // This dynamically imports a sibling `.ts` module; Node 25 strips its types
  // on load, same as for this script itself.
  const { createFixtures } = await import('../test/e2e-shared/fixtures.ts')
  const startPath = createFixtures()
  console.log(`[i18n-capture] fixtures at ${startPath}`)

  // Right before the first launch, so the build and fixtures above stay out of the timed
  // run. Only the main pass's spec counts down (its env carries the countdown); the mock
  // passes relaunch into a machine that is already hands-off.
  const stopwatch = startCaptureStopwatch(captureKind, '[i18n-capture]')

  // The MAIN launch captures every default-launch surface and writes the report
  // fresh. `CMDR_MOCK_FDA=granted` opens the FDA gate so the download teaching
  // toast surfaces (its event bridge bails when the gate is pending); every build
  // honors that mock. `CMDR_E2E_ASK_CMDR_FAKE=1`
  // routes Ask Cmdr's send through the scripted fake LLM, which is what both
  // answers the message and opens the composer's provider gate, so the rail's
  // chat surfaces render without a configured provider. The virtual MTP device
  // auto-registers under E2E mode (no env needed beyond the feature).
  // `CMDR_I18N_OVERFLOW_LOCALE` (overflow pass only) tells the spec to switch the
  // app to the pseudolocale, redirect screenshots to `overflow/`, and run the
  // clip scan; empty/absent → the normal English coupling capture.
  const mainEnv: Record<string, string> = {
    CMDR_MOCK_FDA: 'granted',
    CMDR_E2E_ASK_CMDR_FAKE: '1',
    ...stopwatch.env,
  }
  if (isOverflow) mainEnv.CMDR_I18N_OVERFLOW_LOCALE = captureLocale
  // Worst-case overflow pass: the spec reads this to also max the UI zoom and
  // shrink each window to its minimum before each shot + clip scan, and to
  // redirect output to `overflow/worst-case/`.
  if (wantWorstCase) mainEnv.CMDR_I18N_WORST_CASE = '1'
  // The MAIN pass is caught for the same reason the mock passes below are: a
  // failure here used to abort the whole loop, so the license and FDA launches
  // never happened and their six surfaces silently kept the PREVIOUS run's
  // images. Record it and keep going; the completeness check at the end is what
  // turns any hole into a loud failure.
  const failedPasses: string[] = []
  const runStartedAtMs = Date.now()
  trackedArtifacts.snapshot()
  try {
    await launchAndCapture(binary, startPath, mainEnv, 'main')
  } catch (e) {
    failedPasses.push('main')
    console.warn(`[i18n-capture] pass 'main' FAILED: ${e instanceof Error ? e.message : String(e)}`)
  }

  // The mock-license / FDA-variant passes are coupling-only (they capture extra
  // surfaces for `@key.screenshot`). An overflow pass only needs the main-pass
  // surfaces rendered in the pseudolocale, so skip them: stop after the main pass.
  if (isOverflow) {
    if (failedPasses.length > 0) throw new Error(`capture passes failed: ${failedPasses.join(', ')}`)
    stopwatch.recordSuccess()
    const dir = wantWorstCase ? 'overflow/worst-case' : 'overflow'
    console.log(`[i18n-capture] overflow pass done. See \`screenshots/${dir}/overflow-report.md\` for clip findings.`)
    return
  }

  // Run every pass even if one fails: a single broken pass must not abort the
  // others (each pass MERGES into the report, so partial progress is kept). A
  // failed Playwright run throws out of `launchAndCapture`; catch it, record the
  // pass, and continue. We surface the failures (non-zero exit) at the very end.
  for (const { env: passEnv, label } of MOCK_PASSES) {
    try {
      await launchAndCapture(binary, startPath, { ...passEnv, CMDR_I18N_CAPTURE_PASS: label }, label)
    } catch (e) {
      failedPasses.push(label)
      console.warn(`[i18n-capture] pass '${label}' FAILED: ${e instanceof Error ? e.message : String(e)}`)
    }
  }

  assertRunIsComplete(MOCK_PASSES, runStartedAtMs, failedPasses)

  if (failedPasses.length > 0) {
    throw new Error(`capture passes failed: ${failedPasses.join(', ')}`)
  }

  if (host.supplement !== null) keepOwnTextOnly(host.supplement)

  // Complete and green: the rewritten report and skip list describe what this run
  // actually photographed, so they stay.
  trackedArtifacts.earn()
  stopwatch.recordSuccess()

  formatTrackedArtifacts()
  publishToStore()
  console.log('[i18n-capture] done. Next: `pnpm i18n:couple` to write the couplings.')
}

/**
 * The PNGs are gitignored, so in a worktree they'd go with it. Copies this green run's set into the
 * main clone's folder, the machine-wide store (`screenshot-store.ts`). A container sees no main
 * clone, so a supplement's launcher publishes from outside it (`publish-screenshots.ts`).
 */
function publishToStore(): void {
  if (host.supplement !== null) return
  const published = publishScreenshots(screenshotsBaseDir, screenshotStoreDir())
  if (published > 0) {
    console.log(
      `[i18n-capture] copied ${String(published)} screenshot(s) into the main clone's store, so they outlive this worktree.`,
    )
  }
}

/**
 * Cuts a finished supplement run down to what it's for: the surfaces that SHOW a text reading
 * differently on this system. First by what each looked up, then by what OCR finds in the picture,
 * the same judgment the coupler makes. Every other picture and its report entry goes.
 */
function keepOwnTextOnly(platform: SupplementPlatform): void {
  const report = JSON.parse(readFileSync(reportPath, 'utf8')) as CaptureReport
  const catalog = readCatalogs(join(resolveMessagesRoot(), BASE_LOCALE))
  const candidates = trimToOwnText(report, catalog.english, platform)
  const imagesOf = (surfaces: CaptureReport): string[] => [
    ...new Set(Object.values(surfaces).map(({ screenshot }) => screenshot)),
  ]
  const log = (line: string): void => {
    console.log(`[ocr] ${line}`)
  }
  const read = refreshOcrText(screenshotsBaseDir, imagesOf(candidates), {}, log, readWithTesseract)
  const kept = keepPlaced(candidates, placeSupplementKeys(candidates, read, catalog, platform), platform)
  const images = imagesOf(kept)
  for (const name of readdirSync(screenshotsBaseDir)) {
    if (name.endsWith('.png') && !images.includes(name)) rmSync(join(screenshotsBaseDir, name))
  }
  writeFileSync(reportPath, JSON.stringify(kept, null, 2) + '\n')
  const ocrText = mergeOcrText(images, read, {})
  writeFileSync(join(screenshotsBaseDir, 'ocr-text.json'), JSON.stringify(ocrText, null, 2) + '\n')
  console.log(
    `[i18n-capture] kept ${String(images.length)} of ${String(imagesOf(report).length)} pictures: ` +
      `the ones showing a text ${platform.name} reads differently from macOS.`,
  )
}

/**
 * Fails the run when it produced LESS than the surface set defines.
 *
 * The hole this closes: a pass that never runs leaves its surfaces out of the
 * report while their PNGs from a PREVIOUS run sit on disk looking current, so the
 * run reads as a success that just happens to be smaller. That is the same class
 * of silent wrongness as a blank screenshot, and it gets the same treatment: name
 * it and fail.
 *
 * Two independent checks, because either alone has a blind spot:
 *  - **Declared surfaces**: every surface a per-launch pass owes must be in the
 *    report. Catches a pass that didn't run at all.
 *  - **Freshness**: every screenshot the report points at must have been written
 *    during THIS run. Catches a surface that IS in the report (merged from an
 *    older file) but whose image is stale, which the first check can't see.
 *
 * Adds to `failedPasses` rather than throwing, so the caller reports every
 * problem at once instead of one per re-run.
 */
function assertRunIsComplete(passes: readonly MockPass[], runStartedAtMs: number, failedPasses: string[]): void {
  let report: Record<string, { screenshot: string }>
  try {
    report = JSON.parse(readFileSync(reportPath, 'utf8')) as Record<string, { screenshot: string }>
  } catch (e) {
    failedPasses.push(`no readable capture report at ${reportPath}: ${e instanceof Error ? e.message : String(e)}`)
    return
  }

  for (const { label, surfaces } of passes) {
    const missing = surfaces.filter((surface) => !(surface in report))
    if (missing.length > 0) {
      failedPasses.push(`pass '${label}' produced no ${missing.join(', ')} (its launch is the only source for it)`)
    }
  }

  const stale: string[] = []
  for (const [surface, { screenshot }] of Object.entries(report)) {
    const file = join(screenshotsDir, screenshot)
    try {
      if (statSync(file).mtimeMs < runStartedAtMs) stale.push(`${surface} (${screenshot})`)
    } catch {
      stale.push(`${surface} (${screenshot} is missing)`)
    }
  }
  if (stale.length > 0) {
    failedPasses.push(
      `${String(stale.length)} surface(s) kept an image this run never wrote, so the report overstates what it has: ` +
        stale.slice(0, 10).join('; ') +
        (stale.length > 10 ? `, and ${String(stale.length - 10)} more` : ''),
    )
  }
}

/**
 * Launches the E2E binary as a capture (with `extraEnv` merged in), waits for its unique
 * socket, runs ONLY the capture spec against it, then stops that app. One launch
 * per pass so a `CMDR_MOCK_LICENSE` state takes effect (it's read once at launch).
 */
async function launchAndCapture(
  binary: string,
  startPath: string,
  extraEnv: Record<string, string>,
  passLabel: string,
): Promise<void> {
  // A per-pass unique socket: the prior app is stopped, but a fresh socket path
  // avoids any stale-bind races across relaunches. An explicit override wins.
  const socket =
    SOCKET_OVERRIDE ??
    `/tmp/tauri-playwright-i18n-${String(process.pid)}-${passLabel.replace(/[^a-z0-9]+/gi, '-')}.sock`

  // Pin a per-launch MCP port so the app and the spec's MCP-client helpers agree
  // on where `/mcp` lives (mirrors what the standard E2E launcher passes). An E2E
  // binary is a release build, so MCP is off by default: `CMDR_MCP_ENABLED=1`
  // turns it on, and discovery needs the known port.
  const mcpPort = await host.mcpPort()
  const mcpEnv = { CMDR_MCP_PORT: String(mcpPort), CMDR_MCP_ENABLED: '1' }

  console.log(`[i18n-capture] launching app (${passLabel}); MCP port ${String(mcpPort)}…`)
  // On macOS, the locale args make this an en-US machine for this process alone, so the
  // shots carry US dates and number grouping whatever the developer's region is.
  // See `test/e2e-shared/pin-locale.ts`.
  // Before the spread below: this is also what puts `CMDR_MANAGED_PREFS_FILE` on `process.env`.
  const dataDir = ensureCaptureDataDir()
  appProc = spawn(binary, [...host.launchArgs], {
    cwd: desktopDir,
    stdio: 'inherit',
    env: {
      ...process.env,
      CMDR_E2E_MODE: '1',
      // Marks this E2E run as a capture: the yellow `SCREENSHOT` title bar, baked into
      // every translator image and telling whoever is at the machine to leave it alone.
      CMDR_I18N_CAPTURE: '1',
      CMDR_E2E_START_PATH: startPath,
      CMDR_PLAYWRIGHT_SOCKET: socket,
      ...mcpEnv,
      // Isolated, fresh data dir → default settings, reproducible, never the
      // developer's real prod store. See `ensureCaptureDataDir`.
      CMDR_DATA_DIR: dataDir,
      ...extraEnv,
    },
  })
  appProc.on('exit', (code) => {
    if (code != null && code !== 0) console.warn(`[i18n-capture] app (${passLabel}) exited with code ${String(code)}`)
  })

  await waitForSocket(socket, 60000)
  console.log(`[i18n-capture] socket ready (${passLabel}); running capture spec…`)

  // Don't pass `--project tauri` AND a positional spec path: Playwright treats
  // the positional as a project filter when `--project` is set, failing with
  // "Project(s) ... not found". The `i18n-capture` shard's `testMatch` already
  // restricts the run to the capture spec, and the config has only the `tauri`
  // project, so it runs by default. (See the suite CLAUDE.md note on this clash.)
  // Pass the SAME unique socket to Playwright: `fixtures.ts` reads
  // `CMDR_PLAYWRIGHT_SOCKET` to know which socket to connect to. Without this,
  // Playwright connects to the default `/tmp/tauri-playwright.sock` while the app
  // listens on our unique one, and the first `evaluate` hangs to timeout.
  //
  // `--retries=0` overrides the suite's shared `retries: 1`. A retry reruns the pass against the SAME app and data dir,
  // where one-shot states are already used up (the Ask Cmdr empty thread now has a thread in it, a boot-time license
  // modal was already dismissed), so it can only add failures of its own, and it doubles the run. A surface that
  // flakes shows up as failed, and the rerun is a fresh `pnpm i18n:shots`.
  try {
    run('npx', ['playwright', 'test', '--config', 'test/e2e-playwright/playwright.config.ts', '--retries=0'], {
      env: {
        ...process.env,
        CMDR_E2E_START_PATH: startPath,
        CMDR_E2E_SHARD_KIND: 'i18n-capture',
        CMDR_I18N_CAPTURE_PLATFORM: host.supplement?.id ?? '',
        CMDR_PLAYWRIGHT_SOCKET: socket,
        ...mcpEnv,
        ...extraEnv,
      },
    })
  } finally {
    // Always stop THIS pass's app, and wait for it to go, before the next launch (or before exit):
    // the next pass reuses the same data dir and has to take its instance lock.
    await killAppAndWait()
  }
}

main()
  .then(() => {
    killApp()
    process.exit(0)
  })
  .catch((e: unknown) => {
    console.error(`[i18n-capture] ${e instanceof Error ? e.message : String(e)}`)
    killApp()
    process.exit(1)
  })
