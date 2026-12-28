/**
 * Behavioral tests for the volume switcher (`VolumeChooserMenu.svelte`, the house `Menu`) that the
 * chip hosts: its rows, its submenus, its cursor, and its placement. They mount the chip and drive
 * the menu the way a person does: real keydowns, real clicks.
 *
 * The chip itself is `VolumeBreadcrumb.chip.svelte.test.ts`, and its OTHER menu is
 * `FavoritesMenu.svelte.test.ts`.
 */

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { mount, tick, flushSync } from 'svelte'
import {
  type BreadcrumbInstance,
  connectDirectly,
  disconnectPlace,
  ejectVolume,
  hasServerSecret,
  isHighlighted,
  menuRows,
  menuSurface,
  mountBreadcrumb,
  openWithRows,
  press,
  setSmbDirectConnectionEnabled,
  stubs,
  switcherSurface,
  testStatuses,
  volumeRows,
} from './test-volume-breadcrumb-harness'
import VolumeBreadcrumb from './VolumeBreadcrumb.svelte'

/** An open submenu's rows above its color grid, which `VolumeBreadcrumb.colors.svelte.test.ts` covers. */
function submenuActionRows(): HTMLElement[] {
  return [
    ...document.querySelectorAll<HTMLElement>('[data-menu-submenu] [data-menu-row]:not([data-menu-row*=":color:"])'),
  ]
}

/**
 * The switcher's server rows: the words that say how live the place is, and the
 * Disconnect control that replaces Eject on one.
 *
 * ❗ The control's WORD is the point. "Eject" promises safe-to-unplug, which a
 * server can't deliver, and `saved` is the row where a control would have no
 * subject at all: nothing is open to close.
 */
