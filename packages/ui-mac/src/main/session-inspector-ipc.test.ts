import { expect, test } from "bun:test"
import * as fs from "node:fs"
import * as os from "node:os"
import * as path from "node:path"
import { mockElectron } from "../../test-component/electron-mock"

const dialogOptions: unknown[] = []
mockElectron(() => ({
  ipcMain: { handle: () => {} },
  BrowserWindow: { getAllWindows: () => [], getFocusedWindow: () => null },
  dialog: {
    showSaveDialog: async (options: unknown) => {
      dialogOptions.push(options)
      return { canceled: true }
    },
  },
}))
const { createSessionInspector, chooseSavePathInDialog } = await import("./session-inspector-ipc")
const { memoryContextFileName } = await import("./codepuppy-memory")
const { MEMORY_CONTEXT_HEADER, MEMORY_USER_PRIVATE_KEY } = await import("../shared/memory-context")

const tokens = (input: number, output: number, read: number) => ({ input, output, reasoning: 0, cache: { read, write: 0 } })
const MESSAGES = [
  { type: "user", id: "u1", time: { created: 1 }, text: "查一下留存" },
  {
    type: "assistant", id: "a1", time: { created: 2 }, agent: "build", model: { id: "m-1", providerID: "p" },
    content: [{ type: "text", text: "我先查数据库" }, { type: "tool", id: "t1", name: "sqlite_query", state: { status: "completed" } }],
    tokens: tokens(1000, 200, 300),
  },
  { type: "user", id: "u2", time: { created: 3 }, text: "继续" },
  { type: "assistant", id: "a2", time: { created: 4 }, agent: "build", model: { id: "m-1", providerID: "p" }, content: [{ type: "text", text: "完成" }], tokens: tokens(4000, 100, 2000) },
] as never[]
const SESSION = { id: "ses_1", title: "Q3 留存", time: { created: 100, updated: 200 }, model: { id: "m-1", providerID: "p" } } as never

function engine(overrides: { missing?: boolean } = {}) {
  return {
    session: { get: async () => (overrides.missing ? Promise.reject(new Error("404")) : SESSION) },
    message: { list: async () => ({ data: MESSAGES, cursor: {} }) },
    skill: { list: async () => ({ data: [{ id: "sk-1", name: "代码审查", description: "审 diff", path: "/x", content: "long" }] }) },
    model: { list: async () => ({ data: [{ id: "p/m-1", modelID: "m-1", providerID: "p", limit: { context: 200_000, output: 8000 } }] }) },
  } as never
}

function setup(overrides: { missing?: boolean; save?: string | null; running?: boolean } = {}) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "cp-inspect-"))
  const identity = path.join(root, "identity.md")
  fs.writeFileSync(identity, "你是 Code Puppy。")
  fs.mkdirSync(path.join(root, "memory-context"))
  fs.writeFileSync(path.join(root, "memory-context", memoryContextFileName("/repo")), "memory body")
  const inspector = createSessionInspector({
    engine: async () => (overrides.running === false ? null : engine(overrides)),
    instructionFiles: () => [
      { id: "identity", label: "身份", file: identity },
      { id: "absent", label: "缺失", file: path.join(root, "none.md") },
    ],
    memoryContextDir: () => path.join(root, "memory-context"),
    chooseSavePath: async () => (overrides.save === undefined ? path.join(root, "out") : overrides.save),
  })
  return { inspector, root }
}

test("stats count turns, tool calls and token totals from the engine session", async () => {
  const { inspector } = setup()
  expect(await inspector.stats({ directory: "/repo", sessionID: "ses_1" })).toEqual({
    ok: true, messages: 4, userTurns: 2, toolCalls: 1, tokens: { input: 5000, output: 300, cacheRead: 2300 }, startedAt: 100, updatedAt: 200,
  })
  expect(await setup({ missing: true }).inspector.stats({ directory: "/repo", sessionID: "x" })).toMatchObject({ ok: false, code: "not-found" })
})

// #2000 上下文弹层:各来源与三类都是 token(按正文粗估),不是字节;技能只列这次会话真带进来的(最近一次压缩之后)。
test("context breakdown: rules, memory and in-context skills in estimated tokens; three groups add up to what is used", async () => {
  const { inspector } = setup()
  const result = await inspector.contextBreakdown({ directory: "/repo", sessionID: "ses_1" })
  // 「你是 Code Puppy。」= 「你是」「。」3 个全宽 + 「 Code Puppy」11 个半角(四个一 token,进位)⇒ 3 + 3。
  expect(result).toEqual({
    ok: true,
    sources: [
      { kind: "instruction", id: "identity", label: "身份", tokens: 6 },
      { kind: "memory", id: "memory-context", label: "长期记忆", tokens: 3 },
    ],
    groups: { rules: 9, skills: 0, conversation: 5991 },
    usedTokens: 6000,
    windowTokens: 200_000,
  })
  expect(await setup({ running: false }).inspector.contextBreakdown({ directory: "/repo", sessionID: "ses_1" })).toMatchObject({ ok: false, code: "unavailable" })
})

