import { chmodSync, existsSync, mkdirSync, statSync } from "node:fs"
import { dirname } from "node:path"
import { writeFileAtomicSync } from "./ext-atomic-fs"

/** Atomic private layer writes; keep this filesystem boundary out of the pure path authority. */
export function writeLayerFile(file: string, data: string | Buffer): void {
  const missing: string[] = []
  for (let dir = dirname(file); !existsSync(dir); dir = dirname(dir)) missing.push(dir)
  mkdirSync(dirname(file), { recursive: true, mode: 0o700 })
  for (const dir of [...missing, dirname(file)]) chmodSync(dir, statSync(dir).mode & 0o700)
  writeFileAtomicSync(file, data, { mode: 0o600 })
  chmodSync(file, 0o600)
}
