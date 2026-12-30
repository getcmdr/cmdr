import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { afterEach, beforeEach, describe, expect, it } from 'vitest'
import { withCapabilities } from '#lib/platform/test-platform.js'
import {
  ARCHIVE_ENTER_FORMATS,
  enterActionForFileExtension,
  enterBehaviorFromSettings,
  enterFormatOf,
  enterFormatExtensions,
  resolveEnterPolicy,
  type ArchiveEnterSettingId,
  type EnterAction,
  type EnterBehaviorByFormat,
  type EnterCandidate,
} from './archive-enter-policy'
import { hasSupportedArchiveExtension, SUPPORTED_ARCHIVE_SUFFIXES } from '../volume/archive-paths'
import { getSettingDefinition, settingsRegistry } from '#lib/settings/settings-registry.js'
import { applyArchiveExtensionDeltas } from './archive-extension-state.svelte'
import { NO_DELTAS } from './archive-extension-lists'

/** A plain file entry with the fields the resolver reads. */
function file(name: string, isArchive = false): EnterCandidate {
  return { name, isDirectory: false, isArchive }
}

/** A directory entry (bundles are directories). */
function dir(name: string): EnterCandidate {
  return { name, isDirectory: true, isArchive: false }
}

// Bundles are an OS concept only where the OS opens `X.app` as an app; most tests are about one.
beforeEach(() => withCapabilities('appBundles'))

