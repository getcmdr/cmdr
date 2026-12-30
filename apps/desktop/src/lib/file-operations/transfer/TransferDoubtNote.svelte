<script lang="ts" module>
    /** The line's id, for the dialog to be described by. */
    export const DOUBT_NOTE_ID = 'transfer-doubt'
</script>

<script lang="ts">
    /** Why a pasted move asks first (`TransferDialogPropsData.doubt`): Rust knows what's sure, this words it. */
    import type { MoveDoubt } from '#lib/tauri-commands/index.js'
    import type { MessageKey } from '#lib/intl/keys.gen.js'
    import { tString } from '#lib/intl/messages.svelte.js'

    const { doubt }: { doubt: MoveDoubt } = $props()

    const WHY: Record<MoveDoubt, MessageKey> = {
        earlierRun: 'fileOperations.transferDialog.doubt.earlierRun',
        notLatest: 'fileOperations.transferDialog.doubt.notLatest',
        alreadyMoved: 'fileOperations.transferDialog.doubt.alreadyMoved',
        lastMoveUnclear: 'fileOperations.transferDialog.doubt.lastMoveUnclear',
    }
</script>

<p id={DOUBT_NOTE_ID} class="doubt type-small">{tString(WHY[doubt])}</p>

<style>
    /* Lines up with the "From" row below it. */
    .doubt {
        margin: 0 var(--spacing-md);
        color: var(--color-warning-text);
    }
</style>
