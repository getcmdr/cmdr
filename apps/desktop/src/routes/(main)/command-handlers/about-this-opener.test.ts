/**
 * What the card's footer actions do once the card closed: each goes through the pane's own path for it, about the
 * card's item alone.
 */

import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { AboutAction, AboutHandOff } from '#lib/ipc/bindings.js'
import type { AboutHooks } from '#lib/about-this/about-this-state.svelte.js'
import type { AboutSubject } from '#lib/about-this/about-card.js'
import type { ExplorerAPI } from '../explorer-api'
import { openAboutThisFor } from './about-this-opener'

const { opened, tauri } = vi.hoisted(() => ({
  opened: [] as { subject: AboutSubject; hooks: AboutHooks | null }[],
  tauri: {
    showInFinder: vi.fn(() => Promise.resolve()),
    openExternalUrl: vi.fn(() => Promise.resolve()),
  },
}))

vi.mock('#lib/about-this/about-this-state.svelte.js', () => ({
  openAboutThis: (subject: AboutSubject, hooks: AboutHooks | null) => {
    opened.push({ subject, hooks })
  },
}))
vi.mock('#lib/tauri-commands/index.js', () => tauri)
const { openNewChatWith, openNewChatFromCard } = vi.hoisted(() => ({
  openNewChatWith: vi.fn(),
  openNewChatFromCard: vi.fn(),
}))
vi.mock('#lib/ask-cmdr/ask-cmdr-trigger.svelte.js', () => ({ openNewChatWith, openNewChatFromCard }))
vi.mock('#lib/file-explorer/pane/focused-pane-reads.js', () => ({ getFocusedPaneVolumeId: () => 'root' }))
vi.mock('#lib/file-explorer/navigation/navigate-and-select.js', () => ({
  resolveLocationOrToast: (path: string) => Promise.resolve({ volumeId: 'root', path }),
}))

const PATH = '/Users/test_user_1/Downloads/Tool.dmg'

function explorer(cursorPath: string = PATH) {
  return {
    getFileAndPathUnderCursor: vi.fn(() =>
      Promise.resolve({ path: cursorPath, filename: 'Tool.dmg', iconId: 'ext:dmg', isDirectory: false }),
    ),
    openItemUnderCursor: vi.fn(() => Promise.resolve()),
    openDeleteDialog: vi.fn(() => Promise.resolve()),
    openChangeAttributesDialog: vi.fn(() => Promise.resolve()),
    navigate: vi.fn(),
    getFocusedPane: () => 'left' as const,
  }
}

type DoneByAct = Exclude<AboutAction, { type: 'continueInAskCmdr' }>

/** Opens the card on the item and answers what the opener gave it. */
function openCard(pane: ReturnType<typeof explorer>): { subject: AboutSubject; hooks: AboutHooks } {
  openAboutThisFor(
    pane as unknown as ExplorerAPI,
    { path: PATH, filename: 'Tool.dmg', iconId: 'ext:dmg', isDirectory: false },
    'palette',
  )
  const last = opened.at(-1)
  if (!last?.hooks) throw new Error('no card opened')
  return { subject: last.subject, hooks: last.hooks }
}

async function press(action: DoneByAct, pane: ReturnType<typeof explorer>): Promise<void> {
  const { subject, hooks } = openCard(pane)
  hooks.act(action, subject)
  await new Promise((resolve) => setTimeout(resolve, 0))
}

