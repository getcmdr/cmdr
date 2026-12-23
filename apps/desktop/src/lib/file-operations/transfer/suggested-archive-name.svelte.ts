/**
 * The archive name Cmdr suggests in the Compress dialog, kept free: `w (1).zip` when `w.zip` is
 * taken. A name someone typed is theirs: it stays, and the dialog warns before it replaces a file.
 *
 * The backend finds the free one (`free_archive_path`, the engine's own ` (N)` numbering). This
 * side knows whether the box still shows Cmdr's suggestion, and which one. `DETAILS.md` §
 * "Compress mode".
 *
 * Construct it during a component's init, after the box: it watches the box from an `$effect`.
 */

import { tick } from 'svelte'
import { freeArchivePath } from '#lib/tauri-commands/index.js'
import { getAppLogger } from '#lib/logging/logger.js'
import type { DestinationBox } from './destination-box.svelte'

const log = getAppLogger('transferDialog')

export class SuggestedArchiveName {
  readonly #box: DestinationBox
  readonly #getInput: () => HTMLInputElement | undefined
  /** The suggestion without a number, while the box shows Cmdr's own; `null` once someone typed. */
  #plain = $state<string | null>(null)
  /** The box's text as Cmdr last filled it. */
  #shown = $state('')
  /** The latest ask while it's unanswered. */
  #asking: Promise<void> | null = null
  #ask = 0

  /** `getInput`: the box's field, once it's on screen. */
  constructor(box: DestinationBox, getInput: () => HTMLInputElement | undefined) {
    this.#box = box
    this.#getInput = getInput
    // Sticky on purpose: typing the suggested name back makes it the person's.
    $effect(() => {
      if (this.#plain !== null && box.text !== this.#shown) this.forget()
    })
  }

  /** The suggestion without its number, or `null` when the box holds a typed name (or no archive). */
  get plain(): string | null {
    return this.#box.text === this.#shown ? this.#plain : null
  }

  /** Fills the box with `path`, and with a free name beside it once the backend finds that one taken. */
  suggest(path: string, volumeId: string): void {
    this.#fill(path)
    this.#plain = path
    const ask = ++this.#ask
    this.#asking = this.#findFree(path, volumeId, ask)
  }

  async #findFree(path: string, volumeId: string, ask: number): Promise<void> {
    let free: string | null = null
    try {
      free = await freeArchivePath(path, volumeId)
    } catch (error) {
      log.debug('No free archive name found: {error}', { error })
    }
    // Someone typed, or the destination changed, while the backend looked.
    if (ask !== this.#ask) return
    this.#asking = null
    if (free === null || free === path || this.plain === null) return
    // The dialog opens with the whole path selected, so typing replaces it: that has to last.
    const input = this.#getInput()
    const allSelected =
      input !== undefined &&
      document.activeElement === input &&
      input.selectionStart === 0 &&
      input.selectionEnd === input.value.length
    this.#fill(free)
    if (!allSelected) return
    await tick()
    input.select()
  }

  /** Whether the free name is still on its way. */
  get asking(): boolean {
    return this.#asking !== null
  }

  /** The box holds something else now: a typed name, or a copy's destination. */
  forget(): void {
    this.#plain = null
    this.#ask++
    this.#asking = null
  }

  /** Resolves once the box's name is final, so a quick confirm never packs into a taken one. */
  async whenSettled(): Promise<void> {
    while (this.#asking !== null) await this.#asking
  }

  #fill(path: string): void {
    this.#box.set(path)
    this.#shown = this.#box.text
  }
}
