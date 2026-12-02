// "Delete all Cmdr data" (Settings › Updates & privacy). The backend owns what gets deleted
// and how: `apps/desktop/src-tauri/src/data_wipe/CLAUDE.md`.

import { commands, type DataWipeError } from '#lib/ipc/bindings.js'
import { TypedFailure } from '#lib/ipc/typed-failure.js'
import { forwardIpc, unwrapIpc } from './ipc-types'

export type { DataWipeError, DataWipeSummary, WipeLeftover, WipeReport } from '#lib/ipc/bindings.js'

/** A wipe (or its summary) that didn't happen, still carrying the backend's typed reason. */
export class DataWipeFailure extends TypedFailure<DataWipeError> {
  constructor(failure: DataWipeError) {
    super(failure, `data wipe refused: ${failure.type}`)
    this.name = 'DataWipeFailure'
  }
}

/** The typed refusal behind a caught value, or `null` when it isn't one. */
export function asDataWipeError(error: unknown): DataWipeError | null {
  return error instanceof DataWipeFailure ? error.failure : null
}

function throwDataWipeError(error: DataWipeError): never {
  throw new DataWipeFailure(error)
}

export const getDataWipeSummary = unwrapIpc(() => commands.dataWipeSummary, throwDataWipeError)

export const deleteAllAppData = unwrapIpc(() => commands.deleteAllAppData, throwDataWipeError)

/**
 * Quit after a wipe, through the quit gate. `false` when a file operation started since and the
 * gate is asking about it instead.
 */
export const quitAfterDataWipe = forwardIpc(() => commands.quitAfterDataWipe)
