import { describe, expect, it } from 'vitest'
import type { SshConfigHost } from '#lib/ipc/bindings.js'
import { applyParsedAddress, emptyServerForm, serverTargetFrom } from './server-form'
import { parseServerAddress } from './address-parser'
import { formPatchFromSshHost, sshHostItems, sshHostNamed } from './ssh-hosts'

const testbox: SshConfigHost = {
  alias: 'testbox',
  host: 'box.example.com',
  port: 2222,
  username: 'test_user_1',
  keyFile: '/keys/id_test',
  proxy: null,
}

describe('ssh hosts in the add form', () => {
  it('fills the address, the account, and the key, and leaves the agent switch alone', () => {
    for (const useAgent of [true, false]) {
      const patched = { ...emptyServerForm(), protocol: 'sftp' as const, useAgent, ...formPatchFromSshHost(testbox) }
      // The sheet re-reads the address after every change to it: the account must survive that.
      const form = applyParsedAddress(patched, parseServerAddress(patched.address))
      expect(serverTargetFrom(form)).toMatchObject({
        host: 'box.example.com',
        port: 2222,
        username: 'test_user_1',
        keyFile: '/keys/id_test',
        useAgent,
      })
    }
  })

  it('leaves port 22 unsaid and the key field empty when there is none', () => {
    expect(formPatchFromSshHost({ ...testbox, port: 22, keyFile: null })).toEqual({
      address: 'box.example.com',
      username: 'test_user_1',
      keyFile: '',
    })
  })

  it('lists a name behind a proxy with the reason, unpickable', () => {
    const items = sshHostItems([
      testbox,
      { ...testbox, alias: 'jumped', proxy: { kind: 'jump', host: 'bastion' } },
      { ...testbox, alias: 'carried', proxy: { kind: 'command' } },
    ])
    expect(items).toEqual([
      { value: 'testbox', label: 'testbox', description: undefined, disabled: false },
      {
        value: 'jumped',
        label: 'jumped',
        description: 'Goes through bastion, which Cmdr doesn’t support yet',
        disabled: true,
      },
      {
        value: 'carried',
        label: 'carried',
        description: 'Goes through a proxy command, which Cmdr doesn’t support yet',
        disabled: true,
      },
    ])
  })

  it('takes a typed name only when it is the whole address', () => {
    expect(sshHostNamed([testbox], ' testbox ')).toBe(testbox)
    for (const typed of ['test', 'Testbox', 'me@testbox', 'testbox:22', '']) {
      expect(sshHostNamed([testbox], typed)).toBeUndefined()
    }
  })
})
