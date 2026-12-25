import { describe, it, expect, afterEach, beforeEach, vi } from 'vitest'
import {
  CONTENT_FADE_BAND_PX,
  contentScrollTopFor,
  findSectionElements,
  flashElements,
  scrollToAndHold,
  sectionDomId,
} from './settings-navigation'
import { buildSectionTree, type SettingsSection } from './settings-registry'

function leafPaths(sections: SettingsSection[]): string[][] {
  return sections.flatMap((s) => (s.subsections.length > 0 ? leafPaths(s.subsections) : [s.path]))
}

function sectionsDom(ids: string[]): HTMLElement {
  const container = document.createElement('div')
  for (const id of ids) {
    const section = document.createElement('section')
    section.dataset.sectionId = id
    container.appendChild(section)
  }
  document.body.appendChild(container)
  return container
}

function rect(top: number): DOMRect {
  return { top } as DOMRect
}

afterEach(() => {
  document.body.innerHTML = ''
})

describe('sectionDomId', () => {
  // Regression: a sidebar click built `updates---privacy` while the page rendered `updates`,
  // so five sections silently ignored every click.
  it.each([
    [['AI', 'MCP server'], 'ai-mcp-server'],
    [['Updates & privacy'], 'updates-and-privacy'],
    [['Behavior', 'Navigation & file ops'], 'behavior-navigation-and-file-ops'],
    [['File systems', 'Servers (SFTP, WebDAV, NFS, S3)'], 'file-systems-servers-sftp-webdav-nfs-s3'],
    [['File systems', 'MTP (Android/Kindle/cameras)'], 'file-systems-mtp-android-kindle-cameras'],
    [['File systems', 'Android (ADB)'], 'file-systems-android-adb'],
  ])('maps %j to %s', (path, id) => {
    expect(sectionDomId(path)).toBe(id)
  })

  it('gives every section in the tree a distinct id', () => {
    const ids = leafPaths(buildSectionTree()).map(sectionDomId)
    expect(new Set(ids).size).toBe(ids.length)
  })

  // `findSectionElements` treats `<id>-…` as a subsection, so one leaf can't prefix another.
  it('never makes one leaf look like a subsection of another', () => {
    const ids = leafPaths(buildSectionTree()).map(sectionDomId)
    expect(ids.filter((id) => ids.some((other) => other.startsWith(`${id}-`)))).toEqual([])
  })
})

describe('findSectionElements', () => {
  it('finds a leaf section', () => {
    const container = sectionsDom(['ai-provider', 'ai-mcp-server'])
    expect(findSectionElements(container, ['AI', 'MCP server']).map((el) => el.dataset.sectionId)).toEqual([
      'ai-mcp-server',
    ])
  })

  it('finds every rendered subsection of a parent, in page order', () => {
    const container = sectionsDom(['appearance-listing', 'ai-ask-cmdr', 'ai-mcp-server', 'viewer'])
    expect(findSectionElements(container, ['AI']).map((el) => el.dataset.sectionId)).toEqual([
      'ai-ask-cmdr',
      'ai-mcp-server',
    ])
  })

  it('returns nothing when no section is rendered', () => {
    expect(findSectionElements(sectionsDom(['viewer']), ['AI'])).toEqual([])
  })
})

describe('contentScrollTopFor', () => {
  function scroller(scrollTop: number, top: number): HTMLElement {
    const el = document.createElement('div')
    el.scrollTop = scrollTop
    el.getBoundingClientRect = () => rect(top)
    return el
  }
  function target(top: number): HTMLElement {
    const el = document.createElement('div')
    el.getBoundingClientRect = () => rect(top)
    return el
  }

  // Regression: the old `offsetTop - 16` parked headings 8 px below the top edge, inside the
  // fade's fully transparent band.
  it('lands the target just below the top fade', () => {
    expect(contentScrollTopFor(scroller(100, 20), target(520))).toBe(100 + 500 - CONTENT_FADE_BAND_PX)
  })

  it('never goes above the top', () => {
    expect(contentScrollTopFor(scroller(0, 20), target(50))).toBe(0)
  })
})

