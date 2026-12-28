<script lang="ts">
    /**
     * Persistent INFO notice: a share Cmdr tried to take over is staying on the
     * macOS kernel mount, so it works but at a fraction of the speed.
     *
     * The button runs the SAME flow the drive status menu's and the breadcrumb's
     * "Connect directly" items run (`connectDirectly`), which owns its own progress and
     * failure toasts. So the outcomes here are only about this notice: connected,
     * handed to the sign-in sheet, or gone (the share unmounted before the press)
     * means it has had its say and goes; still on the OS mount means the button is
     * worth pressing again once the server or the password is fixed, and
     * `connectDirectly` has already said why it didn't work.
     *
     * When this machine is what blocked the connection (`blockedServer`), the notice
     * says what to check. On macOS that's the Local Network permission, so it leads
     * with the button to it; the retry stays beside it, because the switch works at
     * once (ERR-XGS9X). Other OSes have no such permission: the sentence names the
     * firewall and the retry is the one button.
     *
     * When the server turned the dial away (`signIn`), the share needs an account, so
     * the sentence says so (a guest with no account yet, a saved password that didn't
     * work, or a saved account the share won't let in) and the button reads "Sign in".
     * It's still `connectDirectly`, which probes Finder's saved password and then
     * opens the sign-in sheet.
     *
     * Every notice with a button also offers "Don't show again for this share": it
     * switches the share's direct connection off through the same command the
     * switcher's row uses, and the backend's `smb-os-mount-notice-withdrawn` takes
     * the notice down (the bridge's job; dismissing here too is harmless).
     */
    import type { Snippet } from 'svelte'
    import Button from '#lib/ui/Button.svelte'
    import ToastActions from '#lib/ui/toast/ToastActions.svelte'
    import Trans from '#lib/intl/Trans.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { hasCapability } from '#lib/platform/index.js'
    import { dismissToast } from '#lib/ui/toast/index.js'
    import { getAppLogger } from '#lib/logging/logger.js'
    import { openLocalNetworkSettings, setSmbDirectConnectionEnabled } from '#lib/tauri-commands/index.js'
    import { connectDirectly } from './direct-connect'
    import {
        blockedAfterUpdateMessage,
        directConnectionUnavailableMessage,
        openLocalNetworkSettingsLabel,
        type StuckReason,
    } from './upgrade-messages'
    import type { MessageKey } from '#lib/intl/keys.gen.js'
    import type { CredentialsNeededReason } from '#lib/ipc/bindings.js'

    const log = getAppLogger('fileExplorer')

    interface Props {
        /** Dedup id of this toast; lets the notice retire itself once it's moot. */
        toastId: string
        /** The volume still on the kernel mount, handed straight to the upgrade flow. */
        volumeId: string
        /** The share's name, which is what the sentence names. */
        share: string
        /**
         * Whether pressing the button again could ever work. False when the
         * server says it has no such share: the same ask gets the same answer,
         * so the notice explains instead of offering a retry.
         */
        retryable: boolean
        /**
         * Why no retry is offered, when it's something other than the server
         * having no such share (the default sentence): a namespace on another
         * server nobody allowed signing in to, or a connection whose security
         * didn't check out.
         */
        stuckReason?: StuckReason
        /**
         * The server's friendly name, set when something on this Mac is what
         * blocked the connection (`blockedByThisMac`). The notice then says what
         * to switch and offers the way there, beside the retry for after.
         */
        blockedServer?: string
        /**
         * Set with `blockedServer` on the first launch after an update, when the
         * block is almost always macOS's Local Network permission still pinned to
         * the old binary (#1019): the sentence names the update as the cause.
         */
        blockedAfterUpdate?: boolean
        /**
         * Set when the server turned the dial away, so an account is what gets the
         * direct connection: which sentence (no account yet, a saved password that
         * didn't work, or a saved account the share won't let in), and a "Sign in" button.
         */
        signIn?: CredentialsNeededReason
    }

    const { toastId, volumeId, share, retryable, stuckReason, blockedServer, blockedAfterUpdate, signIn }: Props =
        $props()

    const SIGN_IN_MESSAGE: Record<CredentialsNeededReason, MessageKey> = {
        noCredential: 'fileExplorer.network.osMountFallback.signInNeeded',
        credentialRejected: 'fileExplorer.network.osMountFallback.savedPasswordRejected',
        accountNotPermitted: 'fileExplorer.network.osMountFallback.accountNotPermitted',
    }

    const STUCK_MESSAGE: Record<StuckReason, MessageKey> = {
        otherServerNotAllowed: 'fileExplorer.network.osMountFallback.otherServerNotAllowed',
        negotiationInvalid: 'fileExplorer.network.osMountFallback.negotiationInvalid',
        encryptionUnavailable: 'fileExplorer.network.osMountFallback.encryptionUnavailable',
        encryptionRequired: 'fileExplorer.network.osMountFallback.encryptionRequired',
    }

    // The way to the switch exists only where the OS has a Local Network permission (macOS).
    // Elsewhere the sentence names the firewall, and the retry is the one action.
    const offersLocalNetworkSettings = $derived(
        blockedServer !== undefined && hasCapability('localNetworkPermission'),
    )

    let connecting = $state(false)
    let stopping = $state(false)

    /**
     * Switches the share off Cmdr's direct connection, which is what "don't show again"
     * means: with the switch off, no auto path dials the share, so nothing falls back
     * and nothing announces. A share already gone has nothing to switch, so the notice
     * goes; a mount that didn't answer saved nothing, so it stays for another press.
     */
    async function stopOffering(): Promise<void> {
        if (stopping) return
        stopping = true
        try {
            const answer = await setSmbDirectConnectionEnabled(volumeId, false)
            if (answer === 'mountNotResponding') {
                log.info("The share's mount didn't answer, so its direct connection is still on: {share}", { share })
                return
            }
            dismissToast(toastId)
        } catch (e) {
            log.warn('Switching the direct connection off for {volumeId} broke down: {error}', {
                volumeId,
                error: e,
            })
        } finally {
            stopping = false
        }
    }

    async function retry(): Promise<void> {
        if (connecting) return
        connecting = true
        try {
            const outcome = await connectDirectly({ volumeId, shareName: share })
            if (outcome !== 'stillOnOsMount') dismissToast(toastId)
        } finally {
            connecting = false
        }
    }
