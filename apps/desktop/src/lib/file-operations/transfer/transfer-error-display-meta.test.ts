import { describe, expect, it } from 'vitest'
import { getErrorDisplayMeta } from './transfer-error-display-meta'
import type { WriteOperationError } from '#lib/file-explorer/types.js'

describe('getErrorDisplayMeta', () => {
  // Mirrors the category + retryHint the Rust `friendly_from_write_error` mapper
  // assigned per `WriteOperationError` variant (now derived on the FE).
  const cases: Array<{ error: WriteOperationError; category: string; retryHint: boolean }> = [
    { error: { type: 'source_not_found', path: '/p' }, category: 'needs_action', retryHint: false },
    { error: { type: 'destination_exists', path: '/p' }, category: 'needs_action', retryHint: false },
    { error: { type: 'destination_not_a_folder', path: '/p' }, category: 'needs_action', retryHint: false },
    {
      error: {
        type: 'permission_denied',
        path: '/p',
        message: 'm',
        errno: null,
        refusal: 'unclassified',
        refusedFolder: null,
        side: null,
      },
      category: 'needs_action',
      retryHint: false,
    },
    { error: { type: 'cancelled', message: 'm' }, category: 'transient', retryHint: true },
    { error: { type: 'device_disconnected', path: '/p', side: null }, category: 'needs_action', retryHint: true },
    {
      error: { type: 'move_not_confirmed', path: '/p', errno: 5, volumeName: null },
      category: 'needs_action',
      retryHint: true,
    },
    { error: { type: 'connection_interrupted', path: '/p' }, category: 'transient', retryHint: true },
    {
      error: { type: 'server_connection_lost', path: '/p', volumeName: 'NAS', gaveUpAfterSecs: 900 },
      category: 'needs_action',
      retryHint: true,
    },
    // Retry: once the person frees up space, the same copy is the way out.
    {
      error: { type: 'insufficient_space', required: 1, available: 0, volumeName: null },
      category: 'needs_action',
      retryHint: true,
    },
    { error: { type: 'destination_full', path: '/p' }, category: 'needs_action', retryHint: true },
    // No Retry: the delete stopped at someone else's file on purpose.
    {
      error: { type: 'changed_while_disconnected', path: '/p', volumeName: 'NAS' },
      category: 'needs_action',
      retryHint: false,
    },
    // No Retry: the same reply would be refused again, and the backend never retries it either.
    {
      error: { type: 'reply_signature_refused', path: '/p', message: 'refused' },
      category: 'needs_action',
      retryHint: false,
    },
    // No Retry: the server answers the same until it or the setting changes.
    { error: { type: 'smb_encryption_required', path: '/p' }, category: 'needs_action', retryHint: false },
    { error: { type: 'direct_connection_off', path: '', volumeName: 'a' }, category: 'needs_action', retryHint: true },
    // No Retry: the same server answers the same (#1000).
    {
      error: { type: 'smb_negotiation_invalid', path: '/p', message: 'dialect' },
      category: 'needs_action',
      retryHint: false,
    },
    { error: { type: 'smb_encryption_unavailable', path: '/p' }, category: 'needs_action', retryHint: false },
    {
      error: { type: 'destination_inside_source', source: '/a', destination: '/a/b' },
      category: 'needs_action',
      retryHint: false,
    },
    { error: { type: 'symlink_loop', path: '/p' }, category: 'serious', retryHint: false },
    {
      error: { type: 'read_only_device', path: '/p', deviceName: null, side: 'destination' },
      category: 'needs_action',
      retryHint: false,
    },
    { error: { type: 'file_locked', path: '/p' }, category: 'needs_action', retryHint: false },
    { error: { type: 'trash_not_supported', path: '/p' }, category: 'needs_action', retryHint: false },
    { error: { type: 'read_error', path: '/p', message: 'm' }, category: 'serious', retryHint: true },
    { error: { type: 'source_damaged', path: '/p', message: 'm' }, category: 'serious', retryHint: true },
    { error: { type: 'write_error', path: '/p', message: 'm' }, category: 'serious', retryHint: true },
    { error: { type: 'name_too_long', path: '/p' }, category: 'needs_action', retryHint: false },
    { error: { type: 'invalid_name', path: '/p', message: 'm' }, category: 'needs_action', retryHint: false },
    { error: { type: 'delete_pending', path: '/p' }, category: 'transient', retryHint: true },
    { error: { type: 'file_in_use', path: '/p' }, category: 'needs_action', retryHint: true },
    { error: { type: 'source_in_cold_storage', path: '/p' }, category: 'needs_action', retryHint: false },
    { error: { type: 'folder_holds_unlisted_items', path: '/p' }, category: 'needs_action', retryHint: false },
    { error: { type: 'no_overwrite_guard', path: '/p' }, category: 'needs_action', retryHint: false },
    { error: { type: 'link_acts_on_target', path: '/p' }, category: 'needs_action', retryHint: true },
    { error: { type: 'cant_tell_if_same_file', path: '/p' }, category: 'needs_action', retryHint: false },
    { error: { type: 'source_changed', path: '/p' }, category: 'transient', retryHint: true },
    {
      error: { type: 'mounted_volume_inside', mountPoint: '/p', action: 'delete' },
      category: 'needs_action',
      retryHint: false,
    },
    // Retry: the file was left as it was, and a retry is how the replace gets another go.
    { error: { type: 'landing_not_recorded', path: '/p' }, category: 'needs_action', retryHint: true },
    { error: { type: 'io_error', path: '/p', message: 'm' }, category: 'serious', retryHint: true },
    // The cause decides: kept files don't change why the transfer stopped.
    {
      error: {
        type: 'new_files_kept',
        cause: { type: 'server_connection_lost', path: '/p', volumeName: 'NAS', gaveUpAfterSecs: 900 },
        kept: [{ fate: 'rescued', count: 1, exampleName: 'p (recovered)', volumeName: 'NAS' }],
      },
      category: 'needs_action',
      retryHint: true,
    },
  ]

  for (const { error, category, retryHint } of cases) {
    it(`maps ${error.type} → ${category}, retryHint=${String(retryHint)}`, () => {
      const meta = getErrorDisplayMeta(error)
      expect(meta.category).toBe(category)
      expect(meta.retryHint).toBe(retryHint)
    })
  }
})
