import { afterEach, describe, expect, it, vi } from 'vitest'
import type { DirectoryDiffBatch } from '../../types'
import { createPaneRowState } from './pane-row-state'

function readyRowState(overrides: { loading?: () => boolean; operationActive?: () => boolean } = {}) {
  const rowState = createPaneRowState({
    getListingId: () => 'listing-1',
    getLoading: overrides.loading ?? (() => false),
    getOperationActive: overrides.operationActive ?? (() => false),
  })
  rowState.initialize()
  return rowState
}

afterEach(() => {
  vi.useRealTimers()
})

// `whenReady` is how a command that needs settled rows (F5 / F6 with a selection) waits for
// them instead of dropping the press. It's driven by the transitions that can make the rows
// ready, never by polling.
describe('whenReady', () => {
  it('answers true at once when the rows are already settled', async () => {
    await expect(readyRowState().whenReady(1000)).resolves.toBe(true)
  })

  it('answers true as soon as in-flight row work ends', async () => {
    const rowState = readyRowState()
    const endWork = rowState.beginAsyncWork()
    let answer: boolean | undefined
    void rowState.whenReady(1000).then((value) => (answer = value))
    await Promise.resolve()
    expect(answer).toBeUndefined()

    endWork()
    await Promise.resolve()

    expect(answer).toBe(true)
  })

  it('answers true when an outside condition clears and the pane says so', async () => {
    let operationActive = true
    const rowState = readyRowState({ operationActive: () => operationActive })
    let answer: boolean | undefined
    void rowState.whenReady(1000).then((value) => (answer = value))

    operationActive = false
    rowState.recheck()
    await Promise.resolve()

    expect(answer).toBe(true)
  })

  it('answers false when the rows stay unsettled past the budget', async () => {
    vi.useFakeTimers()
    const rowState = readyRowState({ operationActive: () => true })
    const waiting = rowState.whenReady(1000)

    await vi.advanceTimersByTimeAsync(1000)

    await expect(waiting).resolves.toBe(false)
  })

  it('answers false at once when the pane is gone', async () => {
    const rowState = readyRowState({ operationActive: () => true })
    const waiting = rowState.whenReady(1000)

    rowState.dispose()

    await expect(waiting).resolves.toBe(false)
  })
})

// The counters `isReady` reads belong to the listing they were taken for. Work still in
// flight for a listing the pane has left (a lookup, a re-sort waiting on its IPC answer)
// must not hold the NEXT listing's rows, which would refuse F5/F6 on a folder nothing is
// happening in (ERR-VC6Q7's suspect).
describe('work for a listing the pane has left', () => {
  let listingId = 'listing-1'
  function navigableRowState() {
    listingId = 'listing-1'
    const rowState = createPaneRowState({
      getListingId: () => listingId,
      getLoading: () => false,
      getOperationActive: () => false,
    })
    rowState.initialize()
    return rowState
  }
  function navigate(rowState: ReturnType<typeof createPaneRowState>) {
    listingId = 'listing-2'
    rowState.reset()
    rowState.initialize()
  }

  it("doesn't hold the next listing while an old lookup is still out", () => {
    const rowState = navigableRowState()
    const endOldWork = rowState.beginAsyncWork()

    navigate(rowState)
    expect(rowState.unsettledBy()).toEqual([])

    // The old lookup lands late: it ends its own lease, not some new one.
    const endNewWork = rowState.beginAsyncWork()
    endOldWork()
    expect(rowState.unsettledBy()).toEqual(['asyncWork'])
    endNewWork()
    expect(rowState.isReady()).toBe(true)
  })

  it("doesn't hold the next listing while an old view change waits on its answer", async () => {
    const rowState = navigableRowState()
    let answerOld: (result: { sequence: number }) => void = () => {}
    const oldChange = rowState.changeView({
      request: () => new Promise<{ sequence: number }>((resolve) => (answerOld = resolve)),
      install: () => undefined,
    })
    await Promise.resolve()

    navigate(rowState)
    expect(rowState.unsettledBy()).toEqual([])

    // A view change on the new listing runs now, never queued behind the old answer.
    const newChange = rowState.changeView({ request: () => Promise.resolve({ sequence: 0 }), install: () => undefined })
    await expect(newChange).resolves.toBe(true)

    answerOld({ sequence: 9 })
    await expect(oldChange).resolves.toBe(false)
    expect(rowState.getSequence()).toBe(0)
    expect(rowState.isReady()).toBe(true)
  })

  it('releases a view change whose request fails', async () => {
    const rowState = navigableRowState()
    const failing = rowState.changeView({ request: () => Promise.reject(new Error('gone')), install: () => undefined })

    await expect(failing).rejects.toThrow('gone')
    expect(rowState.isReady()).toBe(true)
  })
})

