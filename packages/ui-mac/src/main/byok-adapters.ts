import type { ByokCatalogV2 } from "@codepuppy/contracts-consumer"
import { byokEngineId } from "../shared/codepuppy-model-types"

// REQ-237 `#1556`(方案 docs/design/req236-catalog-and-model.md §2.3)—— BYOK 的 **App 内置适配器表**。
//
// 决定「用户的 Key 发去哪」的三样东西只在这里:端点 `baseURL`、Key 名 `keyEnv`(钥匙串 → env → 密钥文件名)、
// 协议适配器 `compat`(→ 引擎 npm)。远程 BYOK 目录(`GET /v1/byok-catalog`)只提供模型与展示元数据;它若带这些
// 字段,schema 整份拒绝(ByokCatalogV2 每层 additionalProperties:false),它列出的 provider 不在本表里就被跳过 ——
// 所以远程数据改不了 Key 的去向,也给不了引擎新的出网放行主机(放行集合从注入的 baseURL 派生,network-egress-derived.ts)。
//
// 四个直接读者只认本表(方案 §2.3 读者迁移表):Key 映射(codepuppy-byok-keys.ts)、要物化的密钥文件集合
// (codepuppy-secret-files.ts,含会删「不在 wanted 集」旧文件的清理分支)、Key 状态(codepuppy-provider-status.ts)、
// 保留 id(ext-config.ts)。加一个新供应商 = 发版(方案 §2.9 第 1 条)。
//
// electron-free:sidecar 经 codepuppy-models.ts 读。

export type ByokAdapter = {
  id: string
  compat: "openai" | "anthropic"
  baseURL: string
  keyEnv: string
  /** 引擎的**原生**协议包(`@opencode/ai/providers/...`),缺省 = 按 `compat` 走 aisdk 通用包。
   *  引擎只按 providerID 给原生包(core/src/aisdk-native.ts HOSTS:`moonshotai` / `minimax`),而直连节点的引擎 id 是
   *  `<id>-byok`,永远查不到 —— 于是 MiniMax 少发 `reasoning_split`、Moonshot 的 max_tokens 字段走错(#1852)。
   *  这里直接点名包,上游 `resolve()` 对内置包原样放行。 */
  nativePackage?: string
}

export const BYOK_ADAPTERS: readonly ByokAdapter[] = [
  {
    id: "deepseek",
    compat: "openai",
    baseURL: "https://api.deepseek.com/v1",
    keyEnv: "DEEPSEEK_API_KEY",
  },
  {
    id: "zhipuai",
    compat: "openai",
    baseURL: "https://open.bigmodel.cn/api/paas/v4",
    keyEnv: "ZHIPU_API_KEY",
  },
  {
    id: "minimax",
    compat: "openai",
    baseURL: "https://api.minimaxi.com/v1",
    keyEnv: "MINIMAX_API_KEY",
    nativePackage: "@opencode/ai/providers/minimax/chat",
  },
  {
    id: "alibaba",
    compat: "openai",
    baseURL: "https://dashscope.aliyuncs.com/compatible-mode/v1",
    keyEnv: "DASHSCOPE_API_KEY",
  },
  {
    id: "moonshot",
    compat: "openai",
    baseURL: "https://api.moonshot.cn/v1",
    keyEnv: "MOONSHOT_API_KEY",
    nativePackage: "@opencode/ai/providers/moonshot/chat",
  },
]

export function byokAdapter(id: string): ByokAdapter | undefined {
  return BYOK_ADAPTERS.find((adapter) => adapter.id === id)
}

/** Catalog values never choose a credential destination; pairing belongs to this built-in table. */
export function byokOutputCaps(catalog: ByokCatalogV2) {
  return catalog.providers.flatMap((provider) => {
    const adapter = byokAdapter(provider.id)
    return adapter ? provider.models.flatMap((model) => model.max_output_tokens === undefined ? [] : [{ engineProviderID: byokEngineId(provider.id), apiModelID: model.id, baseURL: adapter.baseURL, value: model.max_output_tokens }]) : []
  })
}
