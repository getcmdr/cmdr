/**
 * E2E for the "Tell me about this" card's AI take and "Continue in Ask Cmdr".
 *
 * The take comes from the E2E fake (`CMDR_E2E_ASK_CMDR_FAKE`, `e2e_fake::ABOUT_THIS_FAKE_VERDICT`), held mid-stream by
 * the harness's `CMDR_E2E_ABOUT_VERDICT_PACE=0,held` (a hold before the last delta that only `hold_about_verdict`
 * releases), so Stop lands on a take that's still writing and a take finishes when the spec says,
 * never by outwaiting a clock. Each test starts held. The gate still reads `ai.provider`, so the take tests set it to `cloud` through MCP's
 * `set_setting` and put it back to `off` after each test (every other spec keeps it off). The fake answers before any
 * consent check, so nothing leaves the machine.
 *
 * "Continue in Ask Cmdr" shows only while Ask Cmdr is on: those tests turn it on through the rail's own gate (MCP can't
 * set `askCmdr.enabled`) and back off through Settings, with `ai.provider` off so the rail opens on its chat.
 */

import fs from 'fs'
import path from 'path'
import { waitBudget } from './wait-budget.js'
import { test, expect } from './fixtures.js'
import {
  closeRailIfOpen,
  ensureChatReady,
  openRailViaMenu,
  setAskCmdrEnabledInSettings,
  typeAndSend,
} from './ask-cmdr-helpers.js'
import { pressFooterAction } from './about-this-helpers.js'
import { dismissOverlay, ensureAppReady, getFixtureRoot, moveCursorToFile, pressKey } from './helpers.js'
import { defaultKey } from './helpers/registry-keys.js'
import { ensureMcpClient, mcpCall } from '../e2e-shared/mcp-client.js'
import type { TauriPage } from '@srsholmes/tauri-playwright'

const CARD = '[data-dialog-id="tell-me-about-this"]'
const VERDICT = `${CARD} section[aria-labelledby="about-verdict-label"]`
/** The card as the rail shows it, in the chat that continued from it. */
const RAIL_CARD = '.ask-cmdr-rail [data-about-card]'
const DIR = 'about-this-verdict'
const FILE = 'notes.txt'
/** The fake's first and last deltas (`ABOUT_THIS_FAKE_VERDICT`). */
const FIRST_WORDS = 'This is a test verdict'
const LAST_WORDS = "and it can't tell what depends on this."

function fixtureDir(): string {
  return path.join(getFixtureRoot(), DIR)
}

async function setProvider(page: TauriPage, provider: 'off' | 'cloud'): Promise<void> {
  await ensureMcpClient(page)
  await mcpCall('set_setting', { id: 'ai.provider', value: provider })
}

async function openCardOnFixture(page: TauriPage): Promise<void> {
  await ensureAppReady(page)
  await page.evaluate(`window.__TAURI_INTERNALS__.invoke('plugin:event|emit', {
      event: 'mcp-nav-to-path',
      payload: { pane: 'left', path: ${JSON.stringify(fixtureDir())} }
  })`)
  expect(await moveCursorToFile(page, FILE)).toBe(true)
  await pressKey(page, defaultKey('file.tellMeAbout'))
  await page.waitForSelector(CARD, waitBudget(5000))
}

function verdictPhase(page: TauriPage): Promise<string> {
  return page.evaluate<string>(`document.querySelector('${VERDICT}')?.getAttribute('data-verdict') ?? 'none'`)
}

function verdictText(page: TauriPage): Promise<string> {
  return page.evaluate<string>(`(document.querySelector('${VERDICT}')?.textContent ?? '').replace(/\\s+/g, ' ')`)
}

/** What removing it means is on screen: its whole heading and first line inside the card's panel and the window. */
function removalInView(page: TauriPage): Promise<boolean> {
  return page.evaluate<boolean>(`(() => {
    const removal = document.querySelector('${CARD} [data-removal]')
    const panel = document.querySelector('${CARD} .modal-content')
    if (!removal || !panel) return false
    const r = removal.getBoundingClientRect()
    const p = panel.getBoundingClientRect()
    const firstLine = Math.min(r.bottom, r.top + 40)
    return r.height > 0 && r.top >= p.top && firstLine <= p.bottom && firstLine <= window.innerHeight
  })()`)
}

