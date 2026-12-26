// The wiring of the native gates to what is outside this process: git and its history, the programs beside the gates, and folders on
// disk. What each gate decides is tested in memory, in gates.fast.test.ts.
import { expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import { existsSync } from "node:fs"
import { join } from "node:path"
import lock from "./baseline/source.lock.json"
// G11 reads this checkout and asks scripts/adr.py, T08 replays the engine's reader over a folder, a candidate is unpacked and started,
// and a program that is no Node is asked which one it is.
import "./g11-checkout.cases"
import "./t08-reader.cases"
import "../native-package/detached.cases"
import "../native-package/inputs.cases"
import "../native-package/node-runtime.cases"
import "../native-package/place.cases"
import "../native-package/verify-upgrade.cases"

const repoRoot = join(import.meta.dir, "../..")
const hasRealWorkspace = existsSync(join(repoRoot, "codepuppy-desktop/Cargo.toml"))
const SETTINGS_PORT = "codepuppy-settings::Ports::commit_document"

test.if(hasRealWorkspace)("impact: the CLI answers the minimal settings port query with derived, non-empty output", () => {
  const run = spawnSync(process.execPath, [join(repoRoot, "scripts/native-architecture/impact.ts"), "--port", SETTINGS_PORT], { encoding: "utf8" })
  expect(run.status).toBe(0)
  const output = JSON.parse(run.stdout)
  expect(output.symbol).toBe(SETTINGS_PORT)
  expect(output.revision.snapshot).toBe(lock.commit)
  expect(output.tests.length).toBeGreaterThan(0)
  const short = spawnSync(process.execPath, [join(repoRoot, "scripts/native-architecture/impact.ts"), "--port", SETTINGS_PORT, "--compact", "--workspace", join(repoRoot, "codepuppy-desktop")], { encoding: "utf8" })
  expect(short.status).toBe(0)
  const summary = JSON.parse(short.stdout)
  expect(summary.revision).toEqual(output.revision)
  expect(summary.consumer).toEqual(output.consumer)
  expect(summary.implementers).toEqual(output.implementers)
  expect(summary.composition).toEqual(output.composition)
  expect(summary.fullQuery.slice(-2)).toEqual(["--workspace", join(repoRoot, "codepuppy-desktop")])
  expect(summary.definition.at).toEqual(output.definition.at)
  expect(summary.contracts).toEqual(output.contracts.map((c: { name: string }) => c.name))
  expect(summary.difference).toEqual(output.difference)
  const directExpected = [...new Set(
    output.tests
      .filter((t: { kind: string; reasons: string[] }) => t.kind === "unit" || t.reasons.some(r => !r.includes("(via ")))
      .map((t: { command: string }) => t.command),
  )].sort()
  const directExpanded = (summary.tests.direct as string[]).flatMap(cmd => {
    const m = /^cargo test -p (\S+)(.*)$/.exec(cmd)!
    const pkg = m[1]!
    const out: string[] = []
    if (m[2]!.includes(" --lib")) out.push(`cargo test -p ${pkg} --lib`)
    for (const hit of m[2]!.matchAll(/ --test (\S+)/g)) out.push(`cargo test -p ${pkg} --test ${hit[1]}`)
    return out
  }).sort()
  expect(directExpanded).toEqual(directExpected)
  const totalUnique = new Set(output.tests.map((t: { command: string }) => t.command)).size
  expect(directExpanded.length + summary.tests.viaHelper).toBe(totalUnique)
  expect(short.stdout.trimEnd().split("\n").length).toBeLessThanOrEqual(40)
  expect(short.stdout.length).toBeLessThanOrEqual(6000)
  expect(short.stdout.length).toBeLessThan(run.stdout.length)
})

test.if(hasRealWorkspace)("impact: --task T15 --compact runs under 3s within 40 lines and 6000 chars, and unknown/stale fail non-zero", () => {
  const script = join(repoRoot, "scripts/native-architecture/impact.ts")
  const t0 = performance.now()
  const ok = spawnSync(process.execPath, [script, "--task", "T15", "--compact"], { encoding: "utf8" })
  const elapsedMs = performance.now() - t0
  expect(ok.status).toBe(0)
  expect(elapsedMs).toBeLessThan(3000)
  const lines = ok.stdout.trimEnd().split("\n")
  expect(lines.length).toBeLessThanOrEqual(40)
  expect(ok.stdout.length).toBeLessThanOrEqual(6000)
  const parsed = JSON.parse(ok.stdout)
  expect(parsed.task.id).toBe("T15")
  expect(parsed.prerequisites.start).toEqual(["T05"])
  expect(parsed.prerequisites.joint_test).toEqual(["T11", "T14"])
  expect(parsed.shared_files.active_writers.status).toBe("not-checked")

  const unknown = spawnSync(process.execPath, [script, "--task", "T99", "--compact"], { encoding: "utf8" })
  expect(unknown.status).not.toBe(0)
  expect(JSON.parse(unknown.stderr).code).toBe("unknown-task")

  const stale = spawnSync(process.execPath, [script, "--task", "T15", "--expect-snapshot", "0".repeat(40), "--compact"], { encoding: "utf8" })
  expect(stale.status).not.toBe(0)
  expect(JSON.parse(stale.stderr).code).toBe("stale-source")
})