describe('VolumeBreadcrumb server rows', () => {
  function serverRow(overrides: Record<string, unknown>) {
    return {
      id: 'sftp-nas-local-22-test_user_1',
      name: 'Testnas',
      path: 'sftp://test_user_1@testnas.local:22/srv/data',
      category: 'network',
      fsType: 'sftp',
      isEjectable: false,
      ...overrides,
    }
  }

  async function openWith(rows: unknown[]) {
    stubs.volumes = rows
    const { instance } = mountBreadcrumb()
    instance.openVolumeChooser()
    await tick()
    flushSync()
  }

  beforeEach(() => {
    document.body.innerHTML = ''
    stubs.volumes = null
    disconnectPlace.mockClear()
  })

  it('gives a live place a Disconnect control, and clicking it drops the session', async () => {
    await openWith([serverRow({ connectionState: 'direct' })])
    const button = document.querySelector('[data-menu-row] .eject-button') as HTMLButtonElement
    expect(button).toBeTruthy()
    expect(button.getAttribute('aria-label')).toBe('Disconnect Testnas')

    button.click()
    await tick()
    expect(disconnectPlace).toHaveBeenCalledWith('sftp-nas-local-22-test_user_1')
  })

  it('gives a dropped-but-registered place one too: there is still a session to close', async () => {
    await openWith([serverRow({ connectionState: 'disconnected' })])
    const button = document.querySelector('[data-menu-row] .eject-button') as HTMLButtonElement
    expect(button.getAttribute('aria-label')).toBe('Disconnect Testnas')
  })

  it('gives a saved place NO control: nothing is open to close', async () => {
    await openWith([serverRow({ connectionState: 'saved' })])
    expect(document.querySelector('[data-menu-row] .eject-button')).toBeNull()
    // ❗ And it reads as saved rather than as a failure: greyed, and "Not connected" in quiet words.
    expect(document.querySelector('[data-menu-row] .is-saved-place')).toBeTruthy()
    expect(volumeRows()[1].textContent).toContain('Not connected')
    expect(document.querySelector('[data-drive-status]')).toBeNull()
  })

  // Every state's words are `drive-status.test.ts`'s; what the row owes is showing them, and saying them.
  it('says how a place that needs something is doing, on its space line and in its name', async () => {
    for (const [state, says] of [
      ['disconnected', 'Reconnecting…'],
      ['needs_sign_in', 'Signed out'],
      ['needs_host_key_approval', 'Key changed'],
    ] as const) {
      document.body.innerHTML = ''
      await openWith([serverRow({ connectionState: state })])
      expect(document.querySelector('[data-drive-status]')?.textContent?.trim(), state).toBe(says)
      expect(volumeRows()[1].querySelector('.sr-only')?.textContent, state).toBeTruthy()
    }
  })

  it('says nothing about a place that’s connected', async () => {
    await openWith([serverRow({ connectionState: 'direct' })])
    expect(document.querySelector('[data-drive-status]')).toBeNull()
    expect(document.querySelector('[data-menu-row] .is-saved-place')).toBeNull()
  })

  it('shows the protocol in the filesystem slot, so a row says what it speaks', async () => {
    await openWith([serverRow({ connectionState: 'direct' })])
    expect(document.querySelector('[data-menu-row] .volume-fs')?.textContent).toBe('SFTP')
  })

  /** Right-clicks the place (row 0 is the synthetic "Servers" row) and waits for its submenu to be placed. */
  async function openPlaceSubmenu(): Promise<HTMLElement[]> {
    // The saved-server store is read on open: let it land first.
    await new Promise((resolve) => setTimeout(resolve, 0))
    volumeRows()[1].dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true }))
    await tick()
    flushSync()
    await tick()
    await tick()
    return submenuActionRows()
  }

  it('opens the place’s submenu on right-click: the server actions, read off the row and the saved store', async () => {
    await openWith([serverRow({ connectionState: 'direct' })])
    const rows = await openPlaceSubmenu()
    expect(rows.map((row) => row.textContent.trim())).toEqual([
      'Open',
      'Edit server…',
      'Disconnect',
      'Pin to switcher',
      'Set shortcut key…',
      'Forget saved password',
      'Forget server',
    ])
    // ❗ Deciding whether a secret is stored would cost a Keychain read, and every read of
    // one can raise a system prompt in front of the menu appearing.
    expect(hasServerSecret).not.toHaveBeenCalled()
  })

  it('disconnects from the submenu and leaves the switcher up, like the row’s own control', async () => {
    await openWith([serverRow({ connectionState: 'direct' })])
    await openPlaceSubmenu()
    document
      .querySelector('[data-menu-submenu] [data-menu-row="row:sftp-nas-local-22-test_user_1:disconnect"]')
      ?.dispatchEvent(new MouseEvent('click', { bubbles: true }))
    await vi.waitFor(() => {
      expect(disconnectPlace).toHaveBeenCalledWith('sftp-nas-local-22-test_user_1')
    })
    expect(switcherSurface()).toBeTruthy()
  })

  it('opens the place in THIS pane from the submenu’s Open, the way a click on the row does', async () => {
    const onVolumeChange = vi.fn()
    stubs.volumes = [serverRow({ connectionState: 'direct' })]
    const { instance } = mountBreadcrumb({ onVolumeChange })
    instance.openVolumeChooser()
    await tick()
    flushSync()
    await openPlaceSubmenu()
    document
      .querySelector('[data-menu-submenu] [data-menu-row="row:sftp-nas-local-22-test_user_1:open"]')
      ?.dispatchEvent(new MouseEvent('click', { bubbles: true }))
    await vi.waitFor(() => {
      expect(onVolumeChange).toHaveBeenCalledWith(
        expect.objectContaining({ volumeId: 'sftp-nas-local-22-test_user_1' }),
      )
    })
  })
})

/**
 * An eject that's still running. One took 10.5 s with no sign of life in a user's
 * log, which invites another click; the backend joins that click to the running
 * eject anyway, and the control shows the eject is underway so nobody has to try.
 */
describe('VolumeBreadcrumb eject in progress', () => {
  const drive = {
    id: 'volumes-backup',
    name: 'Backup',
    path: '/Volumes/Backup',
    category: 'attached_volume',
    isEjectable: true,
  }

  async function openWith(rows: unknown[]) {
    stubs.volumes = rows
    const { instance } = mountBreadcrumb()
    instance.openVolumeChooser()
    await tick()
    flushSync()
  }

  beforeEach(() => {
    document.body.innerHTML = ''
    stubs.volumes = null
    stubs.ejecting = new Set()
    ejectVolume.mockClear()
  })

  afterEach(() => {
    stubs.volumes = null
    stubs.ejecting = new Set()
  })

  it('shows a drive whose eject is running as in progress, and a click starts nothing', async () => {
    stubs.ejecting = new Set([drive.id])
    await openWith([drive])
    const button = document.querySelector('[data-menu-row] .eject-button') as HTMLButtonElement
    expect(button.disabled).toBe(true)
    expect(button.getAttribute('aria-label')).toBe('Ejecting Backup…')
    expect(button.querySelector('.spinner')).toBeTruthy()

    button.click()
    await tick()
    expect(ejectVolume).not.toHaveBeenCalled()
  })

  it('says Disconnecting on a phone whose disconnect is running', async () => {
    const phone = {
      id: 'adb-pixel-7-a1b2c3d',
      name: 'Pixel 7',
      path: 'adb://R58M12345',
      category: 'mobile_device',
      fsType: 'adb',
      isEjectable: true,
      deviceReadiness: { kind: 'ready' },
    }
    stubs.ejecting = new Set([phone.id])
    await openWith([phone])
    const button = document.querySelector('[data-menu-row] .eject-button') as HTMLButtonElement
    expect(button.disabled).toBe(true)
    expect(button.getAttribute('aria-label')).toBe('Disconnecting Pixel 7…')
    expect(button.querySelector('.spinner')).toBeTruthy()
  })

  it('keeps an idle drive pressable, with its eject glyph', async () => {
    await openWith([drive])
    const button = document.querySelector('[data-menu-row] .eject-button') as HTMLButtonElement
    expect(button.disabled).toBe(false)
    expect(button.getAttribute('aria-label')).toBe('Eject Backup')
    expect(button.querySelector('.spinner')).toBeNull()

    button.click()
    await tick()
    expect(ejectVolume).toHaveBeenCalledWith(drive.id, drive.path)
  })
})