describe('resolveEnterPolicy classification', () => {
  it('classifies a zip file as the zip format (default ask)', () => {
    expect(resolveEnterPolicy(file('foo.zip', true), {})).toBe('ask')
  })

  it('classifies OOXML and app packages as documents (default open)', () => {
    for (const name of ['report.docx', 'sheet.xlsx', 'deck.pptx', 'lib.jar', 'app.apk']) {
      expect(resolveEnterPolicy(file(name, true), {})).toBe('open')
    }
  })

  it('treats a Documents-row name the backend doesn’t browse as a plain file, never a document', () => {
    // A folder named like a document, or a file the backend doesn't flag `isArchive`.
    expect(enterFormatOf(file('report.docx'))).toBeNull()
    expect(enterFormatOf(dir('Templates.docx'))).toBeNull()
  })

  it('classifies comic books as documents (default open), though the backend flags them as archives', () => {
    // A `.cbz` is read in a comic reader, so Enter opens it like a `.docx`; Browse stays a choice.
    for (const name of ['issue.cbz', 'issue.cbr', 'issue.cb7', 'issue.cbt']) {
      expect(resolveEnterPolicy(file(name, true), {})).toBe('open')
      expect(enterFormatOf(file(name, true))).toBe('ooxml')
      expect(resolveEnterPolicy(file(name, true), { zip: 'ask', ooxml: 'browse' })).toBe('browse')
    }
  })

  it('classifies a disk image as a document: Enter mounts it, and Browse stays a choice', () => {
    for (const name of ['Cmdr.dmg', 'installer.iso', 'tool.pkg']) {
      expect(enterFormatOf(file(name, true))).toBe('ooxml')
      expect(resolveEnterPolicy(file(name, true), {})).toBe('open')
      expect(resolveEnterPolicy(file(name, true), { ooxml: 'browse' })).toBe('browse')
    }
  })

  it('classifies e-books, add-ons, and app or code packages as documents (default open)', () => {
    for (const name of ['book.epub', 'app.ipa', 'addon.xpi', 'ext.vsix', 'pkg-1.0-py3-none-any.whl']) {
      expect(resolveEnterPolicy(file(name, true), {})).toBe('open')
      expect(enterFormatOf(file(name, true))).toBe('ooxml')
    }
  })

  it('puts only extensions the backend browses in the documents group, so Browse never launches', () => {
    // Every documents-group name must be one the backend flags `isArchive`, or its Browse is a lie.
    for (const extension of enterFormatExtensions('ooxml')) {
      expect(hasSupportedArchiveExtension(`x.${extension}`), extension).toBe(true)
    }
  })

  it('names every browsable suffix in exactly one of the archive and documents lists', () => {
    const named = [...enterFormatExtensions('zip'), ...enterFormatExtensions('ooxml')].map((e) => `.${e}`)
    expect(new Set(named).size).toBe(named.length)
    expect([...named].sort()).toEqual([...SUPPORTED_ARCHIVE_SUFFIXES].sort())
    expect(enterFormatExtensions('zip').slice(0, 2)).toEqual(['zip', '7z'])
  })

  it('classifies macOS bundle directories (default ask)', () => {
    for (const name of ['Safari.app', 'Some.bundle', 'Foundation.framework']) {
      expect(resolveEnterPolicy(dir(name), {})).toBe('ask')
    }
  })

  it('treats a folder named like a bundle as a plain folder where the OS has no app bundles', () => {
    withCapabilities()
    for (const name of ['Safari.app', 'Some.bundle', 'Foundation.framework']) {
      expect(resolveEnterPolicy(dir(name), {})).toBeNull()
      expect(enterFormatOf(dir(name))).toBeNull()
    }
    expect(resolveEnterPolicy(file('foo.zip', true), {})).toBe('ask')
  })

  it('returns null for entries that are neither archives, documents, nor bundles', () => {
    expect(resolveEnterPolicy(file('notes.txt'), {})).toBeNull()
    expect(resolveEnterPolicy(dir('Documents'), {})).toBeNull()
  })

  it('does not treat a directory named like an archive as an archive', () => {
    // `is_archive` is never set on a directory backend-side; a folder literally
    // named `foo.zip` is browsed as itself, so the resolver must not prompt.
    expect(resolveEnterPolicy(dir('foo.zip'), {})).toBeNull()
  })

  it('does not treat a bundle extension on a regular file as a bundle', () => {
    // `.app`/`.framework` are bundle markers only on directories.
    expect(resolveEnterPolicy(file('weird.app'), {})).toBeNull()
  })

  it('is case-insensitive on the extension', () => {
    expect(resolveEnterPolicy(file('FOO.ZIP', true), {})).toBe('ask')
    expect(resolveEnterPolicy(dir('Safari.APP'), {})).toBe('ask')
  })

  it('keeps an OOXML file on the ooxml format even once the backend flags it as an archive', () => {
    // ❗ Order guard, not a style preference. An OOXML file IS a zip, so the day the
    // backend's archive suffix table learns to browse into `.docx`, `isArchive` goes
    // true on one — and the zip matcher is exactly `isArchive === true`. Classification
    // is first-match-wins, so a registry ordered zip-before-ooxml would swallow every
    // Office document into the zip row and the Office documents setting would silently
    // stop doing anything. Specific formats MUST precede general ones.
    const flaggedDocx = file('report.docx', true)
    expect(resolveEnterPolicy(flaggedDocx, {})).toBe('open')
    expect(resolveEnterPolicy(flaggedDocx, { zip: 'browse', ooxml: 'ask' })).toBe('ask')
  })
})

/**
 * The person's lists (Settings › Opening files) decide the rows: an extension follows the row it's
 * listed in, and one in no row is a plain file. The backend flags `isArchive` from the same edits.
 */