describe('scrollToAndHold', () => {
  /** What the page says when its content changes size. */
  let contentResized: () => void
  let observing: boolean

  beforeEach(() => {
    vi.useFakeTimers()
    observing = false
    vi.stubGlobal(
      'ResizeObserver',
      class {
        constructor(callback: () => void) {
          contentResized = () => {
            if (observing) callback()
            // The answer comes in a task of its own (`observeResizeDeferred`).
            vi.advanceTimersByTime(0)
          }
        }
        observe() {
          observing = true
        }
        disconnect() {
          observing = false
        }
      },
    )
  })

  afterEach(() => {
    vi.useRealTimers()
    vi.unstubAllGlobals()
  })

  /** A 600 px tall scroller whose target sits `targetTop` px into `page.height` px of content. */
  function pageWith(targetTop: number, height: number) {
    const page = { height, targetTop }
    const scroller = document.createElement('div')
    const target = document.createElement('div')
    scroller.append(target)
    document.body.append(scroller)
    Object.defineProperty(scroller, 'clientHeight', { value: 600 })
    Object.defineProperty(scroller, 'scrollHeight', { get: () => page.height })
    scroller.getBoundingClientRect = () => rect(0)
    target.getBoundingClientRect = () => rect(page.targetTop - scroller.scrollTop)
    const scrollTo = vi.fn(({ top }: ScrollToOptions) => {
      scroller.scrollTop = Math.min(top ?? 0, page.height - 600)
    })
    scroller.scrollTo = scrollTo as unknown as typeof scroller.scrollTo
    return { page, scroller, target, scrollTo }
  }

  // Regression: a link to the last row of "Navigation & file ops" flashed it below the fold. Two
  // cards there wait on an answer from the OS, and the scroll had stopped at the shorter page's end.
  it('follows the target when the page grows after the jump', () => {
    const { page, scroller, target } = pageWith(1100, 1200)
    scrollToAndHold(scroller, target, 'auto')
    expect(scroller.scrollTop).toBe(600)
    page.height = 1500
    page.targetTop = 1400
    contentResized()
    expect(scroller.scrollTop).toBe(900)
  })

  it('goes on when the page grows below a target it had to stop short of', () => {
    const { page, scroller, target } = pageWith(1100, 1200)
    scrollToAndHold(scroller, target, 'auto')
    page.height = 2000
    contentResized()
    expect(scroller.scrollTop).toBe(1100 - CONTENT_FADE_BAND_PX)
  })

  it("leaves a scroll alone when the size change doesn't move its end", () => {
    const { page, scroller, target, scrollTo } = pageWith(1100, 3000)
    scrollToAndHold(scroller, target, 'smooth')
    page.height = 3200
    contentResized()
    expect(scrollTo).toHaveBeenCalledTimes(1)
  })

  it.each(['wheel', 'pointerdown', 'keydown'])('lets go on the first %s', (type) => {
    const { page, scroller, target, scrollTo } = pageWith(1100, 1200)
    scrollToAndHold(scroller, target, 'auto')
    target.dispatchEvent(new Event(type, { bubbles: true }))
    page.height = 2000
    contentResized()
    expect(scrollTo).toHaveBeenCalledTimes(1)
  })

  it('lets go when told to, and by itself once the page has had time to settle', () => {
    for (const letGo of [
      (stop: () => void) => {
        stop()
      },
      () => vi.advanceTimersByTime(2000),
    ]) {
      const { page, scroller, target, scrollTo } = pageWith(1100, 1200)
      letGo(scrollToAndHold(scroller, target, 'auto'))
      page.height = 2000
      contentResized()
      expect(scrollTo).toHaveBeenCalledTimes(1)
    }
  })
})

describe('flashElements', () => {
  it('adds the flash class and removes it when the animation ends', () => {
    const el = document.createElement('div')
    flashElements([el])
    expect(el.classList.contains('settings-flash')).toBe(true)
    el.dispatchEvent(new Event('animationend'))
    expect(el.classList.contains('settings-flash')).toBe(false)
  })

  it('a replay keeps the class until its own animation ends', () => {
    const el = document.createElement('div')
    flashElements([el])
    flashElements([el])
    expect(el.classList.contains('settings-flash')).toBe(true)
    el.dispatchEvent(new Event('animationend'))
    expect(el.classList.contains('settings-flash')).toBe(false)
    flashElements([el])
    expect(el.classList.contains('settings-flash')).toBe(true)
  })
})
