/**
 * The order a finished live search leaves its rows in.
 *
 * A live run appends as it finds: the index's own ranked half first, then whatever the
 * walk turns up, in the order the filesystem gave it. That's right while the list is
 * growing (rows must not jump under the reader) and wrong once it stops, so the run's
 * last act is one re-rank over the whole set.
 *
 * The signal is **match quality, then recency** — the two things a walked row carries.
 * Importance weights come from the index and a walked row has none, which is exactly
 * what the plan's accepted-differences register says a live answer gives up
 * (`docs/specs/unindexed-search-plan.md`, difference 4). Applying one rule to both
 * halves is deliberate: an index-ranked block followed by an arrival-ordered block
 * would read as two lists stapled together.
 *
 * ❌ This is ORDERING, never membership. It mirrors the backend's `ranking::stem_for` /
 * `classify_match` bands so the two don't disagree about which row leads, but no row is
 * added or dropped here, so it can't make an unindexed drive answer differently the way
 * a forked MATCHING rule would (`src-tauri/src/search/CLAUDE.md`).
 */

import { joinPath } from '#lib/path/grammar.js'
import type { SearchResultEntry } from '#lib/tauri-commands/index.js'
import type { SearchMode } from '#lib/query-ui/query-filter-state.svelte.js'
import { getPlatform } from '#lib/platform/index.js'
import { hasWildcard, parseWords } from './words'

/**
 * How well a name answers the query. Bands are compared before anything else. An `as const`
 * object, not an enum: `erasableSyntaxOnly` bans enums (`tsconfig.json` says why).
 */
const MatchQuality = {
  /** The text is this row's whole path. */
  WholePath: -1,
  Exact: 0,
  Prefix: 1,
  /** Everything else, or for a search by words: the phrase typed is in the name. */
  Other: 2,
  /** Every word is in the name, though not as the phrase typed. */
  WordsInName: 3,
  /** Some words are only in the folders above. */
  SomeWordsAbove: 4,
} as const
type MatchQuality = (typeof MatchQuality)[keyof typeof MatchQuality]

/** What names are compared with, every part in one normal form and folded as the search folds case. */
interface Stem {
  /** The whole text as one phrase, or `''` when names have nothing to be close to. */
  phrase: string
  /** The words, when there are several. */
  words: string[]
}

/** One spelling for a name and what was typed, whichever normal form either came in. */
function fold(text: string, caseSensitive: boolean): string {
  const normal = text.normalize('NFD')
  return caseSensitive ? normal : normal.toLowerCase()
}

/**
 * Only plain text has an exact-vs-prefix-vs-the-rest gradient. A wildcard glob (`report*`, `*.pdf`) or
 * a regex has none, so every row sits in one band and recency decides. Mirrors `ranking::stem_for`.
 */
function rankingStem({ query, mode, caseSensitive }: RankOptions): Stem {
  if (mode === 'regex' || hasWildcard(query)) return { phrase: '', words: [] }
  if (mode === 'ai') return { phrase: fold(query.trim(), caseSensitive), words: [] }
  const { words, phrase } = parseWords(query)
  return {
    phrase: fold(phrase, caseSensitive),
    words: words.length > 1 ? words.map((word) => fold(word, caseSensitive)) : [],
  }
}

/** Mirrors `ranking::Stem::classify`, for a `name` already folded. */
function classify(name: string, { phrase, words }: Stem): MatchQuality {
  if (phrase === '') return MatchQuality.Other
  if (name === phrase) return MatchQuality.Exact
  if (name.startsWith(phrase)) return MatchQuality.Prefix
  if (!words.every((word) => name.includes(word))) return MatchQuality.SomeWordsAbove
  return words.length === 0 || name.includes(phrase) ? MatchQuality.Other : MatchQuality.WordsInName
}

/**
 * The text as a whole path, folded and without a separator at its end, or `null` when it doesn't start
 * like one. Mirrors `whole_path.rs`. `~` needs no home folder here: a row below it shows `~` too.
 */
function typedPath({ query, mode, caseSensitive }: RankOptions): string | null {
  if (mode !== 'filename' || hasWildcard(query)) return null
  const windows = getPlatform() === 'windows'
  const text = windows ? query.trim().replaceAll('\\', '/') : query.trim()
  if (!/^~?\//.test(text) && !(windows && /^[a-z]:/i.test(text))) return null
  return fold(text.replace(/\/+$/, ''), caseSensitive) || null
}

/** Whether `path` is `entry`'s whole path, in full or from `~` as its row shows it. */
function isWholePath(entry: SearchResultEntry, path: string, caseSensitive: boolean): boolean {
  const shown = path.startsWith('~') ? joinPath(entry.parentPath, entry.name) : entry.path
  return fold(shown, caseSensitive) === path
}

/** The search the rows answer: its text, without any `tag:` word. */
interface RankOptions {
  query: string
  mode: SearchMode
  caseSensitive: boolean
}

/**
 * Orders a completed live run's rows: best match quality first, newest first within a
 * band, and path as the last tiebreak so the same result set always renders the same
 * way (two files modified in the same second must not swap places between runs).
 *
 * Returns a new array; the input is left alone.
 */
export function rankLiveResults(entries: SearchResultEntry[], options: RankOptions): SearchResultEntry[] {
  const stem = rankingStem(options)
  const bands = new Map<string, MatchQuality>()
  const path = typedPath(options)
  for (const entry of entries) {
    const whole = path !== null && isWholePath(entry, path, options.caseSensitive)
    bands.set(entry.path, whole ? MatchQuality.WholePath : classify(fold(entry.name, options.caseSensitive), stem))
  }

  return [...entries].sort((a, b) => {
    const band = (bands.get(a.path) ?? MatchQuality.Other) - (bands.get(b.path) ?? MatchQuality.Other)
    if (band !== 0) return band
    // An unknown modification time sorts oldest rather than newest: a row Cmdr can't
    // date shouldn't lead the list on the strength of not knowing.
    const recency = (b.modifiedAt ?? 0) - (a.modifiedAt ?? 0)
    if (recency !== 0) return recency
    return a.path < b.path ? -1 : a.path > b.path ? 1 : 0
  })
}
