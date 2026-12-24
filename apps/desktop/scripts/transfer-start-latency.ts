// How long a huge transfer takes to start, and to cancel, in the real app on a release build (#1975).
//
//   node scripts/transfer-start-latency.ts                 # builds, then 200,000 files: move, copy, trash
//   node scripts/transfer-start-latency.ts --binary <path> --files 1000,10000 --ops move --runs 5
//
// It makes its own empty files, starts its own Cmdr (own data dir, own socket, `CMDR_E2E_MODE=1`, so the window
// never takes focus; `--visible` shows it, for the paint's share), selects every file, and presses F6, Enter (or
// F5, or F8). Everything it makes sits in one temp folder that goes at the end. Trash runs on a disk image of its own, so nothing reaches the person's Trash.
//
// The clocks are the webview's `Date.now()` for the keys, the dialogs, the IPC calls, and the events, a 1 ms poll of
// the destination for the first file, and the app's own log lines for the stages inside the backend. One machine, one
// clock. Results and what they mean: `docs/notes/move-start-200k-2026-12-13.md`.
//
// The build is the shipped `release` profile plus the `playwright-e2e` feature, which is the socket the script types
// through. ❌ Not `pnpm test:e2e:playwright:build`: that profile leaves out LTO.

import { type ChildProcess, spawn, spawnSync } from 'node:child_process'
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  realpathSync,
  renameSync,
  rmSync,
  statfsSync,
  unlinkSync,
  writeFileSync,
} from 'node:fs'
import net from 'node:net'
import { loadavg } from 'node:os'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { parseArgs } from 'node:util'
import { reserveFreePort, waitForSocket } from './capture-runtime.ts'
import { EN_US_LOCALE_ARGS, pinUiLanguage } from '../test/e2e-shared/pin-locale.ts'

const desktopDir = join(dirname(fileURLToPath(import.meta.url)), '..')
const repoRoot = join(desktopDir, '..', '..')
const TARGET = process.arch === 'arm64' ? 'aarch64-apple-darwin' : 'x86_64-apple-darwin'

type Op = 'move' | 'copy' | 'trash'
/** `start`: wait for the dialog, press Enter. `cancel`: the same, then Cancel 50 ms later.
 *  `typed-ahead`: Enter 50 ms after the first key, before the dialog is up. */
type Scenario = 'start' | 'cancel' | 'typed-ahead'

const KEYS: Record<Op, string> = { move: 'F6', copy: 'F5', trash: 'F8' }
/** How long a person looks at the open dialog before Enter. */
const LOOK_MS = 600
const CANCEL_AFTER_MS = 50

const { values: args } = parseArgs({
  options: {
    binary: { type: 'string' },
    files: { type: 'string', default: '200000' },
    ops: { type: 'string', default: 'move,copy,trash' },
    scenarios: { type: 'string', default: 'start,cancel,typed-ahead' },
    runs: { type: 'string', default: '3' },
    'max-load': { type: 'string', default: '0' },
    'wait-minutes': { type: 'string', default: '0' },
    'give-up-seconds': { type: 'string', default: '60' },
    'min-free-gb': { type: 'string', default: '80' },
    visible: { type: 'boolean', default: false },
    json: { type: 'string' },
    verbose: { type: 'boolean', default: false },
  },
})

const sleep = (ms: number): Promise<void> => new Promise((resolve) => setTimeout(resolve, ms))

async function until<T>(what: string, budgetMs: number, ask: () => Promise<T | null | false> | T | null | false) {
  const deadline = Date.now() + budgetMs
  for (;;) {
    const answer = await ask()
    if (answer !== null && answer !== false) return answer
    if (Date.now() > deadline) throw new Error(`gave up after ${String(budgetMs)} ms waiting for ${what}`)
    await sleep(100)
  }
}

