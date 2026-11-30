// REQ-156:**直连 BYOK 节点**的 `max_tokens` 取该模型上游实读受理上限。
//
// `#1238`(REQ-153 AC2)只解决了平台代理节点那一半 —— 它的判据是「baseURL 逐字 == 平台节点地址(启动文档 platform.modelProxyBaseURL)
// ⇒ 不发 max_tokens,由网关按 route 上限填」。直连 BYOK 节点**没有网关**,没人替它填,于是它一直
// 发着上游默认的 `OUTPUT_TOKEN_MAX = 32_000`(`platform-output-cap.test.ts` 里判「直连节点仍是
// 上游 32000」的那条用例正是把这个状态钉住的;REQ-156 同批把它改题为「直连 BYOK 节点:本模块
// 不省略;无读数时仍是上游的 32000」)。
//
// ── 为什么不能用 config `limit.output`,也不能用全局 env ────────────────────────────────
//   `transform.ts:1418` `maxOutputTokens(model, cap) = Math.min(model.limit.output, cap) || cap`。
//   · 只写 config `limit.output`:实测 `131072` → **仍 32000**(config 只能往低调,抬不上去);
//   · 只抬 env `OPENCODE_EXPERIMENTAL_OUTPUT_TOKEN_MAX`:它是**全局**的,`Math.min(0, env) || env`
//     会把 env 值发给**每一个**没声明 `limit.output` 的 config 模型 —— 包括本表没有读数的那些 BYOK id(见 BYOK_OUTPUT_CAP_UNREAD)
//     和用户自己加的自定义节点。而上游对超出自己上限的 `max_tokens` 是**硬 400**(下方实读),
//     所以「抬 env」= 给一批我们没量过的模型发一个我们没验过的数,方向不安全;它还会改
//     `session/overflow.ts` 的 compaction 算术。
//   ⇒ 落点与 `#1238` 同一条缝:alpha 自有插件的 `chat.params`(跑在 transform 之后,
//     `request.ts:118`),只改这一次请求,逐模型,查得到读数才写。
//
// ── 上限从哪来:上游自己报的,不是文档页 ──────────────────────────────────────────────
//   2026-09-07 实打(owner 授权,`docs/verification/2026-09-07-byok-output-cap/`)。每个模型三点:
//   ① 发一个结构性非法的 `max_tokens: 99999999` —— 上游在 400 里**自报合法区间**(零 token 生成,零费用);
//   ② 按自报值顶格再发一次 —— HTTP 200、`finish_reason=stop`(证明这个数**真的被受理**,不是只是没被拒);
//   ③ 自报值 +1 再发一次 —— HTTP 400(证明边界**就在**那个数上,而不是探针恰好没碰到)。
//   ①单独不成立:全是 400 的探针分不出「拒绝」与「探针自己坏了」,②③ 是它的自检。
//
// ── fail-closed ──────────────────────────────────────────────────────────────────────
//   本表**只列实打过的**。目录里其余 BYOK id(见 BYOK_OUTPUT_CAP_UNREAD:glm-5.3-flash / MiniMax / 通义 / Kimi)没有直连端点读数,
//   探不了 ⇒ 不在表里 ⇒ 一个字节都不改,保持今天的 32000。少发不会错,多发是 400。
//   新增一个 BYOK 模型而忘了量它,`byok-output-cap.test.ts` 的双向漂移锁会红(两个方向都锁:
//   表里有目录没有 / 目录里有表没有且不在 UNREAD 名单 —— `#1265` 的教训:只锁一个方向等于没锁)。

/** 一条实读记录。`baseURL` 参与判据:目录里那个 provider 的 baseURL 变了(换域名 / 换代理),
 *  这条读数就不再适用于它,必须重新量 —— 而不是把一个对别的端点量出来的数发过去。 */
