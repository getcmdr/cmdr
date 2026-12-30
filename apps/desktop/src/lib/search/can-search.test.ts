import { describe, expect, it, vi } from 'vitest'
import type { VolumeInfo } from '#lib/file-explorer/types.js'
import { canSearchVolume } from './can-search'

vi.mock('#lib/stores/volume-store.svelte.js', () => ({
  getVolumes: () =>
    [
      { id: 'root', name: 'Startup disk', path: '/', category: 'main_volume' },
      { id: 'mtp-0-5:65537', name: 'Test phone', path: 'mtp://0-5/65537', category: 'mobile_device', fsType: 'mtp' },
      { id: 'sftp-test', name: 'Testnas', path: 'sftp://u@testnas.local:22/', category: 'network', fsType: 'sftp' },
    ] as VolumeInfo[],
}))

describe('canSearchVolume', () => {
  it.each([
    ['root', true],
    ['mtp-0-5:65537', true],
    ['sftp-test', false],
    // Nothing to look up is no "no".
    ['', true],
  ])('%j: %s', (volumeId, expected) => {
    expect(canSearchVolume(volumeId)).toBe(expected)
  })
})
