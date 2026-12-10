import { describe, expect, it } from 'vitest'
import { getUserFriendlyMessage } from './transfer-error-messages'
import type { WriteOperationError } from '#lib/file-explorer/types.js'

// The engine sends a path in the app path's wire spelling: a Linux name that isn't UTF-8
// arrives with its byte escape (U+10FEE9 for 0xE9), and the person reads U+FFFD.
describe('getUserFriendlyMessage with an escaped name', () => {
  it('shows an escaped byte in an error path as U+FFFD', () => {
    const error: WriteOperationError = { type: 'file_in_use', path: '/share/caf\u{10FEE9}/report.pdf' }
    const result = getUserFriendlyMessage(error)

    expect(result.message).toContain('/share/caf�/report.pdf')
    expect(result.message).not.toContain('\u{10FEE9}')
  })
})
