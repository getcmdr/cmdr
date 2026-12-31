/**
 * The `mcp-find-results` round trip, off the bus: a read for the tools that act on paths by name
 * (`tag_in_pane`, `initiate_rename`, `multi_rename`). The mirror holds the loaded rows alone, and among search results
 * a second file of the same name can sit past them (`named_results.rs`).
 */
import type { McpListenerContext } from './mcp-listeners'

export async function listenForFindResults({ listenTauri, getExplorer }: McpListenerContext): Promise<void> {
  await listenTauri('mcp-find-results', (event) => {
    const raw = (event.payload ?? {}) as Record<string, unknown>
    const pane = raw.pane === 'left' || raw.pane === 'right' ? raw.pane : undefined
    const names = Array.isArray(raw.names) ? raw.names.filter((name) => typeof name === 'string') : undefined
    const requestId = typeof raw.requestId === 'string' ? raw.requestId : undefined
    if (requestId === undefined) return
    void (async () => {
      const { emit } = await import('@tauri-apps/api/event')
      const found = pane && names ? getExplorer()?.findResultPaths(pane, names) : undefined
      const error = 'The pane shows no search results any more, so nothing happened. Read cmdr://state and try again.'
      await emit('mcp-response', found ? { requestId, ok: true, found } : { requestId, ok: false, error })
    })()
  })
}
