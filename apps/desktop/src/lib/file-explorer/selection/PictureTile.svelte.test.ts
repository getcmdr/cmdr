/**
 * `PictureTile`: what a tile shows for each thumbnail answer, and what a picture that won't load
 * learns. The backend decides whether a file may be read (`thumbnail_test.rs`); this pins that the
 * tile never asks for a picture it wasn't given a token for (#2157).
 */

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createRawSnippet, flushSync, mount, unmount } from 'svelte'
import type { ImageThumbnail } from '#lib/ipc/bindings.js'
import { expectNoA11yViolations } from '#lib/test-a11y.js'

const ipc = vi.hoisted(() => ({
  mint: vi.fn<(path: string) => Promise<ImageThumbnail>>(),
  drop: vi.fn<(tokens: string[]) => Promise<void>>(() => Promise.resolve()),
}))

vi.mock('#lib/tauri-commands/index.js', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  mediaIndexThumbnailToken: (path: string) => ipc.mint(path),
  mediaIndexDropThumbnailTokens: (tokens: string[]) => ipc.drop(tokens),
}))

const icons = vi.hoisted(() => ({
  prefetch: vi.fn<(iconIds: string[]) => Promise<void>>(() => Promise.resolve()),
}))

vi.mock('#lib/icon-cache.js', async (importOriginal) => {
  const { writable } = await import('svelte/store')
  return {
    ...(await importOriginal<Record<string, unknown>>()),
    getCachedIcon: (iconId: string) => (iconId === 'ext:heic' ? 'data:image/png;base64,heic' : undefined),
    iconCacheVersion: writable(0),
    prefetchIcons: (iconIds: string[]) => icons.prefetch(iconIds),
  }
})

import PictureTile from './PictureTile.svelte'

let mounted: Record<string, unknown> | null = null

function mountTile(thumbnail: ImageThumbnail | undefined): HTMLElement {
  const target = document.createElement('div')
  document.body.appendChild(target)
  mounted = mount(PictureTile, {
    target,
    props: {
      path: '/photos/IMG_0001.HEIC',
      thumbnail,
      iconSize: 32,
      fallback: createRawSnippet(() => ({ render: () => '<span class="nothing"></span>' })),
    },
  })
  flushSync()
  return target
}

const pictureOf = (target: HTMLElement) => target.querySelector<HTMLImageElement>('img.picture')

/** Plays the webview reporting that the picture didn't load. */
function failToLoad(target: HTMLElement): void {
  pictureOf(target)?.dispatchEvent(new Event('error'))
}

describe('PictureTile', () => {
  beforeEach(() => {
    ipc.mint.mockReset()
    ipc.drop.mockClear()
    icons.prefetch.mockClear()
  })

  afterEach(async () => {
    if (mounted) await unmount(mounted)
    mounted = null
    document.body.innerHTML = ''
  })

  it('loads a picture from its token', () => {
    const target = mountTile({ type: 'picture', token: 'tok1' })
    expect(pictureOf(target)?.getAttribute('src')).toMatch(/cmdr-media.*tok1$/)
    expect(target.querySelector('.cloud-badge')).toBeNull()
  })

  it('shows the type icon with the cloud badge for a photo that is only in the cloud', async () => {
    const target = mountTile({ type: 'onlineOnly' })
    expect(pictureOf(target)).toBeNull()
    expect(target.querySelector('.type-icon')?.getAttribute('src')).toBe('data:image/png;base64,heic')
    expect(target.querySelector('.cloud-badge')?.getAttribute('alt')).toBe('Online-only')
    expect(icons.prefetch).toHaveBeenCalledWith(['ext:heic'])
    await expectNoA11yViolations(target)
  })

  it('shows the fallback for a file with no picture, and until the answer is in', () => {
    for (const thumbnail of [{ type: 'noPicture' } as const, undefined]) {
      const target = mountTile(thumbnail)
      expect(target.querySelector('.nothing')).not.toBeNull()
      expect(target.querySelector('img')).toBeNull()
    }
  })

  it('shows the cloud badge once a provider freed the photo before its picture loaded', async () => {
    ipc.mint.mockResolvedValue({ type: 'onlineOnly' })
    const target = mountTile({ type: 'picture', token: 'tok1' })
    failToLoad(target)

    await vi.waitFor(() => {
      expect(target.querySelector('.cloud-badge')).not.toBeNull()
    })
    expect(pictureOf(target)).toBeNull()
    expect(ipc.mint).toHaveBeenCalledExactlyOnceWith('/photos/IMG_0001.HEIC')
    expect(ipc.drop, 'the token stays the owner’s to drop').not.toHaveBeenCalled()
  })

  /** A format the webview can't draw fails every time, so asking again and again would never end. */
  it('gives up on a picture whose bytes are here, and drops the token that told it', async () => {
    ipc.mint.mockResolvedValue({ type: 'picture', token: 'tok2' })
    const target = mountTile({ type: 'picture', token: 'tok1' })
    failToLoad(target)

    await vi.waitFor(() => {
      expect(target.querySelector('.nothing')).not.toBeNull()
    })
    expect(ipc.drop).toHaveBeenCalledExactlyOnceWith(['tok2'])
    expect(ipc.mint).toHaveBeenCalledTimes(1)
  })
})
