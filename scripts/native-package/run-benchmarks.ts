#!/usr/bin/env bun
// Runs the T25 matrix of the native desktop on this computer and says what it measured:
//
//   bun scripts/native-package/run-benchmarks.ts --bundle "<…/Code Puppy.app>" [--runs 3] [--evidence <folder>]
//
// Every run is a process of its own (`codepuppy-desktop/tests/scenarios/candidate_runtime_benchmarks.rs`): the release build of the
// candidate's desktop, with a window that is drawn but not shown, over the engine of the unpacked candidate. The model, the account
// and the network answer on this computer at once. The candidate's own program is started beside it, which draws two frames and ends.
//
// `cold` is the first start on a data root nobody measured before, of programs that were just copied, with every file of theirs
// dropped from the memory of the operating system. The computer is not restarted. `warm` is the next start on the same data root,
// after the first one ended with none of its processes left. The cells take turns, so what else the computer does falls on all.
//
// macOS looks at a program file it has not seen once, before the program runs, and that is most of a `cold` frame. So the first start
// of a new copy and the next one from the disk are timed by themselves as well (`programFileMs`), with programs that do next to nothing.
//
// A broken invariant, a failed run or a missing sample fails this script. No time does: the targets are not calibrated.
import { cpSync, mkdirSync, rmSync, writeFileSync } from "node:fs"
import { basename, join, resolve } from "node:path"
import { parseArgs } from "node:util"
import { ENGINE_SPANS, POPULATIONS, SPANS, cell, cellName, contract, ranOf, reportProblems, subjectOf, summary, type Measured, type Population, type Run, type Start } from "./benchmarks"
import { buildReleaseTest } from "./build-candidate"
import { bundleFiles } from "./bundle-files"
import { executable } from "./candidate"
import { detachedEnvironment, detachedFolder, dropFromMemory, machineFacts, madeFrom, openCandidate, place, sourceProblems, unpack } from "./detached"

const DRIVER = "candidate_runtime_benchmarks"
/** The other tests of the program are about its own means of looking. */
const RUN_TEST = "a_run_measures_every_duration_and_counts_every_invariant_as_zero"
/** Begins the line that holds what a run measured. */
const MEASURED = "T25-RUN "
const PATIENCE_MS = 180_000
export const REPORT_FILE = "t25-benchmarks.json"

const now = () => performance.timeOrigin + performance.now()

/** Starts `command` and waits for its end. Returns what it printed and how long it took. */
async function start(command: string[], folder: string, variables: (spawnedAtMs: number) => Record<string, string> = () => ({})) {
  const work = join(folder, "work")
  mkdirSync(work, { recursive: true })
  const environment = detachedEnvironment(folder)
  const spawnedAtMs = now()
  const child = Bun.spawn(command, { cwd: work, env: { ...environment, ...variables(spawnedAtMs) }, stdin: "ignore", stdout: "pipe", stderr: "pipe" })
  let timedOut = false
  const timer = setTimeout(() => {
    timedOut = true
    child.kill("SIGKILL")
  }, PATIENCE_MS)
  const [out, err, code] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited])
  clearTimeout(timer)
  return { out, err, code, timedOut, tookMs: now() - spawnedAtMs }
}

/** Programs that still run out of `folder`. */
const leftIn = (folder: string) =>
  Bun.spawnSync(["/bin/ps", "-axwwo", "pid=,command="]).stdout.toString().split("\n").filter((line) => line.includes(folder))

