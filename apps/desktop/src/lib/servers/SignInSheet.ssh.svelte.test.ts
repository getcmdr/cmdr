/**
 * The sheet over an SFTP server that takes keys: ❌ never a password box where no password
 * can work, a passphrase by its own name, and no key shown to a server before somebody
 * pressed the button that says so.
 */

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { tick } from 'svelte'
import type { SignInShape } from '#lib/ipc/bindings.js'
import type { SignInAttempt, SignInAttemptOutcome, SignInSheetRequest, SignInSubmission } from './sign-in-contract'
import { buttonSaying, exactButton, flush, protocolTab, renderSheet, typeInto } from './test-helpers'

const mocks = vi.hoisted(() => ({ openPicker: vi.fn<() => Promise<string | null>>() }))

vi.mock('#lib/tauri-commands/index.js', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  notifyDialogOpened: vi.fn(() => Promise.resolve()),
  notifyDialogClosed: vi.fn(() => Promise.resolve()),
  listSavedServers: vi.fn(() => Promise.resolve([])),
  getHomeFolder: vi.fn(() => Promise.resolve('/Users/test_user_1')),
}))
vi.mock('@tauri-apps/plugin-dialog', () => ({ open: mocks.openPicker }))
vi.mock('#lib/updates/picker-refused.js', () => ({ noticeIfPickerRefused: vi.fn(() => Promise.resolve()) }))

const KEYS_ONLY: SignInShape = { kind: 'ssh', ask: 'keys', passwordAccepted: false }
const BOTH: SignInShape = { kind: 'ssh', ask: 'password', passwordAccepted: true }
const PASSPHRASE: SignInShape = { kind: 'ssh', ask: 'key_passphrase', passwordAccepted: false }
const KEY = '/Users/test_user_1/.ssh/id_ed25519'

let submissions: SignInSubmission[]
let answers: SignInAttemptOutcome[]

beforeEach(() => {
  submissions = []
  answers = []
  mocks.openPicker.mockReset().mockResolvedValue(KEY)
})
afterEach(() => {
  document.body.innerHTML = ''
})

const attempt: SignInAttempt = (submission) => {
  submissions.push(submission)
  return Promise.resolve(answers.shift() ?? { kind: 'connected', volumeId: 'sftp-x' })
}

function asking(shape: SignInShape, over: Partial<Extract<SignInSheetRequest, { mode: 'sign-in' }>> = {}) {
  return renderSheet({
    mode: 'sign-in',
    remembered: false,
    endpoint: {
      protocol: 'sftp',
      displayName: 'Testnas',
      address: 'testnas.local:22',
      host: 'testnas.local',
      username: 'test_user_1',
    },
    shape,
    attempt,
    ...over,
  })
}

const secretField = () => document.body.querySelector<HTMLInputElement>('#sign-in-secret')
const secretLabel = () => document.body.querySelector('label[for="sign-in-secret"]')?.textContent
const refusal = () => document.body.querySelector('[role="alert"]')?.textContent

describe('a server that takes only keys', () => {
  it('says so, with two ways to pick a key and no password box', async () => {
    await asking(KEYS_ONLY)

    expect(document.body.textContent).toContain('This server only accepts SSH keys.')
    expect(secretField()).toBeNull()
    expect(document.body.textContent).not.toContain('Password')
    expect(document.body.textContent).not.toContain('Use a password instead')
    expect(buttonSaying('Choose a key file…')).toBeDefined()
    // ❗ Return must not show somebody's keys to a server.
    expect(document.body.querySelector('[data-dialog-default]')).toBeNull()
    document.body
      .querySelector('[role="dialog"]')
      ?.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }))
    await flush()
    expect(submissions).toEqual([])
  })

  it('offers the agent’s keys once the button is pressed, and says when they were turned down', async () => {
    answers = [{ kind: 'refused', refusal: 'ssh_keys_rejected', shape: KEYS_ONLY }]
    const { done } = await asking(KEYS_ONLY)

    exactButton('Use my SSH keys').click()
    await flush()
    expect(submissions).toEqual([{ mode: 'sign-in', secret: null, username: null, ssh: { kind: 'agent' } }])
    expect(refusal()).toBe('testnas.local didn’t accept your SSH keys for test_user_1.')

    exactButton('Use my SSH keys').click()
    await flush()
    expect(done).toEqual([{ kind: 'connected', volumeId: 'sftp-x' }])
  })

  it('asks for an encrypted key file’s passphrase by name, and sends both', async () => {
    answers = [
      { kind: 'refused', refusal: 'key_passphrase_needed', shape: PASSPHRASE },
      { kind: 'refused', refusal: 'key_passphrase_rejected', shape: PASSPHRASE },
    ]
    await asking(KEYS_ONLY)

    buttonSaying('Choose a key file…').click()
    await flush()
    expect(submissions[0]).toMatchObject({ secret: null, ssh: { kind: 'key_file', path: KEY } })
    expect(secretLabel()).toBe('Key passphrase')
    expect(refusal(), 'nobody typed a passphrase yet').toBeUndefined()

    const way = { kind: 'key_file', path: KEY }
    typeInto(secretField() as HTMLInputElement, 'nope')
    await tick()
    exactButton('Sign in').click()
    await flush()
    expect(submissions[1]).toMatchObject({ secret: { secret: 'nope' }, ssh: way })
    expect(refusal()).toBe('That passphrase doesn’t unlock the key file.')

    typeInto(secretField() as HTMLInputElement, 'letmein')
    await tick()
    exactButton('Sign in').click()
    await flush()
    expect(submissions[2]).toMatchObject({ secret: { secret: 'letmein' }, ssh: way })
  })

  it('runs nothing when the file panel is cancelled', async () => {
    mocks.openPicker.mockResolvedValue(null)
    await asking(KEYS_ONLY)
    buttonSaying('Choose a key file…').click()
    await flush()
    expect(submissions).toEqual([])
  })
})

