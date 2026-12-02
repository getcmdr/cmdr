/**
 * The Suggested ops dialog's backend surface.
 *
 * Reads only, plus the one decision the dialog can record by itself. Approving is a separate
 * path: it claims the group and hands it to the queue, so it lives with the executor bridge
 * rather than here.
 */

import { commands, events, type SuggestedOpLiveFact, type SuggestedOpsLiveFactsError } from '#lib/ipc/bindings.js'
import { throwSuggestedOpsError } from '#lib/suggested-ops/suggested-ops-failure.js'
import { listenEvent, unwrapIpc } from './ipc-types'

export const listSuggestedOps = unwrapIpc(() => commands.suggestedOpsList, throwSuggestedOpsError)

export const pageSuggestedOps = unwrapIpc(() => commands.suggestedOpsPage, throwSuggestedOpsError)

/** What one window of a group's ops is like on disk NOW, beside the creation snapshot the page
 *  carries. Per-file trouble is that file's `unknown`; a refusal means the source couldn't be asked
 *  at all (not connected, gone, no such group), which the dialog words once per group. */
export type SuggestedOpLiveFactsAnswer =
  | { kind: 'facts'; facts: SuggestedOpLiveFact[] }
  | { kind: 'refused'; reason: SuggestedOpsLiveFactsError }

export async function liveSuggestedOpFacts(
  groupId: number,
  offset: number,
  limit: number,
): Promise<SuggestedOpLiveFactsAnswer> {
  const res = await commands.suggestedOpsLiveFacts(groupId, offset, limit)
  return res.status === 'error' ? { kind: 'refused', reason: res.error } : { kind: 'facts', facts: res.data }
}

export const rejectSuggestedGroup = unwrapIpc(() => commands.suggestedOpsReject, throwSuggestedOpsError)

export const approveSuggestedGroup = unwrapIpc(() => commands.suggestedOpsApprove, throwSuggestedOpsError)

export const approveSuggestedServer = unwrapIpc(() => commands.suggestedOpsApproveServer, throwSuggestedOpsError)

export const onSuggestionsChanged = listenEvent(() => events.suggestionsChanged)

export type {
  ApprovalResultView,
  DestinationState,
  LiveFileState,
  OpSelection,
  SuggestionChange,
  SuggestionsChanged,
  NewNameState,
  RejectResultView,
  RunsAs,
  ServerApprovalResultView,
  SuggestedGroupView,
  SuggestedOpLiveFact,
  SuggestedOpPage,
  SuggestedOpsLiveFactsError,
  SuggestedOpView,
  SuggestedSweepView,
} from '#lib/ipc/bindings.js'
