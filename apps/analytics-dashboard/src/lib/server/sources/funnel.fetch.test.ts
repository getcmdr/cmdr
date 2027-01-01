import { describe, it, expect, vi, beforeEach } from 'vitest'
import { fetchFunnelData } from './funnel.js'
import { clearMemoryCache } from '../cache.js'

const env = {
  LICENSE_SERVER_ADMIN_TOKEN: 'admin',
  WORKER_BASE_URL: 'https://worker.example.com',
  UMAMI_API_URL: 'https://umami.example.com',
  UMAMI_USERNAME: 'u',
  UMAMI_PASSWORD: 'p',
  UMAMI_WEBSITE_ID: 'site',
  PADDLE_API_KEY_LIVE: 'paddle',
}

type Upstream = 'worker' | 'umami' | 'umamiCountries' | 'paddle'

const json = (body: unknown) => ({ ok: true, status: 200, json: () => Promise.resolve(body) })
const down = { ok: false, status: 503, text: () => Promise.resolve('down'), json: () => Promise.resolve({}) }

/** Answers each upstream by URL, so the test doesn't depend on call order. Upstreams in `outage` answer 503. */
function stubUpstreams(outage: Set<Upstream>) {
  const fetchMock = vi.fn((url: string) => {
    const is = (name: Upstream) => !outage.has(name)
    if (url.includes('/admin/funnel')) return Promise.resolve(is('worker') ? json([]) : down)
    if (url.startsWith('https://api.paddle.com/'))
      return Promise.resolve(is('paddle') ? json({ data: [], meta: { pagination: { has_more: false } } }) : down)
    if (url.endsWith('/api/auth/login')) return Promise.resolve(is('umami') ? json({ token: 'tok' }) : down)
    if (url.includes('type=country')) return Promise.resolve(is('umamiCountries') ? json([{ x: 'US', y: 5 }]) : down)
    if (url.includes('/pageviews?')) return Promise.resolve(json({ sessions: [], pageviews: [] }))
    if (url.includes('/events/series?')) return Promise.resolve(json([]))
    return Promise.reject(new Error(`unexpected ${url}`))
  })
  vi.stubGlobal('fetch', fetchMock)
  return fetchMock
}

describe('fetchFunnelData caching', () => {
  beforeEach(() => {
    vi.restoreAllMocks()
    clearMemoryCache()
  })

  it('caches an answer every side gave', async () => {
    const fetchMock = stubUpstreams(new Set())
    await fetchFunnelData(env, null)
    const calls = fetchMock.mock.calls.length
    await fetchFunnelData(env, null)
    expect(fetchMock.mock.calls.length).toBe(calls)
  })

  it("doesn't cache a worker outage, so the worker columns come back on the next load", async () => {
    stubUpstreams(new Set(['worker']))
    const first = await fetchFunnelData(env, null)
    if (!first.ok) throw new Error(first.error)
    expect(first.data.workerStatus).toBe('unavailable')

    stubUpstreams(new Set())
    const second = await fetchFunnelData(env, null)
    if (!second.ok) throw new Error(second.error)
    expect(second.data.workerStatus).toBe('ok')
  })

  it.each<Upstream>(['umami', 'umamiCountries', 'paddle'])("doesn't cache a %s outage either", async (side) => {
    stubUpstreams(new Set([side]))
    await fetchFunnelData(env, null)
    const fetchMock = stubUpstreams(new Set())
    await fetchFunnelData(env, null)
    expect(fetchMock).toHaveBeenCalled()
  })

  it("doesn't cache an extra country's slices when Umami couldn't answer for it", async () => {
    stubUpstreams(new Set())
    await fetchFunnelData(env, null)
    stubUpstreams(new Set(['umami']))
    await fetchFunnelData(env, 'SE')
    const fetchMock = stubUpstreams(new Set())
    await fetchFunnelData(env, 'SE')
    // The base stays cached from the first load; only the extra country's slices are asked for again.
    expect(fetchMock.mock.calls.some(([url]) => url.includes('country=SE'))).toBe(true)
  })
})

describe('the worker funnel’s 90-day fallback', () => {
  /** The `/admin/funnel` paths asked for when the worker answers `status` to all of them. */
  async function workerPaths(status: number): Promise<string[]> {
    clearMemoryCache()
    const healthy = stubUpstreams(new Set())
    const answer = { ok: false, status, text: () => Promise.resolve('no') }
    const fetchMock = vi.fn((url: string) => (url.includes('/admin/funnel') ? Promise.resolve(answer) : healthy(url)))
    vi.stubGlobal('fetch', fetchMock)
    await fetchFunnelData(env, null, 181)
    return fetchMock.mock.calls.map(([url]) => url).filter((url) => url.includes('/admin/funnel'))
  }

  it('asks an older worker, which refuses the window with a 400, for 90 days', async () => {
    expect(await workerPaths(400)).toEqual([
      'https://worker.example.com/admin/funnel?days=181',
      'https://worker.example.com/admin/funnel?days=90',
    ])
  })

  // Regression anchor (2027-01-01): the worker's 500 meant its database was overloaded, and the fallback
  // answered that with a second heavy query.
  it('leaves a worker that is failing alone', async () => {
    expect(await workerPaths(500)).toEqual(['https://worker.example.com/admin/funnel?days=181'])
  })
})
