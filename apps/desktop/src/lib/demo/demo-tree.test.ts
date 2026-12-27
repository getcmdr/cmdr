import { describe, expect, it } from 'vitest'
import { DEMO_HOME, DEMO_NOW, DEMO_ROOT, demoEntries } from './demo-tree.js'

/** The folder holding `path`, or `/` for a top-level entry. */
function parentOf(path: string): string {
  const cut = path.lastIndexOf('/')
  return cut > 0 ? path.slice(0, cut) : '/'
}

describe('demo tree', () => {
  // The WASM engine refuses a tree with a missing parent or a duplicate (`tree.rs`), so a broken
  // tree here would fail the whole demo at boot, not one folder.
  it('lists every parent folder', () => {
    const folders = new Set([DEMO_ROOT, ...demoEntries.filter((e) => e.kind === 'dir').map((e) => e.path)])
    const orphans = demoEntries.filter((e) => !folders.has(parentOf(e.path))).map((e) => e.path)
    expect(orphans).toEqual([])
  })

  it('holds no path twice', () => {
    const paths = demoEntries.map((e) => e.path)
    expect(paths.length).toBe(new Set(paths).size)
  })

  it('spells every path absolute, without a trailing slash', () => {
    const bad = demoEntries.map((e) => e.path).filter((p) => !p.startsWith('/') || p.endsWith('/'))
    expect(bad).toEqual([])
  })

  it('has the home folder and its big photo folder of 1,200 files', () => {
    expect(demoEntries.some((e) => e.path === DEMO_HOME && e.kind === 'dir')).toBe(true)
    const photos = demoEntries.filter((e) => parentOf(e.path) === `${DEMO_HOME}/Pictures/Camera roll`)
    expect(photos).toHaveLength(1200)
    expect(photos.every((e) => e.kind === 'file' && (e.size ?? 0) > 0)).toBe(true)
  })

  it('has hidden files to toggle, and a non-Latin name for Brief widths', () => {
    expect(demoEntries.some((e) => parentOf(e.path) === DEMO_HOME && e.path.split('/').pop()?.startsWith('.'))).toBe(
      true,
    )
    expect(demoEntries.some((e) => /[^ -~]/u.test(e.path))).toBe(true)
  })

  it('dates nothing after its own now, in whole milliseconds, which the engine takes', () => {
    const bad = demoEntries.filter((e) => !Number.isInteger(e.modifiedMs) || (e.modifiedMs ?? 0) > DEMO_NOW)
    expect(bad.map((e) => e.path)).toEqual([])
  })

  // `apps/website/e2e/demo.spec.ts` reaches these rows by position (End, or arrow keys from the top), and it only runs
  // nightly and at a release, so a file that sorts around them would break it long after the change.
  it('keeps the rows the website E2E drives by position', () => {
    const visible = (dir: string, kind: 'file' | 'dir') =>
      demoEntries
        .filter((e) => e.kind === kind && parentOf(e.path) === dir)
        .map((e) => e.path.slice(dir.length + 1))
        .filter((name) => !name.startsWith('.'))
        .sort((a, b) => a.localeCompare(b, 'en', { numeric: true }))
    expect(visible(DEMO_HOME, 'file')).toEqual(['notes.md'])
    // The E2E's own new folder, `Work`, has to land last.
    expect(visible(DEMO_HOME, 'dir').filter((name) => name.localeCompare('Work', 'en') >= 0)).toEqual([])
    expect(visible(`${DEMO_HOME}/Downloads`, 'dir')).toEqual([])
    const [first, second] = visible(`${DEMO_HOME}/Downloads`, 'file')
    expect(first).toBe('Cmdr.dmg')
    // Big enough to still be copying when the test opens the queue.
    expect(demoEntries.find((e) => e.path === `${DEMO_HOME}/Downloads/${second}`)?.size).toBeGreaterThan(100_000_000)
    expect(visible(`${DEMO_HOME}/Documents`, 'file').slice(0, 2)).toEqual(['Annual report.pdf', 'Budget 2026.csv'])
    expect(demoEntries.filter((e) => /annual report/i.test(e.path))).toHaveLength(1)
  })
})
