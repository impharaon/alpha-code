// alpha model-catalog IPC (main process). Exposes the applied model catalog (the platform snapshot and the
// BYOK catalog atomically applied by main, projected by codepuppy-models.ts; `#1556`) to the renderer's model
// picker. Read-only; no secrets.
//
// REQ-001:catalog 改为 effective 视图(内置 snapshot 按 B 网关 edition 白名单收窄 + liveSync 来源
// 标注)。`#1555` 起平台段读 main 原子写入的「已应用目录」,与 sidecar 的 buildCodePuppyModelConfig 同一份;
// 平台段的**唯一投影**在 codepuppy-live-allowlist.projectPlatformModels。
//
// **这里刻意不做刷新。** `models.catalog()` 不只被 picker 调用:composer 的模型链
// (renderer/codepuppy-ui/codepuppy-composer.tsx)也在调,且挂着会重跑的响应式依赖;picker 自身还因认证/
// 重试/目录变化重载。刷新只经 catalog-refresher.ts 的 requestCatalogRefresh(单飞 + 序号/身份仲裁)。
// 零调用的 `models-platform-live` IPC 已随 `#1555` 删除。

import { pinAppliedCatalog } from "../../../ext/host/main/codepuppy-live-allowlist"
import { ipcMain } from "electron"
import { getEffectiveCatalog } from "./codepuppy-platform-models"
import { requestCatalogRefresh } from "./catalog-refresher"
import { buildCodePuppyModelConfig, getModelCatalog } from "../../../ext/host/main/codepuppy-models"
import { existsSync } from "node:fs"
import { engineModelsPath, materializeGovernedModelsBase } from "./engine-explicit-config"
import { generationBootstrap } from "../../../ext/host/main/fork-bootstrap"

export function registerModelsIpcHandlers(userDataPath: string) {
  ipcMain.handle("models-catalog", () => getEffectiveCatalog(userDataPath))
  // #1557:清单失败提示上的「重试」—— 显式的手动触发,经同一个单飞入口;结局走 codepuppy-catalog-health 推送回来。
  ipcMain.handle("models-catalog-refresh", () => requestCatalogRefresh("manual"))
}

/** The downloaded LKG becomes one atomic picker/engine input before either consumer is notified. */
export function applyDownloadedModelCatalog(userDataPath: string, generation: number, notify: () => void, reload: () => void) {
  const before = JSON.stringify(getModelCatalog(userDataPath))
  pinAppliedCatalog(userDataPath, generation)
  notify()
  if (before === JSON.stringify(getModelCatalog(userDataPath))) return
  if (existsSync(engineModelsPath(userDataPath))) {
    const bootstrap = generationBootstrap("interactive")
    const models = buildCodePuppyModelConfig(userDataPath, bootstrap?.paths.userData === userDataPath ? {
      baseURL: bootstrap.platform.modelProxyBaseURL,
      disabled: bootstrap.switches.modelsDisabled,
      defaultModel: bootstrap.platform.defaultModelOverride,
    } : {})
    if (models) materializeGovernedModelsBase(userDataPath, models)
  }
  reload()
}
