import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'

// icon-cache imports these from ./tauri-commands at module load. We never call them
// in these tests (we drive the cache via the test-only helpers), but they must exist
// as mocks so the import resolves without a real Tauri runtime.
interface DisplayOptions {
  reduceTransparency: boolean
  increaseContrast: boolean
  differentiateWithoutColor: boolean
  invertColors: boolean
}

// `vi.mock` is hoisted above the imports, so its factory can only reach this through `vi.hoisted`.
const display = vi.hoisted((): { options: DisplayOptions; listener?: (p: { options: DisplayOptions }) => void } => ({
  options: {
    reduceTransparency: false,
    increaseContrast: false,
    differentiateWithoutColor: false,
    invertColors: false,
  },
}))

vi.mock('./tauri-commands', () => ({
  getIcons: vi.fn(),
  getCustomFolderIconIds: vi.fn(),
  refreshDirectoryIcons: vi.fn(),
  clearExtensionIconCache: vi.fn(),
  clearDirectoryIconCache: vi.fn(),
  getDisplayAccessibility: () => Promise.resolve(display.options),
  onDisplayAccessibilityChanged: (handler: (p: { options: DisplayOptions }) => void) => {
    display.listener = handler
    return Promise.resolve(() => {})
  },
}))

import {
  getCachedIcon,
  evictPerPathIconsForDir,
  prefetchIcons,
  prefetchCustomFolderIcons,
  isAccentTintedCustomFolder,
  getAccentTintedCustomFolderEmoji,
  clearDirectoryIconCache,
  initIconDisplayVariant,
  cleanupIconDisplayVariant,
  iconCacheCleared,
  _resetIconCacheForTests,
  _applyIconsToCacheForTests,
  _pathKeyCapForTests,
} from './icon-cache'
import { getIcons, getCustomFolderIconIds } from './tauri-commands'
import { get } from 'svelte/store'

const STORAGE_KEY = 'cmdr-icon-cache'

function storedKeys(): string[] {
  const raw = localStorage.getItem(STORAGE_KEY)
  if (!raw) return []
  return Object.keys((JSON.parse(raw) as { icons: Record<string, string> }).icons)
}

describe('icon-cache path: key bounding', () => {
  beforeEach(() => {
    _resetIconCacheForTests()
    localStorage.clear()
  })

  it('does not persist path: keys to localStorage, but persists bounded keys', () => {
    _applyIconsToCacheForTests({
      dir: 'dir-url',
      'ext:txt': 'txt-url',
      'symlink-dir': 'symlink-url',
      'path:/Users/me/Folder': 'folder-url',
      'path:/Users/me/Other': 'other-url',
    })

    const keys = storedKeys()
    // path: keys are session-only.
    expect(keys).not.toContain('path:/Users/me/Folder')
    expect(keys).not.toContain('path:/Users/me/Other')
    expect(keys.some((k) => k.startsWith('path:'))).toBe(false)
    // Bounded keys still persist.
    expect(keys).toEqual(expect.arrayContaining(['dir', 'ext:txt', 'symlink-dir']))
  })

  it('keeps path: keys available in the in-memory cache (just not persisted)', () => {
    _applyIconsToCacheForTests({ 'path:/Users/me/Folder': 'folder-url' })
    expect(getCachedIcon('path:/Users/me/Folder')).toBe('folder-url')
  })

  it('LRU-caps path: keys in memory, evicting the oldest first', () => {
    const cap = _pathKeyCapForTests
    const icons: Record<string, string> = {}
    // Insert one more than the cap. Map preserves insertion order, so /folder/0 is oldest.
    for (let n = 0; n <= cap; n++) {
      icons[`path:/folder/${String(n)}`] = `url-${String(n)}`
    }
    // Apply one at a time so insertion order is deterministic (a single object would
    // preserve order anyway, but per-call mirrors real batched fetches).
    for (const [id, url] of Object.entries(icons)) {
      _applyIconsToCacheForTests({ [id]: url })
    }

    // Oldest evicted, newest retained.
    expect(getCachedIcon('path:/folder/0')).toBeUndefined()
    expect(getCachedIcon(`path:/folder/${String(cap)}`)).toBe(`url-${String(cap)}`)

    // Exactly `cap` path: keys remain (count via a fresh probe set).
    let remaining = 0
    for (let n = 0; n <= cap; n++) {
      if (getCachedIcon(`path:/folder/${String(n)}`) !== undefined) remaining++
    }
    expect(remaining).toBe(cap)
  })

  it('never evicts non-path: keys regardless of how many path: keys arrive', () => {
    _applyIconsToCacheForTests({ dir: 'dir-url', 'ext:png': 'png-url', file: 'file-url' })

    for (let n = 0; n < _pathKeyCapForTests * 3; n++) {
      _applyIconsToCacheForTests({ [`path:/folder/${String(n)}`]: `url-${String(n)}` })
    }

    expect(getCachedIcon('dir')).toBe('dir-url')
    expect(getCachedIcon('ext:png')).toBe('png-url')
    expect(getCachedIcon('file')).toBe('file-url')
  })
})

