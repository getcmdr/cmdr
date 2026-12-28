/**
 * Behavioral tests for the chip (`VolumeBreadcrumb.svelte`) itself: what it tells assistive tech,
 * its own detach control, and which volume it names. The switcher it opens is
 * `VolumeBreadcrumb.switcher.svelte.test.ts`.
 */

import { describe, it, expect, beforeEach, afterEach } from 'vitest'
import { tick, flushSync } from 'svelte'
import { computeAccessibleName } from 'dom-accessibility-api'
import {
  type BreadcrumbInstance,
  disconnectPlace,
  ejectVolume,
  mountBreadcrumb,
  stubs,
} from './test-volume-breadcrumb-harness'

/**
 * The chip is a real button, so a screen reader (and the keyboard, through pane chrome) finds it
 * and hears what it opens. It used to be a `<span>` with a click handler, which VoiceOver skipped
 * entirely.
 */
describe('VolumeBreadcrumb buttons for assistive tech', () => {
  const share = {
    id: 'smb-share',
    name: 'Share',
    path: '/Volumes/share',
    category: 'network',
    fsType: 'smbfs',
    isEjectable: true,
  }

  async function mountOn(volume: Record<string, unknown>): Promise<BreadcrumbInstance> {
    stubs.volumes = [volume]
    stubs.containingVolumeId = volume.id as string
    const { instance } = mountBreadcrumb({ volumeId: volume.id as string, currentPath: '/Volumes/share' })
    await tick()
    await tick()
    flushSync()
    return instance
  }

  function chip(): HTMLElement | null {
    return document.querySelector('.volume-name')
  }

  beforeEach(() => {
    document.body.innerHTML = ''
  })

  afterEach(() => {
    stubs.volumes = null
    stubs.containingVolumeId = 'root'
  })

  it('makes the chip a menu button named after its volume, expanded while a menu hangs off it', async () => {
    const instance = await mountOn(share)
    expect(chip()?.tagName).toBe('BUTTON')
    expect(chip()?.getAttribute('type')).toBe('button')
    expect(chip()?.getAttribute('aria-haspopup')).toBe('menu')
    expect(chip()?.getAttribute('aria-expanded')).toBe('false')
    expect(computeAccessibleName(chip() as Element)).toBe('Share, choose a volume')

    instance.openVolumeChooser()
    await tick()
    flushSync()
    expect(chip()?.getAttribute('aria-expanded')).toBe('true')
  })
})

/**
 * The CHIP's own control, which is the same decision as a switcher row's and has to
 * stay that way: a user reported pressing the chip's button on an open SFTP place and
 * being told the drive isn't removable, while the row for the same volume, one click
 * deeper in the switcher, disconnected it (`ERR-P7F5Q`).
 */
