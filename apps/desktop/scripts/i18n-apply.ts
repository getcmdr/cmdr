#!/usr/bin/env node
/**
 * `pnpm i18n:apply`: writes a translator's batch into one or more locales' catalogs
 * and stamps each key with its source's current hash, so a translated key leaves the
 * stale list in the same step. Planning and validation live in `i18n-apply-lib.ts`.
 *
 *   --lang <tag> | a,b | all  the locales; `all` is every full translation, plus each overlay whose newest run
 *                             directory has a values file
 *   --values <file.json>      key → value (string, per-OS branches, or null to drop an overlay fork), plus optional
 *                             "@key": { "sameAsSourceJustification": "…" }. With several locales the file is
 *                             { "<tag>": { key: value } }, and `all` means the locales it names. Default: each
 *                             locale's `values.json` in its newest run directory (`pnpm i18n:brief` makes it)
 *   --expect-keys <file>      keys the batch should cover, one per line (`#` comments); reports the gaps.
 *                             Default: the `keys.txt` beside each locale's values file, when there is one
 *   --changed-since <ref>     the same, for every English key changed since this branch left <ref>
 *   --dry-run                 validate and report, write nothing
 *   --messages-root <dir>     fixtures
 *
 * Every locale is planned first, and one refused value anywhere writes nothing in
 * any locale: a re-run after the fix is cheap (an applied value reports as already
 * current), while a half-applied multi-locale batch is easy to lose track of.
 * An overlay named with its base (`es-419` with `es`, in either order) is checked
 * and stamped against the base text the same run writes.
 *
 * Exit 0 when written (or a clean dry run), 1 when any value is refused (nothing
 * is written then), 2 on a usage error. Process: `docs/i18n/translator-instructions.md`.
 */

