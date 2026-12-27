// Recheck one archived runner result without turning old logs into new assertions.
import { readFileSync } from "node:fs"
import { parseArgs } from "node:util"
import { check, hash } from "./journal"
import { checkSummary, outcomes, permissionIssues } from "./runner"

export function assessLog(out: string, names: string[], exit: number | null) {
  check(names.length && names.every(n=>n.trim()) && new Set(names).size===names.length, "invalid selection")
  const found = outcomes(out)
  const selected = names.map(name=>found.get(name) ?? "missing")
  const completed = selected.filter(status=>status==="ok").length
  return { completed, expected:names.length, failed:selected.filter(s=>s==="FAILED").length,
    ignored:selected.filter(s=>s==="ignored").length,
    invalid:!checkSummary(out,names.length,exit) || completed!==names.length || found.size!==names.length }
}

if (import.meta.main) {
  const file = {type:"string"} as const
  const {values} = parseArgs({options:{permissions:file, log:file, tests:file, exit:file}})
  check(Boolean(values.permissions)!==Boolean(values.log),"select one input")
  const raw = readFileSync(values.permissions ?? values.log!)
  const common = {stage:"diagnostic",sha256:hash(raw)}
  if (values.permissions) {
    const report = JSON.parse(raw.toString())
    const result = permissionIssues(report)
    console.log(JSON.stringify({...common, ...result, records:report.records.length, problems:report.run.problems.length}))
    if (!result.valid || result.failed || result.incomplete) process.exitCode=1
  } else {
    check(values.tests && values.exit && /^\d+$/.test(values.exit),"provide expected test names as JSON and an exit code")
    const result = assessLog(raw.toString(), JSON.parse(readFileSync(values.tests,"utf8")),Number(values.exit))
    console.log(JSON.stringify({...common, ...result}))
    if (result.invalid) process.exitCode=1
  }
}
