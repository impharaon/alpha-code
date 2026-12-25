// Surface 失败诊断(main process)。REQ-089 硬切之后**没有 surface 解析器**:每个路由恒组合
// 它唯一的 Code Puppy 叶,不存在 legacy 发布态、`CODEPUPPY_SURFACE_*` env 覆盖、userData pin,也不存在
// 崩溃回退 —— 致命渲染错误进 Code Puppy Recovery(AC4),绝不改变 composition。
// 本模块只剩一件事:把一次 Code Puppy surface 的致命渲染错误落成脱敏诊断记录。
// 失败上报(codepuppy-surface-failure)落盘 <userData>/state/app.json.surfaceFailures:原子写(同目录 tmp +
// fsync + rename,ext-atomic-fs 原语)且 fail-closed；写入失败由 Recovery adapter 映射为可重试的
// 安全动作。Renderer 不上传原始错误文本；诊断记录只落稳定码，路径/secret 不进入 IPC 或状态文件。
// 文件损坏/不可读 → 按空处理(留一行日志)。

import { app, ipcMain } from "electron"
import { writeLayerFile } from "../../../ext/host/main/layer-file"
import { readAppState } from "./layer-state"
import { type SurfaceId } from "../shared/codepuppy-surfaces"
import { getLogger } from "./logging"
import { RECOVERY_CODES } from "../shared/recovery"
import type { RecoveryService, SurfaceRecoveryRequest } from "./recovery-service"
import { layoutPaths } from "../../../ext/host/main/user-data-layout"

const SURFACE_IDS = ["home", "newSession", "session"] as const
export type SurfaceFailure = { at: string; appVersion: string; error: string }
export type SurfaceFile = {
  failures?: Partial<Record<SurfaceId, SurfaceFailure>>
}

const isSurfaceId = (v: unknown): v is SurfaceId =>
  typeof v === "string" && (SURFACE_IDS as readonly string[]).includes(v)

const surfaceFilePath = (userDataPath: string) => layoutPaths(userDataPath).app

// getLogger() 在单测(未 initLogging)下为 undefined —— 静默跳过,日志非契约。
const log = (level: "info" | "warn", message: string) => getLogger()?.[level](message)

/** 读 <userData>/state/app.json.surfaceFailures 并逐项形状校验(残缺 failure 条目丢弃;任何遗留的发布态
 *  pin 字段一律忽略 —— 它不再有语义)。
 *  文件缺失 → 空;存在但损坏/不可读 → 空 + 一行日志(不含路径)。 */
export function readSurfaceFile(userDataPath: string): SurfaceFile {
  return surfaceDiagnostics(readAppState(userDataPath, message => log("warn", message)).surfaceFailures)
}

function surfaceDiagnostics(value: unknown): SurfaceFile {
  const out: SurfaceFile = {}
  if (!value || typeof value !== "object" || Array.isArray(value)) return out
  const failures = value as Record<string, unknown>
  for (const id of SURFACE_IDS) {
    const f = failures[id]
    if (f && typeof f === "object" && "at" in f && typeof f.at === "string" && "appVersion" in f && typeof f.appVersion === "string" && "error" in f && typeof f.error === "string")
      (out.failures ??= {})[id] = { at: f.at, appVersion: f.appVersion, error: f.error }
  }
  return out
}

/** 记录一次 Code Puppy surface 的致命渲染错误(仅作脱敏诊断，不参与 composition)。
 *  未知 surface id 直接拒绝(throw → IPC promise reject)；只落稳定码，不接收 renderer 错误文本。
 *  #334 r1:写入走 writeLayerFile(同目录 tmp + fsync + rename——覆盖中断不会留半截文件)
 *  且 fail-closed:落盘失败同样 throw(重抛干净错误,不带文件路径)，由 Recovery 呈现保存失败动作。 */
export function recordSurfaceFailure(userDataPath: string, appVersion: string, payload: { surface: SurfaceId }): void {
  if (!payload || !isSurfaceId(payload.surface)) throw new Error("codepuppy-surfaces: unknown surface id")
  const appState = readAppState(userDataPath, message => log("warn", message))
  const current = surfaceDiagnostics(appState.surfaceFailures)
  const next: SurfaceFile = {
    ...current,
    failures: {
      ...current.failures,
      [payload.surface]: { at: new Date().toISOString(), appVersion, error: RECOVERY_CODES.surfaceCrashed },
    },
  }
  try {
    writeLayerFile(surfaceFilePath(userDataPath), JSON.stringify({ ...appState, surfaceFailures: next.failures }))
  } catch {
    log("warn", "codepuppy-surfaces: failed to persist surface failure record")
    throw new Error("codepuppy-surfaces: failed to persist surface failure record")
  }
}

/** 注册 surface IPC(index.ts 与其他 register*IpcHandlers 同点调用)。 */
export function registerSurfaceIpc(userDataPath: string, recovery: RecoveryService) {
  ipcMain.handle("codepuppy-surface-failure", (event, payload: SurfaceRecoveryRequest) =>
    recovery.startSurface(payload, event.sender.id, (failure) =>
      recordSurfaceFailure(userDataPath, app.getVersion(), failure),
    ),
  )
}
