// "What's new" popup: changelog slice, security advisories, and dev simulate-update override.

import { commands } from '#lib/ipc/bindings.js'
import { forwardIpc } from './ipc-types'

export type { SecurityAdvisory, WhatsNewRelease, WhatsNewSection } from '#lib/ipc/bindings.js'

export const getWhatsNew = forwardIpc(() => commands.getWhatsNew)

export const whatsNewDevOverride = forwardIpc(() => commands.whatsNewDevOverride)

export const getSecurityAdvisories = forwardIpc(() => commands.getSecurityAdvisories)
