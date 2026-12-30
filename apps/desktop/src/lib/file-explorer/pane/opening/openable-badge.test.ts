import { describe, it, expect, beforeEach } from 'vitest'
import type { FileEntry } from '../../types'
import { openableBadgeKind, openableBadgeTooltip, type OpenableBadgeReads } from './openable-badge'
import { rememberSfxArchive, resetSfxArchivesForTests } from '../volume/confirmed-sfx-archives.svelte'
import type { ArchiveEnterSettingId, EnterAction } from './archive-enter-policy'

function file(name: string, extra: Partial<FileEntry> = {}): FileEntry {
  return {
    name,
    path: `/test/${name}`,
    isDirectory: false,
    isSymlink: false,
    permissions: 0,
    owner: '',
    group: '',
    iconId: 'ext:x',
    ...extra,
  }
}

const zip = file('backup.zip', { isArchive: true })
const docx = file('report.docx', { isArchive: true })
const sfx = file('setup.exe')

function reads(
  actions: Partial<Record<ArchiveEnterSettingId, EnterAction>>,
  keys: { open?: string; browse?: string } = { open: '⏎', browse: '⌘↓' },
): OpenableBadgeReads {
  return {
    readEnterSetting: (id) => actions[id] ?? 'ask',
    shortcut: (commandId) => (commandId === 'nav.open' ? keys.open : keys.browse),
  }
}

beforeEach(() => {
  resetSfxArchivesForTests()
})

describe('openableBadgeKind', () => {
  it('marks an archive and a document package, and nothing else', () => {
    expect(openableBadgeKind(zip)).toBe('archive')
    expect(openableBadgeKind(docx)).toBe('package')
    expect(openableBadgeKind(file('notes.txt'))).toBeNull()
    expect(openableBadgeKind(file('Photos', { isDirectory: true }))).toBeNull()
  })

  it('marks an .exe only once the backend confirmed it as a self-extracting archive', () => {
    expect(openableBadgeKind(sfx)).toBeNull()
    rememberSfxArchive(sfx.path)
    expect(openableBadgeKind(sfx)).toBe('archive')
  })
})

describe('openableBadgeTooltip', () => {
  it('names Enter when Enter browses the archive', () => {
    const text = openableBadgeTooltip(zip, '/test', reads({ 'behavior.archiveEnter.zip': 'browse' }))
    expect(text).toBe('This is an archive. Press ⏎ to open it as a folder.')
  })

  it('names Browse inside’s key when Enter asks or opens the file in its app', () => {
    expect(openableBadgeTooltip(zip, '/test', reads({ 'behavior.archiveEnter.zip': 'ask' }))).toContain('Press ⌘↓')
    const pkg = openableBadgeTooltip(docx, '/test', reads({ 'behavior.archiveEnter.ooxml': 'open' }))
    expect(pkg).toBe('This is a document or app package with files inside. Press ⌘↓ to open it as a folder.')
  })

  it('calls a disk image by its name', () => {
    const dmg = file('Cmdr.dmg', { isArchive: true })
    expect(openableBadgeTooltip(dmg, '/test', reads({ 'behavior.archiveEnter.ooxml': 'open' }))).toBe(
      'This is a disk image with files inside. Press ⌘↓ to open it as a folder.',
    )
  })

  it('calls an installer package by its name', () => {
    const pkg = file('tool.pkg', { isArchive: true })
    expect(openableBadgeTooltip(pkg, '/test', reads({ 'behavior.archiveEnter.ooxml': 'open' }))).toBe(
      'This is an installer package with files inside. Press ⌘↓ to open it as a folder.',
    )
  })

  it('names Enter inside an archive, where Enter always browses', () => {
    const text = openableBadgeTooltip(docx, '/test/outer.zip', reads({ 'behavior.archiveEnter.ooxml': 'open' }))
    expect(text).toContain('Press ⏎')
  })

  it('names Enter on a confirmed self-extracting .exe, which Enter browses whatever the archive setting', () => {
    rememberSfxArchive(sfx.path)
    expect(openableBadgeTooltip(sfx, '/test', reads({ 'behavior.archiveEnter.zip': 'open' }))).toContain('Press ⏎')
  })

  it('falls back to the other key when the first has none, and to the command’s name when neither has', () => {
    const browseOnly = reads({ 'behavior.archiveEnter.zip': 'browse' }, { browse: '⌘↓' })
    expect(openableBadgeTooltip(zip, '/test', browseOnly)).toContain('Press ⌘↓')
    const enterOnly = reads({ 'behavior.archiveEnter.zip': 'open' }, { open: '⏎' })
    expect(openableBadgeTooltip(zip, '/test', enterOnly)).toBe(
      'This is an archive. Pick “Browse inside” in the command palette to open it as a folder.',
    )
  })
})
