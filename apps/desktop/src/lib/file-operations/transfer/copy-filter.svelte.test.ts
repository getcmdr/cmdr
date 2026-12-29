import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { COPY_FILTER_DEBOUNCE_MS, createCopyFilter, type CopyFilter } from './copy-filter.svelte'

describe('createCopyFilter', () => {
  const mode = $state({ applies: true })
  let filter: CopyFilter
  let destroyRoot: () => void

  beforeEach(() => {
    vi.useFakeTimers()
    mode.applies = true
    destroyRoot = $effect.root(() => {
      filter = createCopyFilter({ getApplies: () => mode.applies })
    })
  })
  afterEach(() => {
    destroyRoot()
    vi.useRealTimers()
  })

  it('says at once what is typed, and applies it once the typing rests', () => {
    filter.text = '*.jpg'
    expect(filter.latest).toEqual({ include: ['*.jpg'], exclude: [] })
    expect(filter.applied).toBeNull()
    vi.advanceTimersByTime(COPY_FILTER_DEBOUNCE_MS - 1)
    filter.text = '*.jpg, !*.tmp'
    vi.advanceTimersByTime(COPY_FILTER_DEBOUNCE_MS - 1)
    expect(filter.applied).toBeNull()
    vi.advanceTimersByTime(1)
    expect(filter.applied).toEqual({ include: ['*.jpg'], exclude: ['*.tmp'] })
  })

  it('applies it now for a confirm, and leaves no timer behind', () => {
    filter.text = '!*.tmp'
    filter.settle()
    expect(filter.applied).toEqual({ include: [], exclude: ['*.tmp'] })
    expect(vi.getTimerCount()).toBe(0)
    filter.text = '*.png'
    filter.cancel()
    expect(vi.getTimerCount()).toBe(0)
  })

  it('takes a text of separators alone for no filter', () => {
    filter.text = ' , ! ,'
    filter.settle()
    expect(filter.latest).toBeNull()
    expect(filter.applied).toBeNull()
  })

  it('is off at once where it does not apply, and keeps its text', () => {
    filter.text = '*.jpg'
    filter.settle()
    mode.applies = false
    expect(filter.latest).toBeNull()
    expect(filter.applied).toBeNull()
    mode.applies = true
    expect(filter.text).toBe('*.jpg')
    expect(filter.applied).toEqual({ include: ['*.jpg'], exclude: [] })
  })
})
