<script lang="ts">
    /**
     * The delete dialog's note for an S3 bucket that keeps versions: the deleted
     * bytes stay stored, and billed, as older versions.
     *
     * Asks the backend once at mount and renders when the answer is in, so it
     * never holds the dialog up. Every other answer (versioning off, not S3, a
     * refusal, a thrown IPC) renders nothing. The backend asks S3 once per bucket
     * per connection. `DETAILS.md` § "S3 buckets that keep versions".
     */
    import { getS3BucketVersioning, type S3BucketVersioning } from '#lib/tauri-commands/index.js'
    import { getAppLogger } from '#lib/logging/logger.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import Icon from '#lib/ui/Icon.svelte'
    import { bucketVersionsNoteKey } from './delete-dialog-utils'

    interface Props {
        sourceVolumeId: string
        /** Any one path being deleted: a delete stays within one folder, so one bucket. */
        samplePath: string | undefined
    }

    const { sourceVolumeId, samplePath }: Props = $props()

    const log = getAppLogger('deleteDialog')

    let versioning = $state<S3BucketVersioning | null>(null)
    const noteKey = $derived(bucketVersionsNoteKey(versioning))

    $effect(() => {
        const volumeId = sourceVolumeId
        const path = samplePath
        versioning = null
        if (path === undefined) return
        let stale = false
        // Through `then`, so even a synchronous throw lands in the quiet path.
        Promise.resolve()
            .then(() => getS3BucketVersioning(volumeId, path))
            .then((answer) => {
                if (!stale) versioning = answer
            })
            .catch((error: unknown) => {
                log.debug('No bucket versioning answer for {volumeId}: {error}', { volumeId, error })
            })
        return () => {
            stale = true
        }
    })
</script>

{#if noteKey}
    <p class="s3-versions-note" role="status" data-test="delete-s3-versions-note">
        <span class="s3-versions-icon" aria-hidden="true"><Icon name="history" size={14} /></span>
        <span>{tString(noteKey)}</span>
    </p>
{/if}

<style>
    .s3-versions-note {
        display: flex;
        align-items: flex-start;
        gap: var(--spacing-sm);
        margin: 0;
        font-size: var(--font-size-sm);
        color: var(--color-text-secondary);
    }

    .s3-versions-icon {
        flex-shrink: 0;
        margin-top: 1px;
        color: var(--color-warning);
    }
</style>
