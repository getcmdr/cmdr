/**
 * The couplings of a system beside macOS (`capture-platforms.ts`): which of its own pictures each
 * key with other words there gets, and the `@key` field that names it.
 *
 * Stricter than the macOS coupling on purpose. That one is a translator's general context, so a
 * key no picture shows still gets its surroundings, with a note. This one answers a single
 * question, "what does the text I'm translating for this system look like?", so a key is coupled
 * only where OCR found that system's words in the picture. No stand-in, no note: a key without a
 * picture has none, and the coverage report names it.
 *
 * Pure: no filesystem. `couple-screenshots.ts` runs it after the macOS pass.
 */

import type { SupplementPlatform } from './capture-platforms.ts'
import type { OcrText } from './screenshot-ocr.ts'
import type { CaptureReport, Visibility } from './screenshot-placement.ts'
import { hasOwnText } from './capture-platforms.ts'
import { setTwinField } from './catalog-twin-field.ts'
import { ocrVerdict, placeKeys } from './screenshot-placement.ts'

/** What the English catalogs say about every key. */
export interface SupplementCatalog {
  english: Readonly<Record<string, string>>
  /** Each key's declared `@key.visibility`, for the keys that carry one. */
  visibility: ReadonlyMap<string, Visibility>
}

/** The value a twin's field takes for one of this system's images: relative to `screenshots/`, so it names its folder. */
export function supplementImage({ id }: Pick<SupplementPlatform, 'id'>, screenshot: string): string {
  return `${id}/${screenshot}`
}

/**
 * The report a supplement keeps: only the keys that read differently on it, and only the surfaces
 * that looked one up. The rest of the capture repeats what the macOS pictures already show, and
 * would be a second megabyte-sized file in git for nobody.
 */
export function trimToOwnText(
  report: CaptureReport,
  english: Readonly<Record<string, string>>,
  platform: SupplementPlatform,
): CaptureReport {
  const trimmed: CaptureReport = {}
  for (const [surface, entry] of Object.entries(report)) {
    const keys = entry.keys.filter((key) => Object.hasOwn(english, key) && hasOwnText(english[key], platform))
    if (keys.length > 0) trimmed[surface] = { ...entry, keys }
  }
  return trimmed
}

/**
 * Key → the first of this system's surfaces (report order, narrow to broad) whose image shows the
 * key's text there. A key whose words OCR can't judge (an image nobody read, a text whose
 * `@key.visibility` says no picture shows it) isn't in the map: unlike on macOS, unproven means
 * uncoupled.
 */
export function placeSupplementKeys(
  report: CaptureReport,
  ocrText: OcrText,
  { english, visibility }: SupplementCatalog,
  platform: SupplementPlatform,
): Map<string, string> {
  const shows = ocrVerdict(ocrText, english, visibility, platform.reader)
  const { shown } = placeKeys(
    trimToOwnText(report, english, platform),
    (key, screenshot) => shows(key, screenshot) === true,
  )
  return new Map([...shown].map(([key, screenshot]) => [key, supplementImage(platform, screenshot)]))
}

/** The surfaces whose picture is some key's own (`placeSupplementKeys`): the ones worth keeping. */
export function keepPlaced(
  report: CaptureReport,
  placed: ReadonlyMap<string, string>,
  platform: SupplementPlatform,
): CaptureReport {
  const used = new Set(placed.values())
  return Object.fromEntries(
    Object.entries(report).filter(([, { screenshot }]) => used.has(supplementImage(platform, screenshot))),
  )
}

/** One twin whose field doesn't hold what this run would write. */
export interface StaleSupplement {
  key: string
  /** The image to write, or undefined to clear the field. */
  screenshot: string | undefined
  current: string | undefined
}

/**
 * Returns one catalog's text with `twinField` set for every key in `images` and removed from every
 * other twin, line-surgically (`catalog-twin-field.ts`): no other byte moves, `screenshot` and
 * `screenshotNote` included.
 * @param rawText the catalog file (`messages/en/<area>.json`)
 * @param images key → image, over ALL catalogs; a key of another catalog is ignored here
 */
export function coupleSupplement(
  rawText: string,
  twinField: SupplementPlatform['twinField'],
  images: ReadonlyMap<string, string>,
): { text: string; stale: StaleSupplement[] } {
  let text = rawText
  const stale: StaleSupplement[] = []
  for (const [metaKey, twin] of Object.entries(JSON.parse(rawText) as Record<string, unknown>)) {
    if (!metaKey.startsWith('@') || typeof twin !== 'object' || twin === null) continue
    const key = metaKey.slice(1)
    const value = (twin as Record<string, unknown>)[twinField]
    const current = typeof value === 'string' ? value : undefined
    const screenshot = images.get(key)
    if (screenshot === current) continue
    const next = setTwinField(text, metaKey, twinField, screenshot ?? null)
    if (next === null) throw new Error(`couldn't find the \`${metaKey}\` twin to edit; is its catalog oxfmt-formatted?`)
    text = next
    stale.push({ key, screenshot, current })
  }
  return { text, stale }
}

/** One catalog area's share of the keys with words of their own on a system. */
export interface SupplementArea {
  area: string
  /** How many of its keys read differently there. */
  total: number
  /** How many of those a picture shows. */
  pictured: number
}

/** Per area, how many keys with their own text have a picture. Areas with no such key are left out. */
export function supplementCoverage(
  english: Readonly<Record<string, string>>,
  images: ReadonlyMap<string, string>,
  platform: SupplementPlatform,
): SupplementArea[] {
  const areas = new Map<string, SupplementArea>()
  for (const key of Object.keys(english).sort()) {
    if (!hasOwnText(english[key], platform)) continue
    const area = key.split('.')[0]
    const row = areas.get(area) ?? { area, total: 0, pictured: 0 }
    row.total++
    if (images.has(key)) row.pictured++
    areas.set(area, row)
  }
  return [...areas.values()]
}

/** Renders the coverage as the tracked `<id>/coverage-report.md`. */
export function renderSupplementCoverage(areas: readonly SupplementArea[], platform: SupplementPlatform): string {
  const total = areas.reduce((sum, area) => sum + area.total, 0)
  const pictured = areas.reduce((sum, area) => sum + area.pictured, 0)
  const lines = [
    `# ${platform.name} screenshot coverage`,
    '',
    `Generated by \`scripts/couple-screenshots.ts\` (via \`${platform.command}\`). Tracked, regenerable.`,
    '',
    `Only the texts that read differently on ${platform.name} than on macOS count here; for every other text, the macOS ` +
      `screenshot shows the same words. A key has a picture when OCR found its ${platform.name} text in one, and its ` +
      `\`@key.${platform.twinField}\` names it. The rest are mostly states no capture stages (a refusal, a failed ` +
      'operation, a tooltip); their descriptions carry the context.',
    '',
    `**${String(pictured)} / ${String(total)} keys have a ${platform.name} picture.**`,
    '',
    '| Area | With a picture | Total |',
    '| --- | ---: | ---: |',
    ...areas.map((area) => `| ${area.area} | ${String(area.pictured)} | ${String(area.total)} |`),
  ]
  return lines.join('\n') + '\n'
}
