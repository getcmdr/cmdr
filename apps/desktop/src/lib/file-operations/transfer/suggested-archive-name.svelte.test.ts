/** `SuggestedArchiveName` beside a destination box, without the dialog around them. */

import { describe, it, expect, vi, beforeEach } from 'vitest'
import { flushSync } from 'svelte'

const freeArchivePath = vi.hoisted(() => vi.fn<(ask: { path: string; volumeId: string }) => Promise<string | null>>())
vi.mock('#lib/tauri-commands/index.js', () => ({
  freeArchivePath: (path: string, volumeId: string) => freeArchivePath({ path, volumeId }),
  editedDestination: (_prefill: string, edited: string) => Promise.resolve(edited),
}))

import { DestinationBox } from './destination-box.svelte'
import { SuggestedArchiveName } from './suggested-archive-name.svelte'

function setup(): { box: DestinationBox; name: SuggestedArchiveName; end: () => void } {
  let made: { box: DestinationBox; name: SuggestedArchiveName } | undefined
  const end = $effect.root(() => {
    const box = new DestinationBox('', [])
    made = { box, name: new SuggestedArchiveName(box, () => undefined) }
  })
  flushSync()
  if (!made) throw new Error('not made')
  return { ...made, end }
}

beforeEach(() => {
  freeArchivePath.mockReset()
})

describe('SuggestedArchiveName', () => {
  it('drops the answer for a destination that has changed since', async () => {
    const answers = new Map<string, (path: string) => void>()
    freeArchivePath.mockImplementation(({ volumeId }) => new Promise((resolve) => answers.set(volumeId, resolve)))
    const { box, name, end } = setup()
    name.suggest('/one/w.zip', 'root')
    name.suggest('/w.zip', 'phone')

    answers.get('phone')?.('/w (1).zip')
    answers.get('root')?.('/one/w (7).zip')
    await name.whenSettled()
    await Promise.resolve()

    expect(box.text).toBe('/w (1).zip')
    end()
  })

  it('knows the plain name until someone types', async () => {
    freeArchivePath.mockResolvedValue('/one/w (1).zip')
    const { box, name, end } = setup()
    name.suggest('/one/w.zip', 'root')
    await name.whenSettled()
    expect(name.plain).toBe('/one/w.zip')

    box.text = '/one/mine.zip'
    flushSync()
    box.text = '/one/w (1).zip'
    flushSync()

    expect(name.plain).toBeNull()
    end()
  })
})