function buildBinary(): string {
  console.log('Building the release app with the test socket (minutes on a cold target)…')
  const wrapperArgs = ['scripts/tauri-wrapper.ts', 'build', '--no-bundle', '--target', TARGET]
  const res = spawnSync('node', [...wrapperArgs, '--', '--features', 'playwright-e2e'], {
    cwd: desktopDir,
    stdio: 'inherit',
    env: { ...process.env, CMDR_INSTANCE_ID: 'bench-transfer-start' },
  })
  if (res.status !== 0) throw new Error(`the build exited ${String(res.status)}`)
  return join(repoRoot, 'target', TARGET, 'release', 'Cmdr')
}

// ── What runs inside the webview ─────────────────────────────────────────────

interface IpcCall {
  cmd: string
  sent: number
  /** When its arguments were JSON, so `packed - sent` held the webview. */
  packed: number
  answered: number | null
  bytes: number
}

interface Record_ {
  pressed: number
  dialog?: number
  confirmable?: number
  confirmed?: number
  progressDialog?: number
  started?: number
  firstProgress?: number
  firstItems?: number
  cancelPressed?: number
  cancelled?: number
  settled?: number
  refused?: string
  progressEvents: number
  /** Whether WebKit counted the window as on screen, so painted it. */
  visible: boolean
  ipc: IpcCall[]
  /** Stretches over 50 ms in which the webview ran nothing else: no key, click, or paint got through. */
  stalls: { at: number; ms: number }[]
}

/** Installed once per webview. Tauri's `invoke` can't be replaced, but every call is packed by `JSON.stringify` and
 *  answered through its `callbacks` map. */
const PROBE = `(async () => {
  if (window.__bench) return true
  const b = (window.__bench = { rec: null })
  const realStringify = JSON.stringify
  JSON.stringify = (value, ...rest) => {
    const rec = b.rec
    const isCall = rec && value && typeof value === 'object' && 'cmd' in value && 'callback' in value && 'error' in value
    if (!isCall) return realStringify(value, ...rest)
    const call = { cmd: value.cmd, sent: Date.now(), packed: 0, answered: null, bytes: 0 }
    const text = realStringify(value, ...rest)
    call.packed = Date.now()
    call.bytes = text.length
    rec.ipc.push(call)
    const { callbacks } = window.__TAURI_INTERNALS__
    for (const id of [value.callback, value.error]) {
      const run = callbacks.get(id)
      if (run) callbacks.set(id, (data) => { call.answered = Date.now(); b.answered && b.answered(call); return run(data) })
    }
    return text
  }
  const on = (event, run) => window.__TAURI_INTERNALS__.invoke('plugin:event|listen', {
    event, target: { kind: 'Any' },
    handler: window.__TAURI_INTERNALS__.transformCallback((e) => { if (b.rec) run(b.rec, e.payload) }),
  })
  await on('write-progress', (r) => { r.firstProgress ??= Date.now(); r.progressEvents += 1 })
  await on('write-source-items-done', (r) => { r.firstItems ??= Date.now(); b.stopNow && b.stopNow() })
  await on('write-cancelled', (r) => { r.cancelled ??= Date.now() })
  await on('write-error', (r, p) => { r.refused ??= JSON.stringify(p).slice(0, 300) })
  await on('write-settled', (r) => { r.settled ??= Date.now() })
  // A message to itself, over and over: a timer won't do, WebKit slows those in a window nobody sees.
  const beat = new MessageChannel()
  let last = 0
  beat.port1.onmessage = () => {
    const now = Date.now()
    if (now - last > 50) b.rec.stalls.push({ at: last, ms: now - last })
    last = now
    b.tick && b.tick(now)
    if (!b.rec.settled && !b.rec.refused) beat.port2.postMessage(0)
  }
  b.start = () => { last = Date.now(); beat.port2.postMessage(0) }
  return true
})()`

