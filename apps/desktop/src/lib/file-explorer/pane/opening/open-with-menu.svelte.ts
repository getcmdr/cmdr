/**
 * Everything the "Open with" menu (⌃O) is, minus its DOM: the apps it lists, their digits and
 * letters, what a pick does, and an app's letter and removal. `OpenWithMenu.svelte` renders it with
 * the house `Menu`.
 *
 * The remembered apps come first, last used first, then the others macOS offers, then "Other…".
 * Which apps those are, their order, and what's remembered is the backend's
 * (`crates/cmdr-file-tools/src/send_to/`), so every change reads the list again.
 *
 * ❗ ⌃O and a letter is one gesture, however fast. A key typed before the menu is up, or before the
 * app it means is listed, is kept and pressed once it can be. ❗ And the rows only ever grow
 * downward: macOS's apps wait for the remembered ones, or a digit would change its app under a finger.
 */

import { tString } from '#lib/intl/messages.svelte.js'
import { formatInteger } from '#lib/intl/number-format.js'
import type {
  OpenRuleAppChoice,
  OpenWithMenuApps,
  OpenWithMenuRows,
  OpenWithOutcome,
  RuleApp,
  SendToView,
} from '#lib/ipc/bindings.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { eventMatchesCommand } from '#lib/shortcuts/index.js'
import {
  openWithMenuApps,
  openWithMenuOffered,
  openWithMenuPick,
  openWithMenuPickOther,
  openWithMenuRemembered,
  sendToRemove,
  sendToSetLetter,
} from '#lib/tauri-commands/index.js'
import { createMenu, type MenuController } from '#lib/ui/menu-controller.svelte.js'
import { acceleratorChar, itemByAccelerator } from '#lib/ui/menu-navigation.js'
import type { MenuItem, MenuSection } from '#lib/ui/menu-types.js'
import { addToast } from '#lib/ui/toast/index.js'
import { shouldDropCrossSourceDuplicate } from '../../../../routes/(main)/dispatch-dedup'
import { rowDigit } from '../../navigation/favorites-menu.svelte'
import { createRowLetters, type RowLetters } from '../../navigation/row-letters.svelte'
import { appRowMenu, rowMenuItems, type AppRowAction } from '../../navigation/row-menu'
import { enterMenuAnchor } from './enter-menu'
import type { OpenWithRows } from './open-with-rows'

const log = getAppLogger('fileExplorer')

/** What a row carries back on a pick. */
export type OpenWithMenuRow =
  | { kind: 'app'; app: RuleApp; missing: boolean }
  | { kind: 'other' }
  | { kind: 'action'; app: RuleApp; action: AppRowAction }

export interface OpenWithMenuDeps {
  /** The pane's root element, for anchoring the menu at the cursor row. */
  getPaneElement: () => HTMLElement | null
  /** The rows to open, `null` with nothing to open (`open-with-rows.ts`). */
  readRows: () => Promise<OpenWithRows | null>
  /** The capture field of the row whose letter is being set. */
  getShortcutInput: () => HTMLInputElement | undefined
  /** Return DOM focus to the explorer after the menu closes. */
  restoreFocus: () => void
}

export interface OpenWithMenuController {
  /** Hand this to `<Menu menu={…}>`; it renders nothing while closed. */
  readonly menu: MenuController<OpenWithMenuRow>
  readonly letters: RowLetters
  /** Opens the menu for the pane's rows, or closes it. */
  toggle: () => Promise<void>
  /** Reads the apps again while the menu is up: they changed. */
  reload: () => Promise<void>
  /** Detach the menu's listeners (call from the host's teardown). */
  dispose: () => void
}

/** A row's stable identity: how the backend tells apps apart (bundle id in any case, else path). */
function appRowId(app: RuleApp): string {
  return `app:${app.bundleId?.toLowerCase() ?? app.path}`
}

function heading({ fileCount, folderCount }: OpenWithRows): string {
  const count = fileCount + folderCount
  if (count === 1) return tString('menu.context.openWith')
  const params = { count, countText: formatInteger(count) }
  if (folderCount === 0) return tString('fileExplorer.openWithMenu.headingFiles', params)
  if (fileCount === 0) return tString('fileExplorer.openWithMenu.headingFolders', params)
  return tString('fileExplorer.openWithMenu.headingItems', params)
}

/** Whether `event` can pick a row: a digit, a letter, Enter, or Space. */
function isPickKey(event: KeyboardEvent): boolean {
  if (event.metaKey || event.ctrlKey || event.altKey) return false
  return event.key === 'Enter' || event.key.length === 1
}

/** A menu on its way up: the first key typed for it, and whether Escape took it back. */
interface Opening {
  calledOff: boolean
  key: KeyboardEvent | null
}

/** The rows as the backend takes them, with macOS's answer to whether one is a folder once it's in. */
function sentRows({ paths, listingId, folderCount }: OpenWithRows, holdAFolder: boolean | null): OpenWithMenuRows {
  return { paths, listingId, holdAFolder: holdAFolder ?? folderCount > 0 }
}