</script>

{#snippet shareName(children: Snippet)}
    <strong>{@render children()}</strong>
{/snippet}

<div class="content">
    <span class="message">
        {#if blockedServer !== undefined && blockedAfterUpdate === true}
            {blockedAfterUpdateMessage(blockedServer)}
        {:else if blockedServer !== undefined}
            {directConnectionUnavailableMessage('blockedByThisMac', blockedServer)}
        {:else if retryable && signIn !== undefined}
            <Trans key={SIGN_IN_MESSAGE[signIn]} snippets={{ shareName }} params={{ share }} />
        {:else if retryable}
            <Trans key="fileExplorer.network.osMountFallback.message" snippets={{ shareName }} params={{ share }} />
        {:else if stuckReason !== undefined}
            <Trans key={STUCK_MESSAGE[stuckReason]} snippets={{ shareName }} params={{ share }} />
        {:else}
            <Trans
                key="fileExplorer.network.osMountFallback.shareNotOnServer"
                snippets={{ shareName }}
                params={{ share }}
            />
        {/if}
    </span>
    {#if retryable}
        <ToastActions>
            <Button variant="secondary" size="mini" disabled={stopping} onclick={() => void stopOffering()}>
                {tString('fileExplorer.network.osMountFallback.dontShowAgain')}
            </Button>
            {#if offersLocalNetworkSettings}
                <Button variant="primary" size="mini" onclick={() => void openLocalNetworkSettings()}>
                    {openLocalNetworkSettingsLabel()}
                </Button>
            {/if}
            <Button
                variant={offersLocalNetworkSettings ? 'secondary' : 'primary'}
                size="mini"
                disabled={connecting}
                onclick={() => void retry()}
            >
                {tString(
                    signIn !== undefined
                        ? 'fileExplorer.network.osMountFallback.signIn'
                        : 'fileExplorer.network.osMountFallback.retry',
                )}
            </Button>
        </ToastActions>
    {/if}
</div>

<style>
    .message {
        color: var(--color-text-primary);
        overflow-wrap: anywhere;
    }
</style>
