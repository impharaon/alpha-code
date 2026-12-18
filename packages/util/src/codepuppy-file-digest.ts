/**
 * #2000 F7: the sha256 of a bundled file, computed once per version of that file. Tamper checks (the Office / video
 * declarations' protected code, the document assets) compare against it on every call as before; a file whose size,
 * device, inode, size, modification time or change time changed is read and hashed again, so an edited file is still caught. A file
 * that cannot be stat'ed is hashed every time. Kept per reader, so a test's reader never shares the process cache.
 */
import { createHash } from "node:crypto"
import { createReadStream, readFileSync, statSync } from "node:fs"
import { stat } from "node:fs/promises"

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

type StreamReader = (file: string) => AsyncIterable<Uint8Array>

const streamed = new WeakMap<StreamReader, Map<string, { version: string; digest: string }>>()

async function streamedVersion(file: string) {
  try {
    const info = await stat(file, { bigint: true })
    return `${info.dev}\0${info.ino}\0${info.size}\0${info.mtimeNs}\0${info.ctimeNs}`
  } catch {
    return undefined
  }
}

/**
 * alpha-work#233: the same rule for a file hashed on an event loop without reading it whole (the launcher bundle's 146 MB
 * Node binary, which main verifies at each engine fork and again when a bundled Node connector first starts). A digest is
 * kept only if the file's version was the same before and after it was read.
 */
export async function fileSha256Streamed(file: string, open: StreamReader = createReadStream): Promise<string> {
  const version = await streamedVersion(file)
  const cache = streamed.get(open) ?? new Map<string, { version: string; digest: string }>()
  streamed.set(open, cache)
  const known = cache.get(file)
  if (version !== undefined && known?.version === version) return known.digest
  const hash = createHash("sha256")
  for await (const chunk of open(file)) hash.update(chunk)
  const digest = hash.digest("hex")
  if (version !== undefined && (await streamedVersion(file)) === version) cache.set(file, { version, digest })
  else cache.delete(file)
  return digest
}
