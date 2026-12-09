// runtimes —— design §4.6 RuntimesService / spec BR-08、AC-12:本机组件的就绪状态与安装/更新入口,复用既有安装器。
//   · libreoffice:随包清单钉住的 LibreOffice。就绪 = 解压目录里的 `document-runtime.json` 与当前钉版一致且 soffice 在位
//     (document-runtime.ts 只在核验通过、即发布 phase "ready" 之前写这份标记);只下载了归档、还没解压核验 ⇒ 不算就绪。
//     安装 = 经主进程钉版文件权威下载归档,首次生成文档时由引擎这一代解压与核验。
//   · sensevoice:本地语音模型(speech-model/any/sensevoice-*),就绪 = 钉版文件已在缓存且大小相符;安装 = 同一权威下载并整份核验。
//   · cli:`~/.local/bin/codepuppy` 启动脚本(cli-installer.ts,与菜单「安装 CLI…」的 install-cli 同一个安装器)。
//   · wsl:只在 Windows 上有;只读,动作是跳到既有 WSL 设置。
// 下载进度同时报给活动胶囊(runtime-download),在途下载可从胶囊取消(取消口就是这次下载的 AbortController)。
import * as fs from "node:fs"
import { join } from "node:path"
import { BrowserWindow, ipcMain } from "electron"
import type { PinnedFileDelivery } from "../../../util/src/codepuppy-connector-launch"
import type { PinnedFileId, PinnedFiles } from "../../../util/src/codepuppy-pinned-files"
import type { RuntimeId, RuntimeInstallResult, RuntimeStatus } from "../shared/domain-services"
import { activityHub, type ActivityHub } from "./activity-ipc"
import { cliInstaller as defaultCliInstaller, type CliInstaller } from "./cli-installer"
import { documentRuntimeExecutable, documentRuntimeLocations } from "./document-runtime"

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
  cli?: CliInstaller
}) {
  const hub = deps.hub ?? activityHub
  const cli = deps.cli ?? defaultCliInstaller
  const listeners = new Set<() => void>()
  const inflight = new Map<RuntimeId, { controller: AbortController; done: number; total?: number; error?: string }>()
  const failures = new Map<RuntimeId, string>()
  /** 每个组件的下载尝试次数,只在本进程内递增(§4.16,`#1976`):每次尝试是独立的活动条目,用时从这一次算起。 */
  const attempts = new Map<RuntimeId, number>()
  const changed = () => {
    for (const listener of listeners) listener()
  }

  const pinOf = (id: "libreoffice" | "sensevoice"): Pin | undefined =>
    id === "libreoffice"
      ? deps.manifest.files.find((file) => file.family === "libreoffice" && file.target === deps.launcherPlatform)
      : deps.manifest.files.find((file) => file.family === "speech-model" && file.id.startsWith("speech-model/any/sensevoice-"))

  /** 一个路径在盘上实占多少字节(目录逐层累加,符号链接不跟);读不到 ⇒ 0。 */
  const diskBytes = (target: string): number => {
    let stat: fs.Stats
    try {
      stat = fs.lstatSync(target)
    } catch {
      return 0
    }
    if (!stat.isDirectory()) return stat.size
    let names: string[] = []
    try {
      names = fs.readdirSync(target)
    } catch {
      return 0
    }
    return names.reduce((sum, name) => sum + diskBytes(join(target, name)), 0)
  }
  /** 核验过的解压目录不会再变:量一次就记住(LibreOffice 有上千个文件,设置页每次打开都重量不值得)。 */
  const installedBytes = new Map<string, number>()
  const installedDirBytes = (dir: string) => {
    const known = installedBytes.get(dir)
    if (known !== undefined) return known
    const bytes = diskBytes(dir)
    installedBytes.set(dir, bytes)
    return bytes
  }

  const cached = (pin: Pin) => {
    try {
      return fs.statSync(deps.files().targetPath(pin.id)).size === pin.bytes
    } catch {
      return false
    }
  }

  /** 就绪判据的唯一实现;就绪时同时交出 soffice 与钉版(#1964 高保真预览用它定缓存名,钉版 id 含 `/`)。 */
  function inspectLibreoffice(): { status: RuntimeStatus; ready?: { executable: string; pinSha256: string }; installedDir?: string } {
    const pin = pinOf("libreoffice")
    if (!pin || !deps.launcherPlatform) return { status: { id: "libreoffice", state: "unsupported", detail: "这个平台没有发布文档转换组件", actions: [] } }
    const destination = join(documentRuntimeLocations(deps.userData).programs, deps.launcherPlatform)
    let installed: { pinId?: string; pinSha256?: string; version?: string; verified: boolean; executable?: string } | undefined
    let versions: string[] = []
    try {
      versions = fs.readdirSync(destination)
    } catch {
      /* 还没解压过。 */
    }
    for (const version of versions) {
      let marker: { pinId?: string; pinSha256?: string }
      try {
        marker = JSON.parse(fs.readFileSync(join(destination, version, "document-runtime.json"), "utf8"))
      } catch {
        continue
      }
      const current = marker.pinId === pin.id && marker.pinSha256 === pin.sha256
      const executable = documentRuntimeExecutable(join(destination, version), deps.launcherPlatform)
      const verified = current && fs.existsSync(executable)
      if (verified) installed = { ...marker, version, verified, executable }
      else installed ??= { ...marker, version, verified: false }
    }
    const base = progressOrFailure("libreoffice")
    if (base) return { status: { ...base, version: pin.version } }
    if (installed?.verified && installed.executable)
      return {
        status: { id: "libreoffice", state: "ready", version: pin.version, actions: [] },
        ready: { executable: installed.executable, pinSha256: pin.sha256 },
        installedDir: join(destination, installed.version!),
      }
    // 归档已下载且核过钉版:用户这边已经没有要做的事(首次生成文档时引擎自己解压核验),设置页说「就绪」。
    // 高保真预览仍只认解压核验过的那一份(上面的 `ready` 字段,libreofficeReady)。
    if (cached(pin)) return { status: { id: "libreoffice", state: "ready", version: pin.version, actions: [] } }
    if (installed) return { status: { id: "libreoffice", state: "missing", version: installed.version, detail: `可更新到 ${pin.version}`, actions: ["update"] } }
    return { status: { id: "libreoffice", state: "missing", version: pin.version, actions: ["install"] } }
  }
  const libreoffice = (): RuntimeStatus => inspectLibreoffice().status

  function sensevoice(): RuntimeStatus {
    const pin = pinOf("sensevoice")
    if (!pin) return { id: "sensevoice", state: "unsupported", actions: [] }
    const base = progressOrFailure("sensevoice")
    if (base) return { ...base, version: pin.version }
    return cached(pin) ? { id: "sensevoice", state: "ready", version: pin.version, actions: [] } : { id: "sensevoice", state: "missing", version: pin.version, actions: ["install"] }
  }

  function cliStatus(): RuntimeStatus {
    const current = cli.state()
    if (current.state === "unsupported") return { id: "cli", state: "unsupported", detail: current.detail, actions: [] }
    if (current.state === "blocked") return { id: "cli", state: "error", detail: `${current.path} 已被别的程序占用,没有覆盖`, actions: [] }
    if (current.state === "ready")
      return { id: "cli", state: "ready", detail: current.onPath ? `终端里输入 codepuppy 打开(${current.path})` : `已装到 ${current.path};把 ~/.local/bin 加进 PATH 后可在终端里输入 codepuppy`, actions: [] }
    const error = failures.get("cli")
    if (error) return { id: "cli", state: "error", detail: error, actions: ["repair"] }
    return current.repair ? { id: "cli", state: "missing", detail: current.detail, actions: ["repair"] } : { id: "cli", state: "missing", actions: ["install"] }
  }

  function progressOrFailure(id: "libreoffice" | "sensevoice"): RuntimeStatus | undefined {
    const running = inflight.get(id)
    if (running) return { id, state: "installing", progress: { done: running.done, ...(running.total ? { total: running.total } : {}) }, actions: [] }
    const error = failures.get(id)
    return error ? { id, state: "error", detail: error, actions: ["repair"] } : undefined
  }

  return {
    /** #1964 design §4.12:与 `status()` 里 libreoffice 的 `ready` 同一判据;不就绪返回 undefined,不触发下载或解压。 */
    libreofficeReady(): { executable: string; pinSha256: string } | undefined {
      return inspectLibreoffice().ready
    },
    status(): RuntimeStatus[] {
      // #2000 运行环境:装好了写它在盘上实占的大小(下载的归档 + 解压核验过的目录);没装写要下载多大。
      const sized = (status: RuntimeStatus, pin: Pin | undefined, onDisk: () => number): RuntimeStatus => {
        if (!pin) return status
        const bytes = status.state === "ready" ? onDisk() : 0
        return { ...status, bytes: bytes || pin.bytes }
      }
      const lo = inspectLibreoffice()
      const loPin = pinOf("libreoffice")
      const voicePin = pinOf("sensevoice")
      const archiveBytes = (pin: Pin | undefined) => (pin ? diskBytes(deps.files().targetPath(pin.id)) : 0)
      return [
        sized(lo.status, loPin, () => archiveBytes(loPin) + (lo.installedDir ? installedDirBytes(lo.installedDir) : 0)),
        sized(sensevoice(), voicePin, () => archiveBytes(voicePin)),
        cliStatus(),
        deps.osPlatform === "win32" ? { id: "wsl", state: "ready", actions: ["open-settings"] } : { id: "wsl", state: "unsupported", detail: "只在 Windows 上可用", actions: [] },
      ]
    },
    async installOrUpdate(id: Exclude<RuntimeId, "wsl">): Promise<RuntimeInstallResult> {
      if (id === "cli") {
        const current = cli.state()
        if (current.state === "unsupported") return { ok: false, code: "unsupported", message: current.detail }
        try {
          cli.install()
          failures.delete("cli")
          return { ok: true }
        } catch (error) {
          const message = error instanceof Error ? error.message : String(error)
          failures.set("cli", message)
          return { ok: false, code: "failed", message }
        } finally {
          changed()
        }
      }
      const pin = pinOf(id)
      if (!pin || (id === "libreoffice" && !deps.launcherPlatform)) return { ok: false, code: "unsupported" }
      if (inflight.has(id)) return { ok: false, code: "busy" }
      const controller = new AbortController()
      const running: { controller: AbortController; done: number; total?: number } = { controller, done: 0, total: pin.bytes }
      inflight.set(id, running)
      failures.delete(id)
      const attempt = (attempts.get(id) ?? 0) + 1
      attempts.set(id, attempt)
      const activityId = `runtime-download:${id}:${attempt}`
      const report = (status: "running" | "success" | "error" | "cancelled", error?: string) =>
        hub.upsert(
          { id: activityId, kind: "runtime-download", title: LABEL[id], source: id, status, progress: { done: running.done, total: running.total, unit: "bytes" }, ...(error ? { error } : {}) },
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
        // 用户主动取消不是失败:不记失败、不出「重试」(§4.16,`#1974`)。
        if (delivery.result.error === "cancelled") {
          report("cancelled")
          return { ok: false, code: "cancelled" }
        }
        const reason = delivery.failure?.detail ?? delivery.result.error
        failures.set(id, reason)
        report("error", reason)
        return { ok: false, code: "failed", message: reason }
      } finally {
        inflight.delete(id)
        changed()
      }
    },
    /** 取消这个组件在途的下载(与活动胶囊的取消是同一个 AbortController);没有在途下载 ⇒ false。 */
    cancel(id: RuntimeId): boolean {
      const running = inflight.get(id)
      if (!running) return false
      running.controller.abort()
      return true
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
  ipcMain.handle("runtimes-cancel", (event, id: unknown) =>
    input.isAppRenderer(event.sender.id) && (id === "libreoffice" || id === "sensevoice") ? runtimes.cancel(id) : false,
  )
  return runtimes
}
