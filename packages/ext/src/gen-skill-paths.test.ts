import { afterEach, beforeEach, expect, spyOn, test } from "bun:test"
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { pluginText, type EntryV2 } from "@codepuppy/kernel"
import { injectSkillGenerationPaths, skillGenerationLiveDirs } from "./gen-skill-paths"
import { readRuntimeSnapshot, skillProjectionLeaf, watchRuntimeSnapshot } from "../../ui-mac/src/shared/extension-runtime-snapshot-read"
import { writeFileAtomicSync } from "../../ui-mac/src/main/ext-atomic-fs"
import type { ExtensionRuntimeSnapshotV1 } from "../../ui-mac/src/shared/extension-runtime-snapshot"

let root: string
beforeEach(() => { root = mkdtempSync(join(tmpdir(), "snapshot-paths-")) })
afterEach(() => rmSync(root, { recursive: true, force: true }))
const invocation = { fork: false, userInvocable: true, implicitInvocation: true, allowedTools: [], deniedTools: [], arguments: [], argumentSyntax: "literal" as const, paths: [], preloadSkills: [] }
const skill = (name: string): EntryV2 => ({ id: "skill:" + name, kind: "skill", sourceName: name, sourcePath: "skills/" + name + "/SKILL.md", directory: "skills/" + name, instruction: pluginText(`Skill ${name}.`, "instruction"), invocation, display: {}, dependencies: [], mcpDependencies: [] })
/** A live directory is the projection of a validated, enabled package skill (DESIGN-desktop-sole-authority-and-ux §4.2.2). */
const dir = (name: string) => join(root, "engine-skills", skillProjectionLeaf({ scope: "global", packageId: "p" }, "skill:" + name))
const snapshot = (revision: number, names: string[]): ExtensionRuntimeSnapshotV1 => ({ v: 1, revision, projectTrust: [], enabledSkillDirs: names.map(name => ({ scope: "global", dir: dir(name) })),
  packages: names.length ? [{ packageId: "p", provider: "claude-code", name: "p", scope: "global", manifestDigest: `sha256:${"a".repeat(64)}`, packageRoot: "/packages/p", pluginData: "/data", hostCode: false,
    entries: [...new Set(names)].map(name => ({ entry: skill(name), hostName: "p-" + name, enabled: true, tripped: false })), secrets: [], options: {}, secretRefs: {}, grants: [] }] : [] })
const publish = (value: ExtensionRuntimeSnapshotV1) => writeFileAtomicSync(join(root, "runtime-snapshot.json"), JSON.stringify(value))

test("snapshot skill directories work with no legacy store or membership file", () => {
  const dirs = [dir("b"), dir("a")]
  dirs.forEach(dir => mkdirSync(dir, { recursive: true }))
  publish(snapshot(1, ["b", "a", "b"]))
  expect(skillGenerationLiveDirs(root)).toEqual(dirs.toSorted())
  expect(existsSync(join(root, "ext-store"))).toBe(false)
  expect(existsSync(join(root, "skills-enabled.json"))).toBe(false)
  const cfg = { skills: { paths: ["/user/skills"] } }
  expect(injectSkillGenerationPaths(cfg, root)).toEqual(dirs.toSorted())
  expect(cfg.skills.paths).toEqual(["/user/skills", ...dirs.toSorted()])
  expect(injectSkillGenerationPaths(cfg, root)).toEqual([])
})

test("missing and malformed snapshots expose no provable enabled directories", () => {
  expect(skillGenerationLiveDirs(root)).toEqual([])
  for (const value of ["{broken", "null", JSON.stringify({ ...snapshot(1, []), v: 2 }), JSON.stringify({ ...snapshot(1, []), packages: null })]) {
    writeFileSync(join(root, "runtime-snapshot.json"), value)
    expect(readRuntimeSnapshot(root)).toBeUndefined()
    expect(skillGenerationLiveDirs(root)).toEqual([])
  }
  expect(injectSkillGenerationPaths({}, undefined)).toEqual([])
})

test("a directory row with no validated live package behind it is not a live directory", () => {
  // A broken package is skipped on its own (§4.2.2): its rows prove nothing, while the healthy package keeps working.
  const healthy = snapshot(1, ["a"])
  publish({ ...healthy, packages: [null as never, ...healthy.packages], enabledSkillDirs: [...healthy.enabledSkillDirs, { scope: "global", dir: join(root, "elsewhere") }] })
  expect(readRuntimeSnapshot(root)?.packages.map(pkg => pkg.packageId)).toEqual(["p"])
  expect(skillGenerationLiveDirs(root)).toEqual([dir("a")])
  const disabled = snapshot(2, ["a"])
  publish({ ...disabled, packages: disabled.packages.map(pkg => ({ ...pkg, entries: pkg.entries.map(item => ({ ...item, enabled: false })) })) })
  expect(skillGenerationLiveDirs(root)).toEqual([])
})

test("an older revision cannot replace a newer package image; the same revision with other content withdraws it", () => {
  publish(snapshot(5, ["new"]))
  expect(skillGenerationLiveDirs(root)).toEqual([dir("new")])
  // #1994 R1: a conflicting publication of the accepted revision is a publication violation; neither image is trusted
  // until the accepted bytes, or a newer revision, are published.
  publish(snapshot(5, ["same-revision"]))
  expect(skillGenerationLiveDirs(root)).toEqual([])
  publish(snapshot(5, ["new"]))
  expect(skillGenerationLiveDirs(root)).toEqual([dir("new")])
  publish(snapshot(4, ["older"]))
  expect(skillGenerationLiveDirs(root)).toEqual([dir("new")])
  publish(snapshot(6, []))
  expect(skillGenerationLiveDirs(root)).toEqual([])
})

test("directory watcher survives atomic replacements and reports only higher revisions", async () => {
  publish(snapshot(1, ["one"]))
  const changed = Promise.withResolvers<void>()
  let changes = 0
  const stop = watchRuntimeSnapshot(root, () => { changes++; changed.resolve() }, () => {})
  try {
    publish(snapshot(2, ["two"]))
    await Promise.race([changed.promise, Bun.sleep(1000).then(() => { throw Error("Snapshot event was not delivered") })])
    expect(changes).toBe(1)
    expect(skillGenerationLiveDirs(root)).toEqual([dir("two")])
    publish(snapshot(1, []))
    expect(readRuntimeSnapshot(root)?.revision).toBe(2)
  } finally { stop() }
})


// Module layer: close the read/subscription gap without depending on native event delivery.
test("snapshot watcher reconciles an atomic replacement made during subscription", async () => {
  publish(snapshot(1, ["one"]))
  const fs = await import("node:fs")
  const watch = fs.watch
  const changed = Promise.withResolvers<void>()
  let changes = 0
  const subscribing = spyOn(fs, "watch").mockImplementation((...args: Parameters<typeof watch>) => {
    publish(snapshot(2, ["two"]))
    return watch(args[0], args[1], () => {})
  })
  const stop = watchRuntimeSnapshot(root, () => { changes++; changed.resolve() }, () => {})
  subscribing.mockRestore()
  try {
    await Promise.race([changed.promise, Bun.sleep(1000).then(() => { throw Error("Subscription lost a committed revision") })])
    expect(changes).toBe(1)
    expect(skillGenerationLiveDirs(root)).toEqual([dir("two")])
  } finally { stop() }
})