import { existsSync, readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { parseArgs } from 'node:util'
import { BASE_LOCALE, listLocales, loadCatalog, resolveLocaleSource } from './i18n-catalog-lib.ts'
import { changedKeys } from './i18n-brief-select.ts'
import { EXIT_CLEAN, EXIT_ERROR, EXIT_ISSUES } from './i18n-locale-check-lib.ts'
import { englishAt, latestWorkDir, readListFile } from './i18n-repo-lib.ts'
import { parseValuesFile, planApply, uncoveredKeys, writePlan } from './i18n-apply-lib.ts'
import type { ApplyPlan, ValuesFile } from './i18n-apply-lib.ts'

/** The parsed flags. */
export interface ApplyArgs {
  /** the locales named, or `all` */
  langs: string[] | 'all'
  /** the values file; `undefined` means each locale's newest run directory's `values.json` */
  values?: string
  expectKeys?: string
  changedSince?: string
  dryRun: boolean
  messagesRoot?: string
}

/**
 * Parses the flags strictly: the locales, a values file, nothing stray.
 * @param argv `process.argv.slice(2)`
 */
export function parseApplyArgs(argv: string[]): ApplyArgs {
  const { values, positionals } = parseArgs({
    args: argv,
    options: {
      lang: { type: 'string' },
      values: { type: 'string' },
      'expect-keys': { type: 'string' },
      'changed-since': { type: 'string' },
      'dry-run': { type: 'boolean', default: false },
      'messages-root': { type: 'string' },
    },
    allowPositionals: true,
  })
  if (positionals.length > 0) throw new Error(`Unexpected argument(s): ${positionals.join(' ')}.`)
  const named = (values.lang ?? '')
    .split(',')
    .map((tag) => tag.trim())
    .filter((tag) => tag !== '')
  if (named.length === 0) throw new Error('Pass --lang <tag>, --lang <tag>,<tag>…, or --lang all.')
  if (named.includes('all') && named.length > 1) throw new Error('--lang all takes no other locales.')
  return {
    langs: named[0] === 'all' ? 'all' : [...new Set(named)],
    values: values.values,
    expectKeys: values['expect-keys'],
    changedSince: values['changed-since'],
    dryRun: values['dry-run'],
    messagesRoot: values['messages-root'],
  }
}

/** One locale's batch: where its values came from, the values, and the keys it's expected to cover. */
export interface ApplyTarget {
  tag: string
  valuesPath?: string
  values: ValuesFile
  /** `undefined` when no expected-keys source applies */
  expected?: string[]
}

/** Where `resolveTargets` looks: fixtures for the catalogs and the run directories. */
export interface TargetRoots {
  messagesRoot?: string
  workRoot?: string
}

const readJson = (path: string): unknown => JSON.parse(readFileSync(path, 'utf8'))

/** `values.json` in the locale's newest run directory, or `undefined` when there's none. */
function runValuesPath(tag: string, workRoot: string | undefined): string | undefined {
  const dir = latestWorkDir(tag, workRoot === undefined ? {} : { root: workRoot })
  const path = dir === undefined ? undefined : join(dir, 'values.json')
  return path !== undefined && existsSync(path) ? path : undefined
}

/** The newest-run values file of one named locale, or the error that says how to make one. */
function requiredRunValuesPath(tag: string, workRoot: string | undefined): string {
  const path = runValuesPath(tag, workRoot)
  if (path !== undefined) return path
  throw new Error(
    `No values file for ${tag} in its newest run directory: run pnpm i18n:brief --lang ${tag} and write values.json there, or pass --values <file>.`,
  )
}

const isObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === 'object' && value !== null && !Array.isArray(value)

/** Splits a `{ "<tag>": { key: value } }` file into one values file per locale, checking the tags against `--lang`. */
function splitLocaleValues(
  raw: unknown,
  { langs, path, available }: { langs: string[] | 'all'; path: string; available: readonly string[] },
): Map<string, ValuesFile> {
  if (!isObject(raw)) throw new Error(`${path}: with several locales, the file maps each locale tag to its values.`)
  const tags = Object.keys(raw)
  const unknown = tags.filter((tag) => !available.includes(tag) || tag === BASE_LOCALE)
  if (unknown.length > 0) {
    throw new Error(
      `${path}: ${unknown.join(', ')} isn't a locale to write. With several locales, the file is { "<tag>": { key: value } }.`,
    )
  }
  if (langs !== 'all') {
    const missing = langs.filter((tag) => !tags.includes(tag))
    if (missing.length > 0) throw new Error(`${path} has no values for ${missing.join(', ')}.`)
    const extra = tags.filter((tag) => !langs.includes(tag))
    if (extra.length > 0) throw new Error(`${path} names ${extra.join(', ')}, which --lang doesn't.`)
  }
  const files = new Map<string, ValuesFile>()
  for (const tag of langs === 'all' ? tags : langs) {
    try {
      files.set(tag, parseValuesFile(raw[tag]))
    } catch (error) {
      throw new Error(`${path} (${tag}): ${error instanceof Error ? error.message : String(error)}`, { cause: error })
    }
  }
  return files
}

/**
 * The keys the batch is expected to cover, from `--expect-keys` and `--changed-since`, deduplicated; with neither,
 * the `keys.txt` the brief left beside the locale's values file.
 */
function expectedKeys(args: ApplyArgs, valuesPath: string | undefined): string[] | undefined {
  const beside = valuesPath === undefined ? undefined : join(dirname(valuesPath), 'keys.txt')
  const besideFile = beside !== undefined && existsSync(beside) ? beside : undefined
  const expectKeys = args.expectKeys ?? (args.changedSince ? undefined : besideFile)
  if (!expectKeys && !args.changedSince) return undefined
  const listed = expectKeys ? readListFile(expectKeys) : []
  const changed = args.changedSince
    ? changedKeys(loadCatalog(BASE_LOCALE, args.messagesRoot).messages, englishAt(args.changedSince, args.messagesRoot))
    : []
  return [...new Set([...listed, ...changed])]
}

/**
 * Every locale the call targets, with its values and expected keys: tag order for `all`, `--lang` order otherwise.
 * Throws (a usage error) on an unknown locale, a missing values file, or a values file that doesn't match `--lang`.
 */
export function resolveTargets(args: ApplyArgs, roots: TargetRoots = {}): ApplyTarget[] {
  const messagesRoot = roots.messagesRoot ?? args.messagesRoot
  const available = listLocales(messagesRoot)
  const target = (tag: string, valuesPath: string | undefined, values: ValuesFile): ApplyTarget => ({
    tag,
    valuesPath,
    values,
    expected: expectedKeys(args, valuesPath),
  })
  const { langs } = args
  if (langs !== 'all') {
    const unknown = langs.filter((tag) => !available.includes(tag) || tag === BASE_LOCALE)
    if (unknown.length > 0) {
      throw new Error(`Not a locale to write: ${unknown.join(', ')} (have: ${available.join(', ')}).`)
    }
  }
  if (args.values !== undefined) {
    const raw = readJson(args.values)
    if (langs !== 'all' && langs.length === 1) return [target(langs[0], args.values, parseValuesFile(raw))]
    const split = splitLocaleValues(raw, { langs, path: args.values, available })
    return [...split].map(([tag, values]) => target(tag, args.values, values))
  }
  const isOverlay = (tag: string) => resolveLocaleSource(tag, available).isOverlay
  const tags =
    langs === 'all'
      ? available.filter(
          (tag) => tag !== BASE_LOCALE && (!isOverlay(tag) || runValuesPath(tag, roots.workRoot) !== undefined),
        )
      : langs
  return tags.map((tag) => {
    const path = requiredRunValuesPath(tag, roots.workRoot)
    return target(tag, path, parseValuesFile(readJson(path)))
  })
}

/** What `applyAll` did: each locale's plan, and whether any value anywhere was refused (then nothing was written). */
export interface ApplyAllResult {
  plans: ApplyPlan[]
  refused: boolean
}

/**
 * Plans every target, in the order given. An overlay whose base is a target too (`es-419` with `es`) is planned after
 * it, against the base's planned text: the one on disk is stale the moment the run writes.
 */
function planAll(targets: readonly Pick<ApplyTarget, 'tag' | 'values'>[], messagesRoot?: string): ApplyPlan[] {
  const available = listLocales(messagesRoot)
  const valuesOf = new Map(targets.map(({ tag, values }) => [tag, values]))
  const plans = new Map<string, ApplyPlan>()
  const planOf = (tag: string, values: ValuesFile): ApplyPlan => {
    const planned = plans.get(tag)
    if (planned !== undefined) return planned
    const { overrides, isOverlay } = resolveLocaleSource(tag, available)
    const baseValues = isOverlay ? valuesOf.get(overrides) : undefined
    const basePlan = baseValues === undefined ? undefined : planOf(overrides, baseValues)
    const plan = planApply({ tag, values, messagesRoot, basePlan })
    plans.set(tag, plan)
    return plan
  }
  return targets.map(({ tag, values }) => planOf(tag, values))
}

/** Plans every target, then writes them all, or nothing when any locale has a refusal (or on a dry run). */
export function applyAll(
  targets: readonly Pick<ApplyTarget, 'tag' | 'values'>[],
  { messagesRoot, dryRun }: { messagesRoot?: string; dryRun: boolean },
): ApplyAllResult {
  const plans = planAll(targets, messagesRoot)
  const refused = plans.some((plan) => plan.refused.length > 0)
  if (!refused && !dryRun) for (const plan of plans) writePlan(plan, messagesRoot)
  return { plans, refused }
}

/** The opening line of a clean plan's report. */
function cleanVerb({ dryRun, blocked }: { dryRun: boolean; blocked: boolean }): string {
  if (dryRun) return 'Would write'
  return blocked ? 'Planned clean, but not written (another locale was refused):' : 'Wrote'
}

function report(plan: ApplyPlan, target: ApplyTarget, flags: { dryRun: boolean; blocked: boolean }): void {
  const where = join('messages', plan.tag)
  if (plan.refused.length > 0) {
    console.log(`Refused ${String(plan.refused.length)} value(s), so nothing was written to ${where}/:`)
    for (const { key, reason } of plan.refused) console.log(`  ✗ ${key}: ${reason}`)
  } else {
    const restamped = plan.writes.filter((write) => write.restamped).length
    const files = [...plan.files.keys()].join(', ') || 'no files'
    console.log(
      `${cleanVerb(flags)} ${String(plan.writes.length)} key(s) to ${where}/ (${files}), ${String(restamped)} restamped; ${String(plan.unchanged.length)} already current.`,
    )
  }
  for (const note of plan.notes) console.log(`  · ${note}`)
  if (target.expected !== undefined) reportCoverage(target.expected, target.values)
  if (plan.refused.length === 0 && !flags.dryRun && !flags.blocked && plan.writes.length > 0) {
    const keysFile = target.valuesPath === undefined ? undefined : join(dirname(target.valuesPath), 'keys.txt')
    const scope = keysFile !== undefined && existsSync(keysFile) ? ` --keys-file ${keysFile}` : ''
    console.log(`Next: pnpm i18n:check-locale ${plan.tag}${scope}`)
  }
}

/** The expected keys the values file gives no value for. */
function reportCoverage(expected: readonly string[], values: ValuesFile): void {
  const gaps = uncoveredKeys(expected, values)
  if (gaps.length === 0) {
    console.log(`Covers all ${String(expected.length)} expected key(s).`)
    return
  }
  console.log(`Not covered by this batch (${String(gaps.length)} of ${String(expected.length)}):`)
  for (const key of gaps) console.log(`  - ${key}`)
}

function main(): number {
  const args = parseApplyArgs(process.argv.slice(2))
  const targets = resolveTargets(args)
  const { plans, refused } = applyAll(targets, { messagesRoot: args.messagesRoot, dryRun: args.dryRun })
  plans.forEach((plan, index) => {
    const target = targets[index]
    if (targets.length > 1) console.log(`\n== ${plan.tag} ==`)
    if (target.valuesPath !== undefined) console.log(`Values: ${target.valuesPath}`)
    report(plan, target, { dryRun: args.dryRun, blocked: refused })
  })
  if (refused && targets.length > 1) {
    const bad = plans.filter((plan) => plan.refused.length > 0).map((plan) => plan.tag)
    console.log(
      `\nNothing was written in any locale: ${bad.join(', ')} had refusals. Fix them and re-run the same call.`,
    )
  }
  return refused ? EXIT_ISSUES : EXIT_CLEAN
}

if (process.argv[1] && import.meta.filename === process.argv[1]) {
  try {
    process.exit(main())
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error))
    process.exit(EXIT_ERROR)
  }
}
