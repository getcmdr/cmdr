<script lang="ts">
    import { onMount } from 'svelte'
    import SettingsSection from '../components/SettingsSection.svelte'
    import SettingRow from '../components/SettingRow.svelte'
    import SettingSwitch from '../components/SettingSwitch.svelte'
    import SettingToggleGroup from '../components/SettingToggleGroup.svelte'
    import SettingRadioGroup from '../components/SettingRadioGroup.svelte'
    import SettingSelect from '../components/SettingSelect.svelte'
    import SettingColorSwatchPicker from '../components/SettingColorSwatchPicker.svelte'
    import SettingTextInput from '../components/SettingTextInput.svelte'
    import SectionCard from '#lib/ui/SectionCard.svelte'
    import LinkButton from '#lib/ui/LinkButton.svelte'
    import { getSettingDefinition, getSetting, setSetting, onSpecificSettingChange } from '#lib/settings/index.js'
    import { createShouldShow, anyVisible } from '#lib/settings/settings-search.js'
    import { openAppearanceSettings } from '#lib/tauri-commands/index.js'
    import { systemStrings } from '#lib/system-strings.svelte.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { trackLanguageChanged } from '#lib/intl/language-analytics.js'
    import { disabledNoteId } from '#lib/settings/settings-window.js'
    import { isSettingLocked } from '#lib/managed-policy/managed-policy.svelte.js'
    import { hasColorMix } from '#lib/utils/webkit-compat.js'
    import { useThemeAnswers } from '#lib/theme/theme-state.svelte.js'
    import type { ThemeList, ThemeProblem } from '#lib/ipc/bindings.js'
    import ThemeSelect from './ThemeSelect.svelte'
    import ThemeStatusLine from './ThemeStatusLine.svelte'

    interface Props {
        searchQuery: string
    }

    const { searchQuery }: Props = $props()

    const shouldShow = $derived(createShouldShow(searchQuery))

    // Definitions for rendering (with fallbacks for type safety)
    const languageDef = getSettingDefinition('appearance.language') ?? { label: '', description: '' }
    const themeModeDef = getSettingDefinition('theme.mode') ?? { label: '', description: '' }
    const themeActiveDef = getSettingDefinition('theme.active') ?? { label: '', description: '' }
    const appColorDef = getSettingDefinition('appearance.appColor') ?? { label: '', description: '' }
    const sizeColorsDef = getSettingDefinition('appearance.sizeColors') ?? { label: '', description: '' }
    const dateColorsDef = getSettingDefinition('appearance.dateColors') ?? { label: '', description: '' }
    const dateTimeDef = getSettingDefinition('appearance.dateTimeFormat') ?? { label: '', description: '' }
    const stripedRowsDef = getSettingDefinition('listing.stripedRows') ?? { label: '', description: '' }
    const tintLocalDef = getSettingDefinition('appearance.tintLocal') ?? { label: '', description: '' }
    const tintSmbDef = getSettingDefinition('appearance.tintSmb') ?? { label: '', description: '' }
    const tintMtpDef = getSettingDefinition('appearance.tintMtp') ?? { label: '', description: '' }

    // App color state
    let appColorValue = $state(getSetting('appearance.appColor'))

    onMount(() => {
        return onSpecificSettingChange('appearance.appColor', (newValue) => {
            appColorValue = newValue
        })
    })

    // The theme. Below Safari 16.4 themes can't apply, so the row turns off with a note naming
    // the update. A theme that sets `accent` or forces `appearance` locks those rows with "Set by
    // your theme"; a managed policy's own lock (and note) wins in `SettingRow`, and the theme
    // module already answers `null` under a policy pin, a missing mode, or forced colors.
    const themeAnswers = useThemeAnswers()
    let themeListProblems = $state<ThemeProblem[]>([])
    const setByTheme = tString('settings.theme.setByTheme')
    const modeSetByTheme = $derived(themeAnswers.forcedAppearance !== null && !isSettingLocked('theme.mode'))
    const accentSetByTheme = $derived(themeAnswers.accent !== null && !isSettingLocked('appearance.appColor'))
    const themeAccentHex = $derived(themeAnswers.accent?.kind === 'color' ? themeAnswers.accent.hex : null)
    // What the App color radios show as picked: the theme's choice while it sets one.
    const shownAppColor = $derived(
        themeAnswers.accent === null ? appColorValue : themeAnswers.accent.kind === 'system' ? 'system' : 'theme',
    )

    // Fixed date-format token example, locale-independent (matches the registry
    // default). Not user copy, so it isn't catalogued.
    const DATE_FORMAT_PLACEHOLDER = 'YYYY-MM-DD HH:mm'

    // Format-help rows: the TOKEN is a fixed, locale-independent code literal
    // (not copy, so it stays here, not in the catalog); only the human-readable
    // hint after it is translated. Keeping tokens in script also keeps them out
    // of the no-raw-string lint's text-node scan.
    const FORMAT_HELP_ROWS = [
        { token: 'YYYY', descKey: 'settings.appearance.formatHelpYear' },
        { token: 'MM', descKey: 'settings.appearance.formatHelpMonth' },
        { token: 'DD', descKey: 'settings.appearance.formatHelpDay' },
        { token: 'HH', descKey: 'settings.appearance.formatHelpHour' },
        { token: 'mm', descKey: 'settings.appearance.formatHelpMinute' },
        { token: 'ss', descKey: 'settings.appearance.formatHelpSecond' },
    ] as const

    // Custom date format state
    let customFormat = $state(getSetting('appearance.customDateTimeFormat'))
    let showFormatHelp = $state(false)

    // Live preview of date format
    function formatPreview(format: string): string {
        const now = new Date()
        try {
            return format
                .replace('YYYY', String(now.getFullYear()))
                .replace('MM', String(now.getMonth() + 1).padStart(2, '0'))
                .replace('DD', String(now.getDate()).padStart(2, '0'))
                .replace('HH', String(now.getHours()).padStart(2, '0'))
                .replace('mm', String(now.getMinutes()).padStart(2, '0'))
                .replace('ss', String(now.getSeconds()).padStart(2, '0'))
        } catch {
            return tString('settings.appearance.dateInvalidFormat')
        }
    }

