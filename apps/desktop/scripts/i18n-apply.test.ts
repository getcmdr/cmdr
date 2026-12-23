/**
 * Tests for `pnpm i18n:apply` (`i18n-apply-lib.ts`): the translator's one write
 * path into a locale catalog. Each case builds a throwaway `messages/` root.
 *
 * The load-bearing promises: a batch with ONE bad value writes nothing; a written
 * key carries its source's current hash; untouched lines stay byte for byte; and
 * a per-OS entry that leaves `macos` out keeps the catalog's macOS text exactly.
 */
import { afterEach, beforeEach, describe, expect, it } from 'vitest'
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { parseValuesFile, planApply, uncoveredKeys, writePlan } from './i18n-apply-lib.ts'
import { sourceHash } from './i18n-catalog-lib.ts'
import { applyAll, parseApplyArgs, resolveTargets } from './i18n-apply.ts'
import { latestWorkDir, newWorkDir } from './i18n-repo-lib.ts'

let root: string

const write = (tag: string, area: string, obj: Record<string, unknown>) => {
  mkdirSync(join(root, tag), { recursive: true })
  writeFileSync(join(root, tag, area), JSON.stringify(obj, null, 2) + '\n', 'utf8')
}
const raw = (tag: string, area = 'files.json') => readFileSync(join(root, tag, area), 'utf8')
const read = (tag: string, area = 'files.json') => JSON.parse(raw(tag, area)) as Record<string, unknown>

const PER_OS = '{platform, select, macos {Move to Trash} windows {Delete} other {Move to Trash}}'

/** Plans and, when clean, writes. */
function apply(tag: string, values: Record<string, unknown>) {
  const plan = planApply({ tag, values: parseValuesFile(values), messagesRoot: root })
  if (plan.refused.length === 0) writePlan(plan, root)
  return plan
}

beforeEach(() => {
  root = mkdtempSync(join(tmpdir(), 'cmdr-i18n-apply-'))
  write('en', 'files.json', {
    'files.copy': 'Copy {count} files',
    '@files.copy': { description: 'A button.' },
    'files.trash': PER_OS,
    'files.title': 'Files',
  })
  write('de', 'files.json', {
    'files.copy': 'Copy {count} files',
    '@files.copy': { sourceHash: sourceHash('Copy {count} files') },
    'files.trash': '{platform, select, macos {In den Papierkorb legen} windows {Delete} other {Move to Trash}}',
    '@files.trash': { sourceHash: sourceHash('In den Papierkorb') },
    'files.title': 'Dateien',
    '@files.title': { sourceHash: sourceHash('Files'), reviewed: true },
  })
})

afterEach(() => {
  rmSync(root, { recursive: true, force: true })
})

