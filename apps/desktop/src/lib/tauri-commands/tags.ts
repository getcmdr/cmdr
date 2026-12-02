// macOS Finder color tags and package detection.

import { type UnlistenFn } from '@tauri-apps/api/event'
import { commands, events } from '#lib/ipc/bindings.js'
import { forwardIpc } from './ipc-types'

/**
 * Listens for `tags-skipped`: a toggle left `count` files alone because their
 * existing tags couldn't be read or decoded.
 */
export function onTagsSkipped(handler: (count: number) => void): Promise<UnlistenFn> {
  return events.tagsSkipped.listen((event) => {
    handler(event.payload.count)
  })
}

export const toggleTags = forwardIpc(() => commands.toggleTags)

export const enrichTags = forwardIpc(() => commands.enrichTags)

export const enrichPackages = forwardIpc(() => commands.enrichPackages)
