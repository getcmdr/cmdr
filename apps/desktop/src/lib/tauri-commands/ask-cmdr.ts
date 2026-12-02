// Ask Cmdr: the read-only chat rail's IPC surface.
//
// Thin wrappers over the typed `commands.*` bindings, plus `onAskCmdrTurn`, the subscription
// every turn's progress arrives on. Nothing here is hand-mirrored and nothing rides raw
// `invoke`: the stream is a specta event keyed by conversation, so a reload re-subscribes and
// drift between the Rust enum and this file is a compile error rather than a silent bug.

import {
  commands,
  events,
  type AgentErrorKindView,
  type AttachmentRef,
  type BulkRenameError,
  type EvidenceCoverage,
  type EvidenceSource,
  type ManagedAiRefusal,
  type RenameProposalRowSnapshot,
  type StopReasonView,
  type UsageView,
  type AskCmdrToolResultError,
  type ToolResultDetailView,
} from '#lib/ipc/bindings.js'
import { TypedFailure } from '#lib/ipc/typed-failure.js'
import { forwardIpc, listenEvent, unwrapIpc, unwrapVoidIpc } from './ipc-types'

/** Why a rename review couldn't be checked, edited, or applied. The review words each variant. */
export class BulkRenameFailure extends TypedFailure<BulkRenameError> {
  constructor(failure: BulkRenameError) {
    super(failure, `bulk rename refused: ${failure.type}`)
    this.name = 'BulkRenameFailure'
  }
}

function throwBulkRenameError(error: BulkRenameError): never {
  throw new BulkRenameFailure(error)
}

export type {
  BulkRenameCheckProgress,
  BulkRenameError,
  RenameStartError,
  LegacyAskCmdrOptIn,
  WakeReadinessView,
  AskCmdrStreamEvent,
  AskCmdrTurn,
  ConversationRow,
  ConversationDetailView,
  ConversationSearchHit,
  SnippetPart,
  WakePlace,
  MessageView,
  MessageBlock,
  AttachmentRef,
  AttachmentKindView,
  ConversationCost,
  CostSummary,
  ModelWindowView,
  NextCallPricing,
  ProviderReadiness,
  SlotStatus,
  RenameEvidence,
  /** One folder a wake's digest named outright, with its four counts. Numbers and a path
   * only: every word around them is the rail's, so ten locales can say it their own way. */
  WakeDigestFolderView,
  /** The folders a wake's digest had no room to name, summarized under a shared ancestor. */
  WakeDigestRollupView,
  /** One proposal group the user answered: the verb, the count, and what became of it.
   * Numbers and the group's own display text only, so the rail owns every word around them. */
  ProposalDecision,
} from '#lib/ipc/bindings.js'

/** Why an assistant turn ended, on the wire (the generated `StopReasonView`). */
export type StopReason = StopReasonView

/** Per-turn token usage (the generated `UsageView`). */
export type AskCmdrUsage = UsageView

/** The typed reasons a turn ends without an answer (the generated `AgentErrorKindView`). */
export type AskCmdrErrorKind = AgentErrorKindView

/**
 * Where a proposed rename name came from (the generated `EvidenceSource`, under the name the
 * rail uses). The two image sources are the only ones claiming the file's contents were read,
 * and the backend refuses a plan that claims them without `image_facts` having delivered that
 * content; `userEdited` means the user typed the name themselves, and only the backend's revise
 * path can set it.
 */
export type RenameEvidenceSource = EvidenceSource

/**
 * How much of the text Cmdr read in an image the quote behind a name actually covers (the
 * generated `EvidenceCoverage`). Present on `imageText` rows only.
 *
 * Backend-derived from the delivery the evidence check matched against, never model-authored
 * and never an input, so the review row can show that a 7-character hit inside 3,140
 * characters is thin. Every count is in characters of the delivered text. The three text
 * fields are OCR output: render them as plain text, never `{@html}`.
 */
export type RenameEvidenceCoverage = EvidenceCoverage

/** One review row as the backend owns it (the generated `RenameProposalRowSnapshot`). */
export type RenameProposalRow = RenameProposalRowSnapshot

/** What a send answered: the thread it landed in, or why it never started. */
export type AskCmdrSendOutcome =
  /** `run` is the turn's, which every event of it carries (`AskCmdrTurn.run`). */
  | { accepted: true; conversationId: number; run: number }
  /** Decided before the turn existed (Ask Cmdr off, cloud AI not allowed, no slot, a window
   * too small), so it can't arrive as a stream event — some of these happen before there IS a
   * thread to key one on. */
  | { accepted: false; kind: AskCmdrErrorKind; detail: string | null; managed: ManagedAiRefusal | null }

