// Test fixture (D21): Electron's realpath spelling of firmlinked paths, for tests that run under Bun.
// Measured sample (FI/k87/realpath.out, Electron 42.3.3 / Node 24.15.0, native and JS alike): the result keeps the
// `/System/Volumes/Data` spelling when resolution last restarted from it — the input itself, or an absolute link target —
// and Bun collapses every spelling to the plain one. Disk resolution (links, case) stays Bun's; only the spelling is replayed.
import { lstatSync, readlinkSync, realpathSync } from "node:fs"
import { dirname, join } from "node:path"

export const DATA_VOLUME = "/System/Volumes/Data"
const bunNative = realpathSync.native
const dataSpelled = (path: string) => path === DATA_VOLUME || path.startsWith(`${DATA_VOLUME}/`)

export function electronRealpath(input: string): string {
  const plain = bunNative(input)
  let spelled = dataSpelled(input)
  let current = "/"
  let rest = input.split("/").filter(Boolean)
  for (let hops = 0; rest.length > 0; ) {
    const part = rest.shift()!
    if (part === ".") continue
    if (part === "..") {
      current = dirname(current)
      continue
    }
    const next = join(current, part)
    if (!lstatSync(next).isSymbolicLink()) {
      current = next
      continue
    }
    if (++hops > 40) throw new Error(`ELOOP: ${input}`)
    const link = readlinkSync(next)
    if (link.startsWith("/")) {
      spelled = dataSpelled(link)
      current = "/"
    }
    rest = [...link.split("/").filter(Boolean), ...rest]
  }
  return spelled && !dataSpelled(plain) ? `${DATA_VOLUME}${plain}` : plain
}

/** Runs `body` with `fs.realpathSync.native` answering as Electron does; restored afterwards. */
export async function withElectronRealpath<T>(body: () => T | Promise<T>): Promise<T> {
  const fs = realpathSync as unknown as { native: (path: string) => string }
  fs.native = electronRealpath
  try {
    return await body()
  } finally {
    fs.native = bunNative
  }
}
