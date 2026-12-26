// The wiring of the native gates to what is outside this process: git and its history, the programs beside the gates, and folders on
// disk. What each gate decides is tested in memory, in gates.fast.test.ts.
import { expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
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
  const place = (at: { file: string; line: number }) => `${at.file}:${at.line}`
  const placed = <T extends { at: Array<{ file: string; line: number }> }>(items: T[]) =>
    items.map(item => {
      const byFile = new Map<string, number[]>()
      for (const at of item.at) byFile.set(at.file, [...(byFile.get(at.file) ?? []), at.line])
      return { ...item, at: [...byFile].map(([file, lines]) => `${file}:${[...new Set(lines)].join(",")}`) }
    })
  expect(summary.revision).toEqual(output.revision)
  expect(summary.consumer).toEqual({
    ...output.consumer,
    observed: placed(output.consumer.observed),
    unresolved: placed(output.consumer.unresolved),
    testOnly: placed(output.consumer.testOnly),
  })
  expect(summary.implementers).toEqual(output.implementers.map((item: { at: { file: string; line: number } }) => ({ ...item, at: place(item.at) })))
  expect(summary.composition).toEqual(placed(output.composition))
  expect(summary.fullQuery.slice(-2)).toEqual(["--workspace", join(repoRoot, "codepuppy-desktop")])
  expect(summary.definition.at).toEqual(place(output.definition.at))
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

  // CLI audit fixture: both directions conflict on sending.rs; --active-tasks is static-only; malformed & missing fail non-zero.
  const dir = mkdtempSync(join(tmpdir(), "impact-dispatch-"))
  try {
    const fixturePath = join(dir, "fixture.json")
    writeFileSync(fixturePath, JSON.stringify({
      active: [
        { task: "T15", writer: "message-identity", paths: ["codepuppy-desktop/apps/desktop/src/application/conversation/sending.rs"] },
        { task: "T16", writer: "policy-rest", paths: ["codepuppy-desktop/apps/desktop/src/application/conversation/sending.rs"] },
      ],
    }))
    for (const tid of ["T15", "T16"]) {
      const res = spawnSync(process.execPath, [script, "--task", tid, "--dispatch", fixturePath, "--compact"], { encoding: "utf8" })
      expect(res.status).toBe(0)
      expect(JSON.parse(res.stdout).shared_files.active_writers.status).toBe("conflict")
    }
    const staticOnly = spawnSync(process.execPath, [script, "--task", "T15", "--active-tasks", "T16", "--compact"], { encoding: "utf8" })
    expect(staticOnly.status).toBe(0)
    expect(JSON.parse(staticOnly.stdout).shared_files.active_writers.status).toBe("static-only")

    const badPath = join(dir, "bad.json")
    writeFileSync(badPath, "{not-json")
    const malformed = spawnSync(process.execPath, [script, "--task", "T15", "--dispatch", badPath, "--compact"], { encoding: "utf8" })
    expect(malformed.status).not.toBe(0)
    expect(JSON.parse(malformed.stderr).code).toBe("malformed-dispatch")

    const missing = spawnSync(process.execPath, [script, "--task", "T15", "--dispatch", join(dir, "missing.json"), "--compact"], { encoding: "utf8" })
    expect(missing.status).not.toBe(0)
    expect(JSON.parse(missing.stderr).code).toBe("missing-source")
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

test.if(hasRealWorkspace)("g5-methods: --compact reports every src/application file under 6000 chars with B4 scope reconciliation", () => {
  const script = join(repoRoot, "scripts/native-architecture/g5-methods.ts")
  const res = spawnSync(process.execPath, [script, "--compact"], { encoding: "utf8" })
  expect(res.status).toBe(0)
  expect(res.stdout.length).toBeLessThan(6000)
  const parsed = JSON.parse(res.stdout)
  expect(parsed.kind).toBe("report")
  expect(parsed.since).toBe("29fbb46e5b")
  expect(parsed.counts.totalFiles).toBeGreaterThanOrEqual(95)
  expect(parsed.counts.totalHints).toBeGreaterThanOrEqual(190)
  expect(parsed.counts.newHints).toBeGreaterThan(0)
  expect(parsed.counts.enforcedViolations).toBe(0)
  expect(parsed.counts.voidAnswers).toBe(0)
  expect(parsed.counts.movedFromEnforced).toBe(0)
  expect(parsed.scopes.registered).toBe(17)
  expect(parsed.scopes.design).toBe(15)
  expect(parsed.scopes.missingOwnerRow).toEqual([
    expect.stringContaining("Sites@"),
    expect.stringContaining("ToolRules@"),
  ])
  expect(parsed.scopes.missingScope).toEqual([])
  expect(parsed.topHints.length + parsed.omitted).toBe(parsed.counts.totalHints)
})
