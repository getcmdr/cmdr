/**
 * Fails when the slices CI cuts the E2E suite into would leave a test unrun, so a split gone wrong (a
 * Playwright update that reads our weights differently, say) is red, never a smaller green suite.
 * `test/e2e-linux/DETAILS.md` § CI: build once, test in four slices.
 *
 * Usage (from `apps/desktop/`, in the environment the slice ran in): `tsx scripts/check-e2e-slices.ts
 * 2/4 <the run's JSON report>`. It asks Playwright for the whole list and for each slice's, which starts
 * no test, and holds them against each other and against the report.
 */

import { execFile } from 'node:child_process'
import { readFileSync } from 'node:fs'
import { promisify } from 'node:util'
import { parseShard, type ReportSuite, sliceProblems, type TestList, testsIn } from './e2e-slices-lib.ts'

const parseReport = (json: string): TestList => testsIn(JSON.parse(json) as { suites: ReportSuite[] })

async function list(...shard: string[]): Promise<TestList> {
  const args = ['playwright', 'test', '--config', 'test/e2e-playwright/playwright.config.ts', '--project', 'tauri']
  const { stdout } = await promisify(execFile)('npx', [...args, '--list', '--reporter=json', ...shard], {
    maxBuffer: 256 * 1024 * 1024,
  })
  return parseReport(stdout)
}

const [shard, reportPath] = process.argv.slice(2)
if (!shard || !reportPath) throw new Error('Usage: check-e2e-slices.ts <i/n> <report.json>')
const { current, total } = parseShard(shard)

const ran = parseReport(readFileSync(reportPath, 'utf8'))
const [suite, ...slices] = await Promise.all([
  list(),
  ...Array.from({ length: total }, (_, index) => list('--shard', `${String(index + 1)}/${String(total)}`)),
])

const sizes = slices.map((slice) => String(slice.size)).join(' + ')
const problems = sliceProblems({ suite, slices, current, ran })
if (problems.length > 0) {
  console.error(`The slices (${sizes} of ${String(suite.size)} tests) don't hold every test exactly once:`)
  for (const problem of problems) console.error(`  ${problem}`)
  process.exit(1)
}
console.log(
  `Slice ${shard} ran all of its ${String(ran.size)} tests, and the slices hold the suite: ${sizes} = ${String(suite.size)}.`,
)
