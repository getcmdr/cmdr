// The notice about a proxy setting Cmdr can't use (#2340): the backend keeps the launch's first refusal
// (`src-tauri/src/proxy.rs`), and the main window takes it.

import { commands, events } from '#lib/ipc/bindings.js'
import { forwardIpc, listenVoidEvent } from './ipc-types'

/** Where the proxy Cmdr can't use is set, or `null` when there's nothing to say. Taking it empties it. */
export const takeRefusedProxy = forwardIpc(() => commands.takeRefusedProxy)

/**
 * Subscribe to `refused-proxy-queued`, the nudge that the notice is waiting. It carries nothing: call
 * `takeRefusedProxy` to get it.
 *
 * ⚠️ It reaches EVERY window. Subscribe from the main window only.
 */
export const onRefusedProxyQueued = listenVoidEvent(() => events.refusedProxyQueued)
