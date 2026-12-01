import { afterEach, expect, test } from "bun:test"
import { mkdtempSync, mkdirSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { reifyRuntimeDependencies, runtimePluginPolicyNames } from "./codepuppy-npm-reify.js"

const roots: string[] = []
afterEach(() => roots.splice(0).forEach(root => rmSync(root, { recursive: true, force: true })))

// Integration: the actual opencode-skills-hub@0.0.5 distribution and registry metadata, not an invented npm archive.
test("reify uses the staging realpath and preserves the recorded npm integrity", async () => {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "runtime-npm-")))
  roots.push(root)
  const stage = join(root, "stage")
  mkdirSync(stage)
  symlinkSync(stage, join(root, "alias"))
  writeFileSync(join(stage, "package.json"), '{"private":true}')
  writeFileSync(join(stage, ".npmrc"), "ignore-scripts=false\n")
  const fixture = join(import.meta.dir, "../../ui-mac/test-fixtures/plugin-helper/opencode/npm")
  await reifyRuntimeDependencies({ dir: join(root, "alias"), add: ["file:" + join(fixture, "package.tgz")] })
  const lock = JSON.parse(readFileSync(join(stage, "package-lock.json"), "utf8"))
  const metadata = JSON.parse(readFileSync(join(fixture, "metadata.json"), "utf8"))
  expect(lock.packages["node_modules/opencode-skills-hub"].integrity).toBe(metadata.dist.integrity)
  expect(Object.keys(lock.packages).some(key => key.startsWith("../"))).toBe(false)
})

test("policy names preserve raw scoped aliases paths and hosted Git resources", async () => {
  expect(await runtimePluginPolicyNames("@scope/name@^1")).toEqual(["@scope/name@^1", "@scope/name"])
  expect(await runtimePluginPolicyNames("alias@npm:@scope/name@1.0.0")).toEqual(["alias@npm:@scope/name@1.0.0", "alias", "@scope/name"])
  expect(await runtimePluginPolicyNames("git+https://github.com/owner/plugin.git#" + "a".repeat(40))).toContain("plugin")
  expect(await runtimePluginPolicyNames("/project/@scope/plugin@v1")).toEqual(["/project/@scope/plugin@v1"])
})
