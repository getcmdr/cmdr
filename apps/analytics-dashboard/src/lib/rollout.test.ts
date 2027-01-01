import { describe, it, expect } from 'vitest'
import type { ActiveInstallsDay } from './server/sources/active-installs.js'
import type { GitHubRelease } from './server/sources/github.js'
import { latestRelease, rolloutHeadline, rolloutSentence, versionStack } from './rollout.js'

function day(date: string, byVersion: Record<string, number>): ActiveInstallsDay {
  const dau = Object.values(byVersion).reduce((a, b) => a + b, 0)
  return { date, dau, newInstalls: 0, appHours: 0, wau: dau, mau: dau, byVersion }
}

function release(tagName: string, publishedAt: string, flags: Partial<GitHubRelease> = {}): GitHubRelease {
  return { tagName, publishedAt, draft: false, prerelease: false, assets: [], totalDownloads: 0, ...flags }
}

const today = '2026-08-10'

describe('latestRelease', () => {
  it('picks the newest stable release, skipping drafts and prereleases, without the tag v', () => {
    const releases = [
      release('v0.62.0', '2026-08-09T10:00:00Z', { draft: true }),
      release('v0.62.0-beta.1', '2026-08-08T10:00:00Z', { prerelease: true }),
      release('v0.61.0', '2026-08-01T10:00:00Z'),
      release('v0.60.0', '2026-07-20T10:00:00Z'),
    ]
    expect(latestRelease(releases, [])).toEqual({ version: '0.61.0', publishedAt: '2026-08-01T10:00:00Z' })
  })

  it('falls back to the newest version seen, saying GitHub could not load', () => {
    const days = [day('2026-08-08', { '0.9.0': 1 }), day('2026-08-09', { '0.10.0': 2, '0.9.0': 1 })]
    expect(latestRelease(null, days)).toEqual({ version: '0.10.0', publishedAt: null, why: 'githubUnavailable' })
  })

  it('falls back to the newest version seen when GitHub loaded but has no stable release', () => {
    const days = [day('2026-08-09', { '0.10.0': 2 })]
    const drafts = [release('v0.11.0', '2026-08-09T10:00:00Z', { draft: true })]
    expect(latestRelease(drafts, days)).toEqual({ version: '0.10.0', publishedAt: null, why: 'noStableRelease' })
  })

  it('is null with nothing to go on', () => {
    expect(latestRelease([], [])).toBeNull()
  })
})

describe('rolloutHeadline', () => {
  const days = [day('2026-08-09', { '0.61.0': 3, '0.60.0': 1 }), day(today, { '0.61.0': 9 })]

  it("reads yesterday's share, days after the release", () => {
    expect(rolloutHeadline({ version: '0.61.0', publishedAt: '2026-08-01T10:00:00Z' }, days, today)).toEqual({
      kind: 'daysAfter',
      day: '2026-08-09',
      version: '0.61.0',
      daysAfter: 8,
      share: 0.75,
    })
  })

  it('says "on release day" for a release published on the last counted day', () => {
    expect(rolloutHeadline({ version: '0.61.0', publishedAt: '2026-08-09T10:00:00Z' }, days, today)).toEqual({
      kind: 'onReleaseDay',
      day: '2026-08-09',
      version: '0.61.0',
      share: 0.75,
    })
  })

  it('has no share for a release newer than the last counted day', () => {
    expect(rolloutHeadline({ version: '0.62.0', publishedAt: '2026-08-10T08:00:00Z' }, days, today)).toEqual({
      kind: 'notCountedYet',
      version: '0.62.0',
      day: '2026-08-09',
    })
  })

  it('reads a share without a day count for a fallback version, carrying why', () => {
    const fallback = { version: '0.61.0', publishedAt: null, why: 'githubUnavailable' } as const
    expect(rolloutHeadline(fallback, days, today)).toEqual({
      kind: 'noReleaseDate',
      day: '2026-08-09',
      version: '0.61.0',
      share: 0.75,
      why: 'githubUnavailable',
    })
  })

  it('reads an unknown share when yesterday is missing or had nobody', () => {
    const quiet = [day('2026-08-09', {})]
    const fallback = { version: '0.61.0', publishedAt: null, why: 'noStableRelease' } as const
    expect(rolloutHeadline(fallback, quiet, today)).toMatchObject({ share: null })
    expect(rolloutHeadline(fallback, [], today)).toMatchObject({ share: null })
  })
})

describe('rolloutSentence', () => {
  const day = '2026-08-09'

  it('names the share, the version, and the days since release', () => {
    expect(rolloutSentence({ kind: 'daysAfter', day, version: '0.61.0', daysAfter: 8, share: 0.75 })).toBe(
      '75% of active installs ran v0.61.0 on 2026-08-09, 8 days after its release',
    )
    expect(rolloutSentence({ kind: 'daysAfter', day, version: '0.61.0', daysAfter: 1, share: 0.4 })).toBe(
      '40% of active installs ran v0.61.0 on 2026-08-09, 1 day after its release',
    )
  })

  it('never prints a share or "−1 days" for a release published today', () => {
    expect(rolloutSentence({ kind: 'notCountedYet', version: '0.62.0', day })).toBe(
      'v0.62.0 came out after 2026-08-09, the last day counted',
    )
  })

  it('reads "on release day" for a release published on the last counted day', () => {
    expect(rolloutSentence({ kind: 'onReleaseDay', day, version: '0.62.0', share: 0.12 })).toBe(
      '12% of active installs ran v0.62.0 on 2026-08-09, its release day',
    )
  })

  it('drops the day count for a version with no stable release, and dashes an unknown share', () => {
    expect(
      rolloutSentence({ kind: 'noReleaseDate', day, version: '0.61.0', share: null, why: 'noStableRelease' }),
    ).toBe('– of active installs ran v0.61.0 on 2026-08-09')
  })

  // Regression: a 401 from GitHub on prod (2026-11-17) read as a plain "no release date" headline.
  it('says GitHub could not load when that is why the release date is missing', () => {
    expect(
      rolloutSentence({ kind: 'noReleaseDate', day, version: '0.61.0', share: 0.64, why: 'githubUnavailable' }),
    ).toBe("64% of active installs ran v0.61.0 on 2026-08-09; GitHub couldn't load, so its release date is unknown")
  })
})

describe('versionStack', () => {
  it('stacks every version with an install, oldest first, zero-filled', () => {
    const stack = versionStack([day('2026-08-08', { '0.9.0': 2 }), day('2026-08-09', { '0.10.0': 3, '0.9.0': 1 })])
    expect(stack).toEqual({
      days: ['2026-08-08', '2026-08-09'],
      versions: ['0.9.0', '0.10.0'],
      series: { '0.9.0': [2, 1], '0.10.0': [0, 3] },
    })
  })

  it('leaves out a version with no installs in the view', () => {
    expect(versionStack([day('2026-08-08', { '0.9.0': 0, '0.10.0': 1 })]).versions).toEqual(['0.10.0'])
  })
})
