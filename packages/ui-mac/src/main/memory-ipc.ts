// memory —— design §4.6 MemoryService 的 IPC 面(ADR-025/031/045)。真源与重渲在 codepuppy-memory.ts;这里只做
// 渲染进程校验、打开文件夹,以及对 Memory/ 的外部改动(用户在编辑器里改文件)做同一条重渲 + 通知。
import * as fs from "node:fs"
import * as path from "node:path"
import { BrowserWindow, ipcMain, shell } from "electron"
import { codepuppyUserWorkspaceDir, ensureUserWorkspaceDir } from "./codepuppy-user-workspace"
import { createMemoryStore, type MemoryStore } from "../../../ext/host/main/codepuppy-memory"
import type { MemoryUpsertInput } from "../shared/domain-services"
import { MEMORY_CONTEXT_DIR, MEMORY_DEFAULT_MAX_ITEMS } from "../../../ext/host/shared/memory-context"
import { onSettingsWritten, readSettingsValue } from "./settings-ipc"

export const MEMORY_DIRNAME = "Memory"

export function memoryDir() {
  return path.join(codepuppyUserWorkspaceDir(), MEMORY_DIRNAME)
}

/** 外部改动走同一条重渲;去抖后通知界面重读。目录不存在时等首次写入再开始监听。 */
export function watchMemory(input: { store: MemoryStore; dir: () => string; changed: () => void; debounceMs?: number }) {
  let watcher: fs.FSWatcher | undefined
  let timer: ReturnType<typeof setTimeout> | undefined
  const fire = () => {
    timer = undefined
    try {
      input.store.render()
    } catch {
      /* 渲染失败不影响真源;下次写入再试。 */
    }
    input.changed()
  }
  const ensure = () => {
    if (watcher) return
    try {
      watcher = fs.watch(input.dir(), () => {
        if (timer) clearTimeout(timer)
        timer = setTimeout(fire, input.debounceMs ?? 150)
      })
      watcher.on("error", () => {
        watcher?.close()
        watcher = undefined
      })
    } catch {
      /* 目录还没建。 */
    }
  }
  ensure()
  return {
    ensure,
    close() {
      if (timer) clearTimeout(timer)
      watcher?.close()
      watcher = undefined
    },
  }
}

export function registerMemoryIpc(input: { isAppRenderer: (id: number) => boolean; globalRoot: () => string }) {
  const store = createMemoryStore({
    memoryDir,
    contextDir: () => path.join(input.globalRoot(), MEMORY_CONTEXT_DIR),
    injectEnabled: () => readSettingsValue()?.memory.inject ?? true,
    maxItems: () => readSettingsValue()?.memory.maxItems ?? MEMORY_DEFAULT_MAX_ITEMS,
  })
  const changed = () => {
    for (const win of BrowserWindow.getAllWindows())
      if (!win.webContents.isDestroyed() && input.isAppRenderer(win.webContents.id)) win.webContents.send("memory-changed")
  }
  const watcher = watchMemory({ store, dir: memoryDir, changed })
  // 「在对话中使用记忆」「每次最多带入」改了:按新设置重渲带入的那份文件与条数(下一次请求即生效)。
  onSettingsWritten(() => {
    try {
      store.render()
    } catch (error) {
      console.warn("[memory] render after settings change failed", error)
    }
  })
  // 启动时按磁盘上已有的记忆重渲一次:关着应用时改过的条目,第一条消息就带对的那份。
  try {
    store.render()
  } catch (error) {
    console.warn("[memory] startup render failed", error)
  }
  const allowed = (event: Electron.IpcMainInvokeEvent) => input.isAppRenderer(event.sender.id)
  const denied = { ok: false, code: "invalid", message: "not an app window" } as const
  const writable = () => {
    if (!ensureUserWorkspaceDir()) return false
    fs.mkdirSync(memoryDir(), { recursive: true })
    watcher.ensure()
    return true
  }
  ipcMain.handle("memory-list", (event) => (allowed(event) ? store.list() : []))
  ipcMain.handle("memory-read", (event, id: unknown) => (allowed(event) && typeof id === "string" ? store.read(id) : denied))
  ipcMain.handle("memory-upsert", (event, raw: unknown) => {
    if (!allowed(event) || !raw || typeof raw !== "object") return denied
    if (!writable()) return { ok: false, code: "io", message: "the user workspace folder is not available" }
    return store.upsert(raw as MemoryUpsertInput)
  })
  ipcMain.handle("memory-delete", (event, ids: unknown) => (allowed(event) && Array.isArray(ids) ? store.delete(ids as string[]) : denied))
  ipcMain.handle("memory-confirm-candidate", (event, id: unknown) => (allowed(event) && typeof id === "string" ? store.confirmCandidate(id) : denied))
  ipcMain.handle("memory-open-folder", async (event) => {
    if (!allowed(event) || !writable()) return
    await shell.openPath(memoryDir())
  })
}
