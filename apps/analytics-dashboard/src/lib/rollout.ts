/**
 * Client-safe release rollout: how far the latest release has spread through the heartbeat population, and
 * the per-version stack behind the rollout chart. Both read the heartbeat's per-day `byVersion` (each
 * install under the highest version it ran that day), so the headline and the chart are one population.
 * The headline reads the last day the nightly rollup counted and names it, since that isn't always yesterday.
 */
import type { ActiveInstallsDay } from './server/sources/active-installs.js'
import type { GitHubRelease } from './server/sources/github.js'
import { shiftDay } from './time-range.js'
import { formatPercent } from './format.js'
import { compareVersions } from './versions.js'

/** Why the headline has no release date: GitHub couldn't be read, or it lists no stable release. */
export type NoReleaseDateWhy = 'githubUnavailable' | 'noStableRelease'

/**
 * The release the headline tracks: a GitHub release, or the fallback (a version seen, no release date, and
 * why). `version` is without the tag's `v`, as heartbeats report `app_version`.
 */
export type LatestRelease =
  | { version: string; publishedAt: string }
  | { version: string; publishedAt: null; why: NoReleaseDateWhy }

/** `day` is the one the share reads: the last day counted, `YYYY-MM-DD`. */
export type RolloutHeadline = { version: string; day: string } &
  /** Published after `day`: no counted day has it yet, so no share. */
  (
    | { kind: 'notCountedYet' }
    /** Published on `day`: the share is of a day that was partly before the release. */
    | { kind: 'onReleaseDay'; share: number | null }
    | { kind: 'daysAfter'; daysAfter: number; share: number | null }
    /** The fallback version, which has no publish date to count from. `why` tells a GitHub outage from no release. */
    | { kind: 'noReleaseDate'; share: number | null; why: NoReleaseDateWhy }
  )

/**
 * The newest stable GitHub release (drafts and prereleases skipped), or, without one, the newest version
 * any install ran. `releases` is null when GitHub couldn't be read, which the fallback carries as its `why`.
 */
export function latestRelease(releases: GitHubRelease[] | null, days: ActiveInstallsDay[]): LatestRelease | null {
  const stable = (releases ?? [])
    .filter((release) => !release.draft && !release.prerelease)
    .sort((a, b) => b.publishedAt.localeCompare(a.publishedAt))
  if (stable.length > 0) return { version: stable[0].tagName.replace(/^v/, ''), publishedAt: stable[0].publishedAt }

  const seen = days.flatMap((d) => Object.keys(d.byVersion)).sort(compareVersions)
  if (seen.length === 0) return null
  const why = releases === null ? 'githubUnavailable' : 'noStableRelease'
  return { version: seen[seen.length - 1], publishedAt: null, why }
}

/**
 * The headline: `release`'s share of the last counted day's active installs, and how long after its release.
 * `today` is the day after that one (`rollupToday`).
 */
export function rolloutHeadline(release: LatestRelease, days: ActiveInstallsDay[], today: string): RolloutHeadline {
  const day = shiftDay(today, -1)
  const row = days.find((d) => d.date === day)
  const base = { version: release.version, day }
  const share = row && row.dau > 0 ? (row.byVersion[release.version] ?? 0) / row.dau : null
  if (release.publishedAt === null) return { ...base, kind: 'noReleaseDate', share, why: release.why }

  const publishDay = new Date(release.publishedAt).toISOString().slice(0, 10)
  const daysAfter = Math.round((Date.parse(`${day}T00:00:00Z`) - Date.parse(`${publishDay}T00:00:00Z`)) / 86_400_000)
  if (daysAfter < 0) return { ...base, kind: 'notCountedYet' }
  if (daysAfter === 0) return { ...base, kind: 'onReleaseDay', share }
  return { ...base, kind: 'daysAfter', daysAfter, share }
}

/** The headline as one sentence. A release newer than the last counted day gets no share. */
export function rolloutSentence(headline: RolloutHeadline): string {
  const v = `v${headline.version}`
  if (headline.kind === 'notCountedYet') return `${v} came out after ${headline.day}, the last day counted`
  const lead = `${headline.share === null ? '–' : formatPercent(headline.share)} of active installs ran ${v} on ${headline.day}`
  if (headline.kind === 'onReleaseDay') return `${lead}, its release day`
  if (headline.kind === 'noReleaseDate') {
    return headline.why === 'githubUnavailable' ? `${lead}; GitHub couldn't load, so its release date is unknown` : lead
  }
  return `${lead}, ${String(headline.daysAfter)} ${headline.daysAfter === 1 ? 'day' : 'days'} after its release`
}

/** Per-version daily counts for a stacked chart, oldest version first (the bottom layer). */
export interface VersionStack {
  days: string[]
  /** Every version with at least one install in `days`, oldest first. */
  versions: string[]
  /** Per version, one count per day in `days` (zero where it had none). */
  series: Record<string, number[]>
}

/** The rollout chart's layers over `days` (pass the view window's days). No "Older" bucket: every version draws. */
export function versionStack(days: ActiveInstallsDay[]): VersionStack {
  const versions = [
    ...new Set(days.flatMap((d) => Object.entries(d.byVersion).flatMap(([version, n]) => (n > 0 ? [version] : [])))),
  ].sort(compareVersions)
  const series: Record<string, number[]> = {}
  for (const version of versions) series[version] = days.map((d) => d.byVersion[version] ?? 0)
  return { days: days.map((d) => d.date), versions, series }
}
