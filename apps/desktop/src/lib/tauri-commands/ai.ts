// AI lifecycle event listeners and cloud AI consent commands.

import { commands, events, type CloudAiConsentStatus } from '#lib/ipc/bindings.js'
import { forwardIpc, listenEvent, listenVoidEvent, unwrapVoidIpc } from './ipc-types'

export type { CloudAiConsentStatus }

export const onAiDownloadProgress = listenEvent(() => events.aiDownloadProgress)

export const onAiStarting = listenVoidEvent(() => events.aiStarting)

export const onAiServerReady = listenVoidEvent(() => events.aiServerReady)

export const onAiVerifying = listenVoidEvent(() => events.aiVerifying)

export const onAiInstalling = listenVoidEvent(() => events.aiInstalling)

export const onAiInstallComplete = listenVoidEvent(() => events.aiInstallComplete)

export const onAiExtracting = listenVoidEvent(() => events.aiExtracting)

// ── Cloud AI consent ────────────────────────────────────────────────────────────
// The "Allow cloud AI" record lives in `main.db`, behind these commands. State and the held "no"
// live in `#lib/ai/cloud-consent.svelte.ts`.

export const cloudAiConsentStatus = forwardIpc(() => commands.cloudAiConsentStatus)

/**
 * ❌ Only the switch's own click may reach this, through `#lib/ai/cloud-consent.svelte.ts`,
 * whose accept only `AiCloudConsentToggle.svelte` imports (`cloud-consent-call-sites.test.ts`).
 */
export const acceptCloudAiConsent = unwrapVoidIpc(() => commands.acceptCloudAiConsent)

export const revokeCloudAiConsent = unwrapVoidIpc(() => commands.revokeCloudAiConsent)

export const cloudAiConsentRevokePendingChanged = forwardIpc(() => commands.cloudAiConsentRevokePendingChanged)

export const onCloudAiConsentChanged = listenVoidEvent(() => events.cloudAiConsentChanged)
