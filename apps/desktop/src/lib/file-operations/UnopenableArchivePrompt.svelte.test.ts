/**
 * Each button of "make this archive anyway?" has to reach its own answer: a mix-up would make an
 * archive the person said no to. The questions and answers themselves are the host's
 * (`unopenable-archive.svelte.test.ts`), the look the dialog's.
 */

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushSync, mount, unmount } from 'svelte'
import type { WriteUnopenableArchiveEvent } from '#lib/tauri-commands/index.js'

const host = vi.hoisted(() => ({
  prompt: null as { operationId: string; event: WriteUnopenableArchiveEvent } | null,
  makeAnyway: vi.fn(() => Promise.resolve()),
  makeZip: vi.fn(() => Promise.resolve()),
  cancel: vi.fn(() => Promise.resolve()),
}))

vi.mock('./unopenable-archive.svelte', () => ({
  getUnopenableArchivePrompt: () => host.prompt,
  isAnsweringUnopenableArchive: () => false,
  makeUnopenableArchiveAnyway: host.makeAnyway,
  makeZipInstead: host.makeZip,
  cancelUnopenableArchivePrompt: host.cancel,
}))

vi.mock('#lib/tauri-commands/index.js', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  notifyDialogOpened: vi.fn(() => Promise.resolve()),
  notifyDialogClosed: vi.fn(() => Promise.resolve()),
}))

import { tString } from '#lib/intl/messages.svelte.js'
import UnopenableArchivePrompt from './UnopenableArchivePrompt.svelte'
import { buttonLabel } from './test-button-label'

let component: ReturnType<typeof mount> | null = null

function render(): void {
  component = mount(UnopenableArchivePrompt, { target: document.body })
  flushSync()
}

function press(label: string): void {
  const button = [...document.querySelectorAll('button')].find((each) => buttonLabel(each) === label)
  if (!button) throw new Error(`no "${label}" button`)
  button.click()
}

beforeEach(() => {
  vi.clearAllMocks()
  host.prompt = {
    operationId: 'op-1',
    event: {
      operationId: 'op-1',
      operationType: 'compress',
      archivePath: '/Backups/photos.7z',
      limit: 'listMemory',
      max: 1_073_741_824,
      canMakeZip: true,
      originalsStay: false,
    },
  }
})

afterEach(() => {
  if (component) void unmount(component)
  component = null
  document.body.innerHTML = ''
})

describe('UnopenableArchivePrompt', () => {
  it('shows nothing while no compress asks', () => {
    host.prompt = null
    render()
    expect(document.querySelector('button')).toBeNull()
  })

  it.each([
    ['fileOperations.unopenableArchive.makeAnyway', host.makeAnyway],
    ['fileOperations.unopenableArchive.makeZip', host.makeZip],
    ['fileOperations.button.cancel', host.cancel],
  ] as const)('%s sends its own answer and no other', (label, answer) => {
    render()
    press(tString(label))
    for (const each of [host.makeAnyway, host.makeZip, host.cancel]) {
      expect(each).toHaveBeenCalledTimes(each === answer ? 1 : 0)
    }
  })
})
