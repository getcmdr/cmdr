import { describe, it, expect, vi } from 'vitest'

const { resolvePathVolume } = vi.hoisted(() => ({ resolvePathVolume: vi.fn() }))
vi.mock('#lib/tauri-commands/index.js', () => ({ resolvePathVolume }))

import { createListingFallback } from './listing-fallback'

describe('navigateToFallback', () => {
  it('lands in place when asking which volume holds the fallback breaks down', async () => {
    resolvePathVolume.mockRejectedValue(new Error('the bridge is gone'))
    const setCurrentPath = vi.fn()
    const onVolumeChange = vi.fn()
    const load = vi.fn()
    const fallback = createListingFallback({ getVolumeId: () => 'usb', setCurrentPath, onVolumeChange }, load)

    fallback.navigateToFallback('/Volumes/USB')

    await vi.waitFor(() => {
      expect(load).toHaveBeenCalledWith('/Volumes/USB')
    })
    expect(setCurrentPath).toHaveBeenCalledWith('/Volumes/USB')
    expect(onVolumeChange).not.toHaveBeenCalled()
  })
})
