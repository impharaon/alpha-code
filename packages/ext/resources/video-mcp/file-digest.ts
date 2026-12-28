import { createHash } from "node:crypto"
import { createReadStream } from "node:fs"

/** Streaming sha256 of one file. Node builtins only: build checkers (packages/ext/scripts/video-runtime-artifacts.ts) use it without the cache's lock chain (#1882). */
export async function fileDigest(file: string) {
  const hash = createHash("sha256")
  for await (const block of createReadStream(file)) hash.update(block)
  return hash.digest("hex")
}
