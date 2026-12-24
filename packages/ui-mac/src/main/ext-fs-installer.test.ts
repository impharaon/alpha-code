import { afterEach, beforeEach, expect, test } from "bun:test"
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { fixtureRoot } from "../../../ext/test-fixtures/plugin-helper/fixture"
import { packageStoreFixture } from "../../test-component/package-store-fixture"
import { cloneSkillGitToTmp, importSkillFolder, readBuiltinSkill } from "./ext-fs-installer"
import { installedPackages } from "./packages-store/queries"

let directory = ""
let ledger: ReturnType<typeof packageStoreFixture>
beforeEach(() => { directory = mkdtempSync(join(tmpdir(), "folder-install-")); ledger = packageStoreFixture(directory) })
afterEach(async () => { await ledger.close(); rmSync(directory, { recursive: true, force: true }) })

test.each(["../secrets", "skills/../../x", "plugins/x", "skills/a/b", "notskills/x"])("bundled preview refuses unsafe asset key %p", key => {
  expect(readBuiltinSkill(key)).toEqual({ ok: false, reason: "invalid asset key" })
  expect(installedPackages()).toEqual([])
})

test("a missing bundled preview reports the absence without installing a placeholder", () => {
  expect(readBuiltinSkill("skills/missing-fixture-skill").ok).toBe(false)
  expect(installedPackages()).toEqual([])
})

test("folder import installs the pinned skill through the canonical package transaction", async () => {
  // Recorded official plugin fixture, pinned in plugin-helper/claude/provenance.json.
  const result = await importSkillFolder(join(fixtureRoot, "plugins/frontend-design"))
  expect(result.ok).toBe(true)
  const installed = installedPackages()[0]!
  expect(installed.manifest.entries.some(entry => entry.kind === "skill")).toBe(true)
  expect(readFileSync(ledger.paths.runtimeSnapshot, "utf8")).toContain("frontend-design")
  expect(existsSync(join(ledger.paths.engine, "installs.json"))).toBe(false)
  expect(ledger.store.read(db => db.prepare("SELECT op,state FROM tx_log").all())).toEqual([{ op: "install", state: "done" }])
})

test("folder import reports a missing project without creating a global installation", async () => {
  expect((await importSkillFolder(join(fixtureRoot, "plugins/frontend-design"), { scope: "project", projectDir: join(directory, "missing") })).ok).toBe(false)
  expect(installedPackages()).toEqual([])
})

test.each(["http://example.com/repo.git", "file:///tmp/repo", "ssh://example.com/repo.git"])("Git capture refuses non-HTTPS input %p before cloning", async url => {
  expect((await cloneSkillGitToTmp(url)).ok).toBe(false)
  expect(installedPackages()).toEqual([])
})
