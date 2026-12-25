/**
 * A running operation's hold on the selection of the pane it started from: the names it took, so
 * files that come and go meanwhile can't change which rows are selected. The operation clears the
 * selection when it ends, unless a tool selected something else in the meantime.
 */

/**
 * What an operation finds when it ends: the names it held, `'all'`, `null` when it held the
 * selection and its names were never read, or `'released'` when the selection isn't the operation's
 * to clear or restore: a tool's took over, or the pane left the folder meanwhile, so what's selected
 * was selected since (#2284). A tab switch rebuilds the pane, whose new hold never held a thing.
 */
export type OperationHold = string[] | 'all' | 'released' | null

/** `invalidateWork`: drops row lookups still out, which would write the old selection back. */
export function createOperationHold({ invalidateWork }: { invalidateWork: () => void }) {
  let names = $state<string[] | 'all' | null>(null)
  let held = false

  return {
    /** The held names, or `null` when nothing is held (or they aren't read yet). */
    get names(): string[] | 'all' | null {
      return names
    },
    /** An operation starts. Its names follow by `fill`, once read. */
    begin(): void {
      held = true
    },
    fill(read: string[] | 'all' | null): void {
      if (held) names = read
    },
    /** A tool selects in the pane: from now on the selection is the tool's. */
    release(): void {
      held = false
      names = null
      invalidateWork()
    },
    /** The operation ended. */
    end(): OperationHold {
      const found = held ? names : 'released'
      held = false
      names = null
      invalidateWork()
      return found
    },
    /** The pane shows another listing, whose rows nothing holds. */
    drop(): void {
      held = false
      names = null
    },
  }
}
