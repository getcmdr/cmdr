<script lang="ts">
    /**
     * The add form's address input while SFTP is selected and the person's `~/.ssh/config` names
     * servers: the same field, offering those names (#194). `ServerFormFields` renders its plain
     * input otherwise, so nobody without a config sees an arrow onto an empty list.
     *
     * ❗ **A name typed out counts as picked.** `ssh testbox` is how the person says it, so typing
     * `testbox` and pressing Return has to fill the form rather than look up a host called `testbox`.
     * It fills on the way out (Return, or leaving the field), ❌ never mid-word: `m1` may be the
     * start of `m1mbp`. And only for text typed since the last fill, or a name that IS its address
     * would undo an edit to the username each time the field lost focus.
     */
    import Combobox from '#lib/ui/Combobox.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import type { SshConfigHost } from '#lib/ipc/bindings.js'
    import { sshHostItems, sshHostNamed } from './ssh-hosts'

    interface Props {
        value: string
        hosts: readonly SshConfigHost[]
        disabled: boolean
        invalid: boolean
        describedBy?: string
        onTyped: (address: string) => void
        /** A name was picked, or typed out in full: fill the form from it. */
        onHost: (host: SshConfigHost) => void
        inputElement?: HTMLInputElement
    }

    /* eslint-disable prefer-const -- $bindable() requires `let` destructuring */
    let {
        value,
        hosts,
        disabled,
        invalid,
        describedBy,
        onTyped,
        onHost,
        inputElement = $bindable(),
    }: Props = $props()

    let typed = false

    function fill(host: SshConfigHost | undefined): void {
        if (!host || host.proxy !== null) return
        typed = false
        onHost(host)
    }

    function fillTyped(): void {
        if (typed) fill(sshHostNamed(hosts, value))
    }
</script>

<!-- The wrapper only listens: Return goes on to the sheet, which reads the form this just filled. -->
<div
    role="presentation"
    onfocusout={fillTyped}
    onkeydown={(e: KeyboardEvent) => {
        if (e.key === 'Enter' && !e.defaultPrevented) fillTyped()
    }}
>
    <Combobox
        id="server-address"
        items={sshHostItems(hosts)}
        inputValue={value}
        onInputValueChange={(address: string) => {
            typed = true
            onTyped(address)
        }}
        onPick={(alias: string) => {
            fill(hosts.find((host) => host.alias === alias))
        }}
        filterAsTyped
        {disabled}
        {invalid}
        {describedBy}
        bind:inputElement
        placeholder={tString('servers.sheet.addressPlaceholder')}
        ariaLabel={tString('servers.sheet.address')}
    />
</div>
