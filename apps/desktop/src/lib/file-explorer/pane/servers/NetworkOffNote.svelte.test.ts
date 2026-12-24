/**
 * The Servers list's "networking is off" line: it shows on the Servers list only, only with
 * networking off, and its link deep-links to the "Enable networking" switch in Settings.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'
import { mount, flushSync } from 'svelte'
import NetworkOffNote from './NetworkOffNote.svelte'
import type { VolumeKind } from '../volume/volume-capabilities'

const { stubs } = vi.hoisted(() => ({
  stubs: {
    networkEnabled: false,
    openSettingsWindow: vi.fn((..._args: unknown[]) => Promise.resolve()),
  },
}))

vi.mock('#lib/settings/reactive-settings.svelte.js', () => ({ getNetworkEnabled: () => stubs.networkEnabled }))
vi.mock('#lib/settings/settings-window.js', () => ({
  openSettingsWindow: stubs.openSettingsWindow,
  settingAnchorId: (id: string) => `setting-${id}`,
}))

function render(kind: VolumeKind = 'network'): HTMLDivElement {
  const target = document.createElement('div')
  document.body.appendChild(target)
  mount(NetworkOffNote, { target, props: { kind } })
  return target
}

describe('NetworkOffNote', () => {
  beforeEach(() => {
    document.body.innerHTML = ''
    vi.clearAllMocks()
    stubs.networkEnabled = false
  })

  it('says networking is off on the Servers list, with the way to turn it on', () => {
    const note = render().querySelector('[data-network-off-note]')
    expect(note?.textContent).toContain('Networking is off')
    expect(note?.querySelector('button')?.textContent).toContain('Settings')
  })

  it('stays on one row in a narrow pane', () => {
    expect(render().querySelector('[data-pane-note] > .one-line > [data-network-off-note]')).not.toBeNull()
  })

  it('stays away with networking on', () => {
    stubs.networkEnabled = true
    expect(render().querySelector('[data-network-off-note]')).toBeNull()
  })

  it('stays away on any other kind of pane', () => {
    expect(render('share-list').querySelector('[data-network-off-note]')).toBeNull()
    expect(render('local').querySelector('[data-network-off-note]')).toBeNull()
  })

  it('opens Settings at the "Enable networking" switch', () => {
    const button = render().querySelector<HTMLButtonElement>('[data-network-off-note] button')
    button?.click()
    flushSync()
    expect(stubs.openSettingsWindow).toHaveBeenCalledWith(
      'servers-network-off-note',
      ['File systems', 'SMB/Network shares'],
      'setting-network.enabled',
    )
  })
})
