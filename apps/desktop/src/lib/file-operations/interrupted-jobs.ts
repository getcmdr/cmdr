/**
 * The one message at the start after a crash or a force quit: which jobs it cut off, how their
 * files are, and what to do.
 *
 * The operation log knows them once it opened (`crates/cmdr-operations/src/interrupted_jobs.rs`),
 * which can be before this window listens or after it asked, so this module asks at start and again
 * on the nudge. The first ask gets them, for good: a crash with the message still up never brings
 * it back, since the log ended those jobs before anyone was told.
 *
 * ⚠️ **Main window only.** The nudge reaches every window; `routes/(main)/window-services.ts` is
 * what scopes it.
 */

import type { UnlistenFn } from '@tauri-apps/api/event'
import type { InterruptedJob } from '#lib/ipc/bindings.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { onInterruptedJobsFound, takeInterruptedJobs } from '#lib/tauri-commands/index.js'
import { addToast } from '#lib/ui/toast/index.js'
import InterruptedJobsToastContent from './InterruptedJobsToastContent.svelte'

const log = getAppLogger('fileOperations')

async function ask(): Promise<void> {
  let jobs: InterruptedJob[]
  try {
    jobs = await takeInterruptedJobs()
  } catch (error) {
    // The backend keeps them, so the nudge or the next window start tries again.
    log.warn("Couldn't ask which jobs a crash cut off: {error}", { error })
    return
  }
  if (jobs.length === 0) return
  // It stays until dismissed: right after a start nobody may be looking yet, and it's said once.
  addToast(InterruptedJobsToastContent, {
    id: 'interrupted-jobs',
    level: 'warn',
    dismissal: 'persistent',
    props: { jobs },
  })
}

/** Starts listening, then says what is known already. Returns the unsubscribe. */
export async function startInterruptedJobsNotice(): Promise<UnlistenFn> {
  const unlisten = await onInterruptedJobsFound(() => {
    void ask()
  })
  await ask()
  return unlisten
}
