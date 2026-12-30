/**
 * Unit tests for the pure operation-log label mapping. Every enum variant maps to
 * a resolved English catalog string, and the summary formats from kind + count via
 * ICU plural (thousands separator on the count). Exhaustive by construction — a new
 * enum variant would fail to compile in the source switch, and any missing case
 * here would surface as a wrong string.
 */

import { describe, it, expect } from 'vitest'
import { tString } from '#lib/intl/messages.svelte.js'
import type { MessageKey } from '#lib/intl/keys.gen.js'
import type {
  ArchiveSubkind,
  ExecutionStatus,
  Initiator,
  NotRollbackableReason,
  OpKind,
  RollbackRefusal,
  RollbackState,
} from '#lib/ipc/bindings.js'
import {
  operationSummary,
  initiatorLabel,
  executionStatusLabel,
  rollbackStateLabel,
  rollbackRefusalNotice,
  rowRollbackAction,
  rowStandingNotice,
  rollbackAction,
  rollbackActionLabel,
  selectedCountText,
  partiallyRolledBackSummary,
  coverageNotice,
  cutOffLine,
} from './operation-log-labels'

/** A finished operation that did everything it planned. */
function summaryOf(kind: OpKind, archiveSubkind: ArchiveSubkind | null, itemCount: number): string {
  return operationSummary({
    kind,
    archiveSubkind,
    itemCount,
    itemsDone: itemCount,
    itemsSkipped: 0,
    originalsKept: 0,
    executionStatus: 'done',
  })
}

/** An operation in `rollbackState`, with something back if it's a partial one. */
const standing = (rollbackState: RollbackState) => ({ rollbackState, nothingRolledBack: false })
const notable = (rollbackState: RollbackState, notRollbackableReason: NotRollbackableReason | null, kind: OpKind) => ({
  ...standing(rollbackState),
  notRollbackableReason,
  kind,
})

describe('cutOffLine', () => {
  const copy = { kind: 'copy', archiveSubkind: null } as const
  const cutOff = { inSync: false, name: null, items: 3, to: null }

  it('words what a crash cut off as the message after it does', () => {
    expect(cutOffLine({ ...copy, cutOff })).toBe('Copying: 3 items')
    expect(cutOffLine({ kind: 'archiveEdit', archiveSubkind: 'compress', cutOff })).toBe('Compressing: 3 items')
    const sides = { inSync: true, name: '~/Photos', items: null, to: 'Backup/Photos' }
    expect(cutOffLine({ ...copy, cutOff: sides })).toBe('Synchronizing: ~/Photos, to Backup/Photos')
  })

  it('leaves every other operation to its count', () => {
    expect(cutOffLine({ ...copy, cutOff: null })).toBeNull()
    expect(cutOffLine({ ...copy, cutOff: { ...cutOff, items: null } })).toBeNull()
  })
})

