import { writeLayerFile } from "../../../ext/host/main/layer-file"
import { afterEach, beforeEach, expect, test } from "bun:test"
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, renameSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join, resolve } from "node:path"
import { sha256Hex } from "@codepuppy/kernel"
import { publishTestBootstrap, unpublishTestBootstrap } from "../../test-component/codepuppy-bootstrap-fixture"
import { projectTrustIdentity, readProjectTrustEntry } from "../../../ext/host/main/project-trust-truth"
import { recordProjectTrustDecision } from "./project-trust-truth-write"
import { initializePackagesStore, closePackagesStore, packagesStore } from "./packages-store/service"
import { layoutPaths } from "../../../ext/host/main/user-data-layout"
import { relativeImportClosure } from "./process-fence-write-sites"
import { writeRuntimeSnapshot } from "./packages-store/snapshot"

let root: string
beforeEach(() => {
  root = realpathSync(mkdtempSync(join(tmpdir(), "project-trust-")))
  publishTestBootstrap({ globalRoot: layoutPaths(root).engine, userData: root, runtimeSnapshot: layoutPaths(root).runtimeSnapshot })
  initializePackagesStore(root, join(root, "engine-data"), () => {})
})
afterEach(async () => { await closePackagesStore(); unpublishTestBootstrap(); rmSync(root, { recursive: true, force: true }) })
const project = (name: string) => { const dir = join(root, name); mkdirSync(join(dir, ".codepuppy"), { recursive: true }); return projectTrustIdentity(dir)! }

// Integration: native consent's actual SQL writer and the sidecar's snapshot reader.
test("project decisions commit to the ledger and preserve other projects in the snapshot", async () => {
  const a = project("a"), b = project("b")
  expect(readProjectTrustEntry(a, () => {})).toBeUndefined()
  expect(await recordProjectTrustDecision(a, true, "2026-11-13T01:00:00.000Z", () => {})).toEqual({ ok: true })
  expect(await recordProjectTrustDecision(b, false, "2026-11-13T02:00:00.000Z", () => {})).toEqual({ ok: true })
  expect(readProjectTrustEntry(a)?.granted).toBe(true)
  expect(readProjectTrustEntry(b)?.granted).toBe(false)
  expect(packagesStore().read(db => db.prepare("SELECT scope_key,project_path,decision FROM project_trust WHERE project_path = ?").get(a.directory))).toEqual({ scope_key: sha256Hex(new TextEncoder().encode(a.directory)), project_path: a.directory, decision: "trusted" })
  expect(await recordProjectTrustDecision(a, false, "2026-11-13T03:00:00.000Z", () => {})).toEqual({ ok: true })
  expect(readProjectTrustEntry(a)?.granted).toBe(false)
  expect(readProjectTrustEntry(b)?.granted).toBe(false)
})

test("project files cannot grant consent and old prompt versions are omitted by the main projection", async () => {
  const a = project("a")
  writeFileSync(join(a.directory, ".codepuppy", "prefs.json"), JSON.stringify({ extensionsConsent: { version: 1, granted: true } }))
  expect(readProjectTrustEntry(a, () => {})).toBeUndefined()
  await recordProjectTrustDecision(a, true, "2026-11-13T01:00:00.000Z", () => {})
  await packagesStore().mutate("save-config", async () => {}, db => {
    db.prepare("UPDATE project_trust SET prompt_version = 0").run()
    return { value: undefined, afterCommit: [{ kind: "runtime-snapshot" }] }
  })
  expect(readProjectTrustEntry(a, () => {})).toBeUndefined()
  expect(JSON.parse(readFileSync(layoutPaths(root).runtimeSnapshot, "utf8")).projectTrust).toEqual([])
})

test("a project moved while consent is pending cannot receive that decision", async () => {
  const a = project("a")
  renameSync(a.directory, join(root, "moved"))
  mkdirSync(a.directory)
  expect((await recordProjectTrustDecision(a, true, "2026-11-13T01:00:00.000Z", () => {})).ok).toBe(false)
  expect(readProjectTrustEntry(a, () => {})).toBeUndefined()
})

test("an unavailable snapshot denies consent and neither the SQLite owner nor its writer enters ext", async () => {
  const a = project("a")
  await recordProjectTrustDecision(a, true, "2026-11-13T01:00:00.000Z", () => {})
  writeLayerFile(layoutPaths(root).runtimeSnapshot, "{broken")
  expect(readProjectTrustEntry(a, () => {})).toBeUndefined()
  packagesStore().read(db => writeRuntimeSnapshot(db, root, join(root, "engine-data")))
  expect(readProjectTrustEntry(a)?.granted).toBe(true)
  const repo = resolve(import.meta.dir, "../../../..")
  const closure = relativeImportClosure(join(repo, "packages/ext/src/plugin.ts")).map(file => file.slice(repo.length + 1))
  expect(closure).toContain("packages/ext/host/main/project-trust-truth.ts")
  expect(closure).not.toContain("packages/ui-mac/src/main/project-trust-truth-write.ts")
  expect(closure).not.toContain("packages/ui-mac/src/main/packages-store/index.ts")
})
