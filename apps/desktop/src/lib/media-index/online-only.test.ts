import { describe, expect, it } from 'vitest'
import { tString } from '#lib/intl/messages.svelte.js'
import { onlineOnlyLine, someIndexedLine } from './online-only'

describe('the line for photos only in the cloud', () => {
  it('counts them, in the singular too', () => {
    expect(onlineOnlyLine(1_204, tString)).toBe('1,204 photos are only in the cloud, so they aren’t indexed.')
    expect(onlineOnlyLine(1, tString)).toBe('1 photo is only in the cloud, so it isn’t indexed.')
  })

  it('stays out of the way with none, and while nobody knows yet', () => {
    for (const count of [0, null, undefined]) expect(onlineOnlyLine(count, tString)).toBeNull()
  })

  it('follows how far indexing got as a sentence of its own', () => {
    const cloud = onlineOnlyLine(1, tString) ?? ''
    expect(someIndexedLine(0, 1, cloud, tString)).toBe(`0 of 1 image indexed. ${cloud}`)
  })
})