describe('VolumeBreadcrumb phone rows', () => {
  function phoneRow(overrides: Record<string, unknown>) {
    return {
      id: 'adb-pixel-7-a1b2c3d',
      name: 'Pixel 7',
      path: 'adb://R58M12345',
      category: 'mobile_device',
      fsType: 'adb',
      isEjectable: true,
      ...overrides,
    }
  }

  async function openWith(rows: unknown[]) {
    stubs.volumes = rows
    const { instance } = mountBreadcrumb()
    instance.openVolumeChooser()
    await tick()
    flushSync()
  }

  beforeEach(() => {
    document.body.innerHTML = ''
    stubs.volumes = null
    ejectVolume.mockClear()
  })

  // ❗ `adb` has no per-client detach, so nothing here is made safe to unplug.
  // The ACTION is still the ordinary eject path (which for ADB answers
  // `DeviceDisconnect`); only the word changes.
  it('says Disconnect on a phone, and still runs the eject path', async () => {
    await openWith([phoneRow({ deviceReadiness: { kind: 'ready' } })])
    const button = document.querySelector('[data-menu-row] .eject-button') as HTMLButtonElement
    expect(button.getAttribute('aria-label')).toBe('Disconnect Pixel 7')

    button.click()
    await tick()
    expect(ejectVolume).toHaveBeenCalledWith('adb-pixel-7-a1b2c3d', 'adb://R58M12345')
  })

  // A regression anchor: it passes with the readiness gate absent too, and that
  // is the point — it is what fails the day someone "tidies up" by disabling
  // every non-ready row.
  it('keeps a phone waiting for its Allow tap openable, and says what it waits for', async () => {
    await openWith([phoneRow({ deviceReadiness: { kind: 'waiting_for_authorization' } })])
    const row = volumeRows()[0]
    expect(row.hasAttribute('data-disabled')).toBe(false)
    expect(row.getAttribute('aria-disabled')).toBeNull()
  })

  it('greys a phone the daemon lists but cannot use, and refuses to open it', async () => {
    await openWith([phoneRow({ deviceReadiness: { kind: 'unavailable', reason: 'offline' } })])
    const row = volumeRows()[0]
    // Greyed and unopenable is what `disabled` means to the menu: it paints the row down,
    // says so to assistive tech, and never activates it.
    expect(row.hasAttribute('data-disabled')).toBe(true)
    expect(row.getAttribute('aria-disabled')).toBe('true')

    // Clicking it leaves the dropdown where it was: there is nothing to open.
    row.click()
    await tick()
    expect(menuSurface()).toBeTruthy()
  })

  /** The visible line under a row. */
  function statusLine(): string | null {
    return document.querySelector('[data-device-status]')?.textContent.trim() ?? null
  }

  it('says what to do under a phone waiting for its Allow tap, and shows no space line', async () => {
    await openWith([phoneRow({ deviceReadiness: { kind: 'waiting_for_authorization' } })])
    expect(statusLine()).toBe('Tap Allow on your phone')
    expect(document.querySelector('.volume-space-info')).toBeNull()
    // The line sits outside the row, so the row's own name has to carry it for a screen reader.
    expect(volumeRows()[0].textContent).toContain('Tap Allow on your phone')
    expect(document.querySelector('[data-device-status]')?.getAttribute('aria-hidden')).toBe('true')
  })

  it('shows a phone whose MTP session is still connecting: greyed, unopenable, and undetachable', async () => {
    await openWith([
      phoneRow({
        id: 'mtp-pixel:waiting',
        path: 'mtp://mtp-pixel/waiting',
        fsType: 'mtp',
        deviceReadiness: { kind: 'connecting' },
      }),
    ])
    const row = volumeRows()[0]
    expect(row.getAttribute('aria-disabled')).toBe('true')
    expect(row.querySelector('.eject-button')).toBeNull()
    expect(statusLine()).toBe('Still connecting. Unlock your phone and tap Allow if it asks.')
    expect(document.querySelector('.volume-space-info')).toBeNull()
  })

  it('shows no status line under a ready phone', async () => {
    await openWith([phoneRow({ deviceReadiness: { kind: 'ready' } })])
    expect(statusLine()).toBeNull()
  })
})

