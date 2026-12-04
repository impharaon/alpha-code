// runtimes —— design §4.6 RuntimesService / spec BR-08、AC-12:本机组件的就绪状态与安装/更新入口,复用既有安装器。
//   · libreoffice:随包清单钉住的 LibreOffice。就绪 = 解压目录里的 `document-runtime.json` 与当前钉版一致
//     (document-runtime.ts 用同一份标记判定复用);安装 = 经主进程钉版文件权威下载归档,首次生成文档时由引擎这一代解压与核验。
//   · sensevoice:本地语音模型(speech-model/any/sensevoice-*),就绪 = 钉版文件已在缓存且大小相符;安装 = 同一权威下载并整份核验。
//   · cli:本版本没有可安装的命令行工具(preload 的 installCli 在 main 没有处理器,electron-builder.config.ts 已登记为死通道)。
//   · wsl:只在 Windows 上有;只读,动作是跳到既有 WSL 设置。
// 下载进度同时报给活动胶囊(runtime-download),在途下载可从胶囊取消(取消口就是这次下载的 AbortController)。
import * as fs from "node:fs"
import { join } from "node:path"
import { BrowserWindow, ipcMain } from "electron"
import type { PinnedFileDelivery } from "../../../util/src/codepuppy-connector-launch"
import type { PinnedFileId, PinnedFiles } from "../../../util/src/codepuppy-pinned-files"
import type { RuntimeId, RuntimeInstallResult, RuntimeStatus } from "../shared/domain-services"
import { activityHub, type ActivityHub } from "./activity-ipc"
import { documentRuntimeLocations } from "./document-runtime"

type Pin = PinnedFiles["files"][number]
type Files = {
  targetPath(id: PinnedFileId): string
  ensureFile(id: PinnedFileId, signal: AbortSignal, progress: (received: number, total: number) => void): Promise<PinnedFileDelivery>
}

const LABEL: Record<Exclude<RuntimeId, "cli" | "wsl">, string> = { libreoffice: "文档转换组件", sensevoice: "本地语音识别模型" }

