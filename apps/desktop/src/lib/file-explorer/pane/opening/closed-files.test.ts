/** What the "some files didn't open" message lists: one line per reason, a few names each. */
import { describe, expect, it } from 'vitest'
import type { ClosedFile, StayedClosed } from '#lib/tauri-commands/index.js'
import { groupClosedFiles, NAMES_PER_REASON } from './closed-files'

const closed = (name: string, reason: StayedClosed): ClosedFile => ({ path: `/dir/${name}`, reason })

describe('groupClosedFiles', () => {
  it('lists the names under each reason, in the order the reasons come up', () => {
    const groups = groupClosedFiles([
      closed('run.command', { type: 'runsWhenOpened' }),
      closed('a.mkv', { type: 'gone' }),
      closed('setup.exe', { type: 'runsWhenOpened' }),
    ])
    expect(groups).toEqual([
      {
        reason: 'Programs and scripts only open one at a time:',
        names: ['run.command', 'setup.exe'],
        more: 0,
      },
      { reason: 'Moved, renamed, or deleted in the meantime:', names: ['a.mkv'], more: 0 },
    ])
  })

  it('keeps two rules with a missing app apart, since each names its own', () => {
    const missing = (extension: string, appName: string): StayedClosed => ({
      type: 'ruleAppMissing',
      extension,
      appName,
    })
    const groups = groupClosedFiles([
      closed('a.flac', missing('flac', 'Example Player')),
      closed('b.flac', missing('flac', 'Example Player')),
      closed('a.md', missing('md', 'Example Editor')),
    ])
    expect(groups.map((group) => group.names)).toEqual([['a.flac', 'b.flac'], ['a.md']])
    expect(groups[0].reason).toContain('.flac files with Example Player')
  })

  it('names the first few of a long list and counts the rest', () => {
    const files = Array.from({ length: NAMES_PER_REASON + 40 }, (_, i) => closed(`${String(i)}.jpg`, { type: 'noApp' }))
    expect(groupClosedFiles(files)).toMatchObject([{ names: ['0.jpg', '1.jpg', '2.jpg'], more: 40 }])
  })

  it('words every reason, none of them twice', () => {
    const types = ['gone', 'noApp', 'runsWhenOpened', 'notOnThisMac', 'noPlainPath', 'notOpened', 'timedOut'] as const
    expect(groupClosedFiles(types.map((type) => closed('a', { type })))).toHaveLength(types.length)
  })
})