describe('operationSummary', () => {
  it('counts what a finished operation did, and says the skipped ones beside it', () => {
    const copy = { kind: 'copy', archiveSubkind: null, itemCount: 2, itemsDone: 2, executionStatus: 'done' } as const
    expect(operationSummary({ ...copy, itemsSkipped: 4 })).toBe('Copied 2 items (4 skipped)')
    expect(operationSummary({ ...copy, itemsSkipped: 1_234 })).toBe('Copied 2 items (1,234 skipped)')
    expect(operationSummary({ ...copy, itemsSkipped: 0 })).toBe('Copied 2 items')
  })

  it('counts what an undo brought back, whose planned count has the ones it left alone too', () => {
    const undo = { kind: 'move', archiveSubkind: null, itemCount: 5, itemsDone: 3, executionStatus: 'done' } as const
    expect(operationSummary({ ...undo, itemsSkipped: 2 })).toBe('Moved 3 items (2 skipped)')
  })

  it('says what a move only copied, until those originals are gone', () => {
    const move = {
      kind: 'move',
      archiveSubkind: null,
      itemCount: 5,
      itemsDone: 5,
      itemsSkipped: 0,
      executionStatus: 'done',
    } as const
    expect(operationSummary({ ...move, originalsKept: 2 })).toBe('Moved 3 items, copied 2')
    expect(operationSummary({ ...move, originalsKept: 5 })).toBe('Copied 5 items')
    expect(operationSummary({ ...move, originalsKept: 0 })).toBe('Moved 5 items')
    expect(operationSummary({ ...move, itemsSkipped: 1, originalsKept: 2 })).toBe('Moved 3 items, copied 2 (1 skipped)')
  })

  it('keeps the count of a row from before the log knew what was skipped, and claims nothing', () => {
    // Its `itemsDone` can't be trusted either: a finished delete once wrote 0.
    const old = { kind: 'delete', archiveSubkind: null, itemCount: 6, itemsDone: 0, executionStatus: 'done' } as const
    expect(operationSummary({ ...old, itemsSkipped: null })).toBe('Deleted 6 items')
  })

  it('reports what a canceled copy actually copied, and that it was canceled', () => {
    // Regression: a copy canceled about 30 items in read "Copied 1,200 items", the planned count.
    const summary = operationSummary({
      kind: 'copy',
      archiveSubkind: null,
      itemCount: 1_200,
      itemsDone: 30,
      itemsSkipped: 7,
      originalsKept: 0,
      executionStatus: 'canceled',
    })
    expect(summary).toBe('Copied 30 items, then canceled (1,200 planned)')
  })

  it('reports what an operation that stopped on a problem got done', () => {
    const summary = operationSummary({
      kind: 'move',
      archiveSubkind: null,
      itemCount: 1_200,
      itemsDone: 1,
      itemsSkipped: null,
      originalsKept: 0,
      executionStatus: 'failed',
    })
    expect(summary).toBe('Moved 1 item, then stopped (1,200 planned)')
  })

  it('never reads a partly done operation as one that did everything', () => {
    const summary = operationSummary({
      kind: 'copy',
      archiveSubkind: null,
      itemCount: 700,
      itemsDone: 696,
      itemsSkipped: 4,
      originalsKept: 0,
      executionStatus: 'partlyDone',
    })
    expect(summary).toBe('Copied 696 items, then stopped (700 planned)')
  })

  it('names the file that was edited in another app', () => {
    const edit = {
      kind: 'edit',
      archiveSubkind: null,
      itemCount: 1,
      itemsDone: 1,
      itemsSkipped: 0,
      executionStatus: 'done',
    } as const
    expect(operationSummary({ ...edit, editedFile: 'site.conf' })).toBe('Edited site.conf')
    expect(operationSummary({ ...edit, editedFile: null })).toBe('Edited a file in another app')
  })

  it('never says an archive was edited by an edit that ended early', () => {
    // An edit rewrites the zip in one go at its end, so a delete canceled inside one changed nothing.
    // It read "Edited an archive, then canceled (0 planned)".
    const summary = (executionStatus: ExecutionStatus) =>
      operationSummary({
        kind: 'archiveEdit',
        archiveSubkind: 'edit',
        itemCount: 0,
        itemsDone: 0,
        itemsSkipped: 0,
        originalsKept: 0,
        executionStatus,
      })
    expect(summary('canceled')).toBe('Canceled editing an archive')
    expect(summary('failed')).toBe('Couldn’t finish editing an archive')
    expect(summary('done')).toBe('Edited an archive')
  })

  it('keeps the planned count for an operation still under way', () => {
    for (const executionStatus of ['queued', 'running'] as const) {
      const summary = operationSummary({
        kind: 'copy',
        archiveSubkind: null,
        itemCount: 5,
        itemsDone: 2,
        itemsSkipped: null,
        originalsKept: 0,
        executionStatus,
      })
      expect(summary).toBe('Copied 5 items')
    }
  })

  it('formats each op kind from the typed kind + count', () => {
    expect(summaryOf('copy', null, 3)).toBe('Copied 3 items')
    expect(summaryOf('move', null, 3)).toBe('Moved 3 items')
    expect(summaryOf('delete', null, 3)).toBe('Deleted 3 items')
    expect(summaryOf('trash', null, 3)).toBe('Moved 3 items to the trash')
    expect(summaryOf('rename', null, 3)).toBe('Renamed 3 items')
    expect(summaryOf('createFolder', null, 1)).toBe('Created 1 folder')
    expect(summaryOf('createFile', null, 1)).toBe('Created 1 file')
  })

  it('resolves the archive_edit subkind (compress vs edit vs extract)', () => {
    expect(summaryOf('archiveEdit', 'compress', 5)).toBe('Compressed 5 items')
    expect(summaryOf('archiveEdit', 'edit', 1)).toBe('Edited an archive')
    expect(summaryOf('archiveEdit', 'extract', 1)).toBe('Extracted an archive')
    // A missing/unknown subkind falls back to the generic archive-edit label.
    expect(summaryOf('archiveEdit', null, 1)).toBe('Edited an archive')
  })

  it('uses the singular plural branch and a thousands separator', () => {
    expect(summaryOf('copy', null, 1)).toBe('Copied 1 item')
    expect(summaryOf('delete', null, 1_234)).toBe('Deleted 1,234 items')
    expect(summaryOf('tag', null, 1)).toBe('Changed the tags on 1 item')
    expect(summaryOf('attributes', null, 1_234)).toBe('Changed the attributes of 1,234 items')
    expect(summaryOf('edit', null, 1)).toBe('Edited a file in another app')
  })

  it('covers every OpKind (no unmapped kind)', () => {
    const kinds: OpKind[] = [
      'copy',
      'move',
      'delete',
      'trash',
      'rename',
      'createFolder',
      'createFile',
      'archiveEdit',
      'tag',
      'attributes',
      'edit',
    ]
    for (const kind of kinds) expect(summaryOf(kind, null, 2)).toBeTruthy()
    const subkinds: ArchiveSubkind[] = ['compress', 'edit', 'extract']
    for (const sub of subkinds) expect(summaryOf('archiveEdit', sub, 2)).toBeTruthy()
  })
})

