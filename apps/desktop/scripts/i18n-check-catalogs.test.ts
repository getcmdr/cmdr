/**
 * Tests for the unified single-pass catalog validator (`i18n-check-catalogs.ts`):
 * severity classification (clean vs warn vs error), `--ci` coverage escalation,
 * `CMDR_I18N_STALE_STRICT=1` (`strictStale`) release escalation, and `--only` scoping.
 */

import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { afterEach, describe, expect, it } from 'vitest'
import { sourceHash } from './i18n-catalog-lib.ts'
import {
  CATALOG_CHECK_CLEAN,
  CATALOG_CHECK_ERROR,
  CATALOG_CHECK_WARN,
  parseCatalogCheckArgs,
  runCatalogChecks,
} from './i18n-check-catalogs.ts'

const tempDirs: string[] = []

function makeFixture(): {
  messagesRoot: string
  docsRoot: string
  termbaseBaselinePath: string
  mechanicsBaselinePath: string
  termAllowlistPath: string
  quotedLabelsAllowlistPath: string
  writeJson: (base: string, rel: string, data: unknown) => void
} {
  const root = mkdtempSync(join(tmpdir(), 'i18n-catalogs-test-'))
  tempDirs.push(root)
  const messagesRoot = join(root, 'messages')
  const docsRoot = join(root, 'docs-i18n')
  mkdirSync(join(messagesRoot, 'en'), { recursive: true })
  mkdirSync(join(messagesRoot, 'de'), { recursive: true })
  mkdirSync(join(docsRoot, 'de'), { recursive: true })

  const writeJson = (base: string, rel: string, data: unknown) => {
    const target = join(base, rel)
    writeFileSync(target, `${JSON.stringify(data, null, 2)}\n`, 'utf8')
  }

  writeJson(docsRoot, 'concepts.json', {
    folder: {
      en: 'folder',
      match: ['folder'],
      sense: 'filesystem directory',
    },
  })
  writeJson(docsRoot, 'de/terms.json', {
    folder: {
      chosen: 'Ordner',
      confidence: 'confirmed',
      sources: 'macOS Finder',
    },
  })
  writeJson(docsRoot, 'de/mechanics.json', {
    quotes: { primary: ['„', '“'] },
    ellipsis: { glyph: '…' },
  })

  const termbaseBaselinePath = join(root, 'termbase-baseline.json')
  const mechanicsBaselinePath = join(root, 'mechanics-baseline.json')
  const termAllowlistPath = join(root, 'term-allowlist.json')
  const quotedLabelsAllowlistPath = join(root, 'quoted-allowlist.json')
  writeFileSync(termbaseBaselinePath, JSON.stringify({ drift: {}, decisionsBytes: {} }), 'utf8')
  writeFileSync(mechanicsBaselinePath, JSON.stringify({ findings: {} }), 'utf8')
  writeFileSync(termAllowlistPath, JSON.stringify({ reviewed: {}, notYetReviewed: {} }), 'utf8')
  writeFileSync(quotedLabelsAllowlistPath, JSON.stringify({ otherAppLabels: {} }), 'utf8')

  const enMsg = 'Open folder {name} in Cmdr…'
  writeJson(messagesRoot, 'en/common.json', {
    'demo.open': enMsg,
    '@demo.open': { description: 'Open button' },
  })
  writeJson(messagesRoot, 'de/common.json', {
    'demo.open': 'Ordner {name} in Cmdr öffnen…',
    '@demo.open': { sourceHash: sourceHash(enMsg) },
  })

  return {
    messagesRoot,
    docsRoot,
    termbaseBaselinePath,
    mechanicsBaselinePath,
    termAllowlistPath,
    quotedLabelsAllowlistPath,
    writeJson,
  }
}

afterEach(() => {
  while (tempDirs.length > 0) {
    const dir = tempDirs.pop()
    if (dir) rmSync(dir, { recursive: true, force: true })
  }
})

