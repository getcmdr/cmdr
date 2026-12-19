/**
 * Tier 3 a11y tests for `BackgroundSection.svelte`, in each state the login row can show.
 */

import { describe, it, vi } from 'vitest'
import { mount, tick } from 'svelte'
import { expectNoA11yViolations } from '#lib/test-a11y.js'
import type { LoginItemState } from '#lib/ipc/bindings.js'

const state = vi.hoisted(() => ({ keepRunning: true, loginState: 'off' }))

vi.mock('#lib/settings/settings-store.js', () => ({
  getSetting: vi.fn((key: string) => (key === 'behavior.keepRunningInBackground' ? state.keepRunning : undefined)),
  setSetting: vi.fn(() => Promise.resolve()),
  resetSetting: vi.fn(),
  isModified: vi.fn(() => false),
  onSpecificSettingChange: vi.fn(() => () => {}),
  onSettingChange: vi.fn(() => () => {}),
}))

vi.mock('#lib/ipc/bindings.js', () => ({
  commands: {
    getOpenAtLogin: () => Promise.resolve(state.loginState),
    setOpenAtLogin: () => Promise.resolve({ status: 'ok', data: state.loginState }),
  },
}))

import BackgroundSection from './BackgroundSection.svelte'

async function render(keepRunning: boolean, loginState: LoginItemState): Promise<HTMLDivElement> {
  state.keepRunning = keepRunning
  state.loginState = loginState
  const target = document.createElement('div')
  document.body.appendChild(target)
  mount(BackgroundSection, { target, props: { searchQuery: '' } })
  await tick()
  await tick()
  await tick()
  return target
}

describe('BackgroundSection a11y', () => {
  it('background mode off has no a11y violations', async () => {
    await expectNoA11yViolations(await render(false, 'off'))
  })

  it('start at login on has no a11y violations', async () => {
    await expectNoA11yViolations(await render(true, 'on'))
  })

  it('waiting for approval has no a11y violations', async () => {
    await expectNoA11yViolations(await render(true, 'needsApproval'))
  })

  it('unavailable has no a11y violations', async () => {
    await expectNoA11yViolations(await render(true, 'unavailable'))
  })
})