/**
 * Where the cursor sits the moment the switcher opens. It lands on the row wearing
 * the checkmark — the volume the pane's path actually sits on — so Enter re-opens
 * where you already are instead of jumping somewhere else. With nothing checked,
 * it falls back to the first row.
 */
describe('VolumeBreadcrumb highlight on open', () => {
  beforeEach(() => {
    document.body.innerHTML = ''
    stubs.volumes = null
    stubs.containingVolumeId = 'root'
  })

  it('starts on the row carrying the checkmark, not on row 0', async () => {
    // The pane sits on the LAST drive, so the checked row is neither the first volume
    // row nor the first row of the menu.
    stubs.containingVolumeId = 'volumes-b'
    stubs.volumes = [
      { id: 'root', name: 'Macintosh HD', path: '/', category: 'main_volume', isEjectable: false },
      { id: 'volumes-a', name: 'Alpha', path: '/Volumes/Alpha', category: 'attached_volume', isEjectable: true },
      { id: 'volumes-b', name: 'Beta', path: '/Volumes/Beta', category: 'attached_volume', isEjectable: true },
    ]
    const { instance, target } = mountBreadcrumb()
    // The checkmark tracks `containingVolumeId`, which `resolvePathVolume` fills in
    // asynchronously; the chip naming the volume is that answer having landed.
    await vi.waitFor(() => {
      expect(target.querySelector('.volume-name')?.textContent).toContain('Beta')
    })
    instance.openVolumeChooser()
    await tick()
    flushSync()

    // Two drives lead it, so the containing volume is volume row 2 — the case that
    // tells "the checked row" apart from "the first row".
    const rows = volumeRows()
    expect(rows[2].hasAttribute('data-checked')).toBe(true)
    expect(isHighlighted(rows[2])).toBe(true)
    expect(isHighlighted(rows[0])).toBe(false)
  })

  it('falls back to the menu’s first row when no row is the containing volume', async () => {
    // A phone: it isn't the pane's volume, and neither is the synthetic Servers row,
    // so nothing is checked. ❗ The fallback is the FIRST row of the menu, which is the
    // favorites section's own row rather than the first volume.
    await openWithRows([
      { id: 'mtp-1', name: 'Pixel', path: 'mtp://pixel', category: 'mobile_device', isEjectable: true },
    ])

    expect(document.querySelector('[data-menu-row][data-checked]')).toBeNull()
    expect(isHighlighted(menuRows()[0])).toBe(true)
    expect(menuRows()[0].getAttribute('data-menu-row')).toBe('menu-disclosure:favorites')
  })
})

/**
 * One cursor, one input device. Touching the keyboard suppresses hover highlighting
 * so the mouse's resting position can't show a second cursor; moving the pointer
 * more than 5 px hands control back and takes the highlight with it.
 */
