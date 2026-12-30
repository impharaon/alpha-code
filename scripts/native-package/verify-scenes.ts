#!/usr/bin/env bun
// Plays what a user meets in a built candidate when something goes wrong, or is installed, one program of scenes after the other:
//
//   bun scripts/native-package/verify-scenes.ts --bundle "<…/Code Puppy.app>" --evidence <folder> [--only recovery|models|account|trust|installs] [--test <name>]
//
// `recovery` ends the engine while a turn, a card, a command, a subagent or an automation is under way (`packaged_recovery.rs`). `models`
// asks a model over the platform, with a key of the user and at an endpoint of their own (`packaged_models.rs`). `account` has the sign-in
// end by itself, and somebody else sign in after the first one (`packaged_account.rs`). `trust` opens projects that
// bring programs of their own (`packaged_trust.rs`). `installs` has the real package managers of this computer, copied into a home of
// the run, install from a registry of the run (`real_installs.rs`).
// Nothing of the user is touched, and no notice comes on the screen. One scene of `models` asks real providers: it is played only for
// `scripts/native-sdk-probe/live/packaged.ts`, which counts and pays for what it asks.
//
// The process exit code says only whether the diagnosis itself ran; a scene result makes no candidate acceptance claim.
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { join, resolve } from "node:path"
import { parseArgs } from "node:util"
import { checkSummary } from "./evidence/runner"
import { subjectOf } from "./benchmarks"
import { buildReleaseTest } from "./build-candidate"
import {
  detachedEnvironment,
  detachedFolder,
  developerFolders,
  machineFacts,
  madeFrom,
  openCandidate,
  place,
  sourceProblems,
  unpack,
} from "./detached"
import { repository } from "./engine-runtime"
import { inAHomeOfItsOwn } from "./play"
import { foreign, problems, watch } from "./verify-candidate"

export const EVIDENCE_FILE = "scenes-evidence.json"
export const SUMMARY_FILE = "scenes-summary.json"

export type SceneStatus =
  | "passed"
  | "partial"
  | "skipped"
  | "environment-blocked"
  | "failed"
  | "build-only"
  | "invalid"

const PROGRAMS = {
  recovery: { program: "packaged_recovery", arguments: ["--ignored"] },
  models: { program: "packaged_models", arguments: ["--ignored"] },
  account: { program: "packaged_account", arguments: ["--ignored"] },
  trust: { program: "packaged_trust", arguments: ["--ignored"] },
  // These take the managers from the folders of the developer, so what they open is not watched.
  installs: { program: "real_installs", arguments: [] },
} as const
export type SuiteName = keyof typeof PROGRAMS

/** The scenes that ask somebody outside of this computer, each with the variable that says whom. Without it they are not played. */
export const OUTSIDE: Record<string, string> = {
  a_real_provider_answers_takes_a_tool_and_is_stopped_over_every_way: "CODEPUPPY_SCENE_LIVE",
}

export interface CaseVerdict {
  status: SceneStatus
  reason?: string
}

export interface SuiteReceipt {
  schemaVersion: 2
  runId: string
  suite: SuiteName
  program: string
  status: SceneStatus
  checkedAt: string
  expectedChecks: number
  exitCode: number | null
  signal: string | null
  stderr: string
  machine: unknown
  candidate: unknown
  cases: Record<string, CaseVerdict>
  problems: string[]
  watched?: Record<string, unknown>
}

export interface SuiteReceiptRef {
  suite: SuiteName
  status: SceneStatus
  receipt: string
}

export interface RunSummary {
  schemaVersion: 2
  runId: string
  status: SceneStatus
  checkedAt: string
  receipts: SuiteReceiptRef[]
}

export interface ScenesSummaryIndex {
  schemaVersion: 2
  runs: Array<{
    runId: string
    status: SceneStatus
    checkedAt: string
    summary: string
    receipts: SuiteReceiptRef[]
  }>
}

/** The tests of `program`, as its source registers them. */
export const testsOf = (program: string) =>
  [
    ...readFileSync(join(repository, `codepuppy-desktop/tests/scenarios/${program}.rs`), "utf8").matchAll(
      /^#\[test\]\n(?:#\[.*\]\n)*fn (\w+)\(/gm,
    ),
  ].map((found) => found[1]!)

