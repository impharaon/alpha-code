// Conformance probes exercise the actual evidence producer without a candidate or network.
import { check, validateRun, type Target, type Execution, type Requirement } from "../native-package/evidence/journal"
import { outcomes, permissionIssues, checkSummary } from "../native-package/evidence/runner"

export function checkG12() {
  const row: Requirement = { id:"AC-20.journey", entry:"journey", level:"candidate", checks:["queued","executed"], expectations:{queued:"1",executed:"1"}, platforms:["macos","windows"] }
  const target: Target = { platform:"macos", environment:"lit", candidate:"a".repeat(64), revision:"abc1234", inputs:"isolated" }
  const run: Execution = { target, requirement:row.id, level:row.level, entry:row.entry, exitCode:0, problems:[], runId:"r1",
    observations:row.checks.map(id => ({ id, state:"passed", asserted:true, actual:"1", expected:"1" })) }
  check(!validateRun(row,target,run).length, "G12 positive control rejected")
  const first = run.observations[0]!
  const other = run.observations[1]!
  const bad: Partial<Execution>[] = [{exitCode:101},{signal:"SIGTERM"},{problems:["incomplete"]},{observations:[]},
    {observations:[first]},{observations:[first,first,other]},{observations:[{...first,asserted:false},other]},
    {observations:[{...first,actual:"0"},other]},{observations:[first,{...other,actual:"2"}]}]
  for (const state of ["build-only","invalid","skipped","environment-blocked","failed","partial"] as const)
    bad.push({observations:[{...first,state},other]})
  for (const mutation of bad) check(validateRun(row,target,{...run,...mutation}).length,"G12 false pass")
  for (const mutation of [{level:"controlled"},{entry:"stub"},{target:{...target,platform:"windows"}},
    {target:{...target,candidate:"b".repeat(64)}},{target:{...target,environment:"locked"}}]) {
    let rejected=false
    try {validateRun(row,target,{...run,...mutation})} catch {rejected=true}
    check(rejected, "G12 wrong identity accepted")
  }
  const report = permissionIssues({run:{problems:["exit 101"]},records:[{compatibility:"pass",correctness:"pass"}]})
  check(!report.valid && report.failed===0, "G12 invalid permission receipt accepted")
  const parsed = outcomes("test a ... ignored, locked\ntest b ... ok\ntest c ... FAILED\ntest d ... ok")
  check(parsed.get("a")==="ignored" && parsed.get("b")==="ok" && parsed.get("c")==="FAILED","G12 result borrowed")
  const ok = "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out"
  check(checkSummary(ok,1,0) && !checkSummary(ok,1,101) && !checkSummary("",0,0)
    && !checkSummary(ok.replace("0 ignored","1 ignored"),1,0), "G12 runner summary")
}
if (import.meta.main) { checkG12(); console.log("G12 evidence controls passed (diagnostic only)") }
