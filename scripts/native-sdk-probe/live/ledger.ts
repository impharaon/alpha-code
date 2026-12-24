// The one file that counts the requests to real providers, for all routes and every run together. A round is written down before its
// request leaves, so one that fails, is cut off or is sent again has been counted too. What cannot be counted is not sent.
import { appendFileSync, closeSync, existsSync, mkdirSync, openSync, readFileSync, rmSync } from "node:fs"
import { dirname } from "node:path"

/** What the owner approved on 2026-12-24 for the three routes together (alpha-work#366). A run may lower it and not raise it. */
export const TOTAL = 100

export interface Entry { run: string; route: string; build: string; model: string }

export class Ledger {
  constructor(readonly file: string, readonly total = TOTAL) {
    if (!Number.isInteger(total) || total < 0 || total > TOTAL) throw new Error(`the total is a whole number up to ${TOTAL}`)
    mkdirSync(dirname(file), { recursive: true })
  }

  /** Every line is a round, one that nobody can read as well. */
  used() {
    return existsSync(this.file) ? readFileSync(this.file, "utf8").split("\n").filter((line) => line.trim()).length : 0
  }

  /** Counts one more round and returns its number, or nothing once the total is reached. */
  take(entry: Entry): number | undefined {
    const lock = `${this.file}.lock`
    let held: number
    try {
      held = openSync(lock, "wx")
    } catch (error) {
      // Nothing below waits, so a lock that is there belongs to a run of this very moment or to one that was killed in it.
      throw new Error(`${lock} is held: another run counts at this moment, or one was killed while it did. Nothing was sent.`, { cause: error })
    }
    try {
      const round = this.used() + 1
      if (round > this.total) return undefined
      appendFileSync(this.file, JSON.stringify({ round, at: new Date().toISOString(), ...entry }) + "\n", { flush: true })
      return round
    } finally {
      closeSync(held)
      rmSync(lock)
    }
  }
}
