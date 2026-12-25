// D6 片 6b:main 一侧本机文件条目的列表与动作(真账本写者 + 临时目录;引擎列表、项目同意与重载出口是注入的边界)。
import { afterEach, expect, test } from "bun:test"
import fs from "node:fs"
import os from "node:os"
import path from "node:path"
import { initializePackagesStore, closePackagesStore, packagesStore } from "./packages-store/service"
import { createNativeSources } from "./native-sources"
import { nativeDirectoryLabel, nativeSourceScope } from "../../../ext/host/shared/native-source-view"

const roots: string[] = []
afterEach(async () => { await closePackagesStore(); for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true }) })

function world(input: { consent?: "granted" | "awaiting-consent" | "consent-denied"; pending?: boolean } = {}) {
  const base = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "native-sources-")))
  roots.push(base)
  initializePackagesStore(base, path.join(base, "engine-data"), () => {})
  const home = path.join(base, "home")
  const project = path.join(home, "work", "web")
  fs.mkdirSync(project, { recursive: true })
  const reloads: string[] = []
  const state = { pending: input.pending ?? false }
  const native = createNativeSources({
    root: () => path.join(base, "ledger"),
    home,
    descriptions: async () => ({ skills: [{ id: "notes", path: path.join(home, ".config/opencode/skills/notes/SKILL.md"), description: "notes text" }], agents: [], commands: [] }),
    consent: () => input.consent ?? "granted",
    pending: () => state.pending,
    defaultDirectory: () => path.join(base, "workspace"),
    ownRoots: () => [path.join(base, "user-data")],
    requestReload: (reason) => void reloads.push(reason),
    log: () => {},
  })
  return { base, home, project, native, reloads, state }
}

test("native rows join ledger, seen sources and project consent", async () => {
  const w = world({ consent: "awaiting-consent" })
  const globalSkill = path.join(w.home, ".config/opencode/skills/notes/SKILL.md")
  const projectPlugin = path.join(w.project, ".opencode/plugins/notify.js")
  const otherProject = path.join(w.home, "work", "other", ".opencode/agents/a.md")
  await w.native.sync(w.project, [{ file: globalSkill, kind: "skill", entry: "notes", active: true }, { file: projectPlugin, kind: "plugin", entry: "notify.js", target: projectPlugin, active: true }])
  // 上级目录 work/.opencode 里的条目对两个项目都算项目条目;只在 other 里见过 ⇒ 不出现在 web 的「本项目」
  const shared = path.join(w.home, "work", ".opencode/agents/shared.md")
  await w.native.sync(path.join(w.home, "work", "other"), [{ file: otherProject, kind: "agent", entry: "a", active: true }, { file: shared, kind: "agent", entry: "shared", active: true }])
  const rows = await w.native.rows(w.project)
  expect(rows.map((row) => [row.entry, row.scope, row.directoryLabel, row.consent ?? null, row.description ?? null])).toEqual([
    ["notes", "global", "~/.config/opencode", null, "notes text"],
    ["notify.js", "project", ".opencode", "awaiting-consent", null],
  ])
  // 没打开项目:只有全局条目;另一个项目的条目不串进来
  expect((await w.native.rows()).map((row) => row.entry)).toEqual(["notes"])
  // 移除后的项目条目只回到它自己的项目
  expect(await w.native.setState({ projectDir: path.join(w.home, "work", "other"), file: otherProject, kind: "agent", entry: "a", action: "remove" })).toEqual({ ok: true })
  expect((await w.native.rows(w.project)).map((row) => row.entry)).toEqual(["notes", "notify.js"])
  expect((await w.native.rows(path.join(w.home, "work", "other"))).find((row) => row.entry === "a")).toMatchObject({ removed: true, scope: "project" })
  expect(w.reloads).toEqual(["native source remove agent:a"])
})

test("native actions write only the ledger, request a reload and report applying until it settles", async () => {
  const w = world({ pending: true })
  const file = path.join(w.home, ".claude/skills/review/SKILL.md")
  fs.mkdirSync(path.dirname(file), { recursive: true })
  fs.writeFileSync(file, "---\nname: review\n---\nbody\n")
  await w.native.sync(w.project, [{ file, kind: "skill", entry: "review", active: true }])
  expect(await w.native.setState({ file, kind: "skill", entry: "review", action: "disable" })).toEqual({ ok: true })
  expect((await w.native.rows(w.project))[0]).toMatchObject({ desiredState: "disabled", applying: true, directoryLabel: "~/.claude/skills" })
  w.state.pending = false
  expect((await w.native.rows(w.project))[0]).toMatchObject({ applying: false })
  expect(await w.native.setState({ file, kind: "skill", entry: "review", action: "remove" })).toEqual({ ok: true })
  expect(await w.native.setState({ file, kind: "skill", entry: "review", action: "rejoin" })).toEqual({ ok: true })
  expect((await w.native.rows(w.project))[0]).toMatchObject({ desiredState: "enabled", removed: false })
  expect(fs.readFileSync(file, "utf8")).toBe("---\nname: review\n---\nbody\n")
  expect(await w.native.setState({ file, kind: "skill", entry: "review", action: "delete" })).toMatchObject({ ok: false })
  expect(await w.native.setState({ file, kind: "hook", entry: "review", action: "disable" })).toMatchObject({ ok: false })
  expect(w.reloads).toHaveLength(3)
})