describe('icon-cache pkg: keys (Tier C packages)', () => {
  beforeEach(() => {
    _resetIconCacheForTests()
    localStorage.clear()
  })

  it('does not persist pkg: keys to localStorage', () => {
    _applyIconsToCacheForTests({
      'pkg:/Applications/Safari.app': 'safari-url',
      dir: 'dir-url',
    })
    const keys = storedKeys()
    expect(keys.some((k) => k.startsWith('pkg:'))).toBe(false)
    expect(keys).toContain('dir')
  })

  it('keeps pkg: keys available in memory', () => {
    _applyIconsToCacheForTests({ 'pkg:/Applications/Safari.app': 'safari-url' })
    expect(getCachedIcon('pkg:/Applications/Safari.app')).toBe('safari-url')
  })

  it('shares one LRU budget across path: and pkg: keys', () => {
    const cap = _pathKeyCapForTests
    // Fill the whole budget with pkg: keys.
    for (let n = 0; n < cap; n++) {
      _applyIconsToCacheForTests({ [`pkg:/Applications/App${String(n)}.app`]: `url-${String(n)}` })
    }
    // A single path: key now evicts the oldest pkg: key — both share the cap.
    _applyIconsToCacheForTests({ 'path:/Users/me/Custom': 'custom-url' })
    expect(getCachedIcon('pkg:/Applications/App0.app')).toBeUndefined()
    expect(getCachedIcon('path:/Users/me/Custom')).toBe('custom-url')
  })
})

describe('evictPerPathIconsForDir', () => {
  beforeEach(() => {
    _resetIconCacheForTests()
    localStorage.clear()
  })

  it('evicts only the direct children of the ended directory', () => {
    _applyIconsToCacheForTests({
      'path:/Users/me/Work/CustomA': 'a',
      'pkg:/Users/me/Work/Foo.app': 'foo',
      'path:/Users/me/Other/CustomB': 'b', // a sibling dir, must survive
      dir: 'dir-url',
    })

    evictPerPathIconsForDir('/Users/me/Work')

    expect(getCachedIcon('path:/Users/me/Work/CustomA')).toBeUndefined()
    expect(getCachedIcon('pkg:/Users/me/Work/Foo.app')).toBeUndefined()
    // Sibling dir's icon and bounded keys untouched.
    expect(getCachedIcon('path:/Users/me/Other/CustomB')).toBe('b')
    expect(getCachedIcon('dir')).toBe('dir-url')
  })

  it('handles a trailing slash and a no-op empty path', () => {
    _applyIconsToCacheForTests({ 'path:/a/b/C': 'c' })
    evictPerPathIconsForDir('') // no-op
    expect(getCachedIcon('path:/a/b/C')).toBe('c')
    evictPerPathIconsForDir('/a/b/')
    expect(getCachedIcon('path:/a/b/C')).toBeUndefined()
  })
})

describe('prefetchIcons: stacked ids', () => {
  beforeEach(() => {
    _resetIconCacheForTests()
    localStorage.clear()
    vi.mocked(getIcons).mockReset()
  })

  it('asks the OS for a share’s base folder icon, never for the share id itself', async () => {
    vi.mocked(getIcons).mockResolvedValue({ data: { dir: 'dir-url' }, timedOut: false })

    await prefetchIcons(['network:share', 'network:share'], false)

    expect(getIcons).toHaveBeenCalledWith(['dir'], false)
    expect(getCachedIcon('dir')).toBe('dir-url')
  })

  it('never asks the OS for a Servers row’s server glyph, which the frontend draws', async () => {
    vi.mocked(getIcons).mockResolvedValue({ data: { dir: 'dir-url' }, timedOut: false })

    await prefetchIcons(['network:server-smb', 'network:server', 'dir'], false)

    expect(getIcons).toHaveBeenCalledWith(['dir'], false)
  })

  it('asks for nothing once the base folder icon is cached', async () => {
    _applyIconsToCacheForTests({ dir: 'dir-url' })

    await prefetchIcons(['network:share'], false)

    expect(getIcons).not.toHaveBeenCalled()
  })
})