</script>

<SettingsSection title={tString('settings.section.colorsAndFormats')}>
    {#if anyVisible(shouldShow, 'appearance.language')}
        <SectionCard label={tString('settings.appearance.card.language')}>
            {#if shouldShow('appearance.language')}
                <SettingRow
                    id="appearance.language"
                    label={languageDef.label}
                    description={languageDef.description}
                    {searchQuery}
                >
                    <SettingSelect
                        id="appearance.language"
                        onPicked={(value: string) => { trackLanguageChanged('settings', value); }}
                    />
                </SettingRow>
            {/if}
        </SectionCard>
    {/if}

    {#if anyVisible(shouldShow, 'theme.active', 'theme.mode', 'appearance.appColor')}
        <SectionCard label={tString('settings.appearance.card.theme')}>
            {#if shouldShow('theme.active')}
                <SettingRow
                    id="theme.active"
                    label={themeActiveDef.label}
                    description={themeActiveDef.description}
                    disabled={!hasColorMix}
                    disabledNote={tString('settings.theme.unsupported')}
                    {searchQuery}
                >
                    <ThemeSelect
                        ariaLabel={themeActiveDef.label}
                        disabled={!hasColorMix || isSettingLocked('theme.active')}
                        ariaDescribedBy={!hasColorMix || isSettingLocked('theme.active')
                            ? disabledNoteId('theme.active')
                            : undefined}
                        onList={(list: ThemeList) => {
                            themeListProblems = list.problems
                        }}
                    />
                </SettingRow>
                {#if hasColorMix}
                    <ThemeStatusLine
                        theme={themeAnswers.theme}
                        notes={themeAnswers.notes}
                        listProblems={themeListProblems}
                    />
                {/if}
            {/if}

            {#if shouldShow('theme.mode')}
                <SettingRow
                    id="theme.mode"
                    label={themeModeDef.label}
                    description={themeModeDef.description}
                    disabled={modeSetByTheme}
                    disabledNote={setByTheme}
                    {searchQuery}
                >
                    <SettingToggleGroup
                        id="theme.mode"
                        disabled={modeSetByTheme}
                        ariaDescribedBy={modeSetByTheme ? disabledNoteId('theme.mode') : undefined}
                    />
                </SettingRow>
            {/if}

            {#if shouldShow('appearance.appColor')}
                <SettingRow
                    id="appearance.appColor"
                    label={appColorDef.label}
                    description=""
                    disabled={accentSetByTheme}
                    disabledNote={setByTheme}
                    {searchQuery}
                >
            {#snippet descriptionContent()}
                {tString('settings.appearance.appColorHintPrefix')}
                <LinkButton onclick={() => void openAppearanceSettings()}
                    >{tString('settings.appearance.appColorHintLink', {
                        systemSettings: systemStrings.systemSettings,
                        appearance: systemStrings.appearance,
                    })}</LinkButton
                >.
            {/snippet}
            <div
                class="app-color-options"
                role="radiogroup"
                aria-label={appColorDef.label}
                aria-disabled={accentSetByTheme || undefined}
                aria-describedby={accentSetByTheme ? disabledNoteId('appearance.appColor') : undefined}
            >
                <label class="app-color-option">
                    <!-- eslint-disable-next-line cmdr/prefer-ui-primitive -- Bespoke color-swatch picker: each option is a visual swatch (with the system one a click-through to System Settings), which a plain RadioGroup option list can't express; already keyboard-accessible via the labelled radios. -->
                    <input
                        type="radio"
                        class="focus-ring"
                        name="appColor"
                        value="system"
                        disabled={accentSetByTheme}
                        checked={shownAppColor === 'system'}
                        onchange={() => {
                            appColorValue = 'system'
                            setSetting('appearance.appColor', 'system')
                        }}
                    />
                    <!-- The system swatch doubles as a click-through to
                         System Settings › Appearance (where the user actually
                         changes the underlying color). No visual cue by
                         intent — discoverable, not advertised.
                         `stopPropagation` keeps the click from also flipping
                         the surrounding radio. -->
                    <span
                        class="color-swatch system-swatch"
                        role="button"
                        tabindex="-1"
                        aria-label={tString('settings.appearance.themeColorSwatchAria')}
                        onclick={(e: MouseEvent) => {
                            e.preventDefault()
                            e.stopPropagation()
                            void openAppearanceSettings()
                        }}
                        onkeydown={() => {}}
                    ></span>
                    <span>{tString('settings.appearance.appColor.opt.system')}</span>
                </label>
                <label class="app-color-option">
                    <!-- eslint-disable-next-line cmdr/prefer-ui-primitive -- Bespoke color-swatch picker: each option is a visual swatch, which a plain RadioGroup option list can't express; already keyboard-accessible via the labelled radios. -->
                    <input
                        type="radio"
                        class="focus-ring"
                        name="appColor"
                        value="cmdr-gold"
                        disabled={accentSetByTheme}
                        checked={shownAppColor === 'cmdr-gold'}
                        onchange={() => {
                            appColorValue = 'cmdr-gold'
                            setSetting('appearance.appColor', 'cmdr-gold')
                        }}
                    />
                    <span class="color-swatch gold-swatch"></span>
                    <span>{tString('settings.appearance.appColor.opt.cmdrGold')}</span>
                </label>
                {#if themeAccentHex !== null}
                    <label class="app-color-option">
                        <!-- eslint-disable-next-line cmdr/prefer-ui-primitive -- The same bespoke swatch picker as its siblings: this read-only option shows the theme's accent while the theme sets it. -->
                        <input type="radio" class="focus-ring" name="appColor" value="theme" disabled checked />
                        <span class="color-swatch" style:background-color={themeAccentHex}></span>
                        <span>{tString('settings.theme.accentFromTheme')}</span>
                    </label>
                {/if}
            </div>
                </SettingRow>
            {/if}
        </SectionCard>
    {/if}

    {#if anyVisible(shouldShow, 'appearance.sizeColors', 'appearance.dateColors', 'listing.stripedRows')}
        <SectionCard label={tString('settings.appearance.card.colorsAndStripes')}>
            {#if shouldShow('appearance.sizeColors')}
                <SettingRow
                    id="appearance.sizeColors"
                    label={sizeColorsDef.label}
                    description={sizeColorsDef.description}
                    {searchQuery}
                >
                    <SettingToggleGroup id="appearance.sizeColors" />
                </SettingRow>
            {/if}

            {#if shouldShow('appearance.dateColors')}
                <SettingRow
                    id="appearance.dateColors"
                    label={dateColorsDef.label}
                    description={dateColorsDef.description}
                    {searchQuery}
                >
                    <SettingToggleGroup id="appearance.dateColors" />
                </SettingRow>
            {/if}

            {#if shouldShow('listing.stripedRows')}
                <SettingRow
                    id="listing.stripedRows"
                    label={stripedRowsDef.label}
                    description={stripedRowsDef.description}
                    {searchQuery}
                >
                    <SettingSwitch id="listing.stripedRows" />
                </SettingRow>
            {/if}
        </SectionCard>
    {/if}

    {#if anyVisible(shouldShow, 'appearance.dateTimeFormat', 'appearance.customDateTimeFormat')}
        <SectionCard label={tString('settings.appearance.card.dateAndTime')}>
            {#if shouldShow('appearance.dateTimeFormat') || shouldShow('appearance.customDateTimeFormat')}
                <SettingRow
                    id="appearance.dateTimeFormat"
                    label={dateTimeDef.label}
                    description={dateTimeDef.description}
                    {searchQuery}
                >
                <SettingRadioGroup id="appearance.dateTimeFormat">
                    {#snippet customContent(value)}
                        {#if value === 'custom'}
                            <div class="custom-format">
                                <SettingTextInput
                                    id="appearance.customDateTimeFormat"
                                    mono
                                    containerStyle="width: 180px"
                                    onValueChange={(value: string) => {
                                        customFormat = value
                                    }}
                                    placeholder={DATE_FORMAT_PLACEHOLDER /* eslint-disable-line cmdr/no-raw-user-facing-string -- date-format tokens, the same in every language */}
                                    ariaLabel={tString('settings.appearance.dateTimeFormat.label')}
                                />
                                <div class="format-preview">
                                    {tString('settings.appearance.datePreviewLabel')}
                                    <strong>{formatPreview(customFormat)}</strong>
                                </div>
                                <span class="help-toggle-wrapper">
                                    <LinkButton onclick={() => (showFormatHelp = !showFormatHelp)}>
                                        {showFormatHelp
                                            ? tString('settings.appearance.hideFormatHelp')
                                            : tString('settings.appearance.showFormatHelp')}
                                    </LinkButton>
                                </span>
                                {#if showFormatHelp}
                                    <div class="format-help">
                                        <h4 class="type-panel-title">{tString('settings.appearance.formatPlaceholdersTitle')}</h4>
                                        <ul>
                                            {#each FORMAT_HELP_ROWS as row (row.token)}
                                                <li><code>{row.token}</code>: {tString(row.descKey)}</li>
                                            {/each}
                                        </ul>
                                    </div>
                                {/if}
                            </div>
                        {/if}
                    {/snippet}
                </SettingRadioGroup>
                </SettingRow>
            {/if}
        </SectionCard>
    {/if}

    {#if anyVisible(shouldShow, 'appearance.tintLocal', 'appearance.tintSmb', 'appearance.tintMtp', 'appearance.volumeColors')}
        <SectionCard label={tString('settings.appearance.card.paneTints')}>
            <p class="tint-group-description">
                {tString('settings.appearance.tintGroupDescription')}
                {#if shouldShow('appearance.volumeColors')}
                    <!-- Picked per volume in the volume switcher, so there's no control for it here. -->
                    <br />{tString('settings.appearance.volumeColors.description')}
                {/if}
            </p>
            {#if shouldShow('appearance.tintLocal')}
                <SettingRow
                    id="appearance.tintLocal"
                    label={tintLocalDef.label}
                    description={tintLocalDef.description}
                    {searchQuery}
                >
                    <SettingColorSwatchPicker id="appearance.tintLocal" label={tintLocalDef.label} />
                </SettingRow>
            {/if}
            {#if shouldShow('appearance.tintSmb')}
                <SettingRow
                    id="appearance.tintSmb"
                    label={tintSmbDef.label}
                    description={tintSmbDef.description}
                    {searchQuery}
                >
                    <SettingColorSwatchPicker id="appearance.tintSmb" label={tintSmbDef.label} />
                </SettingRow>
            {/if}
            {#if shouldShow('appearance.tintMtp')}
                <SettingRow
                    id="appearance.tintMtp"
                    label={tintMtpDef.label}
                    description={tintMtpDef.description}
                    {searchQuery}
                >
                    <SettingColorSwatchPicker id="appearance.tintMtp" label={tintMtpDef.label} />
                </SettingRow>
            {/if}
        </SectionCard>
    {/if}
</SettingsSection>

<style>
    .app-color-options {
        display: flex;
        flex-direction: column;
        gap: var(--spacing-xs);
    }

    .app-color-option {
        display: flex;
        align-items: center;
        gap: var(--spacing-sm);
        padding: var(--spacing-xs) 0;
        cursor: default;
    }

    .app-color-option input[type='radio'] {
        appearance: none;
        width: 16px;
        height: 16px;
        min-width: 16px;
        border: 2px solid var(--color-border-strong);
        border-radius: var(--radius-full);
        background: var(--color-bg-primary);
        margin: 0;
        flex-shrink: 0;
        transition: all var(--transition-base);
    }

    .app-color-option input[type='radio']:checked {
        border-color: var(--color-accent);
        background: var(--color-accent);
        box-shadow: inset 0 0 0 3px var(--color-bg-primary);
    }

    .color-swatch {
        width: 24px;
        height: 14px;
        min-width: 24px;
        border-radius: var(--radius-sm);
        flex-shrink: 0;
        border: 1px solid var(--color-border);
    }

    .system-swatch {
        background-color: var(--color-system-accent);
    }

    .gold-swatch {
        background-color: var(--color-cmdr-gold);
    }

    .custom-format {
        display: flex;
        flex-direction: column;
        gap: var(--spacing-xs);
    }

    .format-preview {
        color: var(--color-text-secondary);
    }

    .format-preview strong {
        font-family: var(--font-mono);
    }

    .help-toggle-wrapper {
        align-self: flex-start;
    }

    .format-help {
        background: var(--color-bg-secondary);
        border-radius: var(--radius-sm);
        padding: var(--spacing-sm);
    }

    .format-help h4 {
        margin: 0 0 var(--spacing-xs);
    }

    .format-help ul {
        margin: 0;
        padding-left: var(--spacing-md);
    }

    .format-help li {
        margin-bottom: var(--spacing-xxs);
    }

    .format-help code {
        background: var(--color-bg-tertiary);
        padding: 1px var(--spacing-xs);
        border-radius: var(--radius-xs);
        font-family: var(--font-mono);
    }

    /* Intro line above the tint pickers, inside the "Pane tints" card.
       The card's `<h3>` (from `SectionCard`) supplies the group heading; this
       `<p>` is the explanatory sub-line. No top margin so it hugs the heading. */
    .tint-group-description {
        color: var(--color-text-secondary);
        margin: 0 0 var(--spacing-sm);
    }
</style>
