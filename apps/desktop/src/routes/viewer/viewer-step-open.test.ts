/** The view a step opens its file in, and what happens to an open a newer step overtook. */
import { describe, expect, it, vi } from 'vitest'

import type { ViewerOpenResult } from '#lib/ipc/bindings.js'
import { openStepped } from './viewer-step-open'
import type { PickedMode } from './viewer-view-mode'

function setup(kind: ViewerOpenResult['kind'], picked: PickedMode | null) {
  let opens = 0
  const request = vi.fn((_path: string, asText: boolean) => {
    opens += 1
    const session = asText ? 'as-text' : 'natural'
    return Promise.resolve({ kind: asText ? 'text' : kind, sessionId: session } as ViewerOpenResult)
  })
  const close = vi.fn()
  const deps = { picked, request, opens: () => opens, close }
  const overtake = () => {
    opens += 1
  }
  return { deps, request, close, overtake }
}

describe('openStepped', () => {
  it('shows a file its natural way when nothing was picked', async () => {
    const { deps, request } = setup('image', null)

    await expect(openStepped('/b.jpg', deps)).resolves.toMatchObject({ view: null, naturalKind: null })
    expect(request).toHaveBeenCalledExactlyOnceWith('/b.jpg', false, 'step')
  })

  it('keeps Hex over any file, with one open', async () => {
    const { deps, request } = setup('image', 'hex')

    await expect(openStepped('/b.jpg', deps)).resolves.toMatchObject({ view: 'hex', naturalKind: null })
    expect(request).toHaveBeenCalledOnce()
  })

  it('opens a picture as text when text was picked, remembers it is a picture, and lets the first session go', async () => {
    const { deps, close } = setup('image', 'text')

    const opened = await openStepped('/b.jpg', deps)

    expect(opened).toMatchObject({ result: { sessionId: 'as-text' }, view: null, naturalKind: 'image' })
    expect(close).toHaveBeenCalledExactlyOnceWith('natural')
  })

  it('leaves the second open out once a newer step overtook it, which it would abandon', async () => {
    const { deps, request, close, overtake } = setup('image', 'text')

    const opening = openStepped('/b.jpg', deps)
    overtake()

    await expect(opening).resolves.toMatchObject({ result: { sessionId: 'natural' } })
    expect(request).toHaveBeenCalledOnce()
    expect(close).not.toHaveBeenCalled()
  })
})
