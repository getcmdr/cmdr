import { beforeEach, describe, expect, it, vi } from 'vitest'

const { open } = vi.hoisted(() => ({ open: vi.fn(() => Promise.resolve('opened')) }))
vi.mock('./default-app-open', () => ({ openWithDefaultAppOrExplain: open }))

import { openDiskImageInApp } from './open-disk-image-in-app'

beforeEach(() => {
  open.mockClear()
})

describe('openDiskImageInApp', () => {
  it('opens the image itself, however deep inside it the pane is', async () => {
    for (const path of ['/dir/test.dmg', '/dir/test.dmg/Folder/deep']) {
      await openDiskImageInApp('root', path)
      expect(open).toHaveBeenLastCalledWith('root', { path: '/dir/test.dmg', name: 'test.dmg', isDirectory: false })
    }
  })

  it('opens the inner of two images, the one that was read', async () => {
    await openDiskImageInApp('root', '/dir/outer.dmg/inner.dmg')
    expect(open).toHaveBeenCalledWith('root', expect.objectContaining({ path: '/dir/outer.dmg/inner.dmg' }))
  })

  it('opens a disc image too', async () => {
    await openDiskImageInApp('root', '/dir/test.iso/Folder')
    expect(open).toHaveBeenCalledWith('root', { path: '/dir/test.iso', name: 'test.iso', isDirectory: false })
  })

  it('does nothing outside one', async () => {
    await openDiskImageInApp('root', '/dir/test.zip')
    expect(open).not.toHaveBeenCalled()
  })
})
