import { beforeEach, expect, test } from "bun:test"
import * as fs from "node:fs"
import * as os from "node:os"
import * as path from "node:path"
import { mockElectron } from "../../test-component/electron-mock"

const handlers = new Map<string, (event: { sender: { id: number } }, ...args: unknown[]) => unknown>()
const opened: string[] = []
let userData = ""
mockElectron(() => ({
  ipcMain: { handle: (channel: string, fn: (event: { sender: { id: number } }, ...args: unknown[]) => unknown) => handlers.set(channel, fn) },
  BrowserWindow: { getAllWindows: () => [] },
  shell: { openPath: async (target: string) => (opened.push(target), "") },
  app: { getPath: () => userData },
}))
const { registerMemoryIpc } = await import("./memory-ipc")
const { registerSettingsIpcHandlers } = await import("./settings-ipc")
const { memoryContextFileName } = await import("../../../ext/host/main/codepuppy-memory")
const { MEMORY_USER_PRIVATE_KEY } = await import("../../../ext/host/shared/memory-context")
import type { MemoryItem } from "../shared/domain-services"

let workspace = ""
let globalRoot = ""
const app = { sender: { id: 1 } }
const call = <T,>(channel: string, ...args: unknown[]) => handlers.get(channel)!(app, ...args) as Promise<T> | T
const contextOf = (projectKey: string) => fs.readFileSync(path.join(globalRoot, "memory-context", memoryContextFileName(projectKey)), "utf8")

beforeEach(() => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "cp-memory-"))
  workspace = path.join(root, "code-puppy")
  globalRoot = path.join(root, "global")
  userData = path.join(root, "user-data")
  fs.mkdirSync(userData)
  process.env.CODEPUPPY_USER_WORKSPACE_DIR = workspace
  handlers.clear()
  registerMemoryIpc({ isAppRenderer: (id) => id === 1, globalRoot: () => globalRoot })
})

test("upsert writes Memory/*.md and synchronously renders the project context; delete empties it before returning (ADR-045)", async () => {
  const saved = (await call<{ ok: true; item: MemoryItem }>("memory-upsert", { title: "缩进偏好", body: "用两个空格缩进。", scope: { kind: "project", projectKey: "/repo/a" } }))
  expect(saved.ok).toBe(true)
  expect(saved.item.relPath.startsWith("Memory/")).toBe(true)
  const file = path.join(workspace, saved.item.relPath)
  expect(fs.readFileSync(file, "utf8")).toContain(`id: ${saved.item.id}`)
  // 写完就在:不等监听去抖。
  expect(contextOf("/repo/a")).toContain("用两个空格缩进。")
  await call("memory-upsert", { title: "私人", body: "我叫 Jin。", scope: { kind: "user-private" } })
  await call("memory-upsert", { title: "未归属", body: "不该带入", scope: { kind: "unassigned" } })
  const context = contextOf("/repo/a")
  // 「所有项目」的条目只进它自己那份(ext 读时与本项目那份拼起来),不在每个项目文件里各抄一遍。
  expect(context).not.toContain("我叫 Jin。")
  expect(contextOf(MEMORY_USER_PRIVATE_KEY)).toContain("我叫 Jin。")
  expect(context).not.toContain("不该带入")
  expect(contextOf(MEMORY_USER_PRIVATE_KEY)).not.toContain("不该带入")
  // 「背景、不是指令」那句由 ext 的登记外框加,渲染文件只装第一行的 projectKey 与用户的字。
  expect(context.split("\n")[0]).toBe("<!-- codepuppy-memory projectKey: /repo/a -->")

  const deleted = await call<{ ok: true; deleted: string[] }>("memory-delete", [saved.item.id])
  expect(deleted).toEqual({ ok: true, deleted: [saved.item.id] })
  expect(fs.existsSync(file)).toBe(false)
  // 项目条目都删了:文件留着(引擎的监听不因删除而失效),只是不再带这条。
  expect(contextOf("/repo/a")).not.toContain("用两个空格缩进。")
})

test("edit is guarded by revision; a candidate enters the context only after confirmation", async () => {
  fs.mkdirSync(path.join(workspace, "Memory"), { recursive: true })
  fs.writeFileSync(path.join(workspace, "Memory", "hint.md"), "---\nid: cand-1\ntitle: 候选\nscope: project:/repo/b\nstate: candidate\n---\n别用分号。\n")
  // 先让 /repo/b 有一份文件,才能看到候选没进去。
  await call("memory-upsert", { title: "已确认", body: "用 bun。", scope: { kind: "project", projectKey: "/repo/b" } })
  expect(contextOf("/repo/b")).not.toContain("别用分号。")
  const listed = (await call<MemoryItem[]>("memory-list")).find((item) => item.id === "cand-1")!
  expect(listed.state).toBe("candidate")
  const stale = await call("memory-upsert", { id: "cand-1", title: "候选", body: "改了", scope: listed.scope, baseRevision: "0000" })
  expect(stale).toMatchObject({ ok: false, code: "conflict" })
  const confirmed = await call<{ ok: true; item: MemoryItem }>("memory-confirm-candidate", "cand-1")
  expect(confirmed.item.state).toBe("active")
  expect(contextOf("/repo/b")).toContain("别用分号。")
  const read = await call<{ ok: true; body: string }>("memory-read", "cand-1")
  expect(read.body.trim()).toBe("别用分号。")
})