describe('the rows with the person’s edited extension lists', () => {
  afterEach(() => {
    applyArchiveExtensionDeltas(NO_DELTAS)
  })

  it('puts an extension added to Documents and packages on that row', () => {
    applyArchiveExtensionDeltas({ zip: [], ooxml: ['+ktmod'], bundle: [] })
    expect(enterFormatOf(file('pack.ktmod', true))).toBe('ooxml')
    expect(resolveEnterPolicy(file('pack.ktmod', true), {})).toBe('open')
    expect(enterFormatExtensions('ooxml')).toContain('ktmod')
  })

  it('puts an extension added to Archives on that row, through the backend’s `isArchive`', () => {
    applyArchiveExtensionDeltas({ zip: ['+war'], ooxml: [], bundle: [] })
    expect(enterFormatOf(file('app.war', true))).toBe('zip')
    expect(enterActionForFileExtension('war', {})).toBe('ask')
  })

  it('makes a removed comic book a plain file', () => {
    applyArchiveExtensionDeltas({ zip: [], ooxml: ['-cbr'], bundle: [] })
    expect(enterFormatOf(file('issue.cbr'))).toBeNull()
    expect(enterActionForFileExtension('cbr', {})).toBeNull()
    expect(enterFormatExtensions('ooxml')).not.toContain('cbr')
  })

  it('moves a built-in between rows', () => {
    applyArchiveExtensionDeltas({ zip: ['+cbz'], ooxml: ['-cbz'], bundle: [] })
    expect(enterFormatOf(file('issue.cbz', true))).toBe('zip')
  })

  it('lets the longest extension decide, so `tar.gz` beats a `gz` moved to Documents', () => {
    applyArchiveExtensionDeltas({ zip: ['-gz'], ooxml: ['+gz'], bundle: [] })
    expect(enterFormatOf(file('backup.tar.gz', true))).toBe('zip')
    expect(enterFormatOf(file('notes.gz', true))).toBe('ooxml')
  })

  it('takes a bundle extension the person added, and drops one they removed', () => {
    applyArchiveExtensionDeltas({ zip: [], ooxml: [], bundle: ['+plugin', '-framework'] })
    expect(enterFormatOf(dir('Audio.plugin'))).toBe('bundle')
    expect(enterFormatOf(dir('Foundation.framework'))).toBeNull()
  })
})

describe('enterFormatOf', () => {
  it('names the format an entry belongs to, by the same first-match order the policy uses', () => {
    expect(enterFormatOf(file('photos.zip', true))).toBe('zip')
    expect(enterFormatOf(file('backup.tar.gz', true))).toBe('zip')
    // A document package the backend flags as an archive is still a document.
    expect(enterFormatOf(file('report.docx', true))).toBe('ooxml')
    expect(enterFormatOf(dir('Safari.app'))).toBe('bundle')
  })

  it('answers null for an ordinary file or folder', () => {
    expect(enterFormatOf(file('notes.md'))).toBeNull()
    expect(enterFormatOf(dir('Documents'))).toBeNull()
  })
})

describe('enterActionForFileExtension', () => {
  it('answers what Enter does on a file with that extension, as the pane would resolve it', () => {
    const behavior: EnterBehaviorByFormat = { zip: 'browse', ooxml: 'ask' }
    expect(enterActionForFileExtension('zip', behavior)).toBe('browse')
    expect(enterActionForFileExtension('7z', behavior)).toBe('browse')
    expect(enterActionForFileExtension('cbz', behavior)).toBe('ask')
    expect(enterActionForFileExtension('CBZ', behavior)).toBe('ask')
  })

  it('answers null for a type Enter simply opens', () => {
    expect(enterActionForFileExtension('flac', { zip: 'browse' })).toBeNull()
    expect(enterActionForFileExtension('', { zip: 'browse' })).toBeNull()
  })

  it('never reads a rule’s extension as a bundle: a rule names files, and bundles are folders', () => {
    expect(enterActionForFileExtension('app', { bundle: 'browse' })).toBeNull()
  })
})

describe('resolveEnterPolicy per-format actions', () => {
  it('applies the action chosen for that format', () => {
    const behavior: EnterBehaviorByFormat = { zip: 'browse', bundle: 'open' }
    expect(resolveEnterPolicy(file('foo.zip', true), behavior)).toBe('browse')
    expect(resolveEnterPolicy(dir('Safari.app'), behavior)).toBe('open')
  })

  it('falls back to the format default when the caller supplied no action for it', () => {
    const behavior: EnterBehaviorByFormat = { zip: 'browse' }
    expect(resolveEnterPolicy(dir('Safari.app'), behavior)).toBe('ask')
  })
})

