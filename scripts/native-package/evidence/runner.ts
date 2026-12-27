import { check } from "./journal"

// An outcome belongs only to the current test. Never search across another test or a failure dump.
export function outcomes(out: string) {
  const observed = new Map<string, string>()
  let pending = ""
  for (const line of out.split(/\r?\n/)) {
    if (/^(failures:|test result:)/.test(line)) break
    const start = line.match(/^test (\S+)(?: - should panic)? \.\.\. (.*)$/)
    if (start) {
      pending = start[1]!
      check(!observed.has(pending), "repeated test " + pending)
      observed.set(pending, "incomplete")
    }
    if (!pending) continue
    const status = (start ? start[2]! : line).match(/^(ok|FAILED|ignored)(?:, .*)?$/)
    if (status) {
      observed.set(pending, status[1]!)
      pending = ""
    }
  }
  return observed
}

export function checkSummary(out: string, expected: number, exit: number | null) {
  const rows = [...out.matchAll(/^test result: (\w+)\. (\d+) passed; (\d+) failed; (\d+) ignored;/gm)]
  return expected > 0 && exit === 0 && rows.length === 1 && rows[0]![1] === "ok"
    && Number(rows[0]![2]) === expected && Number(rows[0]![3]) === 0 && Number(rows[0]![4]) === 0
}

export function permissionIssues(report: { run: { problems: string[] }; records: { compatibility: string; correctness: string }[] }) {
  check(Array.isArray(report.run.problems) && report.records.length > 0, "invalid permission run")
  const results = report.records.flatMap(r => [r.compatibility, r.correctness])
  return { valid: report.run.problems.length === 0, failed: results.filter(v => v === "fail").length,
    incomplete: results.filter(v => !["pass", "fail", "notApplicable"].includes(v)).length }
}
