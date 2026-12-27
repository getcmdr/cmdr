/**
 * ❗ Each way out of "Delete the originals?" has to reach its own answer: a mix-up would delete
 * originals for good. The host's decisions have their own tests (`undated-originals.svelte.test.ts`),
 * and so do the dialog's keys.
 */

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushSync, mount, unmount } from 'svelte'
import type { UndatedOriginalsQuestion } from './undated-originals.svelte'

const host = vi.hoisted(() => ({
  prompt: null as { operationId: string; event: UndatedOriginalsQuestion } | null,
  keep: vi.fn(() => Promise.resolve()),
  delete: vi.fn(() => Promise.resolve()),
  dismiss: vi.fn(() => Promise.resolve()),
}))

vi.mock('./undated-originals.svelte', () => ({
  getUndatedOriginalsPrompt: () => host.prompt,
  isAnsweringUndatedOriginals: () => false,
  keepUndatedOriginals: host.keep,
  deleteUndatedOriginals: host.delete,
  dismissUndatedOriginals: host.dismiss,
}))

vi.mock('#lib/tauri-commands/index.js', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  notifyDialogOpened: vi.fn(() => Promise.resolve()),
  notifyDialogClosed: vi.fn(() => Promise.resolve()),
}))

import { tString } from '#lib/intl/messages.svelte.js'
import UndatedOriginalsPrompt from './UndatedOriginalsPrompt.svelte'
import { buttonLabel } from './test-button-label'

let component: ReturnType<typeof mount> | null = null

function render(): void {
  component = mount(UndatedOriginalsPrompt, { target: document.body })
  flushSync()
}

function expectOnly(answer: ReturnType<typeof vi.fn>): void {
  for (const each of [host.keep, host.delete, host.dismiss]) {
    expect(each).toHaveBeenCalledTimes(each === answer ? 1 : 0)
  }
}

beforeEach(() => {
  vi.clearAllMocks()
  host.prompt = {
    operationId: 'op-1',
    event: { operationId: 'op-1', count: 3, folderName: 'DCIM', severalFolders: false },
  }
})

afterEach(() => {
  if (component) void unmount(component)
  component = null
  document.body.innerHTML = ''
})

describe('UndatedOriginalsPrompt', () => {
  it('shows nothing while no move asks', () => {
    host.prompt = null
    render()
    expect(document.querySelector('button')).toBeNull()
  })

  it.each([
    ['fileOperations.undatedOriginals.keep', host.keep],
    ['fileOperations.undatedOriginals.delete', host.delete],
  ] as const)('%s sends its own answer and no other', (label, answer) => {
    render()
    const button = [...document.querySelectorAll('button')].find((each) => buttonLabel(each) === tString(label))
    button?.click()
    expectOnly(answer)
    expect(answer).toHaveBeenCalledWith(false)
  })

  it('sends Escape as a dismissal', () => {
    render()
    document
      .querySelector('[role="dialog"]')
      ?.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }))
    expectOnly(host.dismiss)
  })
})
