#!/usr/bin/env node
/**
 * Unified single-pass i18n catalog validator (`desktop-i18n-catalogs` / `i18n-catalogs`).
 *
 * Loads the locale catalogs and termbase registries once in memory (`withCatalogCache`)
 * and runs all twelve locale catalog checks in one Node invocation, preserving
 * each check's exact error vs warn-only semantics, local baseline shrink-wrapping,
 * `--ci` coverage enforcement, and `CMDR_I18N_STALE_STRICT=1` release-strict escalation:
 *
 *  - Error on findings: `parity`, `icu`, `platform-select`, `plural`, `aria-label`,
 *    `termbase` schema, `mechanics` schema, and `term-consistency` `@key.agreesWith` schema.
 *  - Error in `--ci`, warn locally: `coverage` gaps (`missing`, `identical`,
 *    `sourceTextOnly`, `untranslatedPlatformBranches`). `coverage` `englishBranches`
 *    stays warn-only in both modes.
 *  - Error under `CMDR_I18N_STALE_STRICT=1` (`--strict-stale`), warn otherwise: `stale`.
 *  - Warn on findings: `termbase` drift/budget growth, `mechanics` typography past
 *    baseline, `term-consistency` divergences/stale allows, `dont-translate`, `quoted-labels`.
 *
 * Exit codes:
 *  - `0` (`CATALOG_CHECK_CLEAN`): every check passed.
 *  - `20` (`CATALOG_CHECK_WARN`): only warn-class findings occurred.
 *  - `21` (`CATALOG_CHECK_ERROR`): at least one error-class check failed.
 *  - `2` (`EXIT_ERROR`): invalid CLI arguments or an unexpected runtime exception.
 */

import { parseArgs } from 'node:util'
import { BASE_LOCALE, isCheckedLocale, listLocales, loadCatalog, withCatalogCache } from './i18n-catalog-lib.ts'
import { runAriaCheck } from './i18n-check-aria-label.ts'
import { EXIT_WARN as COVERAGE_EXIT_WARN, runCoverageCheck } from './i18n-check-coverage.ts'
import { runDontTranslateCheck } from './i18n-check-dont-translate.ts'
import { runIcuCheck } from './i18n-check-icu.ts'
import * as mechanics from './i18n-check-mechanics.ts'
import { runParityCheck } from './i18n-check-parity.ts'
import { runPlatformSelectCheck } from './i18n-check-platform-select.ts'
import { runPluralCheck } from './i18n-check-plural.ts'
import { runQuotedLabelsCheck } from './i18n-check-quoted-labels.ts'
import { STALE_STRICT_ENV, runStaleCheck } from './i18n-check-stale.ts'
import * as termConsistency from './i18n-check-term-consistency.ts'
import * as termbase from './i18n-check-termbase.ts'
import { EXIT_CLEAN, EXIT_ERROR } from './i18n-locale-check-lib.ts'
import { loadConceptsFor } from './i18n-termbase-lib.ts'

export const CATALOG_CHECK_CLEAN = 0
export const CATALOG_CHECK_WARN = 20
export const CATALOG_CHECK_ERROR = 21

export const ALL_CATALOG_SECTIONS = [
  'parity',
  'icu',
  'platform-select',
  'plural',
  'aria-label',
  'coverage',
  'stale',
  'termbase',
  'mechanics',
  'term-consistency',
  'dont-translate',
  'quoted-labels',
] as const

export type CatalogSectionId = (typeof ALL_CATALOG_SECTIONS)[number]

export type SectionSeverity = 'clean' | 'warn' | 'error'

export interface SectionResult {
  id: CatalogSectionId
  title: string
  severity: SectionSeverity
  lines: string[]
  ratcheted: string[]
}

export interface RunCatalogChecksOptions {
  messagesRoot?: string
  docsRoot?: string
  termbaseBaselinePath?: string
  mechanicsBaselinePath?: string
  termAllowlistPath?: string
  quotedLabelsAllowlistPath?: string
  ci?: boolean
  strictStale?: boolean
  listAll?: boolean
  adoptMechanics?: string
  onlySections?: readonly CatalogSectionId[]
  write?: (line: string) => void
}

export interface CatalogChecksOutcome {
  exitCode: typeof CATALOG_CHECK_CLEAN | typeof CATALOG_CHECK_WARN | typeof CATALOG_CHECK_ERROR
  sections: SectionResult[]
  localeCount: number
}