// 0.3.7 C3c:Code Puppy 自己的引擎全局目录(userData/state/engine/engine-global,出厂 /init、/review)不是用户的本机条目 ——
// 0.3.6 已经落账的旧绑定也不再列出;引擎列表没给说明的本机文件从文件头补一句真实用途,不写类型名。
test("native rows hide Code Puppy's own engine-global bindings and read a missing description from the file header", async () => {
  const w = world()
  const factory = path.join(w.base, "user-data/state/engine/engine-global/commands/init.md")
  fs.mkdirSync(path.dirname(factory), { recursive: true })
  fs.writeFileSync(factory, "INIT")
  const skill = path.join(w.home, ".claude/skills/deploy/SKILL.md")
  fs.mkdirSync(path.dirname(skill), { recursive: true })
  fs.writeFileSync(skill, "---\nname: deploy\ndescription: 构建、预览并发布 Workers\n---\n# 部署\n")
  await w.native.sync(w.project, [{ file: factory, kind: "command", entry: "init", active: true }, { file: skill, kind: "skill", entry: "deploy", active: true }])
  const rows = await w.native.rows(w.project)
  expect(rows.map((row) => [row.entry, row.description ?? null])).toEqual([["deploy", "构建、预览并发布 Workers"]])
  expect(await w.native.detail({ source: "native", kind: "command", file: factory, entry: "init" })).toEqual({ ok: false, reason: "not-found" })
})

test("native detail reads only a visible binding: header stripped, rules and bundled files listed", async () => {
  const w = world()
  const skill = path.join(w.home, ".claude/skills/report/SKILL.md")
  fs.mkdirSync(path.join(path.dirname(skill), "scripts"), { recursive: true })
  fs.writeFileSync(skill, "---\nname: report\ndescription: 读财报\nallowed-tools: Read, Grep\ndisallowed-tools: Bash\n---\n## 步骤\n1. 读\n")
  fs.writeFileSync(path.join(path.dirname(skill), "scripts/parse.py"), "print(1)\n")
  const unbound = path.join(w.home, ".claude/skills/other/SKILL.md")
  fs.mkdirSync(path.dirname(unbound), { recursive: true })
  fs.writeFileSync(unbound, "---\nname: other\n---\nsecret plan\n")
  await w.native.sync(w.project, [{ file: skill, kind: "skill", entry: "report", active: true }])
  const result = await w.native.detail({ source: "native", kind: "skill", file: skill, entry: "report", projectDir: w.project })
  expect(result.ok).toBe(true)
  if (!result.ok) return
  expect(result.detail.body).toBe("## 步骤\n1. 读\n")
  expect(result.detail.body).not.toContain("description:")
  expect(result.detail).toMatchObject({ kind: "skill", name: "report", shortDescription: "读财报", provenance: { kind: "global" }, enabled: true, command: "/report" })
  expect(result.detail.rules).toEqual([{ tool: "Read", rule: "allow" }, { tool: "Grep", rule: "allow" }, { tool: "Bash", rule: "deny" }])
  expect(result.detail.bundledFiles).toEqual([{ path: "scripts/parse.py", bytes: 9 }])
  // 没落账、没见过的文件:不读
  expect(await w.native.detail({ source: "native", kind: "skill", file: unbound, entry: "other", projectDir: w.project })).toEqual({ ok: false, reason: "not-found" })
})

test("native directory labels and scope follow where the file was discovered", () => {
  const home = "/Users/u"
  const project = "/Users/u/work/web"
  expect(nativeDirectoryLabel("/Users/u/.claude/skills/review/SKILL.md", { home, project })).toBe("~/.claude/skills")
  expect(nativeDirectoryLabel("/Users/u/.config/opencode/commands/notes.md", { home })).toBe("~/.config/opencode")
  expect(nativeDirectoryLabel("/Users/u/work/web/.codepuppy/opencode.json", { home, project })).toBe(".codepuppy")
  expect(nativeDirectoryLabel("/Users/u/work/web/opencode.json", { home, project })).toBe("opencode.json")
  expect(nativeDirectoryLabel("/Users/u/.config/opencode/skills/commands/SKILL.md", { home })).toBe("~/.config/opencode")
  expect(nativeSourceScope("/Users/u/work/.opencode/agents/a.md", { home, project })).toBe("project")
  expect(nativeSourceScope("/Users/u/.opencode/agents/a.md", { home, project })).toBe("global")
  // 引擎向上遍历也读上级目录的 opencode.json(c)(core config/discovery.ts):那里的条目同样只属于这个项目树
  expect(nativeSourceScope("/Users/u/work/opencode.json", { home, project })).toBe("project")
  expect(nativeSourceScope("/Users/u/work/opencode.jsonc", { home, project })).toBe("project")
  expect(nativeSourceScope("/Users/u/opencode.json", { home, project })).toBe("global")
  expect(nativeSourceScope("/Users/u/work/web/skills/x/SKILL.md", { home })).toBe("global")
})

// Integration: the approved initial v1 table owns native state across process generations.
test("native bindings are scoped SQLite rows and survive restart without installs.json", async () => {
  const w = world()
  const file = path.join(w.project, ".opencode/agents/reviewer.md")
  const source = { file, kind: "agent" as const, entry: "reviewer", active: true }
  await w.native.sync(w.project, [source])
  await w.native.setState({ ...source, projectDir: w.project, action: "remove" })
  expect(packagesStore().read(db => db.prepare("SELECT scope_key,target,removed FROM native_source_bindings").get())).toMatchObject({ target: "", removed: 1 })
  expect(fs.existsSync(path.join(w.base, "ledger", "installs.json"))).toBe(false)
  await closePackagesStore()
  initializePackagesStore(w.base, path.join(w.base, "engine-data"), () => {})
  expect((await w.native.sync(w.project, [source])).ok).toBe(true)
  expect((await w.native.rows(w.project))[0]).toMatchObject({ removed: true })
})
