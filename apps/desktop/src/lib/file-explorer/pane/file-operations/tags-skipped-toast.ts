/**
 * The `tags-skipped` warning: a color-tag toggle (keyboard command or context-menu
 * circle) left some files alone because Cmdr couldn't read the tags they already
 * carry, or because they're gone. Writing them anyway would have replaced those tags with the one color.
 */
import type { TagsSkipped } from '#lib/ipc/bindings.js'
import { joinSentences } from '#lib/intl/sentence-join.js'

import { addToast } from '#lib/ui/toast/index.js'
import { nextStepToast } from '#lib/ui/toast/next-step-toast.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { formatInteger } from '#lib/intl/number-format.js'

/** Dedup id: a second skip replaces the first toast rather than stacking. */
export const TAGS_SKIPPED_TOAST_ID = 'tags-skipped'

/** Handles the `tags-skipped` event from Rust (`file_system::tags::report_skips`). */
export function handleTagsSkipped({ count, gone }: TagsSkipped): void {
  const sentences: string[] = []
  if (count > 0) sentences.push(tString('fileExplorer.tags.skipped', { count, countText: formatInteger(count) }))
  if (gone > 0) sentences.push(tString('fileExplorer.tags.gone', { count: gone, countText: formatInteger(gone) }))
  addToast(joinSentences(sentences), {
    ...nextStepToast(TAGS_SKIPPED_TOAST_ID),
    level: 'warn',
  })
}
