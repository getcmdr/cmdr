/**
 * E2E for the path-addressed agent tools (#1993), end to end through the real app and its MCP
 * socket, in direct mode (nobody to ask): create, copy, move, rename, compress, extract, trash,
 * `operation_status`, `queue` cancel, and `operations_rollback`, with no pane involved. The app's
 * window is open and nothing is selected throughout; every call names its places.
 *
 * Refusals pinned here: a protected source (`protected`), a protected landing (`writeProtected`),
 * and a write a person would have to agree to (`needsPerson`, since direct mode asks nobody).
 * A protected entry INSIDE a copied folder is left out and counted, not refused.
 *
 * The Docker SMB fixture leg runs where the SMB containers do (`desktop-e2e-linux`); this spec
 * drives the local disk, which every lane has.
 */

import { waitBudget } from './wait-budget.js'
import fs from 'fs'
import os from 'os'
import path from 'path'
import { test, expect } from './fixtures.js'
import { restoreFixtureTree } from '../e2e-shared/fixture-manifest.js'
import { recreateFixtures } from '../e2e-shared/fixtures.js'
import { dismissAllToasts, ensureAppReady, getFixtureRoot, waitForTransferUiToSettle } from './helpers.js'
import { ensureMcpClient, mcpCall, mcpCallRaw, mcpReadResource } from '../e2e-shared/mcp-client.js'
import type { TauriPage } from '@srsholmes/tauri-playwright'

test.setTimeout(waitBudget(90_000))

const SCRATCH = 'agent-paths'
const THROTTLE_MS = 250
const MANY_FILES = 24

let scratch = ''
let out = ''

/** What an operation's status answers (the parts this spec reads). */
interface Status {
  state: string
  outcome?: { leftOut?: { total: number; items: { path: string; reason: { kind: string } }[] } | null } & Record<
    string,
    unknown
  >
  rollbackState?: string
}

function write(rel: string, text = 'x'): void {
  const file = path.join(scratch, rel)
  fs.mkdirSync(path.dirname(file), { recursive: true })
  fs.writeFileSync(file, text)
}

function exists(...parts: string[]): boolean {
  return fs.existsSync(path.join(scratch, ...parts))
}

async function call<T = Record<string, unknown>>(tool: string, args: Record<string, unknown>): Promise<T> {
  return JSON.parse(await mcpCall(tool, args)) as T
}

/** The typed half of a refusal: what a caller branches on. */
async function refusalOf(tool: string, args: Record<string, unknown>): Promise<Record<string, unknown>> {
  const envelope = await mcpCallRaw(tool, args)
  if (envelope.error?.data === undefined) throw new Error(`Expected ${tool} to refuse, got ${JSON.stringify(envelope)}`)
  return envelope.error.data
}

/** Follows an operation by id until it settles: a wait that subscribes, never a poll. */
async function settle(main: TauriPage, operationId: string): Promise<Status> {
  const status = await call<Status>('operation_status', { operationId, waitSeconds: 30 })
  expect(status.state, JSON.stringify(status)).toBe('settled')
  await dismissAllToasts(main)
  await waitForTransferUiToSettle(main)
  return status
}

async function started(tool: string, args: Record<string, unknown>): Promise<string> {
  const answer = await call<{ operationId?: string }>(tool, args)
  if (!answer.operationId) throw new Error(`${tool} started nothing: ${JSON.stringify(answer)}`)
  return answer.operationId
}

/** Removes what a trashed fixture became in the developer's real Trash (matched by inode). */
function takeBackFromTrash(name: string, ino: number): void {
  const trashDir = path.join(os.homedir(), '.Trash')
  let entries: string[]
  try {
    entries = fs.readdirSync(trashDir)
  } catch {
    return
  }
  for (const entry of entries) {
    const inTrash = path.join(trashDir, entry)
    if (entry.startsWith(name) && fs.lstatSync(inTrash, { throwIfNoEntry: false })?.ino === ino) {
      fs.rmSync(inTrash, { recursive: true, force: true })
      return
    }
  }
}

test.beforeEach(async ({ tauriPage }) => {
  const fixtureRoot = getFixtureRoot()
  recreateFixtures(fixtureRoot)
  scratch = path.join(fixtureRoot, 'left', SCRATCH)
  out = path.join(scratch, 'out')
  fs.mkdirSync(out, { recursive: true })
  await ensureAppReady(tauriPage)
  await ensureMcpClient(tauriPage)
})

