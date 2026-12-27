<script lang="ts">
    import { onDestroy, tick as settled } from 'svelte'
    import { dependOn } from '#lib/utils/reactivity.js'
    import Button from '#lib/ui/Button.svelte'
    import Icon from '#lib/ui/Icon.svelte'
    import ProgressBar from '#lib/ui/ProgressBar.svelte'
    import Spinner from '#lib/ui/Spinner.svelte'
    import { tooltip } from '#lib/tooltip/tooltip.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import type { RemoteConnectState } from '../connect/remote-connect-state'
    import { WAIT_REVEAL_AFTER_MS, waitRevealStyle } from '#lib/ui/wait-reveal.js'

    /**
     * The pane, while a remote place is on its way in or has stopped short.
     *
     * Panes are for waiting; dialogs are for entering data
     * (`#lib/servers/DETAILS.md` § "The four rules", rule 3). This view is the
     * waiting half, and it holds no state of its own: the caller hands it a
     * typed `state` and the callbacks that go with it.
     *
     * ❗ **Every state says what is happening in one sentence, and every state
     * with a process behind it has a cancel.** A spinner with no words is the
     * shape of failure this replaces: the user can't tell a slow handshake from
     * a wedged one, and has no way out of either.
     *
     * ❌ No inert buttons. A refusal offers Try again (which really re-dials),
     * "Signed out" offers Sign in… (which opens the sheet), and a changed host
     * key offers Check the key (which opens the sheet on the key the server
     * presents now) beside Disconnect. Every one of them does the thing it says — which is also why
     * a refusal with no move left (an unplugged phone) renders no action row at
     * all, and why `waiting_for_device` offers only Cancel: the pane learns the
     * phone was tapped from the volume list, not from a button.
     */
    interface Props {
        /** The place's display name, for the sentence and the aria live region. */
        name: string
        /**
         * What the pane is dialing, as `host:port` (`serverAddressOf`), or absent
         * where there's no address to show (a phone, a mounted SMB share). A saved name
         * says nothing about whether it points at a LAN address or a VPN one.
         */
        address?: string | null
        /**
         * The server `name` lives on, by the name a person knows it by ("Testnas"),
         * for a place that's one of several on it (a share mount). Absent where
         * `name` already is the server, or where the server has no name but its
         * address, which `address` shows already.
         */
        server?: string | null
        state: RemoteConnectState
    }

    // ❗ Renamed on the way in: a local binding called `state` would make every
    // `$state(...)` in this file read as a store subscription instead of a rune.
    const { name, address = null, server = null, state: connectState }: Props = $props()

    let signedOutActions: HTMLDivElement | undefined = $state()

    /**
     * Puts keyboard focus on the sign-in state's Sign in, where a cancelled share-mount sign-in
     * leaves the pane (`share-mount.svelte.ts`): Enter asks again. Waits a tick so the sheet that
     * just closed has unmounted. False when this state offers no Sign in.
     */
    export async function focusSignIn(): Promise<boolean> {
        await settled()
        // Sign in leads the row whenever it's offered.
        const signInButton =
            connectState.kind === 'signed_out' && connectState.signIn ? signedOutActions?.querySelector('button') : null
        if (!signInButton) return false
        signInButton.focus()
        return true
    }

    /** The line above the heading: the place, and the server it's on when that's worth saying. */
    const identity = $derived(server ? tString('servers.paneState.placeOnServer', { name, server }) : name)

    /**
     * ❗ A wait shows nothing until `WAIT_REVEAL_AFTER_MS`, then fades in: the one reveal rule
     * the slow folder's loading view follows too (`#lib/ui/wait-reveal.ts`), so a connect that
     * lands inside it never flashes a spinner. Its words and Cancel MOUNT only then, so nothing
     * invisible can be clicked or announced. Counted from when the view mounts, which is when
     * the wait began: a wait that turns into another wait (a dial into a backoff loop) keeps
     * showing. A state that isn't a wait (a refusal, a sign-in) speaks at once: there's
     * something to read and act on.
     */
    let graceOver = $state(false)
    $effect(() => {
        const timer = setTimeout(() => {
            graceOver = true
        }, WAIT_REVEAL_AFTER_MS)
        return () => {
            clearTimeout(timer)
        }
    })
    const isWait = $derived(connectState.kind === 'connecting' || connectState.kind === 'waiting_for_device')
    const showsContent = $derived(graceOver || !isWait)

    /** The backoff loop's face, when a loop is what's running. */
    const cycle = $derived(connectState.kind === 'connecting' ? connectState.cycle : undefined)
    const waiting = $derived(cycle?.waiting ?? null)

    /**
     * The countdown bar, 0..1 over the current wait. Animated with
     * `requestAnimationFrame` so the bar drains smoothly without re-rendering
     * the rest of the view on every frame.
     */
    let progress = $state(0)
    let rafId: number | null = null

    function tick() {
        if (!waiting) {
            progress = 0
            rafId = null
            return
        }
        progress = Math.min(1, (performance.now() - waiting.startedAt) / waiting.durationMs)
        rafId = progress < 1 ? requestAnimationFrame(tick) : null
    }

    $effect(() => {
        // Re-arm on each new wait. Reading both fields is what wires the effect
        // to the phase change.
        const armed = waiting ? `${String(waiting.startedAt)}:${String(waiting.durationMs)}` : null
        dependOn(armed)
        if (rafId !== null) cancelAnimationFrame(rafId)
        rafId = null
        progress = 0
        if (waiting) rafId = requestAnimationFrame(tick)
    })

    onDestroy(() => {
        if (rafId !== null) cancelAnimationFrame(rafId)
    })
