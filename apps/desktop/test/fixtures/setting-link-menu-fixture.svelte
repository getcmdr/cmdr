<!--
  Test-only host for `src/lib/settings/components/setting-link-menu.svelte.test.ts` and the axe
  suite: setting rows inside the link menu, as `SettingsContent` holds them, beside something that
  isn't a setting.
-->
<script lang="ts">
    import SettingLinkMenu from '#lib/settings/components/SettingLinkMenu.svelte'
    import SettingRow from '#lib/settings/components/SettingRow.svelte'

    interface Props {
        /** Whether "Ask for each drive" renders disabled, with its reason. */
        disabled?: boolean
        /** The full sentence under the row, or `undefined` for the short badge alone. */
        disabledNote?: string
    }

    const { disabled = false, disabledNote }: Props = $props()
</script>

<SettingLinkMenu>
    <SettingRow
        id="indexing.askForEachDrive"
        label="Ask for each drive"
        description=""
        {disabled}
        disabledReason="Off with drive indexing"
        {disabledNote}
    >
        <button type="button" data-test="control" {disabled}>Ask</button>
    </SettingRow>
    <SettingRow id="analytics.email" label="Your email" description="">
        <!-- eslint-disable-next-line cmdr/prefer-ui-primitive -- a bare text field is the point: its own edit menu has to win -->
        <input type="text" data-test="field" aria-label="Your email" />
    </SettingRow>
    <button type="button" data-test="outside">Not a setting</button>
</SettingLinkMenu>
