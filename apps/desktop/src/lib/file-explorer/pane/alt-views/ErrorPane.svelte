<script lang="ts">
    import { onDestroy, tick } from 'svelte'
    import Icon from '#lib/ui/Icon.svelte'
    import type { FriendlyError } from '../../types'
    import type { NfsMountSource } from '#lib/ipc/bindings.js'
    import { openPrivacySettings } from '#lib/tauri-commands/index.js'
    import { hasCapability } from '#lib/platform/index.js'
    import { eventMatchesCommand } from '#lib/shortcuts/shortcut-dispatch.js'
    import { claimKey } from '#lib/shortcuts/claim-key.js'
    import type { CommandId } from '#lib/commands/index.js'
    import Button from '#lib/ui/Button.svelte'
    import ShortcutChip from '#lib/ui/ShortcutChip.svelte'
    import { renderErrorMarkdown } from './error-pane-utils'
    import { handleMarkdownLinkClick } from '#lib/ui/markdown-link-click.js'
    import { systemStrings } from '#lib/system-strings.svelte.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { getAppLogger } from '#lib/logging/logger.js'
    import { offersErrorReport } from '#lib/error-messages/listing-error.js'
    import ReportOffer from '#lib/error-reporter/ReportOffer.svelte'
    import { openSettingsToSmbEncryption } from '../../network/smb-encryption-setting'
    import { askToSignInToList } from '../../network/share-list-sign-in'
    import CopyBox from '#lib/ui/CopyBox.svelte'

    const log = getAppLogger('errorPane')

    /** The permission-denied CTA. A System Settings that didn't open leaves the button in place to try again. */
    async function openFullDiskAccessPane() {
        try {
            await openPrivacySettings()
        } catch (error) {
            log.warn("Couldn't open System Settings from the error pane: {error}", { error })
        }
    }

    interface Props {
        friendly: FriendlyError
        folderPath: string
        /**
         * What to SHOW for the place, when that isn't `folderPath`: a server's share list
         * names its server as the path bar does, ❌ never the path's host key.
         */
        folderLabel?: string
        onRetry?: () => void
        /**
         * Whether this pane's tab has somewhere to go back to. False on a first-paint
         * error (history isn't persisted across sessions, and a fresh tab seeds a
         * single entry), where `nav.back` would be a silent no-op — so the button is
         * hidden rather than shown dead. "Go to home folder" is the always-available
         * way out and renders regardless.
         */
        canGoBack?: boolean
        onGoBack?: () => void
        /**
         * Whether the folder that failed has a way up: a folder above it, or where `..` leads
         * out of a server's top folder (a refused bucket's account, the Servers list). Its `..`
         * row is gone with the listing, so this button is the one in its place.
         */
        canGoUp?: boolean
        onGoUp?: () => void
        onGoHome?: () => void
        /**
         * Hands the disk image or installer package that couldn't be read to its own app, which can ask for a
         * password or install it. Absent for every other place.
         */
        onOpenInApp?: () => void
        /** Asks the person about the sign-in `friendly.linkConsent` names. */
        onReviewLinkConsent?: () => void
        /**
         * An NFS server refusing this Mac's mount (`friendly.nfsRefusal`): the Servers list, and the
         * add sheet on the server the mount table named (`null`: it named none).
         */
        onConnectThroughServers?: (server: NfsMountSource | null) => void
        /** Whether this pane is the focused one, gating the ⌘D key handler. */
        isFocused?: boolean
    }

    const {
        friendly,
        folderPath,
        folderLabel,
        onRetry,
        canGoBack = false,
        onGoBack,
        canGoUp = false,
        onGoUp,
        onGoHome,
        onOpenInApp,
        onReviewLinkConsent,
        onConnectThroughServers,
        isFocused = false,
    }: Props = $props()

    let detailsOpen = $state(false)
    const isUnreadableArchive = $derived(
        ['diskImage', 'archiveUnreadable', 'archiveTooLarge'].includes(friendly.listingReason ?? ''),
    )
    let detailsElement: HTMLDetailsElement | undefined = $state()
    /** The scroller: the whole screen, when it's taller than its pane. */
    let paneElement: HTMLDivElement | undefined = $state()
    /** One arrow press: about two lines of text. */
    const LINE_PX = 40

    // Retry tracking (resets when component is destroyed/recreated on navigation)
    let retryCount = $state(0)
    let retryTimestamps = $state<number[]>([])
    let now = $state(Date.now())

    // Update `now` every 5 seconds for relative time display
    const intervalId = setInterval(() => {
        now = Date.now()
    }, 5000)

    onDestroy(() => { clearInterval(intervalId); })

    /**
     * ⌘D belongs to the error screen for as long as one is showing. The listener is
     * CAPTURE-phase on `document`, so it runs ahead of both the explorer container's
     * keydown handler and the document-level command dispatcher: the screen's
     * "Technical details ⌘D" hint stays true even when the user has bound ⌘D to
     * another command. That's also why `errorPane.toggleTechnicalDetails` is a
     * fixed-key command — rebinding it here would be a no-op illusion.
     *
     * Gated on `isFocused` so two simultaneous error panes don't both toggle.
     */
    $effect(() => {
        if (!isFocused) return

        function handleDetailsKey(e: KeyboardEvent) {
            if (!eventMatchesCommand(e, 'errorPane.toggleTechnicalDetails')) return
            claimKey(e)
            detailsOpen = !detailsOpen
        }

        document.addEventListener('keydown', handleDetailsKey, true)
        return () => { document.removeEventListener('keydown', handleDetailsKey, true) }
    })

    /** Opened from the keyboard, the details can be below the fold: the screen scrolls when it's taller than its pane. */
    $effect(() => {
        if (detailsOpen) detailsElement?.scrollIntoView({ block: 'nearest' })
    })

    /**
     * Scrolls on the keys that move the cursor in a list, which this screen has none of. By
     * command, so a rebound key keeps its new meaning, and ⌘↑ still goes up a folder.
     */
    export function handleKeyDown(e: KeyboardEvent): boolean {
        if (!paneElement) return false
        const { scrollTop, scrollHeight, clientHeight } = paneElement
        // A page keeps a line of the last one in sight.
        const page = Math.max(LINE_PX, clientHeight - LINE_PX)
        const goals: [CommandId, number][] = [
            ['nav.up', scrollTop - LINE_PX],
            ['nav.down', scrollTop + LINE_PX],
            ['nav.pageUp', scrollTop - page],
            ['nav.pageDown', scrollTop + page],
            ['nav.home', 0],
            ['nav.end', scrollHeight],
        ]
        const goal = goals.find(([commandId]) => eventMatchesCommand(e, commandId))?.[1]
        if (goal === undefined) return false
        // ❗ Claimed: left to bubble, the command sends the key back here for a second page.
        claimKey(e)
        paneElement.scrollTop = Math.max(0, Math.min(goal, scrollHeight - clientHeight))
        return true
    }

    function handleRetry() {
        retryCount += 1
        retryTimestamps = [...retryTimestamps, Date.now()]
        now = Date.now()
        onRetry?.()
    }

    function formatRelativeTime(timestampMs: number, currentMs: number): string {
        const seconds = Math.round((currentMs - timestampMs) / 1000)
        if (seconds < 5) return tString('fileExplorer.errorPane.aMomentAgo')
        if (seconds < 60) return tString('fileExplorer.errorPane.secondsAgo', { seconds })
        const minutes = Math.round(seconds / 60)
        if (minutes < 60) return tString('fileExplorer.errorPane.minutesAgo', { minutes })
        const hours = Math.round(minutes / 60)
        return tString('fileExplorer.errorPane.hoursAgo', { hours })
    }

    const isPermissionDenied = $derived(friendly.actionKind === 'open_privacy_settings')
    const offersSmbEncryptionSetting = $derived(friendly.actionKind === 'open_smb_encryption_setting')
    /**
     * A server's share list that wants an account: a normal step, not a failure. Its Sign in
     * is the one share-list sheet, and the screen is no assertive alert, since that sheet
     * opens over it on its own (`share-list-pane.svelte.ts`) and VoiceOver would read both.
     */
    const offersSignIn = $derived(friendly.actionKind === 'sign_in_to_server')
    /** The command a missing share-listing tool installs with, for the copy box. */
    const installCommand = $derived(
        friendly.shareListRefusal?.type === 'missing_dependency' ? friendly.shareListRefusal.installCommand : null,
    )

    let ctaRow: HTMLDivElement | undefined = $state()

    /**
     * Puts keyboard focus on Sign in, where a cancelled share-list sign-in leaves the pane
     * (`share-list-pane.svelte.ts`): Enter asks again, ⌘[ goes back. Waits a tick so the
     * sheet that just closed has unmounted. The action row is pane chrome, so the sheet's own
     * focus restore and the explorer's focus guard both leave it there. False when this
     * screen offers no Sign in.
     */
    export async function focusSignIn(): Promise<boolean> {
        await tick()
        // Sign in leads the action row whenever it's offered.
        const signInButton = offersSignIn ? ctaRow?.querySelector('button') : null
        if (!signInButton) return false
        signInButton.focus()
        return true
    }

    /**
     * The sheet, for the server this share list names; a listing that landed (or failed anew)
     * re-lists, and a cancel lands back on Sign in (the sheet took focus into its fields as it
     * opened, so its own restore has nowhere to go back to).
     */
    async function signIn() {
        const refusal = friendly.shareListRefusal ?? { type: 'auth_required', message: '' }
        const outcome = await askToSignInToList(folderPath, refusal)
        if (outcome?.kind === 'cancelled') void focusSignIn()
        else if (outcome) onRetry?.()
    }

    // `retryHint` alone decides this: it IS the backend's "retrying might help"
    // signal, and it's deliberately set on Serious errnos (`friendly_error/errno.rs`'s
    // `serious` helper) and on the NeedsAction `emptyRootICloud` (which promises a
    // Try again so the user can re-list after granting access). Don't re-add a
    // `category === 'transient'` condition — it silently swallowed six reasons'
    // buttons, `emptyRootICloud`'s included.
    const showRetryButton = $derived(friendly.retryHint)

    /** What "Send error report…" reports: the typed reason, and the title this screen shows. */
    const reportIncident = $derived({
        kind: 'listingFailed' as const,
        reason: friendly.listingReason ?? null,
        title: friendly.title,
    })

    const retryInfo = $derived.by(() => {
        if (retryTimestamps.length === 0) return null
        const first = retryTimestamps[0]
        const last = retryTimestamps[retryTimestamps.length - 1]
        return {
            count: retryCount,
            firstAgo: formatRelativeTime(first, now),
            lastAgo: retryCount > 1 ? formatRelativeTime(last, now) : null,
        }
    })
