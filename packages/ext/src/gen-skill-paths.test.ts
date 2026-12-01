import { afterEach, beforeEach, expect, spyOn, test } from "bun:test"
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { injectSkillGenerationPaths, skillGenerationLiveDirs } from "./gen-skill-paths"
import { readRuntimeSnapshot, watchRuntimeSnapshot } from "../../ui-mac/src/shared/extension-runtime-snapshot-read"
import { writeFileAtomicSync } from "../../ui-mac/src/main/ext-atomic-fs"
import type { ExtensionRuntimeSnapshotV1 } from "../../ui-mac/src/shared/extension-runtime-snapshot"

let root: string
beforeEach(() => { root = mkdtempSync(join(tmpdir(), "snapshot-paths-")) })
afterEach(() => rmSync(root, { recursive: true, force: true }))
const snapshot = (revision: number, dirs: string[]): ExtensionRuntimeSnapshotV1 => ({ v: 1, revision, packages: [], projectTrust: [], enabledSkillDirs: dirs.map(dir => ({ scope: "global", dir })) })
const publish = (value: ExtensionRuntimeSnapshotV1) => writeFileAtomicSync(join(root, "runtime-snapshot.json"), JSON.stringify(value))

test("snapshot skill directories work with no legacy store or membership file", () => {
  const dirs = [join(root, "content", "b"), join(root, "content", "a")]
  dirs.forEach(dir => mkdirSync(dir, { recursive: true }))
  publish(snapshot(1, [...dirs, dirs[0]!]))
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
  for (const value of ["{broken", "null", JSON.stringify({ ...snapshot(1, []), v: 2 }), JSON.stringify({ ...snapshot(1, []), packages: [null] })]) {
    writeFileSync(join(root, "runtime-snapshot.json"), value)
    expect(readRuntimeSnapshot(root)).toBeUndefined()
    expect(skillGenerationLiveDirs(root)).toEqual([])
  }
  expect(injectSkillGenerationPaths({}, undefined)).toEqual([])
})

test("equal and older revisions cannot replace a newer package image", () => {
  publish(snapshot(5, ["/new"]))
  expect(skillGenerationLiveDirs(root)).toEqual(["/new"])
  publish(snapshot(5, ["/same-revision"]))
  expect(skillGenerationLiveDirs(root)).toEqual(["/new"])
  publish(snapshot(4, ["/older"]))
  expect(skillGenerationLiveDirs(root)).toEqual(["/new"])
  publish(snapshot(6, []))
  expect(skillGenerationLiveDirs(root)).toEqual([])
})

test("directory watcher survives atomic replacements and reports only higher revisions", async () => {
  publish(snapshot(1, ["/one"]))
  const changed = Promise.withResolvers<void>()
  let changes = 0
  const stop = watchRuntimeSnapshot(root, () => { changes++; changed.resolve() }, () => {})
  try {
    publish(snapshot(2, ["/two"]))
    await Promise.race([changed.promise, Bun.sleep(1000).then(() => { throw Error("Snapshot event was not delivered") })])
    expect(changes).toBe(1)
    expect(skillGenerationLiveDirs(root)).toEqual(["/two"])
    publish(snapshot(1, []))
    expect(readRuntimeSnapshot(root)?.revision).toBe(2)
  } finally { stop() }
})


// Module layer: close the read/subscription gap without depending on native event delivery.
test("snapshot watcher reconciles an atomic replacement made during subscription", async () => {
  publish(snapshot(1, ["/one"]))
  const fs = await import("node:fs")
  const watch = fs.watch
  const changed = Promise.withResolvers<void>()
  let changes = 0
  const subscribing = spyOn(fs, "watch").mockImplementation((...args: Parameters<typeof watch>) => {
    publish(snapshot(2, ["/two"]))
    return watch(args[0], args[1], () => {})
  })
  const stop = watchRuntimeSnapshot(root, () => { changes++; changed.resolve() }, () => {})
  subscribing.mockRestore()
  try {
    await Promise.race([changed.promise, Bun.sleep(1000).then(() => { throw Error("Subscription lost a committed revision") })])
    expect(changes).toBe(1)
    expect(skillGenerationLiveDirs(root)).toEqual(["/two"])
  } finally { stop() }
})
