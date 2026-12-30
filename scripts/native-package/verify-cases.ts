#!/usr/bin/env bun
// Runs every case the T24 list rests on that needs no candidate, on the sources a candidate was built from, and keeps what became of
// each by its name:
//
//   bun scripts/native-package/verify-cases.ts --bundle "<…/Code Puppy.app>" --evidence <folder>
//   bun scripts/native-package/verify-cases.ts --only <part of a path> …
//
// These are the Rust cases its rows are proven by, and the TypeScript ones the registry names for each decision in force. A source that
// has a case proves that somebody wrote it. One that was renamed, is left out or did not run is told from one that held only by what
// the runners say, so nothing here is read from a source. The cases that do need the candidate have records of their own. The second
// form runs some of the files and keeps nothing.
//
// Beside its cited cases a TypeScript file has to hold as a whole. Two things are told apart from a file that does not. Some cases of
// OpenCode are red by design, because a decision of ours takes the place of what they expect: they are named in the record with that
// decision, and prove none. And a signal that ends `bun` is no result of a case: the file runs once more, the record has both runs, and
// one that is ended twice does not hold. A Rust test program that a signal ends is our own code, and does not run again.
import { outcomes, wholeRun } from "./evidence/runner"
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { constants, tmpdir } from "node:os"
import { basename, dirname, join, relative, resolve } from "node:path"
import { parseArgs } from "node:util"
import { redByDesign } from "../../packages/ext/src/policy/session-grant-upstream-reds.cases"
import { CASES, citedCases } from "../native-architecture/verify-t24-parity"
import { testsLiveIn } from "../test-isolation/home"
import { subjectOf } from "./benchmarks"
import { machineFacts, madeFrom, openCandidate, sourceProblems } from "./detached"
import { repository } from "./engine-runtime"

export const CASES_FILE = basename(CASES)
/** No runner said anything of it: it has another name now, or it is not there. */
const NEVER = "never ran"

/** The one of the cases a Rust test program `listed` that is `name` in `module`, the path its file has in the crate. */
export function fullName(listed: readonly string[], module: string, name: string): string | undefined {
  const found = listed.filter((one) => (one === name || one.endsWith(`::${name}`)) && (module === "" || one.startsWith(`${module}::`)))
  return found.length === 1 ? found[0] : undefined
}

/** What a Rust test program said became of its cases. What a case printed comes after that, and counts for nothing. */
export function saidByRust(out: string): Map<string, string> {
  return outcomes(out)
}

const ENTITIES: Record<string, string> = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'" }
const plain = (xml: string) =>
  xml.replace(/&(?:#(\d+)|#x([0-9a-f]+)|(\w+));/gi, (whole, ten, sixteen, name) =>
    ten ? String.fromCodePoint(Number(ten)) : sixteen ? String.fromCodePoint(parseInt(sixteen, 16)) : (ENTITIES[name] ?? whole))

const casesIn = (report: string) =>
  [...report.matchAll(/<testcase ([^>]*?)(?:\/>|>([\s\S]*?)<\/testcase>)/g)].map(([, attributes, inside = ""]) => {
    const of = (attribute: string) => plain(attributes!.match(new RegExp(`(?:^| )${attribute}="([^"]*)"`))?.[1] ?? "")
    return { name: of("name"), group: of("classname"), became: /<(failure|error)\b/.test(inside) ? "FAILED" : /<skipped\b/.test(inside) ? "skipped" : "ok" }
  })
/** What the report of `bun test` says became of the cases `name` stands for: those with it in their title, or in that of their group. */
export function saidByBun(report: string, name: string): string {
  const found = casesIn(report).filter((one) => one.name.includes(name) || one.group.includes(name)).map(({ became }) => became)
  return ["FAILED", "skipped", "ok"].find((became) => found.includes(became)) ?? NEVER
}
/**
 * Why a file whose run said `out` does not hold although no signal ended it, but for the cases `byDesign`, which are red. What failed
 * outside of a case is in no report, so what the runner counted has to be what the report has.
 */
export function redWithoutReason(out: string, report: string, byDesign: readonly string[]): string[] {
  const failed = casesIn(report).filter(({ became }) => became === "FAILED").map(({ name }) => name)
  // A case can show the words of a runner of its own; those of this one come last.
  const [, counted = "0", errors] = [...out.matchAll(/^ *\d+ pass\n(?: *\d+ (?:skip|todo)\n)*(?: *(\d+) fail\n)?(?: *(\d+) errors?\n)?/gm)].at(-1) ?? []
  const others = failed.filter((name) => !byDesign.includes(name))
  if (errors) others.push(`${errors} errors outside of a case`)
  if (Number(counted) !== failed.length) others.push(`${counted} failures, of which the report has ${failed.length}`)
  return failed.length + others.length > 0 ? others : ["nothing says why"]
}
/** The signal that ended `bun test`, as `scripts/bun-test-floor.sh` has its status, or nothing when it came to its end. */
export function endedBy(out: string): string | undefined {
  const status = Number([...out.matchAll(/^── bun exit=(\d+) /gm)].at(-1)?.[1])
  return status > 128 ? (Object.entries(constants.signals).find(([, number]) => number === status - 128)?.[0] ?? `signal ${status - 128}`) : undefined
}

/** Which test program of the workspace `file` is in, and the module it is there. */
interface Target { package: string; chosen: string[]; module: string }
type Metadata = { packages: { name: string; targets: { kind: string[]; name: string; src_path: string }[] }[] }
export function targetOf({ packages }: Metadata, workspace: string, file: string): Target | undefined {
  for (const { name, targets } of packages)
    for (const target of targets) {
      // A target of another folder is named by a path that goes there and back.
      const source = relative(workspace, resolve(target.src_path))
      if (target.kind.includes("test") && source === file) return { package: name, chosen: ["--test", target.name], module: "" }
      const below = relative(dirname(source), file)
      if (target.kind.includes("lib") && !below.startsWith("..")) return { package: name, chosen: ["--lib"], module: below.replace(/(^lib|\/mod)?\.rs$/, "").replaceAll("/", "::") }
    }
}

/** Runs `command` from the root of the repository. What it prints is shown when it goes wrong. */
async function ask(command: string[], environment = process.env) {
  const child = Bun.spawn(command, { cwd: repository, env: environment, stdin: "ignore", stdout: "pipe", stderr: "pipe" })
  const [out, err, exit] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited])
  if (exit !== 0) console.error(`${command.join(" ")} ended with ${exit}:\n${out}${err}`)
  return { out, exit }
}

