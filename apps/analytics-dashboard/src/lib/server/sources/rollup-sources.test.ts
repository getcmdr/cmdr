/** The two sources the nightly rollup feeds: active installs and feature usage. */
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { fetchActiveInstallsData } from './active-installs.js'
import { fetchFeatureUsagePeriods } from './feature-usage.js'

const env = { LICENSE_SERVER_ADMIN_TOKEN: 'test-admin-token' }
const rollup = { through: '2026-08-01', computedAt: '2026-08-02T03:45:00.000Z', stale: false }

const activeInstalls = {
  days: [{ date: '2026-08-01', dau: 3, newInstalls: 1, appHours: 7.5, wau: 4, mau: 6, byVersion: { '0.61.0': 3 } }],
  windows: [{ days: 7, since: '2026-07-26', until: '2026-08-01', installs: 4, byVersion: { '0.61.0': 3 } }],
}
const window = { range: '7d', since: '', until: '', activeInstalls: 10, features: [] }
const featureUsage = { current: window, previous: { ...window, activeInstalls: 8 } }

function stubAnswer(status: number, body: unknown) {
  const fetchMock = vi.fn().mockImplementation(() => Promise.resolve(new Response(JSON.stringify(body), { status })))
  vi.stubGlobal('fetch', fetchMock)
  return fetchMock
}

const sources = [
  {
    name: 'Active installs',
    path: 'active-installs',
    data: activeInstalls,
    fetchSource: () => fetchActiveInstallsData(env),
  },
  {
    name: 'Feature usage',
    path: 'feature-usage-7d',
    data: featureUsage,
    fetchSource: () => fetchFeatureUsagePeriods(env, { range: '7d', end: null }),
  },
]

describe.each(sources)('$name from the nightly rollup', ({ name, path, data, fetchSource }) => {
  beforeEach(() => {
    vi.restoreAllMocks()
  })

  it('passes the stored answer through, with its freshness', async () => {
    const fetchMock = stubAnswer(200, { ...rollup, data })
    expect(await fetchSource()).toEqual({ ok: true, data: { ...data, rollup } })
    expect(fetchMock.mock.calls[0][0]).toBe(`https://api.getcmdr.com/admin/usage-rollup/${path}`)
  })

  it('asks every time, so a new night or a stale flag shows at once', async () => {
    const fetchMock = stubAnswer(200, { ...rollup, data })
    await fetchSource()
    stubAnswer(200, { ...rollup, stale: true, data })
    const second = await fetchSource()
    expect(fetchMock).toHaveBeenCalledTimes(1)
    expect(second).toMatchObject({ ok: true, data: { rollup: { stale: true } } })
  })

  it('reads a 404 (no run yet, or an older Worker) as null, not an error', async () => {
    stubAnswer(404, 'Not Found')
    expect(await fetchSource()).toEqual({ ok: true, data: null })
  })

  it('reports any other failure as an error', async () => {
    stubAnswer(500, 'boom')
    const result = await fetchSource()
    expect(result.ok ? '' : result.error).toContain(name)
  })
})