describe('VolumeBreadcrumb chip control', () => {
  const place = {
    id: 'sftp-nas-local-22-test_user_1',
    name: 'Testnas',
    path: 'sftp://test_user_1@testnas.local:22/srv/data',
    category: 'network',
    fsType: 'sftp',
    isEjectable: false,
    connectionState: 'direct',
  }

  /** Mounts the chip ON a volume, which is what makes it `currentVolume`. */
  async function mountOn(volume: Record<string, unknown>) {
    stubs.volumes = [volume]
    stubs.containingVolumeId = volume.id as string
    mountBreadcrumb({ volumeId: volume.id as string, currentPath: '/srv/data' })
    // `resolvePathVolume` is a round trip, and `containingVolumeId` lands after it.
    await tick()
    await tick()
    flushSync()
  }

  /** The chip's own detach control, or null when it offers none. */
  function chipControl(): HTMLButtonElement | null {
    return document.querySelector<HTMLButtonElement>('.breadcrumb-eject-button')
  }

  beforeEach(() => {
    document.body.innerHTML = ''
    ejectVolume.mockClear()
    disconnectPlace.mockClear()
  })

  afterEach(() => {
    stubs.volumes = null
    stubs.containingVolumeId = 'root'
  })

  it('says Disconnect on a server, and closes the session rather than asking for an eject', async () => {
    await mountOn(place)

    const button = chipControl()
    expect(button).toBeTruthy()
    expect(button?.getAttribute('aria-label')).toBe('Disconnect Testnas')

    button?.click()
    await tick()
    expect(disconnectPlace).toHaveBeenCalledWith(place.id)
    // Pre-fix this asked the backend to eject, which can only answer `NotEjectable`.
    expect(ejectVolume).not.toHaveBeenCalled()
  })

  it('still ejects a removable drive from the chip', async () => {
    await mountOn({ id: 'disk4', name: 'Backup', path: '/Volumes/Backup', category: 'volume', isEjectable: true })

    const button = chipControl()
    expect(button?.getAttribute('aria-label')).toBe('Eject Backup')

    button?.click()
    await tick()
    expect(ejectVolume).toHaveBeenCalled()
    expect(disconnectPlace).not.toHaveBeenCalled()
  })

  /**
   * ❗ A pane on a share names the share, whatever the path resolves to right now.
   * While an ejected share comes back its mount path is a plain folder on the boot
   * disk, so the lookup answered "Macintosh HD" and nothing re-asked once the mount
   * landed at the same path (QA round 3, N1).
   */
  it('names a share the pane is on even while its path resolves to the boot disk', async () => {
    const share = {
      id: 'smb-localhost-11482-private-x',
      name: 'private on localhost:11482',
      path: '/Volumes/private',
      category: 'network',
      fsType: 'smbfs',
      isEjectable: false,
      connectionState: 'saved',
    }
    stubs.volumes = [
      share,
      { id: 'root', name: 'Macintosh HD', path: '/', category: 'main_volume', isEjectable: false },
    ]
    stubs.containingVolumeId = 'root'
    mountBreadcrumb({ volumeId: share.id, currentPath: '/Volumes/private' })
    await tick()
    await tick()
    flushSync()
    expect(document.querySelector('.volume-name')?.textContent).toContain('private on localhost:11482')
  })

  /**
   * ❗ The same once the share is LIVE, which is the row that matters: a mounted
   * share is listed under VOLUMES (`attached_volume`), not `network`, so a lookup
   * that took the pane's volume by id only for `network` rows missed it and
   * named "Macintosh HD" for as long as the pane stayed (QA round 4, N1).
   */
  it('names a LIVE share the pane is on even while its path resolves to the boot disk', async () => {
    const share = {
      id: 'smb-localhost-11482-private-x',
      name: 'private on localhost:11482',
      path: '/Volumes/private',
      category: 'attached_volume',
      fsType: 'smbfs',
      isEjectable: false,
      connectionState: 'direct',
    }
    stubs.volumes = [
      share,
      { id: 'root', name: 'Macintosh HD', path: '/', category: 'main_volume', isEjectable: false },
    ]
    stubs.containingVolumeId = 'root'
    mountBreadcrumb({ volumeId: share.id, currentPath: '/Volumes/private/reports' })
    await tick()
    await tick()
    flushSync()
    expect(document.querySelector('.volume-name')?.textContent).toContain('private on localhost:11482')
  })

  it('still names the drive a local pane has walked into, by its path', async () => {
    const usb = { id: 'usb-1', name: 'USB', path: '/Volumes/USB', category: 'attached_volume', isEjectable: true }
    stubs.volumes = [usb, { id: 'root', name: 'Macintosh HD', path: '/', category: 'main_volume', isEjectable: false }]
    stubs.containingVolumeId = 'usb-1'
    mountBreadcrumb({ volumeId: 'root', currentPath: '/Volumes/USB/photos' })
    await tick()
    await tick()
    flushSync()
    expect(document.querySelector('.volume-name')?.textContent).toContain('USB')
  })

  it('offers nothing on a saved place, which has no session to close', async () => {
    await mountOn({ ...place, connectionState: 'saved' })
    expect(chipControl()).toBeNull()
  })
})
