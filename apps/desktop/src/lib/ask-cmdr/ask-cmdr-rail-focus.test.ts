/**
 * The rail-focused flag follows where focus really is, and `askCmdr.toggle` (F10, ⌥⌘A) opens a
 * closed rail, focuses an open one, and leaves a focused one alone (#1930).
 *
 * Runs against the REAL `explorerState` flag: ⌘W (`tab.close`), the File menu's operation gate,
 * and this command all read it, so a flag stuck on `true` after a click into a pane would close
 * the rail on ⌘W and grey out Copy.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'

vi.mock('#lib/app-status-store.js', () => ({ saveAppStatus: vi.fn() }))
vi.mock('./rail-window', () => ({
  growMainWindowForRail: vi.fn(() => Promise.resolve()),
  shrinkMainWindowForRail: vi.fn(() => Promise.resolve()),
}))
vi.mock('./ask-cmdr-gate.svelte', () => ({ refreshRailGate: vi.fn(() => Promise.resolve('gated')) }))
vi.mock('#lib/ui/focus-restore.js', () => ({ focusHome: vi.fn(() => true) }))

import { explorerState } from '#lib/file-explorer/pane/explorer-state.svelte.js'
import { askCmdrState, closeRail, noteRailFocusOut, openOrFocusRail } from './ask-cmdr-trigger.svelte'

describe('noteRailFocusOut', () => {
  let rail: HTMLElement
  let inside: HTMLElement
  let outside: HTMLElement

  beforeEach(() => {
    document.body.innerHTML = ''
    rail = document.createElement('aside')
    inside = document.createElement('button')
    rail.appendChild(inside)
    outside = document.createElement('div')
    document.body.append(rail, outside)
    explorerState.setRailFocused(true)
  })

  it('clears the flag when focus moves to an element outside the rail (a click into a pane)', () => {
    noteRailFocusOut(rail, outside)
    expect(explorerState.getRailFocused()).toBe(false)
  })

  it('keeps the flag when focus moves within the rail', () => {
    noteRailFocusOut(rail, inside)
    expect(explorerState.getRailFocused()).toBe(true)
  })

  it('keeps the flag when focus goes nowhere (the window lost focus, or a removed button dropped it)', () => {
    noteRailFocusOut(rail, null)
    expect(explorerState.getRailFocused()).toBe(true)
  })
})

describe('openOrFocusRail', () => {
  beforeEach(() => {
    closeRail()
  })

  it('opens a closed rail and marks it focused', () => {
    openOrFocusRail()
    expect(askCmdrState.open).toBe(true)
    expect(explorerState.getRailFocused()).toBe(true)
  })

  it('focuses an open rail that lost focus, and keeps it open', () => {
    openOrFocusRail()
    explorerState.setRailFocused(false)
    const before = askCmdrState.composerFocusRequest
    openOrFocusRail()
    expect(askCmdrState.open).toBe(true)
    expect(explorerState.getRailFocused()).toBe(true)
    expect(askCmdrState.composerFocusRequest).toBe(before + 1)
  })

  it('does nothing while the rail already has focus', () => {
    openOrFocusRail()
    const before = askCmdrState.composerFocusRequest
    openOrFocusRail()
    expect(askCmdrState.open).toBe(true)
    expect(askCmdrState.composerFocusRequest).toBe(before)
  })
})