// #1479: after an App color switch, the special folders' refetch timed out (or came back without
// their real-place lookups, still running in the backend), and the custom-folder prefetch that
// follows every refetch cancelled the one shared retry, so they stayed blank until a relaunch.
describe('prefetchIcons: asking again for what didn’t come back', () => {
  beforeEach(() => {
    vi.useFakeTimers()
    _resetIconCacheForTests()
    localStorage.clear()
    vi.mocked(getIcons).mockReset()
  })

  afterEach(() => {
    vi.useRealTimers()
  })

  it('keeps a timed-out batch’s retry when a later batch asks for other ids', async () => {
    vi.mocked(getIcons)
      .mockResolvedValueOnce({ data: {}, timedOut: true })
      .mockResolvedValueOnce({ data: { 'path:C:/Users/test_user_1/Links': 'links-url' }, timedOut: false })
      .mockResolvedValueOnce({ data: { 'special:desktop': 'desktop-url' }, timedOut: false })

    await prefetchIcons(['special:desktop', 'dir'], false)
    await prefetchIcons(['path:C:/Users/test_user_1/Links'], false)
    await vi.runAllTimersAsync()

    expect(getIcons).toHaveBeenLastCalledWith(['special:desktop', 'dir'], false)
    expect(getCachedIcon('special:desktop')).toBe('desktop-url')
  })

  it('asks once more for a real place the answer left out, which may still be landing', async () => {
    vi.mocked(getIcons)
      .mockResolvedValueOnce({ data: { dir: 'dir-url' }, timedOut: false })
      .mockResolvedValueOnce({ data: { 'special:desktop': 'desktop-url' }, timedOut: false })

    await prefetchIcons(['special:desktop', 'dir'], false)
    expect(getCachedIcon('special:desktop')).toBeUndefined()
    await vi.runAllTimersAsync()

    expect(getIcons).toHaveBeenCalledTimes(2)
    expect(getIcons).toHaveBeenLastCalledWith(['special:desktop'], false)
    expect(getCachedIcon('special:desktop')).toBe('desktop-url')
  })

  it('never asks again for a type icon the OS has none for', async () => {
    vi.mocked(getIcons).mockResolvedValue({ data: {}, timedOut: false })

    await prefetchIcons(['ext:unknowntype'], false)
    await vi.runAllTimersAsync()

    expect(getIcons).toHaveBeenCalledTimes(1)
  })

  it('drops a pending retry when the cache is flushed', async () => {
    vi.mocked(getIcons).mockResolvedValueOnce({ data: {}, timedOut: true })

    await prefetchIcons(['special:desktop'], false)
    await clearDirectoryIconCache()
    await vi.runAllTimersAsync()

    expect(getIcons).toHaveBeenCalledTimes(1)
  })
})