describe('enterBehaviorFromSettings', () => {
  it('reads one setting per format, so a new format needs no change here', () => {
    const stored: Record<string, EnterAction> = {
      'behavior.archiveEnter.zip': 'browse',
      'behavior.archiveEnter.ooxml': 'ask',
      'behavior.archiveEnter.bundle': 'open',
    }
    const read = (id: ArchiveEnterSettingId): EnterAction => stored[id]

    const behavior = enterBehaviorFromSettings(read)

    expect(behavior).toEqual({ zip: 'browse', ooxml: 'ask', bundle: 'open' })
    // Every format is covered, so the resolver never falls back to a default here.
    expect(Object.keys(behavior).sort()).toEqual(ARCHIVE_ENTER_FORMATS.map((f) => f.key).sort())
  })
})

describe('ARCHIVE_ENTER_FORMATS registry', () => {
  it('exposes each format with its default', () => {
    const byKey = Object.fromEntries(ARCHIVE_ENTER_FORMATS.map((f) => [f.key, f]))
    expect(byKey.zip.defaultAction).toBe('ask')
    expect(byKey.bundle.defaultAction).toBe('ask')
    // Office documents and app packages open in their app rather than browsing.
    expect(byKey.ooxml.defaultAction).toBe('open')
  })
})

/**
 * The seam this whole module rests on: a format is user-configurable because it names
 * a settings id, and nothing else. Both directions matter, so both are asserted —
 * a format with no setting is a row a user can never change, and a
 * `behavior.archiveEnter.*` setting with no format is a control that writes a value
 * nothing reads. Either one is silent in production and instant here.
 */
describe('ARCHIVE_ENTER_FORMATS ↔ settings registry parity', () => {
  const ARCHIVE_ENTER_PREFIX = 'behavior.archiveEnter.'

  it('every format names a registry setting whose default matches the format default', () => {
    for (const format of ARCHIVE_ENTER_FORMATS) {
      const definition = getSettingDefinition(format.settingId)
      expect(definition, `no registry entry for ${format.settingId}`).toBeDefined()
      // The registry default IS the format default: `resolveEnterPolicy` falls back to
      // the format's, `getSetting` falls back to the registry's, and a user who never
      // touched the row must get the same answer down either path.
      expect(definition?.default, `${format.settingId} default`).toBe(format.defaultAction)
      // Every action the resolver understands has to be offerable, or a row would be
      // missing a choice the policy can still resolve to.
      const values = definition?.constraints?.options?.map((o) => o.value)
      expect(values, `options of ${format.settingId}`).toEqual(['browse', 'open', 'ask'])
    }
  })

  it('gates each format and its setting on the same capability, so a hidden row decides nothing', () => {
    for (const format of ARCHIVE_ENTER_FORMATS) {
      expect(getSettingDefinition(format.settingId)?.needsCapability, format.settingId).toBe(format.needsCapability)
    }
  })

  it('every archive-enter setting in the registry belongs to a format', () => {
    const declared = new Set<string>(ARCHIVE_ENTER_FORMATS.map((f) => f.settingId))
    const registered = settingsRegistry.map((d) => d.id).filter((id) => id.startsWith(ARCHIVE_ENTER_PREFIX))

    expect(registered.length).toBeGreaterThan(0) // guard against the prefix silently changing
    expect([...registered].sort()).toEqual([...declared].sort())
  })

  it('every format has a row in OpeningFilesSection, so none is configurable only on paper', () => {
    // The last silent way to add a format: registry entry, matcher, migration — and no
    // row. A registry entry alone renders NOTHING (`docs/guides/adding-a-new-setting.md`
    // opens on that trap), so the setting would exist, persist, and be searchable while
    // the Opening files page never showed it. Reading the source is how `searchable-rows.test.ts`
    // pins the same class of claim about markup in another file.
    const source = readFileSync(resolve(process.cwd(), 'src/lib/settings/sections/OpeningFilesSection.svelte'), 'utf8')
    for (const format of ARCHIVE_ENTER_FORMATS) {
      expect(source, `${format.settingId} has no row in OpeningFilesSection.svelte`).toContain(format.settingId)
    }
  })
})
