/**
 * `LoadingIcon` during a listing PHASE: work a listing does before its first
 * entry, with its own honest measure. Today that's a restic backup's index load,
 * which reports the index files' bytes read so far and in all.
 */
import { describe, it, expect, afterEach } from 'vitest'
import { mount, unmount, flushSync } from 'svelte'
import LoadingIcon from './LoadingIcon.svelte'
import type { ListingPhase } from '#lib/ipc/bindings.js'

const MB = 1_000_000

function indexLoad(doneBytes: number, totalBytes = 312 * MB): ListingPhase {
  return { kind: 'loadingIndex', doneBytes, totalBytes, doneFiles: 1, totalFiles: 40 }
}

const text = (target: HTMLElement) =>
  (target.querySelector('.loading-text')?.textContent ?? '').replace(/\s+/g, ' ').trim()
const bar = (target: HTMLElement) => target.querySelector('[role="progressbar"]')

let cleanup: (() => void) | undefined

afterEach(() => {
  cleanup?.()
  cleanup = undefined
})

/** Mounts with live props, so a test can script the sequence a real load sends. */
function mountLive(initial: {
  phase?: ListingPhase | null
  loadedCount?: number
  finalizingCount?: number
  reason?: 'sort' | 'filter'
}) {
  const target = document.createElement('div')
  document.body.appendChild(target)
  const props = $state({ showCancelHint: true, ...initial })
  const instance = mount(LoadingIcon, { target, props })
  flushSync()
  cleanup = () => {
    void unmount(instance)
    target.remove()
  }
  return { target, props }
}

describe('LoadingIcon: a backup index load', () => {
  it('says how much of the index has loaded, in bytes, with a bar', () => {
    const { target } = mountLive({ phase: indexLoad(48 * MB), loadedCount: 0 })

    expect(text(target)).toBe('Loading the backup index: 48 MB of 312 MB')
    expect(bar(target)?.getAttribute('aria-valuenow')).toBe('15')
    expect(bar(target)?.getAttribute('aria-valuetext')).toBe('48 MB of 312 MB')
    expect(bar(target)?.getAttribute('aria-label')).toBe('Backup index')
  })

  it('follows a scripted load from start to the first entries', () => {
    const { target, props } = mountLive({ phase: indexLoad(0), loadedCount: 0 })
    expect(text(target)).toBe('Loading the backup index: 0 bytes of 312 MB')
    expect(bar(target)?.getAttribute('aria-valuenow')).toBe('0')

    props.phase = indexLoad(156 * MB)
    flushSync()
    expect(bar(target)?.getAttribute('aria-valuenow')).toBe('50')

    props.phase = indexLoad(312 * MB)
    flushSync()
    expect(bar(target)?.getAttribute('aria-valuenow')).toBe('100')

    // Entries start arriving: the phase is over, so the ordinary count takes over.
    props.phase = null
    props.loadedCount = 1200
    flushSync()
    expect(text(target)).toBe('Loaded 1,200 files…')
    expect(bar(target)).toBeNull()
  })

  it('shows an empty bar rather than nonsense for an index with no bytes to read', () => {
    const { target } = mountLive({ phase: indexLoad(0, 0) })
    expect(bar(target)?.getAttribute('aria-valuenow')).toBe('0')
  })

  it('gives way to the finalizing message', () => {
    const { target } = mountLive({ phase: indexLoad(312 * MB), finalizingCount: 30 })
    expect(text(target)).toBe('All 30 files loaded. Sorting your files, preparing view…')
    expect(bar(target)).toBeNull()
  })

  it('keeps the Esc hint, since the load stays cancelable', () => {
    const { target } = mountLive({ phase: indexLoad(48 * MB) })
    expect(target.querySelector('.cancel-hint')).not.toBeNull()
  })
})

describe('LoadingIcon: reading an archive’s contents list', () => {
  it('says how much of the archive has been read, with a bar', () => {
    const { target } = mountLive({ phase: { kind: 'readingArchive', doneBytes: 48 * MB, totalBytes: 312 * MB } })

    expect(text(target)).toBe('Reading the archive: 48 MB of 312 MB')
    expect(bar(target)?.getAttribute('aria-valuenow')).toBe('15')
    expect(bar(target)?.getAttribute('aria-valuetext')).toBe('48 MB of 312 MB')
    expect(bar(target)?.getAttribute('aria-label')).toBe('Reading the archive')
    expect(target.querySelector('.cancel-hint')).not.toBeNull()
  })
})

describe('LoadingIcon: reading a contents list that is a sliver of its archive', () => {
  it('says how much has been read and moves the bar without a fraction, since nobody knows how much there is', () => {
    const { target } = mountLive({ phase: { kind: 'readingArchive', doneBytes: 12 * MB, totalBytes: null } })

    expect(text(target)).toBe('Reading the archive: 12 MB')
    expect(bar(target)?.hasAttribute('aria-valuenow')).toBe(false)
  })
})

