/** Quick find (⌘⇧F) searches for what was typed in the pane as one piece, spaces included. */

import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { CommandHandlerContext } from './types'
import { appDialogHandlers } from './app-dialog-handlers'
import { getMode, getQuery, clearSearchState, buildSearchQuery } from '#lib/search/search-state.svelte.js'

const quickFind = (typed: string) => {
  const showSearchDialog = vi.fn()
  appDialogHandlers['search.quickFind']({
    explorerRef: { takeTypedPattern: () => typed },
    ctx: { dialogs: { showSearchDialog } },
  } as unknown as CommandHandlerContext)
  expect(showSearchDialog).toHaveBeenCalledWith(true)
}

describe('search.quickFind', () => {
  beforeEach(() => {
    clearSearchState()
  })

  it('carries the text as one quoted phrase', () => {
    quickFind('holiday ph')
    expect(getMode()).toBe('filename')
    expect(getQuery()).toBe('"holiday ph"')
    expect(buildSearchQuery()).toMatchObject({ namePattern: '"holiday ph"', patternType: 'words' })
  })

  it('carries a pattern as it was typed', () => {
    quickFind('*.pdf')
    expect(getQuery()).toBe('*.pdf')
  })

  it('opens empty when nothing was typed', () => {
    quickFind('')
    expect(getQuery()).toBe('')
  })
})