describe('enum labels', () => {
  it('maps every initiator', () => {
    const cases: Record<Initiator, string> = {
      user: 'You',
      aiClient: 'AI client',
      agent: 'Agent',
      // Mixed provenance: the agent proposed the batch, the user retyped a name in the review.
      // It has to read differently from plain `agent`, or the log credits the agent either way.
      agentEdited: 'Agent, with your edits',
    }
    for (const [value, label] of Object.entries(cases)) {
      expect(initiatorLabel(value as Initiator)).toBe(label)
    }
  })

  it('maps every execution status, avoiding "failed"', () => {
    const cases: Record<ExecutionStatus, string> = {
      queued: 'Queued',
      running: 'Running',
      done: 'Finished',
      partlyDone: 'Didn’t finish',
      failed: 'Didn’t finish',
      canceled: 'Canceled',
    }
    for (const [value, label] of Object.entries(cases)) {
      expect(executionStatusLabel(value as ExecutionStatus)).toBe(label)
    }
  })

  it('maps every rollback state', () => {
    const cases: Record<RollbackState, string> = {
      notRollbackable: 'Can’t roll back',
      rollbackable: 'Can roll back',
      rollingBack: 'Rolling back',
      rolledBack: 'Rolled back',
      partiallyRolledBack: 'Partly rolled back',
    }
    for (const [value, label] of Object.entries(cases)) {
      expect(rollbackStateLabel(standing(value as RollbackState))).toBe(label)
    }
  })
})

