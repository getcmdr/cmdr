/**
 * The file half of a supplement's couplings: reads its tracked report and OCR text, and writes its
 * twin field into the English catalogs plus its coverage report. The rules are pure, in
 * `supplement-coupling.ts`; `couple-screenshots.ts` runs this once per system, after the macOS pass.
 */

import { existsSync, readFileSync, readdirSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import type { SupplementPlatform } from './capture-platforms.ts'
import type { OcrText } from './screenshot-ocr.ts'
import type { CaptureReport } from './screenshot-placement.ts'
import {
  coupleSupplement,
  placeSupplementKeys,
  renderSupplementCoverage,
  supplementCoverage,
  supplementImage,
} from './supplement-coupling.ts'

/** What coupling one supplement found, and the files it wrote. */
export interface SupplementOutcome {
  /** Couplings naming an image the report doesn't have: broken, like a macOS one. */
  unknownScreenshots: { key: string; screenshot: string }[]
  /** One line per coupling that wasn't what this run would write. */
  stale: string[]
  changedFiles: string[]
}

/**
 * Couples one system's own pictures. With `checkOnly`, reports instead of writing. A system nobody
 * captured yet has nothing to couple.
 * @param messagesRoot absolute path to `messages/`
 * @param english every catalog key's English
 */
export function coupleSupplementPlatform(
  platform: SupplementPlatform,
  messagesRoot: string,
  english: Record<string, string>,
  checkOnly: boolean,
): SupplementOutcome {
  const outcome: SupplementOutcome = { unknownScreenshots: [], stale: [], changedFiles: [] }
  const dir = join(messagesRoot, 'screenshots', platform.id)
  const reportPath = join(dir, 'capture-report.json')
  if (!existsSync(reportPath)) return outcome
  const report = JSON.parse(readFileSync(reportPath, 'utf8')) as CaptureReport
  const ocrText = JSON.parse(readFileSync(join(dir, 'ocr-text.json'), 'utf8')) as OcrText
  const images = placeSupplementKeys(report, ocrText, english, platform)
  const captured = new Set(Object.values(report).map(({ screenshot }) => supplementImage(platform, screenshot)))

  const messagesDir = join(messagesRoot, 'en')
  for (const file of readdirSync(messagesDir).filter((name) => name.endsWith('.json'))) {
    const filePath = join(messagesDir, file)
    const rawText = readFileSync(filePath, 'utf8')
    const { text, stale } = coupleSupplement(rawText, platform.twinField, images)
    for (const { key, screenshot, current } of stale) {
      const target = screenshot ?? `no ${platform.name} screenshot`
      outcome.stale.push(`${key} → ${target} (currently ${JSON.stringify(current)})`)
      if (current !== undefined && !captured.has(current)) {
        outcome.unknownScreenshots.push({ key, screenshot: current })
      }
    }
    if (checkOnly || text === rawText) continue
    writeFileSync(filePath, text)
    outcome.changedFiles.push(filePath)
  }
  if (checkOnly) return outcome

  const coveragePath = join(dir, 'coverage-report.md')
  writeFileSync(coveragePath, renderSupplementCoverage(supplementCoverage(english, images, platform), platform))
  outcome.changedFiles.push(coveragePath)
  console.log(
    `${platform.name}: ${String(images.size)} key(s) have a picture of their own ` +
      `(${String(outcome.stale.length)} coupling(s) changed) → ${coveragePath}`,
  )
  return outcome
}
