import { expect, test } from "bun:test"
import * as fs from "node:fs"
import * as os from "node:os"
import * as path from "node:path"
import { mockElectron } from "../../test-component/electron-mock"

mockElectron(() => ({ ipcMain: { handle: () => {} }, BrowserWindow: { getAllWindows: () => [] }, dialog: {} }))
const { createSessionInspector } = await import("./session-inspector-ipc")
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
