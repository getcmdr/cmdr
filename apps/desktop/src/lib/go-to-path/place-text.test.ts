import { describe, expect, it } from 'vitest'
import { cutBeforeLastFolder, isPathText, nameAndParent, shownWithTilde } from './place-text'

describe('isPathText', () => {
  it.each([
    '/',
    '/usr',
    '~',
    '~/x',
    './a',
    '../b',
    '.',
    '..',
    'sftp://h/x',
    'S3://b',
    'C:\\Users',
    'c:/x',
    'C:',
    '\\\\nas\\x',
    ' /usr ',
  ])('%j is a path', (text) => {
    expect(isPathText(text)).toBe(true)
  })
  it.each(['.config', '...x', '..x', 'src/lib', '2024', '2', 'a:b', 'ab:/x', 'C:x', 'getcmdr.com', ''])(
    '%j is a name',
    (text) => {
      expect(isPathText(text)).toBe(false)
    },
  )
})

describe('how a place reads', () => {
  const home = '/Users/test_user_1'
  it('shows the home folder as ~, whole names only', () => {
    expect(shownWithTilde(home, home)).toBe('~')
    expect(shownWithTilde(`${home}/a/b`, home)).toBe('~/a/b')
    expect(shownWithTilde('/Users/test_user_10/a', home)).toBe('/Users/test_user_10/a')
    expect(shownWithTilde('/a', '')).toBe('/a')
  })

  it.each([
    [`${home}/a/b`, 'b', '~/a'],
    [`${home}/a`, 'a', '~'],
    ['/a', 'a', '/'],
    ['/', '/', ''],
    ['sftp://test_user_1@testnas.local:22/srv/data', 'data', 'sftp://test_user_1@testnas.local:22/srv'],
  ])('%s has its name and its folder', (path, name, parent) => {
    expect(nameAndParent(path, home)).toEqual({ name, parent })
  })

  it('cuts before the last folder, and keeps the marks', () => {
    const parts = [
      { text: '~/la', matched: false },
      { text: 'nt/x', matched: true },
      { text: 'yz', matched: false },
    ]
    expect(cutBeforeLastFolder(parts)).toEqual({
      head: [
        { text: '~/la', matched: false },
        { text: 'nt/', matched: true },
      ],
      tail: [
        { text: 'x', matched: true },
        { text: 'yz', matched: false },
      ],
    })
    const root = [{ text: '/', matched: false }]
    expect(cutBeforeLastFolder(root)).toEqual({ head: [], tail: root })
    expect(cutBeforeLastFolder([])).toEqual({ head: [], tail: [] })
  })
})
