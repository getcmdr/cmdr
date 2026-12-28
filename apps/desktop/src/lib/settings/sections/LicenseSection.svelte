<script lang="ts">
    import { onDestroy, onMount } from 'svelte'
    import SettingsSection from '../components/SettingsSection.svelte'
    import {
        openExternalUrl,
        getLicenseInfo,
        getLicenseStatus,
        getManagedLicenseState,
        onManagedLicenseChanged,
        emitExecuteCommand,
        type LicenseInfo,
        type LicenseStatus,
        type ManagedLicenseState,
    } from '#lib/tauri-commands/index.js'
    import Button from '#lib/ui/Button.svelte'
    import SectionCard from '#lib/ui/SectionCard.svelte'
    import Icon from '#lib/ui/Icon.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { getLicenseTypeLabel, getStatusText } from './license-section-utils'
    import { closeSelfWindow } from '#lib/child-window-close.js'
    import { createMountScope } from '#lib/utils/mount-scope.js'

    let licenseInfo = $state<LicenseInfo | null>(null)
    let licenseStatus = $state<LicenseStatus | null>(null)
    /** The organization manages the license when this isn't null, whatever its key is worth. */
    let managed = $state<ManagedLicenseState | null>(null)
    let isLoading = $state(true)
    /** Only the newest read counts, so a slow one can't put an older answer back. */
    let newestRead = 0

    async function load() {
        const thisRead = ++newestRead
        const [info, status, managedState] = await Promise.all([
            getLicenseInfo().catch(() => null),
            getLicenseStatus().catch(() => null),
            getManagedLicenseState().catch(() => null),
        ])
        if (thisRead !== newestRead) return
        licenseInfo = info
        licenseStatus = status
        managed = managedState
        isLoading = false
    }

    const scope = createMountScope()
    onDestroy(() => {
        scope.dispose()
    })
    onMount(() => {
        void onManagedLicenseChanged(() => void load()).then((unlisten) => {
            scope.add(unlisten)
        })
        void load()
    })

    const hasLicense = $derived(licenseInfo !== null)

    // What the free Personal license covers, so the two buttons below read as the next step for
    // someone who needs more. The facts come out of `docs/business/pricing.md` § The live tiers and
    // `licensing.md` § Additional Use Grants: keep these in step with them, and keep the AI line's
    // "free during the beta" qualifier (pricing.md says why).
    const personalIncludes = $derived([
        tString('licensing.section.includedFeatures'),
        tString('licensing.section.includedMacs'),
        tString('licensing.section.includedUpdates'),
        tString('licensing.section.includedAi'),
    ])
    const statusText = $derived(getStatusText(licenseStatus))

    async function handleManageLicense() {
        // Cross-window `execute-command` emit: this `commandId` must stay a valid frontend
        // `COMMAND_IDS` entry (it's narrowed by `isCommandId` in `+page.svelte` before
        // dispatch). The `rust-command-id-drift.test.ts` test pins it to the registry.
        await emitExecuteCommand('app.licenseKey')
        // Like every other settings-window self-close: the backend hides the window and destroys
        // it a moment later. See `#lib/child-window-close`.
        void closeSelfWindow()
    }

    async function handleBuyLicense() {
        await openExternalUrl('https://getcmdr.com/pricing')
    }
</script>

