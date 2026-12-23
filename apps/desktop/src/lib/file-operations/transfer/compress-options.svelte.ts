/**
 * The Compress dialog's local choices: the archive format, "Move into the archive", and
 * "Protect with a password" (password, confirmation, and a 7z's "Encrypt filenames").
 *
 * Held by `TransferDialog` ONLY: never a setting, a store, the MCP dialog mirror, or a log
 * line. The one exception is the FORMAT, which isn't a secret: it starts on
 * `behavior.archiveCompressFormat`, and a person's pick writes it back (`rememberFormat`),
 * the way the level slider writes the level. The pure rules are `compress-format.ts` and
 * `compress-password.ts`.
 */

import { compressEncryptionForConfirm, compressPasswordProblem } from './compress-password'
import { COMPRESS_FORMATS, type CompressFormat } from './compress-format'
import { getSetting, setSetting } from '#lib/settings/index.js'

const FORMAT_SETTING = 'behavior.archiveCompressFormat'

/** The format Compress starts on: the remembered one, or zip when the store holds anything else. */
function rememberedFormat(): CompressFormat {
  const stored: unknown = getSetting(FORMAT_SETTING)
  return COMPRESS_FORMATS.find((format) => format === stored) ?? 'zip'
}

export class CompressOptions {
  /** The archive format, the remembered one at first. The path box's suffix is the truth the backend reads. */
  format = $state<CompressFormat>(rememberedFormat())
  /** The "Protect with a password" box. */
  protect = $state(false)
  password = $state('')
  confirm = $state('')
  /** The password shows as plain text, which stands in for typing it twice. */
  revealed = $state(false)
  /** The "Options" disclosure is folded out. Folded by default; folding keeps every value. */
  expanded = $state(false)
  /** A 7z's header encryption (hides the filenames). Not a secret, but it rides the password's path. */
  encryptFilenames = $state(false)
  /** "Move into the archive": the originals go once the archive is in place. Off on every open, ❌ never
   *  remembered: a choice that removes files is made afresh each time. */
  moveSources = $state(false)

  readonly input = $derived({
    enabled: this.protect,
    password: this.password,
    confirm: this.confirm,
    revealed: this.revealed,
    format: this.format,
    encryptFilenames: this.encryptFilenames,
  })

  /** A ticked box with no password, or a hidden one not typed the same twice, holds every route to a confirm. */
  readonly blocksConfirm = $derived(compressPasswordProblem(this.input) !== null)

  /** A zip has no header to encrypt, so the box can't linger, hidden, to be carried later. */
  setFormat(format: CompressFormat): void {
    this.format = format
    if (format !== '7z') this.encryptFilenames = false
  }

  /** A person picked `format` (the toggle, or a typed suffix): Compress starts on it next time. */
  rememberFormat(format: CompressFormat): void {
    this.setFormat(format)
    if (getSetting(FORMAT_SETTING) !== format) setSetting(FORMAT_SETTING, format)
  }

  /** Leaving Compress: drops the move choice and the password section, so neither lingers behind a Copy or Move. */
  leaveCompress(): void {
    this.moveSources = false
    this.resetPassword()
  }

  /** Drops the password section with its secret, so it never lingers behind a Copy or Move. */
  resetPassword(): void {
    this.protect = false
    this.password = ''
    this.confirm = ''
    this.revealed = false
    this.encryptFilenames = false
  }

  /**
   * The payload fields a confirm carries, taken at the gate: none for an unprotected, copying compress or
   * any other op, and `compressEncryptFilenames` and `compressMovesSources` only as `true`.
   */
  forConfirm(isCompress: boolean): {
    compressPassword?: string
    compressEncryptFilenames?: true
    compressMovesSources?: true
  } {
    const moves = isCompress && this.moveSources ? { compressMovesSources: true as const } : {}
    const encryption = compressEncryptionForConfirm(this.input, isCompress)
    if (!encryption) return moves
    return {
      compressPassword: encryption.password,
      ...(encryption.encryptFilenames ? { compressEncryptFilenames: true as const } : {}),
      ...moves,
    }
  }
}
