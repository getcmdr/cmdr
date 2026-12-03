import { describe, it, expect, vi } from 'vitest'

vi.mock('#lib/intl/messages.svelte.js', () => ({
  tString: (key: string, params?: Record<string, unknown>) => (params ? `${key} ${JSON.stringify(params)}` : key),
}))

import { handleCompareOpenFailure } from './compare-open-failure'
import type { CompareError, ViewerError } from '#lib/tauri-commands/index.js'
import type { Logger } from '#lib/logging/logger.js'

function logger() {
  return { warn: vi.fn(), error: vi.fn(), info: vi.fn(), debug: vi.fn() }
}

function thrown(compareError: CompareError): Error {
  return Object.assign(new Error(compareError.kind), { compareError })
}

function run(compareError: CompareError) {
  const log = logger()
  const failure = handleCompareOpenFailure(log as unknown as Logger, 'Open', thrown(compareError))
  return { log, failure }
}

const side = (error: ViewerError, which: 'left' | 'right' = 'left'): CompareError => ({
  kind: 'side',
  side: which,
  error,
})

describe('a side that could not be opened', () => {
  it('reuses the viewer copy, prefixed with the left side', () => {
    const { failure, log } = run(side({ kind: 'notFound', path: '/test/a.txt' }))
    expect(failure).toEqual({
      message: 'compare.open.leftFile {"message":"viewer.error.notFound"}',
      canRetry: false,
      offersBytes: false,
      silent: false,
    })
    expect(log.warn).toHaveBeenCalled()
    expect(log.error).not.toHaveBeenCalled()
  })

  it('prefixes the right side too', () => {
    const { failure } = run(side({ kind: 'isDirectory' }, 'right'))
    expect(failure.message).toBe('compare.open.rightFile {"message":"viewer.error.isDirectory"}')
  })

  it('offers Retry where the viewer does', () => {
    expect(run(side({ kind: 'timedOut' })).failure.canRetry).toBe(true)
  })

  it('names the locked archive when an entry needs a password, and offers Retry', () => {
    const { failure } = run(side({ kind: 'needsPassword', container: 'archive', wrongAttempt: false }))
    expect(failure.message).toBe('compare.open.leftFile {"message":"compare.open.needsPassword"}')
    expect(failure.canRetry).toBe(true)
  })

  it('logs a defect at error', () => {
    const { log } = run(side({ kind: 'outOfRange' }))
    expect(log.error).toHaveBeenCalled()
  })
})

describe('compare-wide failures', () => {
  it('offers the byte compare for files too big for text, not Retry', () => {
    const { failure, log } = run({
      kind: 'tooLargeForText',
      side: 'left',
      size: 900_000_000,
      lines: null,
      maxBytes: 100_000_000,
      maxLines: 2_000_000,
    })
    expect(failure).toEqual({
      message: 'compare.open.tooLargeForText',
      canRetry: false,
      offersBytes: true,
      silent: false,
    })
    expect(log.warn).toHaveBeenCalled()
  })

  it('offers Retry for a timeout', () => {
    expect(run({ kind: 'timedOut' }).failure).toMatchObject({ message: 'viewer.error.timeout', canRetry: true })
  })

  it('offers Retry for a pull that stopped responding', () => {
    expect(run({ kind: 'stoppedResponding' }).failure).toMatchObject({
      message: 'viewer.error.stoppedResponding',
      canRetry: true,
    })
  })

  it('is silent for a cancel: the window is closing on purpose', () => {
    const { failure, log } = run({ kind: 'cancelled' })
    expect(failure.silent).toBe(true)
    expect(log.warn).toHaveBeenCalled()
  })

  it('treats a lost session as our own defect', () => {
    const { failure, log } = run({ kind: 'sessionNotFound', sessionId: 'session-1' })
    expect(failure).toMatchObject({ message: 'compare.open.generic', canRetry: true })
    expect(log.error).toHaveBeenCalled()
  })
})

describe('a failure that never reached the typed path', () => {
  it('reads as the generic copy and logs at error', () => {
    const log = logger()
    const failure = handleCompareOpenFailure(log as unknown as Logger, 'Open', new Error('IPC died'))
    expect(failure).toMatchObject({ message: 'compare.open.generic', canRetry: true, silent: false })
    expect(log.error).toHaveBeenCalled()
  })
})
