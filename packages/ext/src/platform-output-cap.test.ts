// 「这个 provider 是平台代理节点」的纯判据 isPlatformProvider(平台凭据头用它)。`#1896` 删除了按它省略 max_tokens 的
// platformOutputCap,输出预算改由 output-budget.ts 对平台与直连按同一条规则算;真宿主里的接线在 plugin-host.test.ts 的 P5 / P6。
import { describe, expect, test } from "bun:test"
import { isPlatformProvider } from "./platform-output-cap"

const GW = "https://gw.example/v1"

describe("isPlatformProvider —— 判据形状域", () => {
  test("平台节点:baseURL 逐字等于启动文档的 platform.modelProxyBaseURL", () => {
    expect(isPlatformProvider({ providerBaseURL: GW, codepuppyBaseURL: GW })).toBe(true)
  })
  test("直连 BYOK / 自定义节点(baseURL 不同)⇒ 不是", () => {
    expect(isPlatformProvider({ providerBaseURL: "https://open.bigmodel.cn/api/paas/v4", codepuppyBaseURL: GW })).toBe(false)
  })
  test("平台节点地址缺席 / 空串 ⇒ 没有平台节点可言", () => {
    expect(isPlatformProvider({ providerBaseURL: GW, codepuppyBaseURL: undefined })).toBe(false)
    expect(isPlatformProvider({ providerBaseURL: "", codepuppyBaseURL: "" })).toBe(false)
  })
  test("严格相等:尾斜杠 / 大小写 / 非字符串 baseURL 都不算(注入侧写的是逐字同一串)", () => {
    expect(isPlatformProvider({ providerBaseURL: `${GW}/`, codepuppyBaseURL: GW })).toBe(false)
    expect(isPlatformProvider({ providerBaseURL: GW.toUpperCase(), codepuppyBaseURL: GW })).toBe(false)
    expect(isPlatformProvider({ providerBaseURL: undefined, codepuppyBaseURL: GW })).toBe(false)
    expect(isPlatformProvider({ providerBaseURL: 42, codepuppyBaseURL: GW })).toBe(false)
  })
})
