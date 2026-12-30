// What makes a release of a built candidate: `sign`, `notarize`, `pack`, `verify` and `publish`, each a command of its own over one
// folder that whoever releases names. A step works on a copy, in a folder of its own below that one, and writes one record beside it. Every
// step can be done again, and replaces only what it put there itself. What follows it has to be done again then, for a step begins only
// when each record before it says that it went well, follows from the one before it, and is of what lies there.
import { spawnSync } from "node:child_process"
import { appendFileSync, existsSync, mkdirSync, readFileSync, realpathSync, renameSync, rmSync, writeFileSync } from "node:fs"
import { basename, dirname, join, relative, resolve } from "node:path"
import { bundleFiles } from "../native-package/bundle-files"
import { bundleDigest, type BundleFile, type Channel } from "../native-package/candidate"
import { repository } from "../native-package/engine-runtime"
import { exchange, holding } from "../native-package/place"
import { sha256Hex } from "../native-package/release-manifest"

/** In their order. What a step makes lies in the folder it is named with; the last two look at what is there. */
export const FOLDERS = { sign: "signed", notarize: "notarized", pack: "packed", verify: undefined, publish: undefined } as const
export type Step = keyof typeof FOLDERS
const STEPS = Object.keys(FOLDERS) as Step[]

/** The identity `codesign` signs ad hoc with: nobody's. It makes a dry run, which asks nothing of Apple and takes no real key. */
export const AD_HOC = "-"

/** What is said of a package by every step. */
export interface Package {
  version: string
  buildId: string
  channel: Channel
  /** The commit it was built from. */
  commit: string
  /** The certificate by its name. */
  identity: string
  /** It is signed ad hoc, to try the steps. It is never uploaded. */
  dryRun: boolean
}

export interface ReleaseRecord extends Package {
  schemaVersion: 1
  step: Step
  result: "done" | "failed"
  /** Why it failed. */
  problems: string[]
  /** One digest of all files of what the step was given, and of what it made of it (`bundleDigest`). */
  input: string
  output: string
  at: string
  seconds: number
  facts: Record<string, unknown>
}

export interface Said {
  exitCode: number
  out: string
  err: string
}

/** Everything a step asks that is not of this repository. */
export interface Tools {
  run(command: string, ...args: string[]): Said
  now(): number
  sleep(milliseconds: number): Promise<void>
  say(line: string): void
}

export const TOOLS: Tools = {
  run(command, ...args) {
    const { status, stdout, stderr, error } = spawnSync(command, args, { cwd: "/", encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], maxBuffer: 1 << 28 })
    return { exitCode: status ?? 1, out: stdout ?? "", err: error ? error.message : stderr }
  },
  now: Date.now,
  sleep: Bun.sleep,
  say: console.log,
}

/** What `command` printed. When it refuses, `what` it was for and its own words: its arguments may name an account. */
export function ask(tools: Tools, what: string, command: string, ...args: string[]) {
  const { exitCode, out, err } = tools.run(command, ...args)
  if (exitCode !== 0) throw new Error(`${what}: ${command} ended with ${exitCode}: ${(err || out).trim().slice(-2_000)}`)
  return out
}

/** The value of the environment variable `name`, which names `what`. */
export function named(name: string, what: string) {
  const value = process.env[name]
  if (!value) throw new Error(`${name} is not set; it names ${what}`)
  return value
}

/** The folder of a release as it was given on the command line. */
export function releaseFolder(given: string | undefined) {
  if (!given) throw new Error("--release names the folder of the release")
  const folder = resolve(given)
  if (!relative(repository, folder).startsWith("..")) throw new Error("--release lies in the repository; a package is never made in it")
  return folder
}

/** Where `path` really is, however it is written. What of it is not there yet will lie where the rest leads. */
const realPlace = (path: string): string => (existsSync(path) ? realpathSync(path) : join(realPlace(dirname(path)), basename(path)))

/** Throws when the candidate at `given` and the folder `release` are not two places: the one would go when the other is replaced. */
export function apart(release: string, given: string) {
  const [into, from] = [`${realPlace(resolve(release))}/`, `${realPlace(resolve(given))}/`]
  if (from.startsWith(into)) throw new Error(`${given} lies in ${release}, the folder of the release, in which a step replaces what it made before. Nothing was written; give a candidate from elsewhere, or the release another folder`)
  if (into.startsWith(from)) throw new Error(`${release} lies in ${given}, which is the candidate. Nothing was written; give the release a folder outside of it`)
}

export const digestOf = (folder: string) => bundleDigest(bundleFiles(folder))
/** What a step left in its folder. What the Finder puts there when somebody looks is not of it (`strangers` in `place.ts`). */
const filesIn = (folder: string) => bundleFiles(folder).filter((file) => file.path !== ".DS_Store")
const leftIn = (folder: string) => bundleDigest(filesIn(folder))
const recordOf = (release: string, step: Step) => join(release, `${step}.json`)

/** A line for every file a run of a step ever put to `place`: its digest, and where it lies there. */
const listOf = (place: string) => join(dirname(place), `.${basename(place)}.made`)
const madeAt = (place: string) => new Set(existsSync(listOf(place)) ? readFileSync(listOf(place), "utf8").split("\n") : [])
const lineOf = (file: BundleFile) => `${sha256Hex(file.bytes)}  ${file.path}`