function runBuffered(fn: (write: (line: string) => void) => SectionSeverity): {
  severity: SectionSeverity
  lines: string[]
} {
  const lines: string[] = []
  const severity = fn((line) => {
    lines.push(line)
  })
  return { severity, lines }
}

function buildSectionRunners(opts: {
  messagesRoot: string | undefined
  docsRoot: string | undefined
  termbaseBaselinePath: string
  mechanicsBaselinePath: string
  termAllowlistPath: string
  quotedLabelsAllowlistPath: string | undefined
  ci: boolean
  strictStale: boolean
  listAll: boolean
  adoptMechanics: string | undefined
  canShrinkWrap: boolean
}): Record<CatalogSectionId, () => SectionResult> {
  const {
    messagesRoot,
    docsRoot,
    termbaseBaselinePath,
    mechanicsBaselinePath,
    termAllowlistPath,
    quotedLabelsAllowlistPath,
    ci,
    strictStale,
    listAll,
    adoptMechanics,
    canShrinkWrap,
  } = opts

  return {
    parity: () => {
      const { severity, lines } = runBuffered((write) =>
        runParityCheck({ messagesRoot, write }) === EXIT_CLEAN ? 'clean' : 'error',
      )
      return { id: 'parity', title: 'Placeholder and tag parity', severity, lines, ratcheted: [] }
    },

    icu: () => {
      const { severity, lines } = runBuffered((write) =>
        runIcuCheck({ messagesRoot, write }) === EXIT_CLEAN ? 'clean' : 'error',
      )
      return { id: 'icu', title: 'Message syntax (ICU and raw)', severity, lines, ratcheted: [] }
    },

    'platform-select': () => {
      const { severity, lines } = runBuffered((write) =>
        runPlatformSelectCheck({ messagesRoot, write }) === EXIT_CLEAN ? 'clean' : 'error',
      )
      return { id: 'platform-select', title: 'Platform-select shape', severity, lines, ratcheted: [] }
    },

    plural: () => {
      const { severity, lines } = runBuffered((write) =>
        runPluralCheck({ messagesRoot, write }) === EXIT_CLEAN ? 'clean' : 'error',
      )
      return { id: 'plural', title: 'Plural-category coverage', severity, lines, ratcheted: [] }
    },

    'aria-label': () => {
      const { severity, lines } = runBuffered((write) =>
        runAriaCheck({ messagesRoot, write }) === EXIT_CLEAN ? 'clean' : 'error',
      )
      return { id: 'aria-label', title: 'Aria-label containment', severity, lines, ratcheted: [] }
    },

    coverage: () => {
      const { severity, lines } = runBuffered((write) => {
        const code = runCoverageCheck({ messagesRoot, write })
        if (code === EXIT_CLEAN) return 'clean'
        if (code === COVERAGE_EXIT_WARN) return 'warn'
        if (!ci) {
          write('(warn locally so in-flight English edits do not block commits; fails in --ci)')
          return 'warn'
        }
        return 'error'
      })
      return { id: 'coverage', title: 'Translation coverage', severity, lines, ratcheted: [] }
    },

    stale: () => {
      const { severity, lines } = runBuffered((write) => {
        const code = runStaleCheck({ messagesRoot, strict: strictStale, write })
        if (code === EXIT_CLEAN) return 'clean'
        if (strictStale) {
          write(`(${STALE_STRICT_ENV}=1 escalated stale translations to a release-blocking failure)`)
          return 'error'
        }
        return 'warn'
      })
      return { id: 'stale', title: 'Stale translations', severity, lines, ratcheted: [] }
    },

    termbase: () => {
      const ratcheted: string[] = []
      const { severity, lines } = runBuffered((write) => {
        const baseline = termbase.loadBaseline(termbaseBaselinePath)
        const outcome = termbase.inspectTermbase({ messagesRoot, docsRoot, baseline })
        const code = termbase.report(outcome, write, listAll)
        if (canShrinkWrap && outcome.schemaErrors.length === 0) {
          for (const locale of termbase.shrinkWrap(outcome, baseline, termbaseBaselinePath)) {
            ratcheted.push(`termbase:${locale}`)
          }
        }
        if (code === EXIT_CLEAN) return 'clean'
        return code === termbase.EXIT_SCHEMA ? 'error' : 'warn'
      })
      return { id: 'termbase', title: 'Termbase schema and drift', severity, lines, ratcheted }
    },

    mechanics: () => {
      const ratcheted: string[] = []
      const { severity, lines } = runBuffered((write) => {
        const baseline = mechanics.loadBaseline(mechanicsBaselinePath)
        const outcome = mechanics.inspectMechanics({ messagesRoot, docsRoot, baseline })
        if (adoptMechanics !== undefined) {
          const count = mechanics.adopt(outcome, baseline, adoptMechanics, mechanicsBaselinePath)
          write(`(recorded ${adoptMechanics} at ${String(count)} findings; it ratchets down from here)`)
        }
        const code = mechanics.report(outcome, write, listAll)
        if (canShrinkWrap && outcome.schemaErrors.length === 0) {
          for (const locale of mechanics.shrinkWrap(outcome, baseline, mechanicsBaselinePath)) {
            ratcheted.push(`mechanics:${locale}`)
          }
        }
        if (code === EXIT_CLEAN) return 'clean'
        return code === mechanics.EXIT_SCHEMA ? 'error' : 'warn'
      })
      return { id: 'mechanics', title: 'Typography mechanics', severity, lines, ratcheted }
    },

    'term-consistency': () => {
      const ratcheted: string[] = []
      const { severity, lines } = runBuffered((write) => {
        const base = loadCatalog(BASE_LOCALE, messagesRoot)
        const problems = termConsistency.agreementProblems(base)
        if (problems.length > 0) {
          write(`Malformed @key.agreesWith in ${BASE_LOCALE}:`)
          for (const problem of problems) write(`  - ${problem}`)
          return 'error'
        }
        const allowlist = termConsistency.loadAllowlist(termAllowlistPath)
        const concepts = loadConceptsFor(undefined, docsRoot)
        const outcomes = termConsistency.inspectLocales({ messagesRoot, allowlist, concepts })
        const code = termConsistency.report(outcomes, write, { listAll })
        if (canShrinkWrap) {
          for (const locale of termConsistency.shrinkWrap(outcomes, allowlist, termAllowlistPath)) {
            ratcheted.push(`term-consistency:${locale}`)
          }
        }
        return code === EXIT_CLEAN ? 'clean' : 'warn'
      })
      return { id: 'term-consistency', title: 'Term consistency', severity, lines, ratcheted }
    },

    'dont-translate': () => {
      const { severity, lines } = runBuffered((write) =>
        runDontTranslateCheck({ messagesRoot, write }) === EXIT_CLEAN ? 'clean' : 'warn',
      )
      return { id: 'dont-translate', title: "Don't-translate tokens", severity, lines, ratcheted: [] }
    },

    'quoted-labels': () => {
      const { severity, lines } = runBuffered((write) =>
        runQuotedLabelsCheck({ messagesRoot, allowlistPath: quotedLabelsAllowlistPath, write }) === EXIT_CLEAN
          ? 'clean'
          : 'warn',
      )
      return { id: 'quoted-labels', title: 'Quoted labels', severity, lines, ratcheted: [] }
    },
  }
}