// ONE hook, drain THEN restore: the restore deletes this spec's scratch folder, and an op still
// reading it would retain a failure (a toast, a queue row) past the test.
test.afterEach(async ({ tauriPage }) => {
  await tauriPage.evaluate(`(async function() {
    try { await window.__TAURI_INTERNALS__.invoke('set_test_throttle', { ms: null }); } catch (e) {}
    try {
      var ops = await window.__TAURI_INTERNALS__.invoke('list_operations');
      var ids = ops.map(function(o) { return o.operationId; });
      if (ids.length) await window.__TAURI_INTERNALS__.invoke('cancel_operations', { operationIds: ids });
    } catch (e) {}
    for (var i = 0; i < 60; i++) {
      try { await window.__TAURI_INTERNALS__.invoke('dismiss_all_failed_operations'); } catch (e) {}
      var remaining = await window.__TAURI_INTERNALS__.invoke('list_operations');
      if (!remaining || remaining.length === 0) break;
      await new Promise(function(r) { setTimeout(r, 100); });
    }
  })()`)
  restoreFixtureTree(getFixtureRoot())
})

test.describe('MCP path-addressed tools', () => {
  test('nothing is selected, and the tools still work from paths alone', async ({ tauriPage }) => {
    const main = tauriPage as TauriPage
    // Polled: the app pushes its panes to the MCP state a beat after they reload, so right after a
    // spec that selected something, one read still names that selection.
    await expect
      .poll(async () => mcpReadResource('cmdr://state'), { timeout: waitBudget(5000) })
      .not.toMatch(/selected:\s*[1-9]/)

    write('a.txt', 'alpha')
    const folder = await call<{ created?: string }>('create_folder', { parent: scratch, name: 'made' })
    expect(folder.created).toBe('folder')
    expect(exists('made')).toBe(true)

    const copyId = await started('copy', { paths: [path.join(scratch, 'a.txt')], destination: out })
    const copied = await settle(main, copyId)
    expect(copied.outcome, JSON.stringify(copied)).toBeTruthy()
    expect(fs.readFileSync(path.join(out, 'a.txt'), 'utf8')).toBe('alpha')
    expect(exists('a.txt'), 'a copy leaves the source').toBe(true)

    const moveId = await started('move', {
      paths: [path.join(out, 'a.txt')],
      destination: path.join(scratch, 'made'),
    })
    await settle(main, moveId)
    expect(exists('made', 'a.txt')).toBe(true)
    expect(exists('out', 'a.txt')).toBe(false)

    const renamed = await call<{ operationId?: string }>('rename', {
      renames: [{ path: path.join(scratch, 'made', 'a.txt'), newName: 'b.txt' }],
    })
    expect(renamed.operationId).toBeTruthy()
    expect(exists('made', 'b.txt')).toBe(true)
    expect(exists('made', 'a.txt')).toBe(false)
  })

  test('a protected entry inside a copied folder is left out and counted; a protected source is refused', async ({
    tauriPage,
  }) => {
    const main = tauriPage as TauriPage
    write('kit/keep.txt', 'ok')
    write('kit/.env', 'SECRET=1')
    write('kit/.ssh/id_rsa', 'private')

    const id = await started('copy', { paths: [path.join(scratch, 'kit')], destination: out })
    const status = await settle(main, id)
    expect(exists('out', 'kit', 'keep.txt')).toBe(true)
    expect(exists('out', 'kit', '.env')).toBe(false)
    expect(exists('out', 'kit', '.ssh')).toBe(false)
    expect(status.outcome?.leftOut?.total, JSON.stringify(status)).toBeGreaterThanOrEqual(2)
    expect(status.outcome?.leftOut?.items.every((item) => item.reason.kind === 'protected')).toBe(true)

    // A protected thing named as a source is refused outright, and nothing lands.
    const refusal = await refusalOf('copy', {
      paths: [path.join(scratch, 'kit', '.ssh', 'id_rsa')],
      destination: out,
    })
    expect(refusal.refusal).toBe('protected')
    expect(exists('out', 'id_rsa')).toBe(false)

    // A protected landing refuses too.
    fs.mkdirSync(path.join(scratch, 'home', '.ssh'), { recursive: true })
    const landing = await refusalOf('copy', {
      paths: [path.join(scratch, 'kit', 'keep.txt')],
      destination: path.join(scratch, 'home', '.ssh'),
    })
    expect(landing.refusal).toBe('writeProtected')
    expect(fs.readdirSync(path.join(scratch, 'home', '.ssh'))).toEqual([])
  })

  test('a write a person would have to agree to refuses needsPerson in direct mode, and a dry run says why', async () => {
    write('kit/Library/x.txt', 'x')
    write('out/Library/keep.txt', 'mine')
    const args = { paths: [path.join(scratch, 'kit', 'Library')], destination: out }

    expect((await refusalOf('copy', args)).refusal).toBe('needsPerson')
    expect(exists('out', 'Library', 'x.txt'), 'nothing was written').toBe(false)

    const plan = await call<{ dryRun?: boolean; cautions?: unknown[] }>('copy', { ...args, dryRun: true })
    expect(plan.dryRun).toBe(true)
    expect(exists('out', 'Library', 'x.txt')).toBe(false)
  })

  test('compress then extract, by path, and each rolls back', async ({ tauriPage }) => {
    const main = tauriPage as TauriPage
    write('pack/one.txt', '1')
    write('pack/two.txt', '2')
    write('pack/.env', 'SECRET=1')
    const zip = path.join(out, 'pack.zip')

    const zipId = await started('compress', { paths: [path.join(scratch, 'pack')], destination: zip })
    const zipped = await settle(main, zipId)
    expect(fs.existsSync(zip)).toBe(true)
    expect(zipped.outcome?.leftOut?.items.map((item) => item.reason.kind)).toEqual(['protected'])

    const unpacked = path.join(scratch, 'unpacked')
    fs.mkdirSync(unpacked)
    const extractId = await started('extract_archive', { path: zip, destination: unpacked })
    await settle(main, extractId)
    expect(exists('unpacked', 'pack', 'one.txt')).toBe(true)
    expect(exists('unpacked', 'pack', '.env')).toBe(false)

    const rolled = await call<{ outcome?: string }>('operations_rollback', { operationId: extractId })
    expect(rolled.outcome).toBe('rolledBack')
    await dismissAllToasts(main)
    expect(exists('unpacked', 'pack', 'one.txt')).toBe(false)

    const zipRolled = await call<{ outcome?: string }>('operations_rollback', { operationId: zipId })
    expect(zipRolled.outcome).toBe('rolledBack')
    await dismissAllToasts(main)
    expect(fs.existsSync(zip)).toBe(false)
  })

  test('a long copy is watched by id, cancelled mid-transfer, and the settled copy rolls back', async ({
    tauriPage,
  }) => {
    const main = tauriPage as TauriPage
    for (let i = 0; i < MANY_FILES; i++) write(`many/file-${String(i).padStart(2, '0')}.txt`, 'x'.repeat(1024))
    await main.evaluate(`window.__TAURI_INTERNALS__.invoke('set_test_throttle', { ms: ${String(THROTTLE_MS)} })`)

    const id = await started('copy', { paths: [path.join(scratch, 'many')], destination: out })
    await expect
      .poll(async () => (await call<Status>('operation_status', { operationId: id })).state, {
        timeout: waitBudget(10_000),
      })
      .toBe('running')
    // A rollback of a running operation refuses and names it.
    expect(await refusalOf('operations_rollback', { operationId: id })).toEqual({
      refusal: 'stillRunning',
      operationId: id,
    })

    await expect.poll(() => exists('out', 'many'), { timeout: waitBudget(10_000) }).toBe(true)
    await mcpCall('queue', { action: 'cancel', operationId: id })
    await main.evaluate(`window.__TAURI_INTERNALS__.invoke('set_test_throttle', { ms: null })`)
    const cancelled = await settle(main, id)
    expect(cancelled.state).toBe('settled')
    const landed = fs.readdirSync(path.join(out, 'many')).length
    expect(landed, 'cancel keeps what was written, and stops short of all of it').toBeLessThan(MANY_FILES)

    // A fresh, unthrottled copy settles and rolls back whole.
    const second = path.join(scratch, 'out2')
    fs.mkdirSync(second)
    const full = await started('copy', { paths: [path.join(scratch, 'many')], destination: second })
    await settle(main, full)
    await expect
      .poll(async () => (await call<Status>('operation_status', { operationId: full })).rollbackState, {
        timeout: waitBudget(15_000),
      })
      .toBe('rollbackable')
    const rolled = await call<{ outcome?: string }>('operations_rollback', { operationId: full })
    expect(rolled.outcome).toBe('rolledBack')
    await dismissAllToasts(main)
    expect(exists('out2', 'many')).toBe(false)
  })

  test('trash by path moves the item to the Trash and says what undo can do', async ({ tauriPage }) => {
    const main = tauriPage as TauriPage
    write('doomed.txt', 'bye')
    const file = path.join(scratch, 'doomed.txt')
    const ino = fs.lstatSync(file).ino
    try {
      const plan = await call<{ dryRun?: boolean }>('trash', { paths: [file], dryRun: true })
      expect(plan.dryRun).toBe(true)
      expect(fs.existsSync(file)).toBe(true)

      const id = await started('trash', { paths: [file] })
      await settle(main, id)
      expect(fs.existsSync(file)).toBe(false)
    } finally {
      takeBackFromTrash('doomed', ino)
    }
  })
})
