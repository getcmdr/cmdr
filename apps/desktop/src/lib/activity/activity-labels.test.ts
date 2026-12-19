/**
 * What an Activity row says, against the real English catalog: one case per kind, plus the
 * rules that keep a row honest (no content, the named gap, "and N more" from the true total).
 */

import { describe, it, expect } from 'vitest'
import type { ActivityStore } from '#lib/ipc/bindings.js'
import { activityRowView, gapNotice, sourceLabel, visiblePaths, SHOWN_PATHS } from './activity-labels'
import { CONSENT, FILE_CHANGE, MANY_READS, MEMORY, PROPOSAL, QUIET, READ, entry } from './activity-test-fixtures'

describe('activityRowView', () => {
  it('words a read with the rail’s own tool line and where the text went', () => {
    const view = activityRowView(entry(1, READ))
    expect(view.title).toBe('Looked inside files')
    expect(view.paths).toEqual(READ.kind === 'fileRead' ? READ.paths : [])
    expect(view.notes).toEqual(['Your cloud AI provider saw the text'])
  })

  it('falls back to its own words for a content tool the rail has no line for', () => {
    const view = activityRowView(entry(1, { ...READ, tool: 'some_future_tool' } as typeof READ))
    expect(view.title).toBe('Looked inside files')
  })

  it('names a memory note by its file, never by what it says', () => {
    const view = activityRowView(entry(1, MEMORY))
    expect(view.title).toBe('Saved a note about you')
    expect(view.paths).toEqual(['preferences.md'])
    expect(view.notes).toEqual([])
  })

  it('quotes a quiet wake’s reason and lists the folders it looked at', () => {
    const view = activityRowView(entry(1, QUIET, { type: 'askCmdr', trigger: 'wake' }))
    expect(view.title).toBe('Looked around and had nothing to suggest')
    expect(view.notes).toEqual(['Its reason: Only a few new downloads, nothing worth tidying yet.'])
    expect(view.source).toBe('Ask Cmdr, on its own')
  })

  it('shows a proposal’s answer as a tag and its rationale as a note', () => {
    const view = activityRowView(entry(1, PROPOSAL))
    expect(view.title).toBe('Suggested: Move 12 screenshots to Pictures')
    expect(view.tags).toEqual([{ text: 'Waiting for you', tone: 'waiting' }])
    expect(view.notes).toEqual(['They’ve piled up on the desktop over the last week.'])
  })

  it('words a file change the way the Operation log does, and tags only what that leaves out', () => {
    const done = activityRowView(entry(1, FILE_CHANGE))
    expect(done.title).toBe('Moved 1,200 items')
    expect(done.tags).toEqual([])

    const undone = activityRowView(
      entry(1, {
        ...FILE_CHANGE,
        executionStatus: 'canceled',
        itemsDone: 30,
        rollbackState: 'rolledBack',
      } as typeof FILE_CHANGE),
    )
    expect(undone.title).toBe('Moved 30 items, then canceled (1,200 planned)')
    expect(undone.tags).toEqual([{ text: 'Rolled back', tone: 'neutral' }])
  })

  it('words a consent switch as the person’s own', () => {
    const view = activityRowView(entry(1, CONSENT, { type: 'person' }))
    expect(view.title).toBe('Turned on cloud AI')
    expect(view.source).toBe('You')
  })

  it('says why an MCP request was turned away, and how often', () => {
    const view = activityRowView(
      entry(1, { kind: 'security', event: { event: 'mcpRejectionsEnded', reason: 'wrongToken', count: 1500 } }),
    )
    expect(view.title).toBe('Turned an app away 1,500 times')
    expect(view.notes).toEqual(['It sent the wrong access key'])
  })
})

describe('sourceLabel', () => {
  it('uses an outside client’s own name when it gave one', () => {
    expect(sourceLabel({ type: 'outsideClient', clientName: 'test-client' })).toBe('test-client')
    expect(sourceLabel({ type: 'outsideClient', clientName: null })).toBe('Another AI app')
  })

  it('says nothing for an entry the store doesn’t attribute', () => {
    expect(sourceLabel({ type: 'unattributed' })).toBeNull()
  })

  it('reads a file change with no known trigger as plain Ask Cmdr', () => {
    expect(sourceLabel({ type: 'askCmdr', trigger: null })).toBe('Ask Cmdr')
  })
})

describe('visiblePaths', () => {
  const view = activityRowView(entry(1, MANY_READS))

  it('shows the first few and counts the rest from the true total, not the recorded 50', () => {
    const collapsed = visiblePaths(view, false)
    expect(collapsed.shown).toHaveLength(SHOWN_PATHS)
    expect(collapsed.more).toBe(120 - SHOWN_PATHS)
    expect(collapsed.expandable).toBe(true)
  })

  it('opens to every recorded path and still counts the ones the backend never kept', () => {
    const expanded = visiblePaths(view, true)
    expect(expanded.shown).toHaveLength(50)
    expect(expanded.more).toBe(70)
    expect(expanded.expandable).toBe(false)
  })
})

describe('gapNotice', () => {
  it('says nothing when every store read', () => {
    expect(gapNotice([])).toBeNull()
  })

  it('names each store it couldn’t read', () => {
    const stores: ActivityStore[] = ['operations', 'security']
    expect(gapNotice(stores)).toBe(
      'Cmdr couldn’t open the operation log and the security log just now, so entries from those are missing below.',
    )
  })
})
