import { describe, expect, it, vi } from 'vitest'
import { createOperationHold } from './operation-hold.svelte'

function held(names: string[] | 'all' = ['a.txt']) {
  const invalidateWork = vi.fn()
  const hold = createOperationHold({ invalidateWork })
  hold.begin()
  hold.fill(names)
  return { hold, invalidateWork }
}

describe('createOperationHold', () => {
  it('hands the operation back what it held, once', () => {
    const { hold } = held('all')
    expect(hold.names).toBe('all')
    expect(hold.end()).toBe('all')
    expect(hold.names).toBeNull()
    expect(hold.end()).toBeNull()
  })

  it('tells the operation its selection went to a tool, and holds nothing from then on', () => {
    const { hold, invalidateWork } = held()
    hold.release()
    expect(hold.names).toBeNull()
    expect(invalidateWork).toHaveBeenCalledOnce()
    expect(hold.end()).toBe('released')
    expect(hold.end()).toBeNull()
  })

  it('never takes the hold back with names that were still being read as the tool selected', () => {
    const hold = createOperationHold({ invalidateWork: vi.fn() })
    hold.begin()
    hold.release()
    hold.fill(['a.txt'])
    expect(hold.names).toBeNull()
    expect(hold.end()).toBe('released')
  })

  it('leaves a tool’s selection to the next operation: with none running there is nothing to release', () => {
    const hold = createOperationHold({ invalidateWork: vi.fn() })
    hold.release()
    expect(hold.end()).toBeNull()
  })

  it('starts over with the next operation, and with another listing', () => {
    const { hold } = held()
    hold.release()
    hold.begin()
    hold.fill(['b.txt'])
    expect(hold.end()).toEqual(['b.txt'])
    hold.begin()
    hold.release()
    hold.drop()
    expect(hold.end()).toBeNull()
  })
})
