/**
 * "Open in app" on the screen for a disk image or installer package Cmdr can't read: it goes to its
 * own app, which can ask for a password, read a kind Cmdr doesn't know, or install it.
 */
import { lastName } from '#lib/path/grammar.js'
import { imageOrInstallerOf } from '../volume/archive-paths'
import { openWithDefaultAppOrExplain } from './default-app-open'

/** Opens the disk image or installer package `path` is at or inside, on the volume it lives on. */
export async function openUnreadableInApp(volumeId: string, path: string): Promise<void> {
  const file = imageOrInstallerOf(path)
  if (file === null) return
  await openWithDefaultAppOrExplain(volumeId, { path: file, name: lastName(file), isDirectory: false })
}
