// The place a candidate is built to: one folder of the builder's own. One build at a time may fill it, and what lies there is one
// whole candidate at any moment, the former one or the new one.
import { dlopen, FFIType, suffix } from "bun:ffi"
import { closeSync, existsSync, mkdirSync, openSync, readdirSync, renameSync } from "node:fs"
import { basename, dirname, join } from "node:path"

const [LOCK_EX, LOCK_NB, RENAME_SWAP] = [2, 4, 2]
const system = () =>
  dlopen(`/usr/lib/libSystem.B.${suffix}`, {
    flock: { args: [FFIType.i32, FFIType.i32], returns: FFIType.i32 },
    renamex_np: { args: [FFIType.cstring, FFIType.cstring, FFIType.u32], returns: FFIType.i32 },
  }).symbols

/** Runs `work` while nobody else builds to `place`. Whoever comes second is refused. The system lets go when this process ends. */
export async function holding<T>(place: string, work: () => Promise<T>): Promise<T> {
  mkdirSync(dirname(place), { recursive: true })
  const held = openSync(join(dirname(place), `.${basename(place)}.lock`), "w")
  try {
    if (system().flock(held, LOCK_EX | LOCK_NB) !== 0) throw new Error(`another build is on its way to ${place}`)
    return await work()
  } finally {
    closeSync(held)
  }
}

/** What lies at `place` and is none of `own`: it would go with the former candidate. */
export const strangers = (place: string, own: readonly string[]) =>
  (existsSync(place) ? readdirSync(place) : []).filter((name) => name !== ".DS_Store" && !own.includes(name))

/** Puts the folder `made` to `place` in one step. What stood there is at `made` afterwards. */
export function exchange(made: string, place: string) {
  if (!existsSync(place)) return renameSync(made, place)
  if (system().renamex_np(Buffer.from(`${made}\0`), Buffer.from(`${place}\0`), RENAME_SWAP) !== 0) throw new Error(`${place} was not exchanged`)
}
