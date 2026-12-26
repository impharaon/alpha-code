// The wiring of the native gates to what is outside this process: git and its history, the programs beside the gates, and folders on
// disk. What each gate decides is tested in memory, in gates.fast.test.ts.
import { expect, test } from "bun:test"
import { execFileSync, spawnSync } from "node:child_process"
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import lock from "./baseline/source.lock.json"
import { collectHostViolations } from "./g5-host"
import { readPriorEnforcedMethods } from "./g5-methods"
import { HOST_SOURCES } from "./g5-host.cases"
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

test.if(hasRealWorkspace)("impact: --task T15 --compact parses snapshot once with bounded spawns within 40 lines and 6000 chars, and unknown/stale fail non-zero", () => {
  const script = join(repoRoot, "scripts/native-architecture/impact.ts")
  const probeDir = mkdtempSync(join(tmpdir(), "impact-task-probe-"))
  let stdout = ""
  try {
    const statsFile = join(probeDir, "stats.json")
    const spawnLog = join(probeDir, "spawns.log")
    const binDir = join(probeDir, "bin")
    mkdirSync(binDir)
    for (const tool of ["git", "cargo"]) {
      const real = spawnSync("which", [tool], { encoding: "utf8" }).stdout.trim()
      if (!real) continue
      const shim = join(binDir, tool)
      writeFileSync(shim, `#!/bin/sh\necho "${tool}" >> ${JSON.stringify(spawnLog)}\nexec ${JSON.stringify(real)} "$@"\n`)
      chmodSync(shim, 0o755)
    }
    const preload = join(probeDir, "preload.ts")
    writeFileSync(preload, [
      `import { writeFileSync } from "node:fs"`,
      `const stats = { jsonParses: 0, snapshotParses: 0, bunFileReads: 0 }`,
      `const origParse = JSON.parse`,
      `JSON.parse = function (text: unknown, ...rest: unknown[]) {`,
      `  stats.jsonParses += 1`,
      `  const s = typeof text === "string" ? text : String(text)`,
      `  if (s.includes('"cohesionPhases"') || s.includes('"planSha256"')) stats.snapshotParses += 1`,
      `  return (origParse as (...a: unknown[]) => unknown).call(this, text, ...rest)`,
      `}`,
      `const origBunFile = Bun.file;`,
      `(Bun as { file: unknown }).file = function (...args: unknown[]) {`,
      `  const f = (origBunFile as (...a: unknown[]) => { json: () => Promise<unknown> }).apply(this, args)`,
      `  const origJson = f.json.bind(f)`,
      `  f.json = async () => {`,
      `    stats.bunFileReads += 1; stats.jsonParses += 1`,
      `    const val = await origJson()`,
      `    if (val && typeof val === "object" && ("tables" in val || "planSha256" in val)) stats.snapshotParses += 1`,
      `    return val`,
      `  }`,
      `  return f`,
      `}`,
      `process.on("exit", () => writeFileSync(${JSON.stringify(statsFile)}, JSON.stringify(stats)))`,
    ].join("\n"))
    const ok = spawnSync(process.execPath, ["--preload", preload, script, "--task", "T15", "--compact"], {
      encoding: "utf8",
      env: { ...process.env, PATH: `${binDir}:${process.env.PATH ?? ""}` },
    })
    expect(ok.status).toBe(0)
    stdout = ok.stdout
    const stats = JSON.parse(readFileSync(statsFile, "utf8")) as { jsonParses: number; snapshotParses: number; bunFileReads: number }
    const spawns = existsSync(spawnLog) ? readFileSync(spawnLog, "utf8").trim().split("\n").filter(Boolean) : []
    expect(stats.snapshotParses).toBeGreaterThan(0)
    expect(stats.snapshotParses).toBeLessThanOrEqual(3)
    expect(stats.jsonParses).toBeLessThanOrEqual(15)
    expect(stats.bunFileReads).toBeLessThanOrEqual(10)
    expect(spawns.length).toBeLessThanOrEqual(4)
  } finally {
    rmSync(probeDir, { recursive: true, force: true })
  }
  const lines = stdout.trimEnd().split("\n")
  expect(lines.length).toBeLessThanOrEqual(40)
  expect(stdout.length).toBeLessThanOrEqual(6000)
  const parsed = JSON.parse(stdout)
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

test.if(hasRealWorkspace)("g5-methods: --compact reports all files under 6000 chars, fails on bad workspace, counts own comments only, and catches committed moves", () => {
  const script = join(repoRoot, "scripts/native-architecture/g5-methods.ts")
  const res = spawnSync(process.execPath, [script, "--compact"], { encoding: "utf8" })
  expect(res.status).toBe(0)
  expect(res.stdout.length).toBeLessThan(6000)
  const parsed = JSON.parse(res.stdout)
  expect(parsed.kind).toBe("report")
  expect(parsed.since).toBe("29fbb46e5b")
  expect(parsed.counts.totalFiles).toBeGreaterThan(0)
  expect(parsed.counts.enforcedViolations).toBe(0)
  expect(parsed.counts.voidAnswers).toBe(0)
  expect(parsed.counts.movedFromEnforced).toBe(0)
  expect(parsed.scopes.registered).toBe(17)
  expect(parsed.scopes.design).toBe(17)
  expect(parsed.scopes.missingOwnerRow).toEqual([])
  expect(parsed.scopes.missingScope).toEqual([])
  expect(parsed.topHints.length + parsed.omitted).toBe(parsed.counts.totalHints)

  // D: `shell.rs::chat_is_there` must NOT count edits to the next method's (`write_arrangement`) doc comments.
  const full = spawnSync(process.execPath, [script], { encoding: "utf8" })
  expect(full.status).toBe(0)
  const fullJson = JSON.parse(full.stdout)
  expect(fullJson.hints.find((h: { file: string; method: string }) => h.file === "shell.rs" && h.method === "chat_is_there")?.changes).toBe(0)

  // B: nonexistent workspace exits non-zero loudly.
  const badWs = spawnSync(process.execPath, [script, "--workspace", join(tmpdir(), "missing-ws-g5-" + Date.now()), "--compact"], { encoding: "utf8" })
  expect(badWs.status).not.toBe(0)
  expect(badWs.stderr).toContain("missing Cargo workspace")

  // C: real git repo end-to-end — a method added to enforced `startup.rs` AFTER baseline and moved to unlisted `drafts.rs` in a later COMMIT is still caught by name.
  const gitDir = mkdtempSync(join(tmpdir(), "g5-committed-move-"))
  try {
    const git = (...args: string[]) => execFileSync("git", args, { cwd: gitDir, encoding: "utf8", env: { ...process.env, GIT_AUTHOR_NAME: "t", GIT_AUTHOR_EMAIL: "t@t", GIT_COMMITTER_NAME: "t", GIT_COMMITTER_EMAIL: "t@t" } }).trim()
    git("init", "-q")
    const appBase = join(gitDir, "codepuppy-desktop/apps/desktop/src/application")
    mkdirSync(appBase, { recursive: true })
    for (const [f, c] of Object.entries(HOST_SOURCES)) writeFileSync(join(appBase, f), c)
    writeFileSync(join(appBase, "startup.rs"), "use super::*;\n")
    git("add", ".")
    git("commit", "-q", "-m", "base")
    const baseSha = git("rev-parse", "HEAD")

    writeFileSync(join(appBase, "startup.rs"), "use super::*;\nimpl HostCore {\n    fn post_base_fn(&mut self) { self.cloud.ask(1); self.drafts.revision += 1; }\n}\n")
    git("add", ".")
    git("commit", "-q", "-m", "add post_base_fn in enforced startup.rs")

    writeFileSync(join(appBase, "startup.rs"), "use super::*;\n")
    writeFileSync(join(appBase, "drafts.rs"), HOST_SOURCES["drafts.rs"] + "\nimpl HostCore {\n    fn post_base_fn(&mut self) { self.cloud.ask(1); }\n}\n")
    git("add", ".")
    git("commit", "-q", "-m", "move post_base_fn out to unlisted drafts.rs")

    const prior = readPriorEnforcedMethods(gitDir, "codepuppy-desktop", baseSha, ["startup.rs"])
    expect(prior.get("post_base_fn")).toBe("startup.rs")
    const files = new Map(Object.entries(HOST_SOURCES).map(([f, c]) => ["apps/desktop/src/application/" + f, c]))
    files.set("apps/desktop/src/application/startup.rs", readFileSync(join(appBase, "startup.rs"), "utf8"))
    files.set("apps/desktop/src/application/drafts.rs", readFileSync(join(appBase, "drafts.rs"), "utf8"))
    const violations: string[] = []
    collectHostViolations(files, { name: "codepuppy-desktop", dir: "apps/desktop" }, (r, _c, l, m) => violations.push(`${r} ${l}: ${m}`), {
      lookedThrough: ["startup.rs"],
      priorEnforced: prior,
    })
    expect(violations).toContainEqual(expect.stringContaining("post_base_fn moved from enforced startup.rs into unlisted drafts.rs"))
    expect(readFileSync(join(repoRoot, "scripts/native-architecture/check.ts"), "utf8")).toContain("readPriorEnforcedMethods")
  } finally {
    rmSync(gitDir, { recursive: true, force: true })
  }
})
