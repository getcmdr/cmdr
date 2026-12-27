<script lang="ts">
    import type { Snippet } from 'svelte'
    import Button from '#lib/ui/Button.svelte'
    import Icon from '#lib/ui/Icon.svelte'
    import LinkButton from '#lib/ui/LinkButton.svelte'
    import TextInput from '#lib/ui/TextInput.svelte'
    import KeyValueList from '#lib/ui/KeyValueList.svelte'
    import type { KeyValueRow } from '#lib/ui/key-value-list-types'
    import type { CustomHeaderProblem } from '#lib/ipc/bindings.js'
    import Combobox, { type ComboboxItem } from '#lib/ui/Combobox.svelte'
    import SettingPasswordInput from '#lib/settings/components/SettingPasswordInput.svelte'
    import { openExternalUrl } from '#lib/tauri-commands/index.js'
    import { getAppLogger } from '#lib/logging/logger.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import Trans from '#lib/intl/Trans.svelte'
    import { buildSetupPlan } from './provider-setup-plan'
    import type { ProviderSetupController } from './provider-setup.svelte'

    /**
     * The numbered "how to set this provider up" list, shared by the onboarding wizard's AI
     * step and Settings › AI › Provider. Each step carries a marker that starts as its
     * number and flips to a checkmark once the step is satisfied.
     *
     * Which steps appear, and in which order, comes from `buildSetupPlan(preset)`; this file
     * owns only the wording and the controls. Copy branches on a literal message key rather
     * than one looked up from the plan, so `desktop-i18n-source` can still
     * match every `<tag>` to its snippet.
     *
     * The connection status is NOT rendered here: the two surfaces show it differently (the
     * wizard as a quiet line, Settings as a row with a recheck button), so each owns that
     * block and this one stays presentation the two genuinely share.
     */
    interface Props {
        controller: ProviderSetupController
        /** Prefixes the DOM ids this renders, so two surfaces can't collide. */
        idPrefix: string
    }

    const { controller, idPrefix }: Props = $props()
    const log = getAppLogger('ai-provider-setup')

    const preset = $derived(controller.preset)
    const steps = $derived(preset ? buildSetupPlan(preset) : [])
    const modelComboboxItems = $derived<ComboboxItem[]>(controller.models.map((m) => ({ value: m, label: m })))
    const modelPlaceholder = $derived(
        preset?.defaultModel
            ? tString('onboarding.cloudSetup.modelPlaceholderExample', { model: preset.defaultModel })
            : tString('onboarding.cloudSetup.modelPlaceholder'),
    )
    const apiKeyPlaceholder = $derived(
        controller.keyIsSet
            ? tString('onboarding.cloudSetup.apiKeyPlaceholder.saved')
            : controller.providerId === 'openai'
              ? tString('onboarding.cloudSetup.apiKeyPlaceholder.openai')
              : controller.providerId === 'anthropic'
                ? tString('onboarding.cloudSetup.apiKeyPlaceholder.anthropic')
                : tString('onboarding.cloudSetup.apiKeyPlaceholder.generic'),
    )

    /** Each refusal's sentence, keyed literally so `desktop-i18n-source` sees every key. */
    function headerProblemText(problem: CustomHeaderProblem): string {
        switch (problem) {
            case 'missingName':
                return tString('onboarding.cloudSetup.headers.problem.missingName')
            case 'invalidName':
                return tString('onboarding.cloudSetup.headers.problem.invalidName')
            case 'missingValue':
                return tString('onboarding.cloudSetup.headers.problem.missingValue')
            case 'invalidValue':
                return tString('onboarding.cloudSetup.headers.problem.invalidValue')
            case 'reserved':
                return tString('onboarding.cloudSetup.headers.problem.reserved')
            case 'duplicate':
                return tString('onboarding.cloudSetup.headers.problem.duplicate')
            case 'authorizationWithApiKey':
                return tString('onboarding.cloudSetup.headers.problem.authorizationWithApiKey')
        }
    }

    const headerListRows = $derived<KeyValueRow[]>(
        controller.headerRows.map((row) => ({
            id: row.id,
            name: row.name,
            value: row.value,
            valuePlaceholder: row.kept ? tString('onboarding.cloudSetup.headers.savedPlaceholder') : undefined,
            error: row.problem ? headerProblemText(row.problem) : undefined,
        })),
    )

    function openUrl(url: string): void {
        if (!url) return
        void openExternalUrl(url).catch((error: unknown) => {
            log.warn('openExternalUrl({url}) failed: {error}', { url, error })
        })
    }

    /** A step's marker shows a checkmark once the thing it asks for is in place. */
    function isDone(stepId: string): boolean {
        switch (stepId) {
            case 'endpoint':
                return controller.baseUrl.trim() !== ''
            case 'apiKey':
                return controller.isConnected
            case 'model':
                return controller.model.trim() !== ''
            // Link steps can't be verified from here, so they read as done: they're
            // directions, not something the app can confirm.
            default:
                return true
        }
    }
