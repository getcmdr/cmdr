<script lang="ts">
    /**
     * One sheet for every credential ask in the app: adding a server, signing in
     * to one, and editing one.
     *
     * ❗ **Dialogs are for entering data; panes are for waiting.** Connecting, a
     * refusal with a retry, and "signed out" all render in the PANE
     * (`file-explorer/pane/alt-views/RemoteConnectView.svelte`). This sheet exists for the
     * moment someone types.
     *
     * ❗ **It never dials.** The caller hands it an `attempt`
     * (`sign-in-contract.ts`), and the sheet calls it as many times as the user
     * retries. That is what lets SMB's three sites reuse it with their own
     * commands, and what lets S3 plug in with one more renderer.
     *
     * ❗ **It stays open across rounds and arms Cancel before the call.** A first
     * connect to a new SFTP server is three round-trips (the host key, then the
     * credentials, then connected), and a dial runs up to 30 s. A sheet that
     * closed between rounds would lose what was typed; one that armed Cancel
     * afterwards would leave a person watching a spinner they can't stop.
     */
    import { onDestroy, onMount, tick, untrack } from 'svelte'
    import ModalDialog from '#lib/ui/ModalDialog.svelte'
    import { focusFirstField } from '#lib/ui/focus-trap.js'
    import { mayBeToolRaised } from '#lib/ui/tool-raised.js'
    import Button from '#lib/ui/Button.svelte'
    import Spinner from '#lib/ui/Spinner.svelte'
    import HostKeyStep from './HostKeyStep.svelte'
    import SavedServerStep from './SavedServerStep.svelte'
    import ServerFormFields from './ServerFormFields.svelte'
    import SignInCredentialFields from './SignInCredentialFields.svelte'
    import { addressLooksLike, parseServerAddress } from './address-parser'
    import { wordConnectRefusal, type RefusalField } from './connect-refusals'
    import { applyParsedAddress, emptyServerForm, formFromPrefill, isStartFolderUnderRoot, nameFallbackOf, withSavedAccount, nextcloudAddress, serverTargetFrom, smbAddressFrom, typedAccount, type ServerForm, webdavAddressIsCleartext } from './server-form'
    import { s3FieldProblem, s3RequiredFieldOf } from './s3-form'
    import type { AddIntent, SignInSheetRequest, SignInSheetResult, SignInSubmission } from './sign-in-contract'
    import { listSavedServers } from '#lib/tauri-commands/index.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import type { MessageKey } from '#lib/intl/keys.gen.js'
    import type { SavedServer, SignInWith, SshAsk } from '#lib/ipc/bindings.js'
    import { createSignInEdit } from './sign-in-sheet-edit.svelte'
    import { createSignInRounds } from './sign-in-sheet-rounds.svelte'
    import SshKeyButtons from './SshKeyButtons.svelte'
    import { createSshQuestion } from './ssh-question.svelte'

    interface Props {
        request: SignInSheetRequest
        onDone: (result: SignInSheetResult) => void
    }

    const { request, onDone }: Props = $props()

    let form = $state<ServerForm>(emptyServerForm())
    /**
     * Sign-in mode's own fields; the add form holds its own.
     *
     * ❗ `guest` starts ON where the shape allows it: a share that lets anyone in
     * usually means to, and the account fields are one click away. ❌ Not a mode
     * rule — `guestAllowed` is the SHAPE's word, and a site that shouldn't offer
     * guest says so by passing `false` rather than by preselecting around it.
     */
    let credentials = $state({
        username: '',
        secret: '',
        remember: false,
        guest: request.mode === 'sign-in' && request.shape.kind === 'username_password' && request.shape.guestAllowed,
    })
    /** What sign-in mode asks, and SFTP's switching between a password, a passphrase, and a key. */
    const question = createSshQuestion(untrack(() => request))
    const shape = $derived(question.shape)
    /**
     * Edit mode opens Advanced: the root folder and the start folder, the
     * settings someone came to change beside the name, live there.
     */
    let advancedOpen = $state(request.mode === 'edit')
    /**
     * Whether the start folder has lost focus once. The inline "under the root"
     * sentence waits for it, so it doesn't flash while someone is still typing
     * `/srv/da`.
     */
    let startFolderTouched = $state(false)
    let sheetBody = $state<HTMLDivElement | undefined>()
    let addressInput = $state<HTMLInputElement | undefined>()
    let secretInput = $state<HTMLInputElement | undefined>()
    let rootInput = $state<HTMLInputElement | undefined>()
    let startFolderInput = $state<HTMLInputElement | undefined>()
    let regionInput = $state<HTMLInputElement | undefined>()
    let bucketInput = $state<HTMLInputElement | undefined>()
    let exportInput = $state<HTMLInputElement | undefined>()
    let keyFileInput = $state<HTMLInputElement | undefined>()

    /** The round out right now, and what its answer put on screen. */
    const rounds = createSignInRounds({
        getRequest: () => request,
        getForm: () => form,
        getShape: () => shape,
        buildSubmission: () => buildSubmission(),
        takeShape: (next) => {
            // A password typed into the box this replaces is no passphrase.
            if (question.serverSaid(next)) credentials.secret = ''
        },
        openAdvanced: () => {
            advancedOpen = true
        },
        focusField,
        close,
    })
    const edit = createSignInEdit({
        getRequest: () => request,
        getForm: () => form,
        setForm: (next) => {
            form = next
        },
        rounds,
        close,
    })
    const busy = $derived(rounds.busy)
    const refusal = $derived(rounds.refusal)
    const refusalWhere = $derived(rounds.refusalWhere)
    const refusalText = $derived(rounds.refusalText)

    const isEdit = $derived(request.mode === 'edit')
    /** Picking a key is two buttons and no field, so nothing here waits for typing. */
    const picksAKey = $derived(question.ask === 'keys')
    /**
     * Whether another account can be added from here: where the account is part of what names
     * the place, so this sheet can't change it.
     */
    const offersDifferentAccount = $derived(
        request.mode === 'sign-in' &&
            (request.endpoint.protocol === 'sftp' || request.endpoint.protocol === 'webdav') &&
            request.endpoint.username !== undefined,
    )
    const editedServer = $derived(request.mode === 'edit' ? request.server : null)
    /** The edited place's listing entry, for its label: an S3 bucket's own, not its account's. */
    const editedPlace = $derived(
        request.mode === 'edit' ? request.server.places.find((p) => p.volumeId === request.placeVolumeId) : undefined,
    )
    /** The two lines under an edit's locked identity fields: what names the thing, and how to change it. */
    const identityHintKey = $derived.by((): MessageKey => {
        if (edit.s3Scope === 'account') return 'servers.sheet.identityLockedS3Account'
        if (edit.s3Scope === 'place') return 'servers.sheet.identityLockedS3'
        if (editedServer?.protocol === 'nfs') return 'servers.sheet.identityLockedNfs'
        return 'servers.sheet.accountLocked'
    })
    /**
     * Whether the address takes typing. ❗ In edit mode too: a server that MOVED keeps its
     * favorites, tabs, and password, because Save moves it (`src-tauri/src/server_move.rs`;
     * an SMB host's shares follow at their first mount there, `server_move_smb.rs`). An S3
     * preset's endpoint stays locked: another region is other storage, and so does an NFS
     * export's server, which no move carries yet.
     */
    const addressEditable = $derived(
        !isEdit ||
            (editedServer?.protocol !== 's3' && editedServer?.protocol !== 'nfs') ||
            (edit.s3Scope === 'account' && form.s3.provider === 'other'),
    )
    /** The line under an edit's address: what typing a new one moves along, in each protocol's terms. */
    const addressMoveHelpKey = $derived.by((): MessageKey => {
        if (form.protocol === 's3') return 'servers.sheet.s3EndpointMoveHelp'
        if (form.protocol === 'smb') return 'servers.sheet.smbAddressMoveHelp'
        return 'servers.sheet.addressMoveHelp'
    })
    /**
     * ❗ The listing's `displayName` IS the label already: a name a person typed,
     * or `username@host` for a server nobody named (`nameSource: 'fallback'`).
     * The frontend never derives one.
     */
    const sheetTitle = $derived.by(() => {
        if (request.mode === 'add') return tString('servers.sheet.addTitle')
        if (request.mode === 'edit') {
            const name = edit.s3Scope === 'place' && editedPlace ? editedPlace.name : request.server.displayName
            return tString('servers.sheet.editTitle', { name })
        }
        return tString('servers.sheet.signInTitle', { name: request.endpoint.displayName })
    })

    /** The saved servers, so an already-saved address reads as its name and brings its account. Add mode only. */
    let savedServers = $state<SavedServer[]>([])

    /**
     * What an empty name field turns into, as a sentence: the stand-in the
     * backend would label the server with (`nameFallbackOf`), so the placeholder
     * reads as a promise rather than as a value someone already typed.
     */
    const namePlaceholder = $derived.by(() => {
        const fallback = nameFallbackOf(form, savedServers)
        return fallback === null ? undefined : tString('servers.sheet.namePlaceholder', { label: fallback })
    })

    /**
     * Edit mode's password placeholder over a stored secret. ❗ The field opens
     * empty every time (a secret is never read back out of the Keychain), and a
     * bare empty box read as "no password saved". It says what an empty field
     * does on Save, which is keep it (`writeTypedSecret`), and goes once Remember
     * is off, since Save then forgets it.
     */
    const secretPlaceholder = $derived(
        isEdit && edit.secretStoredWhenOpened && form.remember ? tString('servers.sheet.secretKeptPlaceholder') : undefined,
    )

    const submitLabel = $derived.by(() => {
        if (request.mode === 'edit') return tString('servers.sheet.save')
        if (request.mode === 'add') return tString('servers.sheet.addAndOpen')
        return tString('servers.sheet.signIn')
    })

    /**
     * "Add anyway", offered once the check couldn't reach the server, and only
     * then (cmdr-reports#6). ❌ Never for `invalid_url`: an address nothing can
     * read is a typo, and saving it on purpose helps nobody.
     */
    const offersAddAnyway = $derived(request.mode === 'add' && (refusal === 'unreachable' || refusal === 'timed_out'))

    /**
     * SMB edit mode: "Eject and save" is the way past a share still mounted from the old address,
     * offered on that refusal and again after an eject that didn't go through.
     */
    const offersEjectAndSave = $derived(
        editedServer?.protocol === 'smb' && (refusal === 'share_mounted' || refusal === 'share_eject_refused'),
    )

    /**
     * The sentence under the address when it looks like another protocol than
     * the one selected. ❗ A warning and nothing more: the toggle stays where the
     * person put it, and Connect dials what it says (cmdr-reports#8). Add mode
     * only, since edit mode locks the protocol.
     *
     * Then, in add and edit mode, a WebDAV address over plain `http`: its password
     * crosses the network readable (#540), so the sheet says so before it's sent.
     */
    const addressWarning = $derived.by(() => {
        if (request.mode === 'add') {
            const looksLike = addressLooksLike(form.address, form.protocol)
            if (looksLike === 'smb') return tString('servers.sheet.addressLooksLikeSmb')
            if (looksLike === 'sftp') return tString('servers.sheet.addressLooksLikeSftp')
            if (looksLike === 'webdav') return tString('servers.sheet.addressLooksLikeWebdav')
            if (looksLike === 'nfs') return tString('servers.sheet.addressLooksLikeNfs')
        }
        if (request.mode !== 'sign-in' && form.protocol === 'webdav' && webdavAddressIsCleartext(form.address)) {
            return tString('servers.sheet.webdavCleartext')
        }
        return undefined
    })

    /** Sign-in mode's half of the same warning: the saved address an http server signs back in to. */
    const signInCleartextWarning = $derived(
        request.mode === 'sign-in' &&
            request.endpoint.protocol === 'webdav' &&
            webdavAddressIsCleartext(request.endpoint.address),
    )

    /**
     * Whether the form's start folder sits outside its root: the backend's rule
     * (`start_folder_outside_root`), mirrored so the answer comes before a
     * round-trip. The backend stays authoritative.
     */
    const startFolderOutsideRoot = $derived(
        request.mode !== 'sign-in' &&
            form.protocol !== 'smb' &&
            !isStartFolderUnderRoot(form.remoteRoot, form.startFolder),
    )

    /** The sentence under the start folder: the last refusal about it, else the inline check once it has spoken. */
    const startFolderRefusalText = $derived.by(() => {
        if (refusalWhere === 'start_folder') return refusalText
        if (startFolderTouched && startFolderOutsideRoot) {
            return wordConnectRefusal('start_folder_outside_root', rounds.refusalSubject)
        }
        return undefined
    })

    /**
     * The one remedy worth a button: a bare Nextcloud origin answers "nothing
     * here speaks WebDAV", and the fix is a collection path nobody knows.
     * ownCloud shares it. ❌ `certificate_rejected` gets no button: it's a
     * certificate no pin can answer (revoked, malformed), and one a pin CAN
     * answer comes back as the trust step instead.
     */
    const offersNextcloudRemedy = $derived(refusal === 'not_a_webdav_server' && form.username.trim() !== '')

    const canSubmit = $derived.by(() => {
        if (busy) return false
        if (request.mode === 'sign-in') return !picksAKey && (credentials.guest || credentials.secret !== '')
        // S3 can't dial without a key and the one field its preset makes the endpoint from
        // (GCS needs none: one global endpoint).
        if (form.protocol === 's3') {
            const required = s3RequiredFieldOf(form.s3)
            return form.username.trim() !== '' && (required === null || required.trim() !== '')
        }
        // NFS can't dial without the export and both ids; the target says when it has them.
        if (form.protocol === 'nfs') return serverTargetFrom(form) !== null
        return form.address.trim() !== ''
    })

    /**
     * "Use us-east-2", offered once a bucket turned out to live in a region the server
     * named, on a preset that takes a TYPED region. One press switches and tries again.
     */
    const offersUseRegion = $derived(
        request.mode === 'add' &&
            refusal === 'region_mismatch' &&
            rounds.refusalRegion !== null &&
            form.protocol === 's3' &&
            (form.s3.provider === 'aws' ||
                form.s3.provider === 'b2' ||
                form.s3.provider === 'wasabi' ||
                form.s3.provider === 'other'),
    )

    onMount(() => {
        void seed()
    })

    // ❗ However the sheet goes (Cancel, or another sheet opening over it), its round goes with it.
    onDestroy(() => {
        rounds.callOff()
    })

    /** What the sheet has to ask the backend before it can render honestly. */
    async function seed() {
        if (request.mode === 'add') {
            // A URL handed over from Go to path or ⌘K opens on the protocol its
            // scheme spells out: the person already said it (`formFromPrefill`).
            if (request.prefill !== undefined) form = formFromPrefill(request.prefill)
            else if (request.protocol !== undefined) form = { ...form, protocol: request.protocol }
            void listSavedServers()
                .then((servers) => {
                    savedServers = servers
                    form = withSavedAccount(form, servers)
                })
                .catch(() => {})
            await tick()
            addressInput?.focus()
            return
        }
        if (request.mode === 'sign-in') {
            credentials.username = request.endpoint.username ?? ''
            // ❗ The OPENER decided this, ❌ not the sheet: what "remembered"
            // costs to find out is the protocol's business (`sign-in-contract.ts`).
            credentials.remember = request.remembered
            await tick()
            // Where the typing starts: an editable Username that's empty, else the secret.
            const usernameField = sheetBody?.querySelector<HTMLInputElement>('input#sign-in-username:not(:disabled)')
            if (usernameField && credentials.username === '') usernameField.focus()
            else secretInput?.focus()
            return
        }
        await edit.seed(request.server)
        await tick()
        focusFirstEditableField()
    }

    /**
     * Edit locks what can't change (the protocol, the account, and an SMB host's
     * address), so it opens on the first field it lets a person change. ❌ Not
     * `addressInput.focus()`: focusing a disabled field is a silent no-op, and the
     * sheet then opened with nothing taking keys (QA 2026-09-25).
     */
    function focusFirstEditableField() {
        if (sheetBody) focusFirstField(sheetBody)
    }

    function close(result: SignInSheetResult) {
        onDone(result)
    }

    /**
     * The sheet's Cancel, its close button, and Escape. ❗ A running "Eject and save" is called off
     * on the way out: it stops before the next eject and before the save, so a closed sheet never
     * saves an edit. A share already ejected stays ejected; an unmount can't be taken back.
     */
    function cancel() {
        edit.callOffEject()
        rounds.callOff()
        // ❗ A round that connected already happened: leaving says so, ❌ never "cancelled".
        const connected = rounds.connectedUnremembered
        close(connected ? { kind: 'connected', volumeId: connected } : { kind: 'cancelled' })
    }

    /**
     * Runs the form's round. `intent` is add mode's: "Add and open" (the
     * default, and Enter), "Add", or "Add anyway". The other modes ignore it.
     */
    async function submit(intent: AddIntent = 'open') {
        if (!canSubmit) return
        if (startFolderOutsideRoot) {
            // The backend would refuse the same thing, and says nothing a person
            // can't be told right now.
            startFolderTouched = true
            await rounds.refuse('start_folder_outside_root')
            return
        }
        // A region or an endpoint no host name can carry is a typo, and says so before anything dials.
        const s3Problem = request.mode !== 'sign-in' && form.protocol === 's3' ? s3FieldProblem(form.s3) : null
        if (s3Problem) {
            await rounds.refuse(s3Problem)
            return
        }
        if (request.mode === 'edit') {
            await edit.save()
            return
        }
        const submission = buildSubmission(intent)
        if (!submission) {
            rounds.showRefusal('invalid_url')
            return
        }
        await rounds.run(submission)
    }

    /** What this mode is asking the caller to try. */
    function buildSubmission(intent: AddIntent = 'open'): SignInSubmission | null {
        if (request.mode === 'sign-in') {
            return {
                mode: 'sign-in',
                // ❗ Nothing typed offers nothing: an offered secret WINS over the stored one for
                // its dial, so an empty one (the round a freshly trusted host key runs) turned a
                // remembered password into "That password didn't work". `canSubmit` keeps every
                // other round from sending an empty field.
                secret:
                    credentials.guest || credentials.secret === ''
                        ? null
                        : { secret: credentials.secret, remember: credentials.remember },
                // ❗ Only where the VARIANT says the username is editable, and
                // only for a real account: SFTP's and WebDAV's reconnect refuse a
                // changed username because the volume id IS the account, and a
                // guest has none to send.
                username:
                    shape?.kind === 'username_password' && !credentials.guest ? credentials.username.trim() : null,
                ssh: question.wayFor(credentials.secret),
            }
        }
        if (form.protocol === 'smb') {
            return {
                mode: 'add_smb',
                address: smbAddressFrom(form.address),
                name: form.displayName.trim(),
                username: typedAccount(form.username),
                intent,
            }
        }
        const target = serverTargetFrom(form)
        if (!target) return null
        return {
            mode: 'add',
            target,
            secret: form.secret === '' ? null : { secret: form.secret, remember: form.remember },
            intent,
            ...(rounds.secretIsPassphrase && form.secret !== '' && { ssh: { kind: 'key_passphrase' as const } }),
        }
    }

    /** Switches the SSH question. What was typed goes: a password is no passphrase. */
    function askSsh(ask: SshAsk) {
        if (question.switchTo(ask)) credentials.secret = ''
        rounds.clearRefusal()
        void tick().then(() => secretInput?.focus())
    }

    /** One round with a key, which is all it offers. */
    async function signInWithKey(ssh: SignInWith) {
        if (ssh.kind === 'key_file') question.offering(ssh.path)
        await rounds.run({ mode: 'sign-in', secret: null, username: null, ssh })
    }

    function focusField(where: RefusalField) {
        const inputs: Record<RefusalField, HTMLInputElement | undefined> = {
            secret: secretInput,
            address: addressInput,
            root: rootInput,
            start_folder: startFolderInput,
            // A preset's region IS the input that makes its endpoint; only Other has a separate one.
            region: regionInput ?? addressInput,
            bucket: bucketInput,
            export: exportInput,
            key_file: keyFileInput,
            form: undefined,
        }
        inputs[where]?.focus()
    }

    /** Read once, before this takes focus: chat text mustn't land here as a password. A tool only
     *  ever raises `sign-in`: the other modes follow a person's own click on Add or Edit. */
    const toolRaised = untrack(() => request.mode === 'sign-in') && mayBeToolRaised()

    function handleKeydown(event: KeyboardEvent) {
        // Return on a suggestion picks it, which the combobox marks as handled.
        if (event.key === 'Enter' && !event.defaultPrevented && canSubmit && rounds.step === 'form') {
            event.preventDefault()
            void submit()
        }
    }