describe('rollbackRefusalNotice', () => {
  it('gives every refusal its own sentence', () => {
    const cases: [RollbackRefusal, string][] = [
      [{ kind: 'unknownOperation' }, 'This operation isn’t in your history anymore.'],
      [{ kind: 'alreadyRollingBack' }, 'This one is already rolling back. Watch it in the queue.'],
      [{ kind: 'alreadyRolledBack' }, 'This one is already back the way it was.'],
      [
        { kind: 'isARollback' },
        'This one undid another operation, and an undo doesn’t get undone in turn. The operation it undid is still in the log.',
      ],
      [
        { kind: 'volumeUnavailable', detail: { volumeId: 'smb-nas' } },
        'Connect the drive this operation used, then try again.',
      ],
      [{ kind: 'selection', detail: 'nothingSelected' }, 'Select at least one item to roll back.'],
      [
        { kind: 'selection', detail: 'summaryNotBuilt' },
        'Cmdr is still reading this operation’s items. Try again in a moment.',
      ],
      [
        { kind: 'selection', detail: 'tooManyToggles' },
        'That’s more items than Cmdr can select one by one. Select a folder instead.',
      ],
    ]
    for (const [refusal, notice] of cases) {
      expect(tString(rollbackRefusalNotice(refusal))).toBe(notice)
    }
  })

  it('falls back to a reason-free line when the press never reached the backend', () => {
    expect(tString(rollbackRefusalNotice(null))).toBe('Cmdr couldn’t start the rollback. Try again in a moment.')
  })

  it('says WHY an operation is beyond reversing, one reason at a time', () => {
    // The whole point of the split: a merge, an overwrite, and a permanent delete
    // are three different situations, and one shared sentence left the user guessing
    // whether they had done something wrong.
    const cases: [NotRollbackableReason, string][] = [
      [
        'overwrote',
        'This operation replaced files that were already there. Cmdr doesn’t keep copies of what it replaces, so the originals can’t come back.',
      ],
      ['permanentDelete', 'A permanent delete leaves nothing to put back.'],
      [
        'archiveOverwrite',
        'This archive replaced an older one with the same name. Cmdr doesn’t keep copies of what it replaces, so the older one can’t come back.',
      ],
      ['zipEditUnsupported', 'Cmdr can’t undo changes made inside an archive yet.'],
      [
        'journalIncomplete',
        'Cmdr’s record of this operation isn’t complete, so rolling it back could touch the wrong files.',
      ],
      [
        'directoryMerge',
        'This move merged the folder into one that was already there. Cmdr can’t tell which files came along and which were already inside, so there’s no safe way back.',
      ],
      [
        'stagedConflictResolved',
        'This move ran into a name that was already taken and asked what to do about it. That answer is part of the result now, so there’s no single way back.',
      ],
      [
        'trashLocationUnknown',
        'The system didn’t say where in the trash these items went, so Cmdr can’t put them back. You can still restore them from the trash yourself.',
      ],
      [
        'mayBeDeletedForGood',
        'Windows didn’t say where it put some of these items, so they may be deleted for good and Cmdr can’t put them back. Look in the Recycle Bin.',
      ],
      ['nothingToUndo', 'This operation didn’t change anything, so there’s nothing to roll back.'],
      [
        'originalTooBig',
        'This file was too big for Cmdr to keep the version from before your edits, so there’s nothing to put back.',
      ],
      ['originalsOff', 'Keeping originals was off when you edited this file, so there’s nothing to put back.'],
      [
        'originalNoLongerKept',
        'Cmdr no longer has the version from before your edits, so there’s nothing to put back.',
      ],
    ]
    for (const [reason, notice] of cases) {
      expect(tString(rollbackRefusalNotice({ kind: 'notRollbackable', detail: reason }))).toBe(notice)
    }
  })

  it('never blames the user or reaches for the words this app doesn’t use', () => {
    const reasons: NotRollbackableReason[] = [
      'overwrote',
      'permanentDelete',
      'archiveOverwrite',
      'zipEditUnsupported',
      'journalIncomplete',
      'directoryMerge',
      'stagedConflictResolved',
      'trashLocationUnknown',
      'mayBeDeletedForGood',
      'nothingToUndo',
      'originalTooBig',
      'originalsOff',
      'originalNoLongerKept',
    ]
    for (const reason of reasons) {
      const sentence = tString(rollbackRefusalNotice({ kind: 'notRollbackable', detail: reason })).toLowerCase()
      for (const banned of ['error', 'failed', 'invalid', 'you should have']) {
        expect(sentence).not.toContain(banned)
      }
    }
  })
})

describe('an operation whose rollback skipped everything', () => {
  const nothingBack = { rollbackState: 'partiallyRolledBack', nothingRolledBack: true } as const

  it('says nothing came back, never that part of it did, and never that it can’t', () => {
    expect(rollbackStateLabel(nothingBack)).toBe('Nothing rolled back')
    expect(
      tString(rowStandingNotice({ ...nothingBack, notRollbackableReason: null, kind: 'copy' }) as MessageKey),
    ).toBe(
      'Cmdr skipped everything it wasn’t sure about, so nothing was rolled back. Rolling back again takes another pass and skips anything Cmdr still isn’t sure about.',
    )
  })

  it('offers a whole new try, since there’s no “rest” yet', () => {
    expect(rowRollbackAction(nothingBack)).toBe('start')
    expect(rollbackAction(nothingBack, null, false)).toEqual({ action: { kind: 'all' }, disabled: false })
    expect(rollbackAction(nothingBack, { selected: 4, selectable: 4, housekeepingWaiting: 0 }, false)).toEqual({
      action: { kind: 'selected', count: 4, rest: false, subset: false },
      disabled: false,
    })
  })

  it('still counts what was skipped', () => {
    expect(partiallyRolledBackSummary({ rolledBack: 0, heldBack: 2, selectable: 2 }, true)).toBe(
      'Cmdr skipped 2 items it wasn’t sure about.',
    )
  })
})

