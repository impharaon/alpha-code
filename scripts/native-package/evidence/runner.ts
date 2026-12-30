import { check } from "./journal"

/** A case of a test program and what became of it. `why` is what the program adds, as for one that was left out. */
export interface Case {
  name: string
  became: "ok" | "FAILED" | "ignored" | "incomplete"
  why?: string
}
/** One run of a test program, as it prints it: from `running N tests` to its `test result:`. */
export interface TestRun {
  /** The case it ran inside. A case can start its own program once more, and what that prints stands among the words of the case. */
  within?: string
  /** How many cases it said it would run. Not there where only its end was printed. */
  begun?: number
  /** What became of each, in their order. What the dump of the failures repeats is no case. */
  cases: Case[]
  /** Not there where it never came to its end. */
  summary?: { result: string; passed: number; failed: number; ignored: number; measured: number; filteredOut: number }
  /** The runs inside its cases. */
  inner: TestRun[]
}

/** The runs of `out` that are inside no other one, each with those inside it. */
export function runsOf(out: string): TestRun[] {
  const outermost: TestRun[] = []
  const open: { run: TestRun; pending?: Case; dumps?: boolean }[] = []
  for (const line of out.split(/\r?\n/)) {
    const at = open.at(-1)
    const begins = line.match(/^running (\d+) tests?$/)
    const ends = line.match(/^test result: (\w+)\. (\d+) passed; (\d+) failed; (\d+) ignored; (\d+) measured; (\d+) filtered out(?:;|$)/)
    if (begins) {
      const run: TestRun = { ...(at?.pending ? { within: at.pending.name } : {}), begun: Number(begins[1]), cases: [], inner: [] }
      const among = at ? at.run.inner : outermost
      among.push(run)
      open.push({ run })
    } else if (ends) {
      const [passed, failed, ignored, measured, filteredOut] = ends.slice(2).map(Number) as [number, number, number, number, number]
      const summary = { result: ends[1]!, passed, failed, ignored, measured, filteredOut }
      if (at) at.run.summary = summary
      else outermost.push({ cases: [], summary, inner: [] })
      open.pop()
    } else if (at && line === "failures:") {
      at.pending = undefined
      at.dumps = true
    } else if (at && !at.dumps) {
      // An outcome belongs only to the case that is going on. Never search across another one.
      const starts = line.match(/^test (\S+)(?: - should panic)? \.\.\. (.*)$/)
      if (starts) at.run.cases.push((at.pending = { name: starts[1]!, became: "incomplete" }))
      const became = at.pending && (starts ? starts[2]! : line).match(/^(ok|FAILED|ignored)(?:, (.*))?$/)
      if (became) {
        at.pending!.became = became[1] as Case["became"]
        if (became[2]) at.pending!.why = became[2]
        at.pending = undefined
      }
    }
  }
  return outermost
}

/** What ran inside `run`, and inside that. */
export const inside = (run: TestRun): TestRun[] => run.inner.flatMap((one) => [one, ...inside(one)])
const called = (run: TestRun) => (run.within ? `the run inside ${run.within}` : "the run")
/** Why `run` is not proven by its own cases: it has a beginning and an end, an outcome for each case it began with, and a summary of these. */
function unproven({ begun, cases, summary, inner }: TestRun): string[] {
  if (begun === undefined) return ["has a summary and no beginning"]
  if (!summary) return ["did not come to its end"]
  const { result, passed, failed, ignored, measured } = summary
  const became = (word: Case["became"]) => cases.filter((one) => one.became === word).length
  const isOfThem = became("ok") === passed && became("FAILED") === failed && became("ignored") === ignored && new Set(cases.map(({ name }) => name)).size === begun
  return [
    ...(passed + failed + ignored + measured === begun ? [] : [`began with ${begun} cases, and its summary has ${passed + failed + ignored + measured}`]),
    ...(isOfThem && (result === "ok") === (failed === 0) ? [] : ["says something else of its cases than its summary"]),
    ...(inner.every(({ within }) => within) ? [] : ["has a run inside it that is of no case"]),
  ]
}
/** Whether every case `run` began with passed. One that ran nothing shows nothing. */
export const isGreen = (run: TestRun) => unproven(run).length === 0 && run.cases.length > 0 && run.cases.every(({ became }) => became === "ok")

/** What became of each case of the first run of `out`, which is no pass where a run inside it is none. A case of that one is none of its own. */
export function casesIn(out: string): Case[] {
  const [run] = runsOf(out)
  if (!run) return []
  return run.cases.map((one) => {
    const within = run.inner.filter((inner) => (inner.within ?? one.name) === one.name).flatMap((inner) => [inner, ...inside(inner)])
    if (one.became !== "ok" || within.every(isGreen)) return one
    const isRed = within.some(({ cases, summary }) => summary?.failed || cases.some(({ became }) => became === "FAILED"))
    return { ...one, became: isRed ? "FAILED" : "incomplete", why: isRed ? "a run inside it failed" : "a run inside it does not prove its cases" }
  })
}

/** The one run `out` is of, and everything because of which it is not the whole of it. Nothing can be told by it then. */
export function wholeRun(out: string): { outer?: TestRun; problems: string[] } {
  const [outer, ...more] = runsOf(out)
  if (!outer || more.length > 0) return { problems: [outer ? `${more.length + 1} runs one after the other, not one` : "no run"] }
  return { outer, problems: [outer, ...inside(outer)].flatMap((run) => unproven(run).map((problem) => `${called(run)} ${problem}`)) }
}

/** Why `out` is not the green run of `expected` cases, with nothing but green runs inside it, that ended with `exit`. */
export function summaryProblems(out: string, expected: number, exit: number | null): string[] {
  const { outer, problems } = wholeRun(out)
  if (!outer || problems.length > 0) return problems
  return [
    ...(exit === 0 ? [] : [`it ended with ${exit}`]),
    // Its own cases only: those of a run inside it are none that somebody asked for.
    ...(outer.begun === expected ? [] : [`${expected} cases were asked for, and it ran ${outer.begun}`]),
    ...[outer, ...inside(outer)].filter((run) => !isGreen(run)).map((run) => `${called(run)} is not green`),
  ]
}
export const checkSummary = (out: string, expected: number, exit: number | null) => summaryProblems(out, expected, exit).length === 0

/** The same by the names of the cases. */
export function outcomes(out: string) {
  const observed = new Map<string, string>()
  for (const { name, became } of casesIn(out)) {
    check(!observed.has(name), "repeated test " + name)
    observed.set(name, became)
  }
  return observed
}

export function permissionIssues(report: { run: { problems: string[] }; records: { compatibility: string; correctness: string }[] }) {
  check(Array.isArray(report.run.problems) && report.records.length > 0, "invalid permission run")
  const results = report.records.flatMap(r => [r.compatibility, r.correctness])
  return { valid: report.run.problems.length === 0, failed: results.filter(v => v === "fail").length,
    incomplete: results.filter(v => !["pass", "fail", "notApplicable"].includes(v)).length }
}
