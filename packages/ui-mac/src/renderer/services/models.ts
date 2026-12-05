// 设置 · 模型与服务商:平台模型目录、自带密钥与自定义节点测试。沿用既有 models / providers 通道(凭据仍归 main)。
import type { EffectiveCatalog, ProviderKeyStatus, ProviderResult, ProviderTestInput, ProviderTestResult } from "../../shared/codepuppy-model-types"

export type { ByokProvider, EffectiveCatalog, PlatformModel, ProviderKeyState, ProviderKeyStatus, ProviderTestInput } from "../../shared/codepuppy-model-types"

export const modelsService = {
  catalog: (): Promise<EffectiveCatalog> => window.api.models.catalog(),
  onCatalogChange: (cb: () => void) => window.api.models.subscribeCatalog(cb),
  keyStatus: (): Promise<ProviderKeyStatus> => window.api.providers.keyStatus(),
  setKey: (id: string, key: string): Promise<ProviderResult> => window.api.providers.setKey(id, key),
  removeKey: (id: string): Promise<ProviderResult> => window.api.providers.removeKey(id),
  test: (input: ProviderTestInput): Promise<ProviderTestResult> => window.api.providers.test(input),
}
