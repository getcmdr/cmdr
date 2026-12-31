/**
 * The words of a question, from typed facts. Exhaustive, so a new kind of question doesn't compile
 * until it can be said. What goes in the blanks can be anything (a filename, a model's chosen value),
 * and it's already plain and bounded by `fact_text` in `crates/cmdr-tools/src/ask.rs`. The dialog renders text nodes.
 */

import type {
  AskFacts,
  IndexingAction,
  LightWriteAction,
  PathWriteAction,
  PathWriteCaution,
  PathWriteCautionNote,
  PathWriteClash,
  PathWriteLeavesBehind,
  PathWriteUndo,
  SettingValueFact,
} from '#lib/ipc/bindings.js'
import type { MessageKey } from '#lib/intl/keys.gen.js'
import { pathParam, tString } from '#lib/intl/messages.svelte.js'
import { formatInteger } from '#lib/intl/number-format.js'
import { initiatorLabel, operationSummary } from '#lib/operation-log/operation-log-labels.js'

export interface AskSentence {
  title: string
  body: string
  /** Where it is, in smaller type, when the body names only what. */
  detail?: string
  /** A setting question's two values, each a row under the body (which names the setting). */
  values?: SettingValueRow[]
  /** What the question is about, one row each (a path write's items, with where each sits). */
  list?: string[]
  /** Smaller lines under the body, one paragraph each: what a path write does about a clash, and whether it can be undone. */
  notes?: string[]
}

/** One "Old value:" / "New value:" row. `name` is what a person calls the value; `code` is the
 * stored value, shown as inline code. Either can be missing, never both. */
export interface SettingValueRow {
  caption: string
  name: string | null
  code: string | null
}

const INDEXING_WORDS: Record<IndexingAction, { title: MessageKey; body: MessageKey }> = {
  enable: { title: 'ui.toolAsk.indexing.enable.title', body: 'ui.toolAsk.indexing.enable.body' },
  disable: { title: 'ui.toolAsk.indexing.disable.title', body: 'ui.toolAsk.indexing.disable.body' },
  rescan: { title: 'ui.toolAsk.indexing.rescan.title', body: 'ui.toolAsk.indexing.rescan.body' },
  forget: { title: 'ui.toolAsk.indexing.forget.title', body: 'ui.toolAsk.indexing.forget.body' },
}

function openSentence(facts: Extract<AskFacts, { kind: 'openFile' }>): AskSentence {
  const { name, opener, isBundle, shownPath } = facts
  if (isBundle) {
    return {
      title: tString('ui.toolAsk.openBundle.title'),
      body: tString('ui.toolAsk.openBundle.body', { name }),
      detail: shownPath,
    }
  }
  return {
    title: tString('ui.toolAsk.openFile.title'),
    body:
      opener === null
        ? tString('ui.toolAsk.openFile.bodyUnknownApp', { name })
        : tString('ui.toolAsk.openFile.body', { name, app: opener }),
    detail: shownPath,
  }
}

/** A friendly name plus the raw id, the raw id alone, or "nothing" for an empty value (a bare
 * blank would read as a missing word). */
function settingValueRow(caption: string, value: SettingValueFact): SettingValueRow {
  if (value.raw === '') return { caption, name: tString('ui.toolAsk.setSetting.emptyValue'), code: null }
  const name =
    value.name === null
      ? null
      : value.name.kind === 'systemDefault'
        ? tString('ui.toolAsk.setSetting.systemDefault')
        : value.name.text
  return { caption, name, code: value.raw }
}

const PATH_WRITE_WORDS: Record<PathWriteAction, { title: MessageKey; body: MessageKey }> = {
  copy: { title: 'ui.toolAsk.pathWrite.copy.title', body: 'ui.toolAsk.pathWrite.copy.body' },
  move: { title: 'ui.toolAsk.pathWrite.move.title', body: 'ui.toolAsk.pathWrite.move.body' },
  trash: { title: 'ui.toolAsk.pathWrite.trash.title', body: 'ui.toolAsk.pathWrite.trash.body' },
  compress: { title: 'ui.toolAsk.pathWrite.compress.title', body: 'ui.toolAsk.pathWrite.compress.body' },
  rename: { title: 'ui.toolAsk.pathWrite.rename.title', body: 'ui.toolAsk.pathWrite.rename.body' },
}

/** Only a copy and a move put an item next to one that may already have its name. */
const ACTIONS_WITH_CLASHES: ReadonlySet<PathWriteAction> = new Set(['copy', 'move'])

const CAUTION_WORDS: Record<PathWriteCaution, MessageKey> = {
  holdsPrivateData: 'ui.toolAsk.pathWrite.cautionHoldsPrivateData',
  holdsAutostart: 'ui.toolAsk.pathWrite.cautionHoldsAutostart',
  landsInPrivateData: 'ui.toolAsk.pathWrite.cautionLandsInPrivateData',
  landsInAutostart: 'ui.toolAsk.pathWrite.cautionLandsInAutostart',
}

