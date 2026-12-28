/**
 * What a switcher row's space line renders. The state machine behind it is
 * `volume-space-manager.test.ts`; this pins which of its states a row shows.
 */
import { describe, it, expect, beforeAll, afterAll, afterEach } from 'vitest'
import { mount, unmount, flushSync } from 'svelte'
import { _setLocaleForTests } from '#lib/intl/locale.js'
import VolumeSpaceLine from './VolumeSpaceLine.svelte'
import { createVolumeSpaceManager, type VolumeSpaceManager } from './volume-space-manager.svelte'
import type { DriveStatus } from './drive-status'
import { outdatedIndex, testDriveStatus } from './test-drive-statuses.svelte'
import type { VolumeInfo } from '../types'

const SPACE = { kind: 'bounded', totalBytes: 1_000_000, availableBytes: 500_000, usedBytes: 500_000 } as const

const PHONE: VolumeInfo = {
  id: 'adb-phone',
  name: 'Pixel 9 Pro XL',
  path: 'adb://phone',
  category: 'mobile_device',
  isEjectable: true,
  fsType: 'adb',
}
const DISK: VolumeInfo = {
  id: 'disk',
  name: 'Disk',
  path: '/Volumes/Disk',
  category: 'attached_volume',
  isEjectable: true,
}

let outdated: DriveStatus | null

beforeAll(() => {
  _setLocaleForTests('en-US')
  outdated = testDriveStatus('Disk', { index: outdatedIndex(19) })
})
afterAll(() => {
  _setLocaleForTests(null)
})

let mounted: ReturnType<typeof mount> | undefined

function render(volume: VolumeInfo, spaceManager: VolumeSpaceManager, status: DriveStatus | null = null): HTMLElement {
  const target = document.createElement('div')
  mounted = mount(VolumeSpaceLine, { target, props: { volume, spaceManager, status } })
  flushSync()
  return target
}

afterEach(() => {
  if (mounted) void unmount(mounted)
  mounted = undefined
})

describe('VolumeSpaceLine', () => {
  it('shows a phone its figure', () => {
    const manager = createVolumeSpaceManager()
    manager.volumeSpaceMap.set(PHONE.id, SPACE)
    expect(render(PHONE, manager).querySelector('.volume-space-info')).not.toBeNull()
  })

  it('shows no dashed bar or "Unavailable" on a phone whose query came up empty', () => {
    const manager = createVolumeSpaceManager()
    manager.spaceTimedOutSet.add(PHONE.id)
    const line = render(PHONE, manager)
    expect(line.querySelector('.volume-space-info')).toBeNull()
    expect(line.textContent).not.toContain('Unavailable')
  })

  it('shows no retry spinner on a phone either', () => {
    const manager = createVolumeSpaceManager()
    manager.spaceRetryingSet.add(PHONE.id)
    expect(render(PHONE, manager).querySelector('.volume-space-info')).toBeNull()
  })

  it('keeps the click-to-retry placeholder on a disk', () => {
    const manager = createVolumeSpaceManager()
    manager.spaceTimedOutSet.add(DISK.id)
    expect(render(DISK, manager).textContent).toContain('Unavailable')
  })

  it('keeps the retry spinner on a disk', () => {
    const manager = createVolumeSpaceManager()
    manager.spaceRetryingSet.add(DISK.id)
    expect(render(DISK, manager).querySelector('.volume-space-info')).not.toBeNull()
  })

  it('says what its drive is doing beside the figure, on the same line', () => {
    const manager = createVolumeSpaceManager()
    manager.volumeSpaceMap.set(DISK.id, SPACE)
    const line = render(DISK, manager, outdated)
    expect(line.querySelectorAll('.volume-space-info')).toHaveLength(1)
    const said = line.querySelector('[data-drive-status="indexOutdated"]')
    expect(said?.textContent?.trim()).toBe('Index outdated')
    // The row's own name carries it for a screen reader.
    expect(said?.getAttribute('aria-hidden')).toBe('true')
  })

  it('says it with no figure to sit beside, on a phone or a drive that didn’t answer', () => {
    const manager = createVolumeSpaceManager()
    expect(render(PHONE, manager, outdated).textContent).toContain('Index outdated')
    if (mounted) void unmount(mounted)
    manager.spaceTimedOutSet.add(DISK.id)
    const line = render(DISK, manager, outdated)
    expect(line.textContent).toContain('Unavailable')
    expect(line.textContent).toContain('Index outdated')
  })
})
