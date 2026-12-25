import { afterEach, describe, it } from 'vitest'
import { mount, tick } from 'svelte'
import { expectNoA11yViolations } from '#lib/test-a11y.js'
import type { SshConfigHost } from '#lib/ipc/bindings.js'
import SftpAddressField from './SftpAddressField.svelte'

afterEach(() => {
  document.body.innerHTML = ''
})

const HOSTS: SshConfigHost[] = [
  { alias: 'testbox', host: 'testbox.local', port: 22, username: 'test_user_1', keyFile: null, proxy: null },
  {
    alias: 'testfar',
    host: 'testfar.local',
    port: 22,
    username: 'test_user_1',
    keyFile: null,
    proxy: { kind: 'jump', host: 'testbox' },
  },
]

describe('the address field with SSH config names', () => {
  for (const invalid of [false, true]) {
    it(`has no violations${invalid ? ' with a refused address' : ''}`, async () => {
      const el = document.createElement('div')
      document.body.appendChild(el)
      mount(SftpAddressField, {
        target: el,
        props: { value: '', hosts: HOSTS, disabled: false, invalid, onTyped: () => {}, onHost: () => {} },
      })
      await tick()
      await expectNoA11yViolations(el)
    })
  }
})