async function main() {
  const { values } = parseArgs({ options: { bundle: { type: "string" }, runs: { type: "string", default: String(contract.minimumRuns) }, evidence: { type: "string" } } })
  if (!values.bundle) throw new Error("--bundle names the application to measure")
  const runs = Number(values.runs)
  if (!Number.isInteger(runs) || runs < contract.minimumRuns) throw new Error(`--runs is a whole number from ${contract.minimumRuns}`)
  const opened = openCandidate(values.bundle)
  const { candidate, runtime } = opened
  const problems = sourceProblems(candidate)
  if (problems.length > 0) throw new Error(problems.join("\n"))
  const built = await buildReleaseTest(DRIVER, candidate.channel, candidate.buildId)
  const made = madeFrom(candidate)

  const folder = detachedFolder("native-benchmarks")
  const began = Date.now()
  const machine = machineFacts()
  const raw: Array<Run & { population: Population; start: Start }> = []
  const programs: Array<{ population: Population; start: Start; run: number; tookMs: number }> = []
  const evicted: Array<{ bytes: number; residentBytes: number }> = []
  const files = Object.fromEntries(["candidate", "testProgram"].map((name) => [name, { firstStartOfACopy: [] as number[], nextStartFromDisk: [] as number[] }]))
  let driver: string | undefined
  try {
    const unpacked = unpack(opened, join(folder, "unpacked"))
    for (let run = 0; run < runs; run++) {
      const copies = join(folder, `${run}-copies`)
      mkdirSync(copies, { recursive: true })
      cpSync(unpacked, join(copies, basename(unpacked)), { recursive: true, verbatimSymlinks: true })
      const nothing = {
        candidate: [executable(join(copies, basename(unpacked))), "--headless-smoke", "--data-root", join(copies, "data")],
        testProgram: [place(built, join(copies, "driver")).path, "--list"],
      }
      for (const [name, command] of Object.entries(nothing))
        for (const samples of [files[name]!.firstStartOfACopy, files[name]!.nextStartFromDisk]) {
          evicted.push(dropFromMemory(copies))
          const { code, out, err, tookMs } = await start(command, copies)
          if (code !== 0) throw new Error(`${name} ended with ${code}: ${out}${err}`)
          samples.push(tookMs)
        }
      rmSync(copies, { recursive: true, force: true })

      for (const population of POPULATIONS) {
        const here = join(folder, `${run}-${cellName(population)}`)
        // One process fills the data root; the measured ones are of another copy.
        const filler = place(built, join(here, "fill", "driver"))
        const order = (step: string, starts: number) => (spawnedAtMs: number) => ({
          CODEPUPPY_CANDIDATE_APP: join(here, "app", basename(unpacked)),
          CODEPUPPY_BENCHMARK_RUN: JSON.stringify({ step, folder: here, ...population, starts, spawnedAtMs }),
        })
        mkdirSync(join(here, "app"), { recursive: true })
        cpSync(unpacked, join(here, "app", basename(unpacked)), { recursive: true, verbatimSymlinks: true })
        const copy = bundleFiles(join(here, "app", basename(unpacked)))
        const filled = await start([filler.path, "--exact", RUN_TEST], here, order("fill", 0))
        if (filled.code !== 0 || !filled.out.includes(" 1 passed;")) throw new Error(`the data root of ${cellName(population)} was not filled:\n${filled.out}${filled.err}`)

        // The candidate's own program, on a copy of that data root.
        const program = [executable(join(here, "app", basename(unpacked))), "--headless-smoke", "--data-root", join(here, "program-data")]
        cpSync(join(here, "data"), join(here, "program-data"), { recursive: true })
        evicted.push(dropFromMemory(here))
        for (const begins of contract.startup as Start[]) {
          const { code, out, err, tookMs } = await start(program, here)
          if (code !== 0 || !out.startsWith("headless-smoke ")) throw new Error(`the program of the candidate ended with ${code}: ${out}${err}`)
          programs.push({ population, start: begins, run, tookMs })
        }

        const measuring = place(built, join(here, "run", "driver"))
        driver = measuring.sha256
        const ran = ranOf(copy, measuring.sha256)
        evicted.push(dropFromMemory(here))
        for (const [starts, begins] of (contract.startup as Start[]).entries()) {
          const { code, out, err, timedOut } = await start([measuring.path, "--exact", RUN_TEST, "--nocapture"], here, order("measure", starts + 1))
          const line = out.split("\n").find((one) => one.includes(MEASURED))
          const measured = line && (JSON.parse(line.slice(line.indexOf(MEASURED) + MEASURED.length)) as Measured)
          const left = leftIn(here)
          const failure = timedOut ? `not done after ${PATIENCE_MS} ms` : code !== 0 || !measured ? `ended with ${code}: ${err.slice(-2_000)}` : left.length > 0 ? `left ${left.join("; ")}` : undefined
          raw.push({ population, start: begins, run, ran, ...(timedOut ? { timedOut } : {}), ...(failure ? { failure } : { measured: measured as Measured }) })
          console.error(`${run + 1}/${runs} ${cellName(population)} ${begins}: ${failure ?? `first frame ${Math.round((measured as Measured).durationsMs.frame!)} ms`}`)
        }
        rmSync(here, { recursive: true, force: true })
      }
    }
  } finally {
    rmSync(folder, { recursive: true, force: true })
  }

  const of = <T extends { population: Population; start: Start }>(all: T[], population: Population, begins: Start) =>
    all.filter((one) => one.population === population && one.start === begins)
  const each = POPULATIONS.flatMap((population) => (contract.startup as Start[]).map((begins) => ({ population, begins })))
  const subject = subjectOf(candidate, runtime, made)
  const report = {
    schemaVersion: 3,
    contract: "scripts/native-architecture/baseline/runtime-benchmarks.json",
    measuredAt: new Date(began).toISOString(),
    tookSeconds: Math.round((Date.now() - began) / 1_000),
    machine: { ...machine, loadAverageAtTheEnd: machineFacts().loadAverage },
    candidate: { ...subject, build: "release", testProgramSha256: driver },
    /** What became of the one case that is a run, by its name. */
    cases: { [`codepuppy-desktop/tests/scenarios/${DRIVER}.rs::${RUN_TEST}`]: raw.every((one) => !one.failure) ? "ok" : "FAILED" },
    minimumRuns: contract.minimumRuns,
    runsPerCell: runs,
    timingGate: contract.timingGate,
    /** What each duration of the contract was measured by, and what is in it besides. */
    spans: SPANS,
    /** What the engine measured by itself. */
    engineSpans: ENGINE_SPANS,
    /** Suggested, not agreed on: a comparison and no verdict. */
    candidateTargetsMs: contract.candidateMs,
    /** The other builds the contract lists. Nothing here stands in for them. */
    notMeasured: {
      builds: contract.builds.filter((build) => build !== subject.buildId),
      platforms: ["Windows-x64"],
      reason: `only this candidate, with engine ${subject.engine}, was built and run`,
    },
    cold: { restarted: false, droppedFromMemory: evicted },
    /** From the start of a program to its end. The candidate draws two frames, the test program lists its tests. */
    programFileMs: Object.fromEntries(
      Object.entries(files).map(([name, { firstStartOfACopy, nextStartFromDisk }]) => [name, { firstStartOfACopy: summary(firstStartOfACopy), nextStartFromDisk: summary(nextStartFromDisk) }]),
    ),
    cells: each.map(({ population, begins }) => cell(population, begins, of(raw, population, begins))),
    /** From the start of the candidate's own program to its end: two frames without a window. macOS knew the application already. */
    candidateProgramMs: each.map(({ population, begins }) => ({ population, start: begins, ...summary(of(programs, population, begins).map((one) => one.tookMs)) })),
    raw,
  }
  problems.push(...reportProblems(report))
  if (values.evidence) {
    mkdirSync(resolve(values.evidence), { recursive: true })
    writeFileSync(join(resolve(values.evidence), REPORT_FILE), `${JSON.stringify(report, null, 1)}\n`)
  }
  const median = (value: unknown) => (typeof value === "object" && value !== null && "p50" in value && typeof value.p50 === "number" ? Math.round(value.p50 * 10) / 10 : value)
  console.table(
    report.cells.map((one) => ({
      cell: `${cellName(one.population)} ${one.start}`,
      n: one.runs,
      frame: median(one.durationsMs[one.start === "cold" ? "coldFrame" : "warmFrame"]),
      ...Object.fromEntries(Object.entries({ ...one.durationsMs, ...one.loopbackObservedMs }).filter(([name]) => !name.endsWith("Frame")).map(([name, value]) => [name, median(value)])),
      zeroPerRun: Object.values(one.zeroPerRun).flat().every((count) => count === 0) ? "all 0" : "BROKEN",
    })),
  )
  console.log(JSON.stringify({ programFileMs: report.programFileMs }))
  console.log(JSON.stringify({ runs: raw.length, failures: raw.filter((one) => one.failure).length, timingGate: report.timingGate, tookSeconds: report.tookSeconds }))
  if (problems.length > 0) throw new Error(`the matrix does not hold:\n${problems.join("\n")}`)
}

if (import.meta.main) await main()
