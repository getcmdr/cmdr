<script lang="ts">
    /**
     * One list the person built (saved servers, favorites, presets) whose save didn't land (#1502): which list, why as far as the person
     * can act on it, and "Try again", which writes the pending change once more. The look is the
     * recovery notice's (`StateRecoveryToastContent.svelte`).
     */
    import type { SavedList, UnsavedList, UnsavedReason } from '#lib/ipc/bindings.js'
    import Button from '#lib/ui/Button.svelte'
    import ToastActions from '#lib/ui/toast/ToastActions.svelte'
    import { addToast, dismissToast } from '#lib/ui/toast/index.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { getAppLogger } from '#lib/logging/logger.js'
    import { retryUnsavedList } from '#lib/tauri-commands/index.js'

    interface Props {
        /** Dedup id of this toast, one per list. */
        toastId: string
        unsaved: UnsavedList
    }

    const { toastId, unsaved }: Props = $props()

    const log = getAppLogger('stateRecovery')

    /**
     * The headline per list. A `Record` over `SavedList`, so a new list without one is a type
     * error, and each key stays a literal at its call site (`desktop-message-keys-unused`).
     */
    const titles: Record<SavedList, () => string> = {
        favorites: () => tString('stateRecovery.unsaved.favorites.title'),
        multi_rename_presets: () => tString('stateRecovery.unsaved.multiRenamePresets.title'),
        sync_presets: () => tString('stateRecovery.unsaved.syncPresets.title'),
        s3_places: () => tString('stateRecovery.unsaved.s3Places.title'),
        nfs_places: () => tString('stateRecovery.unsaved.nfsPlaces.title'),
        sftp_servers: () => tString('stateRecovery.unsaved.sftpServers.title'),
        webdav_servers: () => tString('stateRecovery.unsaved.webdavServers.title'),
        smb_shares: () => tString('stateRecovery.unsaved.smbShares.title'),
        smb_servers: () => tString('stateRecovery.unsaved.smbServers.title'),
        sftp_host_keys: () => tString('stateRecovery.unsaved.sftpHostKeys.title'),
        smb_link_consents: () => tString('stateRecovery.unsaved.smbLinkConsents.title'),
        webdav_certificates: () => tString('stateRecovery.unsaved.webdavCertificates.title'),
    }

    const bodies: Record<UnsavedReason, () => string> = {
        blocked: () => tString('stateRecovery.unsaved.blocked'),
        disk_full: () => tString('stateRecovery.unsaved.diskFull'),
        not_loaded: () => tString('stateRecovery.unsaved.notLoaded'),
        other: () => tString('stateRecovery.unsaved.other'),
    }

    /** The latest reason: a "Try again" that still doesn't land may answer a new one. */
    let reason = $state<UnsavedReason | null>(null)
    const currentReason = $derived(reason ?? unsaved.reason)
    let retrying = $state(false)

    const title = $derived(titles[unsaved.list]())
    const body = $derived(bodies[currentReason]())
    /** A file that didn't load this session refuses every write until a later read, so a retry can't help. */
    const canRetry = $derived(currentReason !== 'not_loaded')

    async function tryAgain(): Promise<void> {
        retrying = true
        try {
            const result = await retryUnsavedList(unsaved.list)
            switch (result.kind) {
                case 'saved':
                    dismissToast(toastId)
                    addToast(tString('stateRecovery.unsaved.savedNow'), { level: 'info' })
                    return
                case 'nothing_pending':
                    // A later save of the list already landed this change.
                    dismissToast(toastId)
                    return
                case 'unsaved':
                    reason = result.reason
                    return
            }
        } catch (error) {
            // The toast stays up, so the button is still there to try again.
            log.warn("Couldn't retry saving the {list} list: {error}", { list: unsaved.list, error })
        } finally {
            retrying = false
        }
    }
</script>

<div class="notice">
    <span class="type-small-heading">{title}</span>
    <span class="notice-detail">{body}</span>
    <ToastActions>
        <Button
            variant="secondary"
            size="mini"
            onclick={() => {
                dismissToast(toastId)
            }}>{tString('stateRecovery.dismiss')}</Button
        >
        {#if canRetry}
            <Button variant="primary" size="mini" disabled={retrying} onclick={() => void tryAgain()}>
                {tString('stateRecovery.unsaved.tryAgain')}
            </Button>
        {/if}
    </ToastActions>
</div>
