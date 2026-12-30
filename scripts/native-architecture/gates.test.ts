// The wiring of the native gates to what is outside this process: git and its history, the programs beside the gates, and folders on
// disk. What each gate decides is tested in memory, in gates.fast.test.ts.
import { expect, test } from "bun:test"
import { execFileSync, spawnSync } from "node:child_process"
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join } from "node:path"
import architecture from "./baseline/architecture.json"
import catalog from "./baseline/contracts.json"
import moduleStandards from "./baseline/module-standards.json"
import lock from "./baseline/source.lock.json"
import { collectHostViolations } from "./g5-host"
import { readPriorEnforcedMethods } from "./g5-methods"
import { HOST_SOURCES } from "./g5-host.cases"
import { checkG5, checkManifests, checkPolicy, readWorkspaceSources } from "./rules"
// G11 reads this checkout and asks scripts/adr.py, T08 replays the engine's reader over a folder, a candidate is unpacked and started,
// a program that is no Node is asked which one it is, and a small package goes through the steps of a release.
import "./g11-checkout.cases"
import "./t08-reader.cases"
import "../native-package/detached.cases"
import "../native-package/inputs.cases"
import "../native-package/node-runtime.cases"
import "../native-package/notices.cases"
import "../native-package/place.cases"
import "../native-package/verify-on-screen.cases"
import "../native-package/verify-upgrade.cases"
import "../native-release/release.cases"
import "../native-sdk-probe/live/packaged.cases"

const repoRoot = join(import.meta.dir, "../..")
const realWorkspaceRoot = join(repoRoot, architecture.workspace)
const hasRealWorkspace = existsSync(join(realWorkspaceRoot, "Cargo.toml"))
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

// AC-15, in the order it lists them: what is added to one file of the desktop, and what is then said: where it is and whose it is to do.
const needs = (dependency: string) => (text: string) => text.replace(/^\[dependencies\].*$/m, head => head + "\n" + dependency)
const adds = (...lines: string[]) => (text: string) => [text, ...lines, ""].join("\n")
/** `isRule` is one about who decides: those have a check of their own, by far the longest. */
const boundaries: Array<{ name: string; file: string; change: (text: string) => string; says: string | RegExp; isRule?: true }> = [
  { name: "a page reads a file itself", file: "features/settings/src/lib.rs", change: adds("fn peek(path: &str) -> bool {", "    std::fs::read(path).is_ok()", "}"),
    says: "G4 R5 features/settings/src/lib.rs: direct std::fs IO is restricted to adapter crates" },
  { name: "a domain reads a file itself", file: "crates/codepuppy-models/src/lib.rs", change: adds("fn peek(path: &str) -> bool {", "    std::fs::read(path).is_ok()", "}"),
    says: "G4 R5 crates/codepuppy-models/src/lib.rs: direct std::fs IO is restricted to adapter crates" },
  { name: "a domain is another one on macOS", file: "crates/codepuppy-session/src/lib.rs", change: adds('#[cfg(target_os = "macos")]', "fn only_here() {}"),
    says: "G4 E5 crates/codepuppy-session/src/lib.rs: OS-conditional compilation belongs exclusively to codepuppy-platform" },
  { name: "a page takes in the network client of the upstream", file: "features/models/Cargo.toml", change: needs('opencode-servers = "1"'),
    says: "G4 D2 features/models/Cargo.toml dependencies.opencode-servers: feature-models -> opencode-servers" },
  { name: "the interface says the name of the upstream", file: "crates/codepuppy-ui/src/lib.rs", change: adds('pub const WELCOME: &str = "Welcome to OpenCode";'),
    says: 'G2 E4 crates/codepuppy-ui/src/lib.rs: forbidden upstream brand or billing literal "Welcome to OpenCode"' },
  { name: "a contract shows a secret", file: "crates/codepuppy-contracts/src/lib.rs", change: adds("pub struct SignedIn {", "    pub access_token: String,", "}"),
    says: "G3 E3 crates/codepuppy-contracts/src/lib.rs: secret field `access_token` must wrap raw secret data in Redacted<T>" },
  { name: "a contract takes anything", file: "crates/codepuppy-contracts/src/lib.rs", change: adds("pub struct Anything {", "    pub payload: serde_json::Value,", "}"),
    says: "G3 R1 crates/codepuppy-contracts/src/lib.rs: codepuppy-contracts forbids untyped serde_json::Value payloads" },
  { name: "a domain ends the application", file: "crates/codepuppy-session/src/lib.rs", change: adds("fn first(all: &[u8]) -> u8 {", "    *all.first().unwrap()", "}"),
    says: "G4 R5 crates/codepuppy-session/src/lib.rs: .unwrap() is forbidden in non-adapter production code" },
  { name: "a domain leans on the interface", file: "crates/codepuppy-models/Cargo.toml", change: needs("codepuppy-ui = { workspace = true }"),
    says: "G4 crates/codepuppy-models/Cargo.toml dependencies.codepuppy-ui: codepuppy-models -> codepuppy-ui" },
  { name: "the application judges beside the domain", file: "apps/desktop/src/application/mod.rs", isRule: true,
    change: adds("fn verdict() -> codepuppy_contracts::models::PreflightBlockReason {", "    codepuppy_contracts::models::PreflightBlockReason::NotReady", "}"),
    says: /G5 apps\/desktop\/src\/application\/mod\.rs:\d+: the application makes the verdict PreflightBlockReason::NotReady itself; codepuppy-models decides it/ },
  { name: "a preference goes into a second file", file: "features/settings/src/lib.rs", change: adds('pub const LOOK: &str = "state/ui/look.json";'),
    says: 'G1 features/settings/src/lib.rs: use codepuppy-storage layout instead of hardcoded path "state/ui/look.json"' },
  { name: "a kept file is named by another than its owner", file: "crates/codepuppy-workspace/src/lib.rs", change: adds('const KEPT: &str = "state/file-commits.json";'),
    says: 'G1 crates/codepuppy-workspace/src/lib.rs: use codepuppy-storage layout instead of hardcoded path "state/file-commits.json"' },
  { name: "a kept file has a second writer", file: "crates/codepuppy-storage/src/again.rs",
    change: adds("use codepuppy_contracts::layout::LayoutKey;", "pub fn keep(layout: &ResolvedDataLayout) {", '    write_durable(&layout.path(LayoutKey::State).join("drafts.json"));', "}"),
    says: "G1 nativeOnly drafts (state/drafts.json, writer message-projection) expected 1 storage writer, found 2: crates/codepuppy-storage/src/again.rs, crates/codepuppy-storage/src/kept.rs" },
  { name: "the preferences have a second writer beside their store", file: "crates/codepuppy-storage/src/again.rs",
    change: adds("use codepuppy_contracts::layout::LayoutKey;", "pub fn keep(layout: &ResolvedDataLayout) {", "    write_durable(layout.path(LayoutKey::Settings));", "}"),
    says: "G1 settings (settings.json, writer settings-merge) expected 1 storage writer, found 2: crates/codepuppy-storage/src/again.rs, crates/codepuppy-storage/src/settings_store.rs" },
]