export function createOpenWithMenu(deps: OpenWithMenuDeps): OpenWithMenuController {
  let rows = $state<OpenWithRows | null>(null)
  // `null` until the first answer.
  let remembered = $state.raw<SendToView[] | null>(null)
  let offered = $state.raw<OpenWithMenuApps | null>(null)
  // Not reactive: which read is the latest, a key typed before its app was listed, and an open under way.
  let latestRead = 0
  let earlyKey: KeyboardEvent | null = null
  let opening: Opening | null = null

  const suggested = $derived.by((): OpenRuleAppChoice[] => {
    if (remembered === null || offered === null) return []
    const listed = remembered.map(({ app }) => appRowId(app))
    return offered.suggested.filter(({ app }) => !listed.includes(appRowId(app)))
  })
  /** The app macOS opens these rows in, remembered or not. */
  const defaultRowId = $derived.by(() => {
    const choice = offered?.suggested.find(({ isDefault }) => isDefault)
    return choice ? appRowId(choice.app) : null
  })

  const letters = createRowLetters({
    getLetters: () =>
      Object.fromEntries(
        (remembered ?? []).flatMap(({ app, letter }) => (letter === null ? [] : [[appRowId(app), letter]])),
      ),
    getInputRef: deps.getShortcutInput,
    save: async ({ rowId, letter }) => {
      const app = [...(remembered ?? []), ...suggested]
        .map((view) => view.app)
        .find((listed) => appRowId(listed) === rowId)
      if (!app) return
      await sendToSetLetter(app, letter)
      await reload()
    },
  })

  function appLabel(app: RuleApp, missing: boolean): string {
    if (missing) return tString('fileExplorer.openWithMenu.notInstalled', { appName: app.displayName })
    if (appRowId(app) === defaultRowId) return tString('menu.context.openWithDefault', { app: app.displayName })
    return app.displayName
  }

  function appItem(
    { app, icon }: Pick<SendToView, 'app' | 'icon'>,
    index: number,
    state: { remembered: boolean; missing: boolean },
  ): MenuItem<OpenWithMenuRow> {
    const value = appRowId(app)
    return {
      value,
      label: appLabel(app, state.missing),
      icon: icon === null ? { lucide: 'app-window' } : { src: icon },
      accelerator: rowDigit(index),
      shortcut: letters.menuShortcutOf(value),
      submenu: rowMenuItems(value, appRowMenu(state.remembered), (entry): OpenWithMenuRow => {
        return { kind: 'action', app, action: entry.type === 'app' ? entry.app : 'edit-shortcut' }
      }),
      data: { kind: 'app', app, missing: state.missing },
    }
  }

  const sections = $derived.by((): MenuSection<OpenWithMenuRow>[] => {
    if (!rows) return []
    const known = remembered ?? []
    const finding = tString('menu.context.openWithLoading')
    const list: MenuSection<OpenWithMenuRow>[] = [
      {
        id: 'apps',
        heading: heading(rows),
        emptyLabel: remembered === null ? finding : tString('fileExplorer.openWithMenu.empty'),
        items: known.map((view, index) =>
          appItem(view, index, { remembered: true, missing: view.status.kind === 'notFound' }),
        ),
      },
    ]
    if (remembered !== null && (offered === null || suggested.length > 0)) {
      list.push({
        id: 'suggested',
        heading: tString('fileExplorer.openWithMenu.suggested'),
        emptyLabel: finding,
        items: suggested.map((choice, index) =>
          appItem(choice, known.length + index, { remembered: false, missing: false }),
        ),
      })
    }
    const other: MenuItem<OpenWithMenuRow> = {
      value: 'other',
      label: tString('menu.context.openWithOther'),
      icon: { lucide: 'ellipsis' },
      accelerator: '0',
      data: { kind: 'other' },
    }
    return [...list, { id: 'other', items: [other] }]
  })

  const isLoading = (): boolean => remembered === null || offered === null

  /** Whether the menu can act on a pick key now, rather than keep it for an app still to come. */
  function canPress(event: KeyboardEvent): boolean {
    const char = acceleratorChar(event)
    return char === null ? menu.highlightedValue !== null : itemByAccelerator(sections, char) !== null
  }

  /** After each answer: a cursor on the first app, and the key that was waiting for it. */
  function takeIn(): void {
    const values = sections.flatMap((section) => section.items).map((item) => item.value)
    if (menu.highlightedValue === null || !values.includes(menu.highlightedValue)) {
      // "Other…" gets the cursor only once no app is coming: an early Enter would open its panel.
      const first = values[0] === 'other' && isLoading() ? null : values[0]
      menu.highlight(first ?? null)
    }
    if (earlyKey === null || (isLoading() && !canPress(earlyKey))) return
    const key = earlyKey
    earlyKey = null
    menu.handleKey(key)
  }

  /** Reads the apps for the open rows. Of two reads, the later one counts, whichever lands last. */
  async function reload(): Promise<void> {
    if (!rows || !menu.isOpen) return
    const read = ++latestRead
    const sent = sentRows(rows, null)
    const land = async <T>(asked: Promise<T>, take: (answer: T | null) => void): Promise<void> => {
      const answer = await asked.catch((err: unknown) => {
        log.warn('Listing the Open with apps did not work: {err}', { err })
        return null
      })
      if (read !== latestRead) return
      take(answer)
      takeIn()
    }
    // A list already up stays when reading it again didn't work.
    await Promise.all([
      land(openWithMenuRemembered(), (answer) => (remembered = answer?.apps ?? remembered ?? [])),
      land(openWithMenuApps(sent), (answer) => (offered = answer ?? offered ?? { suggested: [], holdAFolder: null })),
    ])
  }

  function sayWhyNot(outcome: OpenWithOutcome, appName: string): void {
    const message =
      outcome === 'notInstalled'
        ? tString('settings.sendTo.appMissing', { appName })
        : outcome === 'notCheckedInTime'
          ? tString('settings.sendTo.appNotChecked', { appName })
          : outcome === 'folderOnlyCmdrReads'
            ? tString('fileExplorer.openWithMenu.folderOnlyInCmdr')
            : null
    if (message !== null) addToast(message, { level: 'warn', id: 'open-with-menu' })
  }

  async function pick(target: RuleApp | 'other', sent: OpenWithMenuRows): Promise<void> {
    try {
      const outcome = target === 'other' ? await openWithMenuPickOther(sent) : await openWithMenuPick(target, sent)
      sayWhyNot(outcome, target === 'other' ? '' : target.displayName)
    } catch (err) {
      log.warn('An Open with pick did not reach the backend: {err}', { err })
    }
  }

  async function remove(app: RuleApp): Promise<void> {
    try {
      await sendToRemove(app)
    } catch (err) {
      // Already gone from the list (Settings, another window): the reload brings this one in line.
      log.warn('Removing {app} from Open with did not work: {err}', { app: app.displayName, err })
    }
    await reload()
  }

  const menu = createMenu<OpenWithMenuRow>({
    getSections: () => sections,
    onSelect: ({ data }) => {
      if (!data || !rows) return
      if (data.kind === 'action') {
        if (data.action === 'remove') void remove(data.app)
        else letters.startEdit(appRowId(data.app))
        return
      }
      void pick(data.kind === 'other' ? 'other' : data.app, sentRows(rows, offered?.holdAFolder ?? null))
    },
    // The capture field owns every keystroke while it's up.
    isEditing: letters.isEditing,
    onKey: (event) => {
      if (eventMatchesCommand(event, 'file.openWith')) {
        // The File menu can carry the same press here as a command. Noted with the dispatch core's
        // guard, which a key taken by the menu never reaches, or that half would open it again.
        if (!shouldDropCrossSourceDuplicate('file.openWith', 'keyboard')) menu.close()
        return true
      }
      if (isLoading() && isPickKey(event) && (earlyKey !== null || !canPress(event))) {
        event.preventDefault()
        earlyKey ??= event
        return true
      }
      return false
    },
    onOpenChange: (open) => {
      if (open) return
      latestRead++
      earlyKey = null
      letters.cancelEdit()
    },
    restoreFocus: deps.restoreFocus,
  })

  /** Keeps what's typed while the menu is on its way: it means a row there, not the pane. */
  function holdKey(event: KeyboardEvent): void {
    if (opening === null) return
    const isEscape = event.key === 'Escape'
    if (!isEscape && !isPickKey(event)) return
    if (eventMatchesCommand(event, 'file.openWith')) return
    event.preventDefault()
    event.stopImmediatePropagation()
    if (isEscape) opening.calledOff = true
    else opening.key ??= event
  }

  /** The rows to open, or `null` when there's no menu to show for them, said where it needs saying. */
  async function readOfferedRows(): Promise<OpenWithRows | null> {
    const read = await deps.readRows()
    if (read === null || read.folderCount === 0) return read
    const isOffered = await openWithMenuOffered(sentRows(read, null)).catch((err: unknown) => {
      // The pick asks again.
      log.warn('Asking whether Open with fits did not work: {err}', { err })
      return true
    })
    if (isOffered) return read
    sayWhyNot('folderOnlyCmdrReads', '')
    return null
  }

  async function toggle(): Promise<void> {
    if (menu.isOpen) {
      menu.close()
      return
    }
    if (opening !== null) return
    const current: Opening = { calledOff: false, key: null }
    opening = current
    window.addEventListener('keydown', holdKey, true)
    try {
      const read = await readOfferedRows()
      if (read === null || current.calledOff) return
      rows = read
    } finally {
      stopHolding()
    }
    remembered = null
    offered = null
    menu.openOffRect(enterMenuAnchor(deps.getPaneElement()))
    menu.highlight(null)
    const answers = reload()
    if (current.key) menu.handleKey(current.key)
    await answers
  }

  function stopHolding(): void {
    opening = null
    window.removeEventListener('keydown', holdKey, true)
  }

  return {
    menu,
    letters,
    toggle,
    reload,
    dispose() {
      latestRead++
      if (opening) opening.calledOff = true
      stopHolding()
      menu.destroy()
    },
  }
}
