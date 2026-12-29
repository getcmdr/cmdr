/**
 * IPC contract tests for the destructive write commands: `move_between_volumes`, `delete_files`,
 * `trash_files`.
 *
 * These verify the **boundary**: that the typed bindings send the right snake_case
 * command name, with the camelCase payload shape the Rust signatures expect, including
 * the optional config object (which contains `progressIntervalMs`, `conflictResolution`,
 * `dryRun`, etc.). The business logic (actually copying bytes) lives in `*_core`
 * helpers and is owned by the Rust unit tests.
 *
 * Error paths use `WriteOperationError` variants (`source_not_found`, `destination_full`,
 * etc.) so the test pins the **shape** of the typed-error discriminator that the FE
 * branches on. The `LoadingDialog` / `ConflictResolution` UI relies on this shape.
 */

import { afterEach, describe, expect, it } from 'vitest'

import { commands } from '#lib/ipc/bindings.js'
import type { WriteOperationStartResult } from '#lib/ipc/bindings.js'
import { clearIpcMocks, installIpcMock } from '#lib/ipc/test-helpers.js'

afterEach(() => {
  clearIpcMocks()
})

const happyResult: WriteOperationStartResult = {
  operationId: 'op-2',
  operationType: 'move',
}

describe('commands.moveBetweenVolumes', () => {
  it('invokes move_between_volumes with camelCase payload keys (volumes, paths, config)', async () => {
    const ipc = installIpcMock()
    ipc.mock('move_between_volumes', () => happyResult)

    const sourcePaths = ['/a/foo.txt', '/a/bar.txt']
    const config = {
      progressIntervalMs: 250,
      conflictResolution: 'rename' as const,
      maxConflictsToShow: 50,
    }

    const result = await commands.moveBetweenVolumes('root', sourcePaths, 'root', '/b', config, 'user')

    expect(result).toEqual({ status: 'ok', data: happyResult })
    expect(ipc.calls).toHaveLength(1)
    expect(ipc.calls[0]).toEqual({
      command: 'move_between_volumes',
      payload: {
        sourceVolumeId: 'root',
        sourcePaths,
        destVolumeId: 'root',
        destPath: '/b',
        config,
        initiator: 'user',
      },
    })
  })

  it('passes null config through as null (not omitted)', async () => {
    const ipc = installIpcMock()
    ipc.mock('move_between_volumes', () => happyResult)

    await commands.moveBetweenVolumes('root', ['/a/x'], 'root', '/b', null, 'user')

    expect(ipc.lastCall('move_between_volumes')?.payload).toEqual({
      sourceVolumeId: 'root',
      sourcePaths: ['/a/x'],
      destVolumeId: 'root',
      destPath: '/b',
      config: null,
      initiator: 'user',
    })
  })

  it('surfaces a WriteOperationError variant on the error branch', async () => {
    const ipc = installIpcMock()
    ipc.mock('move_between_volumes', () => {
      throw { type: 'source_not_found', path: '/a/missing.txt' }
    })

    const result = await commands.moveBetweenVolumes('root', ['/a/missing.txt'], 'root', '/b', null, 'user')

    expect(result.status).toBe('error')
    if (result.status === 'error') {
      expect(result.error).toEqual({ type: 'source_not_found', path: '/a/missing.txt' })
    }
  })
})

describe('commands.deleteFiles', () => {
  it('passes volumeId (snake_case wire key: volume_id is camelCased on the FE) through correctly', async () => {
    const ipc = installIpcMock()
    ipc.mock('delete_files', () => ({ operationId: 'op-3', operationType: 'delete' as const }))

    const volumeId = 'smb://server/share'
    await commands.deleteFiles(['/x', '/y'], volumeId, { dryRun: true }, 'user')

    // Note the camelCase `volumeId` payload key. Tauri-Specta sends in camelCase and the
    // Rust side deserializes via the standard serde camelCase rename on the IPC layer.
    expect(ipc.lastCall('delete_files')?.payload).toEqual({
      sources: ['/x', '/y'],
      volumeId,
      config: { dryRun: true },
      initiator: 'user',
    })
  })

  it('treats a null volumeId as "use std::fs" (no volume coercion)', async () => {
    const ipc = installIpcMock()
    ipc.mock('delete_files', () => ({ operationId: 'op-4', operationType: 'delete' as const }))

    await commands.deleteFiles(['/x'], null, null, 'user')

    expect(ipc.lastCall('delete_files')?.payload).toEqual({
      sources: ['/x'],
      volumeId: null,
      config: null,
      initiator: 'user',
    })
  })
})

