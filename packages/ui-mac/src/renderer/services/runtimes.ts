// design §4.6 RuntimesService:本机组件就绪状态与安装/更新(LibreOffice / 本地语音模型 / CLI;WSL 只读)。
import type { RuntimeId, RuntimeInstallResult, RuntimeStatus } from "../../shared/domain-services"

export type { RuntimeAction, RuntimeId, RuntimeStatus } from "../../shared/domain-services"

export type RuntimesService = {
  status(): Promise<RuntimeStatus[]>
  installOrUpdate(id: Exclude<RuntimeId, "wsl">): Promise<RuntimeInstallResult>
  onChange(cb: () => void): () => void
}

export const runtimesService: RuntimesService = {
  status: () => window.api.runtimes.status(),
  installOrUpdate: (id) => window.api.runtimes.installOrUpdate(id),
  onChange: (cb) => window.api.runtimes.onChange(cb),
}
