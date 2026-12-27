import { getMessage } from '#lib/intl/messages.svelte.js'
import type { MessageKey } from '#lib/intl/keys.gen.js'

/**
 * A raw catalog message with its `{token}` placeholders filled in ONE pass, so a server or a share
 * literally named `{server}` stays a name instead of becoming a second substitution target.
 */
export function rawMessage(key: MessageKey, params: Record<string, string> = {}): string {
  return getMessage(key).replace(/\{([a-zA-Z]+)\}/g, (token, name: string) => params[name] ?? token)
}
