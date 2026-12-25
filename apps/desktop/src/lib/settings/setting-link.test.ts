import { describe, expect, it } from 'vitest'
import { linkDecoration, settingWebLink } from './setting-link'
import { settingsRegistry } from './settings-registry'

const PREFIX = 'https://getcmdr.com/go/settings/'

describe('settingWebLink', () => {
  it('names the section for people and ends in the exact setting ID', () => {
    expect(settingWebLink('indexing.askForEachDrive')).toBe(
      'https://getcmdr.com/go/settings/indexing/drive-indexing/indexing.askForEachDrive',
    )
  })

  it('names a one-level section once', () => {
    expect(settingWebLink('analytics.enabled')).toBe(
      'https://getcmdr.com/go/settings/updates-privacy/analytics.enabled',
    )
  })

  // The receiving side refuses an ID outside this rule, so a setting that breaks it would copy a dead link.
  it.each(settingsRegistry.map((setting) => setting.id))('builds a link the app accepts for %s', (id) => {
    const link = settingWebLink(id)
    expect(link.startsWith(PREFIX)).toBe(true)
    const segments = link.slice(PREFIX.length).split('/')
    expect(segments.at(-1)).toBe(id)
    expect(id).toMatch(/^[A-Za-z0-9._-]+$/)
    expect(segments.length).toBeGreaterThan(1)
    for (const segment of segments.slice(0, -1)) expect(segment).toMatch(/^[a-z0-9]+(?:-[a-z0-9]+)*$/)
    // Nothing for a mail app or a URL parser to rewrite.
    expect(new URL(link).href).toBe(link)
  })
})

describe('linkDecoration', () => {
  it.each([
    ['SMB/Network shares', 'smb-network-shares'],
    ['MTP (Android/Kindle/cameras)', 'mtp-android-kindle-cameras'],
    ['Servers (SFTP, WebDAV, NFS, S3)', 'servers-sftp-webdav-nfs-s3'],
    ['Navigation & file ops', 'navigation-file-ops'],
    ['Updates & privacy', 'updates-privacy'],
    ['AI', 'ai'],
  ])('turns %s into %s', (name, slug) => {
    expect(linkDecoration([name])).toEqual([slug])
  })

  it('drops a name with nothing left, so the link never holds an empty segment', () => {
    expect(linkDecoration(['Files', '…'])).toEqual(['files'])
  })
})
