import { expect, test } from "bun:test"
import { createHash } from "node:crypto"
import { createRuntimePluginHost, projectable } from "../src/codepuppy-runtime-plugins"
import type { RuntimePluginPackage } from "@opencode/schema/codepuppy-runtime-plugins"

const directory = "/project/a"
const scopeKey = createHash("sha256").update(directory).digest("hex")
const item = { entry: { kind: "opencode-plugin", id: "runtime" }, enabled: true, tripped: false, hostCode: { materialization: "copy" as const, sourceKey: "npm:runtime", policyResources: ["runtime"], runtimeDigest: `sha256:${"0".repeat(64)}` as const, runtimeRoot: "/runtime", loadTarget: "/runtime/.entries/runtime" } }
const pkg: RuntimePluginPackage = { packageId: "local:runtime", scope: { scopeKey, projectPath: directory }, grants: ["host-code"], entries: [item] }

test("copy projection requires enabled consented project scope and never projects links", () => {
  expect(projectable(pkg, item, { directory, trusted: true })).toBe(true)
  expect(projectable(pkg, item, { directory: "/project/b", trusted: true })).toBe(false)
  expect(projectable(pkg, item, { directory, trusted: false })).toBe(false)
  expect(projectable(pkg, { ...item, tripped: true }, { directory, trusted: true })).toBe(false)
  expect(projectable(pkg, { ...item, hostCode: { materialization: "link", sourceKey: "/native.js", policyResources: [] } }, { directory, trusted: true })).toBe(false)
})

test("automation refuses before checkpoint and native npm specs never reach installation", async () => {
  const input = { snapshot: { packages: [pkg], projectTrust: [{ scopeKey, projectPath: directory, decision: "trusted" as const }] }, begin: async () => { throw Error("must not begin") }, settle: async () => {} }
  const automation = createRuntimePluginHost({ ...input, purpose: "automation" })
  expect(await automation.admit({ target: item.hostCode.loadTarget, directory })).toEqual({ kind: "refused", code: "automation" })
  const interactive = createRuntimePluginHost({ ...input, purpose: "interactive" })
  expect(await interactive.admit({ target: "npm:alias@runtime@1", directory })).toEqual({ kind: "refused", code: "managed-install-required" })
  expect(await interactive.admit({ target: item.hostCode.loadTarget, directory: "/project/b" })).toEqual({ kind: "refused", code: "project-untrusted" })
  expect(await interactive.admit({ target: item.hostCode.loadTarget, directory })).toMatchObject({ kind: "admitted", packageId: pkg.packageId })
})