</script>

<ol class="setup-steps">
    {#each steps as step (step.id)}
        <li class="setup-step" class:done={isDone(step.id)}>
            <span class="step-marker type-group-heading" aria-hidden="true">
                {#if isDone(step.id)}
                    <Icon name="check" size={14} />
                {/if}
            </span>
            <div class="step-body">
                {#if step.kind === 'link'}
                    {@const url = step.url}
                    {#snippet stepLink(children: Snippet)}<LinkButton
                            href={url}
                            target="_blank"
                            rel="noopener noreferrer"
                            onclick={(event: MouseEvent) => {
                                event.preventDefault()
                                openUrl(url)
                            }}>{@render children()}</LinkButton
                        >{/snippet}
                    <span class="step-label">
                        {#if step.id === 'signup'}
                            <Trans
                                key="onboarding.cloudSetup.step.signup"
                                snippets={{ signupLink: stepLink }}
                                params={{ provider: preset?.name ?? '' }}
                            />
                        {:else if step.id === 'createKey'}
                            <Trans key="onboarding.cloudSetup.step.createKey" snippets={{ keyLink: stepLink }} />
                        {:else if step.id === 'install'}
                            <Trans
                                key="onboarding.cloudSetup.step.install"
                                snippets={{ installLink: stepLink }}
                                params={{ provider: preset?.name ?? '' }}
                            />
                        {:else if step.id === 'ollamaModel'}
                            <Trans key="onboarding.cloudSetup.step.ollamaModel" snippets={{ libraryLink: stepLink }} />
                        {:else}
                            <Trans key="onboarding.cloudSetup.step.lmStudioServer" snippets={{ serverLink: stepLink }} />
                        {/if}
                    </span>
                {:else if step.kind === 'endpoint'}
                    <label class="step-label" for={`${idPrefix}-base-url`}
                        >{tString('onboarding.cloudSetup.step.endpoint')}</label
                    >
                    <TextInput
                        id={`${idPrefix}-base-url`}
                        type="url"
                        value={controller.baseUrl}
                        oninput={(event: Event) => {
                            controller.saveBaseUrl((event.currentTarget as HTMLInputElement).value)
                        }}
                        placeholder={tString('onboarding.cloudSetup.step.endpointPlaceholder')}
                        autocomplete="off"
                        spellcheck={false}
                    />
                    {@const endpointHintKey = step.hintKey}
                    {#if endpointHintKey}
                        <p class="step-hint type-caption">{tString(endpointHintKey)}</p>
                    {/if}
                    {#if controller.supportsCustomHeaders}
                        <div class="custom-headers">
                            <span class="step-label" id={`${idPrefix}-headers-title`}
                                >{tString('onboarding.cloudSetup.headers.title')}</span
                            >
                            <p class="step-hint type-caption">{tString('onboarding.cloudSetup.headers.hint')}</p>
                            <div role="group" aria-labelledby={`${idPrefix}-headers-title`}>
                                <KeyValueList
                                    idPrefix={`${idPrefix}-headers`}
                                    rows={headerListRows}
                                    onchange={(rows: KeyValueRow[]) => {
                                        controller.handleHeadersChange(rows)
                                    }}
                                    newRowId={() => controller.newHeaderRowId()}
                                    nameLabel={tString('onboarding.cloudSetup.headers.nameLabel')}
                                    valueLabel={tString('onboarding.cloudSetup.headers.valueLabel')}
                                    namePlaceholder={tString('onboarding.cloudSetup.headers.namePlaceholder')}
                                    valuePlaceholder={tString('onboarding.cloudSetup.headers.valuePlaceholder')}
                                    addLabel={tString('onboarding.cloudSetup.headers.add')}
                                    removeLabel={(name: string) =>
                                        name.trim() === ''
                                            ? tString('onboarding.cloudSetup.headers.removeUnnamed')
                                            : tString('onboarding.cloudSetup.headers.remove', { name: name.trim() })}
                                    showValueLabel={tString('settings.control.showValue')}
                                    hideValueLabel={tString('settings.control.hideValue')}
                                    secretValues
                                />
                            </div>
                            {#if controller.headersError}
                                {@const headersError = controller.headersError}
                                <p class="step-hint type-caption headers-error" role="status">
                                    {headersError.title}
                                    {#if headersError.body}{headersError.body}{/if}
                                </p>
                            {/if}
                        </div>
                    {/if}
                {:else if step.kind === 'apiKey'}
                    <!-- A span, not a label: `SettingPasswordInput` owns its input's id, so a
                         `for` here would point at nothing. The field carries its own aria-label. -->
                    <span class="step-label">{tString('onboarding.cloudSetup.step.pasteKey')}</span>
                    <SettingPasswordInput
                        id="ai.cloudProviderConfigs"
                        placeholder={apiKeyPlaceholder}
                        ariaLabel={tString('onboarding.cloudSetup.apiKeyAria')}
                        value={controller.apiKey}
                        onchange={(value: string) => { controller.handleApiKeyChange(value); }}
                    />
                    {#if controller.keyIsSet}
                        <div class="step-actions">
                            <Button
                                size="mini"
                                onclick={() => {
                                    void controller.removeApiKey()
                                }}>{tString('onboarding.cloudSetup.removeKey')}</Button
                            >
                        </div>
                    {/if}
                {:else}
                    <span class="step-label">{tString('onboarding.cloudSetup.step.pickModel')}</span>
                    <Combobox
                        items={modelComboboxItems}
                        inputValue={controller.model}
                        onInputValueChange={(value: string) => { controller.saveModel(value); }}
                        loading={controller.isChecking}
                        placeholder={modelPlaceholder}
                        ariaLabel={tString('onboarding.cloudSetup.modelAria')}
                    />
                    {@const modelHintKey = step.hintKey}
                    {#if modelHintKey}
                        <p class="step-hint type-caption">{tString(modelHintKey)}</p>
                    {/if}
                {/if}
            </div>
        </li>
    {/each}
</ol>

<style>
    .setup-steps {
        list-style: none;
        margin: 0;
        padding: 0;
        display: flex;
        flex-direction: column;
        gap: var(--spacing-md);
        counter-reset: setup-step;
    }

    .setup-step {
        display: grid;
        grid-template-columns: 24px 1fr;
        gap: var(--spacing-sm);
        align-items: start;
        counter-increment: setup-step;
    }

    .step-marker {
        display: inline-flex;
        align-items: center;
        justify-content: center;
        width: 22px;
        height: 22px;
        border-radius: var(--radius-full);
        background: var(--color-bg-tertiary);
        line-height: var(--font-line-height-flat);
    }

    .step-marker::before {
        content: counter(setup-step);
    }

    .setup-step.done .step-marker {
        /* Tinted bg + check icon in the allow color. Keep contrast over neutral text
           bg primary; the icon is decorative (the step status is also conveyed by the
           bolder body text), so we don't need a 4.5:1 token-pair. */
        background: transparent;
        color: var(--color-allow);
        border: 1px solid var(--color-allow);
    }

    .setup-step.done .step-marker::before {
        content: '';
    }

    .step-body {
        display: flex;
        flex-direction: column;
        gap: var(--spacing-xs);
        min-width: 0;
    }


    .step-actions {
        display: flex;
    }

    .custom-headers {
        display: flex;
        flex-direction: column;
        gap: var(--spacing-xs);
        margin-top: var(--spacing-sm);
    }

    .headers-error {
        color: var(--color-error-text);
    }

    .step-hint {
        margin: 0;
    }
</style>
