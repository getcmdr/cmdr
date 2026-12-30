/**
 * Tier 3 a11y tests for `GoToPathDialog.svelte`. Covers the empty default, the
 * populated-recents state, and the visible inline nearest-ancestor warning.
 */

import { describe, expect, it, vi } from 'vitest'
import { mount, tick } from 'svelte'
import { expectNoA11yViolations } from '#lib/test-a11y.js'

const { getRecentPathsListMock, resolveGoToPathMock, findFoldersByNameMock } = vi.hoisted(() => ({
  getRecentPathsListMock: vi.fn(() => [] as { id: string; path: string; timestamp: number }[]),
  findFoldersByNameMock: vi.fn(() =>
    Promise.resolve({
      rows: [
        {
          path: '/Users/test/lantern',
          kind: 'folder',
          name: [
            { text: 'lant', matched: true },
            { text: 'ern', matched: false },
          ],
          parent: [{ text: '~', matched: false }],
          digit: null,
          visited: true,
          here: false,
        },
      ],
      more: false,
      visitsPending: false,
    }),
  ),
  resolveGoToPathMock: vi.fn(() => Promise.resolve({ status: 'ok', data: { kind: 'invalid', reason: 'empty' } })),
}))

vi.mock('#lib/tauri-commands/index.js', () => ({
  notifyDialogOpened: vi.fn(() => Promise.resolve()),
  notifyDialogClosed: vi.fn(() => Promise.resolve()),
  readClipboardTextToGoTo: vi.fn(() => Promise.resolve(null)),
  getHomeFolder: vi.fn(() => Promise.resolve('/Users/test')),
  resolveGoToPath: resolveGoToPathMock,
  findFoldersByName: findFoldersByNameMock,
  forgetFolderVisits: vi.fn(() => Promise.resolve(true)),
  stopPathCompletion: vi.fn(() => Promise.resolve()),
  completeTypedPath: vi.fn(() =>
    Promise.resolve({
      kind: 'several',
      text: '~/Do',
      folders: ['Documents', 'Downloads'].map((name) => ({
        path: `/Users/test/${name}`,
        name: [{ text: name, matched: false }],
        text: `~/${name}/`,
      })),
      total: 2,
    }),
  ),
}))

vi.mock('#lib/ipc/bindings.js', () => ({
  commands: { resolveGoToPath: resolveGoToPathMock },
}))

vi.mock('./go-to-path', () => ({
  goToPath: vi.fn(() => Promise.resolve(undefined)),
  shouldPrefillClipboard: () => false,
}))

vi.mock('./recent-paths-state.svelte', () => ({
  getRecentPathsList: getRecentPathsListMock,
  loadRecentPaths: vi.fn(() => Promise.resolve()),
  removeRecentPath: vi.fn(() => Promise.resolve()),
}))

import GoToPathDialog from './GoToPathDialog.svelte'

function mountDialog() {
  const target = document.createElement('div')
  document.body.appendChild(target)
  mount(GoToPathDialog, {
    target,
    props: {
      baseDir: '/Users/test',
      getPaneRows: () => null,
      canSearchFiles: true,
      onGo: () => Promise.resolve(undefined),
      onCancel: () => {},
      onSearchFiles: () => {},
    },
  })
  return target
}

describe('GoToPathDialog a11y', () => {
  it('empty (no recents) has no a11y violations', async () => {
    getRecentPathsListMock.mockReturnValue([])
    const target = mountDialog()
    await tick()
    await expectNoA11yViolations(target)
  })

  it('with recents has no a11y violations', async () => {
    getRecentPathsListMock.mockReturnValue([
      { id: '1', path: '/Users/test/Documents', timestamp: 1 },
      { id: '2', path: '/tmp', timestamp: 2 },
    ])
    const target = mountDialog()
    await tick()
    await expectNoA11yViolations(target)
  })

  it('with folders to choose from after a Tab, one of them picked', async () => {
    getRecentPathsListMock.mockReturnValue([])
    const target = mountDialog()
    await tick()
    const input = target.querySelector('input') as HTMLInputElement
    input.focus()
    input.value = '~/d'
    input.dispatchEvent(new Event('input', { bubbles: true }))
    await tick()
    const press = (key: string) =>
      input.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true }))
    press('Tab')
    await vi.waitFor(() => {
      expect(target.querySelectorAll('[role="option"]')).toHaveLength(2)
    })
    press('ArrowDown')
    await tick()
    const picked = target.querySelector('[role="option"][aria-selected="true"]')
    expect(input.getAttribute('aria-activedescendant')).toBe(picked?.id)
    await expectNoA11yViolations(target)
  })

  it('with a name typed: rows, a visited one picked with its ×, and the pinned row', async () => {
    getRecentPathsListMock.mockReturnValue([])
    const target = mountDialog()
    await tick()
    const input = target.querySelector('input') as HTMLInputElement
    input.value = 'lant'
    input.dispatchEvent(new Event('input', { bubbles: true }))
    await vi.waitFor(() => {
      expect(target.querySelector('.remove-button')).not.toBeNull()
    })
    await expectNoA11yViolations(target)
  })
})