/** The same cautions when the engine's walk found the entries: they name the first and count the rest. */
const CAUTION_INSIDE_WORDS: Record<PathWriteCaution, MessageKey> = {
  holdsPrivateData: 'ui.toolAsk.pathWrite.cautionHoldsPrivateDataInside',
  holdsAutostart: 'ui.toolAsk.pathWrite.cautionHoldsAutostartInside',
  landsInPrivateData: 'ui.toolAsk.pathWrite.cautionLandsInPrivateDataInside',
  landsInAutostart: 'ui.toolAsk.pathWrite.cautionLandsInAutostartInside',
}

function cautionNote(caution: PathWriteCautionNote): string {
  if (caution.inside === null) return tString(CAUTION_WORDS[caution.why], { path: pathParam(caution.path) })
  return tString(CAUTION_INSIDE_WORDS[caution.why], {
    path: pathParam(caution.path),
    inside: pathParam(caution.inside),
    more: caution.more,
    moreText: formatInteger(caution.more),
  })
}

/** What a move that copies leaves in its old place, or that Cmdr couldn't find out all of it. */
function leavesBehindNote(left: PathWriteLeavesBehind): string {
  if (left.first === null) return tString('ui.toolAsk.pathWrite.mayLeaveBehind')
  return tString(left.mayBeMore ? 'ui.toolAsk.pathWrite.leavesBehindMaybeMore' : 'ui.toolAsk.pathWrite.leavesBehind', {
    first: pathParam(left.first),
    more: left.more,
    moreText: formatInteger(left.more),
  })
}

/** What a name already taken at the destination gets: folders merge, or (an agent's move on most routes) stay put. */
function clashNote(onClash: PathWriteClash, foldersMerge: boolean): string {
  if (foldersMerge) {
    return tString(onClash === 'keepBoth' ? 'ui.toolAsk.pathWrite.clashKeepBoth' : 'ui.toolAsk.pathWrite.clashSkip')
  }
  return tString(
    onClash === 'keepBoth' ? 'ui.toolAsk.pathWrite.clashKeepBothNoMerge' : 'ui.toolAsk.pathWrite.clashSkipNoMerge',
  )
}

/** Whether undo covers it, and, beside a caution, what undo can't take back. */
function undoNote(undo: PathWriteUndo, cautions: PathWriteCautionNote[]): string {
  if (undo === 'no') return tString('ui.toolAsk.pathWrite.undoNo')
  if (undo === 'unknown') return tString('ui.toolAsk.pathWrite.undoUnknown')
  if (cautions.length === 0) return tString('ui.toolAsk.pathWrite.undoYes')
  // Undo puts files back; it can't take back what a synced or shared place already sent on, or code that ran.
  const runs = cautions.some((caution) => caution.why === 'holdsAutostart' || caution.why === 'landsInAutostart')
  return tString(runs ? 'ui.toolAsk.pathWrite.undoYesButSentOrRan' : 'ui.toolAsk.pathWrite.undoYesButSent')
}

function pathWriteSentence(facts: Extract<AskFacts, { kind: 'pathWrite' }>): AskSentence {
  const {
    action,
    itemCount,
    items,
    shownDestination,
    destinationIsNew,
    resolvedDestination,
    destinationVolume,
    onClash,
    cautions,
    leavesBehind,
    undo,
    foldersMerge,
  } = facts
  const words = PATH_WRITE_WORDS[action]
  const count = { count: itemCount, countText: formatInteger(itemCount) }
  // Every item the facts carry, each with where it sits, then how many more there are.
  const list = items.map((item) =>
    item.newName === null
      ? tString('ui.toolAsk.pathWrite.item', { name: item.name, folder: pathParam(item.folder) })
      : tString('ui.toolAsk.pathWrite.itemRenamed', {
          name: item.name,
          folder: pathParam(item.folder),
          newName: item.newName,
        }),
  )
  if (itemCount > items.length) {
    list.push(tString('ui.toolAsk.pathWrite.moreItems', { restText: formatInteger(itemCount - items.length) }))
  }
  // Each caution names the item it's about; the facts list those items first. Ahead of them, what the sentence
  // above can't say: a mistyped destination reads like any other.
  const notes: string[] = [
    ...(destinationIsNew ? [tString('ui.toolAsk.pathWrite.newFolder')] : []),
    ...cautions.map(cautionNote),
  ]
  if (leavesBehind !== null) notes.push(leavesBehindNote(leavesBehind))
  if (resolvedDestination !== null) {
    notes.push(tString('ui.toolAsk.pathWrite.resolvesTo', { path: pathParam(resolvedDestination) }))
  }
  if (destinationVolume !== null) notes.push(tString('ui.toolAsk.pathWrite.onVolume', { volume: destinationVolume }))
  if (ACTIONS_WITH_CLASHES.has(action)) notes.push(clashNote(onClash, foldersMerge))
  notes.push(undoNote(undo, cautions))
  return {
    title: tString(words.title, { count: itemCount }),
    body: tString(words.body, { ...count, destination: shownDestination === null ? '' : pathParam(shownDestination) }),
    list,
    notes,
  }
}