test("hand-written files without a header are listed with a path-derived id; bad input and foreign windows are refused", async () => {
  fs.mkdirSync(path.join(workspace, "Memory"), { recursive: true })
  fs.writeFileSync(path.join(workspace, "Memory", "notes.md"), "# 我的笔记\n内容\n")
  const [item] = await call<MemoryItem[]>("memory-list")
  expect(item).toMatchObject({ title: "我的笔记", scope: { kind: "unassigned" }, state: "active", relPath: "Memory/notes.md" })
  expect(item!.id.startsWith("path-")).toBe(true)
  expect(await call("memory-upsert", { title: "", body: "x", scope: { kind: "user-private" } })).toMatchObject({ ok: false, code: "invalid" })
  expect(await call("memory-delete", ["nope"])).toMatchObject({ ok: false, code: "not-found" })
  expect(await handlers.get("memory-list")!({ sender: { id: 9 } })).toEqual([])
  await call("memory-open-folder")
  expect(opened.at(-1)).toBe(path.join(workspace, "Memory"))
})

test("registering renders the context files from memories already on disk (edited while the app was closed)", () => {
  fs.mkdirSync(path.join(workspace, "Memory"), { recursive: true })
  fs.writeFileSync(path.join(workspace, "Memory", "me.md"), "---\nid: me-1\ntitle: 我\nscope: user-private\n---\n叫我 Jin。\n")
  fs.writeFileSync(path.join(workspace, "Memory", "tabs.md"), "---\nid: tabs-1\ntitle: 缩进\nscope: project:/repo/c\n---\n用 tab。\n")
  handlers.clear()
  registerMemoryIpc({ isAppRenderer: (id) => id === 1, globalRoot: () => globalRoot })
  expect(contextOf(MEMORY_USER_PRIVATE_KEY)).toContain("叫我 Jin。")
  expect(contextOf("/repo/c")).toContain("用 tab。")
})

// #2000 样张 #settings-memory-storage「在对话中使用记忆」:关掉 ⇒ 带入的那份文件写空(条目还在);打开 ⇒ 下一次重渲就带回来。
test("turning 在对话中使用记忆 off in settings empties what goes into conversations; turning it on brings it back", async () => {
  registerSettingsIpcHandlers()
  await call("memory-upsert", { title: "缩进偏好", body: "用两个空格缩进。", scope: { kind: "project", projectKey: "/repo/a" } })
  await call("memory-upsert", { title: "私人", body: "我叫 Jin。", scope: { kind: "user-private" } })
  expect(contextOf("/repo/a")).toContain("用两个空格缩进。")
  const setInject = async (inject: boolean) => {
    const read = (await call<{ ok: boolean; value: { memory: { inject: boolean; maxItems: number } }; revision: string }>("settings-read"))
    const written = await call<{ ok: boolean }>("settings-write", { value: { ...read.value, memory: { ...read.value.memory, inject } }, expectedRevision: read.revision })
    expect(written.ok).toBe(true)
  }
  await setInject(false)
  expect(contextOf("/repo/a")).not.toContain("用两个空格缩进。")
  expect(contextOf(MEMORY_USER_PRIVATE_KEY)).not.toContain("我叫 Jin。")
  expect((await call<MemoryItem[]>("memory-list")).map((item) => item.title).sort()).toEqual(["私人", "缩进偏好"])
  await setInject(true)
  expect(contextOf("/repo/a")).toContain("用两个空格缩进。")
  expect(contextOf(MEMORY_USER_PRIVATE_KEY)).toContain("我叫 Jin。")
})

// #2000 样张 #settings-memory-storage「每次最多带入 N 条」:设置写下去 ⇒ 下一次对话读到的条数跟着变(本项目的先、新的在前)。
test("每次最多带入 in settings caps how many memories the next conversation reads (this project first, newest first)", async () => {
  registerSettingsIpcHandlers()
  const { readMemoryContext } = await import("../../../ext/host/shared/memory-context-file")
  for (const n of [1, 2, 3]) {
    const saved = await call<{ ok: true; item: MemoryItem }>("memory-upsert", { title: `项目 ${n}`, body: `CP-P${n}`, scope: { kind: "project", projectKey: "/repo/a" } })
    const at = new Date(Date.UTC(2026, 11, 1, 0, 0, n))
    fs.utimesSync(path.join(workspace, saved.item.relPath), at, at)
  }
  await call("memory-upsert", { title: "私人", body: "CP-U1", scope: { kind: "user-private" } })
  const read = await call<{ ok: boolean; value: { memory: { inject: boolean; maxItems: number } }; revision: string }>("settings-read")
  expect(read.value.memory.maxItems).toBe(5)
  const carried = () => readMemoryContext(path.join(globalRoot, "memory-context"), "/repo/a").match(/CP-[PU]\d/g)
  expect(carried()).toEqual(["CP-P3", "CP-P2", "CP-P1", "CP-U1"])
  const written = await call<{ ok: boolean }>("settings-write", { value: { ...read.value, memory: { ...read.value.memory, maxItems: 2 } }, expectedRevision: read.revision })
  expect(written.ok).toBe(true)
  expect(carried()).toEqual(["CP-P3", "CP-P2"])
})