describe('rowRollbackAction', () => {
  it('offers a press on exactly the states the backend gate admits', () => {
    // Mirrors `check_rollbackable` (`crates/cmdr-operation-log/src/rollback.rs`) arm for arm. Offering
    // one on any other state would be a button whose only possible answer is a refusal.
    const cases: Record<RollbackState, 'start' | 'rest' | null> = {
      rollbackable: 'start',
      partiallyRolledBack: 'rest',
      notRollbackable: null,
      rollingBack: null,
      rolledBack: null,
    }
    for (const [state, action] of Object.entries(cases)) {
      expect(rowRollbackAction(standing(state as RollbackState))).toBe(action)
    }
  })
})

describe('rollbackAction', () => {
  const tally = (selected: number, selectable: number, housekeepingWaiting = 0) => ({
    selected,
    selectable,
    housekeepingWaiting,
  })

  it('offers nothing where the backend gate offers nothing, whatever the tree says', () => {
    for (const state of ['notRollbackable', 'rollingBack', 'rolledBack'] as const) {
      expect(rollbackAction(standing(state), tally(3, 3), true)).toBeNull()
    }
  })

  it('counts the checked items on a fresh rollback, untouched or narrowed', () => {
    expect(rollbackAction(standing('rollbackable'), tally(12, 12), false)).toEqual({
      action: { kind: 'selected', count: 12, rest: false, subset: false },
      disabled: false,
    })
    expect(rollbackAction(standing('rollbackable'), tally(3, 12), true)).toEqual({
      action: { kind: 'selected', count: 3, rest: false, subset: true },
      disabled: false,
    })
  })

  it('rolls back "the rest" of a partly reversed operation until the person narrows it', () => {
    expect(rollbackAction(standing('partiallyRolledBack'), tally(4, 4), false)).toEqual({
      action: { kind: 'rest' },
      disabled: false,
    })
    expect(rollbackAction(standing('partiallyRolledBack'), tally(1, 4), true)).toEqual({
      action: { kind: 'selected', count: 1, rest: true, subset: true },
      disabled: false,
    })
  })

  it('disables the press at 0 of M, the one state it can’t help', () => {
    expect(rollbackAction(standing('rollbackable'), tally(0, 5), true)?.disabled).toBe(true)
    expect(rollbackAction(standing('partiallyRolledBack'), tally(0, 5), true)?.disabled).toBe(true)
  })

  it('never strands an operation at 0 of 0: the whole-operation press sweeps what’s left', () => {
    // A copied folder held back while a file sat in it, now empty: nothing to check, but a
    // pass with no selection removes it.
    expect(rollbackAction(standing('rollbackable'), tally(0, 0, 1), false)).toEqual({
      action: { kind: 'all' },
      disabled: false,
    })
    expect(rollbackAction(standing('partiallyRolledBack'), tally(0, 0, 1), true)).toEqual({
      action: { kind: 'rest' },
      disabled: false,
    })
  })

  it('works as it always did while the tree can’t be read', () => {
    expect(rollbackAction(standing('rollbackable'), null, false)).toEqual({ action: { kind: 'all' }, disabled: false })
    expect(rollbackAction(standing('partiallyRolledBack'), null, false)).toEqual({
      action: { kind: 'rest' },
      disabled: false,
    })
  })
})

describe('rollbackActionLabel and selectedCountText', () => {
  it('words each press, with thousands separators on the count', () => {
    expect(rollbackActionLabel({ kind: 'all' })).toBe('Roll back')
    expect(rollbackActionLabel({ kind: 'rest' })).toBe('Roll back the rest')
    expect(rollbackActionLabel({ kind: 'selected', count: 1_234, rest: false, subset: true })).toBe(
      'Roll back selected (1,234)',
    )
  })

  it('says how many of the reversible items are checked', () => {
    expect(selectedCountText({ selected: 3, selectable: 12 })).toBe('3 of 12 selected')
    expect(selectedCountText({ selected: 1_000, selectable: 2_000_000 })).toBe('1,000 of 2,000,000 selected')
  })
})

