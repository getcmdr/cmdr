/**
 * Whether the slices of a Playwright suite, as `--shard i/n` cuts them, hold every test exactly once.
 * `check-e2e-slices.ts` reads the lists; this judges them.
 */

/** The part of a Playwright JSON report this needs: every test sits in a `specs` entry, at any depth. */
export interface ReportSuite {
  specs?: { id: string; title: string; file: string }[]
  suites?: ReportSuite[]
}

/** Test id → a name to print. */
export type TestList = ReadonlyMap<string, string>

export function testsIn(report: { suites: ReportSuite[] }): TestList {
  const tests = new Map<string, string>()
  const visit = (suite: ReportSuite): void => {
    for (const spec of suite.specs ?? []) tests.set(spec.id, `${spec.file}: ${spec.title}`)
    suite.suites?.forEach(visit)
  }
  report.suites.forEach(visit)
  return tests
}

/** `2/4` → slice 2 of 4. */
export function parseShard(shard: string): { current: number; total: number } {
  const [current, total] = shard.split('/').map(Number)
  if (!Number.isInteger(current) || !Number.isInteger(total) || current < 1 || current > total) {
    throw new Error(`"${shard}" isn't a slice like 2/4.`)
  }
  return { current, total }
}

/**
 * What's wrong with a split, one line per problem, empty when nothing is.
 *
 * @param split.suite every test, listed without `--shard`
 * @param split.slices each slice's tests, in order
 * @param split.current the slice this job ran, from 1
 * @param split.ran the tests in that run's report
 */
export function sliceProblems(split: {
  suite: TestList
  slices: readonly TestList[]
  current: number
  ran: TestList
}): string[] {
  const { suite, slices, current, ran } = split
  const problems: string[] = []
  const report = (names: string[], what: string): void => {
    if (names.length > 0) problems.push(`${what}: ${String(names.length)} (first: ${names[0]})`)
  }
  if (suite.size === 0) problems.push('The suite lists no test.')
  slices.forEach((slice, index) => {
    if (slice.size === 0) problems.push(`Slice ${String(index + 1)} holds no test.`)
  })

  const holders = (id: string): number => slices.filter((slice) => slice.has(id)).length
  const entries = [...suite]
  report(
    entries.filter(([id]) => holders(id) === 0).map(([, name]) => name),
    'Tests in no slice',
  )
  report(
    entries.filter(([id]) => holders(id) > 1).map(([, name]) => name),
    'Tests in more than one slice',
  )

  const planned = slices[current - 1] ?? new Map<string, string>()
  report(
    [...planned].filter(([id]) => !ran.has(id)).map(([, name]) => name),
    `Tests of slice ${String(current)} that are missing from its run`,
  )
  return problems
}
