// #1084(#987 CHOICE=A,DECIDE #1078)—— 模型目录刷新失败的**用户可观察出口**(此前分类码被调用点吞掉,用户看不到)。
// 出口落在**刷新的产出端**(syncLiveAllowlist),所有入口共用同一个函数,调用点吞不掉。
//
// 与 codepuppy-contract-health 分工:那边只承载 `ContractIncompatibleError`;本模块承载「这次目录刷新的结局」(成功 `null`,
// 失败即分类码)。contract-incompatible 两边都记,renderer 靠契约横幅在场时自抑制避免重叠(见 Banner.tsx)。
import { ipcMain, type BrowserWindow } from "electron"
import type { CatalogFailureMeta, CatalogRefreshHealth } from "../../../ext/host/shared/codepuppy-model-types"
import { getLogger } from "./logging"

// REQ-237 `#1556`(方案 §2.1 / I10):两份目录(平台、BYOK 预置目录)的结局**按文档**各存一格,一份成功只清它自己那一格。
export type CatalogDocument = keyof CatalogRefreshHealth

const health: CatalogRefreshHealth = { platform: null, byok: null }
let getWindow: () => BrowserWindow | null = () => null

export function registerCatalogHealthIpcHandlers(window: () => BrowserWindow | null) {
  getWindow = window
  ipcMain.handle("codepuppy-catalog-health", () => getCatalogFailure())
}

/** 记录并广播一份目录这一次刷新的结局(`code === null` = 成功,只清它自己那一格)。推送与 invoke 两条都要有:
 *  启动那次刷新跑在窗口存在之前,只有推送的话它到不了 renderer。 */
export function reportCatalogRefresh(doc: CatalogDocument, code: string | null, meta: CatalogFailureMeta = {}) {
  const failure = code ? { code, at: new Date().toISOString(), ...meta } : null
  health[doc] = failure
  if (failure) getLogger().warn("codepuppy-catalog-health: model catalog refresh failed", { doc, ...failure })
  const window = getWindow()
  if (window && !window.isDestroyed()) window.webContents.send("codepuppy-catalog-failure", getCatalogFailure())
}

/** `#2017`:可能过一会儿自己好的失败(网络 / 超时 / 端点未就绪 / 5xx)—— 启动短退避只补试这一类。 */
export function isTransientCatalogFailure(code: string) {
  return code === "network" || code === "timeout" || code === "no-platform-endpoint" || /^http-5\d\d$/.test(code)
}

export function getCatalogFailure(): CatalogRefreshHealth {
  return { ...health }
}