/** What became of the cases `names` of the Rust source `file`, in the order they are named. They live in `home`. */
async function runRust(metadata: Metadata, home: string, file: string, names: string[]): Promise<Ran> {
  const target = targetOf(metadata, repository, file)
  if (!target) return { became: names.map(() => NEVER) }
  const cargo = ["cargo", "test", ...testsLiveIn(home), "--locked", "--offline", "--manifest-path", "codepuppy-desktop/Cargo.toml", "-p", target.package, ...target.chosen, "--"]
  const { out, exit } = await ask([...cargo, "--list", "--format", "terse"])
  if (exit !== 0) return { problem: `ended with ${exit}`, became: names.map(() => NEVER) }
  const listed = [...out.matchAll(/^(\S+): test$/gm)].map((one) => one[1]!)
  const full = names.map((name) => fullName(listed, target.module, name))
  const known = full.filter((name) => name !== undefined)
  if (known.length === 0) return { became: names.map(() => NEVER) }
  const ran = await ask([...cargo, "--exact", ...known, "--test-threads", "4"])
  const said = saidByRust(ran.out)
  const became = full.map((name) => (name && said.get(name)) ?? NEVER)
  // What it says of a case counts in a run that holds together, and in no other.
  const problems = ran.exit === 0 ? wholeRun(ran.out).problems : [`ended with ${ran.exit}`]
  return problems.length === 0 ? { became } : { became, problem: problems.join(", ") }
}

/** What became of the cases of one source file. */
interface Ran {
  became: string[]
  /** Why the file does not hold as a whole. */
  problem?: string
  /** The cases that are red by design and were. */
  byDesign?: ReturnType<typeof redByDesign>
  /** How each run ended, where the first one was no result. */
  runs?: string[]
}