/** One press, played inside the webview so no socket round trip sits between two keys. */
function pressScript(op: Op, scenario: Scenario): string {
  const confirm = op === 'trash' ? 'delete-confirmation' : 'transfer-confirmation'
  const START_COMMANDS = ['move_between_volumes', 'copy_between_volumes', 'trash_files', 'delete_files']
  return `(() => {
    const b = window.__bench
    const rec = (b.rec = { pressed: Date.now(), visible: document.visibilityState === 'visible', progressEvents: 0, ipc: [], stalls: [] })
    const key = (name) => {
      const el = document.activeElement || document.body
      const init = { key: name, code: name, bubbles: true, cancelable: true }
      el.dispatchEvent(new KeyboardEvent('keydown', init))
      el.dispatchEvent(new KeyboardEvent('keyup', init))
    }
    const progress = () => document.querySelector('[data-dialog-id="transfer-progress"]')
    const pressCancel = () => {
      const button = [...(progress()?.querySelectorAll('button') ?? [])].find((x) => x.textContent.trim() === 'Cancel')
      if (!button || button.disabled) return false
      rec.cancelPressed = Date.now()
      button.click()
      return true
    }
    const enter = () => {
      if (rec.confirmed) return
      rec.confirmed = Date.now()
      key('Enter')
      
    }
    // Timed keys ride the heartbeat, for the same reason it isn't a timer.
    b.tick = (now) => {
      const enterAt = ${scenario === 'typed-ahead' ? `rec.pressed + ${String(CANCEL_AFTER_MS)}` : `rec.confirmable + ${String(LOOK_MS)}`}
      if (!rec.confirmed && now >= enterAt) enter()
      if (${String(scenario === 'cancel')} && !rec.cancelPressed && now >= rec.confirmed + ${String(CANCEL_AFTER_MS)}) pressCancel()
    }
    b.answered = (call) => { if (${JSON.stringify(START_COMMANDS)}.includes(call.cmd)) rec.started ??= call.answered }
    // Every scenario stops itself once files start to land, so a run costs seconds and little is moved.
    b.stopNow = () => { if (!rec.cancelPressed) pressCancel() }
    const look = () => {
      const dialog = document.querySelector('[data-dialog-id="${confirm}"]')
      if (dialog) {
        rec.dialog ??= Date.now()
        const button = dialog.querySelector('.btn-primary, .btn-danger')
        if (button && !button.disabled) rec.confirmable ??= Date.now()
      }
      if (progress()) rec.progressDialog ??= Date.now()
      if (rec.progressDialog && rec.settled) observer.disconnect()
    }
    const observer = new MutationObserver(look)
    observer.observe(document.body, { childList: true, subtree: true, attributes: true, attributeFilter: ['disabled'] })
    key(${JSON.stringify(KEYS[op])})
    b.start()
    return true
  })()`
}

// ── The app under test ───────────────────────────────────────────────────────

class App {
  private readonly proc: ChildProcess
  private readonly socketPath: string
  private readonly dataDir: string
  private readonly port: number

  private constructor(proc: ChildProcess, socketPath: string, dataDir: string, port: number) {
    this.proc = proc
    this.socketPath = socketPath
    this.dataDir = dataDir
    this.port = port
  }

  static async launch(binary: string, root: string, startPath: string): Promise<App> {
    nobodyIsHere()
    const dataDir = join(root, 'data')
    mkdirSync(dataDir, { recursive: true })
    const { version } = JSON.parse(readFileSync(join(desktopDir, 'package.json'), 'utf8')) as { version: string }
    // Indexing stays off: a fresh data dir would scan the whole drive under the measurement.
    const settings = {
      isOnboarded: true,
      'analytics.enabled': false,
      'updates.autoCheck': false,
      'whatsNew.showOnUpdate': false,
      'whatsNew.lastSeenVersion': version,
      'indexing.enabled': false,
      'mediaIndex.enabled': false,
    }
    writeFileSync(join(dataDir, 'settings.json'), JSON.stringify(settings))
    pinUiLanguage(dataDir)
    const socketPath = join('/tmp', `cmdr-transfer-start-${String(process.pid)}.sock`)
    const port = await reserveFreePort()
    const proc = spawn(binary, [...EN_US_LOCALE_ARGS], {
      stdio: 'ignore',
      env: {
        ...process.env,
        CMDR_INSTANCE_ID: `e2e-transfer-start-${String(process.pid)}`,
        CMDR_DATA_DIR: dataDir,
        CMDR_PLAYWRIGHT_SOCKET: socketPath,
        CMDR_MCP_PORT: String(port),
        CMDR_MCP_ENABLED: '1',
        ...(args.visible ? {} : { CMDR_E2E_MODE: '1' }),
        CMDR_E2E_START_PATH: startPath,
        CMDR_E2E_SKIP_VIRTUAL_MTP_SETUP: '1',
        CMDR_MOCK_FDA: 'granted',
        CMDR_SECRET_STORE: 'file',
      },
    })
    const app = new App(proc, socketPath, dataDir, port)
    try {
      await waitForSocket(socketPath, 60_000)
      await until('the panes', 60_000, () =>
        app.evaluate<boolean>(`document.querySelectorAll('.file-pane').length === 2`).catch(() => false),
      )
      await app.evaluate(PROBE)
    } catch (e) {
      await app.stop()
      throw e
    }
    return app
  }