describe('the card’s actions', () => {
  beforeEach(() => {
    opened.length = 0
    vi.clearAllMocks()
  })

  it('Move to trash opens the pane’s delete dialog for this item alone, asking first', async () => {
    const pane = explorer()
    await press({ type: 'moveToTrash' }, pane)
    expect(pane.openDeleteDialog).toHaveBeenCalledWith({ permanent: false, initiator: 'user', cursorPath: PATH })
  })

  it('Continue in Ask Cmdr opens a new chat on the card the backend kept, touching nothing of the pane', async () => {
    const pane = explorer()
    const { subject, hooks } = openCard(pane)
    const handOff = { handoffId: 'handoff-1', card: {} } as AboutHandOff
    hooks.continueInAskCmdr({ subject, handOff })
    await vi.waitFor(() => {
      expect(openNewChatFromCard).toHaveBeenCalledExactlyOnceWith(handOff)
    })
    expect(openNewChatWith).not.toHaveBeenCalled()
    expect(pane.navigate).not.toHaveBeenCalled()
    expect(pane.openDeleteDialog).not.toHaveBeenCalled()
  })

  it('Continue in Ask Cmdr on a card with nothing to keep attaches the item', async () => {
    const { subject, hooks } = openCard(explorer())
    hooks.continueInAskCmdr({ subject, handOff: null })
    await vi.waitFor(() => {
      expect(openNewChatWith).toHaveBeenCalledExactlyOnceWith([{ path: PATH, kind: 'file' }])
    })
    expect(openNewChatFromCard).not.toHaveBeenCalled()
  })

  it('Delete on a volume with no trash goes through the same dialog, permanent', async () => {
    const pane = explorer()
    await press({ type: 'delete' }, pane)
    expect(pane.openDeleteDialog).toHaveBeenCalledWith({ permanent: true, initiator: 'user', cursorPath: PATH })
  })

  it('Open is Enter’s own chain, and only while the cursor is still on the item', async () => {
    const pane = explorer()
    await press({ type: 'openWithDefaultApp', app: 'DiskImageMounter' }, pane)
    expect(pane.openItemUnderCursor).toHaveBeenCalledOnce()

    const moved = explorer('/Users/test_user_1/Downloads/other.txt')
    await press({ type: 'openWithDefaultApp', app: 'DiskImageMounter' }, moved)
    expect(moved.openItemUnderCursor).not.toHaveBeenCalled()
  })

  it('opens the download page by the address Rust wrote back out, and shows the item in Finder by its path', async () => {
    const pane = explorer()
    await press({ type: 'openDownloadPage', host: 'tessera.example', url: 'https://tessera.example/download' }, pane)
    expect(tauri.openExternalUrl).toHaveBeenCalledWith('https://tessera.example/download')
    await press({ type: 'showInFileManager' }, pane)
    expect(tauri.showInFinder).toHaveBeenCalledWith(PATH)
  })

  it('reveals the owning app with the cursor on it, and goes into an app’s data folder', async () => {
    const pane = explorer()
    await press({ type: 'revealOwner', app: 'Slack', path: '/Applications/Slack.app' }, pane)
    await vi.waitFor(() => {
      expect(pane.navigate).toHaveBeenCalledWith({
        pane: 'left',
        to: { goTo: { volumeId: 'root', path: '/Applications' } },
        source: 'user',
        selectName: 'Slack.app',
      })
    })
    const folder = '/Users/test_user_1/Library/Application Support/Slack'
    await press({ type: 'goToAppFolder', app: 'Slack', path: folder }, pane)
    await vi.waitFor(() => {
      expect(pane.navigate).toHaveBeenLastCalledWith({
        pane: 'left',
        to: { goTo: { volumeId: 'root', path: folder } },
        source: 'user',
      })
    })
  })
})

describe('the Permissions line', () => {
  beforeEach(() => {
    opened.length = 0
    vi.clearAllMocks()
  })

  function open(pane: ReturnType<typeof explorer>, path: string): AboutHooks | null {
    openAboutThisFor(
      pane as unknown as ExplorerAPI,
      { path, filename: 'Tool.dmg', iconId: 'ext:dmg', isDirectory: false },
      'palette',
    )
    return opened.at(-1)?.hooks ?? null
  }

  it('opens Change attributes on this item alone, the cursor row only while it’s still this item', async () => {
    const pane = explorer()
    const hooks = open(pane, PATH)
    expect(hooks?.changeAttributes).toBeDefined()
    hooks?.changeAttributes?.()
    await new Promise((resolve) => setTimeout(resolve, 0))
    expect(pane.openChangeAttributesDialog).toHaveBeenCalledWith({ initiator: 'user', cursorPath: PATH })
  })

  it('offers nothing for an item inside an archive, which no change reaches', () => {
    const hooks = open(explorer(), '/Users/test_user_1/Downloads/trip.zip/photo.jpg')
    expect(hooks?.changeAttributes).toBeUndefined()
  })
})
