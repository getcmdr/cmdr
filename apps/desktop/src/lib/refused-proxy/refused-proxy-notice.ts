/**
 * The notice that a proxy setting Cmdr can't use is why it isn't connecting (#2340). Without it, AI,
 * updates, and WebDAV or S3 servers look like they're down.
 *
 * The backend keeps the launch's first refusal (`src-tauri/src/proxy.rs`), which can come before
 * this window listens, so this takes it at start and again on the nudge. Taking it is what makes it once.
 *
 * ❗ It names the variable, ❌ never its value, which can hold a password: the backend doesn't send one.
 * ⚠️ **Main window only**: `routes/(main)/window-services.ts` is what scopes it.
 */

import type { UnlistenFn } from '@tauri-apps/api/event'
import type { RefusedProxySource } from '#lib/ipc/bindings.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { systemStrings } from '#lib/system-strings.svelte.js'
import { onRefusedProxyQueued, takeRefusedProxy } from '#lib/tauri-commands/index.js'
import { addToast } from '#lib/ui/toast/index.js'

const log = getAppLogger('refusedProxy')

export const REFUSED_PROXY_TOAST_ID = 'refused-proxy'

/** What the notice says. Exported for its test. */
export function refusedProxyMessage(source: RefusedProxySource): string {
  switch (source.kind) {
    // Cmdr reads the variables once, so this one asks for a restart.
    case 'variable':
      return tString('main.refusedProxy.variable', { variable: source.name })
    case 'systemSettings':
      return tString('main.refusedProxy.systemSettings', { systemSettings: systemStrings.systemSettings })
  }
}

async function show(): Promise<void> {
  let source: RefusedProxySource | null
  try {
    source = await takeRefusedProxy()
  } catch (error) {
    log.warn("Couldn't ask which proxy setting stopped a connection: {error}", { error })
    return
  }
  if (source === null) return
  // It stays until closed: it's the only place that says why, and fixing it takes leaving Cmdr.
  addToast(refusedProxyMessage(source), { id: REFUSED_PROXY_TOAST_ID, level: 'warn', dismissal: 'persistent' })
}

let unlisten: UnlistenFn | null = null

/** Start listening, then show what launch ran into. Call once at app init, from the main window only. */
export async function startRefusedProxyNotice(): Promise<void> {
  if (unlisten) return
  unlisten = await onRefusedProxyQueued(() => {
    void show()
  })
  await show()
}

export function stopRefusedProxyNotice(): void {
  if (!unlisten) return
  unlisten()
  unlisten = null
}