function cardOpen(page: TauriPage): Promise<boolean> {
  return page.evaluate<boolean>(`!!document.querySelector('${CARD}')`)
}

/** Holds (or releases) the fake take before its last delta. A release reaches a take already holding. */
async function holdTake(page: TauriPage, held: boolean): Promise<void> {
  await page.evaluate(`window.__TAURI_INTERNALS__.invoke('hold_about_verdict', { held: ${JSON.stringify(held)} })`)
}

/**
 * Opens the card with the provider on. The provider reaches the backend a push after `set_setting` answers, so a card
 * opened in between gets no take: close and reopen until it plans one.
 */
async function openCardWithATake(page: TauriPage): Promise<void> {
  await expect
    .poll(
      async () => {
        if (await cardOpen(page)) await dismissOverlay(page)
        await openCardOnFixture(page)
        await expect.poll(() => cardOpen(page), { timeout: waitBudget(3000) }).toBe(true)
        return (await verdictPhase(page)) !== 'none'
      },
      { timeout: waitBudget(15000) },
    )
    .toBe(true)
}

test.describe('Tell me about this: the AI take', () => {
  test.beforeEach(async ({ tauriPage }) => {
    fs.rmSync(fixtureDir(), { recursive: true, force: true })
    fs.mkdirSync(fixtureDir(), { recursive: true })
    fs.writeFileSync(path.join(fixtureDir(), FILE), 'Groceries\nMilk\nBread\n')
    await holdTake(tauriPage as TauriPage, true)
    await setProvider(tauriPage as TauriPage, 'cloud')
  })
  test.afterEach(async ({ tauriPage }) => {
    if (await cardOpen(tauriPage as TauriPage)) await dismissOverlay(tauriPage)
    await holdTake(tauriPage as TauriPage, true)
    await setProvider(tauriPage as TauriPage, 'off')
    fs.rmSync(fixtureDir(), { recursive: true, force: true })
  })

  test('streams a labeled take in its own column beside the facts, says what it was given first, and Stop keeps its text and the card', async ({
    tauriPage,
  }) => {
    const page = tauriPage as TauriPage
    await openCardWithATake(page)
    await expect.poll(() => verdictText(page), { timeout: waitBudget(10000) }).toContain(FIRST_WORDS)
    expect(await verdictPhase(page)).toBe('streaming')
    const text = await verdictText(page)
    expect(text).toContain('AI wrote this')
    expect(text).toContain('From the card’s facts and its first lines.')
    // Its place: the right-hand column, with the facts and What removing it means on the left. Polled: a take planned
    // after the first frame widens the card from 40 to 60 rem, and the layout learns its new width from a
    // ResizeObserver, which lands at the next rendering update. Until then it still reads the one-column width
    // (stacked), and a loaded Linux container got the take's first words in before that update (2026-11-14).
    await expect
      .poll(() => page.count(`${CARD} [data-layout="twoColumns"] [data-take-column] [data-verdict-text]`), {
        timeout: waitBudget(2000),
      })
      .toBe(1)
    expect(await removalInView(page)).toBe(true)
    // However short the card gets, the facts scroll and the removal row stays in view beside the take.
    await page.evaluate(`document.querySelector('${CARD} .modal-dialog').style.maxHeight = '320px'`)
    await expect.poll(() => removalInView(page), { timeout: waitBudget(2000) }).toBe(true)
    expect(
      await page.evaluate<boolean>(`(() => {
        const facts = document.querySelector('${CARD} .card')
        return !!facts && facts.scrollHeight > facts.clientHeight
      })()`),
    ).toBe(true)

    // Stop, while the fake holds its last delta (it holds until released, and nothing releases it here).
    expect(
      await page.evaluate<boolean>(`(() => {
        const stop = [...document.querySelectorAll('${VERDICT} button')].find((b) => b.textContent.trim() === 'Stop')
        if (!stop) return false
        stop.click()
        return true
      })()`),
    ).toBe(true)
    await expect.poll(() => verdictPhase(page), { timeout: waitBudget(5000) }).toBe('stopped')
    const stopped = await verdictText(page)
    expect(stopped).toContain(FIRST_WORDS)
    expect(stopped).not.toContain(LAST_WORDS)
    expect(stopped).toContain('Stopped')
    expect(await cardOpen(page)).toBe(true)
  })

  test('a finished take comes back from earlier on a reopen, and Escape closes the card while one writes', async ({
    tauriPage,
  }) => {
    const page = tauriPage as TauriPage
    await openCardWithATake(page)
    await expect.poll(() => verdictText(page), { timeout: waitBudget(10000) }).toContain(FIRST_WORDS)
    await holdTake(page, false)
    await expect.poll(() => verdictPhase(page), { timeout: waitBudget(5000) }).toBe('done')
    expect(await verdictText(page)).toContain(LAST_WORDS)
    await dismissOverlay(page)
    await expect.poll(() => cardOpen(page), { timeout: waitBudget(3000) }).toBe(false)

    // The same item, unchanged: no second call.
    await openCardOnFixture(page)
    await expect.poll(() => verdictPhase(page), { timeout: waitBudget(5000) }).toBe('fromEarlier')
    expect(await verdictText(page)).toContain(LAST_WORDS)
    await dismissOverlay(page)

    // Changed since: a new take, held again, and Escape closes the card mid-stream.
    await holdTake(page, true)
    fs.appendFileSync(path.join(fixtureDir(), FILE), 'Eggs\n')
    await openCardOnFixture(page)
    await expect.poll(() => verdictText(page), { timeout: waitBudget(10000) }).toContain(FIRST_WORDS)
    expect(await verdictPhase(page)).toBe('streaming')
    await dismissOverlay(page)
    await expect.poll(() => cardOpen(page), { timeout: waitBudget(3000) }).toBe(false)
  })
})

