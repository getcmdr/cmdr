/**
 * Structural guards over the window route entry points: a new window can't
 * silently come up missing a piece of per-window wiring.
 *
 * Each Cmdr window is its own webview with its own module graph, so every
 * cross-cutting layer starts empty in every one of them and has to be seeded
 * per window. Nothing throws when a window forgets — it just renders wrong
 * forever — so the only way to catch it is by reading the sources.
 *
 * The guards here: the reactive-settings layer, the language and formatting
 * sync, the accent's place in the init order, the right-click owner, the custom
 * theme, dates in restricted windows, and the store-access classification.
 *
 * Sibling guard: `window-settings.test.ts` pins the route → settings-access
 * classification the root layout's init reads.
 */
import { describe, it, expect } from 'vitest'
import { readFileSync, existsSync, readdirSync, statSync } from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import { windowSettingsAccess } from '#lib/settings/window-settings.js'

const here = path.dirname(fileURLToPath(import.meta.url))
// here = apps/desktop/src/routes → the frontend source root is one up.
const srcRoot = path.resolve(here, '..')
const routesRoot = here

/** Marks a module as reading the reactive-settings layer. */
const REACTIVE_SETTINGS_MODULE = 'reactive-settings.svelte'

/** Either name counts as "this window seeds the reactive layer". */
const INIT_CALLS = ['initWindowSettings(', 'initReactiveSettings(']

/**
 * The call that gates a window's body on settings being loaded. A page making
 * it is a secondary window with its own webview, its own i18n runtime, and so
 * its own language and formatting to sync. (The root layout makes the same call
 * for every window; the pages that ALSO make it are the ones that are windows in
 * their own right.)
 */
const WINDOW_GATE_CALL = 'initWindowSettings('

/** What such a window must call to follow the UI language and the OS's formats. */
const LANGUAGE_SYNC_CALL = 'initWindowLanguageSync('

