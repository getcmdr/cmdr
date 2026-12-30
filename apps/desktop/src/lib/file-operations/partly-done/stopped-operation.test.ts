import { expect, it, vi } from 'vitest'
import type { OperationSnapshot } from '#lib/ipc/bindings.js'
import { stoppedOperation } from './stopped-operation'
import { keptRow } from './test-left-behind'

const hooks = vi.hoisted(() => ({ rows: [] as { snapshot: OperationSnapshot; progress: null }[] }))
vi.mock('../queue/main-window-operations.svelte', () => ({ getMainWindowOperationRows: () => hooks.rows }))
vi.mock('#lib/stores/volume-store.svelte.js', () => ({ getVolumes: () => [] }))

it('names the server of a job this window only watched, whose path is “/”', () => {
  const items = { count: 1, kinds: null, names: ['a'], from: '~/photos', to: 'testnas', zipEdit: null }
  hooks.rows = [{ snapshot: keptRow({ status: 'failed', destination: '/', items }), progress: null }]
  expect(stoppedOperation('op-1', null)).toMatchObject({ sourceName: 'photos', destinationName: 'testnas' })
  hooks.rows = []
  expect(stoppedOperation('op-1', null)).toMatchObject({ sourcePath: null, sourceName: '' })
})
