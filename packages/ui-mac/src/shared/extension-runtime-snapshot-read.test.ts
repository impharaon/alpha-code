// DESIGN-desktop-sole-authority-and-ux §4.2.2 (#1994): one read, parse and validation per snapshot file identity, an index
// built once, bad packages isolated one by one. Module layer: real files, real watcher, no engine.
import { afterEach, beforeEach, expect, spyOn, test } from "bun:test"
import * as fs from "node:fs"
import { mkdtempSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { pluginText, sha256Hex, type EntryV2 } from "@codepuppy/kernel"
import { readRuntimeSnapshot, runtimeSnapshotCache, skillProjectionLeaf, watchRuntimeSnapshot } from "../../../ext/host/shared/extension-runtime-snapshot-read"
import type { ExtensionRuntimeSnapshotV1 } from "../../../ext/host/shared/extension-runtime-snapshot"
import { packageKey } from "../../../ext/host/shared/package-key"
import { writeFileAtomicSync } from "../../../ext/host/main/ext-atomic-fs"

type RuntimePackage = ExtensionRuntimeSnapshotV1["packages"][number]
let root: string
let logs: string[]
beforeEach(() => { root = mkdtempSync(join(tmpdir(), "snapshot-index-")); logs = [] })
afterEach(() => rmSync(root, { recursive: true, force: true }))

const invocation = { fork: false, userInvocable: true, implicitInvocation: true, allowedTools: [], deniedTools: [], arguments: [], argumentSyntax: "literal" as const, paths: [], preloadSkills: [] }
const skill = (name: string): EntryV2 => ({ id: "skill:" + name, kind: "skill", sourceName: name, sourcePath: "skills/" + name + "/SKILL.md", directory: "skills/" + name, instruction: pluginText(`Skill ${name}.`, "instruction"), invocation, display: {}, dependencies: [], mcpDependencies: [] })
function pkg(id: string, skills: string[], packageRoot = join("/packages", id)): RuntimePackage {
  return { packageId: id, provider: "claude-code", name: id, scope: "global", manifestDigest: `sha256:${"a".repeat(64)}`, packageRoot, pluginData: "/data", hostCode: false,
    entries: skills.map(name => ({ entry: skill(name), hostName: id + "-" + name, enabled: true, tripped: false })), secrets: [], options: {}, secretRefs: {}, grants: [] }
}
const dirsOf = (pkg: RuntimePackage) => pkg.entries.map(item => ({ scope: "global" as const, dir: join(root, "engine-skills", skillProjectionLeaf(pkg, item.entry.id)) }))
function publish(revision: number, packages: unknown[], extraDirs: ExtensionRuntimeSnapshotV1["enabledSkillDirs"] = []) {
  const dirs = packages.flatMap(value => { try { return dirsOf(value as RuntimePackage) } catch { return [] } })
  writeFileAtomicSync(join(root, "runtime-snapshot.json"), JSON.stringify({ v: 1, revision, projectTrust: [], packages, enabledSkillDirs: [...dirs, ...extraDirs] }))
}
const index = () => runtimeSnapshotCache().get(root)
const quietly = () => runtimeSnapshotCache().subscribe(root, () => {}, line => logs.push(line))

test("16 packages with 160 skills and one broken package: the broken one is skipped, every other one is usable", () => {
  const stop = quietly()
  try {
    const healthy = Array.from({ length: 16 }, (_, n) => pkg("p" + n, Array.from({ length: 10 }, (_, k) => "s" + k)))
    publish(1, [...healthy.slice(0, 8), { ...pkg("broken", ["x"]), entries: [{ entry: { kind: "skill", id: "nope" }, enabled: true, tripped: false }] }, ...healthy.slice(8)])
    const current = index()!
    expect(current.packagesList.map(item => item.packageId)).toEqual(healthy.map(item => item.packageId))
    expect(current.allSkills).toHaveLength(160)
    expect(current.diagnostics).toEqual([{ code: "package_invalid", packageId: "broken" }])
    expect(current.allowSet.keys).toHaveLength(16 * 11)
    expect(current.liveSkillDirs).toHaveLength(160)
    expect(readRuntimeSnapshot(root)!.packages).toHaveLength(16)
    expect(current.skillByPath.get(join("/packages/p3/skills/s4/SKILL.md"))?.entry.id).toBe("skill:s4")
    expect(logs).toEqual(['[runtime-snapshot] {"code":"package_invalid","packageId":"broken"}'])
  } finally { stop() }
})

test("one file identity is read, parsed and validated once; every reader gets the same index", () => {
  publish(3, [pkg("a", ["one", "two"])])
  const first = index()!
  const parse = spyOn(JSON, "parse")
  try {
    for (let n = 0; n < 100; n++) expect(index()).toBe(first)
    expect(readRuntimeSnapshot(root)).toBe(readRuntimeSnapshot(root))
    expect(parse).not.toHaveBeenCalled()
    publish(4, [pkg("a", ["one"])])
    expect(index()!.revision).toBe(4)
    expect(index()).toBe(index())
    expect(parse).toHaveBeenCalledTimes(1)
  } finally { parse.mockRestore() }
})

test("two bundled copies of the module (one per Location) share one parse", async () => {
  publish(1, [pkg("a", ["one"])])
  const specifier = "../../../ext/host/shared/extension-runtime-snapshot-read.ts?copy=1"
  const copy = (await import(specifier)) as typeof import("../../../ext/host/shared/extension-runtime-snapshot-read")
  // A real second evaluation (the bundle per Location), not the same module object.
  expect(copy.runtimeSnapshotCache).not.toBe(runtimeSnapshotCache)
  const first = copy.runtimeSnapshotCache().get(root)!
  const parse = spyOn(JSON, "parse")
  try {
    expect(index()).toBe(first)
    expect(readRuntimeSnapshot(root)).toBe(copy.readRuntimeSnapshot(root))
    expect(parse).not.toHaveBeenCalled()
  } finally { parse.mockRestore() }
})

test("a malformed file withdraws the snapshot's authority; isolated packages lend nothing to live directories", () => {
  const stop = quietly()
  try {
    publish(1, [pkg("a", ["one"])])
    expect(index()?.allowSet.keys).toContain("bundle--" + skillProjectionLeaf(pkg("a", []), "x").split("/")[0])
    writeFileSync(join(root, "runtime-snapshot.json"), "{broken")
    expect(index()).toBeUndefined()
    expect(readRuntimeSnapshot(root)).toBeUndefined()
    // Same package key twice, and one package naming a skill file twice: every claimant is isolated, its rows ignored.
    const twin = pkg("a", ["two"])
    const doubled = pkg("b", ["one", "two"])
    doubled.entries[1]!.entry = { ...doubled.entries[1]!.entry, sourcePath: "skills/one/SKILL.md", directory: "skills/one" } as typeof doubled.entries[number]["entry"]
    publish(2, [pkg("a", ["one"]), twin, doubled, pkg("d", ["ok"])], [{ scope: "global", dir: join(root, "engine-skills", "not-a-package", "x") }])
    const current = index()!
    expect(current.packagesList.map(item => item.packageId)).toEqual(["d"])
    expect(current.liveSkillDirs).toEqual(dirsOf(pkg("d", ["ok"])).map(item => item.dir))
    expect(current.diagnostics).toEqual([{ code: "duplicate_identity", packageId: "a" }, { code: "duplicate_identity", packageId: "a" }, { code: "duplicate_identity", packageId: "b" }])
    expect(readRuntimeSnapshot(root)!.enabledSkillDirs).toEqual(dirsOf(pkg("d", ["ok"])))
  } finally { stop() }
})

test("one linked source installed in two scopes shares its files without isolating either package", () => {
  const stop = quietly()
  try {
    const global = pkg("linked", ["one"], "/source")
    const project: RuntimePackage = { ...pkg("linked", ["one"], "/source"), scope: { scopeKey: "k".repeat(64), projectPath: "/work" } }
    publish(1, [global, project])
    const current = index()!
    expect(current.diagnostics).toEqual([])
    expect(current.packagesList).toHaveLength(2)
    expect(current.allSkills).toHaveLength(2)
    // The path lookup keeps the first claimant in snapshot order (the former linear lookup's answer).
    expect(current.skillByPath.get("/source/skills/one/SKILL.md")?.packageKey).toBe(current.allSkills[0]!.packageKey)
    expect(current.liveSkillDirs).toHaveLength(2)
  } finally { stop() }
})

test("a notice with unchanged file identity reads once; an older revision keeps it pending without re-parsing", () => {
  publish(5, [pkg("a", ["one"])])
  expect(index()!.revision).toBe(5)
  const parse = spyOn(JSON, "parse")
  try {
    runtimeSnapshotCache().notify(root, 6)
    expect(parse).toHaveBeenCalledTimes(1)
    for (let n = 0; n < 10; n++) expect(index()!.revision).toBe(5)
    runtimeSnapshotCache().notify(root, 6)
    expect(parse).toHaveBeenCalledTimes(1)
    publish(6, [pkg("a", ["two"])])
    expect(index()!.revision).toBe(6)
    expect(parse).toHaveBeenCalledTimes(2)
    // A lower or equal revision never replaces the accepted one.
    publish(4, [])
    expect(index()!.revision).toBe(6)
  } finally { parse.mockRestore() }
})

test("all consumers share one directory watcher; it closes with the last subscriber", async () => {
  publish(1, [])
  const watch = spyOn(fs, "watch")
  const changed = Promise.withResolvers<void>()
  let heard = 0
  try {
    const stops = Array.from({ length: 4 }, () => watchRuntimeSnapshot(root, () => { if (++heard === 4) changed.resolve() }, line => logs.push(line)))
    expect(watch).toHaveBeenCalledTimes(1)
    const watcher = watch.mock.results[0]!.value as fs.FSWatcher
    const close = spyOn(watcher, "close")
    publish(2, [])
    await Promise.race([changed.promise, Bun.sleep(30_000).then(() => { throw Error("Snapshot change was not delivered") })])
    expect(heard).toBe(4)
    stops.slice(0, 3).forEach(stop => stop())
    expect(close).not.toHaveBeenCalled()
    stops[3]!()
    expect(close).toHaveBeenCalledTimes(1)
  } finally { watch.mockRestore() }
})

test("the shared projection leaf is the main writer's naming rule", () => {
  const value = pkg("a", ["one"])
  expect(skillProjectionLeaf(value, "skill:one")).toBe(join(sha256Hex(new TextEncoder().encode("global\n\na")).slice(0, 32), sha256Hex(new TextEncoder().encode("skill:one")).slice(0, 32)))
})

test("a file still being replaced while read decides nothing; the next read takes it", () => {
  publish(1, [pkg("a", ["one"])])
  expect(index()!.revision).toBe(1)
  publish(2, [pkg("a", ["two"])])
  const real = fs.statSync
  let calls = 0
  // The first stat names the new file; every later one reports another version, as if main kept publishing during the read.
  const stat = spyOn(fs, "statSync").mockImplementation(((path: fs.PathLike) => {
    const value = real(path, { bigint: true })
    return { dev: value.dev, ino: value.ino, size: value.size, mtimeNs: value.mtimeNs + BigInt(calls++) }
  }) as unknown as typeof fs.statSync)
  try {
    expect(index()?.revision).toBe(1)
  } finally { stat.mockRestore() }
  expect(calls).toBe(7)
  expect(index()!.revision).toBe(2)
})

async function until(check: () => boolean, what: string) {
  for (let n = 0; n < 3000 && !check(); n++) await Bun.sleep(10)
  if (!check()) throw new Error(`${what} was not delivered`)
}

// #1994 R1: a subscriber that held an accepted revision hears its withdrawal, once, and the next accepted revision. Red
// before R1: delivery returned early with no index, so consumers kept the authority they had cached.
test("#1994 R1 subscribers hear a withdrawal once, then the next accepted revision", async () => {
  publish(1, [pkg("a", ["one"])])
  const heard: (number | "withdrawn")[] = []
  const stop = runtimeSnapshotCache().subscribe(root, (value) => heard.push(value?.revision ?? "withdrawn"), line => logs.push(line))
  try {
    expect(index()!.revision).toBe(1)
    writeFileSync(join(root, "runtime-snapshot.json"), "{broken")
    await until(() => heard.length === 1, "The withdrawal")
    expect(heard).toEqual(["withdrawn"])
    expect(index()).toBeUndefined()
    // Still nothing accepted: no second notice.
    writeFileSync(join(root, "runtime-snapshot.json"), "{still broken")
    await Bun.sleep(100)
    expect(heard).toEqual(["withdrawn"])
    publish(2, [pkg("a", ["two"])])
    await until(() => heard.length === 2, "The restored revision")
    expect(heard).toEqual(["withdrawn", 2])
    expect(index()!.revision).toBe(2)
  } finally { stop() }
})

// #1994 R1: the same revision with other content is a publication violation, not an accepted snapshot. Red before R1: the
// first version stayed accepted and its subscribers heard nothing.
test("#1994 R1 the same revision with other content withdraws the snapshot; the accepted bytes or a newer revision restore it", async () => {
  publish(3, [pkg("a", ["one"])])
  const heard: (number | "withdrawn")[] = []
  const stop = runtimeSnapshotCache().subscribe(root, (value) => heard.push(value?.revision ?? "withdrawn"), line => logs.push(line))
  try {
    expect(index()!.revision).toBe(3)
    publish(3, [pkg("b", ["one"])])
    await until(() => heard.length === 1, "The withdrawal")
    expect(heard).toEqual(["withdrawn"])
    expect(index()).toBeUndefined()
    expect(logs.some(line => line.includes('"snapshot_invalid"'))).toBe(true)
    // The accepted bytes again: accepted, and heard.
    publish(3, [pkg("a", ["one"])])
    await until(() => heard.length === 2, "The restored revision")
    expect(heard).toEqual(["withdrawn", 3])
    expect(index()!.packagesList.map(item => item.packageId)).toEqual(["a"])
    // A strictly lower revision keeps the accepted one, and nobody is told anything.
    publish(2, [])
    await Bun.sleep(100)
    expect(index()!.revision).toBe(3)
    expect(index()!.packagesList.map(item => item.packageId)).toEqual(["a"])
    expect(heard).toEqual(["withdrawn", 3])
    publish(4, [pkg("c", ["one"])])
    await until(() => heard.length === 3, "The newer revision")
    expect(heard).toEqual(["withdrawn", 3, 4])
  } finally { stop() }
})

test("reads the published lists of the shared samples as the native desktop does (T08)", () => {
  const samples = JSON.parse(fs.readFileSync(join(import.meta.dir, "../../../../docs/verification/2026-12-23-t08-shared-package-parity/corpus/published.json"), "utf8"))
  for (const { scope, scopeKey, packageId, key } of samples.keys) expect(packageKey(scope, scopeKey, packageId)).toBe(key)
  for (const { path, scopeKey } of samples.projects) expect(sha256Hex(new TextEncoder().encode(path))).toBe(scopeKey)
  for (const { entryId, leaf } of samples.leaves) expect(skillProjectionLeaf({ scope: "global", packageId: "p" }, entryId).split("/")[1]).toBe(leaf)
  expect(samples.lists).toHaveLength(22)
  for (const { name, list, text, read, fails } of samples.lists) {
    rmSync(root, { recursive: true, force: true })
    root = mkdtempSync(join(tmpdir(), "snapshot-index-"))
    logs = []
    const stop = quietly()
    try {
      writeFileAtomicSync(join(root, "runtime-snapshot.json"), text ?? JSON.stringify(list))
      const current = index()
      if (fails) {
        expect([name, current, logs]).toEqual([name, undefined, [`[runtime-snapshot] {"code":"${fails}"}`]])
        continue
      }
      expect([name, [...current!.packageByKey.keys()]]).toEqual([name, read.packages])
      expect([name, current!.diagnostics]).toEqual([name, read.refused])
      expect([name, current!.liveSkillDirs]).toEqual([name, read.skills.map((leaf: string) => "/engine/skills/" + leaf)])
    } finally { stop() }
  }
})
