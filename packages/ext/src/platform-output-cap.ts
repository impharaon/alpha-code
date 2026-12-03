// 「这个 provider 是平台代理节点」的唯一判据(REQ-153 #1238 起;平台凭据头 platform-credential-header.ts 用它)。
//
// `#1896`:这个文件原来还有 `platformOutputCap` —— 对平台代理节点**不发** `max_tokens`,让网关按 route 上限填。真实输出上限
// 随 ModelCatalogV4 `limits` 进引擎之后,输出预算改由 output-budget.ts 对平台与直连按同一条规则算(目录真实上限、不越过剩余
// 窗口;网关仍以 `min(客户端值, route.maxOutputTokens)` 封顶),这条腿随之删除。文件名是历史名。
//
// ── 判据:哪个节点是「平台代理」────────────────────────────────────────────────────────────
//   注入侧(`ui-mac/src/main/codepuppy-models.ts`)只在启动文档 `platform.modelProxyBaseURL` 存在时创建平台节点,且把
//   `options.baseURL` **逐字**写成该值(`#1698` G2:main 写进文档,不再经 sidecar 环境)。
//   于是「provider.options.baseURL === platform.modelProxyBaseURL」与注入侧是同一个事实,不需要第二份 id 清单。
//   严格相等(不 normalize 尾斜杠):两边写的是同一个字符串,normalize 只会引入一格「看起来相等其实
//   不是同一节点」的判断。直连 BYOK / 用户自定义节点 baseURL 不同 ⇒ 不是平台节点。

export type PlatformOutputCapInput = {
  /** provider 的 `baseURL`(模型或 provider 的 settings)。 */
  providerBaseURL: unknown
  /** 启动文档的 `platform.modelProxyBaseURL`(与注入写平台节点的是同一个值)。 */
  codepuppyBaseURL: string | undefined
}

/** 「这个 provider 是平台代理节点」的唯一判据(上面文件头的「判据」一节):`platform.modelProxyBaseURL` 非空且
 *  `provider.options.baseURL` 与它逐字相等。平台凭据头(platform-credential-header.ts,REQ-236 `#1562`)用这一份。 */
export function isPlatformProvider(input: PlatformOutputCapInput): boolean {
  const alpha = input.codepuppyBaseURL
  if (typeof alpha !== "string" || alpha.length === 0) return false
  return typeof input.providerBaseURL === "string" && input.providerBaseURL === alpha
}
