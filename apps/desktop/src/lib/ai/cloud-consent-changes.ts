/**
 * What the notice by the Allow cloud AI switch says to someone whose earlier acceptance a new
 * version of the disclosure outdated. A `Record` over the backend's `CloudAiConsentChange`, so a
 * new kind of change fails the typecheck until it has words. Which version gets which one is
 * `change_since`'s call (`src-tauri/src/ai/cloud_consent.rs`), the only place that maps versions.
 *
 * ❗ The notice names exactly what's new for THAT person, and says nothing else is only if that's
 * true: `src-tauri/src/ai/DETAILS.md` § Cloud AI consent. Tone: `docs/style-guide.md` § Writing.
 */

import type { CloudAiConsentChange } from '#lib/ipc/bindings.js'
import type { MessageKey } from '#lib/intl/keys.gen.js'

export const CLOUD_CONSENT_CHANGES: Record<CloudAiConsentChange, { title: MessageKey; body: MessageKey }> = {
  documents: {
    title: 'ai.cloudConsent.changed.documents.title',
    body: 'ai.cloudConsent.changed.documents.body',
  },
  fileFactsAndDocuments: {
    title: 'ai.cloudConsent.changed.fileFacts.title',
    body: 'ai.cloudConsent.changed.fileFacts.body',
  },
  several: {
    title: 'ai.cloudConsent.changed.fileFacts.title',
    body: 'ai.cloudConsent.changed.several.body',
  },
}