// ERR-VC6Q7: five F6 presses ran out the settle budget with nothing changing on the
// backend, and the log couldn't say what held the rows. `unsettledBy` names it.
describe('unsettledBy', () => {
  it('names nothing when the rows are settled', () => {
    expect(readyRowState().unsettledBy()).toEqual([])
  })

  it('names every condition holding the rows at once', () => {
    const rowState = readyRowState({ loading: () => true, operationActive: () => true })
    rowState.beginAsyncWork()

    expect(rowState.unsettledBy()).toEqual(['loading', 'asyncWork', 'operation'])
    expect(rowState.isReady()).toBe(false)
  })

  it('names a diff whose predecessor never arrived', () => {
    const rowState = readyRowState()
    rowState.receive([
      {
        fromSequence: 3,
        sequence: 4,
        totalCount: 1,
        hiddenCount: 0,
        unlistedCount: 0,
        changes: [],
        effectiveSortBy: null,
      },
    ])

    expect(rowState.unsettledBy()).toEqual(['diffGap'])
  })

  it('names rows that never finished their first load', () => {
    const rowState = createPaneRowState({
      getListingId: () => 'listing-1',
      getLoading: () => false,
      getOperationActive: () => false,
    })

    expect(rowState.unsettledBy()).toEqual(['notInitialized'])
  })
})

// A re-sort that waits for tags (`resortListing` held until they settle) must not make the next one wait
// behind it: the backend only replaces a waiting re-sort when the newer one REACHES it.
describe('changeView: a superseding request jumps the queue', () => {
  const superseded = { type: 'superseded', listingId: 'listing-1' }

  function held() {
    let release!: (refusal: unknown) => void
    const heldRequest = new Promise<{ sequence: number }>((_, reject) => {
      release = reject
    })
    return { heldRequest, release }
  }

  it('sends the superseding request at once, and the held one ends quietly when the backend replaces it', async () => {
    const rowState = readyRowState()
    const { heldRequest, release } = held()
    const installHeld = vi.fn(() => undefined)
    const first = rowState.changeView({ request: () => heldRequest, install: installHeld })
    await Promise.resolve()

    const sent: string[] = []
    const second = rowState.changeView({
      jumpQueue: true,
      request: () => {
        sent.push('second')
        return Promise.resolve({ sequence: 7 })
      },
      install: () => undefined,
    })
    await vi.waitFor(() => {
      expect(sent).toEqual(['second'])
    })
    // The backend answers the held call with `superseded` once the newer one arrived.
    release(superseded)

    await expect(second).resolves.toBe(true)
    await expect(first).resolves.toBe(false)
    expect(installHeld).not.toHaveBeenCalled()
    expect(rowState.getSequence()).toBe(7)
    expect(rowState.isReady()).toBe(true)
  })

  it('without the flag, the next request waits behind the held one', async () => {
    const rowState = readyRowState()
    const { heldRequest, release } = held()
    const first = rowState.changeView({ request: () => heldRequest, install: () => undefined })
    const request = vi.fn(() => Promise.resolve({ sequence: 3 }))
    const second = rowState.changeView({ request, install: () => undefined })
    await Promise.resolve()
    await Promise.resolve()
    expect(request).not.toHaveBeenCalled()

    release(superseded)
    await first
    await second
    expect(request).toHaveBeenCalledOnce()
  })

  it('a later request still waits for both the held and the jumping one', async () => {
    const rowState = readyRowState()
    const { heldRequest, release } = held()
    void rowState.changeView({ request: () => heldRequest, install: () => undefined })
    let finishJumper!: () => void
    const jumper = new Promise<{ sequence: number }>((resolve) => {
      finishJumper = () => {
        resolve({ sequence: 5 })
      }
    })
    void rowState.changeView({ jumpQueue: true, request: () => jumper, install: () => undefined })
    const third = vi.fn(() => Promise.resolve({ sequence: 6 }))
    const thirdRun = rowState.changeView({ request: third, install: () => undefined })
    await Promise.resolve()
    release(superseded)
    await Promise.resolve()
    expect(third).not.toHaveBeenCalled()

    finishJumper()
    await thirdRun
    expect(third).toHaveBeenCalledOnce()
  })
})

/**
 * #2284: a row number is good for the rows it was read from. An agent hands the revision back with
 * the number, so it moves whenever a number could mean another file, and never otherwise: a revision
 * that moves with the cursor would refuse calls about rows that never changed.
 */