/** Strips the outer runner's trailing `failures:` / `test result:` summary without truncating nested child test output. */
function testLinesBody(out: string): string {
  const lastSummary = out.lastIndexOf("\ntest result: ")
  const beforeSummary = lastSummary >= 0 ? out.slice(0, lastSummary) : out
  const failures = /\r?\nfailures:\r?\n(?:\r?\n---- [^\n]+ stdout ----[\s\S]*?)?(?:\r?\nfailures:\r?\n)?(?:\s+\S+\r?\n)*\s*$/.exec(
    beforeSummary,
  )
  return failures ? beforeSummary.slice(0, failures.index) : beforeSummary
}

const TEST_LINE = /^test (\S+)(?: - should panic)? \.\.\. /gm

/** What the test program says of `test`, ending strictly before the next different `test … ...` line. */
export function verdict(test: string, out: string): CaseVerdict {
  const escaped = test.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")
  const body = testLinesBody(out)
  const start = new RegExp(`^test ${escaped}(?: - should panic)? \\.\\.\\. `, "m").exec(body)
  if (!start) return { status: "failed", reason: "not played" }
  const rest = body.slice(start.index + start[0].length)
  TEST_LINE.lastIndex = 0
  let nextIndex: number | undefined
  for (let match = TEST_LINE.exec(rest); match; match = TEST_LINE.exec(rest)) {
    if (match[1] !== test) {
      nextIndex = match.index
      break
    }
  }
  const slice = (nextIndex !== undefined ? rest.slice(0, nextIndex) : rest).trimEnd()
  const firstLine = slice.split(/\r?\n/, 1)[0] ?? ""
  const ignored = /^ignored(?:,\s*(.*))?$/.exec(firstLine)
  if (ignored) {
    const reason = ignored[1]?.trim()
    return reason && !/^todo\b/i.test(reason)
      ? { status: "environment-blocked", reason }
      : { status: "skipped", ...(reason ? { reason } : {}) }
  }
  const finished = /(?:^|\s)(ok|FAILED)$/.exec(slice)?.[1]
  if (finished === "ok") return { status: "passed" }
  if (finished === "FAILED") return { status: "failed" }
  return { status: "failed", reason: "did not finish" }
}

export function suiteStatus(
  expectedChecks: number,
  cases: Record<string, CaseVerdict>,
  exitCode: number | null,
  signal: string | null,
  suiteProblems: readonly string[],
): SceneStatus {
  if (expectedChecks <= 0) return "invalid"
  if (exitCode !== 0 || signal !== null || suiteProblems.length > 0) return "failed"
  const verdicts = Object.values(cases)
  if (verdicts.length !== expectedChecks) return "invalid"
  if (verdicts.some((v) => v.status === "failed" || v.status === "invalid")) return "failed"
  if (verdicts.every((v) => v.status === "passed")) return "passed"
  if (verdicts.some((v) => v.status === "passed")) return "partial"
  if (verdicts.some((v) => v.status === "environment-blocked")) return "environment-blocked"
  return "skipped"
}

export function aggregateStatus(statuses: readonly SceneStatus[]): SceneStatus {
  if (statuses.includes("failed")) return "failed"
  if (statuses.length === 0 || statuses.includes("invalid")) return "invalid"
  if (statuses.every((s) => s === "passed")) return "passed"
  if (statuses.every((s) => s === "build-only")) return "build-only"
  if (statuses.some((s) => s === "passed" || s === "partial")) return "partial"
  if (statuses.includes("environment-blocked")) return "environment-blocked"
  return "skipped"
}

let runCounter = 0
function allocateRunId(evidence: string, iso: string): string {
  const stamp = iso.replace(/[-:.]/g, "")
  for (;;) {
    runCounter += 1
    const candidateId = `scenes-${stamp}-${process.pid}-${runCounter}`
    if (!existsSync(join(evidence, candidateId))) return candidateId
  }
}

