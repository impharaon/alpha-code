import { configureUserDataPath } from "./user-data-path"
// 全局迁移门:已装 Claude 插件与 MCP 配置经注入的安装器导入;只做过上一版决策的用户只被问这两类新内容。
import { afterAll, afterEach, beforeEach, expect, mock, spyOn, test } from "bun:test"
import * as fs from "node:fs"
import * as os from "node:os"
import * as path from "node:path"

const shown: { message: string; detail: string }[] = []
mock.module("electron", () => ({ dialog: { showMessageBox: async (options: { message: string; detail: string }) => { shown.push(options); return { response: 0 } } } }))

let tmp: string
const homedirSpy = spyOn(os, "homedir")
afterAll(() => homedirSpy.mockRestore())
const saved: Record<string, string | undefined> = {}
beforeEach(() => {
  tmp = fs.mkdtempSync(path.join(os.tmpdir(), "codepuppy-eco-gate-"))
  configureUserDataPath(tmp)
  for (const key of ["HOME", "CODEPUPPY_GLOBAL_DIR", "CODEPUPPY_ECOSYSTEM_INHERIT"]) saved[key] = process.env[key]
  process.env.HOME = path.join(tmp, "home")
  homedirSpy.mockReturnValue(process.env.HOME)
  process.env.CODEPUPPY_GLOBAL_DIR = path.join(tmp, "root")
  delete process.env.CODEPUPPY_ECOSYSTEM_INHERIT
  shown.length = 0
})
afterEach(() => {
  for (const [key, value] of Object.entries(saved)) value === undefined ? delete process.env[key] : (process.env[key] = value)
  fs.rmSync(tmp, { recursive: true, force: true })
})

const logger = { log: () => {}, warn: () => {} }

test("a version-1 decision is asked again only about installed plugins and MCP, which go through the package installer", async () => {
  const { runGlobalEcosystemGate } = await import("./ecosystem-gate")
  const { readGlobalGateMarker, writeGlobalGateMarker, EXTERNAL_IMPORT_VERSION, GLOBAL_GATE_VERSION } = await import("./ecosystem-import")
  const home = process.env.HOME!
  const plugin = path.join(home, ".claude", "plugins", "cache", "official", "feature-dev", "1.0.0")
  fs.mkdirSync(plugin, { recursive: true })
  fs.mkdirSync(path.join(home, ".claude", "plugins"), { recursive: true })
  fs.writeFileSync(path.join(home, ".claude", "plugins", "installed_plugins.json"), JSON.stringify({ version: 2, plugins: { "feature-dev@official": [{ scope: "user", installPath: plugin }] } }))
  fs.writeFileSync(path.join(home, ".claude.json"), JSON.stringify({ mcpServers: { playwright: { type: "stdio", command: "npx", args: ["@playwright/mcp@0.0.40"] } } }))
  fs.mkdirSync(path.join(home, ".claude", "skills", "graphify"), { recursive: true })
  fs.writeFileSync(path.join(home, ".claude", "skills", "graphify", "SKILL.md"), "---\nname: graphify\ndescription: x\n---\n")
  writeGlobalGateMarker({ version: EXTERNAL_IMPORT_VERSION, decision: "declined", at: "2026-07-08T00:00:00Z" })
  const installed: unknown[] = []
  const skills: string[] = []
  await runGlobalEcosystemGate(undefined, logger, async (dir) => { skills.push(dir); return { ok: true } }, async (source) => {
    installed.push("dir" in source ? source.dir : source.capture.nodes.map((node) => node.path))
    return { ok: true, name: "dir" in source ? "feature-dev" : "claude-code-mcp" }
  })
  expect(shown).toHaveLength(1)
  expect(shown[0]!.message).toContain("2 项")
  expect(shown[0]!.detail).toContain("插件:feature-dev")
  expect(shown[0]!.detail).toContain("连接器:playwright")
  expect(shown[0]!.detail).not.toContain("graphify")
  expect(skills).toEqual([])
  expect(installed).toEqual([plugin, [".mcp.json"]])
  expect(readGlobalGateMarker()).toMatchObject({ version: GLOBAL_GATE_VERSION, decision: "imported" })
  shown.length = 0
  await runGlobalEcosystemGate(undefined, logger, async () => ({ ok: true }), async () => ({ ok: true, name: "again" }))
  expect(shown).toEqual([])
})
