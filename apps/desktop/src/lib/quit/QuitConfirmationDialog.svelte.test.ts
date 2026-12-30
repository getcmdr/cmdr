/**
 * What the quit prompt renders, and the one structural claim it makes: that it
 * sits above every other modal.
 */

import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { describe, expect, it, onTestFinished, vi } from 'vitest'
import { mount, tick } from 'svelte'
import { withConventions, withPlatform } from '#lib/platform/test-platform.js'
import QuitConfirmationDialog from './QuitConfirmationDialog.svelte'
import type { OperationSnapshot, UnsentEdit } from '#lib/ipc/bindings.js'

vi.mock('#lib/tauri-commands/index.js', () => ({
  notifyDialogOpened: vi.fn(() => Promise.resolve()),
  notifyDialogClosed: vi.fn(() => Promise.resolve()),
}))

function operation(operationId: string, operationType: OperationSnapshot['operationType']): OperationSnapshot {
  return {
    operationId,
    operationType,
    status: 'running',
    source: '/Volumes/Testnas/media/Holiday.mov',
    destination: '/Users/test_user_10/Backup',
    rollbackSupport: 'supported',
    reverses: null,
    error: null,
    notTransferred: null,
    canRetry: false,
    conflictPolicy: null,
    startedAt: null,
    items: null,
  }
}

async function renderDialog(
  operations: OperationSnapshot[],
  secondsLeft: number,
  handlers: {
    onQuit?: () => void
    onKeepWorking?: () => void
    onUploadAndQuit?: () => void
    unsentEdits?: UnsentEdit[]
    uploadedEditIds?: string[]
    uploading?: boolean
  } = {},
): Promise<HTMLElement> {
  const target = document.createElement('div')
  document.body.appendChild(target)
  mount(QuitConfirmationDialog, {
    target,
    props: {
      operations,
      unsentEdits: handlers.unsentEdits ?? [],
      uploadedEditIds: handlers.uploadedEditIds,
      uploading: handlers.uploading,
      secondsLeft,
      onUploadAndQuit: handlers.onUploadAndQuit ?? (() => {}),
      onQuit: handlers.onQuit ?? (() => {}),
      onKeepWorking: handlers.onKeepWorking ?? (() => {}),
    },
  })
  await tick()
  return target
}

describe('QuitConfirmationDialog', () => {
  it('names how many operations are running, in the plural the count needs', async () => {
    const one = await renderDialog([operation('op-1', 'copy')], 15)
    expect(one.textContent).toContain('Quit while an operation is running?')

    const several = await renderDialog([operation('op-1', 'copy'), operation('op-2', 'move')], 15)
    expect(several.textContent).toContain('Quit while 2 operations are running?')
  })

  it('counts down in seconds, singular on the last one', async () => {
    const many = await renderDialog([operation('op-1', 'copy')], 12)
    expect(many.textContent).toContain('Quitting in 12 seconds')

    const last = await renderDialog([operation('op-1', 'copy')], 1)
    expect(last.textContent).toContain('Quitting in 1 second,')
  })

  it('lists each operation by what it is doing and the names it touches', async () => {
    const target = await renderDialog([operation('op-1', 'copy'), operation('op-2', 'delete')], 15)
    const rows = target.querySelectorAll('.operation')
    expect(rows).toHaveLength(2)
    // Basenames, not the full paths: the paths ride in the tooltip.
    expect(rows[0].textContent).toContain('Copying')
    expect(rows[0].textContent).toContain('Holiday.mov')
    expect(rows[0].textContent).toContain('Backup')
    expect(rows[0].textContent).not.toContain('/Volumes')
    expect(rows[1].textContent).toContain('Deleting')
  })

  it('offers exactly two answers, with quitting as the destructive one', async () => {
    const target = await renderDialog([operation('op-1', 'copy')], 15)
    const buttons = [...target.querySelectorAll<HTMLButtonElement>('.modal-footer button')]
    expect(buttons.map((b) => b.textContent.trim())).toEqual(['Keep working', 'Quit now'])
    expect(buttons[1].className).toContain('btn-danger')
  })

  it('answers through its callbacks, never on its own', async () => {
    const onQuit = vi.fn()
    const onKeepWorking = vi.fn()
    const target = await renderDialog([operation('op-1', 'copy')], 15, { onQuit, onKeepWorking })
    const buttons = [...target.querySelectorAll<HTMLButtonElement>('.modal-footer button')]

    buttons[0]?.click()
    expect(onKeepWorking).toHaveBeenCalledOnce()
    expect(onQuit).not.toHaveBeenCalled()

    buttons[1]?.click()
    expect(onQuit).toHaveBeenCalledOnce()
  })

  it('Escape means "keep working", the answer that loses nothing', async () => {
    const onKeepWorking = vi.fn()
    const target = await renderDialog([operation('op-1', 'copy')], 15, { onKeepWorking })
    const overlay = target.querySelector('.modal-overlay')
    overlay?.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
    expect(onKeepWorking).toHaveBeenCalledOnce()
  })

  it('opts into the topmost layer', async () => {
    const target = await renderDialog([operation('op-1', 'copy')], 15)
    expect(target.querySelector('.modal-overlay')?.classList.contains('topmost')).toBe(true)
  })

  // Windows names the action "Exit" and narrates "closing"; macOS and Linux say "quit" for both.
  it.each([
    ['macos', 'Quit while 2 operations are running?', 'Quitting in 12 seconds, so a restart or logout', 'Quit now'],
    ['windows', 'Exit while 2 operations are running?', 'Closing in 12 seconds, so a restart or sign-out', 'Exit now'],
    ['linux', 'Quit while 2 operations are running?', 'Quitting in 12 seconds, so a restart or logout', 'Quit now'],
  ] as const)('on %s, says “%s”', async (platform, title, countdown, quitButton) => {
    onTestFinished(withPlatform(platform))
    const target = await renderDialog([operation('op-1', 'copy'), operation('op-2', 'move')], 12)
    expect(target.textContent).toContain(title)
    expect(target.textContent).toContain(countdown)
    const buttons = [...target.querySelectorAll<HTMLButtonElement>('.modal-footer button')]
    expect(buttons.map((b) => b.textContent.trim())).toEqual(['Keep working', quitButton])
  })
})

