import { describe, it, expect, vi, beforeEach } from 'vitest'
import { mount, flushSync, type ComponentProps } from 'svelte'
import TransferProgressReadout from './TransferProgressReadout.svelte'
import { bytesPerSecond, seconds } from '#lib/units/index.js'

// The component reads reactive settings (file-size format) deep in `<Size>`. The
// real path needs the settings store; stub the format getter to keep the unit
// test isolated.
vi.mock('#lib/settings/reactive-settings.svelte.js', () => ({
  getFileSizeFormat: () => 'decimal',
}))

let target: HTMLElement

function render(props: ComponentProps<typeof TransferProgressReadout>): void {
  target = document.createElement('div')
  document.body.appendChild(target)
  mount(TransferProgressReadout, { target, props })
  flushSync()
}

function texts(selector: string): string[] {
  return [...target.querySelectorAll(selector)].map((el) => el.textContent.replace(/\s+/g, ' ').trim())
}

const halfway = { bytesDone: 50, bytesTotal: 200, filesDone: 1, filesTotal: 4 }

beforeEach(() => {
  document.body.innerHTML = ''
})

describe('TransferProgressReadout', () => {
  it('renders a bytes bar and a count bar, each at its own percentage', () => {
    render(halfway)
    const bars = [...target.querySelectorAll('[role="progressbar"]')]
    expect(bars.map((b) => b.getAttribute('aria-valuenow'))).toEqual(['25', '25'])
    expect(bars.map((b) => b.getAttribute('aria-label'))).toEqual(['Size progress', 'File progress'])
    // Bracketed, so it reads as a qualifier on the amount beside it.
    expect(texts('.percent')).toEqual(['(25%)', '(25%)'])
  })

  // A screen reader reads a progress bar's percentage, never the amount printed beside it,
  // so each bar carries that amount as its value text, in the same coarse live form.
  it('gives each bar the amount beside it as its value text', () => {
    render({ bytesDone: 7_610_000_000, bytesTotal: 22_660_000_000, filesDone: 1_312, filesTotal: 4_000 })
    const bars = [...target.querySelectorAll('[role="progressbar"]')]
    expect(bars.map((b) => b.getAttribute('aria-valuetext'))).toEqual(['7.6 GB of 23 GB', '1,312 of 4,000 files'])
    render({ ...halfway, filesDone: 1, filesTotal: 1, countKind: 'items' })
    const itemBar = target.querySelectorAll('[role="progressbar"]')[1]
    expect(itemBar.getAttribute('aria-valuetext')).toBe('1 of 1 item')
  })

  describe('holds short of 100% while anything is left (#2237)', () => {
    const percents = (): (string | null)[] =>
      [...target.querySelectorAll('[role="progressbar"]')].map((bar) => bar.getAttribute('aria-valuenow'))
    const fills = (): string[] => [...target.querySelectorAll<HTMLElement>('.fill')].map((fill) => fill.style.width)

    it('one big file landed early: 99.8% of the bytes with most files left', () => {
      render({ bytesDone: 7_400_000, bytesTotal: 7_415_000, filesDone: 4, filesTotal: 13 })
      expect(texts('.percent')).toEqual(['(99%)', '(31%)'])
      expect(percents()).toEqual(['99', '31'])
      expect(fills()[0]).toBe('99%')
    })

    it('every byte is there, but empty files are left', () => {
      render({ bytesDone: 7_400_000, bytesTotal: 7_400_000, filesDone: 4, filesTotal: 13 })
      expect(texts('.percent')[0]).toBe('(99%)')
      expect(percents()[0]).toBe('99')
      expect(fills()[0]).toBe('99%')
    })

    it('every file but one of a thousand is there, and then every file while bytes are left', () => {
      render({ bytesDone: 50, bytesTotal: 100, filesDone: 999, filesTotal: 1_000 })
      expect(texts('.percent')).toEqual(['(50%)', '(99%)'])

      document.body.innerHTML = ''
      render({ bytesDone: 50, bytesTotal: 100, filesDone: 1_000, filesTotal: 1_000 })
      expect(texts('.percent')).toEqual(['(50%)', '(99%)'])
    })

    it('reads 100% once everything is done', () => {
      render({ bytesDone: 7_415_000, bytesTotal: 7_415_000, filesDone: 13, filesTotal: 13 })
      expect(texts('.percent')).toEqual(['(100%)', '(100%)'])
      expect(percents()).toEqual(['100', '100'])
      expect(fills()).toEqual(['100%', '100%'])
    })

    it('reads 100% for a finished operation, whose skipped files never count as done', () => {
      render({ bytesDone: 7_400_000, bytesTotal: 7_400_000, filesDone: 12, filesTotal: 13, finished: true })
      expect(texts('.percent')).toEqual(['(100%)', '(92%)'])
    })
  })

  it('drops the bytes row when the total size is unknown, keeping the count row', () => {
    render({ ...halfway, bytesDone: 0, bytesTotal: 0 })
    const bars = [...target.querySelectorAll('[role="progressbar"]')]
    expect(bars.length).toBe(1)
    expect(bars[0].getAttribute('aria-label')).toBe('File progress')
    expect(texts('.percent')).toEqual(['(25%)'])
  })

  it('draws no bar and no percentage while the count total is still unknown', () => {
    // A total of zero is the backend saying "still counting", not "nothing to
    // do". A fraction against it is a fraction against a number that hasn't been
    // decided, and it renders as a bar frozen at 0% beside "(0%)" on an
    // operation that is moving. So the readout reports what it knows — how many
    // it has got through — and waits for a denominator before drawing one.
    render({ bytesDone: 0, bytesTotal: 0, filesDone: 17_238, filesTotal: 0 })
    expect(target.querySelectorAll('[role="progressbar"]').length).toBe(0)
    expect(texts('.amount')).toEqual(['17,238'])
    expect(texts('.percent')).toEqual([''])
  })

  it('never shows 100% off a total that only equals the done count because both are zero', () => {
    render({ bytesDone: 0, bytesTotal: 0, filesDone: 0, filesTotal: 0 })
    expect(texts('.percent')).toEqual([''])
  })

  // A single `.gz`: the bar runs on the compressed bytes read, the size shown is
  // the bytes written against an estimated total, and a line says it's an estimate.
  describe('with a file of unknown length', () => {
    const compressedHalfway = { bytesDone: 500, bytesTotal: 1_000, filesDone: 0, filesTotal: 1 }

    it('fills the bar on the compressed side and shows the bytes written against the estimate', () => {
      render({
        ...compressedHalfway,
        bytesPerSecond: 999,
        sizeEstimate: { bytesWritten: 7_610_000_000, bytesTotal: 15_220_000_000, exact: false },
      })
      const sizeBar = target.querySelectorAll('[role="progressbar"]')[0]
      expect(sizeBar.getAttribute('aria-valuenow')).toBe('50')
      expect(sizeBar.getAttribute('aria-valuetext')).toBe('7.6 GB of about 15 GB')
      expect(texts('.amount')[0]).toBe('7.6 GB / ~15 GB')
      expect(texts('.estimate-note')).toEqual(['This is an estimate: we don’t know the exact size yet.'])
      // The rate is the compressed bytes', so it isn't shown as a speed.
      expect(texts('.rate')[0]).toBe('')
    })

    it('shows only what was written while nothing can tell the total yet', () => {
      render({ ...compressedHalfway, sizeEstimate: { bytesWritten: 0, bytesTotal: null, exact: false } })
      expect(texts('.amount')[0]).toBe('0 bytes')
      const sizeBar = target.querySelectorAll('[role="progressbar"]')[0]
      expect(sizeBar.getAttribute('aria-valuetext')).toBe('0 bytes written so far')
    })

    it('drops the note and the ~ once the size is exact', () => {
      render({
        bytesDone: 1_000,
        bytesTotal: 1_000,
        filesDone: 1,
        filesTotal: 1,
        sizeEstimate: { bytesWritten: 4_200, bytesTotal: 4_200, exact: true },
      })
      expect(texts('.amount')[0]).toBe('4.2 kB / 4.2 kB')
      expect(texts('.estimate-note')).toEqual([])
    })
  })

  it('shows both amounts: bytes done/total and files done/total', () => {
    render(halfway)
    expect(texts('.amount')).toEqual(['50 bytes / 200 bytes', '1 / 4'])
  })

  it('coarsens live sizes so digits stop churning, without losing a whole gigabyte', () => {
    // 7.61 GB / 22.66 GB, at 11.96 MB/s. A size column elsewhere keeps its two
    // decimals; a number that changes several times a second doesn't earn them,
    // but it doesn't get to round away the difference between the two either.
    render({ ...halfway, bytesDone: 7_610_000_000, bytesTotal: 22_660_000_000, bytesPerSecond: 11_960_000 })
    expect(texts('.amount')[0]).toBe('7.6 GB / 23 GB')
    expect(texts('.rate')[0]).toBe('12 MB/s')
  })

  it('never prints the same number twice for two different sizes', () => {
    // Pre-fix this read "2 GB / 2 GB (70%)": whole units at every scale, so a
    // 1.7 GB / 2.4 GB transfer showed two identical numbers beside a percentage
    // that contradicted them. Every transfer in the 1-10 GB range hit it.
    render({ ...halfway, bytesDone: 1_700_000_000, bytesTotal: 2_400_000_000 })
    expect(texts('.amount')[0]).toBe('1.7 GB / 2.4 GB')
    expect(texts('.percent')[0]).toBe('(71%)')
  })

  it('shows both rates, and neither before the estimator warms up', () => {
    render({ ...halfway, bytesPerSecond: 1_500_000, filesPerSecond: 27 })
    expect(texts('.rate')).toEqual(['1.5 MB/s', '27 files/s'])

    document.body.innerHTML = ''
    render(halfway)
    expect(texts('.rate')).toEqual(['', ''])
  })

  it('takes the file rate from the catalog, singular included', () => {
    // The marker used to be an English literal in the formatter, so "files/s"
    // shipped to all thirteen locales. It comes from
    // `fileOperations.shared.fileRate` now, which is also where the singular is.
    // A rate rounding to one prints a bare "1", never "1.0": CLDR reads a shown
    // "1.0" as `other` ("1.0 files") while the selector for 1 is `one`, so a
    // tenth here would render "1.0 file/s".
    render({ ...halfway, filesPerSecond: 0.97 })
    expect(texts('.rate')[1]).toBe('1 file/s')

    document.body.innerHTML = ''
    render({ ...halfway, filesPerSecond: 0.4 })
    expect(texts('.rate')[1]).toBe('0.4 files/s')
  })

  it('renders the time left, and keeps the cell in place before an ETA lands', () => {
    render({ ...halfway, etaSeconds: seconds(154) })
    expect(texts('.time')).toEqual(['2m 34s left'])

    document.body.innerHTML = ''
    render(halfway)
    // Present but empty: the cell holds its width so nothing shifts when the
    // estimate arrives.
    expect(texts('.time')).toEqual([''])
  })

  it('says how many are left, in the count row’s noun, beside the time left', () => {
    render({ ...halfway, filesDone: 1_000, filesTotal: 2_312, etaSeconds: seconds(154) })
    expect(texts('.left')).toEqual(['1,312 files left'])
    expect(texts('.time')).toEqual(['2m 34s left'])

    document.body.innerHTML = ''
    render({ ...halfway, filesDone: 3, countKind: 'items', density: 'compact' })
    expect(texts('.left')).toEqual(['1 item left'])
  })

  it('says nothing is left only once there’s a total to count against, and not at the end', () => {
    render({ bytesDone: 0, bytesTotal: 0, filesDone: 17, filesTotal: 0 })
    expect(texts('.left')).toEqual([''])

    document.body.innerHTML = ''
    render({ ...halfway, filesDone: 4 })
    expect(texts('.left')).toEqual([''])
  })

  it('a stall displaces the countdown we no longer believe', () => {
    render({
      ...halfway,
      etaSeconds: seconds(154),
      stall: { stillForSeconds: 45, reason: 'destination', inFlight: 2 },
    })
    expect(texts('.time')).toEqual(['No progress for 45s'])
    expect(target.querySelector('.time')?.classList.contains('stalled')).toBe(true)
  })

  it('says the source has been asked while the first file opens, with how long so far', () => {
    render({ ...halfway, bytesDone: 0, waitLine: { kind: 'opening', forSeconds: 4 } })
    expect(texts('.time')).toEqual(['Waiting for the source to start sending (4s)'])
    expect(target.querySelector('.time')?.classList.contains('stalled')).toBe(false)
  })

  it('shows bytes arriving that the bar cannot count yet', () => {
    render({ ...halfway, bytesDone: 0, waitLine: { kind: 'receiving', bytesPerSecond: 19_000 } })
    expect(texts('.time')).toEqual(['Receiving from the source at 19 kB/s'])
  })

  // #398: the share dropped off the network, and the copy waits for it rather
  // than failing. The line names it, and reads as the row's news.
  it('says which volume the transfer is waiting on to come back', () => {
    render({ ...halfway, waitLine: { kind: 'reconnecting', volumeName: 'Testnas', openByHand: false } })
    expect(texts('.time')).toEqual(['Waiting for Testnas to come back…'])
    expect(target.querySelector('.time')?.classList.contains('stalled')).toBe(true)
  })

  // #2413: two sentences don't fit the time column.
  it('gives the whole line to a share the person has to open again', () => {
    render({ ...halfway, waitLine: { kind: 'reconnecting', volumeName: 'Testnas', openByHand: true } })
    expect(texts('.open-share')).toEqual([
      'Waiting for Testnas to come back. If the server is on, open the share again.',
    ])
    expect(texts('.left, .time')).toEqual([])
  })

  it('gives the whole line to the file an undo waits for, then to how many there are', () => {
    render({ ...halfway, etaSeconds: seconds(8), waitLine: { kind: 'inUse', name: 'photo-005.bin', count: 1 } })
    expect(texts('.in-use')).toEqual(['Waiting for photo-005.bin, which is in use…'])
    expect(texts('.left, .time')).toEqual([])

    document.body.innerHTML = ''
    render({ ...halfway, waitLine: { kind: 'inUse', name: null, count: 1_200 } })
    expect(texts('.in-use')).toEqual(['Waiting for 1,200 items that are in use…'])

    document.body.innerHTML = ''
    render(halfway)
    expect(texts('.in-use')).toEqual([])
  })

  // ERR-BGEKC: the work outgrew the scan's count. The backend raised the totals to
  // what's done, so nothing measures what's left: the bars hold at 99% (#2237), and the
  // line says why, where "0s left" was.
  it('says it found more than first counted once the work outgrows the count, short of 100%', () => {
    render({ bytesDone: 200, bytesTotal: 200, filesDone: 4, filesTotal: 4, outgrewTotals: true })
    expect(texts('.time')).toEqual(['Found more than first counted'])
    expect(texts('.left')).toEqual([''])
    expect(texts('.percent')).toEqual(['(99%)', '(99%)'])
  })

  it('a stall still outranks outgrowing the count', () => {
    render({
      ...halfway,
      outgrewTotals: true,
      stall: { stillForSeconds: 45, reason: 'destination', inFlight: 2 },
    })
    expect(texts('.time')).toEqual(['No progress for 45s'])
  })

  it('a stall still outranks a wait line', () => {
    render({
      ...halfway,
      stall: { stillForSeconds: 45, reason: 'source', inFlight: 1 },
      waitLine: { kind: 'opening', forSeconds: 45 },
    })
    expect(texts('.time')).toEqual(['No progress for 45s'])
  })

  describe('while the operation stands still (#2440)', () => {
    const faded = { bytesPerSecond: bytesPerSecond(1_500_000), filesPerSecond: 27, etaSeconds: seconds(154) }

    it('keeps the numbers in their places, faded out and silent to a screen reader', () => {
      render({ ...halfway, faded })
      const cells = [...target.querySelectorAll('.rate, .eta')]
      expect(texts('.rate, .eta')).toEqual(['1.5 MB/s', '27 files/s', '2m 34s left'])
      expect(cells.map((cell) => cell.classList.contains('faded'))).toEqual([true, true, true])
      expect(cells.map((cell) => cell.getAttribute('aria-hidden'))).toEqual(['true', 'true', 'true'])
    })

    it('shows the numbers in full while it moves', () => {
      render({ ...halfway, ...faded })
      const cells = [...target.querySelectorAll('.rate, .eta')]
      expect(cells.map((cell) => cell.classList.contains('faded'))).toEqual([false, false, false])
      expect(cells.map((cell) => cell.hasAttribute('aria-hidden'))).toEqual([false, false, false])
    })

    it('leaves the notice that takes the time left’s place in full view', () => {
      render({ ...halfway, faded, stall: { stillForSeconds: 29, reason: 'source', inFlight: 1 } })
      expect(texts('.time')).toEqual(['No progress for 29s'])
      expect(target.querySelector('.time .faded')).toBeNull()
      expect(target.querySelector('.time')?.closest('[aria-hidden]')).toBeNull()
    })
  })

  it('labels its rows in BOTH densities, so a queue row is no more of a puzzle than the dialog', () => {
    render(halfway)
    // "Bytes", not "Size": the label pairs with the count bar under it.
    expect(texts('.bar-label')).toEqual(['Bytes', 'Files'])

    document.body.innerHTML = ''
    render({ ...halfway, countKind: 'items' })
    expect(texts('.bar-label')).toEqual(['Bytes', 'Items'])

    // A queue row gets the same two words. Two unlabelled bars side by side read
    // as a puzzle, and the units in the amounts don't answer it fast enough.
    document.body.innerHTML = ''
    render({ ...halfway, density: 'compact' })
    expect(texts('.bar-label')).toEqual(['Bytes', 'Files'])

    document.body.innerHTML = ''
    render({ ...halfway, density: 'compact', countKind: 'items' })
    expect(texts('.bar-label')).toEqual(['Bytes', 'Items'])
  })
})
