/** What the Path column of a result says, over a stubbed volume list. */
import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { VolumeInfo } from '#lib/file-explorer/types.js'
import { resultPathText } from './result-path-text'

const { volumes } = vi.hoisted(() => ({ volumes: [] as VolumeInfo[] }))
vi.mock('#lib/stores/volume-store.svelte.js', () => ({ getVolumes: () => volumes }))

function list(name: string, path: string, category: VolumeInfo['category'] = 'network'): void {
  volumes.push({ id: name, name, path, category } as VolumeInfo)
}

describe('resultPathText', () => {
  beforeEach(() => {
    volumes.length = 0
  })

  it('shows a local path as it is, the home shorthand and the root included', () => {
    for (const path of ['/Users/test_user_10/code', '~/projects', '~', '/', '']) {
      expect(resultPathText(path)).toBe(path)
    }
  })

  it('starts a path on a server or a phone with its volume’s name', () => {
    list('Test NAS', 'sftp://test_user_1@testnas.local:22/')
    list('Test cloud', 'webdav://test_user_1@testdav.local:443/remote.php/dav')
    list('Test phone', 'mtp://0-5/65537', 'mobile_device')
    list('Test tablet', 'adb://R58M12345', 'mobile_device')

    expect(resultPathText('sftp://test_user_1@testnas.local:22/srv/docs')).toBe('Test NAS/srv/docs')
    expect(resultPathText('webdav://test_user_1@testdav.local:443/remote.php/dav/a/b')).toBe('Test cloud/a/b')
    expect(resultPathText('mtp://0-5/65537/DCIM/Camera')).toBe('Test phone/DCIM/Camera')
    expect(resultPathText('adb://R58M12345/sdcard')).toBe('Test tablet/sdcard')
  })

  it('names the volume alone at its root, with or without the root’s slash', () => {
    list('Test NAS', 'sftp://test_user_1@testnas.local:22/')

    expect(resultPathText('sftp://test_user_1@testnas.local:22/')).toBe('Test NAS')
    // How a row at the server's own root spells its parent (`home_relative_parent`).
    expect(resultPathText('sftp://test_user_1@testnas.local:22')).toBe('Test NAS')
  })

  it('takes the deepest root, never a favorite or a sibling', () => {
    list('Account', 's3://test_key@s3.test:443/')
    list('Photos', 's3://test_key@s3.test:443/photos')
    list('Album', 's3://test_key@s3.test:443/photos/album', 'favorite')

    expect(resultPathText('s3://test_key@s3.test:443/photos/album')).toBe('Photos/album')
    expect(resultPathText('s3://test_key@s3.test:443/photos-1')).toBe('Account/photos-1')
  })

  it('falls back to the address, without an account’s key id, once the volume has left the list', () => {
    expect(resultPathText('sftp://test_user_1@testnas.local:22/srv')).toBe('sftp://test_user_1@testnas.local:22/srv')
    expect(resultPathText('mtp://0-5/65537/DCIM')).toBe('mtp://0-5/65537/DCIM')
    expect(resultPathText('s3://test_key@s3.test:443/photos')).toBe('s3://s3.test:443/photos')
  })

  it('leaves out the pick that tells two same-named folders apart', () => {
    list('Test phone', 'mtp://0-5/65537', 'mobile_device')
    expect(resultPathText('mtp://0-5/65537/\u00004242/DCIM/Camera')).toBe('Test phone/DCIM/Camera')
  })
})