describe('LoadingIcon: unpacking an archive inside an archive', () => {
  it('says how much has been unpacked, with a bar', () => {
    const { target } = mountLive({ phase: { kind: 'unpackingArchive', doneBytes: 48 * MB, totalBytes: 312 * MB } })

    expect(text(target)).toBe('Unpacking the archive: 48 MB of 312 MB')
    expect(bar(target)?.getAttribute('aria-valuenow')).toBe('15')
    expect(bar(target)?.getAttribute('aria-label')).toBe('Unpacking the archive')
  })

  it('counts up alone, over a busy bar, when the outer archive records no size', () => {
    const { target } = mountLive({ phase: { kind: 'unpackingArchive', doneBytes: 48 * MB, totalBytes: null } })

    expect(text(target)).toBe('Unpacking the archive: 48 MB')
    // An empty bar under a climbing count reads as stuck; an indeterminate one says "working".
    expect(bar(target)?.hasAttribute('aria-valuenow')).toBe(false)
    expect(bar(target)?.getAttribute('aria-valuetext')).toBe('48 MB')
    expect(target.querySelector('.fill.indeterminate')).not.toBeNull()
  })
})

describe('LoadingIcon: reading every row’s tags ("Reading tags…")', () => {
  const tags = (done: number, total = 200_000): ListingPhase => ({ kind: 'readingTags', done, total })
  const readout = (target: HTMLElement) =>
    (target.querySelector('.metadata-readout')?.textContent ?? '').replace(/\s+/g, ' ').trim()

  it('says what it is doing, how far along, and draws a bar', () => {
    const { target } = mountLive({ phase: tags(1_234) })

    expect(text(target)).toBe('Reading tags…')
    expect(readout(target)).toBe('1,234 of 200,000')
    expect(bar(target)?.getAttribute('aria-valuenow')).toBe('1')
    expect(bar(target)?.getAttribute('aria-valuetext')).toBe('1,234 of 200,000')
    expect(bar(target)?.getAttribute('aria-label')).toBe('Reading tags')
  })

  it('wins over "finalizing", because tags are read after the read completes', () => {
    const { target } = mountLive({ phase: tags(10), finalizingCount: 200_000 })
    expect(text(target)).toBe('Reading tags…')
  })

  it('shows a busy bar and no count while the total is unknown', () => {
    const { target } = mountLive({ phase: tags(0, 0) })
    expect(text(target)).toBe('Reading tags…')
    expect(target.querySelector('.metadata-readout')).toBeNull()
    expect(bar(target)?.hasAttribute('aria-valuenow')).toBe(false)
  })

  it('gives no time left at the start of the wait', () => {
    const { target } = mountLive({ phase: tags(1_000) })
    expect(readout(target)).not.toContain('left')
  })

  it('speaks the label once through a polite live region, not the ticking numbers', () => {
    const { target, props } = mountLive({ phase: tags(1_000) })
    const live = target.querySelector('[role="status"]')
    expect(live?.getAttribute('aria-live')).toBe('polite')
    expect(live?.textContent.trim()).toBe('Reading tags…')

    props.phase = tags(50_000)
    flushSync()
    expect(target.querySelector('[role="status"]')?.textContent.trim()).toBe('Reading tags…')
  })

  it('keeps the Esc hint, since the wait is cancelable', () => {
    const { target } = mountLive({ phase: tags(1_000) })
    expect(target.querySelector('.cancel-hint')).not.toBeNull()
  })

  // Regression: tag chunks land in bursts (a local folder reads a chunk in milliseconds), and a CSS
  // width transition retargeted every few ms crawls: the readout said 17,000 of 50,005 while the
  // bar sat near the start (verified live in Chromium, 2026-12-20). The bar must follow the count
  // directly, so its fill carries no width transition.
  it('draws the bar without a width transition, so a burst of ticks moves it as far as the count', () => {
    const { target, props } = mountLive({ phase: tags(500, 50_005) })
    props.phase = tags(17_000, 50_005)
    flushSync()
    const fill = target.querySelector('.fill')
    expect(fill?.classList.contains('instant')).toBe(true)
    expect((fill as HTMLElement).style.width).toBe(`${String((17_000 / 50_005) * 100)}%`)
  })

  it('says why it is happening, between the readout and the Esc hint, and speaks it once', () => {
    const { target, props } = mountLive({ phase: tags(1_000) })
    const why = target.querySelector('.why-hint')
    expect(why?.textContent.trim()).toBe('This happens because your files are sorted by tags.')
    expect(why?.getAttribute('role')).toBe('status')
    const children = [...(target.querySelector('.loading-container')?.children ?? [])]
    const at = (selector: string): number => children.findIndex((el) => el.matches(selector))
    expect(at('.phase-bar')).toBeGreaterThanOrEqual(0)
    expect(at('.why-hint')).toBeGreaterThan(at('.phase-bar'))
    expect(at('.why-hint')).toBeLessThan(at('.cancel-hint'))

    props.phase = tags(50_000)
    flushSync()
    expect(target.querySelector('.why-hint')).toBe(why)
  })

  it('names the filter as the reason when a typed tag is what waits', () => {
    const { target } = mountLive({ phase: tags(1_000), reason: 'filter' })
    const why = target.querySelector('.why-hint')
    expect(why?.textContent.trim()).toBe('This happens because you’re filtering by tag.')
  })

  it('shows no why line for other phases', () => {
    const { target } = mountLive({ phase: indexLoad(48 * MB) })
    expect(target.querySelector('.why-hint')).toBeNull()
  })
})