function writeReceiptsAndSummary(evidence: string, runId: string, checkedAt: string, suiteReceipts: SuiteReceipt[]): RunSummary {
  const runDir = join(evidence, runId)
  mkdirSync(runDir, { recursive: true })
  const refs: SuiteReceiptRef[] = []
  for (const receipt of suiteReceipts) {
    const relativePath = `${runId}/${receipt.suite}.json`
    writeFileSync(join(evidence, relativePath), `${JSON.stringify(receipt, null, 2)}\n`, { flag: "wx" })
    refs.push({ suite: receipt.suite, status: receipt.status, receipt: relativePath })
  }
  const status = aggregateStatus(suiteReceipts.map((r) => r.status))
  const summary: RunSummary = { schemaVersion: 2, runId, status, checkedAt, receipts: refs }
  const relativeSummary = `${runId}/summary.json`
  writeFileSync(join(evidence, relativeSummary), `${JSON.stringify(summary, null, 2)}\n`, { flag: "wx" })

  const indexPath = join(evidence, SUMMARY_FILE)
  const existing: ScenesSummaryIndex = existsSync(indexPath)
    ? (JSON.parse(readFileSync(indexPath, "utf8")) as ScenesSummaryIndex)
    : { schemaVersion: 2, runs: [] }
  const updated: ScenesSummaryIndex = {
    schemaVersion: 2,
    runs: [...existing.runs, { runId, status, checkedAt, summary: relativeSummary, receipts: refs }],
  }
  writeFileSync(indexPath, `${JSON.stringify(updated, null, 2)}\n`)
  return summary
}

export interface DiagnoseOptions {
  evidence: string
  only?: SuiteName
  test?: string
  machine: unknown
  candidate: unknown
  testsOfProgram?: (program: string) => string[]
  prepareApp: () => Promise<{ folder: string; app: string; cleanup: () => void }>
  buildProgram: (suite: SuiteName, program: string) => Promise<string>
  watchSuite?: boolean
  say?: (line: string) => void
  /** Where the variables of `OUTSIDE` are looked for. */
  given?: Record<string, string | undefined>
}

