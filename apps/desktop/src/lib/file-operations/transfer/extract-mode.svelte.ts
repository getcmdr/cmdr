/**
 * The transfer dialog's Extract mode: where the archives land, what a look inside each one found,
 * and which of them a confirm starts. `DETAILS.md` § "Extract mode".
 *
 * ❗ Nothing here is waited for. An archive nobody has looked into yet starts like any other, and the
 * backend finds out what it holds; the look only lets the dialog say so first. It runs one archive at
 * a time (each is a read of a file that may sit on a slow server), only while the dialog is open in
 * this mode, and an answer stays for the dialog's life.
 *
 * Mirrors the dialog's other factories: inputs arrive as getters, and it's created synchronously at
 * component init so its `$effect`s land there.
 */

import { untrack } from 'svelte'
import { SvelteMap } from 'svelte/reactivity'
import { destinationExists, examineArchive } from '#lib/tauri-commands/index.js'
import type { ArchiveExamination } from '#lib/ipc/bindings.js'
import type { Logger } from '#lib/logging/logger.js'
import { validateDirectoryPath } from '#lib/utils/filename-validation.js'
import { createDebounce } from '#lib/utils/timing.js'
import { DEST_CHECK_DEBOUNCE_MS } from './transfer-dest-exists.svelte'
import type { ExtractableRows, ExtractChoice, PickedArchive } from './extract-types'
import { joinPathLeaf } from './transfer-dialog-utils'

/** What the dialog says about one archive. `checking`: nobody has looked yet. */
export type ExtractOutlook =
  | { kind: 'checking' }
  /** It lands in `folder`; `taken`: that name is in use there, so it counts up. */
  | { kind: 'folder'; folder: string; taken: boolean; leftOut: number }
  /** What it holds goes straight into the destination. */
  | { kind: 'loose'; leftOut: number }
  | { kind: Exclude<ArchiveExamination['kind'], 'ready'> }

export interface ExtractRow {
  archive: PickedArchive
  outlook: ExtractOutlook
}

export interface ExtractModeDeps {
  /** Absent when nothing picked is an archive: the mode is never offered then. */
  rows: ExtractableRows | undefined
  getActive: () => boolean
  getSourceVolumeId: () => string
  /** The folder the archives land in, and its volume. */
  getTargetPath: () => string
  getTargetVolumeId: () => string
  getDestroyed: () => boolean
  log: Logger
}

/** Whether a look inside found nothing a start could extract. */
function isKnownFutile(examination: ArchiveExamination | undefined): boolean {
  return examination?.kind === 'empty' || examination?.kind === 'notAnArchive'
}

