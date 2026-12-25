<script lang="ts">
    /**
     * One list the person built (saved servers, favorites, presets) with a change that didn't save (#1502): what changed, why as far as
     * the person can act on it, and "Try again", which writes the pending change once more. The look is the
     * recovery notice's (`StateRecoveryToastContent.svelte`).
     */
    import type { SavedList, UnsavedChange, UnsavedList, UnsavedReason } from '#lib/ipc/bindings.js'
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

    /** Which change the headline names; `name` is empty when there's no single one. */
    interface TitleParams extends Record<string, string> {
        change: UnsavedChange['kind']
        name: string
    }

    /**
     * The headline per list. A `Record` over `SavedList`, so a new list without one is a type
     * error, and each key stays a literal at its call site (`desktop-message-keys-unused`).
     */
    const titles: Record<SavedList, (params: TitleParams) => string> = {
        favorites: (params) => tString('stateRecovery.unsaved.favorites.headline', params),
        multi_rename_presets: (params) => tString('stateRecovery.unsaved.multiRenamePresets.headline', params),
        sync_presets: (params) => tString('stateRecovery.unsaved.syncPresets.headline', params),
        s3_places: (params) => tString('stateRecovery.unsaved.s3Places.headline', params),
        nfs_places: (params) => tString('stateRecovery.unsaved.nfsPlaces.headline', params),
        sftp_servers: (params) => tString('stateRecovery.unsaved.sftpServers.headline', params),
        webdav_servers: (params) => tString('stateRecovery.unsaved.webdavServers.headline', params),
        smb_shares: (params) => tString('stateRecovery.unsaved.smbShares.headline', params),
        smb_servers: (params) => tString('stateRecovery.unsaved.smbServers.headline', params),
        sftp_host_keys: (params) => tString('stateRecovery.unsaved.sftpHostKeys.headline', params),
        smb_link_consents: (params) => tString('stateRecovery.unsaved.smbLinkConsents.headline', params),
        webdav_certificates: (params) => tString('stateRecovery.unsaved.webdavCertificates.headline', params),
    }

    const bodies: Record<UnsavedReason, () => string> = {
        blocked: () => tString('stateRecovery.unsaved.blocked'),
        disk_full: () => tString('stateRecovery.unsaved.diskFull'),
        not_loaded: () => tString('stateRecovery.unsaved.notLoaded'),
        other: () => tString('stateRecovery.unsaved.other'),
    }

    /** What a "Try again" that still didn't land answered, for the change it was about. */
    let retried = $state<{ serial: number; reason: UnsavedReason } | null>(null)
    const currentReason = $derived(retried?.serial === unsaved.serial ? retried.reason : unsaved.reason)
    let retrying = $state(false)

    const title = $derived(
        titles[unsaved.list]({
            change: unsaved.change.kind,
            name: unsaved.change.kind === 'other' ? '' : unsaved.change.name,
        }),
    )
    const body = $derived(bodies[currentReason]())
    /** A file that didn't load this session refuses every write until a later read, so a retry can't help. */
    const canRetry = $derived(currentReason !== 'not_loaded')

    async function tryAgain(): Promise<void> {
        const { serial } = unsaved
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
                    retried = { serial, reason: result.reason }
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