describe('VolumeBreadcrumb keyboard vs pointer mode', () => {
  beforeEach(() => {
    document.body.innerHTML = ''
    // Three volume rows, so "another row" is a row the cursor is genuinely not on.
    stubs.volumes = [
      { id: 'root', name: 'Macintosh HD', path: '/', category: 'main_volume', isEjectable: false },
      { id: 'volumes-a', name: 'Alpha', path: '/Volumes/Alpha', category: 'attached_volume', isEjectable: true },
      { id: 'volumes-b', name: 'Beta', path: '/Volumes/Beta', category: 'attached_volume', isEjectable: true },
    ]
  })

  it('suppresses hover highlighting once the keyboard has the cursor', async () => {
    const { instance } = mountBreadcrumb()
    instance.openVolumeChooser()
    await tick()
    flushSync()

    press('Home')
    await tick()
    flushSync()

    const dropdown = menuSurface()
    expect(dropdown?.classList.contains('keyboard-mode')).toBe(true)

    // Hovering another row must not move the cursor off row 0 while keyboard mode holds.
    // ❗ `menuRows`, not `volumeRows`: Home lands on the menu's first row, which is the
    // favorites section's row the switcher leads with.
    const rows = [...menuRows()]
    rows[2].dispatchEvent(new MouseEvent('mouseover', { bubbles: true }))
    await tick()
    flushSync()
    expect(isHighlighted(rows[0])).toBe(true)
    expect(isHighlighted(rows[2])).toBe(false)
  })

  it('a pointer move over 5 px leaves keyboard mode and takes the highlight to the row under the cursor', async () => {
    const { instance } = mountBreadcrumb()
    instance.openVolumeChooser()
    await tick()
    flushSync()

    press('Home')
    await tick()
    flushSync()

    const dropdown = menuSurface()
    const rows = [...menuRows()]

    // The first move only records where the pointer was: a mouse sitting still under
    // a moving list must not steal the cursor.
    rows[2].dispatchEvent(new MouseEvent('mousemove', { bubbles: true, clientX: 100, clientY: 100 }))
    await tick()
    flushSync()
    expect(dropdown?.classList.contains('keyboard-mode')).toBe(true)
    expect(isHighlighted(rows[0])).toBe(true)

    // A move past the 5 px threshold is a real gesture: the pointer takes over.
    rows[2].dispatchEvent(new MouseEvent('mousemove', { bubbles: true, clientX: 100, clientY: 120 }))
    await tick()
    flushSync()
    expect(dropdown?.classList.contains('keyboard-mode')).toBe(false)
    expect(isHighlighted(rows[2])).toBe(true)
    expect(isHighlighted(rows[0])).toBe(false)
  })
})

/**
 * A share's submenu, which holds its "Use Cmdr's fast direct connection" switch. Pointer
 * and keyboard both reach it, and while it's up it owns the only visible cursor.
 */
