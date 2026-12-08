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

/** Pages like the engine: `order: "desc"` starts at the newest message, a cursor continues in that direction. */
function pages(messages: never[], size: number, reads: Array<{ order?: string; cursor?: string }>) {
  return async (input: { limit?: number; order?: "asc" | "desc"; cursor?: string }) => {
    reads.push({ order: input.order, cursor: input.cursor })
    const [direction, from] = input.cursor ? (JSON.parse(input.cursor) as ["asc" | "desc", number]) : [input.order ?? "asc", 0]
    const ordered = direction === "desc" ? [...messages].reverse() : messages
    const limit = Math.min(input.limit ?? size, size)
    const data = ordered.slice(from, from + limit)
    return { data, cursor: from + limit < ordered.length ? { next: JSON.stringify([direction, from + limit]) } : {} }
  }
}

function engine(overrides: { missing?: boolean; messages?: never[]; reads?: Array<{ order?: string; cursor?: string }> } = {}) {
  return {
    session: { get: async () => (overrides.missing ? Promise.reject(new Error("404")) : SESSION) },
    message: { list: pages(overrides.messages ?? MESSAGES, 200, overrides.reads ?? []) },
    skill: { list: async () => ({ data: [{ id: "sk-1", name: "代码审查", description: "审 diff", path: "/x", content: "long" }] }) },
    model: { list: async () => ({ data: [{ id: "p/m-1", modelID: "m-1", providerID: "p", limit: { context: 200_000, output: 8000 } }] }) },
  } as never
}

function setup(overrides: { missing?: boolean; save?: string | null; running?: boolean; messages?: never[]; reads?: Array<{ order?: string; cursor?: string }> } = {}) {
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

test("context breakdown lists injected rules, project memory and skills with bytes; usage is the last turn's prompt against the model window", async () => {
  const { inspector } = setup()
  const result = await inspector.contextBreakdown({ directory: "/repo", sessionID: "ses_1" })
  expect(result).toEqual({
    ok: true,
    sources: [
      { kind: "instruction", id: "identity", label: "身份", bytes: Buffer.byteLength("你是 Code Puppy。") },
      { kind: "memory", id: "memory-context", label: "长期记忆", bytes: 11 },
      { kind: "skill", id: "sk-1", label: "代码审查", bytes: Buffer.byteLength("代码审查审 diff") },
    ],
    usedTokens: 6000,
    windowTokens: 200_000,
  })
  expect(await setup({ running: false }).inspector.contextBreakdown({ directory: "/repo", sessionID: "ses_1" })).toMatchObject({ ok: false, code: "unavailable" })
})

// #2000 F6:切到一段长对话时,水位只读最新一页(找到最近一次报了用量的回复就停)。红在 08c18a2c30:从头逐页读完整段对话。
test("the context meter reads only the newest page of a long conversation", async () => {
  const long = Array.from({ length: 600 }, (_, index) =>
    index % 2 === 0
      ? { type: "user", id: `u${index}`, time: { created: index }, text: "继续" }
      : { type: "assistant", id: `a${index}`, time: { created: index }, agent: "build", model: { id: "m-1", providerID: "p" }, content: [], tokens: tokens(index, 1, 0) },
  ) as never[]
  const reads: Array<{ order?: string; cursor?: string }> = []
  const result = await setup({ messages: long, reads }).inspector.contextBreakdown({ directory: "/repo", sessionID: "ses_1" })
  expect(result).toMatchObject({ ok: true, usedTokens: 599 })
  expect(reads).toEqual([{ order: "desc", cursor: undefined }])
})

test("memory bytes are what reaches the conversation: header-only files count 0, the 所有项目 file and the project file add up", async () => {
  const { inspector, root } = setup()
  const memoryOf = async () =>
    ((await inspector.contextBreakdown({ directory: "/repo", sessionID: "ses_1" })) as { sources: Array<{ kind: string; bytes: number }> }).sources.find((source) => source.kind === "memory")
  const write = (key: string, text: string) => fs.writeFileSync(path.join(root, "memory-context", memoryContextFileName(key)), text)
  write("/repo", `${MEMORY_CONTEXT_HEADER} /repo -->\n`)
  write(MEMORY_USER_PRIVATE_KEY, `${MEMORY_CONTEXT_HEADER} ${MEMORY_USER_PRIVATE_KEY} -->\n`)
  expect(await memoryOf()).toBeUndefined()
  write(MEMORY_USER_PRIVATE_KEY, `${MEMORY_CONTEXT_HEADER} ${MEMORY_USER_PRIVATE_KEY} -->\n## 我 [m1]\n叫我 Jin。\n`)
  expect((await memoryOf())?.bytes).toBe(Buffer.byteLength("## 我 [m1]\n叫我 Jin。"))
  write("/repo", `${MEMORY_CONTEXT_HEADER} /repo -->\n## 缩进 [m2]\n用 tab。\n`)
  expect((await memoryOf())?.bytes).toBe(Buffer.byteLength("## 我 [m1]\n叫我 Jin。\n\n## 缩进 [m2]\n用 tab。"))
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
