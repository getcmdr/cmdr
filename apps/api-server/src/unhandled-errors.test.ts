import { afterEach, describe, expect, it, vi } from 'vitest'
import { app } from './index'
import { createSqliteD1 } from './sqlite-d1-test-helper'

const adminToken = 'test-admin-token-secret'

/** A D1 error as production throws it: its `stack` holds the frames alone, without the message. */
function d1Error(message: string): Error {
  const error = new Error(message)
  error.stack = '    at D1DatabaseSessionAlwaysPrimary._sendOrThrow (cloudflare-internal:d1-api:191:19)'
  return error
}

describe('an exception a route lets through', () => {
  afterEach(() => {
    vi.restoreAllMocks()
  })

  // Regression anchor (2027-01-01): D1 refused ten dashboard queries, and the Workers log kept ten stacks
  // without a word of why, since it prints an error's `stack` only.
  it('answers a bare 500 and logs the route with the error’s own message', async () => {
    const log = vi.spyOn(console, 'error').mockImplementation(() => undefined)
    const { d1 } = createSqliteD1()
    vi.spyOn(d1, 'prepare').mockImplementation(() => {
      throw d1Error('D1_ERROR: D1 DB is overloaded.')
    })

    const res = await app.request(
      '/admin/downloads?range=7d',
      { headers: { Authorization: `Bearer ${adminToken}` } },
      { TELEMETRY_DB: d1, ADMIN_API_TOKEN: adminToken },
    )

    expect(res.status).toBe(500)
    expect(await res.text()).toBe('Internal Server Error')
    expect(log).toHaveBeenCalledWith(
      'GET /admin/downloads failed: Error: D1_ERROR: D1 DB is overloaded.',
      expect.any(Error),
    )
  })
})
