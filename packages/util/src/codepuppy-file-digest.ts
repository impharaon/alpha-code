/**
 * #2000 F7: the sha256 of a bundled file, computed once per version of that file. Tamper checks (the Office / video
 * declarations' protected code, the document assets) compare against it on every call as before; a file whose size,
 * device, inode, size, modification time or change time changed is read and hashed again, so an edited file is still caught. A file
 * that cannot be stat'ed is hashed every time. Kept per reader, so a test's reader never shares the process cache.
 */
import { createHash } from "node:crypto"
import { readFileSync, statSync } from "node:fs"

type Reader = (file: string) => Uint8Array

const digests = new WeakMap<Reader, Map<string, string>>()

export function fileSha256(file: string, read: Reader = readFileSync): string {
  let version: string | undefined
  try {
    const stat = statSync(file, { bigint: true })
    version = `${file}\0${stat.dev}\0${stat.ino}\0${stat.size}\0${stat.mtimeNs}\0${stat.ctimeNs}`
  } catch {
    version = undefined
  }
  const cache = digests.get(read) ?? new Map<string, string>()
  digests.set(read, cache)
  const known = version === undefined ? undefined : cache.get(version)
  if (known !== undefined) return known
  const digest = createHash("sha256").update(read(file)).digest("hex")
  if (version !== undefined) cache.set(version, digest)
  return digest
}
