/** The switcher when the volume list couldn't be loaded at all: it says so, and offers to ask again. */

import { describe, it, expect, afterEach } from 'vitest'
import { tick, flushSync } from 'svelte'
import { mountBreadcrumb, requestVolumeRefresh, stubs } from './test-volume-breadcrumb-harness'

describe('the switcher without a volume list', () => {
  afterEach(() => {
    stubs.volumes = null
    stubs.listMissing = false
    document.body.innerHTML = ''
  })

  it('says the volumes couldn’t load, with the retry beside it', async () => {
    stubs.volumes = []
    stubs.listMissing = true
    const { instance } = mountBreadcrumb({ volumeId: 'root', currentPath: '/' })
    instance.openVolumeChooser()
    await tick()
    flushSync()

    expect(document.querySelector('.timeout-warning-text')?.textContent).toBe('Couldn’t load your volumes')
    document.querySelector<HTMLButtonElement>('.timeout-retry-button')?.click()
    expect(requestVolumeRefresh).toHaveBeenCalledOnce()
  })
})
