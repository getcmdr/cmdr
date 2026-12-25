/**
 * The text in each translator screenshot, read once per image and kept in a TRACKED file
 * (`messages/screenshots/ocr-text.json`), so the coupler's OCR check runs anywhere.
 *
 * Reading text needs macOS Vision (`screenshot-ocr.swift`) and the PNGs, which only a Mac
 * with a capture has. Matching it against the English is pure and cheap. So the expensive,
 * Mac-only half writes its answer into the repo keyed by each image's SHA-256, and
 * everything after it (the coupler, its `--check` in CI on Linux) reads that file:
 *
 *  - An entry whose hash matches the image on disk is reused as it is: the cache.
 *  - An image whose hash moved (a recapture) is read again.
 *  - An image that isn't on disk (CI, a checkout without the PNGs) keeps its entry.
 *  - Off macOS, or with no `swiftc`, nothing is read and every entry stays: a clean skip.
 *  - An entry for a screenshot the report no longer names is dropped.
 *  - A line just read has the developer's own addresses and names replaced before it's kept
 *    (`screenshot-privacy.ts`): the pictures come from a real machine, and this file is public.
 *
 * A Linux capture reads its own images as it ends, inside its container, with Tesseract
 * (`readWithTesseract`), into `screenshots/linux/ocr-text.json`. One engine per folder keeps each
 * file byte-stable: whoever runs the coupler next, on any OS, finds the text already there.
 *
 * The Vision helper is compiled on first use per version of its source (~10 s), into the
 * capture cache beside the countdown's estimates.
 */

import { spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { existsSync, mkdirSync, readFileSync, renameSync, rmSync } from 'node:fs'
import { homedir } from 'node:os'
import { basename, dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { type PrivateName, privateNamesOnThisMachine, redactLine } from './screenshot-privacy.ts'

/** One screenshot's text, and the image it was read from. */
export interface OcrEntry {
  sha256: string
  lines: string[]
}

/** Screenshot filename → its text. Sorted by filename when written, so a rerun is byte-stable. */
export type OcrText = Record<string, OcrEntry>

const here = dirname(fileURLToPath(import.meta.url))
const OCR_SOURCE = join(here, 'screenshot-ocr.swift')
const OCR_CACHE = join(homedir(), 'Library', 'Caches', 'com.veszelovszki.cmdr-capture', 'ocr')

/** The images to read: those whose hash moved, or that have no entry. Pure. */
export function imagesToRead(
  wanted: Iterable<string>,
  existing: OcrText,
  hashOnDisk: (file: string) => string | null,
): { file: string; sha256: string }[] {
  const out: { file: string; sha256: string }[] = []
  for (const file of wanted) {
    const sha256 = hashOnDisk(file)
    if (sha256 === null || (existing[file] as OcrEntry | undefined)?.sha256 === sha256) continue
    out.push({ file, sha256 })
  }
  return out
}

/** The next tracked file: kept entries plus fresh reads, only for `wanted`, sorted. Pure. */
export function mergeOcrText(wanted: Iterable<string>, existing: OcrText, fresh: OcrText): OcrText {
  const merged: OcrText = {}
  for (const file of [...new Set(wanted)].sort()) {
    if (Object.hasOwn(fresh, file)) merged[file] = fresh[file]
    else if (Object.hasOwn(existing, file)) merged[file] = existing[file]
  }
  return merged
}

function sha256Of(path: string): string | null {
  if (!existsSync(path)) return null
  return createHash('sha256').update(readFileSync(path)).digest('hex')
}

/** The compiled Vision helper for the current source, or null where it can't run. */
function ensureOcrBinary(log: (line: string) => void): string | null {
  if (process.platform !== 'darwin') {
    log('not on macOS, so no screenshot is read; the OCR check uses the tracked text as it is')
    return null
  }
  const hash = createHash('sha256').update(readFileSync(OCR_SOURCE)).digest('hex').slice(0, 16)
  const binary = join(OCR_CACHE, `cmdr-screenshot-ocr-${hash}`)
  if (existsSync(binary)) return binary
  mkdirSync(OCR_CACHE, { recursive: true })
  log('compiling the OCR helper (once per version of its source)…')
  const building = `${binary}.building`
  const res = spawnSync('swiftc', ['-O', '-parse-as-library', '-o', building, OCR_SOURCE], { encoding: 'utf8' })
  if (res.error !== undefined || res.status !== 0) {
    rmSync(building, { force: true })
    log(`couldn't compile the OCR helper, so no screenshot is read: ${res.stderr.trim() || String(res.error)}`)
    return null
  }
  renameSync(building, binary)
  return binary
}

/** One line of the helper's output. */
interface OcrLine {
  file: string
  lines?: string[]
  error?: string
}

/** Reads the text in the images at `paths`: path → lines. A path it couldn't read is left out, and said in `log`. */
export type OcrEngine = (paths: readonly string[], log: (line: string) => void) => Map<string, string[]>

/** macOS Vision, through the compiled helper. Reads nothing where the helper can't run. */
const readWithVision: OcrEngine = (paths, log) => {
  const read = new Map<string, string[]>()
  const binary = ensureOcrBinary(log)
  if (binary === null) return read
  log(`reading the text in ${String(paths.length)} screenshot(s)…`)
  const res = spawnSync(binary, [...paths], { encoding: 'utf8', maxBuffer: 256 * 1024 * 1024 })
  if (res.status !== 0) log(`the OCR helper exited ${String(res.status)}: ${res.stderr.trim()}`)
  for (const raw of res.stdout.split('\n')) {
    if (raw.trim() === '') continue
    const line = JSON.parse(raw) as OcrLine
    if (!paths.includes(line.file)) continue
    if (line.lines === undefined) log(`couldn't read ${basename(line.file)}: ${line.error ?? 'no text came back'}`)
    else read.set(line.file, line.lines)
  }
  return read
}

/** The non-empty lines of Tesseract's plain text output. Pure. */
export function tesseractLines(stdout: string): string[] {
  return stdout
    .split(/[\n\f]/)
    .map((line) => line.trim())
    .filter((line) => line !== '')
}

/**
 * Tesseract, in the Linux capture's container (`test/e2e-linux/docker/Dockerfile`, target `i18n-shots`).
 * `--psm 11` (sparse text) because a UI is scattered labels, not a page: the default layout
 * analysis drops lone buttons and joins neighboring panes into one line. `--dpi 192` is what the
 * container's 2x scale renders at.
 */
export const readWithTesseract: OcrEngine = (paths, log) => {
  const read = new Map<string, string[]>()
  log(`reading the text in ${String(paths.length)} screenshot(s)…`)
  for (const path of paths) {
    const res = spawnSync('tesseract', [path, 'stdout', '--psm', '11', '--dpi', '192', '-l', 'eng'], {
      encoding: 'utf8',
    })
    if (res.error !== undefined) throw new Error(`couldn't run tesseract: ${res.error.message}`)
    if (res.status === 0) read.set(path, tesseractLines(res.stdout))
    else log(`couldn't read ${basename(path)}: ${res.stderr.trim()}`)
  }
  return read
}

/**
 * Brings the tracked text up to date with the images in `screenshotsDir`, reading only the
 * ones that changed. Returns the new file contents; the caller writes it.
 * @param wanted every screenshot the capture report names
 * @param privateNames the names to keep out of the text, asked only when there's an image to read
 */
export function refreshOcrText(
  screenshotsDir: string,
  wanted: readonly string[],
  existing: OcrText,
  log: (line: string) => void,
  engine: OcrEngine = readWithVision,
  privateNames: () => PrivateName[] = privateNamesOnThisMachine,
): OcrText {
  const toRead = imagesToRead(wanted, existing, (file) => sha256Of(join(screenshotsDir, file)))
  const fresh: OcrText = {}
  if (toRead.length > 0) {
    const read = engine(
      toRead.map(({ file }) => join(screenshotsDir, file)),
      log,
    )
    const names = privateNames()
    for (const { file, sha256 } of toRead) {
      const lines = read.get(join(screenshotsDir, file))
      if (lines !== undefined) fresh[file] = { sha256, lines: lines.map((line) => redactLine(line, names)) }
    }
  }
  return mergeOcrText(wanted, existing, fresh)
}
