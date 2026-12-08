// design §4.6 RuntimesService:本机组件就绪状态与安装/更新(LibreOffice / 本地语音模型 / CLI;WSL 只读)。
import type { RuntimeId, RuntimeInstallResult, RuntimeStatus } from "../../shared/domain-services"
import type { BuildIdentity } from "../../shared/build-identity"

export type { RuntimeAction, RuntimeId, RuntimeStatus } from "../../shared/domain-services"
export { formatBuildIdentity, type BuildIdentity } from "../../shared/build-identity"

export type RuntimesService = {
  status(): Promise<RuntimeStatus[]>
  installOrUpdate(id: Exclude<RuntimeId, "wsl">): Promise<RuntimeInstallResult>
  cancel(id: Exclude<RuntimeId, "wsl" | "cli">): Promise<boolean>
  onChange(cb: () => void): () => void
  /** 运行中这个包的版本、渠道、构建日期与系统(#2000 运行环境的「版本」卡)。 */
  buildIdentity(): Promise<BuildIdentity>
}

export const runtimesService: RuntimesService = {
  status: () => window.api.runtimes.status(),
  installOrUpdate: (id) => window.api.runtimes.installOrUpdate(id),
  cancel: (id) => window.api.runtimes.cancel(id),
  onChange: (cb) => window.api.runtimes.onChange(cb),
  buildIdentity: () => window.api.buildIdentity(),
}
