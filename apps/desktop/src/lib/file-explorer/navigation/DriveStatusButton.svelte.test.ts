/**
 * The drive status button as a person meets it: what it shows and says, where its menu's cursor
 * opens, what a pick runs, and where focus goes. Which state speaks is `drive-status.test.ts`'s, and
 * the timing's edges are `status-dwell.svelte.test.ts`'s.
 */
import { afterEach, beforeAll, afterAll, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushSync, mount, tick, unmount } from 'svelte'
import { _setLocaleForTests } from '#lib/intl/locale.js'
import { withPlatform } from '#lib/platform/test-platform.js'
import type { VolumeInfo } from '../types'

vi.mock('#lib/tauri-commands/index.js', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
}))

import DriveStatusButton from './DriveStatusButton.svelte'
import type { DriveStatusFacts } from './drive-status'
import { outdatedIndex, stubStatuses, testDriveStatus, testIndexFacts } from './test-drive-statuses.svelte'
import {
  focusedDriveHasStatus,
  focusedDriveIndexingOffer,
  focusedDriveOffer,
  openFocusedDriveStatus,
} from './focused-drive-status.svelte'
import { WORDS_AFTER_MS } from './status-dwell.svelte'

const drive: VolumeInfo = {
  id: 'volumes-backup',
  name: 'Backup SSD',
  path: '/Volumes/Backup SSD',
  category: 'attached_volume',
  isEjectable: true,
}

const outdated = (days: number) => ({ index: outdatedIndex(days) })
const signedOut: Partial<DriveStatusFacts> = {
  connection: { state: 'needs_sign_in', hasOsMountFallback: false, cycle: null, wantsDirect: true, canSignIn: true },
}

let mounted: (() => void)[] = []
const runEntry = vi.fn(() => Promise.resolve())
const onOpenChange = vi.fn<(change: { open: boolean }) => void>()

function unmountAll(): void {
  for (const dispose of mounted) dispose()
  mounted = []
}

async function settle(): Promise<void> {
  flushSync()
  await tick()
  await tick()
}

/** Mounts the button on a drive with these facts, and waits out the second its words need. */
async function show(
  facts: Partial<DriveStatusFacts>,
  props: { compact?: boolean; volume?: VolumeInfo; focused?: boolean } = {},
) {
  const volume = props.volume ?? drive
  const status = testDriveStatus(volume.name, facts)
  const target = document.createElement('div')
  document.body.appendChild(target)
  const component = mount(DriveStatusButton, {
    target,
    props: {
      volume,
      statuses: stubStatuses({ statusOf: () => status, runEntry }),
      compact: props.compact ?? false,
      pane: {
        getVolumeId: () => volume.id,
        getVolumePath: () => volume.path,
        getCurrentPath: () => volume.path,
        enter: vi.fn(),
      },
      isFocused: () => props.focused ?? true,
      onOpenChange,
    },
  }) as unknown as { open: () => void }
  mounted.push(() => void unmount(component))
  flushSync()
  vi.advanceTimersByTime(WORDS_AFTER_MS)
  await settle()
  return { target, component }
}

function button(): HTMLButtonElement {
  const found = document.querySelector<HTMLButtonElement>('[data-drive-status]')
  if (!found) throw new Error('no drive status button')
  return found
}

async function openMenu(): Promise<void> {
  button().click()
  await settle()
}

const rowLabels = () =>
  [...document.querySelectorAll('[data-menu] [data-menu-row]:not([aria-disabled])')].map((row) =>
    row.textContent.trim(),
  )
const cursorRow = () => document.querySelector('[data-menu] [data-highlighted]')

async function press(key: string): Promise<void> {
  document.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true }))
  await settle()
}

beforeAll(() => {
  _setLocaleForTests('en-US')
  Element.prototype.scrollIntoView = vi.fn()
})
afterAll(() => {
  _setLocaleForTests(null)
})
beforeEach(() => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'Date'] })
  vi.clearAllMocks()
  withPlatform('macos')
})
afterEach(() => {
  unmountAll()
  document.body.innerHTML = ''
  vi.useRealTimers()
})

describe('what it shows', () => {
  it('is a menu button that says the drive, its state, and what else waits', async () => {
    await show({ ...signedOut, ...outdated(12) })
    expect(button().textContent.trim()).toBe('Signed out')
    expect(button().getAttribute('aria-label')).toBe('Backup SSD, drive status: Signed out. Also: Index outdated')
    expect(button().getAttribute('aria-haspopup')).toBe('menu')
    expect(button().getAttribute('aria-expanded')).toBe('false')
  })

  it('is a wordless glyph on a drive that’s fine, and on one a few days behind', async () => {
    await show({ index: testIndexFacts({}) })
    expect(button().textContent.trim()).toBe('')
    expect(button().dataset.driveStatus).toBe('fine')
    document.body.innerHTML = ''
    await show(outdated(2))
    expect(button().textContent.trim()).toBe('')
    expect(button().dataset.driveStatus).toBe('indexOutdated')
  })

  it('drops the words in a narrow bar, and keeps the state’s color and its name', async () => {
    await show(signedOut, { compact: true })
    expect(button().textContent.trim()).toBe('')
    expect(button().classList.contains('is-waits')).toBe(true)
    expect(button().getAttribute('aria-label')).toContain('Signed out')
  })

  it('isn’t there on a place with nothing to say', async () => {
    const { target } = await show({})
    expect(target.querySelector('button')).toBeNull()
  })
})