test("only skills loaded after the last compaction are in context; the skill tool's result counts as its text", async () => {
  const skill = (name: string, text: string) => ({ type: "skill", id: `s-${name}`, time: { created: 1 }, skill: `sk-${name}`, name, text })
  const compaction = (status: string) => ({ type: "compaction", id: `c-${status}`, time: { created: 1 }, status, reason: "manual", summary: "…" })
  const toolCall = (name: string, text: string) => ({
    type: "assistant", id: "a-tool", time: { created: 1 }, agent: "build", model: { id: "m-1", providerID: "p" },
    content: [{ type: "tool", id: "t", name: "skill", state: { status: "completed", input: { name }, content: [{ type: "text", text }] } }],
  })
  const { skillsInContext } = await import("./session-inspector-ipc")
  expect(
    skillsInContext([skill("旧技能", "压缩前带进来的"), compaction("completed"), skill("代码审查", "审查改动的步骤"), compaction("failed"), toolCall("写周报", "abcdefgh")] as never),
  ).toEqual([
    { kind: "skill", id: "sk-代码审查", label: "代码审查", tokens: 7 },
    { kind: "skill", id: "写周报", label: "写周报", tokens: 2 },
  ])
  expect(skillsInContext([] as never)).toEqual([])
})

test("memory tokens are what reaches the conversation: header-only files count 0, the 所有项目 file and the project file add up", async () => {
  const { inspector, root } = setup()
  const memoryOf = async () =>
    ((await inspector.contextBreakdown({ directory: "/repo", sessionID: "ses_1" })) as { sources: Array<{ kind: string; tokens: number }> }).sources.find((source) => source.kind === "memory")
  const write = (key: string, text: string) => fs.writeFileSync(path.join(root, "memory-context", memoryContextFileName(key)), text)
  write("/repo", `${MEMORY_CONTEXT_HEADER} /repo -->\n`)
  write(MEMORY_USER_PRIVATE_KEY, `${MEMORY_CONTEXT_HEADER} ${MEMORY_USER_PRIVATE_KEY} -->\n`)
  expect(await memoryOf()).toBeUndefined()
  write(MEMORY_USER_PRIVATE_KEY, `${MEMORY_CONTEXT_HEADER} ${MEMORY_USER_PRIVATE_KEY} -->\n## 我 [m1]\n叫我 Jin。\n`)
  const one = (await memoryOf())?.tokens ?? 0
  expect(one).toBeGreaterThan(0)
  write("/repo", `${MEMORY_CONTEXT_HEADER} /repo -->\n## 缩进 [m2]\n用 tab。\n`)
  expect((await memoryOf())?.tokens).toBeGreaterThan(one)
})

test("export writes markdown or json only after the user picks a path; cancelling writes nothing", async () => {
  const { inspector, root } = setup()
  const saved = await inspector.exportSession({ directory: "/repo", sessionID: "ses_1", format: "markdown" })
  expect(saved).toEqual({ ok: true, savedTo: path.join(root, "out") })
  const text = fs.readFileSync(path.join(root, "out"), "utf8")
  expect(text).toContain("# Q3 留存")
  expect(text).toContain("查一下留存")
  expect(text).toContain("`sqlite_query`")
  const json = await setup().inspector.exportSession({ directory: "/repo", sessionID: "ses_1", format: "json" })
  expect(json.ok).toBe(true)
  const cancelled = setup({ save: null })
  expect(await cancelled.inspector.exportSession({ directory: "/repo", sessionID: "ses_1", format: "json" })).toEqual({ ok: false, code: "cancelled" })
  expect(fs.existsSync(path.join(cancelled.root, "out"))).toBe(false)
})

test("#1938 the save dialog starts in the session's folder; a save inside it reports the workspace-relative path, a save elsewhere does not", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "cp-export-"))
  const workspace = path.join(root, "proj")
  fs.mkdirSync(path.join(workspace, "exports"), { recursive: true })
  // 会话目录经符号链接给出:比的是真实路径,不是字面前缀。
  const linked = path.join(root, "linked")
  fs.symlinkSync(workspace, linked)
  const asked: unknown[][] = []
  let target: string | null = path.join(linked, "exports", "q3.md")
  const inspector = createSessionInspector({
    engine: async () => engine(),
    instructionFiles: () => [],
    memoryContextDir: () => root,
    chooseSavePath: async (...args: unknown[]) => {
      asked.push(args)
      return target
    },
  })
  expect(await inspector.exportSession({ directory: linked, sessionID: "ses_1", format: "markdown" })).toEqual({
    ok: true,
    savedTo: target,
    savedInWorkspace: { relPath: "exports/q3.md" },
  })
  expect(asked).toEqual([["Q3 留存.md", linked]])
  target = path.join(root, "elsewhere.md")
  expect(await inspector.exportSession({ directory: linked, sessionID: "ses_1", format: "markdown" })).toEqual({ ok: true, savedTo: target })
  // 名字以 .. 开头的项目内文件仍在项目里;项目旁边的同前缀目录不在。
  fs.mkdirSync(path.join(root, "proj-old"))
  target = path.join(root, "proj-old", "x.md")
  expect(await inspector.exportSession({ directory: workspace, sessionID: "ses_1", format: "json" })).toEqual({ ok: true, savedTo: target })
  target = path.join(workspace, "..notes.json")
  expect(await inspector.exportSession({ directory: workspace, sessionID: "ses_1", format: "json" })).toEqual({ ok: true, savedTo: target, savedInWorkspace: { relPath: "..notes.json" } })

  dialogOptions.length = 0
  expect(await chooseSavePathInDialog("会话.md", "/repo")).toBeNull()
  expect(dialogOptions).toEqual([{ defaultPath: path.join("/repo", "会话.md") }])
})
