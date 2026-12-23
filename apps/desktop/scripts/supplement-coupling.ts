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
import type { CaptureReport } from './screenshot-placement.ts'
import type { OcrDoc } from './screenshot-text-match.ts'
import { hasOwnText } from './capture-platforms.ts'
import { setTwinField } from './catalog-twin-field.ts'
import { ocrDoc, showsText } from './screenshot-text-match.ts'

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
 * key's text there. A key whose words OCR can't judge (a tooltip, an accessible name, an image
 * nobody read) isn't in the map: unlike on macOS, unproven means uncoupled.
 */
export function placeSupplementKeys(
  report: CaptureReport,
  ocrText: OcrText,
  english: Readonly<Record<string, string>>,
  platform: SupplementPlatform,
): Map<string, string> {
  const docs = new Map<string, OcrDoc>(Object.entries(ocrText).map(([file, { lines }]) => [file, ocrDoc(lines)]))
  const placed = new Map<string, string>()
  for (const { screenshot, keys } of Object.values(report)) {
    const doc = docs.get(screenshot)
    if (doc === undefined) continue
    for (const key of keys) {
      if (placed.has(key) || !Object.hasOwn(english, key) || !hasOwnText(english[key], platform)) continue
      if (showsText(key, english[key], doc, platform.reader) === true) {
        placed.set(key, supplementImage(platform, screenshot))
      }
    }
  }
  return placed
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
  /** The ones no picture shows yet, sorted. */
  missing: string[]
}

/** Per area, which keys with their own text have a picture. Areas with no such key are left out. */
export function supplementCoverage(
  english: Readonly<Record<string, string>>,
  images: ReadonlyMap<string, string>,
  platform: SupplementPlatform,
): SupplementArea[] {
  const areas = new Map<string, SupplementArea>()
  for (const key of Object.keys(english).sort()) {
    if (!hasOwnText(english[key], platform)) continue
    const area = key.split('.')[0]
    const row = areas.get(area) ?? { area, total: 0, missing: [] }
    row.total++
    if (!images.has(key)) row.missing.push(key)
    areas.set(area, row)
  }
  return [...areas.values()]
}

/** Renders the coverage as the tracked `<id>/coverage-report.md`. */
export function renderSupplementCoverage(areas: readonly SupplementArea[], platform: SupplementPlatform): string {
  const total = areas.reduce((sum, area) => sum + area.total, 0)
  const missing = areas.reduce((sum, area) => sum + area.missing.length, 0)
  const lines = [
    `# ${platform.name} screenshot coverage`,
    '',
    `Generated by \`scripts/couple-screenshots.ts\` (via \`${platform.command}\`). Tracked, regenerable.`,
    '',
    `Only the texts that read differently on ${platform.name} than on macOS count here; for every other text, the macOS ` +
      `screenshot shows the same words. A key has a picture when OCR found its ${platform.name} text in one, and its ` +
      `\`@key.${platform.twinField}\` names it.`,
    '',
    `**${String(total - missing)} / ${String(total)} keys have a ${platform.name} picture.**`,
    '',
    '| Area | With a picture | Without | Total |',
    '| --- | ---: | ---: | ---: |',
    ...areas.map(
      ({ area, total: all, missing: none }) =>
        `| ${area} | ${String(all - none.length)} | ${String(none.length)} | ${String(all)} |`,
    ),
    '',
    '## Keys without a picture',
    '',
    'Mostly states no capture stages: a refusal, a failed operation, a menu or a tooltip nobody opened. Their ' +
      'descriptions carry the context.',
    '',
    ...areas.flatMap(({ missing: none }) => none.map((key) => `- \`${key}\``)),
  ]
  return lines.join('\n') + '\n'
}