describe('its menu', () => {
  it('opens on the fix, so Enter, Enter is all an outdated index takes', async () => {
    await show(outdated(12))
    await openMenu()
    expect(button().getAttribute('aria-expanded')).toBe('true')
    expect(document.querySelector('[data-menu]')?.getAttribute('aria-label')).toBe('Drive status, Backup SSD')
    expect(cursorRow()?.textContent.trim()).toBe('Rescan now')
    expect(rowLabels()).toEqual(['Rescan now', 'Turn off indexing for this drive', 'Forget this drive’s index'])

    await press('Enter')
    expect(runEntry).toHaveBeenCalledTimes(1)
    expect(runEntry.mock.calls[0]).toMatchObject([{ volume: drive, entry: { type: 'index', index: 'rescan' } }, {}])
    expect(document.querySelector('[data-menu]')).toBeNull()
  })

  it('opens on the line itself when there’s nothing to fix, ❌ never on "Turn off"', async () => {
    await show({ index: testIndexFacts({ freshness: 'paused' }) })
    await openMenu()
    expect(cursorRow()?.querySelector('.sr-only')?.textContent).toMatch(/^Index: Paused\. Indexing is paused because/)
    await press('Enter')
    expect(runEntry).not.toHaveBeenCalled()
    expect(document.querySelector('[data-menu]')).not.toBeNull()
  })

  it('shows a scan’s live checklist, with the line saying it for a screen reader', async () => {
    await show({ index: testIndexFacts({ freshness: 'scanning' }, { run: 'firstScan' }) })
    await openMenu()
    expect(document.querySelector('[data-menu]')?.textContent).toContain('Find files')
    expect(rowLabels()).toEqual(['Stop indexing', 'Forget this drive’s index'])
  })

  it('goes back to the button on Escape, wherever focus was', async () => {
    const list = document.createElement('div')
    list.tabIndex = -1
    document.body.appendChild(list)
    list.focus()
    await show(outdated(12))
    await openMenu()
    await press('Escape')
    expect(document.activeElement).toBe(button())
  })

  it('leaves focus where it was after a click elsewhere', async () => {
    const list = document.createElement('div')
    list.tabIndex = -1
    document.body.appendChild(list)
    list.focus()
    await show(outdated(12))
    await openMenu()
    document.body.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true }))
    await settle()
    expect(document.activeElement).toBe(list)
  })

  it('closes on a second click, and reports both ways', async () => {
    await show(outdated(12))
    await openMenu()
    await openMenu()
    expect(document.querySelector('[data-menu]')).toBeNull()
    expect(onOpenChange.mock.calls.map(([change]) => change.open)).toEqual([true, false])
  })
})

// The palette's rows are this menu's rows: same words, same runner, on offer at the same moments.
describe('what the palette is offered', () => {
  const direct: Partial<DriveStatusFacts> = {
    connection: { state: 'os_mount', hasOsMountFallback: true, cycle: null, wantsDirect: true, canSignIn: true },
  }

  it('has nothing where no pane shows a drive', () => {
    expect(focusedDriveHasStatus()).toBe(false)
    expect(focusedDriveOffer('rescan')).toBeNull()
  })

  it('offers what the focused pane’s drive offers, ❌ never the other pane’s', async () => {
    await show(outdated(12), { focused: false })
    expect(focusedDriveOffer('rescan')).toBeNull()

    await show(direct)
    expect(focusedDriveHasStatus()).toBe(true)
    expect(focusedDriveOffer('rescan')).toBeNull()
    focusedDriveOffer('connect-directly')?.run()
    expect(runEntry).toHaveBeenCalledWith(
      expect.objectContaining({ entry: expect.objectContaining({ type: 'fix', fix: 'connect-directly' }) }),
      expect.anything(),
    )
  })

  it('words indexing’s switch for the way it can go', async () => {
    await show({ index: testIndexFacts({}) })
    expect(focusedDriveIndexingOffer()?.label).toBe('Turn off indexing for this drive')
    unmountAll()

    await show({ index: testIndexFacts({ enabled: false, freshness: null }) })
    expect(focusedDriveIndexingOffer()?.label).toBe('Turn on indexing for this drive')
    unmountAll()

    await show({ index: testIndexFacts({ freshness: 'scanning' }, { run: 'firstScan' }) })
    expect(focusedDriveIndexingOffer()?.label).toBe('Stop indexing')
    unmountAll()

    // Off in Settings: the drive's own switch would do nothing.
    await show({ index: testIndexFacts({}, { masterEnabled: false }) })
    expect(focusedDriveIndexingOffer()).toBeNull()
  })

  it('opens the menu on the fix, and leaves with its button', async () => {
    await show(outdated(12))
    openFocusedDriveStatus()
    await settle()
    expect(document.querySelector('[data-menu] [data-highlighted]')?.textContent).toContain('Rescan now')
    unmountAll()
    expect(focusedDriveHasStatus()).toBe(false)
  })
})