describe('rowStandingNotice', () => {
  it('explains the states whose badge leaves a person guessing, and stays quiet on the rest', () => {
    // A partly-reversed operation is the one someone lands on after cancelling a reversal:
    // some files came back, some didn't, and the badge alone says neither.
    expect(tString(rowStandingNotice(notable('partiallyRolledBack', null, 'copy')) as MessageKey)).toBe(
      'Cmdr rolled back what it could and left the rest as it was. Rolling back the rest takes another pass and skips anything Cmdr still isn’t sure about.',
    )
    expect(tString(rowStandingNotice(notable('notRollbackable', 'permanentDelete', 'delete')) as MessageKey)).toBe(
      'A permanent delete leaves nothing to put back.',
    )
    // A not-rollbackable operation with no recorded reason is one still running; a
    // dangling label would be worse than silence.
    expect(rowStandingNotice(notable('notRollbackable', null, 'copy'))).toBeNull()
    expect(rowStandingNotice(notable('rollingBack', null, 'copy'))).toBeNull()
    expect(rowStandingNotice(notable('rolledBack', null, 'copy'))).toBeNull()
  })

  it('says what rolling back does to the selected items, by what the reversal does', () => {
    const cases: [OpKind, string][] = [
      ['copy', 'Rolling back deletes the selected copies. The originals stay where they are.'],
      ['createFolder', 'Rolling back deletes the selected items this operation created.'],
      ['move', 'Rolling back moves the selected items back where they came from.'],
      ['trash', 'Rolling back moves the selected items back where they came from.'],
      ['rename', 'Rolling back gives the selected items their old names back.'],
      ['tag', 'Rolling back gives the selected items the tags they had before.'],
      ['attributes', 'Rolling back gives the selected items the attributes they had before.'],
      ['edit', 'Rolling back restores the version from before your edits.'],
    ]
    for (const [kind, sentence] of cases) {
      expect(tString(rowStandingNotice(notable('rollbackable', null, kind)) as MessageKey)).toBe(sentence)
    }
    // Undoing a move takes nothing away, so its sentence must not say it does.
    expect(tString(rowStandingNotice(notable('rollbackable', null, 'move')) as MessageKey)).not.toContain('delete')
  })

  it('promises no more than the engine delivers: another pass may skip again', () => {
    // A reversal lands partial for two reasons the UI can't tell apart: a cancel
    // midway, and items the engine couldn't verify (which a second pass skips
    // again). Copy that promised completion would be wrong half the time.
    const sentence = tString(
      rowStandingNotice(notable('partiallyRolledBack', null, 'move')) as MessageKey,
    ).toLowerCase()
    expect(sentence).toContain('skips')
    for (const banned of ['error', 'failed', 'will finish', 'completely']) {
      expect(sentence).not.toContain(banned)
    }
  })
})

describe('coverageNotice', () => {
  it('says an interrupted operation may not be fully recorded, and stays quiet on search-only gaps', () => {
    expect(tString(coverageNotice('interrupted') as MessageKey)).toBe(
      'Cmdr quit before this operation finished, so it may not have recorded everything the operation did. Rolling back reaches only what it recorded.',
    )
    for (const reason of [
      'capped',
      'indexAbsent',
      'indexStale',
      'volumeNotLive',
      'searchRowIncomplete',
      null,
    ] as const) {
      expect(coverageNotice(reason)).toBeNull()
    }
  })
})

describe('partiallyRolledBackSummary', () => {
  it('says what came back, what was skipped, and what still waits, from the counts', () => {
    // `selectable` counts held-back items too (they still await reversal), so what waits
    // untouched is the difference.
    expect(partiallyRolledBackSummary({ rolledBack: 4, heldBack: 2, selectable: 4 }, false)).toBe(
      '4 items are back the way they were. Cmdr skipped 2 items it wasn’t sure about. 2 items haven’t been rolled back yet.',
    )
  })

  it('leaves out a sentence with nothing to count, and the singular reads as one', () => {
    expect(partiallyRolledBackSummary({ rolledBack: 1, heldBack: 0, selectable: 1 }, false)).toBe(
      '1 item is back the way it was. 1 item hasn’t been rolled back yet.',
    )
    expect(partiallyRolledBackSummary({ rolledBack: 1_500, heldBack: 1, selectable: 1 }, false)).toBe(
      '1,500 items are back the way they were. Cmdr skipped 1 item it wasn’t sure about.',
    )
  })

  it('gives way to the fixed sentence when there’s nothing to count', () => {
    expect(partiallyRolledBackSummary({ rolledBack: 0, heldBack: 0, selectable: 0 }, false)).toBeNull()
  })

  it('never calls files skipped that are home beside their moved copies', () => {
    expect(partiallyRolledBackSummary({ rolledBack: 0, heldBack: 60, selectable: 60 }, false)).toBeNull()
  })
})
