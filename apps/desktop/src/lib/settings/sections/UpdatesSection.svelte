<script lang="ts">
    import SettingsSection from '../components/SettingsSection.svelte'
    import SettingRow from '../components/SettingRow.svelte'
    import SettingSwitch from '../components/SettingSwitch.svelte'
    import { getSettingDefinition } from '#lib/settings/index.js'
    import { createShouldShow, anyVisible } from '#lib/settings/settings-search.js'
    import SectionCard from '#lib/ui/SectionCard.svelte'
    import Button from '#lib/ui/Button.svelte'
    import TextInput from '#lib/ui/TextInput.svelte'
    import { updateState, checkForUpdates } from '#lib/updates/updater.svelte.js'
    import UpdateStatusLine from '#lib/updates/UpdateStatusLine.svelte'
    import { createBetaEmailSignup } from './beta-email-signup.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { getManagedPolicyView } from '#lib/managed-policy/managed-policy.svelte.js'
    import ManagedPolicySummary from '#lib/managed-policy/ManagedPolicySummary.svelte'
    import DeleteAllDataDialog from './DeleteAllDataDialog.svelte'
    import { createDataWipeFlow } from './delete-all-data-flow.svelte'
    import DeleteFolderVisitsDialog from './DeleteFolderVisitsDialog.svelte'
    import { createFolderVisitsDelete } from './folder-visits-delete.svelte'
    import SettingsFileDialogs from '#lib/settings-file/SettingsFileDialogs.svelte'
    import {
        settingsFileFlow,
        startSettingsExport,
        startSettingsImport,
    } from '#lib/settings-file/settings-file-flow.svelte.js'
    import { revealSecurityLog } from '#lib/tauri-commands/index.js'
    import { getAppLogger } from '#lib/logging/logger.js'

    interface Props {
        searchQuery: string
    }

    const { searchQuery }: Props = $props()

    const shouldShow = $derived(createShouldShow(searchQuery))

    const autoCheckDef = getSettingDefinition('updates.autoCheck') ?? { label: '', description: '' }
    const whatsNewDef = getSettingDefinition('whatsNew.showOnUpdate') ?? { label: '', description: '' }
    const analyticsDef = getSettingDefinition('analytics.enabled') ?? { label: '', description: '' }
    const emailDef = getSettingDefinition('analytics.email') ?? { label: '', description: '' }
    const crashReportsDef = getSettingDefinition('updates.crashReports') ?? { label: '', description: '' }
    const errorReportsDef = getSettingDefinition('updates.errorReports') ?? { label: '', description: '' }
    const securityLogDef = getSettingDefinition('securityLog.enabled') ?? { label: '', description: '' }

    const folderVisitsDef = getSettingDefinition('folderVisits.enabled') ?? { label: '', description: '' }

    // Under the organization's `DisableUpdates` a check could only say so, so the button stays off and
    // the status line says why up front. A build already staged keeps its own line: it still applies.
    const updatesOff = $derived(getManagedPolicyView().updates.kind === 'disabled')
    const saysUpdatesOff = $derived(updatesOff && updateState.status === 'idle' && updateState.failure === null)
    const buttonDisabled = $derived(updateState.status !== 'idle' || updatesOff)
    const statusId = 'updates-check-status'

    // The beta contact email field: persists on every keystroke, subscribes on commit. The logic is
    // shared with the onboarding sheet's `StepBeta`, so both surfaces behave identically.
    const emailSignup = createBetaEmailSignup()

    function handleCheckForUpdates() {
        void checkForUpdates('settings')
    }

    async function handleShowSecurityLog() {
        const refusal = await revealSecurityLog()
        if (refusal !== null) {
            getAppLogger('settings').warn('Couldn’t show the security event log: {kind}', { kind: refusal.kind })
        }
    }

    const folderVisits = createFolderVisitsDelete()
    const dataWipe = createDataWipeFlow()
    const dataWipeDescriptionId = 'data-wipe-description'
    const settingsFileDescriptionId = 'settings-file-description'
</script>

