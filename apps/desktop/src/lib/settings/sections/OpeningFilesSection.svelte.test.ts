/**
 * Tier-3 tests for `OpeningFilesSection.svelte`, Settings > Behavior > Opening files.
 *
 * The "What Enter does" card is registry-driven: every row is a `SettingRow` over a
 * registry id, so what's worth pinning is that each of the three Enter-behavior formats
 * has a row in that card, that a change lands on that row's OWN setting id, and that the
 * escape-key hints name the keys that override each row. The rules card has its own
 * tests (`OpenRulesCard.svelte.test.ts`); here it only must not stand empty.
 *
 * The settings store is mocked so the tests run without a Tauri runtime.
 */

import { describe, it, expect, vi, beforeEach } from 'vitest'
import { flushSync, mount, tick } from 'svelte'
import { withCapabilities } from '#lib/platform/test-platform.js'

const { getSettingMock, setSettingMock } = vi.hoisted(() => ({
  getSettingMock: vi.fn(),
  setSettingMock: vi.fn(),
}))

vi.mock('#lib/settings/settings-store.js', () => ({
  getSetting: getSettingMock,
  setSetting: setSettingMock,
  resetSetting: vi.fn(),
  isModified: vi.fn(() => false),
  onSpecificSettingChange: vi.fn(() => () => {}),
  onSettingChange: vi.fn(() => () => {}),
}))

import OpeningFilesSection from './OpeningFilesSection.svelte'
import { NO_DELTAS } from '#lib/file-explorer/pane/opening/archive-extension-lists.js'
import { applyArchiveExtensionDeltas } from '#lib/file-explorer/pane/opening/archive-extension-state.svelte.js'
import { clearSearchIndex } from '#lib/settings/settings-search.js'

function setDefaultSettings(_level = 6, enter: Partial<Record<'zip' | 'ooxml' | 'bundle', string>> = {}): void {
  getSettingMock.mockImplementation((key: string): unknown => {
    if (key === 'behavior.archiveEnter.zip') return enter.zip ?? 'ask'
    if (key === 'behavior.archiveEnter.ooxml') return enter.ooxml ?? 'open'
    if (key === 'behavior.archiveEnter.bundle') return enter.bundle ?? 'ask'
    if (key.startsWith('behavior.archiveExtensions.')) return []
    return undefined
  })
}

/** The row labels rendered inside the card titled `cardLabel`. */
function rowLabelsInCard(target: HTMLElement, cardLabel: string): string[] {
  const card = Array.from(target.querySelectorAll('.section-card-wrap')).find(
    (el) => el.querySelector('.section-card-label')?.textContent.trim() === cardLabel,
  )
  if (!card) throw new Error(`No card labelled "${cardLabel}"`)
  return Array.from(card.querySelectorAll('.setting-label')).map((el) => el.textContent.trim())
}

/** The pressed option of the toggle group inside the row labelled `rowLabel`. */
function selectedOption(target: HTMLElement, rowLabel: string): string | undefined {
  const row = Array.from(target.querySelectorAll('.setting-row')).find(
    (el) => el.querySelector('.setting-label')?.textContent.trim() === rowLabel,
  )
  if (!row) throw new Error(`No row labelled "${rowLabel}"`)
  const on = row.querySelector('.tg-item[data-state="on"]')
  return on?.textContent.trim()
}

/** Clicks the option button reading `optionLabel` inside the row labelled `rowLabel`. */
function clickOption(target: HTMLElement, rowLabel: string, optionLabel: string): void {
  const row = Array.from(target.querySelectorAll('.setting-row')).find(
    (el) => el.querySelector('.setting-label')?.textContent.trim() === rowLabel,
  )
  if (!row) throw new Error(`No row labelled "${rowLabel}"`)
  const button = Array.from(row.querySelectorAll('.tg-item')).find((el) => el.textContent.trim() === optionLabel)
  if (!button) throw new Error(`No "${optionLabel}" option in "${rowLabel}"`)
  ;(button as HTMLElement).click()
}

beforeEach(() => {
  getSettingMock.mockReset()
  setSettingMock.mockReset()
  setDefaultSettings()
  // The bundle row exists only where the OS has app bundles.
  return withCapabilities('appBundles')
})

async function mountSection(searchQuery = ''): Promise<HTMLDivElement> {
  const target = document.createElement('div')
  document.body.appendChild(target)
  mount(OpeningFilesSection, { target, props: { searchQuery } })
  await tick()
  return target
}

