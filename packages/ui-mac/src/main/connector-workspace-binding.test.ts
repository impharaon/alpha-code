import { configureMainEngineStorage } from "../../test-component/codepuppy-bootstrap-fixture"
import { layoutPaths } from "../../../ext/host/main/user-data-layout"
import { writeLayerFile } from "../../../ext/host/main/layer-file"
import { afterEach, beforeEach, expect, test } from "bun:test"
import * as fs from "node:fs"
import * as os from "node:os"
import * as path from "node:path"
import { readMcpLeafStrict } from "./ext-config"
import { bindConnectorWorkspace } from "./connector-workspace-binding"
import type { ReloadRequestInput } from "./reload-coordinator"

const keys = ["OPENCODE_CONFIG_DIR", "CODEPUPPY_OPENCODE_HOME", "CODEPUPPY_GLOBAL_DIR"] as const
let previous: Record<string, string | undefined> = {}
let root = ""
beforeEach(() => {
  root = fs.mkdtempSync(path.join(os.tmpdir(), "connector-workspace-"))
  previous = Object.fromEntries(keys.map((key) => [key, process.env[key]]))
  process.env.OPENCODE_CONFIG_DIR = path.join(root, "xdg")
  process.env.CODEPUPPY_OPENCODE_HOME = path.join(root, "home")
  configureMainEngineStorage(root, path.join(root, "engine-config"))
})
afterEach(() => {
  for (const key of keys) {
    if (previous[key] === undefined) delete process.env[key]
    else process.env[key] = previous[key]
  }
  fs.rmSync(root, { recursive: true, force: true })
})

// User-authored native config; installer code must never mutate this file.
function writeUserMcp(name: string, leaf: Record<string, unknown>) {
  const file = layoutPaths(root).config
  const document = fs.existsSync(file) ? JSON.parse(fs.readFileSync(file, "utf8")) : { mcp: { servers: {} } }
  document.mcp.servers[name] = leaf
  writeLayerFile(file, JSON.stringify(document))
  return { ok: true }
}

// Integration layer: the real config writer and strict leaf reader on an isolated global root.
test("R8 chosen folder replaces an explicit connector cwd through the existing writer and reloads", () => {
  const original = { type: "local", command: ["uvx", "git-mcp", "--repository", "."], environment: { GIT_MODE: "read" }, cwd: path.join(root, "missing-repository") }
  expect(writeUserMcp("git-tools", original).ok).toBe(true)
  const reloads: ReloadRequestInput[] = []
  const folder = path.join(root, "chosen")
  expect(bindConnectorWorkspace({ identity: { directory: path.join(root, "project"), server: "git-tools" }, folder }, (request) => reloads.push(request))).toEqual({ kind: "cwd" })
  expect(readMcpLeafStrict("git-tools")).toEqual({ ok: true, value: { ...original, cwd: folder } })
  expect(reloads).toEqual([{ origin: "connector-workspace", scope: "global", items: [{ id: "mcp:git-tools", scope: "global" }], reason: "connector git-tools working directory changed" }])
})

test("R8 a declaration without an explicit cwd follows the chosen Location and writes nothing", () => {
  const templated = { type: "local", command: ["uvx", "files-mcp", "{workspace}"] }
  expect(writeUserMcp("files", templated).ok).toBe(true)
  expect(writeUserMcp("workspace-cwd", { ...templated, cwd: "{workspace}" }).ok).toBe(true)
  const reloads: ReloadRequestInput[] = []
  for (const server of ["files", "workspace-cwd", "absent"])
    expect(bindConnectorWorkspace({ identity: { directory: path.join(root, "project"), server }, folder: path.join(root, "chosen") }, (request) => reloads.push(request))).toEqual({ kind: "location" })
  expect(readMcpLeafStrict("files")).toEqual({ ok: true, value: templated })
  expect(reloads).toEqual([])
})

const writeProject = (mcp: Record<string, unknown>) => {
  const file = path.join(root, "project", ".codepuppy", "codepuppy.jsonc")
  fs.mkdirSync(path.dirname(file), { recursive: true })
  fs.writeFileSync(file, JSON.stringify({ mcp: { servers: mcp } }, null, 2))
  return file
}

test("R8 a project definition's explicit cwd is replaced in that project's own config", () => {
  const original = { type: "local", command: ["uvx", "git-mcp"], environment: { GIT_MODE: "read" }, cwd: path.join(root, "missing-repository") }
  const file = writeProject({ "git-tools": original, other: { type: "local", command: ["uvx", "other"], cwd: "/kept" } })
  const reloads: ReloadRequestInput[] = []
  const folder = path.join(root, "chosen")
  expect(bindConnectorWorkspace({ identity: { directory: path.join(root, "project"), server: "git-tools" }, folder }, (request) => reloads.push(request))).toEqual({ kind: "cwd" })
  expect(JSON.parse(fs.readFileSync(file, "utf8")).mcp.servers).toEqual({ "git-tools": { ...original, cwd: folder }, other: { type: "local", command: ["uvx", "other"], cwd: "/kept" } })
  expect(readMcpLeafStrict("git-tools")).toEqual({ ok: true, value: undefined })
  expect(reloads).toEqual([{ origin: "connector-workspace", scope: { directory: path.join(root, "project") }, items: [{ id: "mcp:git-tools", scope: "project" }], reason: "connector git-tools working directory changed" }])
})

test("R8 a global definition of the same name is the effective one; the project copy stays", () => {
  const project = { type: "local", command: ["uvx", "git-mcp"], cwd: "/project-copy" }
  const file = writeProject({ "git-tools": project })
  expect(writeUserMcp("git-tools", { type: "local", command: ["uvx", "git-mcp"], cwd: "/global-copy" }).ok).toBe(true)
  const folder = path.join(root, "chosen")
  expect(bindConnectorWorkspace({ identity: { directory: path.join(root, "project"), server: "git-tools" }, folder }, () => {})).toEqual({ kind: "cwd" })
  expect(readMcpLeafStrict("git-tools")).toEqual({ ok: true, value: { type: "local", command: ["uvx", "git-mcp"], cwd: folder } })
  expect(JSON.parse(fs.readFileSync(file, "utf8")).mcp.servers["git-tools"]).toEqual(project)
})