describe('planApply on a full translation', () => {
  it('writes the value, stamps the current English, and leaves untouched lines byte for byte', () => {
    const before = raw('de')
    const plan = apply('de', { 'files.copy': '{count} Dateien kopieren' })

    expect(plan.refused).toEqual([])
    const after = raw('de')
    expect(read('de')['files.copy']).toBe('{count} Dateien kopieren')
    expect(read('de')['@files.copy']).toEqual({ sourceHash: sourceHash('Copy {count} files') })
    const changed = after.split('\n').filter((line, i) => line !== before.split('\n')[i])
    expect(changed).toEqual(['  "files.copy": "{count} Dateien kopieren",'])
  })

  it('refuses the whole batch when one value breaks a mechanic, and writes nothing', () => {
    const before = raw('de')
    const plan = apply('de', { 'files.copy': '{count} Dateien kopieren', 'files.title': 'Dateien {extra}' })

    expect(plan.refused.map((r) => r.key)).toEqual(['files.title'])
    expect(plan.refused[0].reason).toContain('placeholders')
    expect(raw('de')).toBe(before)
  })

  it('refuses invalid ICU, a broken per-OS block, and a key English lacks', () => {
    const plan = planApply({
      tag: 'de',
      messagesRoot: root,
      values: parseValuesFile({
        'files.copy': '{count Dateien',
        'files.trash': 'Papierkorb',
        'files.nope': 'x',
      }),
    })
    const reasons = Object.fromEntries(plan.refused.map((r) => [r.key, r.reason]))
    expect(reasons['files.copy']).toContain('invalid ICU')
    expect(reasons['files.trash']).toContain('a plain value, but its source is a block')
    expect(reasons['files.nope']).toContain('not an English key')
  })

  it('adds a batch key the catalog lacks as sync-locale-keys would, then writes its translation', () => {
    write('en', 'files.json', {
      'files.copy': 'Copy {count} files',
      'files.new': 'New file',
      'files.other': 'Other',
      'files.trash': PER_OS,
      'files.title': 'Files',
    })
    write('en', 'more.json', { 'more.new': 'New' })
    const plan = apply('de', { 'files.new': 'Neue Datei', 'more.new': 'Neu' })

    expect(plan.refused).toEqual([])
    expect(plan.synced).toEqual(['files.new', 'files.other', 'more.new'])
    expect(plan.notes.join('\n')).toContain('sync-locale-keys.ts de')
    // English order, the translation on the batch key, an English skeleton on the other missing key of that file.
    expect(Object.keys(read('de')).filter((k) => !k.startsWith('@'))).toEqual([
      'files.copy',
      'files.new',
      'files.other',
      'files.trash',
      'files.title',
    ])
    expect(read('de')['files.new']).toBe('Neue Datei')
    expect(read('de')['@files.new']).toEqual({ sourceHash: sourceHash('New file') })
    expect(read('de')['files.other']).toBe('Other')
    expect(read('de', 'more.json')).toEqual({ 'more.new': 'Neu', '@more.new': { sourceHash: sourceHash('New') } })
  })

  it('adds no skeleton when the batch is refused', () => {
    write('en', 'more.json', { 'more.new': 'New' })
    const plan = apply('de', { 'more.new': 'Neu {extra}' })
    expect(plan.refused.map((r) => r.key)).toEqual(['more.new'])
    expect(() => raw('de', 'more.json')).toThrow()
  })

  it('assembles a per-OS entry, keeping each branch it leaves out exactly as the catalog has it', () => {
    const plan = apply('de', { 'files.trash': { windows: 'Löschen', other: 'In den Papierkorb legen' } })

    expect(plan.refused).toEqual([])
    expect(read('de')['files.trash']).toBe(
      '{platform, select, macos {In den Papierkorb legen} windows {Löschen} other {In den Papierkorb legen}}',
    )
    expect(plan.notes).toContain('files.trash: kept from the catalog: macos')
    // The English moved under it, so the hash moves and the key leaves the stale list.
    expect(read('de')['@files.trash']).toEqual({ sourceHash: sourceHash(PER_OS) })
  })

  it('writes a macos branch fix like any other branch, and refuses an unknown @key note', () => {
    const plan = apply('de', { 'files.trash': { macos: 'In den Papierkorb werfen', windows: 'Löschen' } })
    expect(plan.refused).toEqual([])
    expect(read('de')['files.trash']).toBe(
      '{platform, select, macos {In den Papierkorb werfen} windows {Löschen} other {Move to Trash}}',
    )

    expect(() =>
      parseValuesFile({ 'files.trash': { windows: 'Löschen' }, '@files.trash': { macosChangeReason: 'x' } }),
    ).toThrow('sameAsSourceJustification')
  })

  it('keeps a translation as is: stamps it against the new English without retyping it', () => {
    write('en', 'files.json', {
      'files.copy': 'Copy {count} files',
      'files.trash': PER_OS,
      'files.title': 'Your files',
    })
    const plan = apply('de', { 'files.title': { keep: true } })
    expect(plan.refused).toEqual([])
    expect(read('de')['files.title']).toBe('Dateien')
    expect(read('de')['@files.title']).toEqual({ sourceHash: sourceHash('Your files') })
  })

  it('refuses to keep a key with a branch still in English, or one an overlay doesn’t fork', () => {
    const english = planApply({
      tag: 'de',
      messagesRoot: root,
      values: parseValuesFile({ 'files.trash': { keep: true } }),
    })
    expect(english.refused[0].reason).toContain('still English')
    write('en-GB', 'files.json', {})
    const overlay = planApply({
      tag: 'en-GB',
      messagesRoot: root,
      values: parseValuesFile({ 'files.title': { keep: true } }),
    })
    expect(overlay.refused[0].reason).toContain('nothing to keep')
  })

  it('refuses a per-OS entry naming a branch the source lacks', () => {
    const plan = planApply({
      tag: 'de',
      messagesRoot: root,
      values: parseValuesFile({ 'files.copy': { windows: 'x' } }),
    })
    expect(plan.refused[0].reason).toContain('plain value')
  })

  it('writes a half-translated per-OS key but leaves its stamp, so it stays on the stale list until every branch is done', () => {
    const plan = apply('de', { 'files.trash': { windows: 'Löschen' } })
    expect(plan.notes).toContain("files.trash: still English in other: the key stays stale until they're done")
    expect(read('de')['files.trash']).toBe(
      '{platform, select, macos {In den Papierkorb legen} windows {Löschen} other {Move to Trash}}',
    )
    expect(read('de')['@files.trash']).toEqual({ sourceHash: sourceHash('In den Papierkorb') })
    expect(plan.writes[0].restamped).toBe(false)
  })

  it('stamps a per-OS key whose only English-equal branch is one English leaves empty on purpose', () => {
    const empty = '{platform, select, macos {Paused the daemon.} windows {} other {Disable MTP.}}'
    write('en', 'more.json', { 'more.toast': empty })
    write('de', 'more.json', { 'more.toast': empty, '@more.toast': { sourceHash: sourceHash('old') } })
    const plan = apply('de', { 'more.toast': { macos: 'Dienst pausiert.', other: 'MTP ausschalten.' } })
    expect(plan.notes.join('\n')).not.toContain('still English')
    expect(read('de', 'more.json')['@more.toast']).toEqual({ sourceHash: sourceHash(empty) })
  })

  it('stamps a per-OS key with an English branch when the file justifies it', () => {
    apply('de', {
      'files.trash': { windows: 'Löschen' },
      '@files.trash': { sameAsSourceJustification: 'Linux desktops keep the English label here.' },
    })
    expect(read('de')['@files.trash']).toEqual({
      sourceHash: sourceHash(PER_OS),
      sameAsSourceJustification: 'Linux desktops keep the English label here.',
    })
  })

  it('drops the source-bound vouches when the value changes, and records a justification from the file', () => {
    apply('de', { 'files.title': 'Files', '@files.title': { sameAsSourceJustification: 'Same word in German.' } })
    expect(read('de')['@files.title']).toEqual({
      sourceHash: sourceHash('Files'),
      sameAsSourceJustification: 'Same word in German.',
    })
  })

  it('reports an already-current key as unchanged and writes no file', () => {
    const plan = apply('de', { 'files.title': 'Dateien' })
    expect(plan.unchanged).toEqual(['files.title'])
    expect(plan.files.size).toBe(0)
  })

  it('refuses a file that is not in the canonical shape', () => {
    writeFileSync(join(root, 'de', 'files.json'), JSON.stringify(read('de')), 'utf8')
    const plan = planApply({ tag: 'de', messagesRoot: root, values: parseValuesFile({ 'files.title': 'Ordner' }) })
    expect(plan.refused[0].reason).toContain('canonical')
  })

  it('refuses null on a full translation', () => {
    const plan = planApply({ tag: 'de', messagesRoot: root, values: parseValuesFile({ 'files.title': null }) })
    expect(plan.refused[0].reason).toContain('full translation')
  })
})

