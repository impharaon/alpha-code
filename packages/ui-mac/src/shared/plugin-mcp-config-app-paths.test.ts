// `#1889` §4.4 item 4: the four app-owned path slots (bundledNode, bundledOfficePython, appResources, firstPartyCacheRoot)
// come only from this generation's bootstrap, and a referenced slot without a value fails closed before anything renders.
import { afterEach, expect, test } from "bun:test"
import { createHash } from "node:crypto"
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join } from "node:path"
import type { EntryV2, Text } from "@codepuppy/kernel"
import { testBootstrap, testLaunchers } from "../../test-component/codepuppy-bootstrap-fixture"
import { __resetForkBootstrapsForTests, generationBootstrap, recordForkBootstrap } from "../../../ext/host/main/fork-bootstrap"
import { officeRuntimePythonPath } from "../../../ext/host/shared/plugin-mcp-config"
import type { ExtensionRuntimeSnapshotV1 } from "../../../ext/host/shared/extension-runtime-snapshot"
import { PluginMcpBindingError, appPathBindings, bindPluginMcp, packageMcpDefinition, packageServerExtras, pluginMcpConfig } from "../../../ext/host/shared/plugin-mcp-config"
import { declaredFirstPartyBinding } from "../../../core/src/mcp/codepuppy-first-party-mcp"
import { CODEPUPPY_OFFICE_CONNECTORS, codepuppyOfficeInstallCommand } from "../../../ext/host/shared/office-advisories"
import { VIDEO_DECLARATION_ID, VIDEO_SERVICE_COMMAND } from "../../../ext/host/shared/video-service"
import { COMPUTER_USE_DECLARATION_ID, COMPUTER_USE_SERVICE_COMMAND, cuaDriverExecutable } from "../../../ext/host/shared/computer-use-service"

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

// DESIGN-v033-plugins-preview-office §4.8 / R11(#1775):每个随包第一方 MCP 经真实激活路径(bindPluginMcp,与
// main/package-mcp-activation.ts 同样把 provider 放在 description 之外)得到的条目,都与它的随包声明对得上 —— 环境里
// 没有插件变量,core 的 declaredFirstPartyBinding 因此成立。条目取自随包的预装种子,新增的随包 MCP 自动纳入。
test("every bundled first-party MCP in the preinstall seed binds to its declaration through the activation path", () => {
  const { root, resources, launchers, bootstrap } = generation()
  const stub = (member: string) => {
    mkdirSync(dirname(join(resources, member)), { recursive: true })
    writeFileSync(join(resources, member), member)
    return createHash("sha256").update(member).digest("hex")
  }
  const officeCode = { "office-mcp/server.py": stub("office-mcp/server.py") }
  const formats = {
    ...Object.fromEntries(CODEPUPPY_OFFICE_CONNECTORS.map((connector) => [connector.format, { command: codepuppyOfficeInstallCommand(connector.format), environment: {}, cwd: null, codeSha256: officeCode, tools: [] }])),
    [VIDEO_DECLARATION_ID]: { command: [...VIDEO_SERVICE_COMMAND], environment: {}, cwd: null, codeSha256: { "video-mcp/server.js": stub("video-mcp/server.js") }, tools: [] },
    [COMPUTER_USE_DECLARATION_ID]: {
      command: [...COMPUTER_USE_SERVICE_COMMAND], environment: {}, cwd: null, tools: [],
      codeSha256: Object.fromEntries(["cua-mcp/server.js", "cua-mcp/tools-schema.json", `cua-driver/${cuaDriverExecutable(process.platform === "win32" ? "win32" : "darwin")}`].map((member) => [member, stub(member)])),
    },
  }
  const manifestPath = join(resources, "office-mcp", "tools.json")
  writeFileSync(manifestPath, JSON.stringify({ formats }))
  const seed = JSON.parse(readFileSync(new URL("../../../ext/resources/catalog-v2/preinstall-seed.json", import.meta.url), "utf8")) as {
    packages: Array<{ manifest: { id: string; provider: string; entries: EntryV2[]; options?: Record<string, never> } }>
  }
  const bundled = seed.packages
    .filter((pkg) => pkg.manifest.provider === "bundled")
    .flatMap((pkg) => pkg.manifest.entries.filter((entry): entry is Extract<EntryV2, { kind: "mcp" }> => entry.kind === "mcp").map((entry) => ({ pkg, entry })))
  expect(bundled.map(({ entry }) => entry.sourceName).sort()).toEqual(["codepuppy-computer-use", "codepuppy-excel", "codepuppy-pdf", "codepuppy-powerpoint", "codepuppy-video", "codepuppy-word"])
  for (const { pkg, entry } of bundled) {
    const bound = bindPluginMcp({
      description: { entries: pkg.manifest.entries, options: pkg.manifest.options },
      provider: "bundled",
      entry,
      settings: { packageId: pkg.manifest.id, dataHome: join(root, "data"), values: {}, secretRefs: {}, versions: {}, mcpVersions: {} },
      pluginRoot: join(root, "pkg"),
      projectDir: join(root, "project"),
      bootstrap,
      resolveEnvironment: () => undefined,
      resolveOptionSecret: () => undefined,
      resolveSecret: () => undefined,
    } as Parameters<typeof bindPluginMcp>[0])
    expect({ server: entry.sourceName, environment: bound.type === "local" ? bound.environment : undefined }).toEqual({ server: entry.sourceName, environment: {} })
    expect({ server: entry.sourceName, bound: declaredFirstPartyBinding(entry.sourceName, bound, manifestPath, readFileSync, undefined, launchers) !== undefined }).toEqual({ server: entry.sourceName, bound: true })
  }
})

