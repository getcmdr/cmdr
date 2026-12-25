/**
 * The "What Cmdr sends" fold follows the Allow cloud AI switch: open while it's off (people
 * read it while deciding), folded once they turn it on (so the service setup below stays in
 * view, in onboarding especially), and still theirs to reopen.
 */

import { describe, it, expect, vi, beforeEach, onTestFinished } from 'vitest'
import { mount, tick } from 'svelte'
import type { CloudAiConsentChange } from '#lib/ipc/bindings.js'

const { consentState } = vi.hoisted(() => {
  const consentState: {
    accepted: boolean | null
    acceptedAt: number | null
    managed: 'cloudAiOff' | null
    changed: CloudAiConsentChange | null
  } = {
    accepted: false,
    acceptedAt: null,
    managed: null,
    changed: null,
  }
  return { consentState }
})
vi.mock('./cloud-consent.svelte', () => ({
  cloudConsentState: consentState,
  refreshCloudConsent: vi.fn(() => Promise.resolve()),
  acceptCloudConsent: vi.fn(() => {
    consentState.accepted = true
    consentState.changed = null
    return Promise.resolve('done')
  }),
  declineCloudConsent: vi.fn(() => {
    consentState.accepted = false
    return Promise.resolve('done')
  }),
  CLOUD_CONSENT_ANCHOR: 'settings-ai-cloud-consent',
}))

import AiCloudConsentToggle from './AiCloudConsentToggle.svelte'
import { ABOUT_THIS_DISCLOSURE } from './about-this-disclosure'
import { withPlatform } from '#lib/platform/test-platform.js'

async function settle(): Promise<void> {
  for (let i = 0; i < 5; i++) await tick()
}

async function mountToggle(): Promise<{
  target: HTMLElement
  details: HTMLDetailsElement
  toggle: () => Promise<void>
}> {
  const target = document.createElement('div')
  document.body.appendChild(target)
  mount(AiCloudConsentToggle, { target, props: {} })
  await settle()
  const details = target.querySelector('details')
  const input = target.querySelector<HTMLInputElement>('[data-test="cloud-ai-consent"]')
  if (!details || !input) throw new Error('toggle did not render')
  return {
    target,
    details,
    toggle: async () => {
      input.click()
      await settle()
    },
  }
}

/** What a click on the summary does: the browser flips `open` and fires `toggle`. */
async function userToggles(details: HTMLDetailsElement): Promise<void> {
  details.open = !details.open
  details.dispatchEvent(new Event('toggle'))
  await settle()
}

beforeEach(() => {
  consentState.accepted = false
  consentState.acceptedAt = null
  consentState.managed = null
  consentState.changed = null
})

describe('the "What Cmdr sends" fold', () => {
  it('stays open while the switch is off', async () => {
    const { target, details } = await mountToggle()
    expect(details.open).toBe(true)
    target.remove()
  })

  it('folds when the user turns the switch on', async () => {
    const { target, details, toggle } = await mountToggle()
    await toggle()
    expect(consentState.accepted).toBe(true)
    expect(details.open).toBe(false)
    target.remove()
  })

  it('lets the user reopen it once the switch is on', async () => {
    const { target, details, toggle } = await mountToggle()
    await toggle()
    await userToggles(details)
    expect(details.open).toBe(true)
    target.remove()
  })

  it('opens again when the user turns the switch back off', async () => {
    const { target, details, toggle } = await mountToggle()
    await toggle()
    await toggle()
    expect(consentState.accepted).toBe(false)
    expect(details.open).toBe(true)
    target.remove()
  })
})

describe("the switch under the organization's policy", () => {
  it('locks off with the reason in view when the organization rules out every cloud host', async () => {
    consentState.managed = 'cloudAiOff'
    const { target } = await mountToggle()
    const input = target.querySelector<HTMLInputElement>('[data-test="cloud-ai-consent"]')
    expect(input?.disabled).toBe(true)
    const note = target.querySelector('.consent-managed')
    expect(note?.textContent).toBe('Your organization allows only on-device AI.')
    expect(input?.getAttribute('aria-describedby')).toBe(note?.id)
    target.remove()
  })
})

