import { afterEach, describe, it } from 'vitest'
import { mount, tick } from 'svelte'
import { expectNoA11yViolations } from '#lib/test-a11y.js'
import SshKeyButtons from './SshKeyButtons.svelte'
import SignInCredentialFields from './SignInCredentialFields.svelte'

afterEach(() => {
  document.body.innerHTML = ''
})

function target(): HTMLElement {
  const el = document.createElement('div')
  document.body.appendChild(el)
  return el
}

describe('picking an SSH key', () => {
  for (const busy of [false, true]) {
    it(`the question and its buttons have no violations${busy ? ' while a round runs' : ''}`, async () => {
      const el = target()
      mount(SignInCredentialFields, {
        target: el,
        props: {
          shape: { kind: 'ssh', ask: 'keys', passwordAccepted: true },
          sshAsk: 'keys',
          onSshAsk: () => {},
          onDifferentAccount: () => {},
          accountLabel: 'test_user_1',
          username: 'test_user_1',
          secret: '',
          remember: false,
          guest: false,
          disabled: busy,
          onChange: () => {},
        },
      })
      mount(SshKeyButtons, { target: el, props: { busy, describedby: 'sign-in-keys-help', onPick: () => {} } })
      await tick()
      await expectNoA11yViolations(el)
    })
  }
})