export function createRuntimes(deps: {
  manifest: PinnedFiles
  /** 宿主平台(`darwin-arm64` / `win32-x64`);不在发布平台内 = 无 LibreOffice。 */
  launcherPlatform: "darwin-arm64" | "win32-x64" | undefined
  osPlatform: NodeJS.Platform
  userData: string
  files: () => Files
  hub?: ActivityHub
}) {
  const hub = deps.hub ?? activityHub
  const listeners = new Set<() => void>()
  const inflight = new Map<RuntimeId, { controller: AbortController; done: number; total?: number; error?: string }>()
  const failures = new Map<RuntimeId, string>()
  const changed = () => {
    for (const listener of listeners) listener()
  }

  const pinOf = (id: "libreoffice" | "sensevoice"): Pin | undefined =>
    id === "libreoffice"
      ? deps.manifest.files.find((file) => file.family === "libreoffice" && file.target === deps.launcherPlatform)
      : deps.manifest.files.find((file) => file.family === "speech-model" && file.id.startsWith("speech-model/any/sensevoice-"))

  const cached = (pin: Pin) => {
    try {
      return fs.statSync(deps.files().targetPath(pin.id)).size === pin.bytes
    } catch {
      return false
    }
  }

  function libreoffice(): RuntimeStatus {
    const pin = pinOf("libreoffice")
    if (!pin || !deps.launcherPlatform) return { id: "libreoffice", state: "unsupported", detail: "这个平台没有发布文档转换组件", actions: [] }
    const destination = join(documentRuntimeLocations(deps.userData).programs, deps.launcherPlatform)
    let installed: { pinId?: string; pinSha256?: string; version?: string } | undefined
    try {
      for (const version of fs.readdirSync(destination)) {
        const marker = JSON.parse(fs.readFileSync(join(destination, version, "document-runtime.json"), "utf8")) as { pinId?: string; pinSha256?: string }
        if (marker.pinId === pin.id && marker.pinSha256 === pin.sha256) installed = { ...marker, version }
        else installed ??= { ...marker, version }
      }
    } catch {
      /* 还没解压过。 */
    }
    const base = progressOrFailure("libreoffice")
    if (base) return { ...base, version: pin.version }
    if (installed?.pinId === pin.id && installed.pinSha256 === pin.sha256) return { id: "libreoffice", state: "ready", version: pin.version, actions: [] }
    if (cached(pin)) return { id: "libreoffice", state: "ready", version: pin.version, detail: "已下载,首次生成文档时完成安装", actions: [] }
    if (installed) return { id: "libreoffice", state: "missing", version: installed.version, detail: `可更新到 ${pin.version}`, actions: ["update"] }
    return { id: "libreoffice", state: "missing", version: pin.version, actions: ["install"] }
  }

  function sensevoice(): RuntimeStatus {
    const pin = pinOf("sensevoice")
    if (!pin) return { id: "sensevoice", state: "unsupported", actions: [] }
    const base = progressOrFailure("sensevoice")
    if (base) return { ...base, version: pin.version }
    return cached(pin) ? { id: "sensevoice", state: "ready", version: pin.version, actions: [] } : { id: "sensevoice", state: "missing", version: pin.version, actions: ["install"] }
  }

  function progressOrFailure(id: "libreoffice" | "sensevoice"): RuntimeStatus | undefined {
    const running = inflight.get(id)
    if (running) return { id, state: "installing", progress: { done: running.done, ...(running.total ? { total: running.total } : {}) }, actions: [] }
    const error = failures.get(id)
    return error ? { id, state: "error", detail: error, actions: ["repair"] } : undefined
  }

  return {
    status(): RuntimeStatus[] {
      return [
        libreoffice(),
        sensevoice(),
        { id: "cli", state: "unsupported", detail: "这个版本不提供命令行工具", actions: [] },
        deps.osPlatform === "win32" ? { id: "wsl", state: "ready", actions: ["open-settings"] } : { id: "wsl", state: "unsupported", detail: "只在 Windows 上可用", actions: [] },
      ]
    },
    async installOrUpdate(id: Exclude<RuntimeId, "wsl">): Promise<RuntimeInstallResult> {
      if (id === "cli") return { ok: false, code: "unsupported", message: "这个版本不提供命令行工具" }
      const pin = pinOf(id)
      if (!pin || (id === "libreoffice" && !deps.launcherPlatform)) return { ok: false, code: "unsupported" }
      if (inflight.has(id)) return { ok: false, code: "busy" }
      const controller = new AbortController()
      const running: { controller: AbortController; done: number; total?: number } = { controller, done: 0, total: pin.bytes }
      inflight.set(id, running)
      failures.delete(id)
      const activityId = `runtime-download:${id}`
      const report = (status: "running" | "success" | "error" | "cancelled", error?: string) =>
        hub.upsert(
          { id: activityId, kind: "runtime-download", title: LABEL[id], status, progress: { done: running.done, total: running.total, unit: "bytes" }, ...(error ? { error } : {}) },
          () => {
            controller.abort()
            return { ok: true }
          },
        )
      report("running")
      changed()
      try {
        const delivery = await deps.files().ensureFile(pin.id, controller.signal, (received, total) => {
          running.done = received
          running.total = total || pin.bytes
          report("running")
          changed()
        })
        if (delivery.result.ok) {
          running.done = running.total ?? pin.bytes
          report("success")
          return { ok: true }
        }
        const reason = delivery.failure?.detail ?? delivery.result.error
        if (delivery.result.error === "cancelled") report("cancelled")
        else {
          failures.set(id, reason)
          report("error", reason)
        }
        return { ok: false, code: "failed", message: reason }
      } finally {
        inflight.delete(id)
        changed()
      }
    },
    subscribe(listener: () => void) {
      listeners.add(listener)
      return () => listeners.delete(listener)
    },
  }
}

export function registerRuntimesIpc(input: { isAppRenderer: (id: number) => boolean } & Parameters<typeof createRuntimes>[0]) {
  const runtimes = createRuntimes(input)
  runtimes.subscribe(() => {
    for (const win of BrowserWindow.getAllWindows())
      if (!win.webContents.isDestroyed() && input.isAppRenderer(win.webContents.id)) win.webContents.send("runtimes-changed")
  })
  ipcMain.handle("runtimes-status", (event) => (input.isAppRenderer(event.sender.id) ? runtimes.status() : []))
  ipcMain.handle("runtimes-install", (event, id: unknown) =>
    input.isAppRenderer(event.sender.id) && (id === "libreoffice" || id === "sensevoice" || id === "cli")
      ? runtimes.installOrUpdate(id)
      : ({ ok: false, code: "unsupported" } as const),
  )
}
