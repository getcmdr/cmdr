/**
 * The plugin socket speaks one reply line per command, in order, with no ids. A command sent
 * while an earlier one is still unanswered (a fire-and-forget `evaluate`) must still get ITS
 * OWN reply: the patched client (`patches/@srsholmes__tauri-playwright@0.4.1.patch`) sends one
 * command at a time. Unpatched, the later command's waiter swallowed the earlier reply and
 * every later command read the previous command's response (`leaked.join is not a function`).
 *
 * Runs in a child Node process: Vitest aliases the package to a shim and fences the happy-dom
 * environment off from the network, and this test needs the REAL client over a REAL socket.
 */
import { execFileSync } from 'node:child_process'
import { mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import path from 'node:path'
import { pathToFileURL } from 'node:url'
import { afterEach, beforeEach, expect, test } from 'vitest'

const SCENARIO = `
import net from 'node:net'
const { PluginClient } = await import(process.env.PKG_URL)
const sock = process.env.SOCKET_PATH
// Echo each command's \`n\` back, the first one only after a delay (a slow eval).
const server = net.createServer((socket) => {
  let buf = ''
  socket.on('data', (d) => {
    buf += d.toString()
    let i
    while ((i = buf.indexOf('\\n')) >= 0) {
      const cmd = JSON.parse(buf.slice(0, i))
      buf = buf.slice(i + 1)
      setTimeout(() => socket.write(JSON.stringify({ ok: true, data: cmd.n }) + '\\n'), cmd.n === 1 ? 150 : 0)
    }
  })
})
await new Promise((r) => server.listen(sock, r))
const client = new PluginClient(sock)
await client.connect()
const first = client.send({ n: 1 })
const second = client.send({ n: 2 })
const got = await Promise.race([
  Promise.all([first, second]).then((rs) => rs.map((r) => r.data)),
  new Promise((r) => setTimeout(() => r('timeout'), 2000)),
])
console.log(JSON.stringify(got))
client.disconnect()
server.close()
process.exit(0)
`

// Made and removed here, ❌ not in the child: a child that dies on its way never reaches its own cleanup.
let dir: string

beforeEach(() => {
  dir = mkdtempSync(path.join(tmpdir(), 'cmdr-plugin-client-'))
})

afterEach(() => {
  rmSync(dir, { recursive: true, force: true })
})

test('two commands in flight each get their own reply, in send order', () => {
  const pkgUrl = pathToFileURL(path.join(process.cwd(), 'node_modules/@srsholmes/tauri-playwright/dist/index.js')).href
  const out = execFileSync(process.execPath, ['--input-type=module', '-e', SCENARIO], {
    env: { ...process.env, PKG_URL: pkgUrl, SOCKET_PATH: path.join(dir, 'p.sock') },
    encoding: 'utf8',
  })
  expect(JSON.parse(out.trim())).toEqual([1, 2])
})
