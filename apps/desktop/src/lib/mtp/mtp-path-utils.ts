/**
 * Utilities for parsing and constructing MTP paths.
 *
 * MTP path format: mtp://{deviceId}/{storageId}/{path}
 * Examples:
 *   - mtp://0-5/65537 (root of storage)
 *   - mtp://0-5/65537/DCIM/Camera (subfolder)
 *
 * Volume ID format: "mtp-{deviceId}-{storageId}" or just "{deviceId}:{storageId}"
 */

/** Parsed MTP path components. */
export interface ParsedMtpPath {
  deviceId: string
  storageId: number
  /** Path within the storage (empty string for root). */
  path: string
}

/**
 * Parses an MTP path into its components.
 * @returns Parsed path, or null if not a valid MTP path.
 */
export function parseMtpPath(path: string): ParsedMtpPath | null {
  if (!path.startsWith('mtp://')) {
    return null
  }

  // Remove the mtp:// prefix
  const rest = path.slice(6)

  // Split by /
  const parts = rest.split('/')

  if (parts.length < 2) {
    return null
  }

  const deviceId = parts[0]
  const storageId = parseInt(parts[1], 10)

  if (isNaN(storageId)) {
    return null
  }

  // Remaining parts form the path within the storage
  const innerPath = parts.slice(2).join('/')

  return {
    deviceId,
    storageId,
    path: innerPath,
  }
}

/**
 * Constructs an MTP path from components.
 */
export function constructMtpPath(deviceId: string, storageId: number, path: string = ''): string {
  const base = `mtp://${deviceId}/${String(storageId)}`
  if (!path || path === '/') {
    return base
  }
  // Ensure path doesn't start with / to avoid double slashes
  const normalizedPath = path.startsWith('/') ? path.slice(1) : path
  return `${base}/${normalizedPath}`
}

/**
 * Gets the display path for an MTP path (the path within the storage).
 * Returns "/" for storage root.
 */
export function getMtpDisplayPath(path: string): string {
  const parsed = parseMtpPath(path)
  if (!parsed) return path
  return parsed.path ? `/${parsed.path}` : '/'
}
