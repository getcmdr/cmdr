/**
 * The rendered wake indicator: which state puts what in the corner, and what pressing it does.
 *
 * The gate itself (which states are allowed to render at all) is `wake-indicator.svelte.test.ts`'s
 * subject. This file is about what the user sees and touches once a state has been allowed
 * through, so the state module is stubbed and only the markup is real.
 */

import { beforeEach, describe, expect, it, vi } from 'vitest'
import { flushSync, mount } from 'svelte'
import type { WakeIndicatorMode } from './wake-indicator.svelte'
import WakeIndicator from './WakeIndicator.svelte'

const { indicator } = vi.hoisted(() => ({
  indicator: {
    mode: 'silent',
    state: { thinkingIn: null as number | null, readiness: 'ready', proactive: true },
    openWakeThread: vi.fn<() => Promise<void>>(() => Promise.resolve()),
    stopWake: vi.fn<() => Promise<void>>(() => Promise.resolve()),
  },
}))
const { settingsWindow } = vi.hoisted(() => ({
  settingsWindow: { openSettingsWindow: vi.fn<(...args: unknown[]) => Promise<void>>(() => Promise.resolve()) },
}))

vi.mock('./wake-indicator.svelte', () => ({
  wakeIndicator: indicator.state,
  wakeIndicatorMode: () => indicator.mode,
  openWakeThread: indicator.openWakeThread,
  stopWake: indicator.stopWake,
  wakeProviderName: () => 'Test Provider',
}))
vi.mock('#lib/settings/settings-window.js', () => settingsWindow)
const { activityWindow } = vi.hoisted(() => ({
  activityWindow: { openActivityWindow: vi.fn<() => Promise<void>>(() => Promise.resolve()) },
}))
vi.mock('#lib/activity/activity-window.js', () => activityWindow)

function mountIndicator(mode: WakeIndicatorMode): HTMLElement {
  indicator.mode = mode
  const host = document.createElement('div')
  document.body.appendChild(host)
  mount(WakeIndicator, { target: host })
  flushSync()
  return host
}

beforeEach(() => {
  vi.clearAllMocks()
  document.body.innerHTML = ''
})

describe('the wake indicator', () => {
  it('puts nothing in the corner when it has nothing to say', () => {
    const host = mountIndicator('silent')

    expect(host.querySelector('.wake-indicator')).toBeNull()
  })

  it('offers a way in, the activity record, AND a way out while a wake is thinking', () => {
    // The way in and the way out, always: a background turn spending the user's money that can
    // only be watched is not cancelable, which `docs/design-principles.md` rules out.
    const host = mountIndicator('thinking')

    expect(host.querySelectorAll('button')).toHaveLength(3)
  })

  it('opens the wake thread, then the AI activity window, then stops the wake, button by button', async () => {
    const host = mountIndicator('thinking')
    const [open, activity, stop] = [...host.querySelectorAll('button')]

    open.click()
    expect(indicator.openWakeThread).toHaveBeenCalledTimes(1)
    expect(indicator.stopWake).not.toHaveBeenCalled()

    activity.click()
    await vi.waitFor(() => {
      expect(activityWindow.openActivityWindow).toHaveBeenCalledTimes(1)
    })

    stop.click()
    expect(indicator.stopWake).toHaveBeenCalledTimes(1)
  })

  it('names every button, since none carries visible text', () => {
    const host = mountIndicator('thinking')

    for (const button of host.querySelectorAll('button')) {
      expect((button.getAttribute('aria-label') ?? '').length).toBeGreaterThan(0)
    }
  })

  it('shows one button for a gap, and says which gap it is', () => {
    const fda = mountIndicator('needsFullDiskAccess')
    const fdaLabel = fda.querySelector('button')?.getAttribute('aria-label') ?? ''
    document.body.innerHTML = ''
    const key = mountIndicator('needsApiKey')
    const keyLabel = key.querySelector('button')?.getAttribute('aria-label') ?? ''

    expect(key.querySelectorAll('button')).toHaveLength(1)
    expect(fdaLabel.length).toBeGreaterThan(0)
    // ❌ The two gaps must not share a label: they send the user to different screens, and a
    // shared sentence would send half of them to the wrong one.
    expect(fdaLabel).not.toBe(keyLabel)
  })

  it('names the refusing provider and sends the person to the AI provider settings', async () => {
    const host = mountIndicator('providerRefusing')
    const buttons = host.querySelectorAll('button')

    expect(buttons).toHaveLength(1)
    const label = buttons[0].getAttribute('aria-label') ?? ''
    expect(label).toContain('Test Provider')
    // Its own sentence: the key is there, the provider keeps saying no, so the missing-key copy
    // would send the person looking for something they already did.
    document.body.innerHTML = ''
    const key = mountIndicator('needsApiKey')
    expect(key.querySelector('button')?.getAttribute('aria-label')).not.toBe(label)

    buttons[0].click()
    await vi.waitFor(() => {
      expect(settingsWindow.openSettingsWindow).toHaveBeenCalledWith('wake-indicator', ['AI', 'Provider'])
    })
  })
})
