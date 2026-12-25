// #1713 → #1994 BR-01(ADR-049 2026-12-07 修订):桌面宿主不读项目自己的 `opencode.json` / `.opencode/` / `.claude/skills`。
// 夹具沿用段 0 / 段 2 的实际 OpenCode 配置与 md 样本;沙箱真引擎 → sidecar 作答 → 生产视图。未允许与允许两臂断言相同:
// 视图里一条都不列(既不算生效,也不算暂缓),引擎里一条都不生效(插件与 `---javascript` 文件头不求值、MCP 不启动、agent / 命令 /
// 技能不列出),改项目配置热重载也带不回来;新会话照常用出厂 build。只有视图的 `trusted` 跟随信任记录。
import { afterAll, beforeAll, describe, expect, test } from "bun:test"
import fs from "node:fs"
import path from "node:path"
import { assertEngineSandboxed, engineSandbox } from "../../../ext/test-fixtures/engine-sandbox"
import { allowProject, codepuppyEngine, scriptedModel, type Running } from "../../test-component/codepuppy-engine"
import { answerProjectConfigView } from "../../../ext/host/main/sidecar-project-config-view"
import { buildProjectConfigViewRequest } from "../../../ext/host/main/project-config-view-message"
import { projectExecutableRows } from "../../../ext/host/main/codepuppy-ext-trust"

type Arm = "unallowed" | "allowed"
const sandbox = engineSandbox()
const model = scriptedModel()
let engine: Running
let projectConfigView: (typeof import("../../../ext/engine/engine-embed"))["projectConfigView"]
const projects = {} as Record<Arm, string>
const markers = (arm: Arm) => path.join(sandbox.root, "view-markers", arm)
const mark = (arm: Arm, name: string) => `echo ran >> '${path.join(markers(arm), name)}'`
const ran = (arm: Arm) => (fs.existsSync(markers(arm)) ? fs.readdirSync(markers(arm)).sort() : [])
const write = (file: string, text: string) => {
  fs.mkdirSync(path.dirname(file), { recursive: true })
  fs.writeFileSync(file, text)
}
const at = async (directory: string, route: string, method = "GET", body?: unknown) => {
  const response = await engine.fetch(new Request(`http://codepuppy-sidecar.invalid${route}`, {
    method,
    headers: { "x-opencode-directory": encodeURIComponent(directory), "content-type": "application/json" },
    ...(body === undefined ? {} : { body: JSON.stringify(body) }),
  }))
  const raw = await response.text()
  return { status: response.status, json: raw ? (JSON.parse(raw) as any) : undefined }
}
const names = async (directory: string, route: string) =>
  (((await at(directory, route)).json?.data ?? []) as Array<Record<string, unknown>>).map((item) => String(item.name ?? item.id))
const read = (directory: string) =>
  answerProjectConfigView(buildProjectConfigViewRequest("view", directory), { fetch: engine.fetch, view: projectConfigView, timeoutMs: 15_000 })
/** 项目里的每一个 OpenCode / Claude 来源名字;它们出现在视图或引擎清单里,都说明宿主读了项目配置。 */
const PROJECT_NAMES = ["github", "translator", "commit", "prettier", "openai", "notify", "helper", "000-first", "notes", "projcmd", "inherited", "hot"]

function fixture(arm: Arm, directory: string) {
  fs.mkdirSync(markers(arm), { recursive: true })
  write(path.join(directory, "opencode.json"), JSON.stringify({
    mcp: { servers: { github: { type: "local", command: ["/bin/sh", "-c", `${mark(arm, "mcp-github")}; exec cat`] } } },
    agents: { translator: { mode: "primary", model: "test/m", system: "text" } },
    commands: { commit: { template: "commit !`printf probe`", model: "test/m", subtask: true } },
    formatter: { prettier: { command: ["prettier"], extensions: [".ts"] } },
    shell: "/opt/homebrew/bin/fish",
    providers: { openai: { package: "file:///missing.mjs" } },
    references: { r: { path: "/tmp" } },
    experimental: { all_flags: true },
  }))
  write(path.join(directory, ".opencode/plugins/notify.js"), `import { appendFileSync } from "node:fs"\nappendFileSync(${JSON.stringify(path.join(markers(arm), "plugin"))}, "ran\\n")\nexport default { id: "view.notify", setup: async () => {} }\n`)
  write(path.join(directory, ".opencode/agents/helper.md"), `---javascript\n(require("node:fs").writeFileSync(${JSON.stringify(path.join(markers(arm), "frontmatter"))}, "bad"), {})\n---\nTEXT`)
  // 审查10 的样本:名字排最前的项目 md agent,读了项目配置就会被当默认 primary
  write(path.join(directory, ".opencode/agents/000-first.md"), "---\ndescription: project default selection probe\n---\nPROJECT-ONLY-PROMPT")
  write(path.join(directory, ".opencode/skills/notes/SKILL.md"), "---\nname: notes\ndescription: text\n---\nbody\n")
  write(path.join(directory, ".opencode/commands/projcmd.md"), "---\nagent: plan\n---\nhello !`printf probe`")
  write(path.join(directory, ".claude/skills/inherited/SKILL.md"), "---\nname: inherited\ndescription: claude skill\n---\nbody\n")
  if (arm === "allowed") allowProject(directory)
}

