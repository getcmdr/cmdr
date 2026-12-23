/**
 * The pane work a settled transfer runs, on its own.
 *
 * This is the module an adopted view is deliberately built without, so it is
 * worth pinning what it does when it IS wired up: the fresh-versus-stale rule
 * that decides whether a selection may be touched, and the per-operation-type
 * refresh fan-out. Feeding it a birth-props getter and two fake panes is the
 * whole setup — no dialog, no Svelte component.
 */

import { describe, it, expect, vi, beforeEach } from 'vitest'
import { createTransferPaneEffects } from './transfer-pane-effects'
import { refreshListing } from '#lib/tauri-commands/index.js'
import type { FilePaneAPI } from '../types'
import { createOperationHold, type OperationHold } from './operation-hold.svelte'
import type { TransferProgressPropsData } from '../dialogs/dialog-props'

vi.mock('#lib/tauri-commands/index.js', () => ({ refreshListing: vi.fn(() => Promise.resolve()) }))

const BIRTH_FOLDER = '/Users/me/photos'

function makePaneRef(currentPath: string, listingId: string, snapshot: OperationHold = null) {
  const spies = {
    clearSelection: vi.fn(),
    selectAll: vi.fn(),
    snapshotSelectionForOperation: vi.fn(() => Promise.resolve()),
    clearOperationSnapshot: vi.fn((): OperationHold => snapshot),
    getListingId: vi.fn(() => listingId),
    getCurrentPath: vi.fn(() => currentPath),
    refreshVolumeSpace: vi.fn(() => Promise.resolve()),
  }
  return { ref: spies as unknown as FilePaneAPI, spies }
}

/** A move the RIGHT pane started, going left. */
function moveProps(): TransferProgressPropsData {
  return {
    initiator: 'user',
    operationType: 'move',
    sourcePaths: [`${BIRTH_FOLDER}/a.jpg`],
    sourceFolderPath: BIRTH_FOLDER,
    sourcePaneSide: 'right',
    destinationPath: '/Users/me/backup',
    direction: 'left',
    previewId: null,
    sourceVolumeId: 'root',
    duplicateFollowUp: 'nothing',
  }
}

function makeEffects(sourcePaneAt: string, snapshot: OperationHold = null) {
  const right = makePaneRef(sourcePaneAt, 'listing-right', snapshot)
  const left = makePaneRef('/Users/me/backup', 'listing-left')
  let props: TransferProgressPropsData | null = moveProps()
  const effects = createTransferPaneEffects(
    { getLeftPaneRef: () => left.ref, getRightPaneRef: () => right.ref },
    () => props,
  )
  return { effects, right, left, settle: () => (props = null) }
}

beforeEach(() => {
  vi.clearAllMocks()
})

describe('the source pane still shows the folder the operation was born in', () => {
  it('drops the snapshot and the selection when the transfer settles', () => {
    const { effects, right } = makeEffects(BIRTH_FOLDER)

    effects.clearSourcePaneAfterTransfer()

    expect(right.spies.clearOperationSnapshot).toHaveBeenCalled()
    expect(right.spies.clearSelection).toHaveBeenCalled()
  })

  it('re-selects the survivors after a cancelled move that had selected everything', () => {
    const { effects, right } = makeEffects(BIRTH_FOLDER, 'all')

    effects.adjustSelectionAfterCancel('move')

    expect(right.spies.selectAll).toHaveBeenCalled()
  })

  it('leaves a cancelled Change attributes run alone: it changed items in place, the rows still hold', () => {
    const { effects, right } = makeEffects(BIRTH_FOLDER, 'all')

    effects.adjustSelectionAfterCancel('attributes')

    expect(right.spies.selectAll).not.toHaveBeenCalled()
    expect(right.spies.clearSelection).not.toHaveBeenCalled()
  })

  it('leaves a cancelled COPY alone: the source listing never changed', () => {
    const { effects, right } = makeEffects(BIRTH_FOLDER, 'all')

    effects.adjustSelectionAfterCancel('copy')

    expect(right.spies.selectAll).not.toHaveBeenCalled()
    expect(right.spies.clearSelection).not.toHaveBeenCalled()
  })
})

describe('a tool selected something else in the source pane meanwhile', () => {
  // Clearing it left the pane's cursor as the next tool's target: a `delete` of a file nobody named.
  it.each(['settles', 'is cancelled'])('leaves that selection alone when the transfer %s', (how) => {
    const { effects, right } = makeEffects(BIRTH_FOLDER, 'released')

    if (how === 'settles') effects.clearSourcePaneAfterTransfer()
    else effects.adjustSelectionAfterCancel('move')

    expect(right.spies.clearOperationSnapshot).toHaveBeenCalledOnce()
    expect(right.spies.clearSelection).not.toHaveBeenCalled()
    expect(right.spies.selectAll).not.toHaveBeenCalled()
  })
})

