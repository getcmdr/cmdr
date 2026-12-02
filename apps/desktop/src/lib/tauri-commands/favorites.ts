// User-editable favorites: add, remove, rename, reorder, and assign letter shortcuts.
//
// These mutate the backend `favorites.json` store. The favorites LIST is not fetched here: it rides
// the `list_volumes` IPC and `volumes-changed` event as `LocationInfo` entries with
// `category: "favorite"` and `id: "fav-<favoriteId>"` (see `volume-store.svelte.ts`). Every mutation
// re-emits `volumes-changed`, so the switcher refreshes live with no manual refresh.

import { commands } from '#lib/ipc/bindings.js'
import { throwAddFavoriteError } from '#lib/file-explorer/navigation/add-favorite-error.js'
import { unwrapVoidIpc } from './ipc-types'

/** The `fav-` prefix the backend puts on a favorite's `LocationInfo.id`. */
const FAVORITE_ID_PREFIX = 'fav-'

/**
 * Recovers the bare favorite id from a switcher `LocationInfo.id`. Favorites arrive as
 * `"fav-<favoriteId>"`; the remove / rename / reorder commands take the bare id, so strip the
 * prefix first. Returns the input unchanged when it carries no prefix (defensive: a caller that
 * already holds a bare id won't double-strip).
 */
export function stripFavoritePrefix(locationId: string): string {
  return locationId.startsWith(FAVORITE_ID_PREFIX) ? locationId.slice(FAVORITE_ID_PREFIX.length) : locationId
}

/** The other direction: the volume-list id of the favorite whose bare store id is `favoriteId`. */
export function favoriteLocationId(favoriteId: string): string {
  return FAVORITE_ID_PREFIX + favoriteId
}

/** Throws `AddFavoriteFailure` on refusal (`asAddFavoriteError` recovers it). */
export const addFavorite = unwrapVoidIpc(() => commands.addFavorite, throwAddFavoriteError)

/** Strip the `fav-` prefix first via `stripFavoritePrefix`. */
export const removeFavorite = unwrapVoidIpc(() => commands.removeFavorite)

/** Strip the `fav-` prefix first via `stripFavoritePrefix`. */
export const renameFavorite = unwrapVoidIpc(() => commands.renameFavorite)

/** Strip the `fav-` prefix first via `stripFavoritePrefix`. */
export const setFavoriteShortcut = unwrapVoidIpc(() => commands.setFavoriteShortcut)

/** Pass bare ids in the desired display order. */
export const reorderFavorites = unwrapVoidIpc(() => commands.reorderFavorites)