function formatOutcomeReport(
  sections: readonly SectionResult[],
  localeCount: number,
  listAll: boolean,
  out: (line: string) => void,
): typeof CATALOG_CHECK_CLEAN | typeof CATALOG_CHECK_WARN | typeof CATALOG_CHECK_ERROR {
  const errors = sections.filter((s) => s.severity === 'error')
  const warns = sections.filter((s) => s.severity === 'warn')
  const cleans = sections.filter((s) => s.severity === 'clean')
  const ratcheted = sections.flatMap((s) => s.ratcheted)

  for (const section of errors) {
    out(`=== ${section.title} [${section.id}] (fail) ===`)
    for (const line of section.lines) out(line)
    out('')
  }
  for (const section of warns) {
    out(`=== ${section.title} [${section.id}] (warn) ===`)
    for (const line of section.lines) out(line)
    out('')
  }
  if (listAll) {
    for (const section of cleans) {
      out(`=== ${section.title} [${section.id}] (clean) ===`)
      for (const line of section.lines) out(line)
      out('')
    }
  }
  if (ratcheted.length > 0) {
    out(`(ratcheted baselines: ${ratcheted.join(', ')})`)
  }

  const localesLabel = `${String(localeCount)} non-${BASE_LOCALE} ${localeCount === 1 ? 'locale' : 'locales'}`
  if (errors.length > 0) {
    const failIds = errors.map((s) => s.id).join(', ')
    const warnSuffix = warns.length > 0 ? `; plus warnings in ${warns.map((s) => s.id).join(', ')}` : ''
    out(`i18n catalogs: failed [${failIds}]${warnSuffix} across ${localesLabel}`)
    return CATALOG_CHECK_ERROR
  }
  if (warns.length > 0) {
    const warnIds = warns.map((s) => s.id).join(', ')
    out(
      `i18n catalogs: warnings in [${warnIds}] across ${localesLabel} (${String(cleans.length)}/${String(sections.length)} checks clean)`,
    )
    return CATALOG_CHECK_WARN
  }
  out(`All ${String(sections.length)} i18n catalog checks clean across ${localesLabel}`)
  return CATALOG_CHECK_CLEAN
}

