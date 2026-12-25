/**
 * The question an SFTP sign-in is on: a password, a key file's passphrase, or which key to
 * use. `SignInSheet.svelte` renders it; this decides what it is and what an answer means.
 *
 * Two hands move it. The SERVER does, since every refusal says what it takes and why the
 * round didn't get in, and the PERSON does, switching between the ways it leaves open.
 */

import type { SignInShape, SignInWith, SshAsk } from '#lib/ipc/bindings.js'
import type { SignInSheetRequest } from './sign-in-contract'

export interface SshQuestion {
  /** What the sheet asks for, in every protocol. ❗ A round can change it. `null` outside sign-in mode. */
  readonly shape: SignInShape | null
  /** The question on screen, or `null` where the shape isn't `ssh`. */
  readonly ask: SshAsk | null
  /** The person switches to another way in. Answers whether that moved the question. */
  switchTo: (ask: SshAsk) => boolean
  /** Takes up what the server just said. Answers whether that moved the question. */
  serverSaid: (shape: SignInShape) => boolean
  /** Notes the key file a round is about to offer, whose passphrase may be the next question. */
  offering: (keyFile: string) => void
  /**
   * What a typed secret IS, so a passphrase never goes to a server as a password. `undefined`
   * for the other protocols, and where nothing was typed: that round picks nothing, and walks
   * everything the saved server has.
   */
  wayFor: (secret: string) => SignInWith | undefined
}

export function createSshQuestion(request: SignInSheetRequest): SshQuestion {
  const opened = request.mode === 'sign-in' ? request.shape : null
  let shape = $state.raw<SignInShape | null>(opened)
  let ask = $state<SshAsk | null>(askOf(opened))
  /** The key file picked in this sheet. Saved nowhere until it connects. Plain: nothing renders it. */
  let picked: string | null = null

  function move(next: SshAsk | null): boolean {
    const moved = next !== ask
    ask = next
    if (next !== 'key_passphrase') picked = null
    return moved
  }

  return {
    get shape() {
      return shape
    },
    get ask() {
      return ask
    },
    switchTo: move,
    serverSaid(next) {
      shape = next
      return move(askOf(next))
    },
    offering(keyFile) {
      picked = keyFile
    },
    wayFor(secret) {
      if (request.mode !== 'sign-in' || request.endpoint.protocol !== 'sftp' || secret === '') return undefined
      if (ask !== 'key_passphrase') return { kind: 'password' }
      return picked === null ? { kind: 'key_passphrase' } : { kind: 'key_file', path: picked }
    },
  }
}

function askOf(shape: SignInShape | null): SshAsk | null {
  return shape?.kind === 'ssh' ? shape.ask : null
}