/** Where a window starts following the accent: a call, or the main window's init step. */
const ACCENT_START_RE = /await initAccentColor\(|run: initAccentColor\b/

/** Where a window waits for its settings, alone or beside another load. */
const SETTINGS_AWAIT_RE = /await (?:Promise\.all\(\[)?initWindowSettings\(/

/** What draws a date in its age tiers: the tooltip builder anywhere, and in markup the shared component or the tier classes. */
const BUILDS_DATE_TOOLTIP_RE = /(?<!function )buildDateTooltip\(/
const DATE_MARKUP_RE = /<DateLabel\b|class=\{[^}]*ageClass\}/

/** Static `import`/`export … from '…'` plus dynamic `import('…')`. */
const IMPORT_RE = /(?:import|export)\s+(?:[\s\S]*?)\s*from\s*['"]([^'"]+)['"]|import\s*\(\s*['"]([^'"]+)['"]\s*\)/g

/** Resolve a `#lib/…` or relative specifier to a file on disk, or `null` for a bare package. */
function resolveSpecifier(specifier: string, fromFile: string): string | null {
  let base: string
  if (specifier.startsWith('#lib/')) base = path.join(srcRoot, 'lib', specifier.slice('#lib/'.length))
  else if (specifier.startsWith('./') || specifier.startsWith('../'))
    base = path.resolve(path.dirname(fromFile), specifier)
  else return null

  // A TypeScript module is imported by its `.js` name, so that's the file to look for.
  const source = base.replace(/\.js$/, '.ts')
  const candidates = [
    base,
    source,
    `${base}.ts`,
    `${base}.js`,
    `${base}.svelte`,
    `${base}.svelte.ts`,
    path.join(base, 'index.ts'),
  ]
  for (const candidate of candidates) {
    if (existsSync(candidate) && statSync(candidate).isFile()) return candidate
  }
  return null
}

/** Each file read once for the whole suite: the windows' import graphs share most of their files. */
const sources = new Map<string, string>()
function sourceOf(file: string): string {
  const read = sources.get(file) ?? readFileSync(file, 'utf8')
  sources.set(file, read)
  return read
}

const imports = new Map<string, string[]>()

/** The source files `file` imports, statically or dynamically. */
function importsOf(file: string): string[] {
  const known = imports.get(file)
  if (known !== undefined) return known
  const found: string[] = []
  for (const match of sourceOf(file).matchAll(IMPORT_RE)) {
    // Exactly one of the two alternation groups matches; the other is `undefined`
    // at runtime even though `RegExpExecArray` types both as `string`.
    const [, staticSpec, dynamicSpec] = match as unknown as (string | undefined)[]
    const specifier = staticSpec ?? dynamicSpec
    const resolved = specifier === undefined ? null : resolveSpecifier(specifier, file)
    if (resolved !== null) found.push(resolved)
  }
  imports.set(file, found)
  return found
}

/** Every module reachable from `entry` through static and dynamic imports. */
function importClosure(entry: string): string[] {
  const seen = new Set<string>()
  const stack = [entry]
  while (stack.length > 0) {
    const file = stack.pop()
    if (file === undefined || seen.has(file)) continue
    seen.add(file)
    stack.push(...importsOf(file))
  }
  return [...seen]
}

/** Every `+page.svelte` under `src/routes`, as paths relative to the routes root. */
function windowRoutePages(): string[] {
  const found: string[] = []
  const walk = (dir: string) => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const full = path.join(dir, entry.name)
      if (entry.isDirectory()) walk(full)
      else if (entry.name === '+page.svelte') found.push(path.relative(routesRoot, full))
    }
  }
  walk(routesRoot)
  return found.sort()
}

/** The layouts wrapping a page, nearest first, ending at the root layout. */
function ancestorLayouts(pageRelPath: string): string[] {
  const layouts: string[] = []
  let dir = path.dirname(pageRelPath)
  for (;;) {
    const layout = path.join(routesRoot, dir, '+layout.svelte')
    if (existsSync(layout)) layouts.push(layout)
    if (dir === '.') break
    dir = path.dirname(dir)
  }
  return layouts
}

/** The files a page can reach, its layouts' included, that draw a date in its age tiers. */
function datesDrawnBy(pageRelPath: string): string[] {
  const reached = new Set([path.join(routesRoot, pageRelPath), ...ancestorLayouts(pageRelPath)].flatMap(importClosure))
  return [...reached]
    .filter(
      (file) =>
        BUILDS_DATE_TOOLTIP_RE.test(sourceOf(file)) ||
        (file.endsWith('.svelte') && DATE_MARKUP_RE.test(sourceOf(file))),
    )
    .map((file) => path.relative(srcRoot, file))
    .sort()
}

function callsInit(file: string): boolean {
  const source = readFileSync(file, 'utf8')
  return INIT_CALLS.some((call) => source.includes(call))
}

/** `queue/+page.svelte` → `/queue`; SvelteKit group segments `(x)` drop out. */
function routePathFor(pageRelPath: string): string {
  const segments = path
    .dirname(pageRelPath)
    .split(path.sep)
    .filter((segment) => segment !== '' && segment !== '.' && !segment.startsWith('('))
  return `/${segments.join('/')}`
}

describe('window route coverage', () => {
  const pages = windowRoutePages()

  it('finds the window route pages', () => {
    expect(pages.length).toBeGreaterThan(0)
  })

  it('initializes the reactive layer in every window that renders settings-dependent UI', () => {
    const uncovered: { route: string; via: string }[] = []

    for (const page of pages) {
      const entry = path.join(routesRoot, page)
      const closure = importClosure(entry)
      const consumer = closure.find(
        (file) => !file.endsWith(`${REACTIVE_SETTINGS_MODULE}.ts`) && sourceOf(file).includes(REACTIVE_SETTINGS_MODULE),
      )
      if (consumer === undefined) continue

      const initialized = [entry, ...ancestorLayouts(page)].some(callsInit)
      if (!initialized) uncovered.push({ route: page, via: path.relative(srcRoot, consumer) })
    }

    expect(
      uncovered,
      'These window routes render settings-dependent UI but never seed the reactive layer, ' +
        'so every reactive setting silently falls back to its registry default. ' +
        'Initialize it in the route or in an ancestor layout.',
    ).toEqual([])
  })

  it('syncs the language and the OS formats in every secondary window', () => {
    // Each webview resolves its own locale. A window that seeds settings but
    // never calls `initWindowLanguageSync()` sits on the webview's own tag for
    // the rest of its life: it renders English under a Hungarian UI language,
    // formats `58.03 KB` where the main window writes `58,03 KB`, and never
    // reacts to a live language change. Nothing throws — the copy is simply in
    // the wrong language — so this reads the sources instead.
    const missing = pages.filter((page) => {
      const source = readFileSync(path.join(routesRoot, page), 'utf8')
      return source.includes(WINDOW_GATE_CALL) && !source.includes(LANGUAGE_SYNC_CALL)
    })

    expect(
      missing,
      `These windows gate on settings but never sync their language, so they stay on the webview's ` +
        `own locale forever. Call \`${LANGUAGE_SYNC_CALL})\` right after \`${WINDOW_GATE_CALL})\` in ` +
        `\`onMount\`, keep the returned teardown, and call it from \`onDestroy\`. See ` +
        `\`#lib/settings/window-settings.ts\`.`,
    ).toEqual([])
  })

  it('loads the settings before the accent in every window, so the App color is the one picked', () => {
    // `initAccentColor()` reads `appearance.appColor` when it runs, and the settings arriving
    // later fire no change. A window that starts the accent first can paint the OS accent for
    // someone who picked Cmdr gold, the App palettes of the sizes and dates included.
    const routeFiles = readdirSync(routesRoot, { recursive: true, encoding: 'utf8' })
    const followsAccent = routeFiles.filter(
      (file) => file.endsWith('.svelte') && ACCENT_START_RE.test(sourceOf(path.join(routesRoot, file))),
    )
    expect(followsAccent.length).toBeGreaterThan(1)

    const accentFirst = followsAccent.filter((file) => {
      const source = sourceOf(path.join(routesRoot, file))
      const settings = source.search(SETTINGS_AWAIT_RE)
      return settings === -1 || source.search(ACCENT_START_RE) < settings
    })
    expect(accentFirst, `Await \`${WINDOW_GATE_CALL})\` before starting \`initAccentColor()\`.`).toEqual([])
  })

  it("owns the right-click in every window, so WebKit's Reload / Inspect Element menu never shows", () => {
    // SvelteKit wraps EVERY page in the root layout (a `@` reset still lands on it),
    // so installing the suppressor there covers each window, present and future. A
    // window that installed its own instead is how the queue window went without one.
    const rootLayout = readFileSync(path.join(routesRoot, '+layout.svelte'), 'utf8')
    expect(rootLayout).toContain('installContextMenuOwnership(')

    const ownInstalls = [...pages, ...pages.flatMap(ancestorLayouts).map((l) => path.relative(routesRoot, l))]
      .filter((file) => file !== '+layout.svelte')
      .filter((file) => readFileSync(path.join(routesRoot, file), 'utf8').includes('installContextMenuOwnership('))
    expect(ownInstalls, 'Only the root layout installs it; a second install double-handles every right-click.').toEqual(
      [],
    )
  })

  it('paints the custom theme in every window, from the root layout alone', () => {
    // A window that skipped it would paint the preboot's cached theme and then never follow a
    // change, a scheme flip, or forced colors. A second init would double every listener.
    const rootLayout = readFileSync(path.join(routesRoot, '+layout.svelte'), 'utf8')
    expect(rootLayout).toContain('initTheme(')

    const ownInits = [...pages, ...pages.flatMap(ancestorLayouts).map((l) => path.relative(routesRoot, l))]
      .filter((file) => file !== '+layout.svelte')
      .filter((file) => readFileSync(path.join(routesRoot, file), 'utf8').includes('initTheme('))
    expect(ownInits, 'Only the root layout starts the theme module.').toEqual([])
  })

  it('shows no date in a restricted window, whose snapshot carries no date colors', () => {
    // Sizes are fine there: `appearance.sizeColors` is in `RestrictedWindowSettings`. A date would
    // stay plain whatever "Date colors" says, so one needs `appearance.dateColors` in there first.
    const showsDates = pages
      .filter((page) => windowSettingsAccess(routePathFor(page)) === 'restricted')
      .flatMap((page) => datesDrawnBy(page).map((file) => `${page}: ${file}`))
    // The main window does show dates, so a search that stopped finding them can't pass here.
    expect(datesDrawnBy('(main)/+page.svelte')).toEqual(
      expect.arrayContaining([
        'lib/file-explorer/selection/SelectionInfo.svelte',
        'lib/file-explorer/views/FullList.svelte',
      ]),
    )
    expect(
      showsDates,
      'Add `appearance.dateColors` to `RestrictedWindowSettings` and `initializeSettingsRestricted`, then drop this test.',
    ).toEqual([])
  })

  it('resolves a store-access classification for every window route', () => {
    // The root layout's `initWindowSettings()` reads this to pick the store path.
    // An unmapped route falls back to `'full'`, which throws in a window whose
    // capability file has no store grant — so every route must be mapped.
    for (const page of pages) {
      expect(['full', 'restricted'], page).toContain(windowSettingsAccess(routePathFor(page)))
    }
  })
})
