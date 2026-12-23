import { describe, it, expect, vi, beforeEach } from 'vitest'
import { mount, flushSync, type ComponentProps } from 'svelte'
import ScanPhaseBody from './ScanPhaseBody.svelte'

vi.mock('#lib/settings/reactive-settings.svelte.js', () => ({
  getFileSizeFormat: () => 'decimal',
}))

let target: HTMLElement

const counting: ComponentProps<typeof ScanPhaseBody> = {
  sourceFolderPath: '/Users/test/big',
  scanFilesFound: 50_000,
  scanDirsFound: 0,
  scanBytesFound: 0,
  scanFilesPerSec: 10_000,
  scanBytesPerSec: null,
  scanCurrentDir: null,
  currentFile: null,
}

function render(props: Partial<ComponentProps<typeof ScanPhaseBody>>): void {
  target = document.createElement('div')
  document.body.appendChild(target)
  mount(ScanPhaseBody, { target, props: { ...counting, ...props } })
  flushSync()
}

function throughput(): string {
  return (target.querySelector('.scan-throughput')?.textContent ?? '').replace(/\s+/g, ' ').trim()
}

beforeEach(() => {
  document.body.innerHTML = ''
})

// Umbrella #1946's rule: always a count and a rate; a bar and a time left only
// against a total that's honestly known, never a guess.
describe('ScanPhaseBody progress', () => {
  it('shows the count and rate but no bar or time left without a known total', () => {
    render({})
    expect(target.querySelector('[role="progressbar"]')).toBeNull()
    expect(throughput()).toBe('10,000 files/s')
  })

  it('adds a bar and the time left against a known total', () => {
    render({ fileTotal: 200_000 })
    const bar = target.querySelector('[role="progressbar"]')
    expect(bar?.getAttribute('aria-valuenow')).toBe('25')
    expect(bar?.getAttribute('aria-valuetext')).toBe('50,000 of 200,000 files')
    expect(throughput()).toBe('10,000 files/s · 15s left')
  })

  it('keeps the bar but drops the time left while paused', () => {
    render({ fileTotal: 200_000, paused: true })
    expect(target.querySelector('[role="progressbar"]')).not.toBeNull()
    expect(throughput()).toBe('10,000 files/s')
  })
})

describe('ScanPhaseBody checking files that were counted before', () => {
  const checking = 'Checking the files: 50,000 of 200,000'

  it('says so in the row, in place of the tallies', () => {
    render({ density: 'compact', fileTotal: 200_000, checking })
    expect(target.querySelector('.scan-wait-stats')?.textContent.trim()).toBe(checking)
    expect(target.querySelector('[role="progressbar"]')).not.toBeNull()
  })

  it('keeps the tallies in the dialog, whose banner says it', () => {
    render({ fileTotal: 200_000, checking })
    expect(target.textContent).not.toContain(checking)
    expect(target.querySelector('.scan-wait-stats')?.textContent).toContain('50,000')
  })
})