describe('planApply on an overlay', () => {
  beforeEach(() => {
    write('en-GB', 'files.json', {
      'files.copy': 'Copy {count} files, mate',
      '@files.copy': { sourceHash: sourceHash('Copy {count} files') },
    })
  })

  it('adds a new fork in English order, stamped with the value it overrides', () => {
    apply('en-GB', { 'files.trash': '{platform, select, macos {Move to Bin} windows {Delete} other {Move to Bin}}' })

    expect(Object.keys(read('en-GB'))).toEqual(['files.copy', '@files.copy', 'files.trash', '@files.trash'])
    expect(read('en-GB')['@files.trash']).toEqual({ sourceHash: sourceHash(PER_OS) })
  })

  it('refuses a fork identical to what it overrides, and drops a fork given null', () => {
    const same = planApply({ tag: 'en-GB', messagesRoot: root, values: parseValuesFile({ 'files.title': 'Files' }) })
    expect(same.refused[0].reason).toContain('identical to what it overrides')

    apply('en-GB', { 'files.copy': null })
    expect(read('en-GB')).toEqual({})
  })
})

describe('the values file and coverage', () => {
  it('rejects a malformed entry and a stray @key', () => {
    expect(() => parseValuesFile({ a: 1 })).toThrow('must be a string')
    expect(() => parseValuesFile({ a: { linux: 'x' } })).toThrow('per-OS entry')
    expect(() => parseValuesFile({ '@a': { sameAsSourceJustification: 'x' } })).toThrow('gives no value')
  })

  it('finds the newest run directory of a language, and none for a language without one', () => {
    const work = join(root, 'work')
    const first = newWorkDir('de', { root: work, now: new Date(2026, 10, 13, 2, 0, 0) })
    const second = newWorkDir('de', { root: work, now: new Date(2026, 10, 13, 2, 0, 0) })
    const later = newWorkDir('de', { root: work, now: new Date(2026, 10, 13, 2, 0, 5) })
    expect(first).not.toBe(second)
    expect(latestWorkDir('de', { root: work })).toBe(later)
    expect(latestWorkDir('fr', { root: work })).toBeUndefined()
  })

  it('lists expected keys the batch leaves out', () => {
    expect(uncoveredKeys(['a', 'b', 'c'], parseValuesFile({ a: 'x', c: 'y' }))).toEqual(['b'])
  })

  it('parses the CLI flags: one locale, a comma list, or all', () => {
    expect(parseApplyArgs(['--lang', 'de', '--values', 'v.json', '--dry-run'])).toMatchObject({
      langs: ['de'],
      values: 'v.json',
      dryRun: true,
    })
    expect(parseApplyArgs(['--lang', 'de, fr']).langs).toEqual(['de', 'fr'])
    expect(parseApplyArgs(['--lang', 'all']).langs).toBe('all')
    expect(() => parseApplyArgs(['--lang', 'all,de'])).toThrow('all')
    expect(parseApplyArgs(['--lang', 'de']).values).toBeUndefined()
  })
})