test.if(hasRealWorkspace)("G1–G5: each boundary that is broken in the desktop on disk is refused with its place and its owner, and once it is put back the same check passes", () => {
  const rules = checkPolicy(architecture, catalog.contracts)
  const priorEnforced = readPriorEnforcedMethods(repoRoot, architecture.workspace)
  const workspace = mkdtempSync(join(tmpdir(), "boundaries-"))
  // The two checks of `check.ts`, on what lies there at that moment.
  const boundary = () => checkManifests(readWorkspaceSources(workspace), rules, { requireCompleteWorkspace: true })
  const rule = () => checkG5(readWorkspaceSources(workspace), rules, moduleStandards, { priorEnforced })
  try {
    for (const [file, text] of readWorkspaceSources(realWorkspaceRoot)) {
      mkdirSync(dirname(join(workspace, file)), { recursive: true })
      writeFileSync(join(workspace, file), text)
    }
    expect(boundary).not.toThrow()
    for (const { name, file, change, says, isRule } of boundaries) {
      const check = isRule ? rule : boundary
      const path = join(workspace, file)
      const was = existsSync(path) ? readFileSync(path, "utf8") : undefined
      writeFileSync(path, change(was ?? ""))
      expect(check, name).toThrow(says)
      if (was === undefined) rmSync(path)
      else writeFileSync(path, was)
      expect(check, name + ", put back").not.toThrow()
    }
  } finally {
    rmSync(workspace, { recursive: true })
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

  // D: `runtimes.rs::runtimes_effect` must NOT count edits to the next method's (`follow_runtimes`) doc comments.
  const full = spawnSync(process.execPath, [script], { encoding: "utf8" })
  expect(full.status).toBe(0)
  const fullJson = JSON.parse(full.stdout)
  expect(fullJson.hints.find((h: { file: string; method: string }) => h.file === "runtimes.rs" && h.method === "runtimes_effect")?.changes).toBe(0)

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
    // `startup.rs` covers what lies below it, and git is asked for that as well.
    mkdirSync(join(appBase, "startup"))
    writeFileSync(join(appBase, "startup/steps.rs"), "use super::*;\nimpl HostCore {\n    fn step_fn(&mut self) { self.cloud.ask(1); self.drafts.revision += 1; }\n}\n")
    git("add", ".")
    git("commit", "-q", "-m", "add post_base_fn in enforced startup.rs")

    writeFileSync(join(appBase, "startup.rs"), "use super::*;\n")
    writeFileSync(join(appBase, "drafts.rs"), HOST_SOURCES["drafts.rs"] + "\nimpl HostCore {\n    fn post_base_fn(&mut self) { self.cloud.ask(1); }\n    fn step_fn(&mut self) { self.cloud.ask(1); }\n}\n")
    writeFileSync(join(appBase, "startup/steps.rs"), "use super::*;\n")
    git("add", ".")
    git("commit", "-q", "-m", "move post_base_fn out to unlisted drafts.rs")

    const prior = readPriorEnforcedMethods(gitDir, "codepuppy-desktop", baseSha, ["startup.rs"])
    expect(prior.get("post_base_fn")).toBe("startup.rs")
    expect(prior.get("step_fn")).toBe("startup/steps.rs")
    const files = new Map(Object.entries(HOST_SOURCES).map(([f, c]) => ["apps/desktop/src/application/" + f, c]))
    files.set("apps/desktop/src/application/startup.rs", readFileSync(join(appBase, "startup.rs"), "utf8"))
    files.set("apps/desktop/src/application/drafts.rs", readFileSync(join(appBase, "drafts.rs"), "utf8"))
    const violations: string[] = []
    collectHostViolations(files, { name: "codepuppy-desktop", dir: "apps/desktop" }, (r, _c, l, m) => violations.push(`${r} ${l}: ${m}`), {
      lookedThrough: ["startup.rs"],
      priorEnforced: prior,
    })
    expect(violations).toContainEqual(expect.stringContaining("post_base_fn moved from enforced startup.rs into unlisted drafts.rs"))
    expect(violations).toContainEqual(expect.stringContaining("step_fn moved from enforced startup/steps.rs into unlisted drafts.rs"))
    expect(readFileSync(join(repoRoot, "scripts/native-architecture/check.ts"), "utf8")).toContain("readPriorEnforcedMethods")
  } finally {
    rmSync(gitDir, { recursive: true, force: true })
  }
})