</script>

<ModalDialog
    titleId="server-sign-in-title"
    dialogId="server-sign-in"
    onclose={cancel}
    onkeydown={handleKeydown}
    containerStyle="width: 460px"
    growDownward
    opensOnItsOwn={toolRaised}
>
    {#snippet title()}{sheetTitle}{/snippet}

    <div class="sheet-body" bind:this={sheetBody}>
        {#if rounds.step === 'trust' && rounds.trustPrompt}
            <!-- A step of its own per key, so the disclosure over "Trust" starts closed for each. -->
            {#key rounds.trustPrompt}
                <HostKeyStep trust={rounds.trustPrompt} onTrust={() => void rounds.trustServer()} {busy} />
            {/key}
        {:else if rounds.step === 'saved' && rounds.savedMatch}
            <SavedServerStep name={rounds.savedMatch.name} />
        {:else if rounds.step === 'revoked'}
            <p class="form-refusal type-caption" role="alert">{refusalText}</p>
        {:else if request.mode === 'sign-in' && shape}
            <p class="endpoint-header">{request.endpoint.address}</p>
            {#if signInCleartextWarning}
                <p class="cleartext-warning type-caption" role="status">{tString('servers.sheet.webdavCleartext')}</p>
            {/if}
            <SignInCredentialFields
                {shape}
                sshAsk={question.ask}
                onSshAsk={askSsh}
                onDifferentAccount={offersDifferentAccount
                    ? () => {
                          close({ kind: 'different_account' })
                      }
                    : undefined}
                accountLabel={request.endpoint.username ?? request.endpoint.address}
                username={credentials.username}
                secret={credentials.secret}
                remember={credentials.remember}
                guest={credentials.guest}
                disabled={busy}
                secretRefusal={refusalWhere === 'secret' ? refusalText : undefined}
                bind:secretInput
                onChange={(patch: Partial<typeof credentials>) => {
                    credentials = { ...credentials, ...patch }
                }}
            />
            <!-- ❗ Sign-in mode renders no address or folder field, so every refusal that
                 isn't about the password reads here rather than vanishing. -->
            {#if refusalWhere !== 'secret' && refusalText}
                <p class="form-refusal type-caption" role="alert">{refusalText}</p>
            {/if}
        {:else}
            <ServerFormFields
                {form}
                disabled={busy}
                protocolEditable={!isEdit}
                identityEditable={!isEdit}
                {addressEditable}
                addressHelp={isEdit ? tString(addressMoveHelpKey) : undefined}
                identityHint={isEdit ? tString(identityHintKey) : undefined}
                s3EditScope={edit.s3Scope ?? undefined}
                addressRefusal={refusalWhere === 'address' ? refusalText : undefined}
                regionRefusal={refusalWhere === 'region' ? refusalText : undefined}
                bucketRefusal={refusalWhere === 'bucket' ? refusalText : undefined}
                exportRefusal={refusalWhere === 'export' ? refusalText : undefined}
                bind:exportInput
                suggestedRegion={rounds.refusalRegion ?? undefined}
                onUseRegion={offersUseRegion
                    ? () => {
                          form = { ...form, s3: { ...form.s3, region: rounds.refusalRegion ?? form.s3.region } }
                          rounds.clearRefusal()
                          void submit()
                      }
                    : undefined}
                bind:regionInput
                bind:bucketInput
                addressRefusalHint={refusalWhere === 'address' ? rounds.refusalHintText : undefined}
                {addressWarning}
                onAddAnyway={offersAddAnyway ? () => void submit('save_unchecked') : undefined}
                onEjectAndSave={offersEjectAndSave ? () => void edit.ejectAndSave() : undefined}
                ejecting={edit.ejecting}
                onTryNextcloudAddress={offersNextcloudRemedy
                    ? () => {
                          form.address = nextcloudAddress(form.address, form.username)
                          rounds.clearRefusal()
                          void submit()
                      }
                    : undefined}
                secretRefusal={refusalWhere === 'secret' ? refusalText : undefined}
                {secretPlaceholder}
                secretIsPassphrase={rounds.secretIsPassphrase}
                keyFileRefusal={refusalWhere === 'key_file' ? refusalText : undefined}
                bind:keyFileInput
                rootRefusal={refusalWhere === 'root' ? refusalText : undefined}
                startFolderRefusal={startFolderRefusalText}
                storedSecretWarning={edit.storedSecretWarning ?? undefined}
                {namePlaceholder}
                bind:advancedOpen
                onStartFolderBlur={() => {
                    startFolderTouched = true
                }}
                bind:addressInput
                bind:secretInput
                bind:rootInput
                bind:startFolderInput
                onChange={(patch: Partial<ServerForm>) => {
                    // A username the person types is theirs: the address stops steering it.
                    form = { ...form, ...patch, ...(patch.username !== undefined ? { usernameFromAddress: false } : {}) }
                    // A refusal describes the attempt that earned it, and its
                    // sentence names the host off the LIVE form. Editing the form
                    // would otherwise leave that sentence on screen accusing a
                    // host Cmdr never contacted, so the edit retires it.
                    rounds.clearRefusal()
                    // Another server or another key file is another question.
                    if (patch.address !== undefined || patch.protocol !== undefined || patch.keyFile !== undefined) {
                        rounds.forgetPassphraseQuestion()
                    }
                    // The account and the SFTP root follow the address, and follow
                    // the toggle too, since whether a path is a root depends on it.
                    // ❌ The toggle itself never follows the address. ❗ Add mode only:
                    // an edit's account is locked (a new address MOVES the server, it
                    // never re-signs it as someone else), and its root has its own field.
                    if (!isEdit && (patch.address !== undefined || patch.protocol !== undefined)) {
                        // An address already saved with an account brings that account.
                        form = withSavedAccount(applyParsedAddress(form, parseServerAddress(form.address)), savedServers)
                    }
                }}
            />
            {#if refusalWhere === 'form' && refusalText}
                <p class="form-refusal type-caption" role="alert">{refusalText}</p>
            {/if}
        {/if}
    </div>

    {#snippet footer()}
        {#if rounds.step === 'saved'}
            <Button variant="secondary" onclick={() => void rounds.backToForm()}>
                {tString('servers.alreadySaved.back')}
            </Button>
            <Button variant="secondary" onclick={() => void rounds.updateSaved()}>
                {tString('servers.alreadySaved.update')}
            </Button>
            <!-- The default and the focus: Return must never write over the saved server. -->
            <Button variant="primary" isDefault autoFocus onclick={rounds.openSaved}>
                {tString('servers.alreadySaved.open')}
            </Button>
        {:else if rounds.step === 'trust'}
            <!-- The safe choice has the focus, each time a key or a certificate comes up. ❌ Never
                 "Trust": a Return meant for the form would trust one nobody read. -->
            {#key rounds.trustPrompt}
                <Button variant="secondary" autoFocus onclick={cancel}>
                    {tString('servers.sheet.cancel')}
                </Button>
            {/key}
        {:else}
            <Button variant="secondary" onclick={cancel}>
                {tString('servers.sheet.cancel')}
            </Button>
        {/if}
        {#if rounds.step === 'form' && request.mode === 'add'}
            <!-- ❗ Both check the server before saving; only the primary moves a pane
                 (cmdr-reports#6: the dialog said "Add server" and its one button
                 connected). -->
            <Button variant="secondary" onclick={() => void submit('save')} disabled={!canSubmit}>
                {tString('servers.sheet.add')}
            </Button>
        {/if}
        {#if rounds.step === 'form' && rounds.alternative}
            <Button variant="secondary" onclick={() => void rounds.runAlternative()} disabled={busy}>
                {rounds.alternative.label}
            </Button>
        {/if}
        {#if rounds.step === 'form' && picksAKey}
            <SshKeyButtons {busy} describedby="sign-in-keys-help" onPick={(way: SignInWith) => void signInWithKey(way)} />
        {:else if rounds.step === 'form'}
            <Button variant="primary" isDefault onclick={() => void submit()} disabled={!canSubmit}>
                <!-- "Eject and save" shows its own progress on its own button. -->
                {#if busy && !edit.ejecting}
                    <span class="submit-content">
                        <Spinner size="sm" />
                        {tString('servers.sheet.connecting')}
                    </span>
                {:else}
                    {submitLabel}
                {/if}
            </Button>
        {/if}
    {/snippet}
</ModalDialog>

<style>
    .sheet-body {
        min-width: 0;
    }

    .endpoint-header {
        margin: 0 0 var(--spacing-lg);
        color: var(--color-text-secondary);
    }

    /* `ServerFormFields`' `.field-warning` look, between the address and the fields. */
    .cleartext-warning {
        margin: calc(-1 * var(--spacing-md)) 0 var(--spacing-lg);
        color: var(--color-warning-text);
    }

    .form-refusal {
        margin: var(--spacing-md) 0 0;
        color: var(--color-error-text);
    }

    .submit-content {
        display: flex;
        align-items: center;
        gap: var(--spacing-sm);
    }
</style>