describe('a server that takes both', () => {
  it('opens on the password, sent as one, and switches to a key and back', async () => {
    answers = [{ kind: 'refused', refusal: 'authentication_rejected', shape: BOTH }]
    await asking(BOTH)
    expect(secretLabel()).toBe('Password')

    typeInto(secretField() as HTMLInputElement, 'hunter2')
    await tick()
    exactButton('Sign in').click()
    await flush()
    expect(submissions[0]).toMatchObject({ secret: { secret: 'hunter2' }, ssh: { kind: 'password' } })
    expect(refusal()).toBe('That password didn’t work for test_user_1.')

    exactButton('Use an SSH key instead').click()
    await flush()
    expect(secretField()).toBeNull()
    expect(refusal()).toBeUndefined()
    expect(document.body.textContent).not.toContain('only accepts SSH keys')

    exactButton('Use a password instead').click()
    await flush()
    expect(secretField()?.value, 'what was typed for another question is gone').toBe('')
  })
})

it('uses the saved key file for a passphrase nobody picked a file for', async () => {
  await asking(PASSPHRASE)
  expect(secretLabel()).toBe('Key passphrase')
  typeInto(secretField() as HTMLInputElement, 'letmein')
  await tick()
  exactButton('Sign in').click()
  await flush()
  expect(submissions[0]).toMatchObject({ secret: { secret: 'letmein' }, ssh: { kind: 'key_passphrase' } })
})

it('keeps a password-only server the way it was', async () => {
  await asking({ kind: 'password' })
  expect(secretLabel()).toBe('Password')
  expect(document.body.textContent).not.toContain('SSH key')
})

describe('leaving the sheet', () => {
  it('calls the running round off, and ignores what it answers', async () => {
    let signal: AbortSignal | undefined
    let answer: (outcome: SignInAttemptOutcome) => void = () => {}
    const { done } = await asking(KEYS_ONLY, {
      attempt: (_submission, calledOff) => {
        signal = calledOff
        return new Promise((resolve) => {
          answer = resolve
        })
      },
    })
    exactButton('Use my SSH keys').click()
    await flush()
    expect(signal?.aborted).toBe(false)

    exactButton('Cancel').click()
    await flush()
    expect(signal?.aborted).toBe(true)
    answer({ kind: 'connected', volumeId: 'sftp-x' })
    await flush()
    expect(done).toEqual([{ kind: 'cancelled' }])
  })

  it('offers another account only where the account names the place', async () => {
    const { done } = await asking(KEYS_ONLY)
    exactButton('Use a different account…').click()
    await flush()
    expect(done).toEqual([{ kind: 'different_account' }])
    document.body.innerHTML = ''

    await asking(
      { kind: 'username_password', guestAllowed: false },
      {
        endpoint: {
          protocol: 'smb',
          displayName: 'media',
          address: 'testnas/media',
          host: 'testnas',
          username: 'test_user_1',
        },
      },
    )
    expect(document.body.textContent).not.toContain('Use a different account…')
  })
})

describe('adding a server that takes only keys', () => {
  it('puts the fix under the key file, and names the passphrase field for what it is', async () => {
    answers = [
      { kind: 'refused', refusal: 'ssh_keys_only', shape: KEYS_ONLY },
      { kind: 'refused', refusal: 'key_passphrase_needed', shape: PASSPHRASE },
    ]
    await renderSheet({ mode: 'add', prefill: 'sftp://test_user_1@testnas.local', attempt })
    expect(protocolTab('SFTP').getAttribute('aria-selected')).toBe('true')

    exactButton('Add and open').click()
    await flush()
    expect(document.body.querySelector<HTMLDetailsElement>('details.advanced')?.open).toBe(true)
    expect(document.body.querySelector('#server-key-file-refusal')?.textContent).toContain('only accepts SSH keys')

    typeInto(document.body.querySelector('#server-key-file') as HTMLInputElement, KEY)
    await tick()
    exactButton('Add and open').click()
    await flush()
    const label = () => document.body.querySelector('label[for="server-secret"]')?.textContent
    expect(label()).toBe('Key passphrase')

    typeInto(document.body.querySelector('#server-secret') as HTMLInputElement, 'letmein')
    await tick()
    expect(label(), 'typing the passphrase leaves the question standing').toBe('Key passphrase')
    exactButton('Add and open').click()
    await flush()
    expect(submissions[2]).toMatchObject({ secret: { secret: 'letmein' }, ssh: { kind: 'key_passphrase' } })
  })
})