test.describe('Tell me about this: with AI off', () => {
  test.beforeEach(() => {
    fs.rmSync(fixtureDir(), { recursive: true, force: true })
    fs.mkdirSync(fixtureDir(), { recursive: true })
    fs.writeFileSync(path.join(fixtureDir(), FILE), 'Groceries\nMilk\nBread\n')
  })
  test.afterEach(async ({ tauriPage }) => {
    const page = tauriPage as TauriPage
    if (await cardOpen(page)) await dismissOverlay(page)
    await closeRailIfOpen(page)
    fs.rmSync(fixtureDir(), { recursive: true, force: true })
  })

  test('draws one column and a hint line, whose × hides it on every card after', async ({ tauriPage }) => {
    const page = tauriPage as TauriPage
    await setProvider(page, 'off')
    try {
      await openCardOnFixture(page)
      await expect
        .poll(() => page.evaluate<boolean>(`!!document.querySelector('${CARD} [data-settled="true"]')`), {
          timeout: waitBudget(5000),
        })
        .toBe(true)
      expect(await page.count(`${CARD} [data-layout="oneColumn"]`)).toBe(1)
      expect(await page.count(`${CARD} [data-take-column]`)).toBe(0)
      expect(await page.textContent(`${CARD} [data-ai-hint="aiOff"]`)).toContain('Turn on AI')

      await page.evaluate(
        `document.querySelector('${CARD} [data-ai-hint] button[aria-label="Hide this hint"]').click()`,
      )
      await expect.poll(() => page.count(`${CARD} [data-ai-hint]`), { timeout: waitBudget(2000) }).toBe(0)
      await dismissOverlay(page)
      await expect.poll(() => cardOpen(page), { timeout: waitBudget(3000) }).toBe(false)
      await openCardOnFixture(page)
      await expect
        .poll(() => page.evaluate<boolean>(`!!document.querySelector('${CARD} [data-settled="true"]')`), {
          timeout: waitBudget(5000),
        })
        .toBe(true)
      expect(await page.count(`${CARD} [data-ai-hint]`)).toBe(0)
    } finally {
      // Back on, as every other spec expects it.
      await ensureMcpClient(page)
      await mcpCall('set_setting', { id: 'aboutThis.aiHintDismissed', value: false })
    }
  })
})