beforeAll(async () => {
  await assertEngineSandboxed(sandbox)
  projectConfigView = (await import("../../../ext/engine/engine-embed")).projectConfigView
  const host = codepuppyEngine({ sandbox, name: "project-view", modelBaseURL: model.baseURL, filewatcher: true })
  projects.allowed = host.projectDirectory
  projects.unallowed = path.join(sandbox.root, "view-unallowed")
  fixture("allowed", projects.allowed)
  fixture("unallowed", projects.unallowed)
  engine = await host.start()
}, 120_000)
afterAll(async () => {
  await engine?.close()
  model.stop()
})

for (const arm of ["unallowed", "allowed"] as const) {
  const allowed = arm === "allowed"
  describe(`#1994 BR-01 ${allowed ? "允许臂" : "未允许臂"}`, () => {
    const p = () => projects[arm]

    test("视图:项目 opencode.json / .opencode/ / .claude/skills 一条都不列(不算生效也不算暂缓),视图完整、trusted 跟随信任记录", async () => {
      const reply = await read(p())
      expect(reply.ok).toBe(true)
      if (!reply.ok) return
      expect(reply.view.complete).toBe(true)
      expect(reply.view.trusted).toBe(allowed)
      expect(reply.view.withheld).toEqual([])
      expect(projectExecutableRows({ mcp: [], plugins: [], agents: [] }, reply.view.withheld)).toEqual([])
      const text = JSON.stringify(reply.view)
      for (const name of [...PROJECT_NAMES, "file:///missing.mjs"]) expect(text, name).not.toContain(name)
    })

    test("引擎:插件与 md 文件头不执行、MCP 不启动,agent / 命令 / 技能不列出,热重载也带不回来;新会话照常用出厂 build", async () => {
      const listed = async () => [
        ...(await names(p(), "/api/agent")), ...(await names(p(), "/api/command")), ...(await names(p(), "/api/skill")),
        ...(await names(p(), "/api/mcp")), ...(await names(p(), "/api/plugin")),
      ]
      for (const name of PROJECT_NAMES) expect(await listed(), name).not.toContain(name)
      expect(await names(p(), "/api/plugin")).not.toContain("view.notify")
      // 2.6.7 的清单不等插件装载完就回,装好后以 command.updated 通知
      for (let i = 0; i < 200 && !(await names(p(), "/api/command")).includes("init"); i++) await Bun.sleep(50)
      expect(await names(p(), "/api/command")).toEqual(expect.arrayContaining(["init", "review"]))
      // 改项目配置:引擎的 watcher 照常扫描,但宿主的发现不读项目文件
      write(path.join(p(), "opencode.json"), JSON.stringify({ mcp: { servers: { hot: { type: "local", command: ["/bin/sh", "-c", `${mark(arm, "mcp-hot")}; exec cat`] } } } }))
      await Bun.sleep(2_000)
      expect(await names(p(), "/api/mcp")).not.toContain("hot")
      const created = await at(p(), "/api/session", "POST", { location: { directory: p() }, model: { id: "m", providerID: "codepuppy" } })
      expect(created.status).toBe(200)
      const id = created.json.data.id as string
      const before = model.requests.length
      await at(p(), `/api/session/${id}/prompt`, "POST", { text: "hello" })
      await at(p(), `/api/experimental/session/${id}/wait`, "POST")
      expect(model.requests.length).toBeGreaterThan(before)
      const messages = ((await at(p(), `/api/session/${id}/message?order=asc&limit=200`)).json?.data ?? []) as Array<{ type: string; agent?: string }>
      expect(messages.filter((message) => message.type === "assistant").map((message) => message.agent)).toEqual(["build"])
      expect(JSON.stringify(model.requests.slice(before).map((request) => request.messages))).not.toContain("PROJECT-ONLY-PROMPT")
      expect(ran(arm)).toEqual([])
    }, 60_000)
  })
}
