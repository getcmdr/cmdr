import { describe, it, expect, vi } from 'vitest'

const { getDefaultVolumeId } = vi.hoisted(() => ({ getDefaultVolumeId: vi.fn() }))
vi.mock('#lib/tauri-commands/index.js', () => ({ getDefaultVolumeId, DEFAULT_VOLUME_ID: 'root' }))

import { homeVolumeId } from './home-volume'

describe('homeVolumeId', () => {
  it('answers what the backend says', async () => {
    getDefaultVolumeId.mockResolvedValueOnce('system')
    expect(await homeVolumeId()).toBe('system')
  })

  it('answers the main volume when asking breaks down: a pane has to land somewhere', async () => {
    getDefaultVolumeId.mockRejectedValueOnce(new Error('the bridge is gone'))
    expect(await homeVolumeId()).toBe('root')
  })
})
