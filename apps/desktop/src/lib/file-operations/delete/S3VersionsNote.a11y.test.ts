/**
 * Tier 3 a11y tests for `S3VersionsNote.svelte`: the delete dialog's status line
 * for an S3 bucket that keeps (or once kept) versions, in each state it renders.
 */

import { beforeEach, describe, expect, it, vi } from 'vitest'
import { flushSync, mount, tick } from 'svelte'
import type { S3BucketVersioning } from '#lib/tauri-commands/index.js'
import { expectNoA11yViolations } from '#lib/test-a11y.js'

const { getS3BucketVersioning } = vi.hoisted(() => ({
  getS3BucketVersioning: vi.fn<(volumeId: string, path: string) => Promise<S3BucketVersioning | null>>(),
}))
vi.mock('#lib/tauri-commands/index.js', () => ({ getS3BucketVersioning }))

import S3VersionsNote from './S3VersionsNote.svelte'

async function render(answer: S3BucketVersioning | null): Promise<HTMLElement> {
  getS3BucketVersioning.mockResolvedValue(answer)
  const target = document.createElement('div')
  document.body.appendChild(target)
  mount(S3VersionsNote, {
    target,
    props: { sourceVolumeId: 's3-bucket', samplePath: 's3://key@testnas.local:443/photos/a.jpg' },
  })
  flushSync()
  await tick()
  await Promise.resolve()
  await Promise.resolve()
  flushSync()
  return target
}

const note = (target: HTMLElement) => target.querySelector('[data-test="delete-s3-versions-note"]')

beforeEach(() => {
  document.body.innerHTML = ''
  getS3BucketVersioning.mockReset()
})

describe('S3VersionsNote a11y', () => {
  it('versioning enabled has no a11y violations', async () => {
    const target = await render('enabled')
    expect(note(target)).not.toBeNull()
    await expectNoA11yViolations(target)
  })

  it('versioning suspended has no a11y violations', async () => {
    const target = await render('suspended')
    expect(note(target)).not.toBeNull()
    await expectNoA11yViolations(target)
  })

  it('nothing shown has no a11y violations', async () => {
    const target = await render('off')
    expect(note(target)).toBeNull()
    await expectNoA11yViolations(target)
  })
})