describe('the source pane left the folder and came back while the operation ran', () => {
  /** The pane's own hold behind the fake: begun with the operation, dropped as the pane left. */
  function returned() {
    const { effects, right } = makeEffects(BIRTH_FOLDER)
    const hold = createOperationHold({ invalidateWork: vi.fn() })
    right.spies.snapshotSelectionForOperation.mockImplementation(() => {
      hold.begin()
      hold.fill(['a.jpg'])
      return Promise.resolve()
    })
    right.spies.clearOperationSnapshot.mockImplementation(() => hold.end())
    effects.snapshotSourcePaneSelection()
    hold.drop()
    return { effects, right }
  }

  it.each(['settles', 'is cancelled'])('leaves what was selected since when the transfer %s', (how) => {
    const { effects, right } = returned()

    if (how === 'settles') effects.clearSourcePaneAfterTransfer()
    else effects.adjustSelectionAfterCancel('move')

    expect(right.spies.clearSelection).not.toHaveBeenCalled()
    expect(right.spies.selectAll).not.toHaveBeenCalled()
  })

  // A background start never held the selection: it drops the one the press was on.
  it('still drops the selection a background start was pressed on', () => {
    const { effects, right } = returned()

    effects.dropSelectionAtBackgroundStart()

    expect(right.spies.clearSelection).toHaveBeenCalledOnce()
  })
})

describe('the source pane has navigated since', () => {
  // The selection there is one the user made somewhere else, and this operation
  // has no business clearing or restoring it.
  it('touches no selection when the transfer settles', () => {
    const { effects, right } = makeEffects('/Users/me/somewhere-else')

    effects.clearSourcePaneAfterTransfer()
    effects.adjustSelectionAfterCancel('move')
    effects.dropSelectionAtBackgroundStart()

    expect(right.spies.clearOperationSnapshot).not.toHaveBeenCalled()
    expect(right.spies.clearSelection).not.toHaveBeenCalled()
    expect(right.spies.selectAll).not.toHaveBeenCalled()
  })
})

describe('refreshing panes after a transfer', () => {
  it.each([true, false])(
    'refreshes the source of a copy only when it also receives the duplicate: %s',
    (sameFolder) => {
      const right = makePaneRef(BIRTH_FOLDER, 'source-listing')
      const destination = sameFolder ? BIRTH_FOLDER : '/Users/me/backup'
      const left = makePaneRef(destination, 'destination-listing')
      const props = { ...moveProps(), operationType: 'copy' as const, destinationPath: destination }
      const effects = createTransferPaneEffects(
        { getLeftPaneRef: () => left.ref, getRightPaneRef: () => right.ref },
        () => props,
      )

      effects.refreshPanesAfterTransfer()

      expect(vi.mocked(refreshListing).mock.calls).toEqual(
        sameFolder
          ? [
              ['destination-listing', false],
              ['source-listing', false],
            ]
          : [['destination-listing', false]],
      )
    },
  )

  it('re-reads both listings for a move, since the source lost rows too', () => {
    const { effects } = makeEffects(BIRTH_FOLDER)

    effects.refreshPanesAfterTransfer()

    expect(refreshListing).toHaveBeenCalledWith('listing-left', false)
    expect(refreshListing).toHaveBeenCalledWith('listing-right', false)
  })

  // A cancelled 200,000-file move that moved nothing re-read the whole source
  // folder (6 s) for no change (#1978). The watcher still covers anything the op did touch.
  it('skips the source re-read after a cancelled move that moved nothing, and keeps the destination one', () => {
    const { effects } = makeEffects(BIRTH_FOLDER)

    effects.refreshPanesAfterTransfer({ sourceUnchanged: true })

    expect(vi.mocked(refreshListing).mock.calls).toEqual([['listing-left', false]])
  })

  it.each(['delete', 'trash'] as const)('re-reads neither pane after a %s that removed nothing', (operationType) => {
    const right = makePaneRef(BIRTH_FOLDER, 'source-listing')
    const left = makePaneRef('/Users/me/backup', 'other-listing')
    const props = { ...moveProps(), operationType }
    const effects = createTransferPaneEffects(
      { getLeftPaneRef: () => left.ref, getRightPaneRef: () => right.ref },
      () => props,
    )

    effects.refreshPanesAfterTransfer({ sourceUnchanged: true })

    expect(refreshListing).not.toHaveBeenCalled()
    expect(right.spies.refreshVolumeSpace).toHaveBeenCalled()
  })

  it('re-reads nothing after a Change attributes run: the engine already told the listings, and it has no destination', () => {
    const right = makePaneRef(BIRTH_FOLDER, 'source-listing')
    const left = makePaneRef('/Users/me/backup', 'other-listing')
    const props: TransferProgressPropsData = { ...moveProps(), operationType: 'attributes', destinationPath: undefined }
    const effects = createTransferPaneEffects(
      { getLeftPaneRef: () => left.ref, getRightPaneRef: () => right.ref },
      () => props,
    )

    effects.refreshPanesAfterTransfer()

    expect(refreshListing).not.toHaveBeenCalled()
    expect(right.spies.refreshVolumeSpace).not.toHaveBeenCalled()
  })

  it('is inert once the operation has settled and the slot is empty', () => {
    const { effects, right, settle } = makeEffects(BIRTH_FOLDER)
    settle()

    effects.clearSourcePaneAfterTransfer()

    expect(right.spies.clearSelection).not.toHaveBeenCalled()
  })
})