export type ByokOutputCapReading = {
  /** 引擎侧 provider id(`byokEngineId(catalogID)` = `<id>-byok`)。 */
  engineProviderID: string
  /** 发到线上的模型名(`Model.api.id`)—— 上限是**上游看到的那个模型**的属性。 */
  apiModelID: string
  /** 目录里该 provider 的 `baseURL`,逐字。 */
  baseURL: string
  /** 上游自报并实测受理的最大 `max_tokens`。 */
  value: number
  /** 实读日期(ISO)。 */
  readOn: string
  /** 上游自报区间的原文片段(`probed`),或目录/文档读数的出处(`catalog`)—— 下次复读对得上才算没漂。 */
  selfReported: string
  /**
   * 证据分级。**两级不是同一种东西,不要混着读:**
   * · `probed` —— 拿真凭据打过这个端点:非法值取自报区间 → 顶格 200 → +1 必拒。三点齐全。
   * · `catalog` —— 只有第三方目录 / vendor 文档的读数,**没打过这个端点**。用它是因为本机没有该家
   *   凭据(BYOK 是给第三方用的,凭据本来就不在我们手上),owner 2026-09-07 裁决按网查结论填。
   *   风险是**单向**的:目录值若高于端点真实上限 ⇒ 该模型每一发都是硬 400。所以只在目录值有
   *   结构性理由**不高于**直连值时才用(v4 目录里目前没有 catalog 级条目)。
   */
  grade: "probed" | "catalog"
}

/** 实读表。**只增实打过的**;改动必须同批更新 `docs/verification/2026-09-07-byok-output-cap/`。 */
export const BYOK_OUTPUT_CAP_READINGS: readonly ByokOutputCapReading[] = [
  {
    // #1851:BYOK 目录升到 v4(glm-5.2 / glm-4.5-air 已不在目录里)。glm-5.3 的读数取自 alpha-platform #599 段二
    // 2026-11-21 对**同一个直连端点**(open.bigmodel.cn paas/v4)的越界探针(99999999,零费用,
    // docs/verification/2026-11-21-models-599/caps.jsonl),上游自报区间即下面的原文;
    // 三点里本票只承接了第 ① 点(② 顶格 200、③ +1 必拒没有对 glm-5.3 重打 —— 与 #1352 对 deepseek-flash 的处理同形)。
    engineProviderID: "zhipuai-byok",
    apiModelID: "glm-5.3",
    baseURL: "https://open.bigmodel.cn/api/paas/v4",
    value: 131072,
    readOn: "2026-11-21",
    selfReported: "max_tokens参数非法：限制数值范围[1,131072]",
    grade: "probed",
  },
  {
    // #1352:上游把 `deepseek-v4-flash` 改名为 `deepseek-flash`(`/models` 只列新名;旧名 2026-09-17 仍回 200,
    // 响应 `model` 字段两名皆为 `deepseek-flash` —— 旧名是别名,服务的是同一个模型)。
    // 读数 2026-09-17 对新名重取了三点中**不计费**的两点:① 99999999 → 400 自报 [1, 393216];
    // ③ 393217 → 400。② 顶格 200 **没有对新名重打**(计费调用,本票只授权两次 max_tokens:1 的名称勘破);
    // ② 的现存证据是 2026-09-07 对旧名 `deepseek-v4-flash` @393216 → 200 finish=stop —— 即今天仍解析到
    // 同一模型的那个别名。见 docs/verification/2026-09-07-byok-output-cap/README.md「后续(2026-09-17)」。
    engineProviderID: "deepseek-byok",
    apiModelID: "deepseek-flash",
    baseURL: "https://api.deepseek.com/v1",
    value: 393216,
    readOn: "2026-09-17",
    selfReported: "Invalid max_tokens value, the valid range of max_tokens is [1, 393216]",
    grade: "probed",
  },
  {
    engineProviderID: "deepseek-byok",
    apiModelID: "deepseek-v4-pro",
    baseURL: "https://api.deepseek.com/v1",
    value: 393216,
    readOn: "2026-09-07",
    selfReported: "Invalid max_tokens value, the valid range of max_tokens is [1, 393216]",
    grade: "probed",
  },
]

/** 目录里**有**、但**还没有可用读数**的 BYOK 模型。它们保持上游 32000。
 *  这不是"以后再说"的清单,是漂移锁的另一半:目录新增一个 id 而两边都没登记 ⇒ 测试红,
 *  逼一次显式选择(量它,或者写进这里说明为什么量不了)。 */
