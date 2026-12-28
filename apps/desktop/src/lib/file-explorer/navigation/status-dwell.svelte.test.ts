/** The button's timing, on fake timers: words after a second, and never for less than three. */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushSync } from 'svelte'
import { WORDS_AFTER_MS, WORDS_STAY_MS, createStatusDwell, type ShownStatus } from './status-dwell.svelte'
import type { DriveStatus, DriveStatusState } from './drive-status'

function status(state: DriveStatusState, words: string | null): DriveStatus {
  return {
    state,
    words,
    glyph: 'info',
    tone: 'quiet',
    tooltip: '',
    spokenState: state,
    spokenName: state,
    menu: [],
    opensOn: { fact: 'index', action: null },
  }
}

const fine = status('fine', null)
const clock = status('indexOutdated', null)
const reconnecting = status('reconnecting', 'Reconnecting…')
const stopped = status('indexStopped', 'Index stopped')

describe('createStatusDwell', () => {
  let live = $state.raw<{ volumeId: string; status: DriveStatus } | null>(null)
  let dispose: (() => void) | undefined
  let dwell!: { readonly shown: ShownStatus | null }

  function start(first: DriveStatus): void {
    live = { volumeId: 'a', status: first }
    dispose = $effect.root(() => {
      dwell = createStatusDwell(() => live)
    })
    flushSync()
  }
  function become(next: DriveStatus, volumeId = 'a'): void {
    live = { volumeId, status: next }
    flushSync()
  }
  function pass(ms: number): void {
    vi.advanceTimersByTime(ms)
    flushSync()
  }
  const shown = () => dwell.shown && [dwell.shown.status.state, dwell.shown.words]

  beforeEach(() => {
    vi.useFakeTimers()
  })
  afterEach(() => {
    dispose?.()
    vi.useRealTimers()
  })

  it('shows a drive’s first state as a glyph at once, and its words a second later', () => {
    start(stopped)
    expect(shown()).toEqual(['indexStopped', null])
    pass(WORDS_AFTER_MS - 1)
    expect(shown()).toEqual(['indexStopped', null])
    pass(1)
    expect(shown()).toEqual(['indexStopped', 'Index stopped'])
  })

  it('changes nothing for a state that’s over within a second', () => {
    start(fine)
    become(reconnecting)
    expect(shown()).toEqual(['fine', null])
    pass(WORDS_AFTER_MS - 1)
    become(fine)
    pass(WORDS_AFTER_MS)
    expect(shown()).toEqual(['fine', null])
  })

  it('keeps words up for three seconds, even when their state is over', () => {
    start(fine)
    become(reconnecting)
    pass(WORDS_AFTER_MS)
    expect(shown()).toEqual(['reconnecting', 'Reconnecting…'])
    pass(500)
    become(fine)
    pass(WORDS_STAY_MS - 501)
    expect(shown()).toEqual(['reconnecting', 'Reconnecting…'])
    pass(1)
    expect(shown()).toEqual(['fine', null])
  })

  it('lets words that have been up long enough go at once', () => {
    start(fine)
    become(reconnecting)
    pass(WORDS_AFTER_MS + WORDS_STAY_MS)
    become(fine)
    expect(shown()).toEqual(['fine', null])
  })

  it('makes the next words wait out both: their own second, and the last ones’ three', () => {
    start(fine)
    become(reconnecting)
    pass(WORDS_AFTER_MS)
    become(stopped)
    pass(WORDS_STAY_MS - 1)
    expect(shown()).toEqual(['reconnecting', 'Reconnecting…'])
    pass(1)
    expect(shown()).toEqual(['indexStopped', 'Index stopped'])
  })

  it('shows a glyph-only state at once', () => {
    start(fine)
    become(clock)
    expect(shown()).toEqual(['indexOutdated', null])
  })

  it('shows the clock of an index that’s long outdated at once, and its words a second later', () => {
    start(fine)
    become({ ...status('indexOutdated', 'Index outdated'), tone: 'outdated' })
    expect(shown()).toEqual(['indexOutdated', null])
    pass(WORDS_AFTER_MS)
    expect(shown()).toEqual(['indexOutdated', 'Index outdated'])
  })

  it('isn’t held back by a state that keeps ticking', () => {
    start(fine)
    for (let i = 0; i < 4; i++) {
      become({ ...reconnecting })
      pass(WORDS_AFTER_MS / 4)
    }
    expect(shown()).toEqual(['reconnecting', 'Reconnecting…'])
  })

  it('takes nothing along to another drive', () => {
    start(fine)
    become(reconnecting)
    pass(WORDS_AFTER_MS)
    become(fine, 'b')
    expect(shown()).toEqual(['fine', null])
    pass(WORDS_STAY_MS)
    expect(shown()).toEqual(['fine', null])
  })

  it('goes away with the drive', () => {
    start(reconnecting)
    live = null
    flushSync()
    pass(WORDS_AFTER_MS)
    expect(dwell.shown).toBeNull()
  })
})