describe('prefetchCustomFolderIcons', () => {
  beforeEach(() => {
    _resetIconCacheForTests()
    localStorage.clear()
    vi.mocked(getCustomFolderIconIds).mockReset()
    vi.mocked(getIcons).mockReset()
  })

  it('asks the backend only about dirs without a cached path: icon', async () => {
    // Pre-seed one dir as already having a custom icon.
    _applyIconsToCacheForTests({ 'path:/Users/me/Known': 'known' })
    vi.mocked(getCustomFolderIconIds).mockResolvedValue({ data: [], timedOut: false })

    await prefetchCustomFolderIcons(['/Users/me/Known', '/Users/me/Unknown'], true)

    expect(getCustomFolderIconIds).toHaveBeenCalledTimes(1)
    // Only the uncached dir is queried.
    expect(getCustomFolderIconIds).toHaveBeenCalledWith(['/Users/me/Unknown'])
  })

  it('fetches the returned custom-folder ids through getIcons', async () => {
    vi.mocked(getCustomFolderIconIds).mockResolvedValue({
      data: [{ iconId: 'path:/Users/me/Custom', followsAccent: false, emoji: null }],
      timedOut: false,
    })
    vi.mocked(getIcons).mockResolvedValue({
      data: { 'path:/Users/me/Custom': 'custom-url' },
      timedOut: false,
    })

    await prefetchCustomFolderIcons(['/Users/me/Custom'], false)

    expect(getIcons).toHaveBeenCalledWith(['path:/Users/me/Custom'], false)
    expect(getCachedIcon('path:/Users/me/Custom')).toBe('custom-url')
    expect(isAccentTintedCustomFolder('/Users/me/Custom')).toBe(false)
  })

  it('remembers which custom icons follow the accent, until their key leaves the cache', async () => {
    vi.mocked(getCustomFolderIconIds).mockResolvedValue({
      data: [
        { iconId: 'path:/Users/me/Work/Symbol', followsAccent: true, emoji: null },
        { iconId: 'path:/Users/me/Work/Pizza', followsAccent: true, emoji: '🍕' },
        { iconId: 'path:/Users/me/Work/Artwork', followsAccent: false, emoji: null },
      ],
      timedOut: false,
    })
    vi.mocked(getIcons).mockResolvedValue({
      data: {
        'path:/Users/me/Work/Symbol': 'symbol-url',
        'path:/Users/me/Work/Pizza': 'pizza-url',
        'path:/Users/me/Work/Artwork': 'artwork-url',
      },
      timedOut: false,
    })

    await prefetchCustomFolderIcons(['/Users/me/Work/Symbol', '/Users/me/Work/Pizza', '/Users/me/Work/Artwork'], false)

    expect(isAccentTintedCustomFolder('/Users/me/Work/Symbol')).toBe(true)
    expect(isAccentTintedCustomFolder('/Users/me/Work/Pizza')).toBe(true)
    expect(isAccentTintedCustomFolder('/Users/me/Work/Artwork')).toBe(false)
    // The emoji rides along so `FileIcon` can draw it over the gold folder (#814).
    expect(getAccentTintedCustomFolderEmoji('/Users/me/Work/Pizza')).toBe('🍕')
    expect(getAccentTintedCustomFolderEmoji('/Users/me/Work/Symbol')).toBeUndefined()

    // Navigating away drops the icon, and the flag with it, so a re-icon is re-detected.
    evictPerPathIconsForDir('/Users/me/Work')
    expect(isAccentTintedCustomFolder('/Users/me/Work/Symbol')).toBe(false)
    expect(getAccentTintedCustomFolderEmoji('/Users/me/Work/Pizza')).toBeUndefined()
  })

  it('does nothing on an empty input and never throws on backend error', async () => {
    await prefetchCustomFolderIcons([], true)
    expect(getCustomFolderIconIds).not.toHaveBeenCalled()

    vi.mocked(getCustomFolderIconIds).mockRejectedValue(new Error('boom'))
    await expect(prefetchCustomFolderIcons(['/x'], true)).resolves.toBeUndefined()
  })
})

describe('icon-cache special: keys (Tier B)', () => {
  beforeEach(() => {
    _resetIconCacheForTests()
    localStorage.clear()
  })

  it('persists special: keys to localStorage alongside the bounded keys', () => {
    _applyIconsToCacheForTests({
      'special:downloads': 'dl-url',
      'special:applications': 'apps-url',
      dir: 'dir-url',
    })

    const keys = storedKeys()
    expect(keys).toEqual(expect.arrayContaining(['special:downloads', 'special:applications', 'dir']))
  })

  it('never evicts special: keys when many path: keys arrive (they are not LRU-capped)', () => {
    _applyIconsToCacheForTests({ 'special:downloads': 'dl-url' })

    for (let n = 0; n < _pathKeyCapForTests * 3; n++) {
      _applyIconsToCacheForTests({ [`path:/folder/${String(n)}`]: `url-${String(n)}` })
    }

    expect(getCachedIcon('special:downloads')).toBe('dl-url')
  })
})

/**
 * Bounded keys persist and are only refetched on a miss, so a build that changes
 * how one is PRODUCED (`dir` no longer sampling `~`, whose house badge every
 * folder wore) ships the fix and moves no pixels on any machine that already ran
 * the old build. The schema stamp is what forces those entries to be re-fetched.
 */
