/**
 * Brand/product/system words and substitution tokens that must survive
 * translation verbatim, plus whole-word and inflected-brand matchers.
 *
 * Extracted beside `i18n-catalog-lib.ts` (and re-exported from it) as the single
 * source of truth shared by the `dont-translate` catalog check and the
 * pseudolocale generator (`gen-pseudolocale.ts`).
 */

/**
 * Brand/product/system WORDS that must survive translation verbatim: never
 * localized, never accented. Curated and explicit (extend deliberately, not by
 * pattern), derived from the brand glossary (`brand/copy/cmdr-copy.md`,
 * `docs/guides/branding.md`) and the product's external entities. Case-sensitive,
 * whole-word.
 */
export const BRAND_WORDS: readonly string[] = Object.freeze([
  'Cmdr', // the product name
  'macOS', // Apple's OS name; never localized
  'GitHub', // external service
  'SMB', // protocol acronym
  'MTP', // protocol acronym
  'Tauri', // tech name (appears in About/credits)
  'Rust', // tech name
  'Svelte', // tech name
  'Safari', // Apple's browser; Apple keeps the name English in every locale, and Cmdr's WebKit IS it
  'git', // the version-control tool, as prose names it ("your git history")
  'Git', // the same tool as a label names it (the Git column, Settings › File systems › Git)
  'ADB', // Android Debug Bridge, a protocol name like MTP
  'Kindle', // Amazon's e-reader, a product name
  // NOT here: "Quick Look" and other Apple FEATURE names Apple localizes per-OS
  // (fr "Coup d’œil", de "Übersicht", es "Vista rápida"). They must be translated
  // to match the user's macOS, not kept verbatim. Only Apple feature/product names
  // Apple itself keeps English (Spotlight, AirDrop, Siri, Time Machine, Finder, ...)
  // belong in this list, and none of those appear in copy yet. Verify per LOCALE
  // before adding one: Apple localizes more than you'd guess (zh-TW says 指揮中心
  // for Mission Control, 空間 for Spaces), so a name that looks kept-English in one
  // language isn't in another.
  // See docs/guides/i18n-translation.md § Term-choice principles, principle 1.
])

/**
 * Substitution TOKENS that must appear verbatim (the raw error pipeline replaces
 * them by name with `.replaceAll('{token}', value)`). Mirrors
 * `system-strings.svelte.ts` `ENGLISH_DEFAULTS` in snake_case `{token}` form. Also
 * guarded structurally by the parity check's raw `{token}` comparison; the
 * don't-translate check lists them for a clearer, token-specific message.
 */
export const SYSTEM_TOKENS: readonly string[] = Object.freeze([
  '{system_settings}',
  '{privacy_and_security}',
  '{full_disk_access}',
  '{files_and_folders}',
  '{local_network}',
  '{appearance}',
])

const wholeWordTestCache = new Map<string, RegExp>()
const brandPresentTestCache = new Map<string, RegExp>()

/**
 * Whether `word` appears as a whole word in `value` (case-sensitive). Word
 * boundaries use lookarounds against ASCII alphanumerics, so "macOS" inside
 * "macOSes" doesn't count but "macOS." does. Shared by the don't-translate check
 * and the pseudolocale generator's brand-word protection.
 */
export function hasWholeWord(value: string, word: string): boolean {
  let re = wholeWordTestCache.get(word)
  if (!re) {
    const escaped = word.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
    re = new RegExp(`(?<![A-Za-z0-9])${escaped}(?![A-Za-z0-9])`)
    wholeWordTestCache.set(word, re)
  }
  return re.test(value)
}

/**
 * A fresh whole-word matcher for `word` (global, so callers can iterate matches).
 * Regex metacharacters in `word` are escaped (none today, but safe).
 */
export function wholeWordRegExp(word: string): RegExp {
  const escaped = word.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
  return new RegExp(`(?<![A-Za-z0-9])${escaped}(?![A-Za-z0-9])`, 'g')
}

/**
 * Whether `word` is PRESENT in `value`, allowing a brand to take a natural
 * inflectional suffix. Inflecting languages append case/possessive endings to a
 * name (Hungarian "Cmdrben" = "in Cmdr", Swedish genitive "Cmdrs", Hungarian
 * "Cmdrről"); those are CORRECT translations, not a dropped brand. So we accept
 * `word` at a word start (no letter/digit immediately before) optionally followed
 * by a run of LOWERCASE letters (the suffix, including accented via `\p{Ll}` with
 * the `u` flag) and then a non-letter/digit boundary.
 *
 * The suffix must be lowercase so an UPPERCASE compound ("CmdrFoo") doesn't count
 * as the brand: a new capital starts a new word, not an inflection. "MacCmdr"
 * (embedded, letter before) doesn't count either: the brand must be at a word
 * start. Use this for the LOCALE-side presence test, where inflection is
 * legitimate; keep `hasWholeWord` for the ENGLISH side, where the brand appears bare.
 */
export function hasBrandPresent(value: string, word: string): boolean {
  let re = brandPresentTestCache.get(word)
  if (!re) {
    const escaped = word.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
    re = new RegExp(`(?<![\\p{L}\\p{N}])${escaped}\\p{Ll}*(?![\\p{L}\\p{N}])`, 'u')
    brandPresentTestCache.set(word, re)
  }
  return re.test(value)
}
