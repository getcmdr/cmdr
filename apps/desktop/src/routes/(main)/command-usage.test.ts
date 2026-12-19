import { describe, it, expect } from 'vitest'
import { commandCaller, commandTrigger } from './command-usage'
import { DISPATCH_SOURCES } from './command-dispatch-context'

describe('commandTrigger', () => {
  it('reports a page-drawn bar’s click or key as the menu bar’s, like a native bar’s', () => {
    expect(commandTrigger('menu')).toBe('menu_bar')
    expect(commandTrigger('barClick')).toBe('menu_bar')
    expect(commandTrigger('barKeyInTextField')).toBe('menu_bar')
  })

  it('keeps every other road apart', () => {
    const others = DISPATCH_SOURCES.filter((s) => s !== 'menu' && s !== 'barClick' && s !== 'barKeyInTextField')
    const triggers = others.map(commandTrigger)
    expect(new Set(triggers).size).toBe(others.length)
    expect(triggers).not.toContain('menu_bar')
    expect(commandTrigger('mcp')).toBe('mcp')
    expect(commandTrigger('contextMenu')).toBe('context_menu')
    expect(commandTrigger('dock')).toBe('dock')
    expect(commandTrigger('otherWindow')).toBe('other_window')
  })
})

describe('commandCaller', () => {
  it('tells Ask Cmdr from an outside client where the MCP tool said who asked', () => {
    expect(commandCaller('mcp', { initiator: 'agent' })).toBe('agent')
    expect(commandCaller('mcp', { initiator: 'aiClient' })).toBe('ai_client')
  })

  it('fails closed to an outside client, as the tool listener does', () => {
    expect(commandCaller('mcp', { initiator: 'user' })).toBe('ai_client')
  })

  it('says nothing where the tool didn’t, or off the MCP road', () => {
    expect(commandCaller('mcp', undefined)).toBeNull()
    expect(commandCaller('mcp', { pane: 'left' })).toBeNull()
    expect(commandCaller('palette', { initiator: 'agent' })).toBeNull()
  })
})