describe('the notice for people whose earlier acceptance a new version outdated', () => {
  const NOTICE = '[data-test="cloud-consent-changed"]'
  const documents = {
    title: 'Cloud AI is off because the terms had a slight change',
    body: 'The terms are 99% the same as the version you agreed to earlier. Only four things are new. The agent may now look into spreadsheets, docs, and presentations, to help you better organize them, etc. If you continue from a “Tell me about this” card in Ask Cmdr, what the AI wrote on it goes along too. Ask Cmdr may look up the server names in your SSH config when you ask it to add one. And the list also names your CMDR.md file now, if you have one: Cmdr already sent it when you chatted, and will also send it when it starts a conversation on its own. If that’s OK with you, turn cloud AI back on.',
  }
  const fileFactsAndDocuments = {
    title: 'Cloud AI is off because of terms changes',
    body: 'The terms are 99% the same as the version you agreed to earlier. Only four things are new. The agent and “Tell me about this” may now look up info about your files, like where you downloaded them, who signed them, git status, and docs content. If you continue from a “Tell me about this” card in Ask Cmdr, what the AI wrote on it goes along too. Ask Cmdr may look up the server names in your SSH config when you ask it to add one. And the list also names your CMDR.md file now, if you have one: Cmdr already sent it when you chatted, and will also send it when it starts a conversation on its own. If that’s OK with you, turn cloud AI back on.',
  }
  const several = {
    title: 'Cloud AI is off because of terms changes',
    body: 'Quite a few things have changed since the version you agreed to earlier. Have a look at the list below, and if it’s OK with you, turn cloud AI back on.',
  }

  it.each([
    ['documents', documents],
    ['fileFactsAndDocuments', fileFactsAndDocuments],
    ['several', several],
  ] as const)('says what changed (%s), and the switch reads it out', async (changed, words) => {
    consentState.changed = changed
    const { target } = await mountToggle()
    const notice = target.querySelector(NOTICE)
    const lines = Array.from(notice?.querySelectorAll('p') ?? [], (p) => p.textContent)
    expect(lines).toEqual([words.title, words.body])

    // Whoever tabs to the switch hears why it's off, title and text.
    const ids = target.querySelector('[data-test="cloud-ai-consent"]')?.getAttribute('aria-describedby')?.split(' ')
    expect(ids?.map((id) => document.getElementById(id)?.textContent)).toEqual([words.title, words.body])

    // Above the switch, so the links that scroll to the switch land with the notice in view.
    const row = target.querySelector('.consent-row')
    if (!notice || !row) throw new Error('notice or switch row missing')
    expect(notice.compareDocumentPosition(row) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
    target.remove()
  })

  it('stays away when nothing was outdated', async () => {
    const { target } = await mountToggle()
    expect(target.querySelector(NOTICE)).toBeNull()
    expect(target.querySelector('[data-test="cloud-ai-consent"]')?.hasAttribute('aria-describedby')).toBe(false)
    target.remove()
  })
})

describe('what "Tell me about this" sends', () => {
  it('lists every kind the card leaves with, plus the look inside, in both surfaces', async () => {
    // The download line's Mail and AirDrop promise is the macOS branch's.
    const undo = withPlatform('macos')
    onTestFinished(undo)
    for (const anchor of [true, false]) {
      const target = document.createElement('div')
      document.body.appendChild(target)
      mount(AiCloudConsentToggle, { target, props: { anchor } })
      await settle()
      const section = target.querySelector('[data-test="cloud-consent-about-this"]')
      expect(section?.querySelector('strong')?.textContent).toBe('Tell me about this')
      const lines = Array.from(section?.querySelectorAll('ul > li') ?? [], (li) => li.textContent)
      expect(lines).toHaveLength(Object.keys(ABOUT_THIS_DISCLOSURE).length + 1)
      expect(lines).toContain(
        'The website it was recorded as downloaded from (the site’s main address only, like github.com, never a subdomain or the full link), when, and the app that downloaded it. For a Mail attachment or an AirDrop, only that it was one, never who sent it',
      )
      expect(lines.at(-1)).toContain('without its location')
      target.remove()
    }
  })

  it('names the same facts under Ask Cmdr, without the look inside or a folder’s visits', async () => {
    const { target } = await mountToggle()
    expect(target.textContent).toContain(
      'When Cmdr looks up what a file or folder is, the same facts Tell me about this sends, except the look inside and how often you open a folder in Cmdr. If you continue from its card in Ask Cmdr, what the AI wrote on the card goes along too, and that may mention both',
    )
    target.remove()
  })
})