</script>

<!-- The live region stays mounted through the quiet start, so the words that follow it are announced. -->
<div class="remote-connect" role="status" aria-live="polite">
    {#if showsContent}
    <!-- A wait's face fades in like the loading view's; it mounts at the reveal point, so no delay is left. -->
    <div
        class="content"
        class:wait-reveal={isWait}
        style={isWait ? waitRevealStyle(WAIT_REVEAL_AFTER_MS) : undefined}
    >
        <div class="type-hint">{identity}</div>
        {#if address}
            <div class="place-address type-hint">{address}</div>
        {/if}
        {#if connectState.kind === 'connecting'}
            <h2 class="title">
                {cycle
                    ? tString('servers.paneState.reconnecting', { name })
                    : tString('servers.paneState.connecting', { name })}
            </h2>
            <div class="spinner-row"><Spinner size="md" /></div>
            {#if cycle}
                <div class="progress-row">
                    {#if waiting}
                        <ProgressBar
                            value={progress}
                            ariaLabel={tString('servers.paneState.retryProgressAriaLabel')}
                        />
                    {:else}
                        <!-- An attempt is in flight: the spinner carries the motion. -->
                        <div class="progress-placeholder"></div>
                    {/if}
                </div>
                <!-- Keyed by position, ❌ not by text: the cycle's own sentences
                     are the list, and a locale where two of them came out
                     identical would throw on a text key. -->
                {#each cycle.lines as line, i (i)}
                    <p class="hint type-caption">{line}</p>
                {/each}
            {:else}
                <p class="hint type-caption">{connectState.hint ?? tString('servers.paneState.connectingHint')}</p>
            {/if}
            <div class="actions">
                {#if cycle}
                    <span use:tooltip={tString('servers.paneState.retryNowTooltip')}>
                        <Button variant="primary" size="mini" onclick={cycle.retryNow} disabled={!waiting}>
                            {tString('servers.paneState.retryNow')}
                        </Button>
                    </span>
                {/if}
                <span use:tooltip={cycle ? tString('servers.paneState.cancelCycleTooltip') : undefined}>
                    <Button variant="secondary" size="mini" onclick={connectState.cancel}>
                        {tString('servers.paneState.cancel')}
                    </Button>
                </span>
                {#if cycle}
                    <span use:tooltip={tString('servers.paneState.disconnectCycleTooltip')}>
                        <Button variant="secondary" size="mini" onclick={cycle.disconnect}>
                            {tString('servers.paneState.disconnect')}
                        </Button>
                    </span>
                {/if}
            </div>
        {:else if connectState.kind === 'waiting_for_device'}
            <!-- A phone showing its own prompt. The spinner is honest: the pane
                 IS waiting, and it walks in on its own once the row turns ready.
                 ❌ No "I tapped it" button: nothing on this side would learn
                 anything from it. -->
            <h2 class="title">{connectState.reason}</h2>
            <div class="spinner-row"><Spinner size="md" /></div>
            <p class="hint type-caption">{connectState.hint}</p>
            <div class="actions">
                <Button variant="secondary" size="mini" onclick={connectState.cancel}>
                    {tString('servers.paneState.cancel')}
                </Button>
            </div>
        {:else if connectState.kind === 'signed_out'}
            <span class="refusal-icon"><Icon name="lock" size={32} aria-hidden="true" /></span>
            <h2 class="title">{connectState.title ?? tString('servers.paneState.signedOut', { name })}</h2>
            {#if connectState.hint}
                <p class="hint type-caption">{connectState.hint}</p>
            {/if}
            {#if connectState.signIn || connectState.back}
                <!-- Pane chrome (`pane-chrome.ts`), as `ErrorPane`'s row: a cancelled share-mount sign-in
                     puts focus on Sign in here (`focusSignIn`), and it keeps Enter there. -->
                <div class="actions" bind:this={signedOutActions} data-pane-chrome>
                    {#if connectState.signIn}
                        <Button variant="primary" size="mini" onclick={connectState.signIn}>
                            {tString('servers.paneState.signIn')}
                        </Button>
                    {/if}
                    {#if connectState.back}
                        <Button variant="secondary" size="mini" onclick={connectState.back}>
                            {tString('servers.paneState.goBack')}
                        </Button>
                    {/if}
                </div>
            {/if}
            {#if !connectState.signIn}
                <!-- ❌ No sign-in button: the backend's shape says there is no secret a
                     person could type that would bring this session back. -->
                <p class="hint type-caption">{tString('servers.paneState.signedOutNothingToAsk')}</p>
            {/if}
        {:else if connectState.kind === 'not_connected'}
            <!-- Static and quiet: nothing is loading and nothing failed; the person chose not to connect. -->
            <span class="refusal-icon quiet"><Icon name="unplug" size={32} aria-hidden="true" /></span>
            <h2 class="title">{tString('servers.paneState.notConnected', { name })}</h2>
            <div class="actions">
                <Button variant="primary" size="mini" onclick={connectState.connect}>
                    {tString('servers.paneState.tryAgain')}
                </Button>
                {#if connectState.goBack}
                    <Button variant="secondary" size="mini" onclick={connectState.goBack}>
                        {tString('servers.paneState.goBack')}
                    </Button>
                {/if}
            </div>
        {:else if connectState.kind === 'host_key_changed'}
            <span class="refusal-icon danger"><Icon name="triangle-alert" size={32} aria-hidden="true" /></span>
            <h2 class="title">{tString('servers.paneState.hostKeyChanged', { name })}</h2>
            <p class="hint type-caption">{tString('servers.paneState.hostKeyChangedHint')}</p>
            <div class="actions">
                <Button variant="primary" size="mini" onclick={connectState.checkKey}>
                    {tString('servers.paneState.checkHostKey')}
                </Button>
                <Button variant="secondary" size="mini" onclick={connectState.disconnect}>
                    {tString('servers.paneState.disconnect')}
                </Button>
            </div>
        {:else if connectState.kind === 'guest_session_refused'}
            <span class="refusal-icon danger"><Icon name="triangle-alert" size={32} aria-hidden="true" /></span>
            <h2 class="title">{tString('servers.paneState.guestSessionRefused', { name })}</h2>
            <p class="hint type-caption">{tString('servers.paneState.guestSessionRefusedHint')}</p>
            <div class="actions">
                <Button variant="primary" size="mini" onclick={connectState.signIn}>
                    {tString('servers.paneState.tryAnotherPassword')}
                </Button>
                <Button variant="secondary" size="mini" onclick={connectState.disconnect}>
                    {tString('servers.paneState.disconnect')}
                </Button>
            </div>
        {:else}
            <span class="refusal-icon"><Icon name="triangle-alert" size={32} aria-hidden="true" /></span>
            <h2 class="title">{connectState.refusal}</h2>
            <!-- ❗ The row is absent, not empty, when nothing can be offered: a
                 refusal with no move left says its sentence and stops there. -->
            {#if connectState.retry || connectState.switchOnDirect || connectState.addServer || connectState.openSettings || connectState.disconnect || connectState.back}
                <div class="actions">
                    {#if connectState.retry}
                        <Button variant="primary" size="mini" onclick={connectState.retry}>
                            {tString('servers.paneState.tryAgain')}
                        </Button>
                    {/if}
                    {#if connectState.switchOnDirect}
                        <Button variant="primary" size="mini" onclick={connectState.switchOnDirect}>
                            {tString('servers.paneState.switchOnDirect')}
                        </Button>
                    {/if}
                    {#if connectState.addServer}
                        <Button variant="primary" size="mini" onclick={connectState.addServer}>
                            {tString('servers.hub.addServer')}
                        </Button>
                    {/if}
                    {#if connectState.openSettings}
                        <Button variant="primary" size="mini" onclick={connectState.openSettings}>
                            {tString('adb.connect.openSettings')}
                        </Button>
                    {/if}
                    {#if connectState.disconnect}
                        <Button variant="secondary" size="mini" onclick={connectState.disconnect}>
                            {tString('servers.paneState.disconnect')}
                        </Button>
                    {/if}
                    {#if connectState.back}
                        <Button variant="secondary" size="mini" onclick={connectState.back}>
                            {tString('servers.paneState.goBack')}
                        </Button>
                    {/if}
                </div>
            {/if}
        {/if}
    </div>
    {/if}
</div>

<style>
    .remote-connect {
        display: flex;
        align-items: center;
        justify-content: center;
        height: 100%;
        padding: var(--spacing-xl);
    }

    .content {
        display: flex;
        flex-direction: column;
        align-items: center;
        gap: var(--spacing-md);
        max-width: 420px;
        text-align: center;
    }

    /* Tucked under the name: it's a detail to check, not a heading. */
    .place-address {
        margin-top: calc(-1 * var(--spacing-sm));
        font-variant-numeric: tabular-nums;
        user-select: text;
    }

    .title {
        font-size: var(--font-size-lg); /* allowed-typography: a state heading at medium weight, between the named title and field label */
        font-weight: var(--font-weight-medium); /* allowed-typography: pairs with the heading size above */
        margin: 0;
    }

    .spinner-row {
        display: flex;
        justify-content: center;
        margin-top: var(--spacing-sm);
    }

    .progress-row {
        width: 240px;
        display: flex;
        align-items: center;
    }

    .progress-placeholder {
        height: 8px;
        width: 100%;
    }

    .hint {
        margin: 0;
    }

    .refusal-icon {
        display: inline-flex;
        align-items: center;
        color: var(--color-warning);
    }

    /* A changed host key is the shape a man-in-the-middle takes, so it carries
       more weight than an ordinary refusal. */
    .refusal-icon.danger {
        color: var(--color-error);
    }

    .refusal-icon.quiet {
        color: var(--color-text-secondary);
    }

    .actions {
        display: flex;
        gap: var(--spacing-sm);
        margin-top: var(--spacing-sm);
    }
</style>
