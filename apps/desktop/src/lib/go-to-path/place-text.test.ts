import { describe, expect, it } from 'vitest'
import { canCompletePath, cutBeforeLastFolder, folderPart, isPathText, nameAndParent, shownPlace } from './place-text'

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

describe('what Tab completes', () => {
  it.each(['/', '/us', '~', '~/x', '~backup', '.', '..', './a', '../..', 'src/l', ' ~/x'])('%j', (text) => {
    expect(canCompletePath(text, 'posix')).toBe(true)
  })
  it.each(['', ' ', 'docs', '.config', '...', '2024', 'sftp://testnas.local/a', 'S3://b/c', 'C:', 'a\\b'])(
    'not %j',
    (text) => {
      expect(canCompletePath(text, 'posix')).toBe(false)
    },
  )
  it.each(['C:', 'c:\\Us', 'C:/Us', '\\\\testnas\\s', 'src\\l'])('%j on Windows', (text) => {
    expect(canCompletePath(text, 'windows')).toBe(true)
  })
  it('reads the folder off the text, at its last separator', () => {
    expect(folderPart('~/a/bc', 'posix')).toBe('~/a/')
    expect(folderPart('bc', 'posix')).toBe('')
    expect(folderPart('C:\\a\\b', 'windows')).toBe('C:\\a\\')
    expect(folderPart('~/a\\b', 'posix')).toBe('~/')
  })
})

describe('how a place reads', () => {
  const home = '/Users/test_user_1'
  const places = [
    { root: 'sftp://test_user_1@testnas.local:22/', name: 'Testnas' },
    { root: 'mtp://0-5/65537', name: 'Test phone' },
  ]
  it('starts one on a server or a phone with its name', () => {
    expect(shownPlace('mtp://0-5/65537/DCIM/Burst', home, places)).toBe('Test phone/DCIM/Burst')
    expect(shownPlace('mtp://0-5/65537', home, places)).toBe('Test phone')
    expect(shownPlace('sftp://test_user_1@testnas.local:22/srv', home, places)).toBe('Testnas/srv')
  })
  it('shows the home folder as ~, whole names only', () => {
    expect(shownPlace(home, home, [])).toBe('~')
    expect(shownPlace(`${home}/a/b`, home, [])).toBe('~/a/b')
    expect(shownPlace('/Users/test_user_10/a', home, [])).toBe('/Users/test_user_10/a')
    expect(shownPlace('/a', '', [])).toBe('/a')
  })

  it.each([
    [`${home}/a/b`, 'b', '~/a'],
    [`${home}/a`, 'a', '~'],
    ['/a', 'a', '/'],
    ['/', '/', ''],
    ['sftp://test_user_1@testnas.local:22/srv/data', 'data', 'Testnas/srv'],
    ['sftp://test_user_1@testnas.local:22/srv', 'srv', 'Testnas'],
    ['sftp://test_user_1@testnas.local:22/', 'Testnas', ''],
    ['mtp://0-5/65537/DCIM', 'DCIM', 'Test phone'],
    ['mtp://0-5/65537', 'Test phone', ''],
  ])('%s has its name and its folder', (path, name, parent) => {
    expect(nameAndParent(path, home, places)).toEqual({ name, parent })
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
        { text: 'nt', matched: true },
      ],
      tail: [
        { text: '/x', matched: true },
        { text: 'yz', matched: false },
      ],
    })
    const root = [{ text: '/', matched: false }]
    expect(cutBeforeLastFolder(root)).toEqual({ head: [], tail: root })
    expect(cutBeforeLastFolder([])).toEqual({ head: [], tail: [] })
  })
})
