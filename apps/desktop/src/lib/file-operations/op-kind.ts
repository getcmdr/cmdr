/**
 * The `OpKind` behind the two other names an operation travels under.
 *
 * `OpKind` is the operation log's vocabulary — the one every decision about what
 * an operation DID or what undoing it will do is taken in
 * (`reversal-wording.ts`). Two other spellings reach the UI: the registry
 * snapshot's `WriteOperationType` (snake_case, straight off the wire) and the
 * progress dialog's `TransferOperationType` (the dialog's own set, which splits
 * a compress out of the archive edits it runs as).
 *
 * Both maps are `Record`s over the full source type, so a new operation type is
 * a compile error here rather than a `default` arm quietly wording it as a copy.
 */

import type { OpKind, WriteOperationPhase, WriteOperationType } from '#lib/ipc/bindings.js'
import type { TransferOperationType } from '#lib/file-explorer/types.js'

/** Wire type → `OpKind`. A pure spelling change: the two enums have the same arms. */
const WIRE_TO_OP_KIND: Record<WriteOperationType, OpKind> = {
  copy: 'copy',
  move: 'move',
  delete: 'delete',
  trash: 'trash',
  rename: 'rename',
  create_folder: 'createFolder',
  create_file: 'createFile',
  archive_edit: 'archiveEdit',
  compress: 'archiveEdit',
  tag: 'tag',
  attributes: 'attributes',
  // A synchronize run journals no row of its own: its parts are ordinary copies, trashes, and
  // set-asides (`crates/cmdr-operations/DETAILS.md` § "Synchronize"), so `OpKind` has no
  // arm for it. `copy` is the nearest spelling for the one question asked of the RUN (how its
  // progress counts, like a copy's); its reversal is never asked, because its
  // `rollbackSupport` is `synchronize`, which `liveRollbackBlock` refuses first.
  sync: 'copy',
}

/**
 * Dialog type → `OpKind`. `compress` folds into `archiveEdit`: a compress runs
 * as an archive edit and is journaled as one, and the split exists only so the
 * dialog can say "Compressing" instead of "Copying".
 */
const TRANSFER_TO_OP_KIND: Record<TransferOperationType, OpKind> = {
  copy: 'copy',
  move: 'move',
  delete: 'delete',
  trash: 'trash',
  archive_edit: 'archiveEdit',
  compress: 'archiveEdit',
  sync: 'copy', // see `WIRE_TO_OP_KIND.sync`
  attributes: 'attributes',
  tag: 'tag',
}

/** The `OpKind` a registry snapshot's `operationType` names. */
export function opKindForWireType(type: WriteOperationType): OpKind {
  return WIRE_TO_OP_KIND[type]
}

/** The `OpKind` a progress dialog's `operationType` names. */
export function opKindForTransferType(type: TransferOperationType): OpKind {
  return TRANSFER_TO_OP_KIND[type]
}

/**
 * Whether an operation is on the last stage of a move that copies first: every file has landed, and
 * the originals are going, one picked item at a time. A move into a zip is an archive edit, and the
 * only one that ever deletes; a delete and an undo wear the same phase under other kinds.
 */
export function isRemovingOriginals(kind: OpKind, phase: WriteOperationPhase | null): boolean {
  return (kind === 'move' || kind === 'archiveEdit') && phase === 'deleting'
}