describe('icon-cache persisted-schema invalidation', () => {
  beforeEach(() => {
    _resetIconCacheForTests()
    localStorage.clear()
    vi.resetModules()
  })

  it('discards a pre-schema flat map, so a stale bounded icon cannot outlive the build that made it', async () => {
    // Exactly what every build before the stamp wrote: a bare id -> url map.
    localStorage.setItem(STORAGE_KEY, JSON.stringify({ dir: 'stale-house-badged-url', 'ext:txt': 'txt-url' }))

    const fresh = await import('./icon-cache')

    expect(fresh.getCachedIcon('dir')).toBeUndefined()
    expect(fresh.getCachedIcon('ext:txt')).toBeUndefined()
    expect(localStorage.getItem(STORAGE_KEY)).toBeNull()
  })

  it('discards a map stamped with an older schema', async () => {
    localStorage.setItem(STORAGE_KEY, JSON.stringify({ version: 1, icons: { dir: 'stale-url' } }))

    const fresh = await import('./icon-cache')

    expect(fresh.getCachedIcon('dir')).toBeUndefined()
  })

  it('still round-trips what the current build wrote', async () => {
    _applyIconsToCacheForTests({ dir: 'dir-url', 'ext:txt': 'txt-url' })

    const fresh = await import('./icon-cache')

    expect(fresh.getCachedIcon('dir')).toBe('dir-url')
    expect(fresh.getCachedIcon('ext:txt')).toBe('txt-url')
  })
})

/**
 * Regression anchor: macOS draws different file and folder icons under Increase contrast and
 * Invert colors. Cmdr showed the new look for a moment, then the old one came back a few seconds
 * later: a fetch that started before the flush landed after it, and nothing ever flushed the
 * file icons or the persisted cache.
 */
describe('icon-cache display variant', () => {
  const allOff = (): DisplayOptions => ({
    reduceTransparency: false,
    increaseContrast: false,
    differentiateWithoutColor: false,
    invertColors: false,
  })

  beforeEach(() => {
    _resetIconCacheForTests()
    localStorage.clear()
    vi.mocked(getIcons).mockReset()
    display.options = allOff()
    display.listener = undefined
  })

  afterEach(() => {
    cleanupIconDisplayVariant()
  })

  it('drops a fetch that resolves after the cache was cleared', async () => {
    let resolveFetch: (value: { data: Record<string, string>; timedOut: boolean }) => void = () => {}
    vi.mocked(getIcons).mockReturnValue(
      new Promise((resolve) => {
        resolveFetch = resolve
      }),
    )

    const inFlight = prefetchIcons(['dir'], true)
    await clearDirectoryIconCache()
    resolveFetch({ data: { dir: 'previous-look' }, timedOut: false })
    await inFlight

    expect(getCachedIcon('dir')).toBeUndefined()
  })

  it('drops every icon, file icons too, when Increase contrast or Invert colors flips', async () => {
    await initIconDisplayVariant()
    _applyIconsToCacheForTests({ dir: 'dir-url', 'ext:txt': 'txt-url', file: 'file-url' })
    const clearedBefore = get(iconCacheCleared)

    display.listener?.({ options: { ...allOff(), increaseContrast: true } })

    expect(getCachedIcon('dir')).toBeUndefined()
    expect(getCachedIcon('ext:txt')).toBeUndefined()
    expect(getCachedIcon('file')).toBeUndefined()
    expect(get(iconCacheCleared)).toBe(clearedBefore + 1)

    _applyIconsToCacheForTests({ dir: 'contrast-url' })
    display.listener?.({ options: { ...allOff(), increaseContrast: true, invertColors: true } })
    expect(getCachedIcon('dir')).toBeUndefined()
  })

  it('keeps the cache when an option that leaves icons alone changes', async () => {
    await initIconDisplayVariant()
    _applyIconsToCacheForTests({ dir: 'dir-url' })

    display.listener?.({ options: { ...allOff(), reduceTransparency: true, differentiateWithoutColor: true } })

    expect(getCachedIcon('dir')).toBe('dir-url')
  })

  it('discards persisted icons drawn under another variant at startup', async () => {
    _applyIconsToCacheForTests({ dir: 'standard-url', 'ext:txt': 'txt-url' })
    vi.resetModules()
    const fresh = await import('./icon-cache')
    expect(fresh.getCachedIcon('dir')).toBe('standard-url')

    display.options = { ...allOff(), invertColors: true }
    await fresh.initIconDisplayVariant()

    expect(fresh.getCachedIcon('dir')).toBeUndefined()
    expect(fresh.getCachedIcon('ext:txt')).toBeUndefined()
    fresh.cleanupIconDisplayVariant()
  })
})