export const BYOK_OUTPUT_CAP_UNREAD: readonly { apiModelID: string; why: string }[] = [
  // #1851:BYOK 目录 v4(2026-11-20)。alpha-platform 的 models.config.json 里这些模型的输出上限读数全部来自
  // **OpenRouter 目录**(平台代理腿),不是各家**直连端点**自己的话 —— 直连端点可能更低,而超出上限是硬 400,
  // 所以不拿平台腿的数当直连读数(fail-closed,保持上游 32000)。哪些 id 上游还在不在由
  // `packages/ui-mac/scripts/verify-byok-catalog.ts`(codepuppy-check 第 [11/11] 步)在有 key 时回答。
  {
    apiModelID: "glm-5.3-flash",
    why: "平台 2026-11-21 探针量的是同厂 `glm-5.3-flashx`(131072),不是目录里的 `glm-5.3-flash`;不同 id 不借读数。无直连实读",
  },
  {
    apiModelID: "MiniMax-M3.1-Flash",
    why: "平台只有 OpenRouter 目录读数(524288),未打过 api.minimaxi.com 直连端点;无 MINIMAX_API_KEY,探不了",
  },
  {
    apiModelID: "MiniMax-M3",
    why: "平台只有 OpenRouter 目录读数(512000),未打过 api.minimaxi.com 直连端点;无 MINIMAX_API_KEY,探不了",
  },
  {
    apiModelID: "qwen4-max",
    why: "平台只有 OpenRouter 目录读数(131072),未打过 dashscope 直连端点;无 DASHSCOPE_API_KEY,探不了",
  },
  {
    apiModelID: "qwen3.7-plus",
    why: "平台只有 OpenRouter 目录读数(131072),未打过 dashscope 直连端点;无 DASHSCOPE_API_KEY,探不了",
  },
  {
    apiModelID: "qwen3.8-flash",
    why: "平台没有该模型的任何输出上限读数;无 DASHSCOPE_API_KEY,探不了",
  },
  {
    apiModelID: "kimi-k3.1-pro",
    why: "平台只有 OpenRouter 目录读数(943718),未打过 api.moonshot.cn 直连端点;无 MOONSHOT_API_KEY,探不了",
  },
]

export type ByokOutputCapInput = {
  /** `input.model.providerID`。 */
  engineProviderID: unknown
  /** `input.model.api.id` —— 线上模型名。 */
  apiModelID: unknown
  /** `input.provider.options.baseURL`。 */
  providerBaseURL: unknown
  /** `output.maxOutputTokens` 当前值(transform 算出来的那个)。 */
  current: unknown
}

export type ByokOutputCapDecision =
  | { raise: true; value: number }
  | { raise: false; reason: "no-reading" | "base-url-mismatch" | "not-a-number" | "already-at-or-above" }

/**
 * 该请求要不要把 `maxOutputTokens` 抬到实读上限。
 *
 * **只抬不降**:`current` 已经 ≥ 读数时不动(例如全局 env cap 比读数还高),`current` 不是数
 * (别的插件已置空 = 「这次别发 max_tokens」)时同样不动。
 *
 * ⚠️ **它不保护「用户显式调低」**:显式写 `limit.output: 5000` 照样会被抬到读数。这不是疏忽 ——
 * 钩子拿到的只是 transform 算完的那个数字,**显式的 5000 与缺省的 32000 在这里长得一模一样**,
 * 分辨不出来。要保住用户的低值,判据得能看见 config 原文,那是另一件事。
 */
export function byokOutputCap(input: ByokOutputCapInput): ByokOutputCapDecision {
  const reading = BYOK_OUTPUT_CAP_READINGS.find(
    (r) => r.engineProviderID === input.engineProviderID && r.apiModelID === input.apiModelID,
  )
  if (!reading) return { raise: false, reason: "no-reading" }
  if (typeof input.providerBaseURL !== "string" || input.providerBaseURL !== reading.baseURL)
    return { raise: false, reason: "base-url-mismatch" }
  if (typeof input.current !== "number" || !Number.isFinite(input.current))
    return { raise: false, reason: "not-a-number" }
  if (input.current >= reading.value) return { raise: false, reason: "already-at-or-above" }
  return { raise: true, value: reading.value }
}
