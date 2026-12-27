/** What every MCP adapter in this folder shares: reading a payload safely, and answering its `requestId`. */

/** A non-empty payload object, or `{}` so optional-field reads stay safe. */
export function asRecord(payload: unknown): Record<string, unknown> {
  return payload && typeof payload === 'object' ? (payload as Record<string, unknown>) : {}
}

/** Answers one MCP round trip. Says nothing to a fire-and-forget caller, which sends no `requestId`. */
export async function replyToMcp(requestId: string | undefined, body: object): Promise<void> {
  if (requestId === undefined) return
  const { emit } = await import('@tauri-apps/api/event')
  await emit('mcp-response', { requestId, ...body })
}
