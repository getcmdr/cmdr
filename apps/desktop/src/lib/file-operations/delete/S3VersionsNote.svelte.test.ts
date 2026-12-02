/**
 * Component tests for `S3VersionsNote.svelte`: the delete dialog's line for an
 * S3 bucket that keeps versions, shown once the answer is in, and nothing on any
 * other answer.
 */

import { beforeEach, describe, expect, it, vi } from 'vitest'
import { flushSync, mount, tick, type ComponentProps } from 'svelte'
import type { S3BucketVersioning } from '#lib/tauri-commands/index.js'

const { getS3BucketVersioning } = vi.hoisted(() => ({
  getS3BucketVersioning: vi.fn<(volumeId: string, path: string) => Promise<S3BucketVersioning | null>>(),
}))
vi.mock('#lib/tauri-commands/index.js', () => ({ getS3BucketVersioning }))

import S3VersionsNote from './S3VersionsNote.svelte'

let target: HTMLElement
async function render(props: ComponentProps<typeof S3VersionsNote>) {
  target = document.createElement('div')
  document.body.appendChild(target)
  mount(S3VersionsNote, { target, props })
  flushSync()
  await tick()
  await Promise.resolve()
  await Promise.resolve()
  flushSync()
}

const note = () => target.querySelector('[data-test="delete-s3-versions-note"]')

beforeEach(() => {
  document.body.innerHTML = ''
  getS3BucketVersioning.mockReset()
})

describe('S3VersionsNote', () => {
  it('says the deleted files stay billed when the bucket keeps versions', async () => {
    getS3BucketVersioning.mockResolvedValue('enabled')
    await render({ sourceVolumeId: 's3-bucket', samplePath: 's3://key@host:443/photos/a.jpg' })
    expect(getS3BucketVersioning).toHaveBeenCalledWith('s3-bucket', 's3://key@host:443/photos/a.jpg')
    expect(note()?.textContent).toContain(
      'This bucket keeps versions, so the deleted files stay stored (and billed) as older versions',
    )
    expect(note()?.getAttribute('role')).toBe('status')
  })

  it('words a suspended bucket as "can stay"', async () => {
    getS3BucketVersioning.mockResolvedValue('suspended')
    await render({ sourceVolumeId: 's3-bucket', samplePath: 's3://key@host:443/photos/a.jpg' })
    expect(note()?.textContent).toContain('This bucket kept versions before')
  })

  it.each([['off' as const], [null]])('renders nothing for %s', async (answer) => {
    getS3BucketVersioning.mockResolvedValue(answer)
    await render({ sourceVolumeId: 'root', samplePath: '/Users/test_user_1/a.txt' })
    expect(note()).toBeNull()
  })

  it('stays quiet when the backend call fails', async () => {
    getS3BucketVersioning.mockRejectedValue(new Error('no such command'))
    await render({ sourceVolumeId: 's3-bucket', samplePath: 's3://key@host:443/photos/a.jpg' })
    expect(note()).toBeNull()
  })

  it('doesn’t ask without a path', async () => {
    await render({ sourceVolumeId: 's3-bucket', samplePath: undefined })
    expect(getS3BucketVersioning).not.toHaveBeenCalled()
  })
})