test.describe('Tell me about this: Continue in Ask Cmdr', () => {
  test.beforeEach(async ({ tauriPage }) => {
    fs.rmSync(fixtureDir(), { recursive: true, force: true })
    fs.mkdirSync(fixtureDir(), { recursive: true })
    fs.writeFileSync(path.join(fixtureDir(), FILE), 'Groceries\nMilk\nBread\n')
    await holdTake(tauriPage as TauriPage, true)
  })
  test.afterEach(async ({ tauriPage }) => {
    const page = tauriPage as TauriPage
    if (await cardOpen(page)) await dismissOverlay(page)
    await closeRailIfOpen(page)
    await holdTake(page, true)
    await setProvider(page, 'off')
    await setAskCmdrEnabledInSettings(page, false)
    fs.rmSync(fixtureDir(), { recursive: true, force: true })
  })

  /** Ask Cmdr on, through the rail's own gate, which shows its chat only with `ai.provider` off. */
  async function turnAskCmdrOn(page: TauriPage): Promise<void> {
    await setProvider(page, 'off')
    await openRailViaMenu(page)
    await ensureChatReady(page)
    await closeRailIfOpen(page)
  }

  async function continueFromCard(page: TauriPage): Promise<void> {
    await expect
      .poll(() => page.evaluate<boolean>(`!!document.querySelector('${CARD} [data-about-actions] [data-action]')`), {
        timeout: waitBudget(5000),
      })
      .toBe(true)
    await pressFooterAction(page, ['continueInAskCmdr'])
    await expect.poll(() => cardOpen(page), { timeout: waitBudget(3000) }).toBe(false)
    await expect.poll(() => page.count(RAIL_CARD), { timeout: waitBudget(5000) }).toBe(1)
  }

  function composer(page: TauriPage): Promise<{ value: string; focused: boolean }> {
    return page.evaluate(`(() => {
      const box = document.querySelector('.ask-cmdr-rail textarea')
      return { value: box?.value ?? 'missing', focused: document.activeElement === box }
    })()`)
  }

  /**
   * Reloads the window and opens the rail in the NEW page. The old page answers for a moment after `reload()`, rail and
   * all, so a mark on its `window` has to be gone first, or every assertion after would read the live thread.
   */
  async function reloadAndOpenRail(page: TauriPage): Promise<void> {
    await page.evaluate(`(() => { window.__beforeReload = true; location.reload() })()`)
    await expect
      .poll(() => page.evaluate<boolean>(`window.__beforeReload === undefined`).catch(() => false), {
        timeout: waitBudget(10000),
      })
      .toBe(true)
    await ensureAppReady(page)
    await openRailViaMenu(page)
  }

  /** Everything the thread shows, bar what a reload may word differently (the turn's stats and its copy buttons). */
  function cardText(page: TauriPage): Promise<string> {
    return page.evaluate<string>(`(document.querySelector('${RAIL_CARD}')?.textContent ?? '').replace(/\\s+/g, ' ')`)
  }

  function bubbles(page: TauriPage): Promise<string[]> {
    return page.evaluate<string[]>(
      `[...document.querySelectorAll('.ask-cmdr-rail .msg.user .bubble')].map((b) => b.textContent.trim())`,
    )
  }

  test('carries the take so far into a new chat, sends it with the first question, and shows it again after a reload', async ({
    tauriPage,
  }) => {
    const page = tauriPage as TauriPage
    await turnAskCmdrOn(page)
    await setProvider(page, 'cloud')
    await openCardWithATake(page)
    await expect.poll(() => verdictText(page), { timeout: waitBudget(10000) }).toContain(FIRST_WORDS)
    // The rail shows its chat only with no cloud consent to ask for; the open card keeps its take.
    await setProvider(page, 'off')
    await continueFromCard(page)

    expect(await bubbles(page)).toEqual([`What is ${FILE}?`])
    const text = await cardText(page)
    expect(text).toContain('AI wrote this')
    expect(text).toContain(FIRST_WORDS)
    // Held mid-stream when the person moved on.
    expect(text).not.toContain(LAST_WORDS)
    expect(text).toContain('Unfinished')
    expect(await page.count(`${RAIL_CARD} [data-section]`)).toBe(0)
    expect(await composer(page)).toEqual({ value: '', focused: true })

    await page.evaluate(`document.querySelector('${RAIL_CARD} [aria-expanded="false"]').click()`)
    await expect.poll(() => page.count(`${RAIL_CARD} [data-removal]`), { timeout: waitBudget(2000) }).toBe(1)
    await page.evaluate(`document.querySelector('${RAIL_CARD} [aria-expanded="true"]').click()`)

    await typeAndSend(page, 'Can I delete it?')
    await expect.poll(() => bubbles(page), { timeout: waitBudget(3000) }).toHaveLength(2)
    await expect
      .poll(
        () =>
          page.evaluate<boolean>(
            `!!document.querySelector('.ask-cmdr-rail .prose') && !document.querySelector('.ask-cmdr-rail .cursor') && !document.querySelector('.ask-cmdr-rail .composer-button.stop')`,
          ),
        { timeout: waitBudget(10000) },
      )
      .toBe(true)
    expect(await page.count('.ask-cmdr-rail .msg.error')).toBe(0)

    // The stored thread reads the same.
    await reloadAndOpenRail(page)
    await expect.poll(() => page.count(RAIL_CARD), { timeout: waitBudget(8000) }).toBe(1)
    expect(await bubbles(page)).toEqual([`What is ${FILE}?`, 'Can I delete it?'])
    expect(await cardText(page)).toBe(text)

    // And so it does after leaving it for a new chat and opening it from the threads panel.
    await page.evaluate(`document.querySelector('.ask-cmdr-rail [data-rail-action="new-chat"]').click()`)
    await expect.poll(() => page.count(RAIL_CARD), { timeout: waitBudget(2000) }).toBe(0)
    await page.evaluate(`document.querySelector('.ask-cmdr-rail [data-rail-action="threads"]').click()`)
    await expect
      .poll(
        () =>
          page.evaluate<boolean>(`(() => {
            const row = [...document.querySelectorAll('.ask-cmdr-rail .sessions .row')]
              .find((r) => r.textContent.includes(${JSON.stringify(FILE)}))
            row?.click()
            return !!row
          })()`),
        { timeout: waitBudget(5000) },
      )
      .toBe(true)
    await expect.poll(() => page.count(RAIL_CARD), { timeout: waitBudget(5000) }).toBe(1)
    expect(await bubbles(page)).toEqual([`What is ${FILE}?`, 'Can I delete it?'])
    expect(await cardText(page)).toBe(text)
  })

  test('a first question the provider refuses keeps the card through a reload, and the next one stores it once', async ({
    tauriPage,
  }) => {
    const page = tauriPage as TauriPage
    await turnAskCmdrOn(page)
    await openCardOnFixture(page)
    await continueFromCard(page)
    const text = await cardText(page)
    // The fake's scripted refusal: nothing of the turn is stored.
    await typeAndSend(page, '[fail:rateLimited] Can I delete it?')
    await expect.poll(() => page.count('.ask-cmdr-rail .msg.error'), { timeout: waitBudget(10000) }).toBe(1)

    await reloadAndOpenRail(page)
    await expect.poll(() => page.count(RAIL_CARD), { timeout: waitBudget(8000) }).toBe(1)
    expect(await bubbles(page)).toEqual([`What is ${FILE}?`])
    expect(await cardText(page)).toBe(text)

    await typeAndSend(page, 'And now?')
    await expect.poll(() => page.count('.ask-cmdr-rail .prose'), { timeout: waitBudget(10000) }).toBe(1)
    expect(await bubbles(page)).toEqual([`What is ${FILE}?`, 'And now?'])
    expect(await page.count(RAIL_CARD)).toBe(1)
  })

  test('opens on the facts when there is no take, and New chat drops the unsent card', async ({ tauriPage }) => {
    const page = tauriPage as TauriPage
    await turnAskCmdrOn(page)
    await openCardOnFixture(page)
    await continueFromCard(page)
    expect(await cardText(page)).not.toContain('AI wrote this')
    expect(await page.count(`${RAIL_CARD} [data-removal]`)).toBe(1)
    expect(await composer(page)).toEqual({ value: '', focused: true })

    await page.evaluate(`document.querySelector('.ask-cmdr-rail [data-rail-action="new-chat"]').click()`)
    await expect.poll(() => page.count(RAIL_CARD), { timeout: waitBudget(2000) }).toBe(0)
    expect(await page.count('.ask-cmdr-rail .msg')).toBe(0)
  })
})
