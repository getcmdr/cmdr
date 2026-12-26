<script lang="ts">
    /**
     * The new-folder / new-file dialogs' notice while a slow volume is still
     * creating the entry (`create-submission.svelte.ts`, phase `stillCreating`).
     * `role="status"` announces it without taking focus from the name field. Its
     * "Taking long? Send a report" link reports the wait, measured from OK.
     *
     * While the volume is GONE rather than slow (`waitingFor`, from the
     * backend's own progress: `create-wait.svelte.ts`), it says what it's
     * waiting for and that Cancel stops it, and offers no report: a share that
     * dropped is no Cmdr slowness.
     */
    import Spinner from '#lib/ui/Spinner.svelte'
    import ReportOffer from '#lib/error-reporter/ReportOffer.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'

    interface Props {
        /** The name being created. */
        name: string
        kind: 'folder' | 'file'
        /** When OK was pressed, in `Date.now()` time. */
        since: number
        /** The volume the create is waiting to come back, or `null` while it's only slow. */
        waitingFor: string | null
        /** Its share is back only once the person opens it again. */
        openByHand?: boolean
    }

    const { name, kind, since, waitingFor, openByHand = false }: Props = $props()
</script>

<div class="still-creating type-caption">
    <Spinner size="sm" />
    <div class="text">
        {#if waitingFor !== null}
            <p class="message" role="status">
                {tString(
                    openByHand ? 'fileOperations.newEntry.openShareAgain' : 'fileOperations.newEntry.waitingForVolume',
                    { volume: waitingFor, name },
                )}
            </p>
        {:else}
            <p class="message" role="status">{tString('fileOperations.newEntry.stillCreating', { name })}</p>
            <ReportOffer
                incident={{ kind: 'slow', operation: kind === 'folder' ? 'create_folder' : 'create_file', since, waitingOn: null }}
            />
        {/if}
    </div>
</div>

<style>
    .still-creating {
        display: flex;
        align-items: flex-start;
        gap: var(--spacing-sm);
        margin: 0 0 var(--spacing-lg);
    }

    .message {
        margin: 0 0 var(--spacing-xs);
    }
</style>
