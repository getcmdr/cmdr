/** The "Go to folder" list's rows, each built from what it stands for. The dialog adds what a click does. */

import type { CompletedFolder, FoundPlace, PlaceKind, PlaceName, RecentPathEntry, TextPart } from '#lib/ipc/bindings.js'
import { nameAndParent, shownPlace } from './place-text'

/** What a row shows. */
export interface RowFace {
  key: string
  name: TextPart[]
  parent: TextPart[]
  /** A recent shows its whole path instead of a name and a folder. */
  whole: boolean
  icon: PlaceKind | null
  digit: string | null
  visited: boolean
  here: boolean
}

export interface Row extends RowFace {
  /** What this row's × does and is called, `null` without one. */
  remove: { label: string; run: () => Promise<unknown> } | null
  go: () => void
}

const plain = (text: string): TextPart[] => (text === '' ? [] : [{ text, matched: false }])

/** The recent at `index`, newest first, as the empty box lists it. */
export function recentFace(recent: RecentPathEntry, index: number, home: string, places: PlaceName[]): RowFace {
  return {
    key: recent.id,
    name: plain(shownPlace(recent.path, home, places)),
    parent: [],
    whole: true,
    icon: null,
    digit: index === 9 ? '0' : String(index + 1),
    visited: false,
    here: false,
  }
}

/** The one place a typed path leads to. */
export function pathFace(
  target: { path: string; kind: PlaceKind },
  here: string,
  home: string,
  places: PlaceName[],
): RowFace {
  const { name, parent } = nameAndParent(target.path, home, places)
  return {
    key: target.path,
    name: plain(name),
    parent: plain(parent),
    whole: false,
    icon: target.kind,
    digit: null,
    visited: false,
    here: target.path === (here === '~' ? home : here),
  }
}

/** One of the folders Tab found for a typed path. */
export function completedFace(folder: CompletedFolder, here: string, home: string, places: PlaceName[]): RowFace {
  return { ...pathFace({ path: folder.path, kind: 'folder' }, here, home, places), name: folder.name }
}

/** A place a typed name offers, as the backend ranked it. */
export function foundFace(place: FoundPlace): RowFace {
  return {
    key: `${place.kind}:${place.path}`,
    name: place.name,
    parent: place.parent,
    whole: false,
    icon: place.digit === null ? place.kind : null,
    digit: place.digit === null ? null : String(place.digit),
    visited: place.visited,
    here: place.here,
  }
}
