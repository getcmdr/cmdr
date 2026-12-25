/**
 * The names in the person's `~/.ssh/config`, as the add form's address field offers them (#194).
 *
 * Pure. The backend resolves each name (`src-tauri/src/network/ssh_config/`); this decides what
 * picking one puts in the form and what a name Cmdr can't connect yet says.
 */

import type { SshConfigHost } from '#lib/ipc/bindings.js'
import type { ComboboxItem } from '#lib/ui/Combobox.svelte'
import { tString } from '#lib/intl/messages.svelte.js'
import { hostWithPort, type ServerForm } from './server-form'

/** The rows of the address field's list. One Cmdr can't connect yet says why, and can't be picked. */
export function sshHostItems(hosts: readonly SshConfigHost[]): ComboboxItem[] {
  return hosts.map((host) => {
    const reason = sshHostProblem(host)
    return { value: host.alias, label: host.alias, description: reason, disabled: reason !== undefined }
  })
}

/** Why Cmdr can't connect this name yet, or `undefined` when it can. */
export function sshHostProblem(host: SshConfigHost): string | undefined {
  if (host.proxy === null) return undefined
  return host.proxy.kind === 'jump'
    ? tString('servers.sheet.sshHostThroughServer', { host: host.proxy.host })
    : tString('servers.sheet.sshHostThroughCommand')
}

/** The name an address spells exactly, as `ssh` would match it. */
export function sshHostNamed(hosts: readonly SshConfigHost[], address: string): SshConfigHost | undefined {
  const typed = address.trim()
  return hosts.find((host) => host.alias === typed)
}

/**
 * What picking a name fills in: the address with its port, the account, and the key file. All stay
 * editable, and the ssh-agent switch stays as the form has it.
 */
export function formPatchFromSshHost(host: SshConfigHost): Pick<ServerForm, 'address' | 'username' | 'keyFile'> {
  return {
    address: hostWithPort(host.host, host.port, 'sftp'),
    username: host.username,
    keyFile: host.keyFile ?? '',
  }
}