describe('VolumeBreadcrumb share submenu', () => {
  const share = {
    id: 'volumes-share',
    name: 'Share',
    path: '/Volumes/Share',
    category: 'network',
    fsType: 'smbfs',
    connectionState: 'os_mount',
    isEjectable: true,
  }

  /** Row 0 is the synthetic Servers row; the share is the row after it. */
  const SHARE_ROW = 1

  beforeEach(() => {
    document.body.innerHTML = ''
    stubs.volumes = null
    stubs.directSwitch = true
    connectDirectly.mockClear()
    setSmbDirectConnectionEnabled.mockClear()
  })

  afterEach(() => {
    stubs.directSwitch = null
  })

  /** Opens the switcher on `rows`, then lets the switch values Rust answers land. */
  async function openWithSwitches(rows: unknown[]): Promise<{ instance: BreadcrumbInstance }> {
    const opened = await openWithRows(rows)
    await settle()
    return opened
  }

  async function settle(): Promise<void> {
    await new Promise((resolve) => setTimeout(resolve, 0))
    await tick()
    flushSync()
  }

  /** Highlights the share row, then opens its submenu. */
  async function openShareSubmenu(): Promise<void> {
    // Two steps down: the menu leads with the favorites section's row, then the Servers row.
    press('ArrowDown')
    press('ArrowDown')
    await tick()
    flushSync()
    expect(press('ArrowRight')).toBe(true)
    await tick()
    flushSync()
  }

  function submenuRows(): HTMLElement[] {
    return submenuActionRows()
  }

  it('opens the submenu when the pointer rests on the row', async () => {
    await openWithSwitches([share])
    expect(document.querySelector('[data-menu-submenu]')).toBeNull()

    volumeRows()[SHARE_ROW].dispatchEvent(new MouseEvent('mouseover', { bubbles: true }))
    await tick()
    flushSync()
    expect(document.querySelector('[data-menu-submenu]')).toBeTruthy()
  })

  // Switch ON, yet the share is still on the macOS mount (the auto upgrade couldn't dial): the
  // checked box alone would leave no one-click way to connect, so a one-shot fix sits between
  // Eject and the switch, and only the switch gets the rule.
  it('an OS-mounted share with its switch on offers Eject, then “Connect directly”, then the switch below a rule', async () => {
    await openWithSwitches([share])
    await openShareSubmenu()

    const rows = submenuRows()
    expect(rows.map((row) => row.textContent.trim())).toEqual([
      'Eject (Share)',
      'Set shortcut key…',
      'Connect directly',
      'Use Cmdr’s fast direct connection',
    ])
    expect(rows[2].previousElementSibling?.getAttribute('role')).not.toBe('separator')
    expect(rows[3].hasAttribute('data-checked')).toBe(true)
    expect(rows[3].previousElementSibling?.getAttribute('role')).toBe('separator')
  })

  it('“Connect directly” runs the one connect flow for the share, leaving the switch alone', async () => {
    await openWithSwitches([share])
    await openShareSubmenu()

    // Past Eject and Set shortcut key… to the fix.
    press('ArrowDown')
    press('ArrowDown')
    expect(press('Enter')).toBe(true)
    await settle()
    expect(connectDirectly).toHaveBeenCalledWith({ volumeId: 'volumes-share', shareName: 'Share' })
    expect(setSmbDirectConnectionEnabled).not.toHaveBeenCalled()
  })

  // The drive status menu offers the fix here too (the person switched the direct connection off, and
  // may want it back), and the doors show one list, so the submenu has it beside the switch.
  it('an OS-mounted share with its switch off offers the fix all the same, beside the unchecked switch', async () => {
    stubs.directSwitch = false
    await openWithSwitches([share])
    await openShareSubmenu()

    const rows = submenuRows()
    expect(rows.map((row) => row.textContent.trim())).toEqual([
      'Eject (Share)',
      'Set shortcut key…',
      'Connect directly',
      'Use Cmdr’s fast direct connection',
    ])
    expect(rows[3].hasAttribute('data-checked')).toBe(false)
    expect(rows[3].previousElementSibling?.getAttribute('role')).toBe('separator')
  })

  it('a direct share with its switch on has nothing to fix', async () => {
    await openWithSwitches([{ ...share, connectionState: 'direct' }])
    await openShareSubmenu()
    expect(submenuRows().map((row) => row.textContent.trim())).not.toContain('Connect directly')
  })

  it('a share Rust has no switch for gets no switch', async () => {
    stubs.directSwitch = null
    await openWithSwitches([share])
    await openShareSubmenu()
    expect(submenuRows().map((row) => row.textContent.trim())).toEqual([
      'Eject (Share)',
      'Set shortcut key…',
      'Connect directly',
    ])
  })

  it('ejects from the submenu and leaves the switcher up, so several can go in a row', async () => {
    await openWithSwitches([share])
    await openShareSubmenu()
    expect(press('Enter')).toBe(true)
    await settle()
    expect(ejectVolume).toHaveBeenCalledWith('volumes-share', '/Volumes/Share')
    expect(switcherSurface()).toBeTruthy()
    expect(document.querySelector('[data-menu-submenu]')).toBeNull()
  })

  it('checking the switch on an OS-mounted share runs "Connect directly" for it', async () => {
    stubs.directSwitch = false
    await openWithSwitches([share])
    await openShareSubmenu()

    // Past Eject, Set shortcut key…, and the fix to the switch.
    press('ArrowDown')
    press('ArrowDown')
    press('ArrowDown')
    expect(press('Enter')).toBe(true)
    await settle()
    expect(setSmbDirectConnectionEnabled).toHaveBeenCalledWith('volumes-share', true)
    // The share's NAME rides along, read while the row is still listed: it's what
    // words the answer if the share goes away before the backend gets there.
    expect(connectDirectly).toHaveBeenCalledWith({ volumeId: 'volumes-share', shareName: 'Share' })
  })

  it('ArrowRight opens it at the highlight, and ArrowLeft closes it again', async () => {
    await openWithSwitches([share])
    await openShareSubmenu()
    expect(document.querySelector('[data-menu-submenu]')).toBeTruthy()

    expect(press('ArrowLeft')).toBe(true)
    await tick()
    flushSync()
    expect(document.querySelector('[data-menu-submenu]')).toBeNull()
  })

  // Escape belongs to the submenu while the submenu is up: it backs out one level
  // rather than dropping the whole switcher.
  it('Escape closes the submenu and leaves the switcher open', async () => {
    const { instance } = await openWithSwitches([share])
    await openShareSubmenu()

    expect(press('Escape')).toBe(true)
    await tick()
    flushSync()
    expect(document.querySelector('[data-menu-submenu]')).toBeNull()
    expect(menuSurface()).toBeTruthy()
    expect(instance.isHeaderMenuOpen()).toBe(true)
  })

  it('suppresses the parent row highlight while the submenu is up (one cursor at a time)', async () => {
    await openWithSwitches([share])
    press('ArrowDown')
    press('ArrowDown')
    await tick()
    flushSync()
    const rows = volumeRows()
    expect(isHighlighted(rows[SHARE_ROW])).toBe(true)

    press('ArrowRight')
    await tick()
    flushSync()
    expect(document.querySelector('[data-menu-submenu] [data-menu-row][data-highlighted]')).toBeTruthy()
    expect(isHighlighted(rows[SHARE_ROW])).toBe(false)
  })
})