  evaluate<T>(script: string): Promise<T> {
    return new Promise((resolve, reject) => {
      const socket = net.connect(this.socketPath)
      let answer = ''
      socket.on('error', reject)
      socket.on('connect', () => socket.write(`${JSON.stringify({ type: 'eval', script })}\n`))
      socket.on('data', (chunk) => {
        answer += chunk.toString()
        if (!answer.includes('\n')) return
        socket.end()
        const reply = JSON.parse(answer) as { ok: boolean; data?: T; error?: string }
        if (reply.ok) resolve(reply.data as T)
        else reject(new Error(`the webview refused: ${reply.error ?? 'no reason'}`))
      })
    })
  }

  private async rpc(method: string, params: unknown): Promise<string> {
    const token = readFileSync(join(this.dataDir, 'mcp.token'), 'utf8').trim()
    const res = await fetch(`http://127.0.0.1:${String(this.port)}/mcp`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${token}` },
      body: JSON.stringify({ jsonrpc: '2.0', id: 1, method, params }),
    })
    const reply = (await res.json()) as { error?: { message: string }; result?: unknown }
    if (reply.error) throw new Error(`${method}: ${reply.error.message}`)
    return JSON.stringify(reply.result)
  }

  tool(name: string, params: unknown): Promise<string> {
    return this.rpc('tools/call', { name, arguments: params })
  }

  state(): Promise<string> {
    return this.rpc('resources/read', { uri: 'cmdr://state' })
  }

  /** The log lines written since `from`, as `[epoch ms, text]`. */
  logSince(from: number): [number, string][] {
    const dir = join(this.dataDir, 'logs')
    const files = existsSync(dir) ? readdirSync(dir).filter((name) => name.includes('.log')) : []
    return files
      .flatMap((name) => readFileSync(join(dir, name), 'utf8').split('\n'))
      .map((line): [number, string] => [Date.parse(line.slice(0, line.indexOf(' '))), line])
      .filter(([at]) => at >= from)
      .sort((a, b) => a[0] - b[0])
  }

  /** Stops the app this script started, by its own pid. */
  async stop(): Promise<void> {
    if (this.proc.exitCode === null) {
      this.proc.kill('SIGTERM')
      for (let i = 0; i < 50 && this.proc.exitCode === null && this.proc.signalCode === null; i++) await sleep(100)
      if (this.proc.exitCode === null && this.proc.signalCode === null) this.proc.kill('SIGKILL')
    }
    rmSync(this.socketPath, { force: true })
  }
}

// ── One run ──────────────────────────────────────────────────────────────────

interface Run {
  op: Op
  files: number
  scenario: Scenario
  load: number
  rec: Record_
  firstFile: number | null
  log: [number, string][]
}

const fileName = (i: number): string => `file-${String(i).padStart(7, '0')}.txt`

function makeFiles(dir: string, count: number): void {
  mkdirSync(dir, { recursive: true })
  for (let i = 1; i <= count; i++) writeFileSync(join(dir, fileName(i)), '')
}

/** Puts the tree back: a move's files return, a copy's go. */
function putBack(op: Op, source: string, dest: string): void {
  for (const name of readdirSync(dest)) {
    if (op === 'move') renameSync(join(dest, name), join(source, name))
    else unlinkSync(join(dest, name))
  }
}

/** A visible run takes the focus, so only while nobody has touched this Mac for ten minutes. */
function nobodyIsHere(): void {
  if (!args.visible) return
  const { stdout } = spawnSync('ioreg', ['-c', 'IOHIDSystem', '-r', '-d', '1'], { encoding: 'utf8' })
  const idleNs = Number(/"HIDIdleTime" = (\d+)/.exec(stdout)?.[1] ?? 0)
  if (idleNs < 600e9) throw new Error('--visible takes the focus, and somebody used this Mac in the last ten minutes')
}

let waitedMs = 0

/** Waits for `--max-load`, up to `--wait-minutes` over the whole script; each run records the load it got. */
async function calmMachine(): Promise<void> {
  const max = Number(args['max-load'])
  while (max > 0 && loadavg()[0] >= max && waitedMs < Number(args['wait-minutes']) * 60_000) {
    await sleep(5_000)
    waitedMs += 5_000
  }
}

function checkDisk(root: string): void {
  const { bavail, bsize } = statfsSync(root)
  const freeGb = (bavail * bsize) / 1e9
  if (freeGb < Number(args['min-free-gb'])) throw new Error(`only ${freeGb.toFixed(0)} GB free: stopping`)
}

/** Selects every file in the left pane and puts the keyboard there, once the rows hold still. */
async function selectAll(app: App, present: number): Promise<void> {
  // The rows have to hold still first: the pane hears of files put back a moment after they land.
  let quiet = { revision: '', since: Date.now() }
  await until(`the left pane to settle on ${String(present)} files`, 120_000, async () => {
    const state = await app.state()
    const revision = /rowRevision: (\d+)/.exec(state)?.[1] ?? 'none'
    const complete = state.includes(`totalFiles: ${String(present + 1)}\\n`) && revision !== 'none'
    if (!complete || revision !== quiet.revision) quiet = { revision, since: Date.now() }
    return complete && Date.now() - quiet.since > 2_000
  })
  await until('the whole selection', 120_000, async () => {
    // Refused while the rows still move, so asked again.
    const taken = await app.tool('select', { pane: 'left', all: true }).catch(() => null)
    return taken !== null && (await app.state()).includes(`selected: ${String(present)}\\n`)
  })
  await until('the focused left pane', 10_000, () =>
    app.evaluate<boolean>(`(() => {
      const pane = document.querySelectorAll('.file-pane')[0]
      if (!pane.classList.contains('is-focused')) { pane.click(); return false }
      if (!pane.contains(document.activeElement)) pane.focus()
      return true
    })()`),
  )
}

/** Presses the keys and waits for the operation to be over. `null` when no dialog opened: the app refuses a
 *  press on rows that just changed, and macOS can report the new files half a minute late. */
async function press(app: App, op: Op, scenario: Scenario): Promise<Record_ | null> {
  await app.evaluate(pressScript(op, scenario))
  const pressedAt = Date.now()
  // An operation still not over by then is itself an answer: the figures it never reached print as a dash,
  // and the app is stopped with it (its files are the script's own).
  const giveUp = pressedAt + Number(args['give-up-seconds']) * 1000
  for (;;) {
    const rec = await app.evaluate<Record_>('window.__bench.rec')
    if (rec.refused) throw new Error(`the operation refused: ${rec.refused}`)
    if (!rec.dialog && Date.now() > pressedAt + 10_000) return null
    if (rec.settled || Date.now() > giveUp) return rec
    await sleep(100)
  }
}

async function runOnce(app: App, op: Op, files: number, scenario: Scenario, left: string, right: string): Promise<Run> {
  // The trashed ones are gone for good, so a trash run starts with a few files fewer than it was given.
  const names = readdirSync(left).filter((name) => name.startsWith('file-'))
  const first = names.sort()[0]
  for (let attempt = 1; attempt <= 6; attempt++) {
    await selectAll(app, names.length)
    if (loadavg()[0] >= Number(args['max-load']) && Number(args['max-load']) > 0) {
      await calmMachine()
      // The rows may have changed during the wait.
      await selectAll(app, names.length)
    }
    nobodyIsHere()
    const load = loadavg()[0]
    await sleep(500)

    // The first file at the destination, off the disk itself.
    let firstFile: number | null = null
    let watching = true
    const watch = (async () => {
      while (watching && firstFile === null) {
        if (op === 'trash' ? !existsSync(join(left, first)) : existsSync(join(right, first))) firstFile = Date.now()
        else await sleep(1)
      }
    })()
    const rec = await press(app, op, scenario).finally(() => (watching = false))
    await watch
    if (rec === null) continue
    await sleep(300)
    return { op, files, scenario, load, rec, firstFile, log: app.logSince(rec.pressed) }
  }
  throw new Error('the pane never held still long enough to start anything')
}

// ── The report ───────────────────────────────────────────────────────────────

const median = (values: number[]): number => {
  const sorted = [...values].sort((a, b) => a - b)
  const mid = Math.floor(sorted.length / 2)
  return sorted.length % 2 ? sorted[mid] : Math.round((sorted[mid - 1] + sorted[mid]) / 2)
}

/** Each figure as `median (every run)`, in ms; a dash when no run reached it. */
function figure(runs: Run[], ask: (run: Run) => number | null | undefined): string {
  const values = runs.map(ask).filter((v): v is number => typeof v === 'number' && Number.isFinite(v))
  return values.length === 0 ? '–' : `${String(median(values))} (${values.join(', ')})`
}

function since(run: Run, from: keyof Record_, to: number | null | undefined): number | null {
  const start = run.rec[from]
  return typeof start === 'number' && typeof to === 'number' ? to - start : null
}

function report(runs: Run[]): void {
  const { op, files, scenario } = runs[0]
  const loads = runs.map((run) => run.load.toFixed(1)).join(', ')
  const unfinished = runs.filter((run) => !run.rec.settled).length
  console.log(
    `\n${op}, ${files.toLocaleString('en-US')} files, ${scenario}, ${runs[0].rec.visible ? 'visible' : 'hidden'} window (load ${loads}); ms, median (each run)`,
  )
  const line = (what: string, ask: (run: Run) => number | null | undefined): void => {
    console.log(`  ${what.padEnd(44)} ${figure(runs, ask)}`)
  }
  if (unfinished > 0)
    console.log(
      `  ${String(unfinished)} of ${String(runs.length)} not over after ${args['give-up-seconds']} s, so stopped`,
    )
  line(`${KEYS[op]} → dialog`, (r) => since(r, 'pressed', r.rec.dialog))
  line(`${KEYS[op]} → its button can be pressed`, (r) => since(r, 'pressed', r.rec.confirmable))
  line('Enter → progress dialog', (r) => since(r, 'confirmed', r.rec.progressDialog))
  line('Enter → operation id', (r) => since(r, 'confirmed', r.rec.started))
  line('Enter → first progress', (r) => since(r, 'confirmed', r.rec.firstProgress))
  line('Enter → first file', (r) => since(r, 'confirmed', r.firstFile))
  line('Enter → Cancel pressed', (r) => since(r, 'confirmed', r.rec.cancelPressed))
  line('Cancel → cancelled', (r) => since(r, 'cancelPressed', r.rec.cancelled))
  line('Cancel → settled', (r) => since(r, 'cancelPressed', r.rec.settled))
  line('longest webview stall after the key', (r) =>
    Math.max(0, ...r.rec.stalls.filter((s) => s.at < (r.rec.confirmed ?? Infinity)).map((s) => s.ms)),
  )
  line('longest webview stall after Enter', (r) =>
    Math.max(0, ...r.rec.stalls.filter((s) => s.at + s.ms > (r.rec.confirmed ?? Infinity)).map((s) => s.ms)),
  )

  const last = runs[runs.length - 1]
  console.log(`  IPC calls of the last run over 20 ms or 100 kB (ms after ${KEYS[op]}):`)
  for (const call of last.rec.ipc) {
    if (call.sent > (last.rec.firstProgress ?? Infinity) || call.cmd.startsWith('plugin:playwright')) continue
    const took = call.answered === null ? null : call.answered - call.sent
    if ((took ?? Infinity) < 20 && call.bytes < 100_000) continue
    const at = String(call.sent - last.rec.pressed).padStart(6)
    console.log(
      `  ${at}  ${call.cmd}: ${took === null ? 'no answer' : `${String(took)} ms`}, ${String(call.bytes)} B sent, packed in ${String(call.packed - call.sent)} ms`,
    )
  }
  console.log(`  Backend stages of the last run (ms after ${KEYS[op]}):`)
  for (const [at, text] of last.log) {
    if (
      !args.verbose &&
      !/(move|copy|trash) (command|start):|operation:|started with operationId|admit |Cancel/.test(text)
    )
      continue
    console.log(`  ${String(at - last.rec.pressed).padStart(6)}  ${text.slice(text.indexOf(' ') + 1, 230)}`)
  }
}

// ── Main ─────────────────────────────────────────────────────────────────────

/** A disk image under `root`, so a trash lands in the image's own Trash. Answers its mount point. */
function mountImage(root: string): string {
  const image = join(root, 'trash.sparseimage')
  const mount = join(root, 'trash-disk')
  mkdirSync(mount)
  const run = (...hdiutil: string[]): void => {
    const res = spawnSync('hdiutil', hdiutil, { encoding: 'utf8' })
    if (res.status !== 0) throw new Error(`hdiutil ${hdiutil[0]}: ${res.stderr}`)
  }
  run('create', '-size', '4g', '-type', 'SPARSE', '-fs', 'APFS', '-volname', 'cmdr-bench', image)
  run('attach', image, '-nobrowse', '-mountpoint', mount)
  return mount
}

async function main(): Promise<void> {
  if (process.platform !== 'darwin') throw new Error('macOS only: the keys and the trash image are its own')
  const binary = args.binary ?? buildBinary()
  const root = mkdtempSync(join(realpathSync('/tmp'), 'cmdr-transfer-start-'))
  const all: Run[] = []
  let image: string | null = null
  const stopped = { app: null as App | null }
  const cleanUp = async (): Promise<void> => {
    await stopped.app?.stop()
    if (image) spawnSync('hdiutil', ['detach', image, '-force'])
    if (image && spawnSync('mount', { encoding: 'utf8' }).stdout.includes(image)) {
      throw new Error(`${image} is still mounted, so ${root} stays: detach it, then delete the folder`)
    }
    rmSync(root, { recursive: true, force: true })
  }
  process.once('SIGINT', () => void cleanUp().finally(() => process.exit(130)))
  process.once('SIGTERM', () => void cleanUp().finally(() => process.exit(143)))
  try {
    for (const files of args.files.split(',').map(Number)) {
      const ops = args.ops.split(',') as Op[]
      // Move and copy share one tree: each run puts back what it moved or copied.
      for (const group of [ops.filter((op) => op !== 'trash'), ops.filter((op) => op === 'trash')]) {
        if (group.length === 0) continue
        checkDisk(root)
        if (group[0] === 'trash') image ??= mountImage(root)
        const tree = join(group[0] === 'trash' && image ? image : root, `tree-${String(files)}`)
        const [left, right] = [join(tree, 'left'), join(tree, 'right')]
        makeFiles(left, files)
        mkdirSync(right)
        for (const op of group) {
          for (const scenario of args.scenarios.split(',') as Scenario[]) {
            const runs: Run[] = []
            for (let i = 0; i < Number(args.runs); i++) {
              // A fresh app a run: one that saw files put back hears of them for many seconds, and
              // rightly refuses to start on rows that still change.
              const app = (stopped.app = await App.launch(binary, root, tree))
              runs.push(await runOnce(app, op, files, scenario, left, right))
              await app.stop()
              stopped.app = null
              rmSync(join(root, 'data'), { recursive: true, force: true })
              putBack(op, left, right)
            }
            report(runs)
            all.push(...runs)
          }
        }
        rmSync(tree, { recursive: true, force: true })
      }
    }
  } finally {
    await cleanUp()
    if (args.json) writeFileSync(args.json, JSON.stringify(all))
  }
}

await main()