/**
 * Send one message. `conversationId` is `null` to start a fresh thread; the resolved id comes
 * back here, and the answer streams over [`onAskCmdrTurn`] keyed on it. Cancel via
 * [`cancelAskCmdr`] once the id is known.
 *
 * `deniedNames` are destination names the user turned down in this thread's last rename review.
 * They ride the turn envelope so the next batch doesn't re-propose a style the user rejected.
 * Names only, never a reason: a model-authored "why" would come back as a rationalization.
 */
export async function sendAskCmdrMessage(
  conversationId: number | null,
  text: string,
  attachments: AttachmentRef[],
  deniedNames: string[],
): Promise<AskCmdrSendOutcome> {
  const res = await commands.askCmdrSendMessage(conversationId, text, attachments, deniedNames)
  if (res.status === 'error') {
    return { accepted: false, kind: res.error.kind, detail: res.error.detail, managed: res.error.managed }
  }
  return { accepted: true, conversationId: res.data.conversationId, run: res.data.run }
}

/** ⚠️ It reaches EVERY window. Subscribe from the main window only. */
export const onAskCmdrTurn = listenEvent(() => events.askCmdrTurn)

export const cancelAskCmdr = forwardIpc(() => commands.askCmdrCancel)

export const keepGoingAskCmdr = forwardIpc(() => commands.askCmdrKeepGoing)

export const preflightBulkRename = unwrapIpc(() => commands.preflightBulkRename, throwBulkRenameError)

export const reviseBulkRenameRow = unwrapIpc(() => commands.reviseBulkRenameRow, throwBulkRenameError)

export const applyBulkRename = unwrapIpc(() => commands.applyBulkRename, throwBulkRenameError)

export const cancelBulkRenameCheck = forwardIpc(() => commands.cancelBulkRenameCheck)

export const onBulkRenameCheckProgress = listenEvent(() => events.bulkRenameCheckProgress)

export const cancelBulkRenameProposal = forwardIpc(() => commands.cancelBulkRenameProposal)

export const recordAskCmdrSlotChange = unwrapIpc(() => commands.askCmdrRecordSlotChange)

export const getAskCmdrConversation = unwrapIpc(() => commands.askCmdrGetConversation)

/** What one tool line's call returned: the preview and the raw result for Copy, or why there's
 * nothing to show. */
export type AskCmdrToolResult =
  | { found: true; detail: ToolResultDetailView }
  | { found: false; reason: AskCmdrToolResultError }

/**
 * ❌ Never log the result: it can hold file text and photo locations.
 */
export async function askCmdrToolResult(
  conversationId: number,
  messageId: number,
  callId: string,
  occurrence: number,
): Promise<AskCmdrToolResult> {
  const res = await commands.askCmdrToolResult(conversationId, messageId, callId, occurrence)
  return res.status === 'ok' ? { found: true, detail: res.data } : { found: false, reason: res.error }
}

export const listAskCmdrConversations = unwrapIpc(() => commands.askCmdrListConversations)

export const searchAskCmdrConversations = unwrapIpc(() => commands.askCmdrSearchConversations)

export const renameAskCmdrConversation = unwrapVoidIpc(() => commands.askCmdrRenameConversation)

export const archiveAskCmdrConversation = unwrapVoidIpc(() => commands.askCmdrArchiveConversation)

/** Only for local-volume drags; virtual-volume paths mis-resolve and aren't supported. */
export const resolveAskCmdrAttachments = forwardIpc(() => commands.askCmdrResolveAttachments)

export const askCmdrLegacyOptIn = forwardIpc(() => commands.askCmdrLegacyOptIn)

export const askCmdrConversationCost = unwrapIpc(() => commands.askCmdrConversationCost)

export const askCmdrCostSummary = unwrapIpc(() => commands.askCmdrCostSummary)

export const askCmdrModelWindow = forwardIpc(() => commands.askCmdrModelWindow)

export const askCmdrSlotStatus = forwardIpc(() => commands.askCmdrSlotStatus)

export const askCmdrMemoryFolder = unwrapIpc(() => commands.askCmdrMemoryFolder)

export const askCmdrForgetMemory = unwrapIpc(() => commands.askCmdrForgetMemory)

/** ⚠️ A SEED for the status corner; {@link onAgentWakeStatus} announces every move. */
export const agentWakeStatus = forwardIpc(() => commands.agentWakeStatus)

/** ⚠️ It reaches EVERY window. Subscribe from the main window only. */
export const onAgentWakeStatus = listenEvent(() => events.agentWakeStatus)

/** ⚠️ One-shot, NOT seeded, reaches EVERY window. Subscribe from the main window only. */
export const onAgentWakeStaged = listenEvent(() => events.agentWakeStaged)