export function createExtractMode(deps: ExtractModeDeps) {
  const archives = deps.rows?.archives ?? []

  /** Ticked by default: each archive in a folder of its own, where nothing can clash. */
  let ownFolder = $state(true)

  /** What each look inside found, by the archive's path. */
  const examinations = new SvelteMap<string, ArchiveExamination>()
  let examining = false

  const mayGoOn = (): boolean => !deps.getDestroyed() && deps.getActive()

  async function examineRest(): Promise<void> {
    if (examining) return
    examining = true
    const volumeId = deps.getSourceVolumeId()
    for (const { path } of archives) {
      if (!mayGoOn()) break
      if (examinations.has(path)) continue
      const answer = await examineArchive(volumeId, path).catch((err: unknown): ArchiveExamination => {
        deps.log.debug('Looking inside an archive failed: {error}', { error: err })
        return { kind: 'unknown' }
      })
      if (deps.getDestroyed()) break
      examinations.set(path, answer)
    }
    examining = false
  }

  $effect(() => {
    if (deps.getActive()) untrack(() => void examineRest())
  })

  /** Whether a name is in use at the destination, by `takenKey`. */
  const taken = new SvelteMap<string, boolean>()

  const takenKey = (folder: string): string =>
    JSON.stringify([deps.getTargetVolumeId(), joinPathLeaf(deps.getTargetPath(), folder)])

  /** The next folder name to ask about where the box says now, or `null` when they're all answered. */
  function nextUnasked(): string | null {
    if (!mayGoOn() || !ownFolder || validateDirectoryPath(deps.getTargetPath()).severity === 'error') return null
    for (const { path } of archives) {
      const examination = examinations.get(path)
      if (examination?.kind === 'ready' && !taken.has(takenKey(examination.folder))) return examination.folder
    }
    return null
  }

  const targetKey = (): string => JSON.stringify([deps.getTargetVolumeId(), deps.getTargetPath()])

  let asking = false
  async function askTaken(): Promise<void> {
    if (asking) return
    asking = true
    // Read again after every answer: the box may name another folder by now, and a look may have ended.
    const target = targetKey()
    for (;;) {
      const folder = nextUnasked()
      if (folder === null || targetKey() !== target) break
      const key = takenKey(folder)
      const volumeId = deps.getTargetVolumeId()
      const answer = await destinationExists(joinPathLeaf(deps.getTargetPath(), folder), volumeId).catch(
        (err: unknown) => {
          deps.log.debug('Asking whether a folder name is taken failed: {error}', { error: err })
          return { data: false, timedOut: true }
        },
      )
      // Nobody could say: the line promises the plain name, and the engine counts up if it must.
      taken.set(key, answer.data && !answer.timedOut)
    }
    asking = false
    // The box moved under a slow answer, and the pause that would have asked again found this busy.
    if (nextUnasked() !== null) askTakenSoon.call()
  }
  const askTakenSoon = createDebounce(() => void askTaken(), DEST_CHECK_DEBOUNCE_MS)

  let askedAt: string | null = null
  $effect(() => {
    if (nextUnasked() === null) return
    const target = targetKey()
    // The box moved: wait for the typing to pause. A look that ended asks right away.
    if (askedAt === null || askedAt === target) untrack(() => void askTaken())
    else askTakenSoon.call()
    askedAt = target
  })

  /** Two of one folder name in the same go: the later one counts up too. */
  function outlookOf(archive: PickedArchive, namedBefore: Set<string>): ExtractOutlook {
    const examination = examinations.get(archive.path)
    if (examination === undefined) return { kind: 'checking' }
    if (examination.kind !== 'ready') return { kind: examination.kind }
    const { folder, leftOut } = examination
    if (!ownFolder) return { kind: 'loose', leftOut }
    const isTaken = namedBefore.has(folder) || taken.get(takenKey(folder)) === true
    namedBefore.add(folder)
    return { kind: 'folder', folder, taken: isTaken, leftOut }
  }

  const rows = $derived.by((): ExtractRow[] => {
    // eslint-disable-next-line svelte/prefer-svelte-reactivity -- lives for one derivation
    const namedBefore = new Set<string>()
    return archives.map((archive) => ({ archive, outlook: outlookOf(archive, namedBefore) }))
  })
  const startable = $derived(archives.filter(({ path }) => !isKnownFutile(examinations.get(path))))

  return {
    get ownFolder() {
      return ownFolder
    },
    set ownFolder(value: boolean) {
      ownFolder = value
    },
    /** Picked rows that aren't archives. */
    skipped: deps.rows?.skipped ?? 0,
    archiveCount: archives.length,
    archivePaths: archives.map(({ path }) => path),
    get rows() {
      return rows
    },
    /** Some archive hasn't been looked into yet. */
    get isChecking() {
      return rows.some(({ outlook }) => outlook.kind === 'checking')
    },
    /** Every archive turned out to hold nothing to extract, so there's nothing to confirm. */
    get blocksConfirm() {
      return startable.length === 0
    },
    /** What a confirm starts, as it's known right now. */
    forConfirm(): ExtractChoice {
      return { archivePaths: startable.map(({ path }) => path), landing: ownFolder ? 'ownFolder' : 'loose' }
    },
    /** Drops a pending question (call on dialog destroy). */
    cancel() {
      askTakenSoon.cancel()
    },
  }
}

export type ExtractMode = ReturnType<typeof createExtractMode>