const LIGHT_WRITE_WORDS: Record<LightWriteAction, { title: MessageKey; body: MessageKey }> = {
  createFolder: { title: 'ui.toolAsk.lightWrite.createFolder.title', body: 'ui.toolAsk.lightWrite.createFolder.body' },
  createFile: { title: 'ui.toolAsk.lightWrite.createFile.title', body: 'ui.toolAsk.lightWrite.createFile.body' },
  tag: { title: 'ui.toolAsk.lightWrite.tag.title', body: 'ui.toolAsk.lightWrite.tag.body' },
}

/** A create or a tag an agent may not do by itself, as it asked for it: outside its places nothing was looked at yet. */
function lightWriteSentence(facts: Extract<AskFacts, { kind: 'lightWrite' }>): AskSentence {
  const { action, itemCount, items, leadsTo, undo } = facts
  const words = LIGHT_WRITE_WORDS[action]
  const [first] = items
  const notes: string[] = []
  if (leadsTo !== null) notes.push(tString('ui.toolAsk.pathWrite.resolvesTo', { path: pathParam(leadsTo) }))
  notes.push(undo === null ? tString('ui.toolAsk.lightWrite.checkedAfterYes') : undoNote(undo, []))
  if (action !== 'tag') {
    return {
      title: tString(words.title),
      body: tString(words.body, { name: first.name, folder: pathParam(first.folder) }),
      notes,
    }
  }
  const list = items.map((item) =>
    tString('ui.toolAsk.pathWrite.item', { name: item.name, folder: pathParam(item.folder) }),
  )
  if (itemCount > items.length) {
    list.push(tString('ui.toolAsk.pathWrite.moreItems', { restText: formatInteger(itemCount - items.length) }))
  }
  return {
    title: tString(words.title, { count: itemCount }),
    body: tString(words.body, { count: itemCount, countText: formatInteger(itemCount) }),
    list,
    notes,
  }
}

/** What taking an operation back covers: its journal summary, who started it, and what undo promises. */
function rollbackSentence(facts: Extract<AskFacts, { kind: 'rollback' }>): AskSentence {
  const summary = operationSummary({
    kind: facts.opKind,
    archiveSubkind: facts.archiveSubkind,
    editedFile: facts.editedFile,
    itemCount: facts.itemCount,
    itemsDone: facts.itemsDone,
    itemsSkipped: facts.itemsSkipped,
    itemsBroughtBefore: facts.itemsBroughtBefore,
    executionStatus: facts.executionStatus,
  })
  const notes = [tString('ui.toolAsk.rollback.startedBy', { who: initiatorLabel(facts.startedBy) })]
  // Where a restore lands in protected ground: a yes names exactly these places.
  notes.push(...facts.cautions.map(cautionNote))
  if (facts.rest) notes.push(tString('ui.toolAsk.rollback.rest'))
  notes.push(tString('ui.toolAsk.rollback.safety'))
  return {
    title: tString('ui.toolAsk.rollback.title'),
    body: tString('ui.toolAsk.rollback.body', { summary }),
    notes,
  }
}

export function askSentence(facts: AskFacts): AskSentence {
  switch (facts.kind) {
    case 'openFile':
      return openSentence(facts)
    case 'setSetting':
      return {
        title: tString('ui.toolAsk.setSetting.title'),
        body: facts.label,
        values: [
          settingValueRow(tString('ui.toolAsk.setSetting.oldValue'), facts.oldValue),
          settingValueRow(tString('ui.toolAsk.setSetting.newValue'), facts.newValue),
        ],
      }
    case 'quit':
      return { title: tString('ui.toolAsk.quit.title'), body: tString('ui.toolAsk.quit.body') }
    case 'eject':
      return {
        title: tString('ui.toolAsk.eject.title'),
        body: tString(facts.wholeDisk ? 'ui.toolAsk.eject.bodyWholeDisk' : 'ui.toolAsk.eject.body', {
          name: facts.name,
        }),
      }
    case 'removeServer':
      return {
        title: tString('ui.toolAsk.removeServer.title'),
        body: tString('ui.toolAsk.removeServer.body', { name: facts.name }),
      }
    case 'indexing': {
      const words = INDEXING_WORDS[facts.action]
      return { title: tString(words.title), body: tString(words.body, { name: facts.name }) }
    }
    case 'pathWrite':
      return pathWriteSentence(facts)
    case 'lightWrite':
      return lightWriteSentence(facts)
    case 'tagRename':
      return {
        title: tString('ui.toolAsk.tagRename.title'),
        body: tString('ui.toolAsk.tagRename.body', { from: facts.from, to: facts.to }),
        notes: [tString('ui.toolAsk.tagRename.reach')],
      }
    case 'rollback':
      return rollbackSentence(facts)
  }
}