describe('commands.trashFiles', () => {
  it('forwards optional itemSizes array for accurate progress reporting', async () => {
    const ipc = installIpcMock()
    ipc.mock('trash_files', () => ({ operationId: 'op-5', operationType: 'trash' as const }))

    await commands.trashFiles(['/x', '/y'], [123, 456], null, 'user')

    expect(ipc.lastCall('trash_files')?.payload).toEqual({
      sources: ['/x', '/y'],
      itemSizes: [123, 456],
      config: null,
      initiator: 'user',
    })
  })

  it('accepts a null itemSizes for the "scan during op" path', async () => {
    const ipc = installIpcMock()
    ipc.mock('trash_files', () => ({ operationId: 'op-6', operationType: 'trash' as const }))

    await commands.trashFiles(['/x'], null, null, 'user')

    const payload = ipc.lastCall('trash_files')?.payload as Record<string, unknown> | undefined
    expect(payload?.itemSizes).toBeNull()
  })
})

describe('commands.cancelWriteOperation', () => {
  it('forwards both operationId and rollback flag as positional args', async () => {
    const ipc = installIpcMock()
    ipc.mock('cancel_write_operation', () => undefined)

    const rollback = true
    await commands.cancelWriteOperation('op-7', rollback)

    expect(ipc.lastCall('cancel_write_operation')?.payload).toEqual({
      operationId: 'op-7',
      rollback,
    })
  })
})

describe('commands.scanVolumeForConflicts', () => {
  // Six positional args (the check's own id first), the last two added to let the backend resolve real
  // per-item types/sizes from the source volume. Pin the ordering so a future
  // arg swap (sourceVolumeId ↔ sourcePaths, or either landing in destPath)
  // fails loudly rather than silently degrading the dir-merge classification.
  it('sends all seven args in order with the source-resolution pair populated', async () => {
    const ipc = installIpcMock()
    ipc.mock('scan_volume_for_conflicts', () => [])

    const volumeId = 'ext'
    const sourceItems = [{ name: 'photos', size: 0, modified: null, isDirectory: false }]
    const destPath = '/dest'
    const sourceVolumeId = 'root'
    const sourcePaths = ['/Users/test/photos']
    const onlyFiles = { include: ['*.jpg'], exclude: [] }

    await commands.scanVolumeForConflicts(
      'check-1',
      volumeId,
      sourceItems,
      destPath,
      sourceVolumeId,
      sourcePaths,
      onlyFiles,
    )

    expect(ipc.lastCall('scan_volume_for_conflicts')?.payload).toEqual({
      checkId: 'check-1',
      volumeId,
      sourceItems,
      destPath,
      sourceVolumeId,
      sourcePaths,
      onlyFiles,
    })
  })

  it('passes the source-resolution pair as null when omitted (back-compat)', async () => {
    const ipc = installIpcMock()
    ipc.mock('scan_volume_for_conflicts', () => [])

    await commands.scanVolumeForConflicts('check-1', 'ext', [], '/dest', null, null, null)

    expect(ipc.lastCall('scan_volume_for_conflicts')?.payload).toEqual({
      checkId: 'check-1',
      volumeId: 'ext',
      sourceItems: [],
      destPath: '/dest',
      sourceVolumeId: null,
      sourcePaths: null,
      onlyFiles: null,
    })
  })
})
