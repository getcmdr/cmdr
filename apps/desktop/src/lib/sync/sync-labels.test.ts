import { describe, expect, it } from 'vitest'
import type { PlanAction, Verdict } from '#lib/tauri-commands/sync.js'
import {
  actionGlyph,
  actionWords,
  deviationText,
  guardText,
  isSideProblem,
  problemText,
  refusalText,
  undecidedText,
  verdictWords,
  warningText,
  winningSide,
} from './sync-labels'

describe('actionGlyph', () => {
  it('draws → ← for copies, a leaning × for deletes, = and · for nothing, ? undecided', () => {
    const glyph = (action: PlanAction, verdict: Verdict = 'differs') => actionGlyph({ action, verdict })
    expect(glyph('copyToRight')).toEqual({ icon: 'arrow-right', tone: 'toRight', lean: 'center' })
    expect(glyph('copyToLeft')).toEqual({ icon: 'arrow-left', tone: 'toLeft', lean: 'center' })
    expect(glyph('deleteLeft')).toEqual({ icon: 'x', tone: 'delete', lean: 'left' })
    expect(glyph('deleteRight')).toEqual({ icon: 'x', tone: 'delete', lean: 'right' })
    expect(glyph('nothing', 'equal').icon).toBe('equal')
    expect(glyph('nothing', 'leftNewer').icon).toBe('dot')
    expect(glyph('skip').icon).toBe('dot')
    expect(glyph('undecided')).toEqual({ icon: 'circle-question-mark', tone: 'attention', lean: 'center' })
  })
})

describe('words', () => {
  it('names every action and verdict', () => {
    expect(actionWords('copyToRight')).toBe('Copy to the right')
    expect(actionWords('undecided')).toBe('Not decided')
    expect(verdictWords('typeConflict')).toBe('A file on one side, a folder on the other')
    expect(verdictWords('contentPending')).toBe('Content not compared yet')
  })

  it('says which side wins: the newer copy or the only one', () => {
    expect(winningSide('leftOnly')).toBe('left')
    expect(winningSide('rightNewer')).toBe('right')
    expect(winningSide('differs')).toBeNull()
  })

  it('words a refused action by its typed reason, naming the side', () => {
    expect(refusalText({ type: 'noEntry', side: 'left' })).toBe('There’s nothing on the left to act on.')
    expect(refusalText({ type: 'compareOnly' })).toBe(
      '“Compare only” changes nothing. Pick another mode to copy or delete.',
    )
  })

  it('words a guard refusal with its numbers', () => {
    expect(guardText({ type: 'tooManyRemovals', side: 'right', removing: 1200, total: 2000, limitPercent: 50 })).toBe(
      'This would delete 1,200 of the 2,000 compared items on the right, more than the 50% limit. Check what would be deleted before you start.',
    )
    expect(guardText({ type: 'rootInsideRoute', side: 'right', route: 'archive' })).toBe(
      'The right folder is inside an archive, which a sync never writes to.',
    )
  })

  it('leaves out the warnings the review already shows as groups', () => {
    expect(warningText({ type: 'olderOverwritesNewer', count: 3 })).toBeNull()
    expect(warningText({ type: 'permanentDeletes', side: 'right', count: 3 })).toBeNull()
    expect(warningText({ type: 'unreadableFolders', count: 2 })).toBe(
      '2 folders couldn’t be read, so their files are left alone.',
    )
  })

  it('tells a side problem from the rest, and never says "error" or "failed"', () => {
    expect(isSideProblem({ type: 'rootUnreadable', side: 'left', error: { type: 'notFound' } as never })).toBe(true)
    expect(isSideProblem({ type: 'busy' })).toBe(false)
    for (const text of [
      problemText({ type: 'internal', detail: 'x' }),
      problemText({ type: 'couldntStart', error: {} as never }),
    ]) {
      expect(text.toLowerCase()).not.toMatch(/error|failed/)
    }
  })

  it('says why a run with two look-alike files can’t start, where trying again would never help', () => {
    const text = problemText({
      type: 'couldntStart',
      error: { type: 'shares_its_name', path: '/Volumes/archive/letters/caf\u00e9.txt' },
    })
    expect(text).toContain('two items called “caf\u00e9.txt”')
    expect(text).toContain('connect to it directly')
    expect(text).not.toContain('Try again')
  })

  it('says why two folders that may be one through a link can’t start, where trying again would never help', () => {
    const text = problemText({
      type: 'couldntStart',
      error: {
        type: 'destination_inside_source',
        source: '/Volumes/docs/way-in',
        destination: '/Volumes/docs/letters',
      },
    })
    expect(text).toContain('a link that may lead into the other')
    expect(text).not.toContain('Try again')
  })
})

describe('picking past the mode’s promise', () => {
  it('says which promise the person’s changes break, and why', () => {
    expect(deviationText({ mode: 'updateRight', removes: 3, copiesToLeft: 0, unmirrored: 0 })).toBe(
      'Your changes delete 3 items, and Update → on its own never deletes.',
    )
    expect(deviationText({ mode: 'updateRight', removes: 1, copiesToLeft: 1_204, unmirrored: 0 })).toBe(
      'Your changes delete 1 item, and Update → on its own never deletes. Your changes copy 1,204 items to the left, so the left side changes too.',
    )
    expect(deviationText({ mode: 'bothWays', removes: 2, copiesToLeft: 0, unmirrored: 0 })).toBe(
      'Your changes delete 2 items, and Both ways on its own never deletes.',
    )
    expect(deviationText({ mode: 'mirrorRight', removes: 0, copiesToLeft: 0, unmirrored: 1 })).toBe(
      'Because of your change to 1 item, the right side won’t be an exact copy of the left.',
    )
  })

  it('shows the deviation on the review as its warning', () => {
    const deviation = { mode: 'mirrorRight', removes: 0, copiesToLeft: 0, unmirrored: 5 } as const
    expect(warningText({ type: 'modeDeviation', ...deviation })).toBe(deviationText(deviation))
  })

  it('says why a row is undecided', () => {
    expect(undecidedText('rightIsNewer')).toBe('The right file is newer, so copying would replace it with an older one')
    expect(undecidedText('notComparedYet')).toBe('Their contents haven’t been compared yet')
    expect(undecidedText('folderNotRead')).toBe('A folder here couldn’t be read, so Cmdr can’t see what’s in it')
    expect(undecidedText('nameOutOfReach')).toBe(
      'This computer can’t open an item with this name on one side, so Cmdr leaves this row as it is',
    )
  })
})