describe('applying several locales in one call', () => {
  let work: string

  beforeEach(() => {
    write('fr', 'files.json', {
      'files.copy': 'Copier {count} fichiers',
      '@files.copy': { sourceHash: sourceHash('Copy {count} files') },
      'files.trash': PER_OS,
      'files.title': 'Fichiers',
    })
    write('en-GB', 'files.json', {})
    work = join(root, 'work')
  })

  const runDir = (tag: string, values?: Record<string, unknown>, keys?: string[]) => {
    const dir = newWorkDir(tag, { root: work })
    if (values) writeFileSync(join(dir, 'values.json'), JSON.stringify(values))
    if (keys) writeFileSync(join(dir, 'keys.txt'), keys.join('\n') + '\n')
    return dir
  }

  it("reads each locale's newest values.json for a comma list, and its keys.txt", () => {
    runDir('de', { 'files.title': 'Ordner' }, ['files.title', 'files.copy'])
    runDir('fr', { 'files.title': 'Dossiers' })
    const targets = resolveTargets(parseApplyArgs(['--lang', 'de,fr']), { messagesRoot: root, workRoot: work })
    expect(targets.map((t) => t.tag)).toEqual(['de', 'fr'])
    expect(targets[0].values.values.get('files.title')).toBe('Ordner')
    expect(targets[0].expected).toEqual(['files.title', 'files.copy'])
    expect(targets[1].expected).toBeUndefined()
  })

  it('takes all as every full translation, plus each overlay that has a values file', () => {
    runDir('de', { 'files.title': 'Ordner' })
    runDir('fr', { 'files.title': 'Dossiers' })
    expect(
      resolveTargets(parseApplyArgs(['--lang', 'all']), { messagesRoot: root, workRoot: work }).map((t) => t.tag),
    ).toEqual(['de', 'fr'])
    runDir('en-GB', { 'files.title': 'Files, innit' })
    expect(
      resolveTargets(parseApplyArgs(['--lang', 'all']), { messagesRoot: root, workRoot: work }).map((t) => t.tag),
    ).toEqual(['de', 'en-GB', 'fr'])
  })

  it('names the full translation all finds no values file for', () => {
    runDir('de', { 'files.title': 'Ordner' })
    expect(() => resolveTargets(parseApplyArgs(['--lang', 'all']), { messagesRoot: root, workRoot: work })).toThrow(
      'fr',
    )
  })

  it('reads one values file keyed by locale when --lang names several', () => {
    const file = join(root, 'multi.json')
    writeFileSync(file, JSON.stringify({ de: { 'files.title': 'Ordner' }, fr: { 'files.title': 'Dossiers' } }))
    const targets = resolveTargets(parseApplyArgs(['--lang', 'de,fr', '--values', file]), { messagesRoot: root })
    expect(targets.map((t) => [t.tag, t.values.values.get('files.title')])).toEqual([
      ['de', 'Ordner'],
      ['fr', 'Dossiers'],
    ])
    const all = resolveTargets(parseApplyArgs(['--lang', 'all', '--values', file]), { messagesRoot: root })
    expect(all.map((t) => t.tag)).toEqual(['de', 'fr'])
    expect(() => resolveTargets(parseApplyArgs(['--lang', 'de,es', '--values', file]), { messagesRoot: root })).toThrow(
      'es',
    )
    expect(() => resolveTargets(parseApplyArgs(['--lang', 'de', '--values', file]), { messagesRoot: root })).toThrow()
  })

  it('writes nothing in any locale when one locale has a refusal', () => {
    const before = { de: raw('de'), fr: raw('fr') }
    const result = applyAll(
      [
        { tag: 'de', values: parseValuesFile({ 'files.title': 'Ordner' }) },
        { tag: 'fr', values: parseValuesFile({ 'files.title': 'Dossiers {extra}' }) },
      ],
      { messagesRoot: root, dryRun: false },
    )
    expect(result.refused).toBe(true)
    expect(raw('de')).toBe(before.de)
    expect(raw('fr')).toBe(before.fr)
  })

  it('writes every locale when all plan clean', () => {
    const result = applyAll(
      [
        { tag: 'de', values: parseValuesFile({ 'files.title': 'Ordner' }) },
        { tag: 'fr', values: parseValuesFile({ 'files.title': 'Dossiers' }) },
      ],
      { messagesRoot: root, dryRun: false },
    )
    expect(result.refused).toBe(false)
    expect(read('de')['files.title']).toBe('Ordner')
    expect(read('fr')['files.title']).toBe('Dossiers')
  })
})

