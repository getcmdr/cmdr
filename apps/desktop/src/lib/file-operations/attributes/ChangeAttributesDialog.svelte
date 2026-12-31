<script lang="ts">
    import { onDestroy, onMount, untrack } from 'svelte'
    import ModalDialog from '#lib/ui/ModalDialog.svelte'
    import Button from '#lib/ui/Button.svelte'
    import Checkbox from '#lib/ui/Checkbox.svelte'
    import Icon from '#lib/ui/Icon.svelte'
    import SectionCard from '#lib/ui/SectionCard.svelte'
    import Spinner from '#lib/ui/Spinner.svelte'
    import TextInput from '#lib/ui/TextInput.svelte'
    import ToggleGroup from '#lib/ui/ToggleGroup.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import type { MessageKey } from '#lib/intl/keys.gen.js'
    import { formatInteger } from '#lib/intl/number-format.js'
    import { shownName } from '#lib/path/escape.js'
    import { cancelAttributesSummary } from '#lib/tauri-commands/index.js'
    import type { SharedName } from '#lib/ipc/bindings.js'
    import type { ToolInitiator } from '#lib/ui/started-elsewhere-guard.js'
    import PermissionGrid from './PermissionGrid.svelte'
    import {
        SPECIAL_BITS,
        changeOf,
        cycle,
        formFromOverview,
        hasSpecials,
        isEmptyChange,
        locksOwnerOut,
        octalText,
        settleOctal,
        shown,
        symbolicOf,
        typeOctal,
        withInside,
        withPrefill,
        withSmartExecute,
        type AttributeChangeRequest,
        type AttributesForm,
        type ControlKey,
        type DosName,
        type FlagName,
        type InsideChoice,
    } from './attributes-form'
    import type { OverviewAnswer, OverviewRead } from './overview-read'
    import { messageOfAnswer } from './attributes-copy'

    interface Props {
        /** Reads the selection's attributes; the opener binds it to the pane's press. */
        read: OverviewRead
        /** The confirmed change: only what the person touched. */
        /** A change to start from, set as if clicked (the `initiate_change_attributes` tool's ask). */
        prefill?: AttributeChangeRequest
        /** Who opened it, when it opened by itself: it arms before a keystroke counts. */
        startedBy?: ToolInitiator
        onConfirm: (change: AttributeChangeRequest) => void
        onCancel: () => void
    }

    const { read, prefill, startedBy, onConfirm, onCancel }: Props = $props()

    const requestId = crypto.randomUUID()
    let answer = $state<OverviewAnswer | null>(null)
    let form = $state<AttributesForm | null>(null)
    let specialOpen = $state(false)
    let closed = false

    onMount(() => {
        read(requestId).then(
            (answered) => {
                if (closed) return
                answer = answered
                if (answered.kind === 'read') {
                    const fresh = formFromOverview(answered.overview)
                    form = prefill ? withPrefill(fresh, prefill) : fresh
                    specialOpen = hasSpecials(form)
                }
            },
            // A broken bridge isn't a spinner forever: the dialog says it couldn't read.
            () => {
                if (!closed) answer = { kind: 'failed', failure: { type: 'internal', detail: '' } }
            },
        )
    })

    onDestroy(() => {
        closed = true
        // A read still running stops: nobody's listening any more.
        if (answer === null) void cancelAttributesSummary(requestId)
    })

    const overview = $derived(answer?.kind === 'read' ? answer.overview : null)
    const summary = $derived(overview?.attributes ?? null)
    /** Why nothing here can change, worded: the selection's own reason, or the read's. */
    const blockedMessage = $derived(answer === null ? null : messageOfAnswer(answer))
    const change = $derived(form && overview ? changeOf(form, overview) : null)
    const canConfirm = $derived(blockedMessage === null && change !== null && !isEmptyChange(change))

    // A microtask later, never inside Ark's change: it drops a controlled value set in the same
    // tick, and a box cycled back to mixed stayed checked (`#lib/ui/DETAILS.md` § Checkbox).
    function cycleControl(key: ControlKey) {
        queueMicrotask(() => {
            if (form) form = cycle(form, key)
        })
    }

    function confirm() {
        if (canConfirm && change) onConfirm(change)
    }

    // The first box takes focus once there's something to change, so the keyboard starts
    // where the work is.
    let gridHost: HTMLDivElement | undefined = $state()
    $effect(() => {
        if (!gridHost) return
        const first = gridHost.querySelector<HTMLInputElement>('input[type="checkbox"]')
        untrack(() => first?.focus())
    })

    function nameOf(name: SharedName): string {
        switch (name.kind) {
            case 'one':
                return name.name
            case 'mixed':
                return tString('fileOperations.attributes.nameMixed')
            case 'unknown':
                return tString('fileOperations.attributes.nameUnknown')
        }
    }

    const subtitle = $derived.by(() => {
        if (!overview || !summary) return ''
        if (overview.onlyName !== null) return shownName(overview.onlyName)
        const { files, folders } = summary
        if (folders === 0) {
            return tString('fileOperations.attributes.subtitleFiles', { countText: formatInteger(files), count: files })
        }
        if (files === 0) {
            return tString('fileOperations.attributes.subtitleFolders', {
                countText: formatInteger(folders),
                count: folders,
            })
        }
        return tString('fileOperations.attributes.subtitleBoth', {
            filesText: formatInteger(files),
            files,
            foldersText: formatInteger(folders),
            folders,
        })
    })

    const SPECIAL_KEYS: MessageKey[] = [
        'fileOperations.attributes.setuid',
        'fileOperations.attributes.setgid',
        'fileOperations.attributes.sticky',
    ]
    const FLAGS: { name: FlagName; key: MessageKey }[] = [
        { name: 'locked', key: 'fileOperations.attributes.locked' },
        { name: 'hidden', key: 'fileOperations.attributes.hidden' },
    ]
    const DOS: { name: DosName; key: MessageKey }[] = [
        { name: 'readOnly', key: 'fileOperations.attributes.readOnly' },
        { name: 'hidden', key: 'fileOperations.attributes.hidden' },
        { name: 'system', key: 'fileOperations.attributes.system' },
        { name: 'archive', key: 'fileOperations.attributes.archive' },
    ]
    const INSIDE_OPTIONS = $derived([
        { value: 'files', label: tString('fileOperations.attributes.insideFiles') },
        { value: 'folders', label: tString('fileOperations.attributes.insideFolders') },
        { value: 'both', label: tString('fileOperations.attributes.insideBoth') },
    ])

    const flagsOffered = $derived(
        summary ? FLAGS.filter(({ name }) => (name === 'locked' ? summary.canChangeLocked : summary.canChangeHidden)) : [],
    )
    const readOnlyHasNoFiles = $derived(summary?.dosReadOnly === null)

    /** The notes under the controls: facts about the selection, no action needed. */
    const notes = $derived.by(() => {
        if (!summary) return []
        const lines: string[] = []
        const counted = (key: MessageKey, count: number) =>
            lines.push(tString(key, { countText: formatInteger(count), count }))
        if (summary.links > 0) counted('fileOperations.attributes.links', summary.links)
        if (summary.leftOut > 0) counted('fileOperations.attributes.leftOut', summary.leftOut)
        if (summary.unreadable > 0) counted('fileOperations.attributes.unreadable', summary.unreadable)
        if (summary.anyHasAcl) lines.push(tString('fileOperations.attributes.accessList'))
        if (summary.anySystemLocked) lines.push(tString('fileOperations.attributes.systemLocked'))
        return lines
    })

    /** The cautions: what the change is about to do that the person may not mean. */
    const cautions = $derived.by(() => {
        if (!summary || !change || !overview) return []
        const lines: string[] = []
        if (locksOwnerOut(change, overview)) lines.push(tString('fileOperations.attributes.lockOutCaution'))
        if (change.inside !== null && summary.homeFolder !== null) {
            lines.push(
                tString(
                    summary.homeFolder === 'isHome'
                        ? 'fileOperations.attributes.homeIsHome'
                        : 'fileOperations.attributes.homeHoldsHome',
                ),
            )
        }
        return lines
    })