describe('the revision of the rows', () => {
  function pane() {
    const shown = { listingId: 'listing-1', hasParent: true, results: undefined as { path: string }[] | undefined }
    const rowState = createPaneRowState({
      getListingId: () => shown.listingId,
      getLoading: () => false,
      getOperationActive: () => false,
      getHasParent: () => shown.hasParent,
      getResultRows: () => shown.results,
    })
    rowState.initialize()
    let sequence = 0
    const receive = (types: string[], effectiveSortBy: string | null = null) => {
      const batch = { fromSequence: sequence, sequence: ++sequence, changes: types.map((type) => ({ type })) }
      rowState.receive([{ ...batch, effectiveSortBy } as unknown as DirectoryDiffBatch])
    }
    return { shown, rowState, receive }
  }

  it.each([
    ['a file added', ['add'], null],
    ['a file removed', ['remove'], null],
    ['a file that jumped to another row', ['modify', 'move'], null],
    ['a re-read that sorted by another column', [], 'modified'],
  ])('moves with %s', (_what, types, effectiveSortBy) => {
    const { rowState, receive } = pane()
    const before = rowState.getRevision()
    receive(types, effectiveSortBy)
    expect(rowState.getRevision()).not.toBe(before)
  })

  it('stays for a file that changed in place: a download growing moves no row', () => {
    const { rowState, receive } = pane()
    const before = rowState.getRevision()
    receive(['modify'])
    expect(rowState.getSequence()).toBe(1)
    expect(rowState.getRevision()).toBe(before)
  })

  it('stays for row work that writes only the selection or the cursor', () => {
    const { rowState } = pane()
    const before = rowState.getRevision()
    rowState.invalidateWork()
    rowState.beginAsyncWork()()
    rowState.recheck()
    expect(rowState.getRevision()).toBe(before)
  })

  // Sort, quick filter, and hidden files all come through here. Until the answer lands, the old
  // rows are the ones on screen, and a number read then is an old one after.
  it('moves as a view change lands', async () => {
    const { rowState } = pane()
    const before = rowState.getRevision()
    let answer: (result: { sequence: number }) => void = () => {}
    const landed = rowState.changeView({
      request: () => new Promise<{ sequence: number }>((resolve) => (answer = resolve)),
      install: () => undefined,
    })
    await Promise.resolve()
    const during = rowState.getRevision()
    answer({ sequence: rowState.getSequence() + 1 })
    await expect(landed).resolves.toBe(true)
    expect(during).toBe(before)
    expect(rowState.getRevision()).not.toBe(before)
  })

  // The backend counts its sequence up whenever a view change moves rows. Every folder that lands asks
  // about hidden files once more, and a filter nothing matches is refused: an agent that read the rows
  // just before would be turned away for nothing.
  it('stays when a view change lands on the rows as they were', async () => {
    const { rowState } = pane()
    const before = rowState.getRevision()
    const same = { request: () => Promise.resolve({ sequence: rowState.getSequence() }), install: () => undefined }
    await expect(rowState.changeView(same)).resolves.toBe(true)
    expect(rowState.getRevision()).toBe(before)
  })

  it('moves with another folder, and again as its rows land', () => {
    const { shown, rowState } = pane()
    const before = rowState.getRevision()
    shown.listingId = 'listing-2'
    rowState.reset()
    const loading = rowState.getRevision()
    rowState.initialize()
    expect(new Set([before, loading, rowState.getRevision()]).size).toBe(3)
  })

  it('moves with the `..` row and with the search results a pane shows in place of a listing', () => {
    const { shown, rowState } = pane()
    const seen = [rowState.getRevision()]
    shown.hasParent = false
    seen.push(rowState.getRevision())
    shown.results = [{ path: '/a' }, { path: '/b' }]
    seen.push(rowState.getRevision())
    shown.results = [{ path: '/b' }, { path: '/a' }]
    seen.push(rowState.getRevision())
    shown.results = [{ path: '/b' }]
    seen.push(rowState.getRevision())
    shown.results = undefined
    seen.push(rowState.getRevision())
    expect(new Set(seen).size).toBe(6)
    expect(rowState.getRevision()).toBe(seen[5])
  })

  // A search still running adds what it finds at the end, for minutes, and a name several results
  // share leaves an agent the row number alone.
  it('stays while search results only grow at the end, and moves once a row among them goes', () => {
    const { shown, rowState } = pane()
    shown.results = [{ path: '/a' }, { path: '/b' }]
    const before = rowState.getRevision()
    shown.results = [{ path: '/a' }, { path: '/b' }, { path: '/c' }]
    expect(rowState.getRevision()).toBe(before)
    shown.results = [{ path: '/a' }, { path: '/b' }, { path: '/c' }, { path: '/d' }]
    expect(rowState.getRevision()).toBe(before)
    // Row 2 again, another file: only the rows it grew to can tell.
    shown.results = [{ path: '/a' }, { path: '/b' }, { path: '/d' }]
    expect(rowState.getRevision()).not.toBe(before)
  })

  // Each tab rebuilds its pane, so a count that started over would match another tab's rows.
  it('never repeats in another pane or tab', () => {
    const [one, other] = [pane(), pane()]
    expect(one.rowState.getRevision()).not.toBe(other.rowState.getRevision())
    one.receive(['add'])
    other.receive(['add'])
    expect(one.rowState.getRevision()).not.toBe(other.rowState.getRevision())
  })
})
