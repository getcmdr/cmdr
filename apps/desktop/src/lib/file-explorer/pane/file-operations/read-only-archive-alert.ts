/**
 * The refusal alert for a write into a read-only archive pane, worded by WHY it's read-only
 * (`isInsideANestedArchive`, the `nested` half of the rule that gates it): an archive inside another archive
 * gets its own words, since "only zip can be edited" is wrong for a zip in a zip, and so do a disk image and an installer package. Shared by
 * `readOnlyRefusal` (rename, new folder, new file, delete) and the transfer destination guard
 * (paste, drop, copy / move into).
 */
import { tString } from '#lib/intl/messages.svelte.js'
import { archiveNameFromPath, isDiskImageName, isInstallerPackageName } from '../volume/archive-paths'
import { isInsideANestedArchive } from '../volume/volume-capabilities'

export function readOnlyArchiveAlert(path: string): { title: string; message: string } {
  if (isInsideANestedArchive(path)) {
    return {
      title: tString('fileExplorer.readOnly.nestedArchiveTitle'),
      message: tString('fileExplorer.readOnly.nestedArchiveMessage'),
    }
  }
  const name = archiveNameFromPath(path)
  if (isDiskImageName(name)) {
    return {
      title: tString('fileExplorer.readOnly.diskImageTitle'),
      message: tString('fileExplorer.readOnly.diskImageMessage'),
    }
  }
  if (isInstallerPackageName(name)) {
    return {
      title: tString('fileExplorer.readOnly.installerTitle'),
      message: tString('fileExplorer.readOnly.installerMessage'),
    }
  }
  return {
    title: tString('fileExplorer.readOnly.archiveTitle'),
    message: tString('fileExplorer.readOnly.archiveMessage'),
  }
}