/**
 * Where the dropdown lands. It's `position: fixed`, so it gets its coordinates from
 * the anchor's rect and a height budget from the space left below it; the highlighted
 * row is then scrolled into that budget.
 */
describe('VolumeBreadcrumb dropdown placement', () => {
  beforeEach(() => {
    document.body.innerHTML = ''
    stubs.volumes = null
  })

  it('sets top, left, and a max height from the anchor rect and the space below it', async () => {
    const { instance, target } = mountBreadcrumb()
    // The test DOM has no layout engine, so the anchor reports its own geometry.
    const anchor = target.querySelector('.volume-name') as HTMLElement
    anchor.getBoundingClientRect = () =>
      ({ top: 30, bottom: 50, left: 12, right: 200, width: 188, height: 20, x: 12, y: 30 }) as DOMRect

    instance.openVolumeChooser()
    // `querySelector<HTMLElement>` rather than an `as` cast: eslint's
    // `no-unnecessary-type-assertion` fixer strips the cast, and `Element.style`
    // then can't resolve (`docs/testing.md` § "Merging test files").
    await vi.waitFor(() => {
      expect(menuSurface()?.style.top).toBeTruthy()
    })
    const dropdown = menuSurface()

    expect(dropdown?.style.top).toBe('54px') // the anchor's bottom, plus 4px of air
    expect(dropdown?.style.left).toBe('12px') // flush with the anchor's left edge
    expect(dropdown?.style.maxHeight).toBe(`${String(window.innerHeight - 54 - 8)}px`)
  })

  /**
   * ❗ The switcher stops above its pane's footer (the usage bar and status line)
   * and scrolls: capped only by the window, its last row sat over the status bar,
   * with the status text showing through the glass (QA round 5).
   */
  it('caps its height above the pane footer, so a long list scrolls short of the status bar', async () => {
    const pane = document.createElement('div')
    pane.className = 'file-pane'
    const footer = document.createElement('div')
    footer.setAttribute('data-pane-footer', '')
    footer.getBoundingClientRect = () =>
      ({ top: 600, bottom: 640, left: 0, right: 400, width: 400, height: 40, x: 0, y: 600 }) as DOMRect
    document.body.appendChild(pane)
    const target = document.createElement('div')
    pane.appendChild(target)
    pane.appendChild(footer)
    const instance = mount(VolumeBreadcrumb, {
      target,
      props: {
        paneId: 'left' as const,
        volumeId: 'root',
        currentPath: '/Users/test',
        containingVolumeId: null,
        statuses: testStatuses().statuses,
      },
    }) as unknown as BreadcrumbInstance
    flushSync()
    const anchor = target.querySelector('.volume-name') as HTMLElement
    anchor.getBoundingClientRect = () =>
      ({ top: 30, bottom: 50, left: 12, right: 200, width: 188, height: 20, x: 12, y: 30 }) as DOMRect

    instance.openVolumeChooser()
    await vi.waitFor(() => {
      expect(menuSurface()?.style.top).toBeTruthy()
    })
    // The surface starts at 54 and ends 4px above the footer's top.
    expect(menuSurface()?.style.maxHeight).toBe(`${String(600 - 4 - 54)}px`)
  })

  it('scrolls the row the keyboard just landed on into view', async () => {
    stubs.volumes = [
      { id: 'root', name: 'Macintosh HD', path: '/', category: 'main_volume', isEjectable: false },
      { id: 'volumes-a', name: 'Alpha', path: '/Volumes/Alpha', category: 'attached_volume', isEjectable: true },
    ]
    // No row checked, so the cursor opens on the menu's first row.
    const { instance } = mountBreadcrumb({ containingVolumeId: null })
    instance.openVolumeChooser()
    await tick()
    flushSync()

    // `menuRows`: the cursor opens on the menu's first row (the favorites one), so one
    // ArrowDown lands on the row after it.
    const rows = [...menuRows()]
    const scrollIntoView = vi.fn()
    rows[1].scrollIntoView = scrollIntoView

    press('ArrowDown')
    await vi.waitFor(() => {
      expect(scrollIntoView).toHaveBeenCalled()
    })
    // `nearest`: bring it in if it's out, ❌ never re-centre a row already on screen.
    expect(scrollIntoView).toHaveBeenCalledWith({ block: 'nearest' })
  })
})

