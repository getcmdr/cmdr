/**
 * Everything the "Open with" menu (⌃O) is, minus its DOM: the apps it lists, their digits and
 * letters, what a pick does, and an app's letter and removal. `OpenWithMenu.svelte` renders it with
 * the house `Menu`.
 *
 * The remembered apps come first, last used first, then the others macOS offers, then "Other…".
 * Which apps those are, their order, and what's remembered is the backend's
 * (`crates/cmdr-file-tools/src/send_to/`), so every change reads the list again.
 *
 * ❗ The menu goes up before the apps are known (asking macOS can take a while on a slow disk), and
 * a key typed meanwhile is kept and pressed once they're here: ⌃O and a letter is one gesture.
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
  openWithMenuPick,
  openWithMenuPickOther,
  sendToRemove,
  sendToSetLetter,
} from '#lib/tauri-commands/index.js'
import { createMenu, type MenuController } from '#lib/ui/menu-controller.svelte.js'
import type { MenuItem, MenuSection } from '#lib/ui/menu-types.js'
import { addToast } from '#lib/ui/toast/index.js'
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
  const params = { count, countText: formatInteger(count) }
  if (folderCount === 0) return tString('fileExplorer.openWithMenu.headingFiles', params)
  if (fileCount === 0) return tString('fileExplorer.openWithMenu.headingFolders', params)
  return tString('fileExplorer.openWithMenu.headingItems', params)
}

/** Whether `event` can pick a row: a digit but 0 ("Other…" is there from the start), a letter, or Enter. */
function isPickKey(event: KeyboardEvent, hasCursor: boolean): boolean {
  if (event.metaKey || event.ctrlKey || event.altKey) return false
  if (event.key === 'Enter' || event.key === ' ') return !hasCursor
  return event.key.length === 1 && !/^(?:Digit|Numpad)0$/.test(event.code)
}

export function createOpenWithMenu(deps: OpenWithMenuDeps): OpenWithMenuController {
  let rows = $state<OpenWithRows | null>(null)
  let apps = $state.raw<OpenWithMenuApps | null>(null)
  let loading = $state(false)
  // Not reactive: which read is the latest, a key typed before the apps came, and an open under way.
  let latestRead = 0
  let earlyKey: KeyboardEvent | null = null
  let opening = false

  const remembered = $derived<SendToView[]>(apps?.remembered.apps ?? [])
  const suggested = $derived<OpenRuleAppChoice[]>(apps?.suggested ?? [])

  const letters = createRowLetters({
    getLetters: () =>
      Object.fromEntries(remembered.flatMap(({ app, letter }) => (letter === null ? [] : [[appRowId(app), letter]]))),
    getInputRef: deps.getShortcutInput,
    save: async ({ rowId, letter }) => {
      const app = [...remembered, ...suggested].map((view) => view.app).find((listed) => appRowId(listed) === rowId)
      if (!app) return
      await sendToSetLetter(app, letter)
      await reload()
    },
  })

  function appItem(
    { app, icon }: Pick<SendToView, 'app' | 'icon'>,
    index: number,
    state: { remembered: boolean; missing: boolean },
  ): MenuItem<OpenWithMenuRow> {
    const value = appRowId(app)
    return {
      value,
      label: state.missing
        ? tString('fileExplorer.openWithMenu.notInstalled', { appName: app.displayName })
        : app.displayName,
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
    const rememberedItems = remembered.map((view, index) =>
      appItem(view, index, { remembered: true, missing: view.status.kind === 'notFound' }),
    )
    const suggestedItems = suggested.map((choice, index) =>
      appItem(choice, remembered.length + index, { remembered: false, missing: false }),
    )
    // An empty first section still says what opens.
    const lists = [rememberedItems, suggestedItems].filter((items) => items.length > 0)
    const other: MenuItem<OpenWithMenuRow> = {
      value: 'other',
      label: tString('menu.context.openWithOther'),
      icon: { lucide: 'ellipsis' },
      accelerator: '0',
      data: { kind: 'other' },
    }
    return [
      {
        id: 'apps',
        heading: heading(rows),
        emptyLabel: loading ? tString('menu.context.openWithLoading') : undefined,
        items: lists[0] ?? [],
      },
      ...lists.slice(1).map((items) => ({ id: 'suggested', items })),
      { id: 'other', items: [other] },
    ]
  })

  /** Reads the apps for the open rows. Of two reads, the later one counts, whichever lands last. */
  async function reload(): Promise<void> {
    if (!rows || !menu.isOpen) return
    const read = ++latestRead
    let answer: OpenWithMenuApps | null = null
    try {
      answer = await openWithMenuApps(rows.paths)
    } catch (err) {
      log.warn('Listing the Open with apps did not work: {err}', { err })
    }
    if (read !== latestRead) return
    // A list already up stays when reading it again didn't work.
    if (answer) apps = answer
    loading = false
    const items = sections.flatMap((section) => section.items)
    if (!items.some((item) => item.value === menu.highlightedValue)) menu.highlight(items[0]?.value ?? null)
    const key = earlyKey
    earlyKey = null
    if (key) menu.handleKey(key)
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

  async function pick(target: RuleApp | 'other', opened: OpenWithRows, holdAFolder: boolean | null): Promise<void> {
    const sent: OpenWithMenuRows = {
      paths: opened.paths,
      listingId: opened.listingId,
      holdAFolder: holdAFolder ?? opened.folderCount > 0,
    }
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
      void pick(data.kind === 'other' ? 'other' : data.app, rows, apps?.holdAFolder ?? null)
    },
    // The capture field owns every keystroke while it's up.
    isEditing: letters.isEditing,
    onKey: (event) => {
      if (eventMatchesCommand(event, 'file.openWith')) {
        menu.close()
        return true
      }
      if (loading && isPickKey(event, menu.highlightedValue !== null)) {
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

  async function toggle(): Promise<void> {
    if (menu.isOpen) {
      menu.close()
      return
    }
    if (opening) return
    opening = true
    try {
      rows = await deps.readRows()
    } finally {
      opening = false
    }
    if (!rows) return
    apps = null
    loading = true
    menu.openOffRect(enterMenuAnchor(deps.getPaneElement()))
    // "Other…" is the only row yet, and an early Enter must not land on it.
    menu.highlight(null)
    await reload()
  }

  return {
    menu,
    letters,
    toggle,
    reload,
    dispose() {
      latestRead++
      menu.destroy()
    },
  }
}
