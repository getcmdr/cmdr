import { describe, expect, it, vi } from 'vitest'
import type { VolumeInfo } from '#lib/file-explorer/types.js'
import { namedPlaces, placeOf } from './place-names'

vi.mock('#lib/stores/volume-store.svelte.js', () => ({
  getVolumes: () =>
    [
      { name: 'Startup disk', path: '/', category: 'main_volume' },
      { name: 'Test phone', path: 'mtp://0-5/65537', category: 'mobile_device' },
      { name: 'Burst', path: 'mtp://0-5/65537/DCIM/Burst', category: 'favorite' },
    ] as VolumeInfo[],
}))

describe('the names of servers and phones', () => {
  it('takes the listed ones, and no disk or favorite', () => {
    expect(namedPlaces(['/a', '~', 'mtp://0-5/65537/DCIM'])).toEqual([{ root: 'mtp://0-5/65537', name: 'Test phone' }])
  })

  it.each([
    ['mtp://0-9/65537/DCIM', 'mtp://0-9/65537', 'MTP device'],
    ['adb://12345678/sdcard', 'adb://12345678', 'Android phone'],
    ['sftp://test@user@testnas.local:22/srv', 'sftp://test@user@testnas.local:22', 'testnas.local'],
    ['nfs://testnas.local:2049/data/x', 'nfs://testnas.local:2049', 'testnas.local'],
  ])('%s, which the list left out, gets a name without its address', (path, root, name) => {
    const added = namedPlaces([path, path]).slice(1)
    expect(added).toHaveLength(1)
    expect(added[0].root.replace(/\/$/, '')).toBe(root)
    expect(added[0].name).toBe(name)
  })

  it('the deepest root wins', () => {
    const places = [
      { root: 's3://test_key@s3.test:443/photos', name: 'photos' },
      { root: 's3://test_key@s3.test:443/', name: 'Test account' },
    ]
    expect(placeOf('s3://test_key@s3.test:443/photos/x', places)?.name).toBe('photos')
    expect(placeOf('s3://test_key@s3.test:443/photos-1', places)?.name).toBe('Test account')
    expect(placeOf('/photos', places)).toBeNull()
  })
})