/** What became of the cases `names` of the TypeScript source `file`, which runs as a whole. */
async function runBun(reports: string, file: string, names: string[]): Promise<Ran> {
  const [folder, below] = [file.split("/").slice(0, 2).join("/"), file.split("/").slice(2).join("/")]
  const report = join(reports, `${file.replaceAll("/", "_")}.xml`)
  const run = async () => {
    rmSync(report, { force: true })
    // As a path: a name alone finds only what is called `.test.ts`.
    const { out, exit } = await ask(["bash", "scripts/bun-test-floor.sh", "1", folder, `./${below}`], { ...process.env, CODEPUPPY_JUNIT_FILE: report })
    return { out, exit, signal: endedBy(out) }
  }
  const first = await run()
  if (first.signal) console.error(`${file}: ${first.signal} ended bun, which is no result of a case. It runs once more`)
  const { out, exit, signal } = first.signal ? await run() : first
  const runs = first.signal ? { runs: [first.signal, signal ?? `exit ${exit}`] } : {}
  const said = !signal && existsSync(report) ? readFileSync(report, "utf8") : ""
  const became = names.map((name) => saidByBun(said, name))
  if (signal) return { became, ...runs, problem: `${signal} ended bun twice` }
  if (exit === 0) return { became, ...runs }
  const byDesign = redByDesign(file)
  const others = redWithoutReason(out, said, byDesign.flatMap(({ cases }) => cases))
  if (others.length > 0) return { became, ...runs, problem: `ended with ${exit}: ${others.join(", ")}` }
  return { became, ...runs, byDesign: byDesign.map((one) => ({ ...one, cases: one.cases.filter((name) => saidByBun(said, name) === "FAILED") })) }
}

export function selectCases(all: string[], only?: string[]) {
  const cited = all.filter(test => !only || only.some(part => test.slice(0, test.indexOf("::")).includes(part)))
  if (!cited.length) throw new Error("empty case selection")
  return cited
}

async function main() {
  const { values } = parseArgs({ options: { bundle: { type: "string" }, evidence: { type: "string" }, only: { type: "string", multiple: true } } })
  if (!values.only === !(values.bundle && values.evidence)) throw new Error("--bundle and --evidence name the candidate and where to keep what is found; --only runs some files and keeps nothing")
  const { candidate, runtime } = values.bundle ? openCandidate(values.bundle) : {}
  const foreign = candidate ? sourceProblems(candidate) : []
  if (foreign.length > 0) throw new Error(foreign.join("\n"))

  const began = Date.now()
  const cited = selectCases(citedCases(),values.only)
  const files = Map.groupBy(cited, (test) => test.slice(0, test.indexOf("::")))
  const metadata = JSON.parse((await ask(["cargo", "metadata", "--locked", "--offline", "--no-deps", "--format-version", "1", "--manifest-path", "codepuppy-desktop/Cargo.toml"])).out) as Metadata
  const cases: Record<string, string> = {}
  const [byDesign, repeated]: [Record<string, Ran["byDesign"]>, Record<string, Ran["runs"]>] = [{}, {}]
  const problems: string[] = []
  const [reports, home] = [mkdtempSync(join(tmpdir(), "t24-cases-")), realpathSync(mkdtempSync(join(tmpdir(), "t24-home-")))]
  try {
    for (const [file, own] of files) {
      const names = own.map((test) => test.slice(file.length + 2))
      const { became, problem, ...more } = await (file.endsWith(".rs") ? runRust(metadata, home, file, names) : runBun(reports, file, names))
      for (const [at, test] of own.entries()) {
        cases[test] = became[at]!
        if (became[at] !== "ok") problems.push(`${test}: ${became[at]}`)
      }
      // Another case of the file can have failed.
      if (problem) problems.push(`${file} ${problem}`)
      if (more.byDesign) byDesign[file] = more.byDesign
      if (more.runs) repeated[file] = more.runs
      console.error(`${file}: ${became.filter((one) => one === "ok").length} of ${became.length} held`)
    }
  } finally {
    for (const folder of [reports, home]) rmSync(folder, { recursive: true, force: true })
  }
  console.log(JSON.stringify({ files: files.size, cases: Object.keys(cases).length, byDesign, repeated, tookSeconds: Math.round((Date.now() - began) / 1_000) }))
  if (problems.length > 0) throw new Error(`the cases do not hold:\n${problems.join("\n")}`)
  if (!candidate || !runtime || !values.evidence) return
  const facts = {
    schemaVersion: 1,
    checkedAt: new Date().toISOString(),
    tookSeconds: Math.round((Date.now() - began) / 1_000),
    machine: machineFacts(),
    /** The candidate whose sources these ran on, and what became another meanwhile. None of them started it. */
    candidate: subjectOf(candidate, runtime, madeFrom(candidate)),
    cases,
    /** Cases of OpenCode in these files that are red because a decision of ours takes the place of what they expect. They prove nothing. */
    byDesign,
    /** How each run of a file ended whose first one a signal ended. Its cases are those of the second. */
    repeated,
  }
  mkdirSync(resolve(values.evidence), { recursive: true })
  writeFileSync(join(resolve(values.evidence), CASES_FILE), `${JSON.stringify(facts, null, 1)}\n`)
}

if (import.meta.main) await main()