// §4.9 item 6: a native connector renders its binary's absolute path on both the snapshot and the main activation path,
// and a host without that executable fails by name before anything is spawned.
test("an executable command item renders this host's binary under the package root, or fails as dependency-missing", () => {
  const entry = stdio([[{ executable: "dbtool" }], ["--transport"], ["stdio"]], "dbtool")
  const executables = { dbtool: "bin/darwin-arm64/dbtool" }
  const binary = join("/pkg", "bin", "darwin-arm64", "dbtool")
  expect(packageMcpDefinition("/userData", runtimePackage({ executables }), entry, "dbtool", "/project", undefined)).toMatchObject({ type: "local", command: [binary, "--transport", "stdio"] })
  const bind = (table?: Record<string, string>) => bindPluginMcp({
    description: { entries: [entry] }, provider: "bundled", entry,
    settings: { packageId: "package:dbtool", dataHome: "/data", values: {}, secretRefs: {}, versions: {}, mcpVersions: {} },
    pluginRoot: "/pkg", executables: table, projectDir: "/project", bootstrap: undefined,
    resolveEnvironment: () => undefined, resolveOptionSecret: () => undefined, resolveSecret: () => undefined,
  } as Parameters<typeof bindPluginMcp>[0])
  expect(bind(executables)).toMatchObject({ type: "local", command: [binary, "--transport", "stdio"] })
  for (const render of [() => packageMcpDefinition("/userData", runtimePackage({}), entry, "dbtool", "/project", undefined), () => bind(undefined), () => bind({ other: "bin/other" })]) {
    let caught: unknown
    try { render() } catch (error) { caught = error }
    expect(caught).toBeInstanceOf(PluginMcpBindingError)
    expect(caught).toMatchObject({ code: "dependency-missing", field: "executable:dbtool" })
  }
  // An executable name is looked up as an own key only: "constructor" against an empty table is missing, not Object.
  expect(() => packageMcpDefinition("/userData", runtimePackage({ executables: {} }), stdio([[{ executable: "constructor" }]], "constructor"), "constructor", "/project", undefined)).toThrow(PluginMcpBindingError)
  // Without bindings the declaration only shows the placeholder.
  expect(pluginMcpConfig(entry)).toMatchObject({ command: ["${executable:dbtool}", "--transport", "stdio"] })
})
