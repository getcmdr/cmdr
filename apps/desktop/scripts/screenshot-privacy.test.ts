/**
 * Tests that the translator screenshots' tracked text can't carry the developer's own network or
 * accounts. Every "real" value here is made up.
 */

import { describe, it, expect } from 'vitest'
import { findPrivateText, namesFromCloudFolders, namesFromMounts, redactLine } from './screenshot-privacy.ts'

describe('redactLine', () => {
  it('replaces an account address, and the drive row keeps its shape', () => {
    expect(redactLine('Google Drive (someone@mail.test)')).toBe('Google Drive (test_user_1@example.com)')
  })

  it.each([
    '192.168.7.8',
    '10.1.2.3',
    '172.20.1.2',
    '169.254.1.2',
    '100.101.102.103',
    'fe80::1c2d:3e4f',
    'fd12:3456::1',
  ])('replaces %s, with the share name in front of it', (address) => {
    expect(redactLine(`While homeshare on ${address} was away`)).toBe('While testshare on 192.168.50.10 was away')
    expect(redactLine(`SMB • ${address}`)).toBe('SMB • 192.168.50.10')
  })

  it("replaces the account's temp folder id", () => {
    expect(redactLine('From: /var/folders/ab/abcdefghij0123456789_x00000gn/T/cmdr')).toBe(
      'From: /var/folders/zz/test_user_1/T/cmdr',
    )
  })

  it.each([
    'you@example.com',
    'sftp://test_user_1@testnas.local',
    'sftp://test_user_1@build.example.com',
    'hello@getcmdr.com',
    'Testnas on 192.168.50.20',
    'AKIAIOSFODNN7EXAMPLE@s3.eu-west-1',
    'types.d.ts in .pnpm/@sveltejs+kit@2.48.0/node_modules/@s...',
    'Version 10.15.7, at 127.0.0.1',
    '© 2024-2026 David Veszelovszki',
  ])('leaves %s alone', (line) => {
    expect(redactLine(line)).toBe(line)
    expect(findPrivateText(line)).toEqual([])
  })
})

describe('the names this machine would show', () => {
  const mounts = [
    '/dev/disk3s1 on / (apfs, sealed, local)',
    '//someone@10.1.2.3/My%20photos/2026 on /Volumes/My photos (smbfs, nodev)',
    '//guest:@box:1445/docs on /Volumes/docs (smbfs, nodev)',
  ].join('\n')

  it.each(['My photos on 10.1.2.3', 'My photos on homebox', 'My photos on homebox.local', 'docs on box:1445'])(
    'replaces a mounted share, whichever way its server is written: %s',
    (row) => {
      // The stale-drive dialog named the server Bonjour had found while the mount held its address.
      expect(redactLine(`While ${row} was away.`, namesFromMounts(mounts))).toBe('While testshare on testnas was away.')
    },
  )

  it('leaves other text alone, a local disk and a longer word included', () => {
    const names = namesFromMounts(mounts)
    expect(names).toHaveLength(2)
    expect(redactLine('mydocs on hand', names)).toBe('mydocs on hand')
  })

  it("replaces a cloud folder's account only where a drive shows it", () => {
    const names = namesFromCloudFolders(['Dropbox', 'MacDroid-somePhone', 'OneDrive-Personal'])
    expect(redactLine('MacDroid (somePhone)', names)).toBe('MacDroid (test_user_1)')
    expect(redactLine('Personal use only', names)).toBe('Personal use only')
  })
})

describe('findPrivateText', () => {
  it('names the line and the kind, never the value, so a CI log repeats nothing', () => {
    expect(findPrivateText('"a",\n"someone@mail.test",\n"x on 192.168.7.8"')).toEqual([
      { line: 2, what: 'an email address' },
      { line: 3, what: 'a private network address' },
    ])
  })
})
