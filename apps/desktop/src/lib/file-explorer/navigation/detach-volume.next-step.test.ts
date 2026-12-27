/** What a refused eject leaves on screen, and for how long (#2525). */

import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { EjectError, VolumeHolder } from '#lib/ipc/bindings.js'
import { clearAllToasts, getToasts } from '#lib/ui/toast/index.js'
import { EjectFailure } from './eject-error'
import { ejectAndSay } from './detach-volume'

const ejectVolume = vi.hoisted(() => vi.fn())
vi.mock('#lib/tauri-commands/index.js', () => ({ ejectVolume, ejectAllOnDisk: vi.fn() }))

const eject = () => ejectAndSay({ volumeId: 'usb', volumeName: 'TestStick', shownRoot: null })
const held = (kind: VolumeHolder['kind']): EjectError => ({
  type: 'unmountRefused',
  detail: '',
  holders: { type: 'complete', named: [{ kind, name: 'Terminal', pid: 1, bundleId: null }] },
})

beforeEach(() => {
  clearAllToasts()
  ejectVolume.mockReset()
})

describe('a refused eject', () => {
  it.each<[string, EjectError, number]>([
    ['names an app to close', held('app'), 15_000],
    ['names an image to eject first', held('diskImage'), 15_000],
    ['needs an administrator', { type: 'needsAdministrator', detail: '' }, 15_000],
    ['only asks to wait for the OS', held('system'), 4000],
    ['only asks to wait for Cmdr', { type: 'busy' }, 4000],
  ])('that %s stays as long as its words need', async (_what, error, timeoutMs) => {
    ejectVolume.mockRejectedValue(new EjectFailure(error))
    await eject()
    expect(getToasts()).toMatchObject([{ level: 'error', timeoutMs }])
  })

  it('goes away once a second try works', async () => {
    ejectVolume.mockRejectedValueOnce(new EjectFailure(held('app'))).mockResolvedValueOnce('ejected')
    await eject()
    expect(getToasts()).toHaveLength(1)
    await eject()
    expect(getToasts()).toEqual([])
  })

  it('refused twice shows once', async () => {
    ejectVolume.mockRejectedValue(new EjectFailure(held('app')))
    await eject()
    await eject()
    expect(getToasts()).toHaveLength(1)
  })
})