describe('runCatalogChecks', () => {
  it('returns CATALOG_CHECK_CLEAN when all twelve checks pass', () => {
    const fx = makeFixture()
    const lines: string[] = []
    const outcome = runCatalogChecks({
      ...fx,
      ci: true,
      write: (line) => lines.push(line),
    })

    expect(outcome.exitCode).toBe(CATALOG_CHECK_CLEAN)
    expect(outcome.localeCount).toBe(1)
    expect(outcome.sections).toHaveLength(12)
    expect(lines.at(-1)).toBe('All 12 i18n catalog checks clean across 1 non-en locale')
  })

  it('keeps stale findings warn-only in normal mode and escalates to error under strictStale', () => {
    const fx = makeFixture()
    fx.writeJson(fx.messagesRoot, 'de/common.json', {
      'demo.open': 'Ordner {name} in Cmdr öffnen…',
      '@demo.open': { sourceHash: '0000000' },
    })

    const warnLines: string[] = []
    const warnOutcome = runCatalogChecks({
      ...fx,
      ci: true,
      strictStale: false,
      write: (line) => warnLines.push(line),
    })
    expect(warnOutcome.exitCode).toBe(CATALOG_CHECK_WARN)
    expect(warnLines.join('\n')).toContain('=== Stale translations [stale] (warn) ===')

    const strictLines: string[] = []
    const strictOutcome = runCatalogChecks({
      ...fx,
      ci: true,
      strictStale: true,
      write: (line) => strictLines.push(line),
    })
    expect(strictOutcome.exitCode).toBe(CATALOG_CHECK_ERROR)
    expect(strictLines.join('\n')).toContain('=== Stale translations [stale] (fail) ===')
    expect(strictLines.join('\n')).toContain('CMDR_I18N_STALE_STRICT=1')
  })

  it('treats coverage gaps as warn locally and error in --ci, while keeping englishBranches warn-only in --ci', () => {
    const fx = makeFixture()
    fx.writeJson(fx.messagesRoot, 'en/common.json', {
      'demo.open': 'Open folder {name} in Cmdr…',
      'demo.missing': 'Cancel',
    })

    const localOutcome = runCatalogChecks({ ...fx, ci: false, write: () => {} })
    expect(localOutcome.exitCode).toBe(CATALOG_CHECK_WARN)

    const ciOutcome = runCatalogChecks({ ...fx, ci: true, write: () => {} })
    expect(ciOutcome.exitCode).toBe(CATALOG_CHECK_ERROR)

    // Now replace missing key with a translated plural that leaves one non-English sibling branch in English:
    const pluralEn = '{count, plural, one {# folder} other {# folders}}'
    const pluralPl = '{count, plural, one {# katalog} few {# katalogi} many {# folders} other {# katalogów}}'
    mkdirSync(join(fx.messagesRoot, 'pl'), { recursive: true })
    fx.writeJson(fx.messagesRoot, 'en/common.json', {
      'demo.count': pluralEn,
    })
    fx.writeJson(fx.messagesRoot, 'de/common.json', {
      'demo.count': '{count, plural, one {# Ordner} other {# Ordner}}',
      '@demo.count': { sourceHash: sourceHash(pluralEn) },
    })
    fx.writeJson(fx.messagesRoot, 'pl/common.json', {
      'demo.count': pluralPl,
      '@demo.count': { sourceHash: sourceHash(pluralEn) },
    })

    const branchWarnCi = runCatalogChecks({
      ...fx,
      ci: true,
      onlySections: ['coverage'],
      write: () => {},
    })
    expect(branchWarnCi.exitCode).toBe(CATALOG_CHECK_WARN)
  })

  it('fails with CATALOG_CHECK_ERROR on placeholder parity, broken ICU, or termbase schema errors', () => {
    const fx = makeFixture()
    fx.writeJson(fx.messagesRoot, 'de/common.json', {
      'demo.open': 'Ordner {wrongName} in Cmdr öffnen…',
      '@demo.open': { sourceHash: sourceHash('Open folder {name} in Cmdr…') },
    })

    const lines: string[] = []
    const outcome = runCatalogChecks({
      ...fx,
      ci: false,
      write: (line) => lines.push(line),
    })
    expect(outcome.exitCode).toBe(CATALOG_CHECK_ERROR)
    expect(lines.join('\n')).toContain('=== Placeholder and tag parity [parity] (fail) ===')
  })

  it('rejects unknown --only section names in parseCatalogCheckArgs', () => {
    expect(() => parseCatalogCheckArgs(['--only', 'parity,not-a-section'])).toThrow(/Unknown --only section/)
    expect(parseCatalogCheckArgs(['--only', 'parity,stale', '--ci'])).toEqual({
      ci: true,
      strictStale: undefined,
      listAll: undefined,
      adoptMechanics: undefined,
      onlySections: ['parity', 'stale'],
      messagesRoot: undefined,
      docsRoot: undefined,
    })
  })
})
