/**
 * The add sheet with an SSH config on this computer: its names in the SFTP address field, and what
 * picking one, or typing one out, puts in the form (#194).
 */

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { tick } from 'svelte'
import type { SignInAttemptOutcome, SignInSubmission } from './sign-in-contract'
import type { SshConfigHost } from '#lib/ipc/bindings.js'
import { exactButton, flush, protocolTab, renderSheet, typeInto } from './test-helpers'

const host = (alias: string, rest: Partial<SshConfigHost> = {}): SshConfigHost => ({
  alias,
  host: `${alias}.example.com`,
  port: 2222,
  username: 'test_user_1',
  keyFile: '/keys/id_test',
  proxy: null,
  ...rest,
})

const { listSshConfigHosts } = vi.hoisted(() => ({ listSshConfigHosts: vi.fn() }))

vi.mock('#lib/tauri-commands/index.js', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  notifyDialogOpened: vi.fn(() => Promise.resolve()),
  notifyDialogClosed: vi.fn(() => Promise.resolve()),
  listSavedServers: vi.fn(() => Promise.resolve([])),
  listSshConfigHosts,
}))

vi.mock('@tauri-apps/plugin-dialog', () => ({ open: vi.fn(() => Promise.resolve(null)) }))

let submissions: SignInSubmission[] = []

beforeEach(() => {
  submissions = []
  listSshConfigHosts.mockReset()
  listSshConfigHosts.mockResolvedValue([
    host('testbox'),
    host('keyless', { keyFile: null, port: 22 }),
    host('jumped', { proxy: { kind: 'jump', host: 'bastion' } }),
  ])
})

afterEach(() => {
  document.body.innerHTML = ''
})

function input(id: string): HTMLInputElement {
  const found = document.body.querySelector<HTMLInputElement>(`#${id}`)
  if (!found) throw new Error(`no #${id}`)
  return found
}

const address = () => input('server-address')
const rows = () =>
  [...document.body.querySelectorAll<HTMLElement>('.combobox-item')].map((row) => row.textContent.trim())

async function openSftpSheet() {
  const attempt = (submission: SignInSubmission): Promise<SignInAttemptOutcome> => {
    submissions.push(submission)
    return Promise.resolve({ kind: 'refused', refusal: 'unreachable' })
  }
  await renderSheet({ mode: 'add', protocol: 'sftp', attempt })
  await flush()
}

async function type(value: string) {
  // As a person does: the list's machine reads typing only while its field has focus.
  address().focus()
  await flush()
  typeInto(address(), value)
  await flush()
}

async function pressReturn() {
  address().dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))
  await flush()
}

/** Focus moves on, as Tab or a click elsewhere moves it. */
async function leaveTheField() {
  input('server-username').focus()
  await flush()
}

async function browse() {
  address().click()
  await flush()
}

async function pick(alias: string) {
  const row = [...document.body.querySelectorAll<HTMLElement>('.combobox-item')].find((el) =>
    el.textContent.includes(alias),
  )
  if (!row) throw new Error(`no row for ${alias}`)
  row.click()
  await flush()
}

const targets = () => submissions.map((submission) => (submission.mode === 'add' ? submission.target : null))

describe('SignInSheet: names from the SSH config', () => {
  it('reads the config only once SFTP is on screen, and never for another protocol', async () => {
    await renderSheet({ mode: 'add', attempt: () => Promise.resolve({ kind: 'handed_off' }) })
    expect(listSshConfigHosts).not.toHaveBeenCalled()
    protocolTab('SFTP').click()
    await flush()
    expect(listSshConfigHosts).toHaveBeenCalledTimes(1)
    expect(address().getAttribute('role')).toBe('combobox')
    protocolTab('SMB').click()
    await flush()
    expect(address().getAttribute('role')).toBeNull()
  })

  it('stays the plain field with no names to offer', async () => {
    for (const answer of [() => Promise.resolve([]), () => Promise.reject(new Error('no bridge'))]) {
      listSshConfigHosts.mockImplementation(answer)
      await openSftpSheet()
      expect(address().getAttribute('role')).toBeNull()
      document.body.innerHTML = ''
    }
  })

  it('keeps the caret in the address when the field turns into a list', async () => {
    await openSftpSheet()
    expect(address().getAttribute('role')).toBe('combobox')
    expect(document.activeElement).toBe(address())
    expect(document.body.querySelector('label[for="server-address"]')).not.toBeNull()
  })

  it('lists every name, says why one can’t be picked, and doesn’t pick it', async () => {
    await openSftpSheet()
    await browse()
    expect(rows()).toHaveLength(3)
    expect(rows()[2]).toContain('Goes through bastion, which Cmdr doesn’t support yet')
    await pick('jumped')
    expect(address().value).toBe('')
  })

  it('fills the address, account, and key from a pick, opens Advanced, and leaves them editable', async () => {
    await openSftpSheet()
    await browse()
    await pick('testbox')
    expect(address().value).toBe('testbox.example.com:2222')
    expect(input('server-username').value).toBe('test_user_1')
    expect(input('server-key-file').value).toBe('/keys/id_test')
    expect(document.body.querySelector<HTMLDetailsElement>('details.advanced')?.open).toBe(true)

    typeInto(input('server-username'), 'test_user_9')
    await tick()
    exactButton('Add').click()
    await flush()
    expect(targets()).toEqual([
      expect.objectContaining({
        host: 'testbox.example.com',
        port: 2222,
        username: 'test_user_9',
        keyFile: '/keys/id_test',
        useAgent: true,
      }),
    ])
  })

  it('takes a name typed out in full on Return, in the round that Return starts', async () => {
    await openSftpSheet()
    await type('testbox')
    expect(address().value, 'nothing is swapped mid-word').toBe('testbox')
    await pressReturn()
    expect(targets()).toEqual([
      expect.objectContaining({ host: 'testbox.example.com', port: 2222, username: 'test_user_1' }),
    ])
  })

  it('takes a typed name on the way out of the field, once', async () => {
    await openSftpSheet()
    // This one's address is its own name, so a second fill would undo the edit below.
    listSshConfigHosts.mockResolvedValue([host('nas.lan', { host: 'nas.lan', port: 22 })])
    protocolTab('SMB').click()
    await flush()
    protocolTab('SFTP').click()
    await flush()
    await type('nas.lan')
    await leaveTheField()
    expect(input('server-username').value).toBe('test_user_1')
    typeInto(input('server-username'), 'test_user_9')
    await tick()
    address().focus()
    await leaveTheField()
    expect(input('server-username').value).toBe('test_user_9')
  })

  it('narrows to what’s typed, and steps aside for an address that isn’t a name', async () => {
    await openSftpSheet()
    await type('KEY')
    expect(rows()).toEqual(['keyless'])
    await type('test_user_1@192.168.50.20')
    expect(address().getAttribute('aria-expanded')).toBe('false')
    await pressReturn()
    expect(targets()).toEqual([expect.objectContaining({ host: '192.168.50.20', username: 'test_user_1' })])
  })

  it('warns under a typed name that goes through another server, and fills nothing', async () => {
    await openSftpSheet()
    await type('jumped')
    expect(document.body.querySelector('#server-address-warning')?.textContent).toBe(
      'Goes through bastion, which Cmdr doesn’t support yet',
    )
    await leaveTheField()
    expect(address().value).toBe('jumped')
  })
})
