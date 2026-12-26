/**
 * The `mcp-panes-now` round trip, off the bus: where both panes really are, for an agent that works under
 * a grant (`crates/cmdr-tools/src/granted/window.rs`). The backend judges its pane calls by the mirror, which trails the
 * window by a debounce, and a focused pane the window never shared. So this pushes both panes and
 * their tabs, then says where each pane is and which one has focus: the backend refuses when the mirror
 * says anything else, as it does for a pane that doesn't mirror at all.
 */
import type { McpListenerContext } from './mcp-listeners'

export async function listenForPanesNow({ listenTauri, getExplorer }: McpListenerContext): Promise<void> {
  await listenTauri('mcp-panes-now', (event) => {
    const { requestId } = (event.payload ?? {}) as { requestId?: unknown }
    if (typeof requestId !== 'string') return
    void (async () => {
      const { emit } = await import('@tauri-apps/api/event')
      const explorer = getExplorer()
      if (!explorer) {
        await emit('mcp-response', { requestId, ok: false, error: 'Explorer is not ready' })
        return
      }
      try {
        // A push that couldn't pair the rows with the selection still carries the folder, which is what's asked.
        await Promise.all([
          explorer.syncPaneStateToMcp('left'),
          explorer.syncPaneStateToMcp('right'),
          explorer.syncTabsToMcp(),
        ])
        await emit('mcp-response', {
          requestId,
          ok: true,
          focused: explorer.getFocusedPane(),
          left: explorer.getPaneLocation('left').path,
          right: explorer.getPaneLocation('right').path,
        })
      } catch (e) {
        await emit('mcp-response', { requestId, ok: false, error: e instanceof Error ? e.message : String(e) })
      }
    })()
  })
}