/** A keydown on `el`, as a person pressing the key there; returns it to read `defaultPrevented`. */
function press(el: Element, init: KeyboardEventInit): KeyboardEvent {
  const event = new KeyboardEvent('keydown', { bubbles: true, cancelable: true, ...init })
  el.dispatchEvent(event)
  return event
}

/** One task on: `Button`'s `autoFocus` lands in the one queued at mount, so before this one's. */
async function settle(): Promise<void> {
  await tick()
  await new Promise((resolve) => setTimeout(resolve))
}

describe('QuitConfirmationDialog keys: a reflex Return never quits', () => {
  it('on the Mac, nothing takes focus and Return presses nothing; Escape and ⌘. keep working', async () => {
    onTestFinished(withConventions('macos'))
    const onQuit = vi.fn()
    const onKeepWorking = vi.fn()
    const target = await renderDialog([operation('op-1', 'copy')], 15, { onQuit, onKeepWorking })
    await settle()
    const overlay = target.querySelector<HTMLElement>('.modal-overlay')
    expect(document.activeElement).toBe(overlay)
    expect(target.querySelector('[data-dialog-default]')).toBeNull()
    const quitNow = [...target.querySelectorAll<HTMLButtonElement>('.modal-footer button')][1]
    // Even with Quit now focused: Return isn't Space.
    quitNow.focus()
    press(quitNow, { key: 'Enter' })
    expect(onQuit).not.toHaveBeenCalled()
    press(quitNow, { key: '.', code: 'Period', metaKey: true })
    expect(onKeepWorking).toHaveBeenCalledTimes(1)
  })

  it.each(['windows', 'gnome', 'kde'] as const)(
    'on %s, Keep working takes focus, so Return keeps working',
    async (desktop) => {
      onTestFinished(withConventions(desktop))
      await renderDialog([operation('op-1', 'copy')], 15)
      await settle()
      expect(document.activeElement?.textContent.trim()).toBe('Keep working')
    },
  )
})

// The layering claim, checked at the source rather than through happy-dom: the
// component styles aren't applied in this environment, so a `getComputedStyle`
// assertion here would pass on an empty string and prove nothing. These two read
// the actual declarations, which IS where the guarantee lives.
describe('the topmost layer really is above every other modal', () => {
  function read(relative: string): string {
    return readFileSync(fileURLToPath(new URL(relative, import.meta.url)), 'utf8')
  }

  function tokenValue(css: string, token: string): number {
    const match = new RegExp(`${token}:\\s*(\\d+);`).exec(css)
    expect(match, `${token} is defined in app.css`).not.toBeNull()
    return Number(match?.[1])
  }

  it('--z-modal-top outranks --z-modal', () => {
    const css = read('../../app.css')
    expect(tokenValue(css, '--z-modal-top')).toBeGreaterThan(tokenValue(css, '--z-modal'))
  })

  it('the `topmost` class is what spends that token', () => {
    const modalDialog = read('../ui/ModalDialog.svelte')
    expect(modalDialog).toContain('.modal-overlay.topmost {\n        z-index: var(--z-modal-top);')
  })
})