/**
 * A control sitting inside a row does its own job and nothing else. Each of these
 * would otherwise activate the row it sits on, switching the pane's volume behind
 * the user's back.
 */
describe('VolumeBreadcrumb row controls do not activate their row', () => {
  const drive = {
    id: 'volumes-backup',
    name: 'Backup',
    path: '/Volumes/Backup',
    category: 'attached_volume',
    isEjectable: true,
  }

  beforeEach(() => {
    document.body.innerHTML = ''
    stubs.volumes = null
    stubs.indexStatus = null
    ejectVolume.mockClear()
    disconnectPlace.mockClear()
  })

  afterEach(() => {
    stubs.indexStatus = null
  })

  it('the eject button ejects, without navigating the pane or closing the switcher', async () => {
    const onVolumeChange = vi.fn()
    await openWithRows([drive], { onVolumeChange })

    const button = document.querySelector('[data-menu-row] .eject-button') as HTMLButtonElement
    button.click()
    await tick()
    flushSync()

    expect(ejectVolume).toHaveBeenCalledWith('volumes-backup', '/Volumes/Backup')
    expect(onVolumeChange).not.toHaveBeenCalled()
    // Still open, so several drives can be ejected in a row.
    expect(menuSurface()).toBeTruthy()
  })

  // ❗ The chip's own eject button sits BESIDE the anchor, so the menu's outside-pointer-down
  // close treated it as outside and shut the list before the button could act. Ejecting
  // deliberately leaves the list open, so several drives can go in a row.
  it('the CHIP eject button ejects without closing the open list', async () => {
    const onVolumeChange = vi.fn()
    // The pane's own volume, so the chip itself carries a detach control.
    const { target } = await openWithRows(
      [{ id: 'root', name: 'Backup', path: '/', category: 'attached_volume', isEjectable: true }],
      { onVolumeChange },
    )

    const button = target.querySelector('.eject-button') as HTMLButtonElement
    expect(button).toBeTruthy()
    button.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true }))
    button.click()
    await tick()
    flushSync()

    expect(ejectVolume).toHaveBeenCalledWith('root', '/')
    expect(onVolumeChange).not.toHaveBeenCalled()
    expect(menuSurface()).toBeTruthy()
  })

  it('a server row’s Disconnect drops the session, without navigating the pane', async () => {
    const onVolumeChange = vi.fn()
    await openWithRows(
      [
        {
          id: 'sftp-nas-local-22-test_user_1',
          name: 'Testnas',
          path: 'sftp://test_user_1@testnas.local:22/srv/data',
          category: 'network',
          fsType: 'sftp',
          isEjectable: false,
          connectionState: 'direct',
        },
      ],
      { onVolumeChange },
    )

    const button = document.querySelector('[data-menu-row] .eject-button') as HTMLButtonElement
    button.click()
    await tick()
    flushSync()

    expect(disconnectPlace).toHaveBeenCalledWith('sftp-nas-local-22-test_user_1')
    expect(onVolumeChange).not.toHaveBeenCalled()
    expect(menuSurface()).toBeTruthy()
  })

  // The status is words on the row's own line, and what to do about it is in the row's → submenu.
  it('a drive’s index status is words on its row, with its actions in the submenu', async () => {
    stubs.indexStatus = {
      volumeId: drive.id,
      enabled: true,
      freshness: 'failed',
      failure: null,
      scanCompletedAt: 1_750_000_000,
      scanDurationMs: 134_000,
      coalescedSignalsSinceSweep: 0,
      unreadableLocations: 0,
      unreadableRetried: false,
      unreadableSettled: true,
      nextSweepDueAt: null,
      liveWatch: true,
      holdsIndexStorage: false,
    }
    const onVolumeChange = vi.fn()
    await openWithRows([drive], { onVolumeChange })

    // The status fetch is async, so the words arrive a beat after the row.
    await vi.waitFor(() => {
      expect(document.querySelector('[data-drive-status="indexStopped"]')?.textContent?.trim()).toBe('Index stopped')
    })
    volumeRows()[0].dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true }))
    await tick()
    flushSync()
    await tick()
    await tick()

    const labels = submenuActionRows().map((row) => row.textContent?.trim())
    expect(labels).toContain('Rescan now')
    expect(labels).toContain('Forget this drive’s index')
    expect(onVolumeChange).not.toHaveBeenCalled()
    expect(switcherSurface()).toBeTruthy()
  })
})