/** What lies in `folder` and was never put to `place`, or was another when it was. */
function othersIn(folder: string, place: string): string[] {
  if (!existsSync(folder)) return []
  const made = madeAt(place)
  try {
    return filesIn(folder).filter((file) => !made.has(lineOf(file))).map((file) => file.path)
  } catch (error) {
    // A link that leads elsewhere, for one. No step makes such a thing.
    return [error instanceof Error ? error.message : String(error)]
  }
}

/** Throws when something would be lost with `folder`, which is or was the one at `place`: only what `step` put there itself may go. */
function onlyOwn(step: Step, place: string, folder: string) {
  const others = othersIn(folder, place)
  if (others.length === 0) return
  const named = `${others.slice(0, 5).join(", ")}${others.length > 5 ? ` and ${others.length - 5} more` : ""}`
  throw new Error(`${place} holds what ${step} did not put there, or not as it is now: ${named}. Nothing was replaced; put it somewhere else, or the whole folder, and do ${step} again`)
}

/** Puts the folder `made` of a run of `step` to `place`, and returns its digest. What a run before put there is at `made` then. */
function put(step: Step, made: string, place: string) {
  const [files, known] = [filesIn(made), madeAt(place)]
  // Written down before it is there, so that a run that is broken off in between can be done again. The break comes first in every line: half
  // of one, when no more was written, spoils no other.
  appendFileSync(listOf(place), files.map(lineOf).filter((line) => !known.has(line)).map((line) => `\n${line}`).join(""))
  exchange(made, place)
  try {
    // Something may have come while the step was at work. From here on nobody finds the folder by its name.
    onlyOwn(step, place, made)
  } catch (error) {
    exchange(made, place)
    throw error
  }
  return bundleDigest(files)
}

/** Whether a run of `step` wrote the file `record`. */
function isOf(step: Step, record: string) {
  try {
    return (JSON.parse(readFileSync(record, "utf8")) as ReleaseRecord).step === step
  } catch {
    return false
  }
}

/** The records of the steps before `step` in the folder `release`. Throws why `step` must not begin. */
export function before(release: string, step: Step): [ReleaseRecord, ...ReleaseRecord[]] {
  const records: ReleaseRecord[] = []
  let made = ""
  for (const name of STEPS.slice(0, STEPS.indexOf(step))) {
    const file = recordOf(release, name)
    if (!existsSync(file)) throw new Error(`${step} comes after ${name}, and ${file} is not there`)
    const record = JSON.parse(readFileSync(file, "utf8")) as ReleaseRecord
    if (record.result !== "done") throw new Error(`${step} comes after ${name}, which failed: ${record.problems.join("; ")}`)
    const former = records.at(-1)
    if (former && record.input !== former.output) throw new Error(`${file} is of another package than ${recordOf(release, former.step)}; do ${name} again`)
    records.push(record)
    made = FOLDERS[name] ?? made
  }
  const last = records.at(-1)
  if (!last) throw new Error(`nothing comes before ${step}`)
  if (leftIn(join(release, made)) !== last.output) throw new Error(`${join(release, made)} is not what ${recordOf(release, last.step)} speaks of; a file of it changed`)
  return records as [ReleaseRecord, ...ReleaseRecord[]]
}

/** The last of `records`, whose output a step begins with. */
export const latest = (records: [ReleaseRecord, ...ReleaseRecord[]]) => records.at(-1) ?? records[0]
/** What the record of a step says of the package itself. */
export const packageOf = ({ version, buildId, channel, commit, identity, dryRun }: Package): Package => ({ version, buildId, channel, commit, identity, dryRun })

/**
 * Does `step` in the folder `release`. `work` fills an empty folder, writes what it learns into `facts` and returns what is not right. When
 * nothing is wrong, that folder takes the place of what the step made before. The record is written either way, so that what is known of a
 * step that failed is known, and nothing follows it. Where something else lies than what the step made before, it does not begin, and all is
 * as it was.
 */
export async function carryOut(release: string, step: Step, of: Package, input: string, tools: Tools, work: (into: string, facts: Record<string, unknown>) => Promise<string[]>): Promise<ReleaseRecord> {
  const folder = FOLDERS[step]
  const [place, written] = [join(release, folder ?? step), recordOf(release, step)]
  return holding(place, async () => {
    const began = tools.now()
    if (existsSync(written) && !isOf(step, written)) throw new Error(`${written} is no record of ${step}. Nothing was replaced; put it somewhere else, and do ${step} again`)
    if (folder) onlyOwn(step, place, place)
    // One that nobody made before: it takes the place of the step's own folder, and what comes out of the exchange goes with it.
    const into = join(release, `.${step}-${crypto.randomUUID()}`)
    mkdirSync(into)
    const facts: Record<string, unknown> = {}
    let [output, problems]: [string, string[]] = ["", []]
    try {
      problems = await work(into, facts)
      if (problems.length === 0) output = folder ? put(step, into, place) : input
    } catch (error) {
      problems = [error instanceof Error ? error.message : String(error)]
    } finally {
      rmSync(into, { recursive: true, force: true })
    }
    const record: ReleaseRecord = {
      schemaVersion: 1, step, result: problems.length === 0 ? "done" : "failed", problems, input, output, ...packageOf(of),
      at: new Date(began).toISOString(), seconds: Math.round((tools.now() - began) / 1_000), facts,
    }
    // Whole or not at all: half a record would be none of this step.
    const next = join(release, `.${step}.json`)
    writeFileSync(next, `${JSON.stringify(record, null, 2)}\n`)
    renameSync(next, written)
    if (problems.length > 0) throw new Error(`${step} failed, and nothing may follow it:\n${problems.join("\n")}`)
    return record
  })
}