describe('unsent edits of files on servers', () => {
  const site: UnsentEdit = { sessionId: 'e1', fileName: 'site.conf', serverName: 'demo-server', place: 'server' }
  const deploy: UnsentEdit = { sessionId: 'e2', fileName: 'deploy.sh', serverName: null, place: 'server' }
  const labels = (target: HTMLElement): string[] =>
    [...target.querySelectorAll<HTMLButtonElement>('.modal-footer button')].map((b) => b.textContent.trim())
  const onMac = (): void => {
    onTestFinished(withPlatform('macos'))
  }

  it('alone: names the file, and says nothing about operations', async () => {
    onMac()
    const target = await renderDialog([], 15, { unsentEdits: [site] })
    expect(target.textContent).toContain('site.conf has changes that aren’t saved back yet')
    expect(target.textContent).toContain('keep them on this Mac until you open Cmdr again')
    expect(target.textContent).toContain('keeping your edits for later')
    expect(target.textContent).toContain('on “demo-server”')
    expect(target.textContent).not.toContain('Still running')
    expect(target.textContent).not.toContain('half-written')
    expect(labels(target)).toEqual(['Cancel', 'Quit and keep for later', 'Upload and quit'])
    expect(target.querySelector('.btn-danger')).toBeNull()
  })

  it('offers to upload for a phone too, and to save back once one is in a zip', async () => {
    onMac()
    const phone: UnsentEdit = { sessionId: 'e3', fileName: 'notes.txt', serverName: 'Demo phone', place: 'device' }
    const zipped: UnsentEdit = { sessionId: 'e4', fileName: 'index.html', serverName: 'demo.zip', place: 'zip' }
    expect(labels(await renderDialog([], 15, { unsentEdits: [phone] }))).toContain('Upload and quit')
    const target = await renderDialog([], 15, { unsentEdits: [site, zipped] })
    expect(labels(target)).toEqual(['Cancel', 'Quit and keep for later', 'Save back and quit'])
    expect(target.textContent).toContain('in “demo.zip”')
  })

  it('several: counts them', async () => {
    onMac()
    const target = await renderDialog([], 15, { unsentEdits: [site, deploy] })
    expect(target.textContent).toContain('2 files have changes that aren’t saved back yet')
  })

  it('beside an operation: leads with what gets cut short, and keeps both honest', async () => {
    onMac()
    const target = await renderDialog([operation('op-1', 'copy')], 15, { unsentEdits: [site] })
    expect(target.textContent).toContain('Quit while an operation is running?')
    expect(target.textContent).toContain('half-written')
    expect(target.textContent).toContain('They stay safe on this Mac')
    expect(target.textContent).toContain('Still running')
    expect(target.textContent).toContain('Not saved back yet')
    expect(labels(target)).toEqual(['Cancel', 'Quit and keep for later', 'Upload and quit'])
    // Every way out but Cancel cuts the copy short, so none of them is a default.
    expect(target.querySelectorAll('.btn-danger')).toHaveLength(2)
    expect(target.querySelector('[data-dialog-default]')).toBeNull()
  })

  it('answers through its callbacks, with uploading as the default when nothing runs', async () => {
    onMac()
    const onUploadAndQuit = vi.fn()
    const onQuit = vi.fn()
    const target = await renderDialog([], 15, { unsentEdits: [site], onUploadAndQuit, onQuit })
    target.querySelector<HTMLButtonElement>('[data-dialog-default]')?.click()
    expect(onUploadAndQuit).toHaveBeenCalledOnce()
    expect(onQuit).not.toHaveBeenCalled()
  })

  it('uploading: says what it waits for, what’s done, and still lets go', async () => {
    onMac()
    const target = await renderDialog([], 42, {
      unsentEdits: [site, deploy],
      uploadedEditIds: ['e1'],
      uploading: true,
    })
    expect(target.textContent).toContain('Cmdr quits once that’s done, or in 42 seconds')
    expect([...target.querySelectorAll('.operation')].map((row) => row.textContent.includes('Saved back'))).toEqual([
      true,
      false,
    ])
    expect(labels(target)).toEqual(['Cancel', 'Quit and keep for later'])
  })

  it('says “exit” on Windows', async () => {
    onTestFinished(withPlatform('windows'))
    const target = await renderDialog([], 15, { unsentEdits: [site] })
    expect(target.textContent).toContain('Closing in 15 seconds and keeping your edits for later')
    expect(labels(target)).toEqual(expect.arrayContaining(['Exit and keep for later', 'Upload and exit']))
  })
})