<SettingsSection title={tString('licensing.section.title')}>
    {#if isLoading}
        <p class="loading-text type-hint">{tString('licensing.section.loading')}</p>
    {:else}
        <SectionCard>
            {#if managed}
                <!-- Nothing below enters or removes a license: that's the organization's to do. -->
                <div class="managed">
                    <p>{tString('licensing.section.managed')}</p>
                    {#if managed === 'waitingForServer'}
                        <p class="managed-detail">{tString('licensing.section.managedWaiting')}</p>
                    {:else if managed === 'notWorking'}
                        <p class="managed-detail">{tString('licensing.section.managedNotWorking')}</p>
                    {/if}
                </div>
            {/if}
            <div class="license-info" class:last={managed !== null}>
                <div class="info-row">
                    <span class="info-label">{tString('licensing.section.labelType')}</span>
                    <span class="info-value type-field-label">{getLicenseTypeLabel(licenseInfo)}</span>
                </div>
                {#if licenseInfo?.organizationName}
                    <div class="info-row">
                        <span class="info-label">{tString('licensing.section.labelOrganization')}</span>
                        <span class="info-value type-field-label">{licenseInfo.organizationName}</span>
                    </div>
                {/if}
                {#if statusText}
                    <div class="info-row">
                        <span class="info-label">{tString('licensing.section.labelStatus')}</span>
                        <span
                            class="info-value type-field-label"
                            class:status-expired={licenseStatus?.type === 'expired'}
                            class:status-active={licenseStatus?.type === 'commercial'}>{statusText}</span
                        >
                    </div>
                {/if}
                {#if licenseInfo?.shortCode}
                    <div class="info-row">
                        <span class="info-label">{tString('licensing.section.labelKey')}</span>
                        <span class="info-value mono type-field-label">{licenseInfo.shortCode}</span>
                    </div>
                {/if}
            </div>

            {#if !hasLicense && !managed}
                <div class="included">
                    <h3 class="included-title type-small-heading">{tString('licensing.section.includedTitle')}</h3>
                    <ul class="included-list">
                        {#each personalIncludes as item (item)}
                            <li>
                                <span class="included-glyph"><Icon name="check" size={14} aria-hidden="true" /></span>
                                <span>{item}</span>
                            </li>
                        {/each}
                    </ul>
                    <p class="commercial-line">{tString('licensing.section.commercialNeeded')}</p>
                </div>
            {/if}

            {#if !managed}
            <div class="actions">
                {#if hasLicense}
                    <Button variant="secondary" size="mini" onclick={handleManageLicense}
                        >{tString('licensing.section.manageKey')}</Button
                    >
                {:else}
                    <Button variant="secondary" size="mini" onclick={handleManageLicense}
                        >{tString('licensing.section.enterKey')}</Button
                    >
                    <Button variant="secondary" size="mini" onclick={handleBuyLicense}
                        >{tString('licensing.section.getLicense')}</Button
                    >
                {/if}
            </div>
            {/if}
        </SectionCard>
    {/if}
</SettingsSection>

<style>
    .loading-text {
        margin: 0;
    }

    /* No background/border/radius of its own: the wrapping SectionCard owns the
       card frame, so this is just the rows-plus-separator block inside it. */
    .license-info {
        margin-bottom: var(--spacing-md);
    }

    .license-info.last {
        margin-bottom: 0;
    }

    .managed {
        margin-bottom: var(--spacing-sm);
    }

    .managed p {
        margin: 0;
    }

    .managed-detail {
        color: var(--color-text-secondary);
    }

    .info-row {
        display: flex;
        justify-content: space-between;
        align-items: center;
        gap: var(--spacing-xl);
        padding: var(--spacing-sm) 0;
    }

    .info-row:not(:last-child) {
        border-bottom: 1px solid var(--color-border-subtle);
    }

    .info-label {
        color: var(--color-text-secondary);
        flex-shrink: 0;
    }

    .info-value {
        text-align: right;
    }

    .info-value.mono {
        font-family: var(--font-mono);
        letter-spacing: 0.02em;
    }

    .info-value.status-expired {
        color: var(--color-error);
    }

    .info-value.status-active {
        color: var(--color-toast-success-stripe);
    }

    .included {
        margin-bottom: var(--spacing-md);
    }

    .included-title {
        margin: 0 0 var(--spacing-xs);
    }

    .included-list {
        display: flex;
        flex-direction: column;
        gap: var(--spacing-xxs);
        margin: 0 0 var(--spacing-sm);
        padding: 0;
        list-style: none;
    }

    .included-list li {
        display: flex;
        align-items: center;
        gap: var(--spacing-xs);
    }

    .included-glyph {
        display: inline-flex;
        flex: none;
        color: var(--color-allow);
    }

    .commercial-line {
        margin: 0;
        color: var(--color-text-secondary);
    }

    .actions {
        display: flex;
        flex-wrap: wrap;
        gap: var(--spacing-sm);
    }
</style>
