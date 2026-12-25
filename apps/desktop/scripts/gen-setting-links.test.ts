/**
 * Tests for the setting-links generator, on a fake `SourceTree`, so a case says exactly which
 * registry shape it's about and the suite doesn't move when a real setting does.
 */

import { describe, expect, it } from 'vitest'
import { buildSettingLinks, EN_SETTINGS_CATALOG } from './gen-setting-links-lib.ts'
import type { SourceTree } from './gen-analytics-defaults-lib.ts'

const DEFINITIONS_DIR = 'apps/desktop/src/lib/settings/definitions'

const CATALOG = {
  'settings.section.indexing': 'Indexing',
  'settings.section.driveIndexing': '{platform, select, windows {Drive indexing} other {Drive indexing}}',
  'settings.section.viewer': 'Viewer',
  'settings.a.label': 'Ask for each drive',
  'settings.b.label': '{platform, select, windows {Use the Recycle Bin} other {Use the trash}}',
  'settings.c.label': '{platform, select, windows {Word wrap} other {Word wrap}}',
}

function treeWith(definitions: string, catalog: Record<string, unknown> = CATALOG): SourceTree {
  const files: Record<string, string> = {
    [`${DEFINITIONS_DIR}/all.ts`]: `export const all = [${definitions}]`,
    [EN_SETTINGS_CATALOG]: JSON.stringify(catalog),
  }
  return {
    list: (dir) => (dir === DEFINITIONS_DIR ? ['all.ts'] : []),
    read: (path) => files[path] ?? null,
  }
}

const DRIVE_A = `{ id: 'indexing.a', section: ['Indexing', 'Drive indexing'], labelKey: 'settings.a.label', default: true }`

describe('buildSettingLinks', () => {
  it('groups settings by section, with their English labels', () => {
    const links = buildSettingLinks(
      treeWith(`${DRIVE_A}, { id: 'viewer.c', section: ['Viewer'], labelKey: 'settings.c.label', default: true }`),
    )
    expect(links).toEqual({
      'Indexing > Drive indexing': { 'indexing.a': 'Ask for each drive' },
      Viewer: { 'viewer.c': 'Word wrap' },
    })
  })

  it('keeps an OS’s own wording only where it differs', () => {
    const links = buildSettingLinks(
      treeWith(`{ id: 'files.b', section: ['Viewer'], labelKey: 'settings.b.label', default: true }`),
    )
    expect(links.Viewer['files.b']).toEqual({ label: 'Use the trash', windows: 'Use the Recycle Bin' })
  })

  it('leaves out settings with no row in the Settings window', () => {
    const links = buildSettingLinks(
      treeWith(`${DRIVE_A},
        { id: 'indexing.hidden', section: ['Indexing'], labelKey: 'settings.a.label', default: 1, hidden: true },
        { id: 'developer.x', section: ['Viewer'], labelKey: 'settings.a.label', default: 1, needsCapability: 'mcpHttpDoor' }`),
    )
    expect(Object.values(links).flatMap(Object.keys)).toEqual(['indexing.a'])
  })

  it('refuses an entry it can’t read, a label the catalog lacks, and a section with no such title', () => {
    const entry = (section: string, labelKey: string) =>
      treeWith(`{ id: 'x.y', section: ${section}, labelKey: ${labelKey}, default: true }`)
    expect(() => buildSettingLinks(entry('SOME_SECTION', `'settings.a.label'`))).toThrow(/x\.y/)
    expect(() => buildSettingLinks(entry(`['Viewer']`, `'settings.gone.label'`))).toThrow(/x\.y/)
    expect(() => buildSettingLinks(entry(`['Old name']`, `'settings.a.label'`))).toThrow(/Old name/)
  })

  it('refuses an id a link couldn’t carry', () => {
    const bad = `{ id: 'x/y', section: ['Viewer'], labelKey: 'settings.a.label', default: true }`
    expect(() => buildSettingLinks(treeWith(bad))).toThrow(/x\/y/)
  })
})
