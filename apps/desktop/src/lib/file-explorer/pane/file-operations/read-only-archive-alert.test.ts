import { describe, expect, it } from 'vitest'
import { readOnlyArchiveAlert } from './read-only-archive-alert'

describe('readOnlyArchiveAlert', () => {
  it('calls a disk image by its name, and an archive in another one nested', () => {
    expect(readOnlyArchiveAlert('/dir/Cmdr.dmg/Folder').title).toBe('Read-only disk image')
    expect(readOnlyArchiveAlert('/dir/installer.iso').title).toBe('Read-only disk image')
    expect(readOnlyArchiveAlert('/dir/tool.pkg/Payload').title).toBe('Read-only installer package')
    expect(readOnlyArchiveAlert('/dir/a.tar/Folder').title).toBe('Read-only archive')
    expect(readOnlyArchiveAlert('/dir/a.zip/Cmdr.dmg').title).toBe('Archive inside an archive')
    // The image is a folder's name inside the archive's own path, never the archive itself.
    expect(readOnlyArchiveAlert('/dir.dmg.old/a.tar').title).toBe('Read-only archive')
  })
})
