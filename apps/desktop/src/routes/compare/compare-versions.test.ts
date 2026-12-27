import { describe, expect, it } from 'vitest'
import { sideName, versionsIn, withVersions } from './compare-versions'
import { openResultOf } from './compare-test-fixtures'

describe('two versions of one file', () => {
  it('says on each side whose version it is', () => {
    const result = openResultOf()
    for (const [place, words] of [
      ['server', 'On the server: right_file.txt'],
      ['device', 'On the device: right_file.txt'],
      ['zip', 'In the zip: right_file.txt'],
    ]) {
      const versions = versionsIn(new URLSearchParams(`leftVersion=mine&rightVersion=${place}`))
      const shown = withVersions(result, versions)
      expect(shown.left.fileName).toBe('Your version: left_file.txt')
      expect(shown.right.fileName).toBe(words)
    }
  })

  it("shows a name's bytes that aren't text the way the pane does", () => {
    expect(sideName('caf\u{10FEE9}.txt', null)).toBe('caf\uFFFD.txt')
    expect(sideName('caf\u{10FEE9}.txt', 'server')).toBe('On the server: caf\uFFFD.txt')
  })

  it('leaves two different files their names', () => {
    expect(versionsIn(new URLSearchParams('left=%2Fa'))).toEqual({ left: null, right: null })
    expect(versionsIn(new URLSearchParams('leftVersion=somebody')).left).toBeNull()
    expect(sideName('a.txt', null)).toBe('a.txt')
  })
})
