/**
 * The spacing of Settings > AI > Provider's local-model blocks. The status card and the button row
 * aren't `SectionCard`s, but they sit between some, so they keep the gap those keep (#2236). jsdom
 * computes no layout, so the gaps are pinned by reading the sources, and the row by mounting it.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushSync, mount, tick, unmount } from 'svelte'
import type { AiRuntimeStatus } from '#lib/ipc/bindings.js'
import aiLocalSource from './AiLocalSection.svelte?raw'
import sectionCardSource from '#lib/ui/SectionCard.svelte?raw'

/** What the section subscribed with, by event, so a test can move the install along. */
const handlers = vi.hoisted(() => new Map<string, (payload: unknown) => void>())

vi.mock('#lib/tauri-commands/index.js', async (importOriginal) => {
  const capture = (name: string) => (handler: (payload: unknown) => void) => {
    handlers.set(name, handler)
    return Promise.resolve(() => undefined)
  }
  return {
    ...(await importOriginal<Record<string, unknown>>()),
    getSystemMemoryInfo: vi.fn(() => Promise.resolve({ totalBytes: 0, wiredBytes: 0, appBytes: 0, freeBytes: 0 })),
    onAiServerReady: capture('ready'),
    onAiServerDown: capture('down'),
    onAiExtracting: capture('extracting'),
    onAiDownloadProgress: capture('downloading'),
    onAiVerifying: capture('verifying'),
    onAiInstalling: capture('starting'),
    onAiInstallComplete: capture('complete'),
    onAiStarting: capture('booting'),
  }
})

vi.mock('#lib/settings/index.js', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  getSetting: (id: string) => (id === 'ai.localContextSize' ? '32768' : ''),
  onSpecificSettingChange: () => () => undefined,
}))

import AiLocalSection from './AiLocalSection.svelte'
import { formatByteSize } from '#lib/units/index.js'

const NOT_INSTALLED: AiRuntimeStatus = {
  serverState: 'notInstalled',
  unloadsInSecs: null,
  serverRunning: false,
  serverStarting: false,
  pid: null,
  port: null,
  modelInstalled: false,
  modelName: 'Test model',
  modelSizeBytes: 2_000_000_000,
  downloadSizeBytes: 2_000_000_000,
  downloadInProgress: false,
  localAiSupported: true,
  kvBytesPerToken: 1,
  baseOverheadBytes: 1,
}

let target: HTMLElement
let instance: ReturnType<typeof mount> | undefined

async function settle(): Promise<void> {
  for (let i = 0; i < 30; i++) await Promise.resolve()
  await tick()
  flushSync()
}

describe('the not-installed note', () => {
  it('states what the download really takes, the runtime included', async () => {
    await mountLocal({ modelSizeBytes: 2_000_000_000, downloadSizeBytes: 3_000_000_000 })
    const note = target.querySelector('.not-installed-text')?.textContent ?? ''
    expect(note).toContain(formatByteSize(3_000_000_000))
    expect(note).not.toContain(formatByteSize(2_000_000_000))
  })
})

async function mountLocal(status: Partial<AiRuntimeStatus> = {}): Promise<void> {
  instance = mount(AiLocalSection, {
    target,
    // No registry row shows: this is about the blocks around them.
    props: { searchQuery: '', shouldShow: () => false, status: { ...NOT_INSTALLED, ...status } },
  })
  await settle()
}

function buttons(): string[] | null {
  const row = target.querySelector('.actions')
  return row && [...row.querySelectorAll('button')].map((b) => b.textContent.trim())
}

beforeEach(() => {
  handlers.clear()
  target = document.createElement('div')
  document.body.appendChild(target)
})

afterEach(() => {
  if (instance) void unmount(instance)
  instance = undefined
  target.remove()
})

describe('the local model’s button row', () => {
  it('holds the buttons of each state', async () => {
    await mountLocal()
    expect(buttons()).toEqual(['Download model'])
    handlers.get('downloading')?.({ bytesDownloaded: 1, totalBytes: 2, speed: 1, etaSeconds: 1 })
    await settle()
    expect(buttons()).toEqual(['Cancel'])
  })

  it('keeps its row after a start that didn’t work', async () => {
    await mountLocal({ modelInstalled: true, serverState: 'failed' })
    expect(buttons()).toEqual(['Try again', 'Delete model'])
  })

  // An empty row would still take its gap, so the next card would sit two gaps away.
  it.each(['verifying', 'starting'])('goes away while %s, which has no button', async (step) => {
    await mountLocal()
    handlers.get(step)?.(null)
    await settle()
    expect(buttons()).toBeNull()
  })
})

describe('the Server row', () => {
  it('sets its detail off with a space on both sides of the dot', async () => {
    await mountLocal({ modelInstalled: true, serverState: 'failed' })
    const text = target.querySelectorAll('.status-value')[1].textContent
    expect(text.trim()).toMatch(/^Couldn’t start\s·\stry again/)
  })
})

describe('the gaps around the local model’s blocks', () => {
  /** The bottom margin of the first rule for exactly `selector` in a component's styles. */
  function marginBottom(source: string, selector: string): string | undefined {
    const styles = source.slice(source.indexOf('<style>'))
    const start = styles.indexOf(`\n    ${selector} {`)
    expect(start, `no rule for ${selector}`).toBeGreaterThanOrEqual(0)
    return /margin-bottom: ([^;]+);/.exec(styles.slice(start, styles.indexOf('}', start)))?.[1]
  }

  it.each(['.status-card', '.actions'])('%s sits as far from the next card as two cards do', (selector) => {
    const cardGap = marginBottom(sectionCardSource, '.section-card-wrap')
    expect(cardGap).toMatch(/^var\(--spacing-/)
    expect(marginBottom(aiLocalSource, selector)).toBe(cardGap)
  })
})
