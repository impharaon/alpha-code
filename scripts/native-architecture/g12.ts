// Conformance probes exercise the actual evidence producer without a candidate or network.
import { mkdtempSync, readFileSync, rmSync } from "node:fs"
import { join } from "node:path"
import { tmpdir } from "node:os"
import { randomUUID } from "node:crypto"
import { execFileSync } from "node:child_process"
import { parseArgs } from "node:util"
import { check, record, hash, validateRun, type Target, type Execution, type Requirement } from "../native-package/evidence/journal"
import { outcomes, permissionIssues, checkSummary } from "../native-package/evidence/runner"

export function checkG12() {
  const row: Requirement = { id:"AC-20.journey", entry:"journey", level:"candidate", checks:["queued","executed"], expectations:{queued:"1",executed:"1"}, platforms:["macos","windows"] }
  const target: Target = { platform:"macos", environment:"lit", candidate:"a".repeat(64), revision:"abc1234", inputs:"isolated" }
  const run: Execution = { target, requirement:row.id, level:row.level, entry:row.entry, exitCode:0, problems:[], runId:"r1",
    observations:row.checks.map(id => ({ id, state:"passed", asserted:true, actual:"1", expected:"1" })) }
  const proven: string[] = []
  function confirm(key: string, observed: boolean) {
    check(observed, "G12 control failed: " + key)
    proven.push(key)
  }
  confirm("positive-control", !validateRun(row,target,run).length)
  const first = run.observations[0]!
  const other = run.observations[1]!
  const rejects = (change: Partial<Execution>) => validateRun(row,target,{...run,...change}).length > 0
  confirm("empty-selection-rejected", rejects({observations:[]}) && rejects({observations:undefined}))
  confirm("skip-is-not-pass", rejects({observations:[first,{...other,state:"skipped"}]}))
  confirm("exit-checked", rejects({exitCode:101}) && rejects({signal:"SIGTERM"}))
  confirm("complete-set", rejects({observations:[first]}) && rejects({observations:[first,first,other]}))
  const bad: Partial<Execution>[] = [{observations:[{...first,expected:"2",actual:"2"},other]},{exitCode:101},{signal:"SIGTERM"},{problems:["incomplete"]},{observations:[]},
    {observations:[first]},{observations:[first,first,other]},{observations:[{...first,asserted:false},other]},
    {observations:[{...first,actual:"0"},other]},{observations:[first,{...other,actual:"2"}]}]
  for (const state of ["build-only","invalid","skipped","environment-blocked","failed","partial"] as const)
    bad.push({observations:[{...first,state},other]})
  for (const mutation of bad) check(validateRun(row,target,{...run,...mutation}).length,"G12 false pass")
  let identities = 0
  for (const mutation of [{level:"controlled"},{entry:"stub"},{target:{...target,platform:"windows"}},
    {target:{...target,candidate:"b".repeat(64)}},{target:{...target,environment:"locked"}}]) {
    let rejected=false
    try {validateRun(row,target,{...run,...mutation})} catch {rejected=true}
    check(rejected, "G12 wrong identity accepted")
    identities++
  }
  confirm("identity-checked", identities === 5)
  const report = permissionIssues({run:{problems:["exit 101"]},records:[{compatibility:"pass",correctness:"pass"}]})
  check(!report.valid && report.failed===0, "G12 invalid permission receipt accepted")
  const parsed = outcomes("running 4 tests\ntest a ... ignored, locked\ntest b ... ok\ntest c ... FAILED\ntest d ... ok")
  check(parsed.get("a")==="ignored" && parsed.get("b")==="ok" && parsed.get("c")==="FAILED","G12 result borrowed")
  const ok = "running 1 test\ntest a ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out"
  check(checkSummary(ok,1,0) && !checkSummary(ok,1,101) && !checkSummary("",0,0)
    && !checkSummary(ok.replace("1 test","2 tests").replace("0 ignored","1 ignored"),1,0), "G12 runner summary")
  const root = mkdtempSync(join(tmpdir(), "g12-"))
  try {
    const initial = record(root,"control",row,target,run)
    let refused = false
    try {record(root,"control",row,target,run)} catch {refused=true}
    confirm("immutable-archive", refused && hash(readFileSync(initial.bundle)) === initial.sha256)
  } finally {rmSync(root, {recursive:true, force:true})}
  check(proven.length === 7, "missing G12 controls")
  return proven
}

if (import.meta.main) {
  const file = {type:"string"} as const
  const {values} = parseArgs({options:{requirements:file,target:file,out:file}})
  const proven = checkG12()
  if (values.out || values.target || values.requirements) {
    check(values.requirements && values.target && values.out,"provide --requirements, --target and --out together")
    const catalog = JSON.parse(readFileSync(values.requirements,"utf8"))
    const target: Target = JSON.parse(readFileSync(values.target,"utf8"))
    const git = (...args:string[]) => execFileSync("git",args,{encoding:"utf8",cwd:import.meta.dir}).trim()
    const platform = process.platform === "darwin" ? "macos" : process.platform === "win32" ? "windows" : undefined
    check(target.platform === platform && target.candidate === null && git("rev-parse","HEAD")===target.revision
      && !git("status","--porcelain"),"G12 requires matching clean checkout and local platform")
    const matches = catalog.requirements.filter((r:Requirement)=>r.id==="AC-15.g12")
    check(catalog.schemaVersion===1 && matches.length===1,"expected one G12 obligation")
    const result = record(values.out,catalog.project,matches[0],target,{
      runId: randomUUID(), requirement:"AC-15.g12", target, entry:"g12", level:"static",
      exitCode:0, problems:[], observations:proven.map(id=>({id,state:"passed",expected:"true",actual:"true",asserted:true})),
    })
    console.log(JSON.stringify(result))
    if (result.reasons.length) process.exitCode=1
  } else console.log("G12 evidence controls passed (diagnostic only)")
}
