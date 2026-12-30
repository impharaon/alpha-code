import { expect, test } from "bun:test"
import { mkdtempSync, readFileSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { checkG12 } from "./g12"
import { record, hash, type Execution } from "../native-package/evidence/journal"
import { outcomes, permissionIssues } from "../native-package/evidence/runner"

test("G12 false passes and control", () => { checkG12() })
test("G12 suites and reruns preserve each file and bind its bytes", () => {
  const root = mkdtempSync(join(tmpdir(), "g12-"))
  try {
    const target = {platform:"macos",candidate:"b".repeat(64),environment:"lit",inputs:"test1",revision:"abcdef1"}
    const save = (entry: string, runId = "one") => {
      const row = {id:entry,entry,level:"candidate",platforms:["macos"],checks:["observed"],expectations:{observed:"once"}}
      const run: Execution = {runId, target, requirement:entry, entry, level:"candidate", exitCode:0, problems:[],
        observations:[{id:"observed",expected:"once",actual:"once",asserted:true,state:"passed"}]}
      return record(root,"sample",row,target,run)
    }
    const one = save("recovery")
    const two = save("installs")
    expect(save("recovery","two").bundle).not.toBe(one.bundle)
    expect(one.bundle).not.toBe(two.bundle)
    expect(()=>save("recovery")).toThrow()
    expect(()=>save("../bad")).toThrow()
    const raw = readFileSync(one.bundle)
    expect(hash(raw)).toEqual(one.sha256)
    const receipt = JSON.parse(raw.toString())
    expect(receipt.stage).toBe("diagnostic")
    expect(receipt.evidence[0].observations[0].artifactSha256).toEqual(hash(readFileSync(join(one.bundle,"../observations.json"))))
  } finally {rmSync(root,{recursive:true,force:true})}
})
test("G12 a missing result cannot borrow another case, a duplicate stays ambiguous", () => {
  const result = outcomes("running 3 tests\ntest first ... trace\ntest second ... ok\ntest last ... FAILED")
  expect(result.get("first")).toEqual("incomplete")
  expect(result.get("second")).toEqual("ok")
  expect(()=>outcomes("running 2 tests\ntest duplicate ... ok\ntest duplicate ... FAILED")).toThrow()
  expect(permissionIssues({run:{problems:[]},records:[{compatibility:"pass",correctness:"unverified"}]}).incomplete).toBe(1)
})

import { assessLog } from "../native-package/evidence/diagnose"
test("G12 services require their own results and the outer exit", () => {
  const ok = "running 2 tests\ntest a ... ok\ntest b ... ok\ntest result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out"
  expect(assessLog(ok, ["a","b"], 0).invalid).toBeFalse()
  expect(assessLog(ok, ["a","b"], 101).invalid).toBeTrue()
  expect(assessLog(ok.replace("a ... ok","a ... ignored"), ["a","b"], 0).invalid).toBeTrue()
  expect(assessLog(ok, ["absent","b"], 0).invalid).toBeTrue()
  expect(()=>assessLog(ok,[],0)).toThrow()
})