export async function diagnoseScenes(options: DiagnoseOptions): Promise<RunSummary> {
  const evidence = resolve(options.evidence)
  const checkedAt = new Date().toISOString()
  const runId = allocateRunId(evidence, checkedAt)
  const say = options.say ?? ((line: string) => console.log(line))
  const listTests = options.testsOfProgram ?? testsOf
  const requested = (options.only ? [options.only] : (Object.keys(PROGRAMS) as SuiteName[]))
  const given = options.given ?? process.env
  const isTold = (name: string) => !OUTSIDE[name] || !!given[OUTSIDE[name]]

  const plans = requested.map((suite) => {
    const { program, arguments: more } = PROGRAMS[suite]
    const registered = listTests(program)
    const tests = registered.filter((name) => (!options.test || name === options.test) && isTold(name))
    return { suite, program, more, registered, tests }
  })

  const emptySource = plans.some((plan) => plan.registered.length === 0)
  const activePlans = options.test && !options.only ? plans.filter((plan) => plan.tests.length > 0) : plans
  const emptySelection = activePlans.length === 0 || activePlans.some((plan) => plan.tests.length === 0)

  if (emptySource || emptySelection) {
    const targetPlans = activePlans.length > 0 ? activePlans : plans
    const invalidReceipts: SuiteReceipt[] = targetPlans.map((plan) => ({
      schemaVersion: 2,
      runId,
      suite: plan.suite,
      program: plan.program,
      status: "invalid",
      checkedAt,
      expectedChecks: 0,
      exitCode: null,
      signal: null,
      stderr: "",
      machine: options.machine,
      candidate: options.candidate,
      cases: {},
      problems: [
        plan.registered.length === 0
          ? `${plan.program}.rs registers no #[test] cases`
          : options.test && !isTold(options.test)
            ? `${options.test} asks somebody outside of this computer, and ${OUTSIDE[options.test]} does not say whom`
            : `no registered test matched ${JSON.stringify(options.test)}`,
      ],
    }))
    const summary = writeReceiptsAndSummary(evidence, runId, checkedAt, invalidReceipts)
    say("diagnosis completed (verifier exit code 0 means diagnosis ran, not candidate acceptance)")
    say(`scene diagnosis: ${summary.status} (candidate acceptance unverified) — ${join(evidence, runId, "summary.json")}`)
    return summary
  }

  const { folder, app, cleanup } = await options.prepareApp()
  const suiteReceipts: SuiteReceipt[] = []
  try {
    await inAHomeOfItsOwn(evidence, async (home) => {
      const work = join(folder, "elsewhere")
      mkdirSync(work, { recursive: true })
      for (const plan of activePlans) {
        problems.splice(0)
        const built = await options.buildProgram(plan.suite, plan.program)
        const asked = [...plan.more, "--test-threads=1", "--exact", ...plan.tests]
        const watchThis = plan.suite !== "installs" && options.watchSuite !== false
        const executablePath = watchThis ? place(built, join(folder, "runner", plan.program)).path : built
        const outside = Object.fromEntries(plan.tests.flatMap((name) => (OUTSIDE[name] ? [[OUTSIDE[name], given[OUTSIDE[name]]!]] : [])))
        const env =
          plan.suite === "installs"
            ? { ...process.env, CODEPUPPY_CANDIDATE_APP: app }
            : { ...detachedEnvironment(folder), CODEPUPPY_CANDIDATE_APP: app, ...home, ...outside }
        const cwd = plan.suite === "installs" ? folder : work
        const watched = watchThis ? watch(folder) : undefined
        const child = Bun.spawn([executablePath, ...asked, "--nocapture"], {
          cwd,
          env,
          stdin: "ignore",
          stdout: "pipe",
          stderr: "pipe",
        })
        const [out, stderr, exitCode] = await Promise.all([
          new Response(child.stdout).text(),
          new Response(child.stderr).text(),
          child.exited,
        ])
        const signal = child.signalCode ?? null
        const seen = watched ? foreign(plan.suite, await watched.end(), folder, developerFolders()) : undefined
        const suiteProblems = problems.splice(0)
        if (exitCode !== 0 || signal !== null) {
          suiteProblems.push(`${plan.program} exited with code ${exitCode} and signal ${signal ?? "none"}`)
        }
        const cases: Record<string, CaseVerdict> = {}
        for (const test of plan.tests) {
          cases[`codepuppy-desktop/tests/scenarios/${plan.program}.rs::${test}`] = verdict(test, out)
        }
        let status = suiteStatus(plan.tests.length, cases, exitCode, signal, suiteProblems)
        if (status === "passed" && !checkSummary(out, plan.tests.length, exitCode)) {
          suiteProblems.push("missing or inconsistent test summary")
          status = "invalid"
        }
        suiteReceipts.push({
          schemaVersion: 2,
          runId,
          suite: plan.suite,
          program: plan.program,
          status,
          checkedAt: new Date().toISOString(),
          expectedChecks: plan.tests.length,
          exitCode,
          signal,
          stderr,
          machine: options.machine,
          candidate: options.candidate,
          cases,
          problems: suiteProblems,
          ...(seen ? { watched: seen } : {}),
        })
      }
    })
  } finally {
    cleanup()
  }

  const summary = writeReceiptsAndSummary(evidence, runId, checkedAt, suiteReceipts)
  if (!options.say) for (const receipt of suiteReceipts) console.table(receipt.cases)
  say("diagnosis completed (verifier exit code 0 means diagnosis ran, not candidate acceptance)")
  say(
    `scene diagnosis: ${summary.status} (candidate acceptance unverified) — ${join(evidence, runId, "summary.json")}`,
  )
  return summary
}

async function main() {
  const { values } = parseArgs({
    options: {
      bundle: { type: "string" },
      evidence: { type: "string" },
      only: { type: "string" },
      test: { type: "string" },
    },
  })
  if (!values.bundle || !values.evidence) {
    throw new Error("--bundle names the application to check, and --evidence the folder for what is found")
  }
  if (values.only && !Object.hasOwn(PROGRAMS, values.only)) {
    throw new Error(`--only is one of ${Object.keys(PROGRAMS).join(", ")}`)
  }
  const opened = openCandidate(values.bundle)
  const { candidate, runtime } = opened
  const foreignSources = sourceProblems(candidate)
  if (foreignSources.length > 0) throw new Error(foreignSources.join("\n"))

  await diagnoseScenes({
    evidence: values.evidence,
    only: values.only as SuiteName | undefined,
    test: values.test,
    machine: machineFacts(),
    candidate: subjectOf(candidate, runtime, madeFrom(candidate)),
    prepareApp: async () => {
      const folder = detachedFolder("native-scenes")
      const app = unpack(opened, join(folder, "Applications"))
      return { folder, app, cleanup: () => rmSync(folder, { recursive: true, force: true }) }
    },
    buildProgram: (_suite, program) => buildReleaseTest(program, candidate.channel, candidate.buildId),
  })
}

if (import.meta.main) await main()
