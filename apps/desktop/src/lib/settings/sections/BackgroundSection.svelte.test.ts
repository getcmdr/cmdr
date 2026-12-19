/**
 * Tier-3 tests for `BackgroundSection.svelte`: the background-mode switch and the OS-backed
 * "Open Cmdr at login" row beside it.
 *
 * Pins the contract:
 *   - Both rows render in one card.
 *   - The login switch is greyed out while background mode is off, and while the OS says this
 *     copy can't start at login (with the reason under it).
 *   - It reads the OS's answer, and a change shows the state the OS was left in.
 */

import { describe, it, expect, vi, beforeEach } from 'vitest'
import { mount, tick } from 'svelte'

const state = vi.hoisted(() => ({
  keepRunning: false,
  loginState: 'off',
}))
const setOpenAtLogin = vi.hoisted(() => vi.fn<(enabled: boolean) => Promise<unknown>>())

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
    setOpenAtLogin: (enabled: boolean) => setOpenAtLogin(enabled),
  },
}))

import BackgroundSection from './BackgroundSection.svelte'

async function mountSection(): Promise<HTMLDivElement> {
  const target = document.createElement('div')
  document.body.appendChild(target)
  mount(BackgroundSection, { target, props: { searchQuery: '' } })
  await tick()
  await tick()
  await tick()
  return target
}

function loginSwitch(target: HTMLElement): HTMLInputElement {
  const control = target.querySelector<HTMLInputElement>('input[data-test="open-at-login-switch"]')
  if (!control) throw new Error('no login switch')
  return control
}

describe('BackgroundSection', () => {
  beforeEach(() => {
    state.keepRunning = false
    state.loginState = 'off'
    setOpenAtLogin.mockReset()
    document.body.innerHTML = ''
  })

  it('renders both rows in one card', async () => {
    const target = await mountSection()
    expect(target.querySelectorAll('.section-card')).toHaveLength(1)
    expect(target.textContent).toContain('Keep Cmdr running when you close the window')
    expect(target.textContent).toContain('Open Cmdr at login')
  })

  it('greys the login switch out while background mode is off', async () => {
    const target = await mountSection()
    expect(loginSwitch(target).disabled).toBe(true)
  })

  it('offers the login switch once background mode is on', async () => {
    state.keepRunning = true
    const target = await mountSection()
    expect(loginSwitch(target).disabled).toBe(false)
  })

  it('says why when this copy of Cmdr can’t open at login', async () => {
    state.keepRunning = true
    state.loginState = 'unavailable'
    const target = await mountSection()
    expect(loginSwitch(target).disabled).toBe(true)
    expect(target.querySelector('[data-test="open-at-login-note"]')?.textContent).toContain(
      'Only the installed app can open at login.',
    )
  })

  it('points to System Settings while macOS waits for approval', async () => {
    state.keepRunning = true
    state.loginState = 'needsApproval'
    const target = await mountSection()
    expect(target.querySelector('[data-test="open-at-login-note"]')?.textContent).toContain('To finish, allow Cmdr')
  })

  it('turning it on asks the OS and shows what the OS was left in', async () => {
    state.keepRunning = true
    setOpenAtLogin.mockResolvedValue({ status: 'ok', data: 'on' })
    const target = await mountSection()
    loginSwitch(target).click()
    await tick()
    await tick()
    await tick()
    expect(setOpenAtLogin).toHaveBeenCalledWith(true)
    expect(loginSwitch(target).checked).toBe(true)
  })
})
