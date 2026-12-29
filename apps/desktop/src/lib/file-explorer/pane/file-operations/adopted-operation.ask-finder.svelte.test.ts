/**
 * A trash this window only ADOPTED (Show on its queue row) offers the same "Ask
 * Finder to delete" as the window that started it, when a cloud drive kept some
 * items (cmdr-reports#164). It hands the paths to the owner, which starts the
 * trash in the background: an adopted view has no birth context of its own.
 */
import { describe, it, expect, vi, onTestFinished } from 'vitest'
import { withCapabilities } from '#lib/platform/test-platform.js'

const toasts = vi.hoisted(() => [] as { content: unknown; options: { props?: { onAsk?: () => void } } }[])
vi.mock('#lib/ui/toast/index.js', () => ({
  addToast: (content: unknown, options: { props?: { onAsk?: () => void } }) => {
    toasts.push({ content, options })
    return 'toast'
  },
  dismissToast: vi.fn(),
}))

import { createAdoptedOperation } from './adopted-operation.svelte'
import TrashRefusedToastContent from '#lib/file-operations/delete/TrashRefusedToastContent.svelte'

function adoptedTrash(askFinder: (paths: string[]) => void) {
  const adopted = createAdoptedOperation({
    hasBirthContext: () => false,
    anyDialogOpen: () => false,
    setProgressDialogShown: () => {},
    openTransferError: () => {},
    askFinder,
    onRefocus: () => {},
  })
  adopted.foregroundOperation({
    operationId: 'op-1',
    operationType: 'trash',
    sourcePath: null,
    destinationPath: null,
    reverses: null,
    zipEdit: null,
  })
  return adopted
}

function completeWith(finderMayTrash: string[]) {
  return {
    filesProcessed: 1,
    filesSkipped: 0,
    bytesProcessed: 0,
    appearedDuringMove: null,
    topLevelSkipped: null,
    refused: { itemCount: finderMayTrash.length || 1, reason: 'cloudDriveRefused' as const, finderMayTrash },
    metadataLeftBehind: null,
    mayBeDeleted: null,
    lockedKept: null,
    durabilityUnconfirmed: null,
    alreadyGone: null,
    attributeSkips: null,
    leftOut: null,
    skipReasons: [],
    outOfReach: null,
    askedAboutArchive: null,
    keptAside: [],
    unlistedInArchive: 0,
    sourceUnchecked: false,
    foldersRemoved: 0,
    nothingLeft: false,
    leftOutByFilter: 0,
  }
}

describe('an adopted trash a cloud drive refused part of', () => {
  it('offers Ask Finder to delete and hands the kept paths to the owner', () => {
    onTestFinished(withCapabilities('askFinderToTrash'))
    toasts.length = 0
    const askFinder = vi.fn()
    adoptedTrash(askFinder).handleComplete(completeWith(['/cloud/a.txt']))

    const offer = toasts.find((t) => t.content === TrashRefusedToastContent)
    expect(offer).toBeDefined()
    offer?.options.props?.onAsk?.()
    expect(askFinder).toHaveBeenCalledWith(['/cloud/a.txt'])
  })

  it('stays a plain warning when Finder has nothing to take', () => {
    onTestFinished(withCapabilities('askFinderToTrash'))
    toasts.length = 0
    adoptedTrash(vi.fn()).handleComplete(completeWith([]))

    expect(toasts.some((t) => t.content === TrashRefusedToastContent)).toBe(false)
    expect(toasts.some((t) => typeof t.content === 'string')).toBe(true)
  })
})