</script>

<ModalDialog
    titleId="change-attributes-title"
    dialogId="change-attributes"
    {startedBy}
    onclose={onCancel}
    containerStyle="width: 520px"
    resizable="horizontal"
    growDownward
>
    {#snippet title()}{tString('fileOperations.attributes.title')}{/snippet}

    <div class="body">
        {#if answer === null}
            <p class="reading type-description" role="status">
                <Spinner size="sm" />
                {tString('fileOperations.attributes.reading')}
            </p>
        {:else if blockedMessage !== null || !form || !summary || !overview}
            <p class="blocked type-description" role="status">
                <span class="blocked-icon" aria-hidden="true"><Icon name="info" size={16} /></span>
                <span>{blockedMessage}</span>
            </p>
        {:else}
            <header class="subject">
                <p class="subject-name type-field-label">{subtitle}</p>
                {#if summary.canChangeMode}
                    <p class="type-caption">
                        {tString('fileOperations.attributes.ownerAndGroup', {
                            owner: nameOf(overview.owner),
                            group: nameOf(overview.group),
                        })}
                    </p>
                {/if}
            </header>

            {#if summary.canChangeMode}
                <SectionCard label={tString('fileOperations.attributes.permissions')}>
                    <div class="permissions">
                        <div class="grid-host" bind:this={gridHost}>
                            <PermissionGrid
                                {form}
                                onCycle={(bit: number) => {
                                    cycleControl({ kind: 'mode', bit })
                                }}
                            />
                        </div>
                        <div class="readouts">
                            <label class="type-section-label" for="change-attributes-octal">
                                {tString('fileOperations.attributes.octal')}
                            </label>
                            <TextInput
                                id="change-attributes-octal"
                                value={octalText(form)}
                                oninput={(event: Event & { currentTarget: EventTarget & HTMLInputElement }) => {
                                    if (form) form = typeOctal(form, event.currentTarget.value)
                                }}
                                onblur={() => {
                                    if (form) form = settleOctal(form)
                                }}
                                mono
                                size="compact"
                                maxlength={4}
                                inputmode="numeric"
                                autocomplete="off"
                                spellcheck={false}
                                containerStyle="width: 72px"
                            />
                            <span class="symbolic" aria-hidden="true">{symbolicOf(form)}</span>
                        </div>
                    </div>

                    <button
                        type="button"
                        class="disclosure type-small"
                        aria-expanded={specialOpen}
                        aria-controls="change-attributes-special"
                        onclick={() => {
                            specialOpen = !specialOpen
                        }}
                    >
                        <span class="chevron" class:open={specialOpen} aria-hidden="true"
                            ><Icon name="chevron-right" size={12} /></span
                        >
                        {tString('fileOperations.attributes.special')}
                    </button>
                    {#if specialOpen}
                        <div id="change-attributes-special" class="checkbox-row">
                            {#each SPECIAL_BITS as bit, index (bit)}
                                {@const state = shown(form, { kind: 'mode', bit })}
                                <Checkbox
                                    checked={state === 'on'}
                                    indeterminate={state === 'mixed'}
                                    onCheckedChange={() => {
                                        cycleControl({ kind: 'mode', bit })
                                    }}>{tString(SPECIAL_KEYS[index])}</Checkbox
                                >
                            {/each}
                        </div>
                    {/if}
                </SectionCard>
            {/if}

            {#if flagsOffered.length > 0}
                <SectionCard label={tString('fileOperations.attributes.flags')}>
                    <div class="checkbox-row">
                        {#each flagsOffered as flag (flag.name)}
                            {@const state = shown(form, { kind: 'flag', name: flag.name })}
                            <Checkbox
                                checked={state === 'on'}
                                indeterminate={state === 'mixed'}
                                onCheckedChange={() => {
                                    cycleControl({ kind: 'flag', name: flag.name })
                                }}>{tString(flag.key)}</Checkbox
                            >
                        {/each}
                    </div>
                </SectionCard>
            {/if}

            {#if summary.canChangeDos}
                <SectionCard label={tString('fileOperations.attributes.dosAttributes')}>
                    <div class="checkbox-row">
                        {#each DOS as attribute (attribute.name)}
                            {@const state = shown(form, { kind: 'dos', name: attribute.name })}
                            {@const noFiles = attribute.name === 'readOnly' && readOnlyHasNoFiles}
                            <Checkbox
                                checked={state === 'on'}
                                indeterminate={state === 'mixed'}
                                disabled={noFiles}
                                ariaDescribedBy={noFiles ? 'change-attributes-read-only-note' : undefined}
                                onCheckedChange={() => {
                                    cycleControl({ kind: 'dos', name: attribute.name })
                                }}>{tString(attribute.key)}</Checkbox
                            >
                        {/each}
                    </div>
                    {#if readOnlyHasNoFiles}
                        <p id="change-attributes-read-only-note" class="card-note type-caption">
                            {tString('fileOperations.attributes.readOnlyNoFiles')}
                        </p>
                    {:else if summary.folders > 0}
                        <p class="card-note type-caption">{tString('fileOperations.attributes.readOnlyFilesOnly')}</p>
                    {/if}
                </SectionCard>
            {/if}

            {#if summary.folders > 0}
                <div class="folder-options">
                    <div class="inside-row">
                        <Checkbox
                            checked={form.inside !== null}
                            onCheckedChange={(on) => {
                                if (form) form = withInside(form, on ? 'both' : null)
                            }}>{tString('fileOperations.attributes.inside')}</Checkbox
                        >
                        <ToggleGroup
                            semantics="toggles"
                            value={form.inside ?? 'both'}
                            options={INSIDE_OPTIONS}
                            disabled={form.inside === null}
                            ariaLabel={tString('fileOperations.attributes.insideWhich')}
                            onChange={(value) => {
                                if (form) form = withInside(form, value as InsideChoice)
                            }}
                        />
                    </div>
                    {#if summary.canChangeMode}
                        <Checkbox
                            checked={form.smartExecute}
                            onCheckedChange={(on: boolean) => {
                                if (form) form = withSmartExecute(form, on)
                            }}>{tString('fileOperations.attributes.smartExecute')}</Checkbox
                        >
                    {/if}
                </div>
            {/if}

            {#if cautions.length > 0}
                <div class="caution" role="alert">
                    <span class="caution-icon" aria-hidden="true"><Icon name="triangle-alert" size={16} /></span>
                    <div>
                        {#each cautions as line (line)}
                            <p class="type-caption">{line}</p>
                        {/each}
                    </div>
                </div>
            {/if}

            {#if notes.length > 0}
                <ul class="notes">
                    {#each notes as line (line)}
                        <li class="type-hint">{line}</li>
                    {/each}
                </ul>
            {/if}
        {/if}
    </div>

    {#snippet footer()}
        {#if answer !== null && blockedMessage !== null}
            <Button variant="primary" isDefault onclick={onCancel}>{tString('fileOperations.button.close')}</Button>
        {:else}
            <Button variant="secondary" onclick={onCancel}>{tString('fileOperations.button.cancel')}</Button>
            <Button variant="primary" isDefault disabled={!canConfirm} onclick={confirm}
                >{tString('fileOperations.attributes.change')}</Button
            >
        {/if}
    {/snippet}
</ModalDialog>

<style>
    .body {
        display: flex;
        flex-direction: column;
        gap: var(--spacing-lg);
    }

    /* The body's gaps space its blocks: a paragraph's base margin (`app.css`) on top of them
       opened wide holes between the title, the name, and the owner line. */
    .reading,
    .blocked,
    .subject p,
    .caution p {
        margin: 0;
    }

    .reading,
    .blocked {
        display: flex;
        align-items: center;
        gap: var(--spacing-sm);
        min-height: 64px;
    }

    .blocked {
        align-items: flex-start;
        min-height: 0;
    }

    .blocked-icon {
        flex-shrink: 0;
        color: var(--color-text-secondary);
        margin-top: var(--spacing-xxs);
    }

    .subject {
        display: flex;
        flex-direction: column;
        gap: var(--spacing-xxs);
        min-width: 0;
    }

    .subject-name {
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }

    /* SectionCard's own bottom margin stacks with the body's gap: the gap alone spaces them. */
    .body :global(.section-card-wrap) {
        margin-bottom: 0;
    }

    .permissions {
        display: flex;
        align-items: flex-start;
        justify-content: space-between;
        gap: var(--spacing-xl);
    }

    .readouts {
        display: flex;
        flex-direction: column;
        align-items: flex-end;
        gap: var(--spacing-xs);
    }

    .symbolic {
        font-family: var(--font-mono);
        color: var(--color-text-secondary);
        letter-spacing: 0.05em;
    }

    .disclosure {
        display: inline-flex;
        align-items: center;
        gap: var(--spacing-xs);
        margin-top: var(--spacing-md);
        padding: 0;
        background: none;
        border: none;
        color: var(--color-text-secondary);
        border-radius: var(--radius-sm);
    }

    .disclosure:hover {
        color: var(--color-text-primary);
    }

    .chevron {
        display: inline-flex;
        transition: transform var(--transition-base);
    }

    .chevron.open {
        transform: rotate(90deg);
    }

    @media (prefers-reduced-motion: reduce) {
        .chevron {
            transition: none;
        }
    }

    .checkbox-row {
        display: flex;
        flex-wrap: wrap;
        gap: var(--spacing-sm) var(--spacing-xl);
    }

    #change-attributes-special {
        margin-top: var(--spacing-sm);
    }

    .card-note {
        margin: var(--spacing-sm) 0 0;
    }

    .folder-options {
        display: flex;
        flex-direction: column;
        gap: var(--spacing-sm);
    }

    .inside-row {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: var(--spacing-md);
        flex-wrap: wrap;
    }

    .caution {
        display: flex;
        align-items: flex-start;
        gap: var(--spacing-sm);
        padding: var(--spacing-sm) var(--spacing-md);
        background: var(--color-warning-bg);
        border: 1px solid var(--color-warning);
        border-radius: var(--radius-md);
    }

    .caution-icon {
        flex-shrink: 0;
        color: var(--color-warning);
        margin-top: 1px;
    }

    .notes {
        list-style: none;
        display: flex;
        flex-direction: column;
        gap: var(--spacing-xs);
    }
</style>