</script>

<div class="error-pane" bind:this={paneElement} role={offersSignIn ? undefined : 'alert'} aria-live={offersSignIn ? undefined : 'assertive'}>
    <div class="content">
        <h2 class="title">
            {#if friendly.category === 'serious'}
                <span class="title-icon icon-error"><Icon name="circle-alert" size={20} aria-hidden="true" /></span>
            {:else if friendly.category === 'transient'}
                <span class="title-icon icon-warning"><Icon name="triangle-alert" size={20} aria-hidden="true" /></span>
            {/if}
            {friendly.title}
        </h2>
        <p class="folder-path">{folderLabel ?? folderPath}</p>

        <!-- Click delegate for anchor tags inside rendered markdown. Each link is focusable, and its Enter bubbles here as a click. -->
        <!-- svelte-ignore a11y_no_static_element_interactions, a11y_click_events_have_key_events -->
        <div class="explanation" onclick={handleMarkdownLinkClick}>
            <!-- eslint-disable-next-line svelte/no-at-html-tags -- Input is our own hardcoded strings from Rust, not user content -->
            {@html renderErrorMarkdown(friendly.explanation)}
        </div>

        <!-- Click delegate for anchor tags inside rendered markdown, keyboard-reachable like the one above. -->
        <!-- svelte-ignore a11y_no_static_element_interactions, a11y_click_events_have_key_events -->
        <div class="suggestion" onclick={handleMarkdownLinkClick}>
            <!-- eslint-disable-next-line svelte/no-at-html-tags -- Input is our own hardcoded strings from Rust, not user content -->
            {@html renderErrorMarkdown(friendly.suggestion)}
        </div>

        <!--
          One row for every action, so the error-specific CTA and the two always-there
          ways out read as one set. Every error screen gets at least "Go to home folder":
          44 of the ~60 error reasons carry no CTA of their own and were dead ends.
        -->
        {#if installCommand}
            <CopyBox text={installCommand} />
        {/if}

        <!-- Pane chrome (`pane-chrome.ts`): a button focused here keeps Enter and Space, ←/→ walk
             the row, and Escape goes back to the pane. Only a cancelled share-list sign-in puts
             focus here on its own (`focusSignIn`); a click doesn't focus a button in WKWebView. -->
        <div class="cta" bind:this={ctaRow} data-pane-chrome>
            {#if offersSignIn}
                <Button variant="primary" onclick={() => void signIn()}>{tString('fileExplorer.network.signIn')}</Button>
            {/if}

            {#if showRetryButton}
                <Button variant="primary" onclick={handleRetry}>{tString('fileExplorer.errorPane.tryAgain')}</Button>
            {/if}

            {#if isUnreadableArchive && onOpenInApp}
                <Button variant="primary" onclick={onOpenInApp}>{tString('fileExplorer.archiveEnterMenu.open')}</Button>
            {/if}

            {#if friendly.linkConsent}
                <Button variant="primary" onclick={() => onReviewLinkConsent?.()}
                    >{tString('fileExplorer.errorPane.reviewLinkSignIn')}</Button
                >
            {/if}

            {#if friendly.nfsRefusal}
                {@const nfsRefusal = friendly.nfsRefusal}
                <Button variant="primary" onclick={() => onConnectThroughServers?.(nfsRefusal.server)}
                    >{tString('fileExplorer.errorPane.connectThroughServers')}</Button
                >
            {/if}

            {#if isPermissionDenied && hasCapability('fullDiskAccess')}
                <Button variant="primary" onclick={() => void openFullDiskAccessPane()}
                    >{tString('fileExplorer.errorPane.openSystemSettings', {
                        systemSettings: systemStrings.systemSettings,
                    })}</Button
                >
            {/if}

            {#if offersSmbEncryptionSetting}
                <Button onclick={() => void openSettingsToSmbEncryption()}
                    >{tString('fileExplorer.errorPane.openSmbEncryptionSetting')}</Button
                >
            {/if}

            {#if canGoUp}
                <Button onclick={() => onGoUp?.()} keyHint={{ commandId: 'nav.parent' }}>
                    {tString('fileExplorer.errorPane.goUp')}
                </Button>
            {/if}

            {#if canGoBack}
                <Button onclick={() => onGoBack?.()} keyHint={{ commandId: 'nav.back' }}>
                    {tString('fileExplorer.errorPane.goBack')}
                </Button>
            {/if}

            <Button onclick={() => onGoHome?.()} keyHint={{ commandId: 'nav.goHome' }}>
                {tString('fileExplorer.errorPane.goHome')}
            </Button>

            {#if offersErrorReport(friendly.listingReason)}
                <ReportOffer incident={reportIncident} />
            {/if}
        </div>

        <details class="technical-details type-caption" bind:this={detailsElement} bind:open={detailsOpen}>
            <summary>
                {tString('fileExplorer.errorPane.technicalDetails')}
                <ShortcutChip commandId="errorPane.toggleTechnicalDetails" clickable={false} size="sm" />
            </summary>
            <pre class="raw-detail">{friendly.rawDetail}</pre>
            {#if retryInfo}
                <p class="retry-info type-fine-print">
                    {retryInfo.lastAgo
                        ? tString('fileExplorer.errorPane.retryInfoWithLast', {
                              count: retryInfo.count,
                              firstAgo: retryInfo.firstAgo,
                              lastAgo: retryInfo.lastAgo,
                          })
                        : tString('fileExplorer.errorPane.retryInfo', {
                              count: retryInfo.count,
                              firstAgo: retryInfo.firstAgo,
                          })}
                </p>
            {/if}
        </details>
    </div>
</div>

<style>
    .error-pane {
        font-size: var(--font-size-md); /* allowed-typography: main window: no surface default, so this reading panel sets body size itself */
        display: flex;
        height: 100%;
        overflow-y: auto;
        padding: var(--spacing-xl);
        line-height: var(--font-line-height-prose);
        user-select: text;
        -webkit-user-select: text;
    }

    .error-pane ::selection {
        background: color-mix(in srgb, var(--color-accent) 20%, transparent);
        color: inherit;
    }

    /* Centered by its margins, ❌ not by the pane's `align-items`: that also centers what doesn't fit, and
       then the title sits above where scrolling can reach. */
    .content {
        max-width: 450px;
        margin: auto;
    }

    h2 {
        font-size: var(--font-size-xl); /* allowed-typography: a panel heading above the 14px body, no named style at this size */
        font-weight: var(--font-weight-semibold); /* allowed-typography: pairs with the heading size above */
        margin: 0 0 var(--spacing-sm) 0;
        color: var(--color-accent-text);
        display: flex;
        align-items: center;
        gap: var(--spacing-sm);
    }

    .title-icon {
        display: flex;
        flex-shrink: 0;
    }

    .icon-warning {
        color: var(--color-warning);
    }

    .icon-error {
        color: var(--color-error);
    }

    .folder-path {
        color: var(--color-text-secondary);
        margin: 0 0 var(--spacing-lg) 0;
        word-break: break-all;
    }

    .explanation {
        margin-bottom: var(--spacing-lg);
    }

    .suggestion {
        margin-bottom: var(--spacing-lg);
    }

    /* Style markdown output within explanation/suggestion */
    .explanation :global(strong),
    .suggestion :global(strong) {
        font-weight: var(--font-weight-semibold);
    }

    .explanation :global(a),
    .suggestion :global(a) {
        color: var(--color-accent-text);
        text-decoration: underline;
        /* The global `cursor: default` on html overrides the anchor's default pointer. */
        /* stylelint-disable-next-line declaration-property-value-disallowed-list -- re-enable pointer on links over the global cursor: default (see above) */
        cursor: pointer;
    }

    .explanation :global(a:hover),
    .suggestion :global(a:hover) {
        color: var(--color-accent-hover);
    }

    .explanation :global(ul),
    .suggestion :global(ul) {
        padding-left: var(--spacing-xl);
        margin: var(--spacing-sm) 0;
    }

    .explanation :global(li),
    .suggestion :global(li) {
        margin-bottom: var(--spacing-xs);
    }

    .explanation :global(code),
    .suggestion :global(code) {
        font-family: var(--font-mono);
        font-size: var(--font-size-sm); /* allowed-typography: inline code runs a step under the prose */
        background: var(--color-bg-tertiary);
        padding: var(--spacing-xxs) var(--spacing-xs);
        border-radius: var(--radius-xs);
    }

    /* Wraps rather than overflows: the pane is 450px wide and a localized
       "Go to home folder" plus its chip can outgrow one line next to a CTA. */
    .cta {
        display: flex;
        flex-wrap: wrap;
        justify-content: center;
        gap: var(--spacing-sm);
        margin: var(--spacing-lg) 0;
    }

    .technical-details {
        margin-top: var(--spacing-lg);
    }

    .technical-details summary {
        user-select: none;
    }

    /* Chips ride along inside the button labels and the summary. Don't give `summary`
       a flex/grid display to place its chip: WebKit draws the disclosure triangle off
       `display: list-item`, and any other value drops it. The chip is inline-flex on
       its own, so it flows after the label on the markup's own whitespace. */
    .cta :global(.shortcut-chip),
    .technical-details summary :global(.shortcut-chip) {
        vertical-align: middle;
    }

    .technical-details summary:hover {
        color: var(--color-text-primary);
    }

    .raw-detail {
        margin: var(--spacing-sm) 0;
        padding: var(--spacing-sm);
        background: var(--color-bg-secondary);
        border-radius: var(--radius-sm);
        font-family: var(--font-mono);
        font-size: var(--font-size-sm); /* allowed-typography: monospace dump under the 14px panel text */
        white-space: pre-wrap;
        overflow-wrap: anywhere;
    }

    .retry-info {
        margin: var(--spacing-xs) 0 0;
    }
</style>
