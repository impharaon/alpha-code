// 设置 · 模型与服务商:平台模型目录、自带密钥与自定义节点测试。沿用既有 models / providers 通道(凭据仍归 main)。
import type { CustomProviderSummary, EffectiveCatalog, ProviderInput, ProviderKeyStatus, ProviderResult, ProviderTestInput, ProviderTestResult } from "../../../../ext/host/shared/codepuppy-model-types"

export type { ByokProvider, CustomProviderSummary, EffectiveCatalog, PlatformModel, ProviderInput, ProviderKeyState, ProviderKeyStatus, ProviderTestInput } from "../../../../ext/host/shared/codepuppy-model-types"

export const modelsService = {
  catalog: (): Promise<EffectiveCatalog> => window.api.models.catalog(),
  onCatalogChange: (cb: () => void) => window.api.models.subscribeCatalog(cb),
  keyStatus: (): Promise<ProviderKeyStatus> => window.api.providers.keyStatus(),
  setKey: (id: string, key: string): Promise<ProviderResult> => window.api.providers.setKey(id, key),
  removeKey: (id: string): Promise<ProviderResult> => window.api.providers.removeKey(id),
  test: (input: ProviderTestInput): Promise<ProviderTestResult> => window.api.providers.test(input),
  /** 测已保存的服务商:只给 id 与模型名,地址与密钥由 main 自己取。 */
  testSaved: (id: string, model: string): Promise<ProviderTestResult> => window.api.providers.testSaved(id, model),
  listCustom: (): Promise<CustomProviderSummary[]> => window.api.providers.listCustom(),
  /** 接入其它服务(OpenAI / Anthropic 兼容):密钥进钥匙串,定义进 main 的真源,引擎换代后可选。 */
  add: (input: ProviderInput): Promise<ProviderResult> => window.api.providers.add(input),
  /** 移除用户自己接入的服务(密钥与定义一起)。 */
  remove: (id: string): Promise<ProviderResult> => window.api.providers.remove(id),
}
