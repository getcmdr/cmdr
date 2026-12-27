/** The add sheet's "You already have this one" step: its three answers, and which one Return gets (#1690). */

import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi } from 'vitest'
import { pastPendingFrames } from '#lib/test-frames.js'
import { withConventions } from '#lib/platform/test-platform.js'
import { ALL_CONVENTION_DESKTOPS, pressReturnOnFooterButtons } from '#lib/ui/test-return-safety.js'
import type { SignInAttemptOutcome, SignInSubmission } from './sign-in-contract'
import { buttonSaying, exactButton, flush, renderSheet } from './test-helpers'

vi.mock('#lib/tauri-commands/index.js', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  notifyDialogOpened: vi.fn(() => Promise.resolve()),
  notifyDialogClosed: vi.fn(() => Promise.resolve()),
  listSavedServers: vi.fn(() => Promise.resolve([])),
}))

let submissions: SignInSubmission[] = []

beforeEach(() => {
  submissions = []
})
afterEach(() => {
  document.body.innerHTML = ''
})

const updates = () => submissions.filter((s) => s.mode === 'add' && s.replacesSaved)

/** The sheet, asking about a saved server after “Add and open”. */
async function askingSheet() {
  const sheet = await renderSheet({
    mode: 'add',
    prefill: 'sftp://test_user_1@testnas.local',
    attempt: (submission): Promise<SignInAttemptOutcome> => {
      submissions.push(submission)
      return Promise.resolve(
        submission.mode === 'add' && submission.replacesSaved
          ? { kind: 'connected', volumeId: 'v1' }
          : { kind: 'already_saved', saved: { volumeId: 'v1', name: 'Testnas' } },
      )
    },
  })
  buttonSaying('Add and open').click()
  await flush()
  return sheet
}

describe('SignInSheet: a server that is saved already', () => {
  it('asks in place of the form, by the saved server’s name', async () => {
    const { done } = await askingSheet()
    expect(document.body.textContent).toContain('You already have “Testnas”')
    expect(document.body.querySelector('input')).toBeNull()
    expect(done).toEqual([])
  })

  it('“Open it” closes on the saved server and sends nothing more', async () => {
    const { done } = await askingSheet()
    exactButton('Open it').click()
    await flush()
    expect(done).toEqual([{ kind: 'open_saved', volumeId: 'v1' }])
    expect(submissions).toHaveLength(1)
  })

  it('“Update it” carries on with what was pressed', async () => {
    const { done } = await askingSheet()
    exactButton('Update it').click()
    await flush()
    expect(submissions[1]).toEqual({ ...submissions[0], replacesSaved: true })
    expect(done).toEqual([{ kind: 'connected', volumeId: 'v1' }])
  })

  it('“Back” returns to the form with everything still typed', async () => {
    const { done } = await askingSheet()
    exactButton('Back').click()
    await flush()
    const typed = [...document.body.querySelectorAll('input')].map((input) => input.value)
    expect(typed.some((value) => value.includes('testnas.local'))).toBe(true)
    expect(document.body.contains(document.activeElement) && document.activeElement?.tagName).toBe('INPUT')
    buttonSaying('Add and open').click()
    await flush()
    expect(submissions[1]).toEqual(submissions[0])
    expect(done).toEqual([])
  })

  it.each(ALL_CONVENTION_DESKTOPS)('gives the focus to “Open it”, and Return never updates, on %s', async (desktop) => {
    onTestFinished(withConventions(desktop))
    await askingSheet()
    await pastPendingFrames()
    expect(document.activeElement).toBe(exactButton('Open it'))
    const update = exactButton('Update it')
    // Off the Mac a focused button takes its own Return, so “Update it” itself is the one left out.
    pressReturnOnFooterButtons(document.body, (button) => button === exactButton('Open it') || button === update)
    await flush()
    expect(updates()).toEqual([])
  })
})