<SettingsSection title={tString('settings.section.updatesAndPrivacy')}>
    <!-- Not searchable: it renders only on a managed Mac, and a static search entry would hit on
         every other one. A search hides it with the cards it doesn't match. -->
    {#if searchQuery.trim() === ''}
        <ManagedPolicySummary />
    {/if}
    {#if anyVisible(shouldShow, 'row:updates.checkForUpdates', 'updates.autoCheck', 'whatsNew.showOnUpdate')}
        <SectionCard label={tString('settings.updates.card.updates')}>
            <!-- Not a setting, so it carries a searchable-row id (`UpdatesSection.rows.ts`)
                 and rides the same `shouldShow` gate as the switches below it. -->
            {#if shouldShow('row:updates.checkForUpdates')}
                <div class="check-row">
                    <Button
                        variant="secondary"
                        size="mini"
                        onclick={handleCheckForUpdates}
                        disabled={buttonDisabled}
                        aria-describedby={statusId}
                    >
                        {tString('settings.updates.checkForUpdates')}
                    </Button>
                    <div class="status" id={statusId}>
                        {#if saysUpdatesOff}
                            <span class="status-text">{tString('updates.status.managedOff')}</span>
                        {:else}
                            <UpdateStatusLine update={updateState} />
                        {/if}
                    </div>
                </div>
            {/if}
            {#if shouldShow('updates.autoCheck')}
                <SettingRow
                    id="updates.autoCheck"
                    label={autoCheckDef.label}
                    description={autoCheckDef.description}
                    {searchQuery}
                >
                    <SettingSwitch id="updates.autoCheck" />
                </SettingRow>
            {/if}
            {#if shouldShow('whatsNew.showOnUpdate')}
                <SettingRow
                    id="whatsNew.showOnUpdate"
                    label={whatsNewDef.label}
                    description={whatsNewDef.description}
                    {searchQuery}
                >
                    <SettingSwitch id="whatsNew.showOnUpdate" />
                </SettingRow>
            {/if}
        </SectionCard>
    {/if}

    {#if anyVisible(shouldShow, 'analytics.enabled', 'analytics.email', 'updates.crashReports', 'updates.errorReports')}
        <SectionCard label={tString('settings.updates.card.privacyAndDataSharing')}>
            {#if shouldShow('analytics.enabled')}
                <SettingRow
                    id="analytics.enabled"
                    label={analyticsDef.label}
                    description={analyticsDef.description}
                    {searchQuery}
                >
                    <SettingSwitch id="analytics.enabled" />
                </SettingRow>
            {/if}
            {#if shouldShow('analytics.email')}
                <SettingRow
                    id="analytics.email"
                    label={emailDef.label}
                    description={emailDef.description}
                    {searchQuery}
                >
                    <TextInput
                        type="email"
                        size="compact"
                        placeholder={tString('settings.updates.emailPlaceholder')}
                        value={emailSignup.email}
                        oninput={emailSignup.handleInput}
                        onblur={emailSignup.handleBlur}
                        onkeydown={emailSignup.handleKeydown}
                        disabled={emailSignup.signupInFlight}
                        ariaLabel={emailDef.label}
                        autocomplete="email"
                        autocapitalize="off"
                        spellcheck={false}
                    />
                </SettingRow>
                {#if emailSignup.signupFeedback?.kind === 'success'}
                    <p class="type-small signup-feedback success" role="status">
                        {tString('settings.updates.emailConfirmHint')}
                    </p>
                {:else if emailSignup.signupFeedback?.kind === 'failure'}
                    <p class="type-small signup-feedback failure" role="status">
                        {tString('settings.updates.emailSignupError')}
                    </p>
                {/if}
                <p class="email-note type-small-note">
                    {tString('settings.updates.emailPrivacyNote')}
                </p>
            {/if}
            {#if shouldShow('updates.crashReports')}
                <SettingRow
                    id="updates.crashReports"
                    label={crashReportsDef.label}
                    description={crashReportsDef.description}
                    {searchQuery}
                >
                    <SettingSwitch id="updates.crashReports" />
                </SettingRow>
            {/if}
            {#if shouldShow('updates.errorReports')}
                <SettingRow
                    id="updates.errorReports"
                    label={errorReportsDef.label}
                    description={errorReportsDef.description}
                    {searchQuery}
                >
                    <SettingSwitch id="updates.errorReports" />
                </SettingRow>
            {/if}
        </SectionCard>
    {/if}

    {#if anyVisible(shouldShow, 'securityLog.enabled', 'row:updates.showSecurityLog')}
        <SectionCard label={tString('settings.updates.card.securityEvents')}>
            {#if shouldShow('securityLog.enabled')}
                <SettingRow
                    id="securityLog.enabled"
                    label={securityLogDef.label}
                    description={securityLogDef.description}
                    {searchQuery}
                >
                    <SettingSwitch id="securityLog.enabled" />
                </SettingRow>
            {/if}
            <!-- Not a setting: a searchable row (`UpdatesSection.rows.ts`). -->
            {#if shouldShow('row:updates.showSecurityLog')}
                <div class="card-button-row">
                    <Button variant="secondary" size="mini" onclick={() => void handleShowSecurityLog()}>
                        {tString('settings.securityLog.showInFinder')}
                    </Button>
                </div>
            {/if}
        </SectionCard>
    {/if}

    {#if anyVisible(shouldShow, 'folderVisits.enabled', 'row:updates.deleteFolderVisits')}
        <SectionCard label={tString('settings.updates.card.folderVisits')}>
            {#if shouldShow('folderVisits.enabled')}
                <SettingRow
                    id="folderVisits.enabled"
                    label={folderVisitsDef.label}
                    description={folderVisitsDef.description}
                    {searchQuery}
                >
                    <SettingSwitch id="folderVisits.enabled" />
                </SettingRow>
            {/if}
            <!-- Not a setting: a searchable row (`UpdatesSection.rows.ts`). It stays under a policy
                 that locks the switch off: what Cmdr kept before is still the person's to delete. -->
            {#if shouldShow('row:updates.deleteFolderVisits')}
                <div class="card-button-row">
                    <Button variant="secondary" size="mini" onclick={folderVisits.open}>
                        {tString('settings.folderVisits.delete')}
                    </Button>
                </div>
                {#if folderVisits.outcome === 'deleted'}
                    <p class="type-small signup-feedback success" role="status">
                        {tString('settings.folderVisits.deleted')}
                    </p>
                {:else if folderVisits.outcome === 'notAll'}
                    <p class="type-small signup-feedback failure" role="status">
                        {tString('settings.folderVisits.notAllDeleted')}
                    </p>
                {/if}
            {/if}
        </SectionCard>
    {/if}
    {#if folderVisits.asking}
        <DeleteFolderVisitsDialog
            isDeleting={folderVisits.deleting}
            onConfirm={() => void folderVisits.confirm()}
            onCancel={folderVisits.cancel}
        />
    {/if}

    <!-- The settings file: two actions, not settings, so searchable rows (`UpdatesSection.rows.ts`). -->
    {#if anyVisible(shouldShow, 'row:updates.exportSettings', 'row:updates.importSettings')}
        <SectionCard label={tString('settings.settingsFile.card')}>
            <div class="action-row">
                <p class="action-description" id={settingsFileDescriptionId}>
                    {tString('settings.settingsFile.description')}
                </p>
                <div class="action-buttons">
                    {#if shouldShow('row:updates.exportSettings')}
                        <Button
                            variant="secondary"
                            size="mini"
                            disabled={settingsFileFlow.busy}
                            aria-describedby={settingsFileDescriptionId}
                            onclick={() => void startSettingsExport()}
                        >
                            {tString('settings.settingsFile.exportButton')}
                        </Button>
                    {/if}
                    {#if shouldShow('row:updates.importSettings')}
                        <Button
                            variant="secondary"
                            size="mini"
                            disabled={settingsFileFlow.busy}
                            aria-describedby={settingsFileDescriptionId}
                            onclick={() => void startSettingsImport()}
                        >
                            {tString('settings.settingsFile.importButton')}
                        </Button>
                    {/if}
                </div>
            </div>
        </SectionCard>
    {/if}
    <SettingsFileDialogs />

    <!-- "Delete all Cmdr data": an action, not a setting, so a searchable row (`UpdatesSection.rows.ts`). -->
    {#if shouldShow('row:updates.deleteAllData')}
        <SectionCard label={tString('settings.dataWipe.card')}>
            <div class="action-row">
                <p class="action-description" id={dataWipeDescriptionId}>
                    {tString('settings.dataWipe.description')}
                </p>
                <Button
                    variant="secondary"
                    size="mini"
                    disabled={dataWipe.opening}
                    aria-describedby={dataWipeDescriptionId}
                    onclick={() => void dataWipe.open()}
                >
                    {tString('settings.dataWipe.button')}
                </Button>
            </div>
        </SectionCard>
    {/if}
    {#if dataWipe.view}
        <DeleteAllDataDialog
            view={dataWipe.view}
            onConfirm={() => void dataWipe.confirm()}
            onCancel={dataWipe.cancel}
            onQuit={() => void dataWipe.quit()}
        />
    {/if}
</SettingsSection>

<style>
    .check-row {
        display: flex;
        flex-direction: column;
        gap: var(--spacing-xs);
        margin-bottom: var(--spacing-md);
    }

    .status {
        display: flex;
        flex-direction: column;
        gap: var(--spacing-xs);
        color: var(--color-text-secondary);
        min-height: 1.4em;
    }

    .signup-feedback {
        margin: var(--spacing-xs) 0 0;
    }

    .signup-feedback.success {
        color: var(--color-toast-success-stripe);
    }

    .signup-feedback.failure {
        color: var(--color-text-primary);
    }

    .card-button-row {
        margin-top: var(--spacing-sm);
    }

    .action-row {
        display: flex;
        flex-direction: column;
        align-items: flex-start;
        gap: var(--spacing-sm);
    }

    .action-description {
        margin: 0;
        color: var(--color-text-secondary);
    }

    .action-buttons {
        display: flex;
        flex-wrap: wrap;
        gap: var(--spacing-sm);
    }

    .email-note {
        margin: var(--spacing-xs) 0 var(--spacing-md);
    }
</style>
