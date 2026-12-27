/**
 * The sign-in sheet's rounds: one submission out at a time, what its answer puts on screen (a
 * refusal under the field it's about, the trust question, or the one refusal no button can
 * undo), and the trust answer that runs the interrupted round again. `SignInSheet.svelte`
 * renders it and owns the form and its fields; `sign-in-sheet-edit.svelte.ts` puts a refused
 * Save on screen through it.
 */

import { tick } from 'svelte'
import {
  refusalField,
  refusalShownOnOpen,
  wordConnectRefusal,
  wordRefusalHint,
  type ConnectRefusalKind,
  type RefusalField,
  type RefusalHint,
} from './connect-refusals'
import { parseServerAddress } from './address-parser'
import { hostWithPort, type ServerForm } from './server-form'
import { s3HostOf } from './s3-form'
import type {
  SavedMatch,
  SignInAttemptOutcome,
  SignInSheetRequest,
  SignInSheetResult,
  SignInSubmission,
  TrustPrompt,
} from './sign-in-contract'
import { approveSftpHostKey, approveWebdavCertificate } from '#lib/tauri-commands/index.js'
import { getAppLogger } from '#lib/logging/logger.js'
import type { SignInShape } from '#lib/ipc/bindings.js'

const log = getAppLogger('servers')

/**
 * The body: the form, the trust question (a host key or a certificate), the add that's saved already, or the one
 * refusal no button can undo.
 */
type Step = 'form' | 'trust' | 'saved' | 'revoked'

export interface SignInRoundsDeps {
  getRequest: () => SignInSheetRequest
  getForm: () => ServerForm
  /** What sign-in mode asks right now (`ssh-question.svelte.ts`). */
  getShape: () => SignInShape | null
  /** What the form holds right now, as the round to run. */
  buildSubmission: () => SignInSubmission | null
  /** Sign-in mode: takes up what an SFTP server just said it takes. */
  takeShape: (shape: SignInShape) => void
  openAdvanced: () => void
  focusField: (where: RefusalField) => void
  close: (result: SignInSheetResult) => void
}

/** What an edit's refused Save names beside its kind; a key left out keeps what it held. */
interface RefusalDetails {
  /** `address_taken`: what the saved server already at the typed address is called. */
  takenBy?: string | null
  /** `share_mounted` / `share_eject_refused`: the SMB host's share still mounted from its old address. */
  share?: string | null
  /** `share_eject_refused`: why that share's eject didn't go through, in the eject copy's words. */
  ejectReason?: string | null
}

export type SignInRounds = ReturnType<typeof createSignInRounds>