/**
 * Runs the twelve catalog checks in a single shared-cache pass.
 */
export function runCatalogChecks(options: RunCatalogChecksOptions = {}): CatalogChecksOutcome {
  const ci = options.ci ?? Boolean(process.env.CI)
  const strictStale = options.strictStale ?? process.env[STALE_STRICT_ENV] === '1'
  const listAll = options.listAll ?? false
  const out =
    options.write ??
    ((line: string) => {
      console.log(line)
    })

  const isFixture =
    options.messagesRoot !== undefined ||
    options.docsRoot !== undefined ||
    options.termbaseBaselinePath !== undefined ||
    options.mechanicsBaselinePath !== undefined ||
    options.termAllowlistPath !== undefined ||
    options.quotedLabelsAllowlistPath !== undefined
  const canShrinkWrap = !ci && !isFixture && options.onlySections === undefined

  return withCatalogCache(() => {
    const available = listLocales(options.messagesRoot)
    const localeCount = available.filter((tag) => tag !== BASE_LOCALE && isCheckedLocale(tag)).length
    const runners = buildSectionRunners({
      messagesRoot: options.messagesRoot,
      docsRoot: options.docsRoot,
      termbaseBaselinePath: options.termbaseBaselinePath ?? termbase.BASELINE_PATH,
      mechanicsBaselinePath: options.mechanicsBaselinePath ?? mechanics.BASELINE_PATH,
      termAllowlistPath: options.termAllowlistPath ?? termConsistency.ALLOWLIST_PATH,
      quotedLabelsAllowlistPath: options.quotedLabelsAllowlistPath,
      ci,
      strictStale,
      listAll,
      adoptMechanics: options.adoptMechanics,
      canShrinkWrap,
    })

    const selected = options.onlySections ?? ALL_CATALOG_SECTIONS
    const sections = selected.map((id) => runners[id]())
    const exitCode = formatOutcomeReport(sections, localeCount, listAll, out)
    return { exitCode, sections, localeCount }
  })
}

export function parseCatalogCheckArgs(argv: readonly string[]): RunCatalogChecksOptions {
  const { values } = parseArgs({
    args: [...argv],
    options: {
      ci: { type: 'boolean' },
      'strict-stale': { type: 'boolean' },
      list: { type: 'boolean' },
      'adopt-mechanics': { type: 'string' },
      only: { type: 'string' },
      'messages-root': { type: 'string' },
      'docs-root': { type: 'string' },
    },
    strict: true,
  })

  let onlySections: CatalogSectionId[] | undefined
  if (values.only !== undefined) {
    const valid = new Set<string>(ALL_CATALOG_SECTIONS)
    const requested = values.only
      .split(',')
      .map((s) => s.trim())
      .filter(Boolean)
    const unknown = requested.filter((s) => !valid.has(s))
    if (unknown.length > 0) {
      throw new Error(`Unknown --only section(s): ${unknown.join(', ')} (valid: ${ALL_CATALOG_SECTIONS.join(', ')})`)
    }
    onlySections = requested as CatalogSectionId[]
  }

  return {
    ci: values.ci,
    strictStale: values['strict-stale'],
    listAll: values.list,
    adoptMechanics: values['adopt-mechanics'],
    onlySections,
    messagesRoot: values['messages-root'],
    docsRoot: values['docs-root'],
  }
}

if (process.argv[1] && import.meta.filename === process.argv[1]) {
  try {
    const opts = parseCatalogCheckArgs(process.argv.slice(2))
    const { exitCode } = runCatalogChecks(opts)
    process.exit(exitCode)
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error))
    process.exit(EXIT_ERROR)
  }
}