/** The escape-key hint under the row labelled `rowLabel`: which message it shows, and its text. */
function hintIn(target: HTMLElement, rowLabel: string): { kind: string | undefined; text: string } | null {
  const row = Array.from(target.querySelectorAll('.setting-row')).find(
    (el) => el.querySelector('.setting-label')?.textContent.trim() === rowLabel,
  )
  if (!row) throw new Error(`No row labelled "${rowLabel}"`)
  const hint = row.querySelector<HTMLElement>('[data-archive-enter-hint]')
  return hint ? { kind: hint.dataset.archiveEnterHint, text: hint.textContent.trim() } : null
}

describe('OpeningFilesSection escape-key hints', () => {
  it('names the key that does what each row’s setting doesn’t', async () => {
    setDefaultSettings(6, { zip: 'browse', ooxml: 'open' })
    const target = await mountSection()

    expect(hintIn(target, 'Archives')?.kind).toBe('openInstead')
    expect(hintIn(target, 'Archives')?.text).toMatch(/^Press .+ to open one in its app instead\.$/)
    expect(hintIn(target, 'Documents and packages')?.kind).toBe('browseInstead')
    // The bundle row has no hint.
    expect(hintIn(target, 'App bundles')).toBeNull()

    target.remove()
  })

  it('names both keys on a row set to Ask', async () => {
    setDefaultSettings(6, { zip: 'ask' })
    const target = await mountSection()

    expect(hintIn(target, 'Archives')?.kind).toBe('both')

    target.remove()
  })
})

describe('OpeningFilesSection Enter behavior rows', () => {
  it('gives each format its own row, in the "What Enter does" card', async () => {
    const target = await mountSection()

    // Each Enter row is followed by its extension list.
    expect(rowLabelsInCard(target, 'What Enter does')).toEqual([
      'Open all selected files',
      'Archives',
      'Archive extensions',
      'Documents and packages',
      'Document and package extensions',
      'App bundles',
      'App bundle extensions',
    ])

    target.remove()
  })

  it('leaves out the bundle rows where the OS has no app bundles', async () => {
    withCapabilities()
    const target = await mountSection()

    expect(rowLabelsInCard(target, 'What Enter does')).toEqual([
      'Open all selected files',
      'Archives',
      'Archive extensions',
      'Documents and packages',
      'Document and package extensions',
    ])
    expect(target.querySelector('#behavior\\.archiveExtensions\\.bundle')).toBeNull()

    target.remove()
  })

  it('seeds each row from its own setting', async () => {
    setDefaultSettings(6, { zip: 'browse', ooxml: 'ask', bundle: 'open' })
    const target = await mountSection()

    expect(selectedOption(target, 'Archives')).toBe('Browse')
    expect(selectedOption(target, 'Documents and packages')).toBe('Ask')
    expect(selectedOption(target, 'App bundles')).toBe('Open')

    target.remove()
  })

  it("writes a change to that row's own id, and to nothing else", async () => {
    const target = await mountSection()

    clickOption(target, 'Archives', 'Browse')

    expect(setSettingMock).toHaveBeenCalledExactlyOnceWith('behavior.archiveEnter.zip', 'browse')
    target.remove()
  })

  it.each(['open all', 'playlist'])('finds the “Open all selected files” switch by “%s”', async (query) => {
    const target = await mountSection(query)

    expect(rowLabelsInCard(target, 'What Enter does')).toEqual(['Open all selected files'])
    const toggle = target.querySelector<HTMLInputElement>('.setting-row input[type="checkbox"]')
    toggle?.click()
    await tick()
    expect(setSettingMock).toHaveBeenCalledExactlyOnceWith('behavior.enterOpensSelection', true)

    target.remove()
  })

  it('re-filters a search in progress when an extension list changes', async () => {
    const target = await mountSection('ktmod')
    expect(target.querySelector('.section-card-label')).toBeNull()
    applyArchiveExtensionDeltas({ zip: ['+ktmod'], ooxml: [], bundle: [] })
    clearSearchIndex()
    flushSync()
    expect(rowLabelsInCard(target, 'What Enter does')).toContain('Archive extensions')
    applyArchiveExtensionDeltas(NO_DELTAS)
    target.remove()
  })

  it('shows the Office documents row for a search that only matches it', async () => {
    // The row is findable on its own terms now, which is what a registry entry buys:
    // the blob it replaced had one label for all three formats.
    const target = await mountSection('docx')

    expect(rowLabelsInCard(target, 'What Enter does')).toEqual([
      'Documents and packages',
      'Document and package extensions',
    ])
    // The rules card (absent here: no `openWithRules`) never stands empty beside it.
    expect(Array.from(target.querySelectorAll('.section-card-label')).map((el) => el.textContent.trim())).toEqual([
      'What Enter does',
    ])

    target.remove()
  })
})
