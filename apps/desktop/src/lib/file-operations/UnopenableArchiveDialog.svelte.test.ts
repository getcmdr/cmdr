/**
 * The rendered "make this archive anyway?" question (#2306): what it says for each limit, in
 * either kind of size unit, and which answers it offers. The host's decisions have their own tests
 * (`unopenable-archive.svelte.test.ts`).
 */

import { describe, it, expect, vi, afterEach, onTestFinished } from 'vitest'
import { mount, unmount, flushSync, tick } from 'svelte'
import type { WriteUnopenableArchiveEvent } from '#lib/tauri-commands/index.js'

vi.mock('#lib/tauri-commands/index.js', () => ({
  notifyDialogOpened: vi.fn(() => Promise.resolve()),
  notifyDialogClosed: vi.fn(() => Promise.resolve()),
}))

let units: 'binary' | 'si' = 'si'
vi.mock('#lib/settings/reactive-settings.svelte.js', async (original) => ({
  ...(await original<typeof import('#lib/settings/reactive-settings.svelte.js')>()),
  getFileSizeFormat: () => units,
}))

import { ALL_CONVENTION_DESKTOPS, pressReturnOnFooterButtons } from '#lib/ui/test-return-safety.js'
import { withConventions } from '#lib/platform/test-platform.js'
import UnopenableArchiveDialog from './UnopenableArchiveDialog.svelte'
import { buttonLabel } from './test-button-label'

function question(over: Partial<WriteUnopenableArchiveEvent> = {}): WriteUnopenableArchiveEvent {
  return {
    operationId: 'op-1',
    operationType: 'compress',
    archivePath: '/Backups/photos.7z',
    limit: 'items',
    max: 2_000_000,
    canMakeZip: false,
    originalsStay: false,
    ...over,
  }
}

let component: ReturnType<typeof mount> | null = null

function render(event = question(), answering = false) {
  const answers = { onMakeAnyway: vi.fn(), onMakeZip: vi.fn(), onCancel: vi.fn() }
  const target = document.createElement('div')
  document.body.appendChild(target)
  component = mount(UnopenableArchiveDialog, { target, props: { event, answering, ...answers } })
  flushSync()
  return { ...answers, target }
}

const allButtons = () => [...document.body.querySelectorAll<HTMLButtonElement>('.modal-dialog button')]
const labels = () =>
  allButtons()
    .map(buttonLabel)
    .filter((label) => label !== '')

function button(label: string): HTMLButtonElement {
  const found = allButtons().find((b) => buttonLabel(b) === label)
  if (!found) throw new Error(`no "${label}" button among: ${labels().join(', ')}`)
  return found
}

afterEach(() => {
  if (component) void unmount(component)
  component = null
  units = 'si'
  document.body.innerHTML = ''
})

describe('UnopenableArchiveDialog', () => {
  it('says plainly that Cmdr couldn’t open it though other apps may, and names the archive', () => {
    render()
    const text = document.body.textContent
    expect(text).toContain('Cmdr wouldn’t be able to open this archive afterwards, though other apps might.')
    expect(text).toContain('photos.7z')
    expect(text).not.toContain('originals')
  })

  it('says each limit as a round number, in both kinds of units', () => {
    const cases = [
      ['items', 2_000_000, 'It would hold 2,000,000 items or more', 'It would hold 2,000,000 items or more'],
      ['pathBytes', 256 * 1024 ** 2, 'more than about 268 MB', 'more than about 256 MiB'],
      ['listMemory', 1024 ** 3, 'more than about 1 GB of memory', 'more than about 1 GiB of memory'],
    ] as const
    for (const [limit, max, si, binary] of cases) {
      for (const [format, expected] of [
        ['si', si],
        ['binary', binary],
      ] as const) {
        units = format
        render(question({ limit, max }))
        expect(document.body.textContent).toContain(expected)
        if (component) void unmount(component)
        document.body.innerHTML = ''
      }
    }
  })

  it('says that the originals stay when they were to move', () => {
    render(question({ originalsStay: true }))
    expect(document.body.textContent).toContain('the originals stay where they are')
  })

  it('offers a zip only where one would do, as the main answer', () => {
    const { onMakeZip } = render(question({ limit: 'listMemory', max: 1024 ** 3, canMakeZip: true }))
    expect(document.body.textContent).toContain('Cmdr could open a zip of the same items.')
    button('Make a zip').click()
    expect(onMakeZip).toHaveBeenCalledOnce()
    expect(button('Make a zip').hasAttribute('data-dialog-default')).toBe(true)
    if (component) void unmount(component)
    document.body.innerHTML = ''

    render()
    expect(labels()).not.toContain('Make a zip')
    expect(button('Cancel').hasAttribute('data-dialog-default')).toBe(true)
  })

  it('reaches the other answers from their buttons', () => {
    const { onMakeAnyway, onCancel } = render()
    button('Make it anyway').click()
    expect(onMakeAnyway).toHaveBeenCalledOnce()
    button('Cancel').click()
    expect(onCancel).toHaveBeenCalledOnce()
  })

  it('disables every answer while one is in flight', () => {
    render(question({ canMakeZip: true }), true)
    for (const label of ['Cancel', 'Make it anyway', 'Make a zip']) expect(button(label).disabled).toBe(true)
  })

  it.each(ALL_CONVENTION_DESKTOPS)('never makes an archive Cmdr can’t open from Return on %s', async (desktop) => {
    onTestFinished(withConventions(desktop))
    for (const canMakeZip of [false, true]) {
      const { onMakeAnyway, target } = render(question({ canMakeZip }))
      await tick()
      expect(pressReturnOnFooterButtons(target, () => false)).toBeGreaterThan(1)
      await tick()
      expect(onMakeAnyway).not.toHaveBeenCalled()
      if (component) void unmount(component)
      document.body.innerHTML = ''
    }
  })
})
