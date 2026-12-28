/**
 * The words a Servers row and a saved share's row carry, from Rust's facts.
 */
import { describe, it, expect } from 'vitest'
import type { FileEntry } from '../types'
import type { ServerMeta } from '#lib/ipc/bindings.js'
import { rowStatusWords, wordServerDetails } from './server-row-words'

const meta = (patch: Partial<ServerMeta>): ServerMeta => ({
  rowId: 'r',
  protocol: 'smb',
  address: '192.168.1.111',
  status: 'saved',
  account: null,
  saved: true,
  place: null,
  pinned: false,
  ...patch,
})

const row = (patch: Partial<FileEntry>) =>
  ({ name: 'x', path: 'smb://x', isDirectory: true, isSymlink: false, iconId: 'dir', ...patch }) as FileEntry

describe('wordServerDetails', () => {
  it('says the protocol and the address, and the account when one is known', () => {
    expect(wordServerDetails(meta({}))).toBe('SMB · 192.168.1.111')
    expect(wordServerDetails(meta({ account: { kind: 'user', username: 'test_user_1' } }))).toBe(
      'SMB · 192.168.1.111 · as test_user_1',
    )
    expect(wordServerDetails(meta({ account: { kind: 'guest' } }))).toBe('SMB · 192.168.1.111 · as guest')
    expect(wordServerDetails(meta({ protocol: 'webdav', address: 'dav.testnas.local' }))).toBe(
      'WebDAV · dav.testnas.local',
    )
  })
})

describe('rowStatusWords', () => {
  it('says each status, a host Cmdr only found included', () => {
    const words = (status: ServerMeta['status']) => rowStatusWords(row({ serverMeta: meta({ status }) }))
    expect(words('connected')).toBe('Connected')
    expect(words('saved')).toBe('Saved')
    expect(words('not_connected_yet')).toBe('Not connected yet')
    expect(words('signed_out')).toBe('Signed out')
    expect(words('waiting_for_key')).toBe('Waiting for you to check the key')
    expect(words('found_nearby')).toBe('Found nearby')
  })

  it('says a saved share’s status, and none on a share nobody saved or a plain folder', () => {
    const saved = row({
      shareMeta: { description: null, saved: { volumeId: 'v', status: 'connected', account: null, pinned: false } },
    })
    expect(rowStatusWords(saved)).toBe('Connected')
    expect(rowStatusWords(row({ shareMeta: { description: null, saved: null } }))).toBeNull()
    expect(rowStatusWords(row({}))).toBeNull()
  })
})