export function createSignInRounds(deps: SignInRoundsDeps) {
  const opened = deps.getRequest()
  let step = $state<Step>(opened.mode === 'sign-in' && opened.trust ? 'trust' : 'form')
  let trustPrompt = $state<TrustPrompt | null>(opened.mode === 'sign-in' ? (opened.trust ?? null) : null)
  /** The saved server an add would write over, while the sheet asks about it. */
  let savedMatch = $state<SavedMatch | null>(null)
  let busy = $state(false)
  let refusal = $state<ConnectRefusalKind | null>(opened.mode === 'sign-in' ? refusalShownOnOpen(opened.refusal) : null)
  /** The hint the last refused round came with, and the refusal it belongs under. */
  let hinted = $state<{ refusal: ConnectRefusalKind; hint: RefusalHint } | null>(null)
  /** S3's `region_mismatch`: the region the server says the bucket lives in, when it said. */
  let refusalRegion = $state<string | null>(null)
  let refusalTakenBy = $state<string | null>(null)
  let refusalShare = $state<string | null>(null)
  let refusalEjectReason = $state<string | null>(null)
  /**
   * What a round reached while the Keychain refused its checked Remember box (#530): a volume,
   * or what an SMB caller took over. The sheet stays open on `secret_not_stored`, and leaving
   * it reports this.
   */
  let reachedUnremembered = $state<Extract<SignInSheetResult, { kind: 'connected' | 'handed_off' }> | null>(null)
  /** Add mode: the server's last answer was about the key file's passphrase, so that's what the field takes. */
  let secretIsPassphrase = $state(false)
  /** The round out right now, which closing the sheet calls off. Plain, not `$state`: nothing renders it. */
  let running: AbortController | null = null
  /** The submission to repeat once a host key is trusted. */
  let pendingSubmission: SignInSubmission | null = null
  /** The account the last round sent, which is who that round's refusal is about. */
  let roundUsername = $state<string | null>(null)
  /** Whether the alternative round ran, which retires its button. */
  let alternativeRan = $state(false)

  const alternative = $derived.by(() => {
    const request = deps.getRequest()
    return request.mode === 'sign-in' && !alternativeRan ? (request.alternative ?? null) : null
  })

  /** The subject a refusal's sentence names: the server, and the account on it. */
  const refusalSubject = $derived.by(() => {
    const request = deps.getRequest()
    if (request.mode === 'sign-in') {
      // ❗ A round's refusal names the account that round SENT. Where the
      // username is editable, the account the sheet opened with may not be
      // the one that was turned away.
      const username = roundUsername || (request.endpoint.username ?? request.endpoint.displayName)
      return { host: request.endpoint.host, username, protocol: request.endpoint.protocol, region: refusalRegion }
    }
    const form = deps.getForm()
    // S3 has no address: the preset's endpoint host is the server it names.
    const parsed = parseServerAddress(form.address)
    const host =
      form.protocol === 's3'
        ? (s3HostOf(form.s3) ?? '')
        : parsed.kind === 'parsed'
          ? hostWithPort(parsed.host, parsed.port, form.protocol)
          : form.address
    return {
      host,
      username: form.username || host,
      protocol: form.protocol,
      region: refusalRegion,
      takenBy: refusalTakenBy,
      share: refusalShare,
      ejectReason: refusalEjectReason,
    }
  })

  const refusalText = $derived(refusal ? wordConnectRefusal(refusal, refusalSubject) : undefined)
  const refusalWhere = $derived(refusal ? refusalField(refusal) : null)
  /** The softer line under the refusal, only while the refusal it came with is still on screen. */
  const refusalHintText = $derived(hinted && refusal === hinted.refusal ? wordRefusalHint(hinted.hint) : undefined)

  /** One round-trip, with the refusal put where the reader can act on it. */
  async function run(submission: SignInSubmission) {
    const request = deps.getRequest()
    // Edit mode has nothing to try: Save writes and closes.
    if (request.mode === 'edit') return
    const attempt = request.attempt
    pendingSubmission = submission
    roundUsername = submission.mode === 'sign-in' ? submission.username : null
    await round((signal) => attempt(submission, signal))
  }

  /** The request's other way to answer, as a round of its own, once: what it tried had its answer. */
  async function runAlternative() {
    const go = alternative?.attempt
    if (!go || busy) return
    alternativeRan = true
    roundUsername = null
    await round(go)
  }

  async function round(go: (signal: AbortSignal) => Promise<SignInAttemptOutcome>) {
    const calledOff = new AbortController()
    running = calledOff
    busy = true
    refusal = null
    hinted = null
    refusalRegion = null
    let outcome: SignInAttemptOutcome = { kind: 'refused', refusal: 'unreachable' }
    try {
      outcome = await go(calledOff.signal)
    } catch (e) {
      // ❗ An attempt promises an outcome. One that throws anyway (a broken
      // IPC bridge) must not leave the sheet disabled behind a spinner
      // nothing will stop, so it reads as the connection that didn't happen.
      log.warn('A sign-in round broke down instead of answering: {error}', { error: e })
    }
    running = null
    // The sheet closed on this round, and has answered its caller.
    if (calledOff.signal.aborted) return
    busy = false
    await applyOutcome(outcome)
  }

  async function applyOutcome(outcome: SignInAttemptOutcome) {
    switch (outcome.kind) {
      case 'connected':
        if (outcome.rememberRefused) {
          // The connection stands, but the checked box couldn't be kept: say so
          // rather than close as if it had (Cmdr's honest feedback).
          reachedUnremembered = { kind: 'connected', volumeId: outcome.volumeId }
          await refuse('secret_not_stored')
          return
        }
        deps.close({ kind: 'connected', volumeId: outcome.volumeId })
        return
      case 'handed_off':
        if (outcome.rememberRefused) {
          reachedUnremembered = { kind: 'handed_off' }
          await refuse('secret_not_stored')
          return
        }
        deps.close({ kind: 'handed_off' })
        return
      case 'added':
        deps.close({ kind: 'added', serverId: outcome.serverId })
        return
      case 'cancelled':
        deps.close({ kind: 'cancelled' })
        return
      case 'already_saved':
        savedMatch = outcome.saved
        step = 'saved'
        return
      case 'needs_host_key':
        trustPrompt = { subject: 'host_key', prompt: outcome.prompt }
        step = 'trust'
        return
      case 'needs_certificate':
        trustPrompt = { subject: 'certificate', prompt: outcome.prompt }
        step = 'trust'
        return
      case 'host_key_revoked':
        // ❌ Deliberately final: no button can safely undo a revocation
        // the user's own `known_hosts` records.
        refusal = 'host_key_revoked'
        step = 'revoked'
        return
      case 'refused':
        hinted = outcome.hint ? { refusal: outcome.refusal, hint: outcome.hint } : null
        refusalRegion = outcome.region ?? null
        if (outcome.shape) reshape(outcome.shape)
        await refuse(outcome.refusal)
        return
    }
  }

  /** Takes up what an SFTP server just said it takes, in the question that answer is about. */
  function reshape(next: SignInShape) {
    if (deps.getRequest().mode === 'add') secretIsPassphrase = next.kind === 'ssh' && next.ask === 'key_passphrase'
    else deps.takeShape(next)
  }

  /**
   * Puts a refusal on screen and the caret in the field it is about, so a retry
   * is one keystroke rather than a hunt.
   *
   * ❗ The root and start folder live inside Advanced, so a refusal about either
   * opens it first: a sentence under a collapsed field is one nobody reads.
   */
  async function refuse(kind: ConnectRefusalKind) {
    // ❗ In sign-in mode the form itself says these ("Key passphrase", "only accepts SSH keys"),
    // so they aren't news in red about something the person did.
    const saidByTheForm = deps.getRequest().mode === 'sign-in' && deps.getShape()?.kind === 'ssh'
    refusal = saidByTheForm ? refusalShownOnOpen(kind) : kind
    step = 'form'
    const where = refusalField(kind)
    if (where === 'root' || where === 'start_folder' || where === 'key_file') deps.openAdvanced()
    await tick()
    deps.focusField(where)
  }

  /**
   * Records the key or pins the certificate the user looked at, then runs the
   * round it interrupted.
   *
   * ❗ There may BE no interrupted round: the flow hands the trust question
   * over with the sheet opening straight onto this step, so the submission is
   * whatever the form holds right now. That is usually an empty secret, which
   * is correct — the dial past a freshly trusted server often succeeds from
   * the stored one, and comes back asking when it doesn't.
   */
  async function trustServer() {
    const submission = pendingSubmission ?? deps.buildSubmission()
    if (!trustPrompt || !submission) return
    if (trustPrompt.subject === 'certificate') {
      // ❗ Pinned as shown, with no second handshake: only this exact
      // fingerprint is ever trusted, so if the server has since moved to
      // another certificate the dial below comes back on it as CHANGED.
      busy = true
      await approveWebdavCertificate(trustPrompt.prompt)
      busy = false
      step = 'form'
      await run(submission)
      return
    }
    busy = true
    const result = await approveSftpHostKey(trustPrompt.prompt)
    busy = false
    if (result.outcome === 'superseded') {
      // ❗ Nothing was recorded: the server presents a different key now
      // than the one just shown. The step starts over on the REAL key
      // rather than silently trusting what was on screen.
      trustPrompt = {
        subject: 'host_key',
        prompt: {
          host: result.host,
          port: result.port,
          algorithm: result.algorithm,
          fingerprint: result.fingerprint,
          kind: result.kind,
        },
      }
      return
    }
    if (result.outcome === 'unreachable') {
      // Approving is a live question, and an unanswered one is not a yes.
      refusal = 'unreachable'
      step = 'form'
      return
    }
    step = 'form'
    await run(submission)
  }

  /** "Update it": the round the question interrupted, now allowed to write over the saved server. */
  async function updateSaved() {
    if (pendingSubmission?.mode !== 'add') return
    step = 'form'
    await run({ ...pendingSubmission, replacesSaved: true })
  }

  /** "Open it": nothing is written. */
  function openSaved() {
    if (savedMatch) deps.close({ kind: 'open_saved', volumeId: savedMatch.volumeId })
  }

  /** "Back": the form, with everything still in it. */
  async function backToForm() {
    step = 'form'
    await tick()
    deps.focusField('address')
  }

  return {
    get step() {
      return step
    },
    get trustPrompt() {
      return trustPrompt
    },
    get savedMatch() {
      return savedMatch
    },
    get busy() {
      return busy
    },
    get refusal() {
      return refusal
    },
    get refusalSubject() {
      return refusalSubject
    },
    get refusalText() {
      return refusalText
    },
    get refusalWhere() {
      return refusalWhere
    },
    get refusalHintText() {
      return refusalHintText
    },
    get refusalRegion() {
      return refusalRegion
    },
    get reachedUnremembered() {
      return reachedUnremembered
    },
    get secretIsPassphrase() {
      return secretIsPassphrase
    },
    /** The request's other way to answer, until it ran. */
    get alternative() {
      return alternative
    },
    run,
    runAlternative,
    refuse,
    trustServer,
    updateSaved,
    openSaved,
    backToForm,
    /** Puts a refusal on screen without moving the caret. */
    showRefusal(kind: ConnectRefusalKind) {
      refusal = kind
    },
    clearRefusal() {
      refusal = null
    },
    /** Add mode: another server or another key file is another question. */
    forgetPassphraseQuestion() {
      secretIsPassphrase = false
    },
    /** The sheet is going, and its round goes with it. */
    callOff() {
      running?.abort()
    },
    setBusy(next: boolean) {
      busy = next
    },
    setRefusalDetails(details: RefusalDetails) {
      if (details.takenBy !== undefined) refusalTakenBy = details.takenBy
      if (details.share !== undefined) refusalShare = details.share
      if (details.ejectReason !== undefined) refusalEjectReason = details.ejectReason
    },
  }
}