describe('applying a base translation and its overlay in one call', () => {
  const orders = [
    { order: 'the base first', tags: ['es', 'es-419'] },
    { order: 'the overlay first', tags: ['es-419', 'es'] },
  ]

  beforeEach(() => {
    write('es', 'files.json', {
      'files.copy': 'Copiar {count} archivos',
      '@files.copy': { sourceHash: sourceHash('Copy {count} files') },
      'files.trash': PER_OS,
      'files.title': 'Archivos',
      '@files.title': { sourceHash: sourceHash('Files') },
    })
    write('es-419', 'files.json', {})
  })

  /** Applies both locales' `files.title` in the order given. */
  const applyBoth = (tags: string[], titles: Record<string, string>) =>
    applyAll(
      tags.map((tag) => ({ tag, values: parseValuesFile({ 'files.title': titles[tag] }) })),
      { messagesRoot: root, dryRun: false },
    )

  it.each(orders)('stamps the overlay with the base text this run writes ($order)', ({ tags }) => {
    const result = applyBoth(tags, { es: 'Ficheros', 'es-419': 'Tus archivos' })

    expect(result.refused).toBe(false)
    expect(result.plans.map((plan) => plan.tag)).toEqual(tags)
    expect(read('es')['files.title']).toBe('Ficheros')
    expect(read('es-419')).toEqual({
      'files.title': 'Tus archivos',
      '@files.title': { sourceHash: sourceHash('Ficheros') },
    })
  })

  it.each(orders)('refuses a fork identical to the base text this run writes ($order)', ({ tags }) => {
    const before = raw('es')
    const result = applyBoth(tags, { es: 'Ficheros', 'es-419': 'Ficheros' })

    expect(result.plans.flatMap((plan) => plan.refused.map(({ key }) => [plan.tag, key]))).toEqual([
      ['es-419', 'files.title'],
    ])
    expect(result.plans[tags.indexOf('es-419')].refused[0].reason).toContain('identical to what it overrides (es)')
    expect(raw('es')).toBe(before)
    expect(read('es-419')).toEqual({})
  })

  it.each(orders)('takes a fork that keeps the word the base moves away from ($order)', ({ tags }) => {
    const result = applyBoth(tags, { es: 'Ficheros', 'es-419': 'Archivos' })

    expect(result.plans.flatMap((plan) => plan.refused)).toEqual([])
    expect(read('es-419')).toEqual({
      'files.title': 'Archivos',
      '@files.title': { sourceHash: sourceHash('Ficheros') },
    })
  })

  it.each(orders)('writes nothing when the base is refused, and says so on the overlay ($order)', ({ tags }) => {
    const before = { es: raw('es'), overlay: raw('es-419') }
    const result = applyBoth(tags, { es: 'Ficheros {extra}', 'es-419': 'Tus archivos' })

    expect(result.refused).toBe(true)
    expect({ es: raw('es'), overlay: raw('es-419') }).toEqual(before)
    const overlay = result.plans[tags.indexOf('es-419')]
    expect(overlay.refused).toEqual([])
    expect(overlay.notes.join('\n')).toContain('es has refusals')
  })
})
