// `#1889` §4.4 item 4: the four app-owned path slots (bundledNode, bundledOfficePython, appResources, firstPartyCacheRoot)
// come only from this generation's bootstrap, and a referenced slot without a value fails closed before anything renders.
import { afterEach, expect, test } from "bun:test"
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import type { EntryV2, Text } from "@codepuppy/kernel"
import { testBootstrap, testLaunchers } from "../../test-component/codepuppy-bootstrap-fixture"
import { __resetForkBootstrapsForTests, generationBootstrap, recordForkBootstrap } from "../main/fork-bootstrap"
import { officeRuntimePythonPath } from "../main/ext-mcp-policy"
import type { ExtensionRuntimeSnapshotV1 } from "./extension-runtime-snapshot"
import { PluginMcpBindingError, appPathBindings, packageMcpDefinition, packageServerExtras, pluginMcpConfig } from "./plugin-mcp-config"

type RuntimePackage = ExtensionRuntimeSnapshotV1["packages"][number]
type StdioEntry = Extract<EntryV2, { kind: "mcp"; transport: "stdio" }>

const roots: string[] = []
afterEach(() => {
  __resetForkBootstrapsForTests()
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true })
})

function generation() {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "app-path-bindings-")))
  roots.push(root)
  const resources = join(root, "Resources")
  mkdirSync(join(resources, "office-mcp"), { recursive: true })
  writeFileSync(join(resources, "office-mcp", "tools.json"), "{}")
  // The bootstrap may name the manifest through a link; the slots carry the real resources root, as core's first-party anchor does.
  symlinkSync(resources, join(root, "resources-link"))
  const launchers = { ...testLaunchers(root), firstPartyCacheRoots: { video: join(root, "cache", "video"), office: join(root, "cache", "office") } }
  const bootstrap = testBootstrap({ globalRoot: join(root, "env", "dev"), officeMcpManifest: join(root, "resources-link", "office-mcp", "tools.json"), launchers })
  return { root, resources, launchers, bootstrap }
}
const stdio = (command: Text[], sourceName = "fixture"): StdioEntry =>
  ({ id: "mcp:" + sourceName, sourcePath: ".mcp.json", sourceName, kind: "mcp", transport: "stdio", command, environment: {} }) as unknown as StdioEntry
const runtimePackage = (overrides: Partial<RuntimePackage>): RuntimePackage =>
  ({ packageId: "package:fixture", provider: "bundled", name: "fixture", scope: "global", manifestDigest: "sha256:" + "0".repeat(64), packageRoot: "/pkg", pluginData: "/plugin-data", hostCode: false,
    entries: [], secrets: [], options: {}, secretRefs: {}, grants: [], ...overrides }) as RuntimePackage
const noValues = { pluginRoot: "/pkg", projectDir: "/project", pluginData: "/plugin-data", resolveOption: () => undefined, resolveEnvironment: () => undefined, resolveSecret: () => undefined }

test("app path slots come from the generation's bootstrap; resources and cache roots reach only bundled packages", () => {
  const { resources, launchers, bootstrap } = generation()
  const python = officeRuntimePythonPath(resources, process.platform)
  expect(appPathBindings("bundled", "codepuppy-video", bootstrap)).toEqual({ bundledNode: launchers.node, bundledOfficePython: python, appResources: resources, firstPartyCacheRoot: launchers.firstPartyCacheRoots.video })
  expect(appPathBindings("bundled", "office", bootstrap).firstPartyCacheRoot).toBe(launchers.firstPartyCacheRoots.office)
  expect(appPathBindings("bundled", "no-cache-entry", bootstrap).firstPartyCacheRoot).toBeUndefined()
  expect(appPathBindings("claude-code", "codepuppy-video", bootstrap)).toEqual({ bundledNode: launchers.node, bundledOfficePython: python, appResources: undefined, firstPartyCacheRoot: undefined })
  expect(appPathBindings("bundled", "codepuppy-video", undefined)).toEqual({ bundledNode: undefined, bundledOfficePython: undefined, appResources: undefined, firstPartyCacheRoot: undefined })
})

test("main reads the bootstrap it recorded for that purpose's fork; nothing recorded means no app path", () => {
  const { launchers, bootstrap } = generation()
  expect(generationBootstrap()).toBeUndefined()
  expect(appPathBindings("bundled", "codepuppy-video").bundledNode).toBeUndefined()
  recordForkBootstrap(bootstrap)
  expect(appPathBindings("bundled", "codepuppy-video").bundledNode).toBe(launchers.node)
  expect(generationBootstrap("automation")).toBeUndefined()
})

test("a referenced app path without a value fails closed as dependency-missing, never as a placeholder", () => {
  const caught = (render: () => unknown) => { try { render(); return undefined } catch (error) { return error } }
  for (const [binding, text] of [
    ["bundledNode", [{ binding: "bundledNode" }]],
    ["appResources", ["--root=", { binding: "appResources" }]],
    ["firstPartyCacheRoot", [{ environment: { name: "CACHE", default: [{ binding: "firstPartyCacheRoot" }] } }]],
  ] as const) {
    const error = caught(() => pluginMcpConfig(stdio([text as Text]), noValues))
    expect(error).toBeInstanceOf(PluginMcpBindingError)
    expect(error).toMatchObject({ code: "dependency-missing", field: binding })
  }
  // Control: the same text renders once the slot has its value.
  expect(pluginMcpConfig(stdio([[{ binding: "bundledNode" }]]), { ...noValues, bundledNode: "/app/node" })).toMatchObject({ type: "local", command: ["/app/node"] })
})

test("a global bundled connector renders the generation's app paths, follows the session workspace and keeps video off code mode", () => {
  const { resources, launchers, bootstrap } = generation()
  const pkg = runtimePackage({ provider: "bundled", scope: "global" })
  const entry = stdio([[{ binding: "bundledNode" }], [{ binding: "appResources" }, "/video-mcp/server.mjs"], ["--cache"], [{ binding: "firstPartyCacheRoot" }], ["--workspace"], [{ binding: "projectDir" }]], "codepuppy-video")
  expect(packageMcpDefinition("/userData", pkg, entry, "codepuppy-video", "/userData", bootstrap)).toMatchObject({
    type: "local",
    command: [launchers.node, resources + "/video-mcp/server.mjs", "--cache", launchers.firstPartyCacheRoots.video, "--workspace", "{workspace}"],
  })
  expect(packageServerExtras(pkg, entry)).toEqual({ codemode: false })
  expect(packageServerExtras(runtimePackage({ provider: "claude-code" }), entry)).toEqual({})
  // A project-scoped package keeps its project directory.
  expect(packageMcpDefinition("/userData", runtimePackage({ provider: "bundled", scope: { scopeKey: "k", projectPath: "/project" } }), stdio([[{ binding: "projectDir" }]]), "fixture", "/project", bootstrap)).toMatchObject({ type: "local", command: ["/project"] })
  // A third-party package names the same slots and gets no app resources: it fails closed.
  expect(() => packageMcpDefinition("/userData", runtimePackage({ provider: "claude-code" }), entry, "codepuppy-video", "/userData", bootstrap)).toThrow("dependency-missing: appResources")
  // No generation bootstrap: no Node either.
  expect(() => packageMcpDefinition("/userData", pkg, entry, "codepuppy-video", "/userData", undefined)).toThrow("dependency-missing: bundledNode")
})
