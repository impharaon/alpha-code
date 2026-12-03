// `#1896`(AC-01,设计 §5 第 5 项 `Math.min(cap, Math.max(1, contextWindow - estimatedInputTokens))`)—— 一次请求的输出上限。
//
// 引擎在 context / compaction 两类请求里已经按剩余窗口算好 `maxTokens`(core `session/model-request.ts` 的 `outputLimit`,
// 目录上限封顶在它自己的 OUTPUT_TOKEN_MAX = 256000);起标题与 generate 不给值、走供应商默认。ext 只做一件事:对目录给了真实输出
// 上限的模型(`limit.output > 0`,即平台与直连;自定义节点为 0 不碰),设引擎给的值为 v、引擎不看窗口时的值为 r:
//   · v 缺席(起标题、generate)或不是有限数 ⇒ 不动;
//   · v < r ⇒ 引擎已按剩余窗口收窄,不动(绝不调高);
//   · 否则 ⇒ max(v, min(limit.output, max(1, ⌊窗口 × (1 − 1%)⌋ − ⌈估算输入 × 1.15⌉)))。
// 余量与估算误差取引擎同一组常数(WINDOW_HEADROOM、ESTIMATE_ERROR);估算按 UTF-8 字节 / 4,中日韩文字不会被低估成 1/4 token。
// 后一条只在目录上限高于 256000 时改变结果:它保住 SPEC-byok-output-limits AC-01 与平台节点今天交给网关时就有的、高于
// 256000 的输出能力,同时不越过剩余窗口。网关仍按 route 上限封顶(`min(客户端值, route.maxOutputTokens)`)。
//
// 取代了两条旧腿:平台节点删 maxTokens 交网关填(REQ-153)、直连按启动文档里的 `byokOutputCaps` 读数无条件抬(REQ-156)
// —— 两者都会越过剩余窗口,`#1896` 一并删除。
/**
 * 引擎的 OUTPUT_TOKEN_MAX(core `session/model-request.ts`,模块私有)。ext 是预打包的(ADR-006,依赖全部内联):把引擎的
 * `outputLimit` 直接 import 进来会把整个会话运行时打进 ext(实测 bundle 3.5 MB → 10.6 MB,插件里多一份 Effect 服务),所以只镜像
 * 这一个常数。output-budget.fast.test.ts 的漂移闸拿它与引擎真实的 `outputLimit` 逐值比对 —— 引擎改了上限,那条先红。
 */
export const ENGINE_OUTPUT_TOKEN_MAX = 256_000
/** 引擎的 ESTIMATE_ERROR 与 WINDOW_HEADROOM(同一文件,模块私有),同样由漂移闸与 `outputLimit` 逐值比对。 */
export const ENGINE_ESTIMATE_ERROR = 0.15
export const ENGINE_WINDOW_HEADROOM = 0.01

export type ModelLimit = { readonly context: number; readonly output: number }

export type OutputBudgetInput = {
  /** 引擎目录里这个模型的 `limit`(查不到 = undefined)。 */
  readonly limit: ModelLimit | undefined
  /** 引擎给的 `options.maxTokens`。 */
  readonly current: unknown
  /** 本次请求输入的估算 token 数(estimateRequestTokens)。 */
  readonly estimatedInputTokens: number
}

/** 剩余窗口里还放得下多少输出:min(上限, max(1, ⌊窗口 × 0.99⌋ − ⌈估算 × 1.15⌉))(与引擎 `outputLimit` 同式)。窗口未知(≤ 0)⇒ 上限。 */
export function windowRoom(limit: ModelLimit, estimatedInputTokens: number): number {
  if (!(limit.context > 0)) return limit.output
  const room =
    Math.floor(limit.context * (1 - ENGINE_WINDOW_HEADROOM)) - Math.ceil(estimatedInputTokens * (1 + ENGINE_ESTIMATE_ERROR))
  return Math.min(limit.output, Math.max(1, room))
}

/** 要写回的 `maxTokens`;undefined = 原样不动。 */
export function fitOutputBudget(input: OutputBudgetInput): number | undefined {
  const { limit, current } = input
  if (!limit || !(limit.output > 0)) return undefined
  if (typeof current !== "number" || !Number.isFinite(current)) return undefined
  if (current < Math.min(limit.output, ENGINE_OUTPUT_TOKEN_MAX)) return undefined
  const next = Math.max(current, windowRoom(limit, input.estimatedInputTokens))
  return next === current ? undefined : next
}

type RequestShape = {
  readonly system: ReadonlyArray<{ readonly text?: string }>
  readonly messages: ReadonlyArray<unknown>
  readonly tools?: Readonly<Record<string, { readonly description?: string; readonly input?: unknown }>>
}

/** UTF-8 字节 / 4:ASCII 与引擎的约 4 字符一 token 相同;中日韩文字一字 3 字节 ⇒ 约 0.75 token,不会像按字符计那样低估。 */
const estimate = (text: string) => Math.ceil(Buffer.byteLength(text, "utf8") / 4)

/**
 * 本次请求输入的估算:计 system 文字、消息与工具定义。消息与工具按 JSON 计 —— 比引擎只计送出部分的估算偏高(图片的 base64
 * 尤其),而偏高只会让抬升少一些,永远不会越过窗口或调低引擎的值。
 */
export function estimateRequestTokens(request: RequestShape): number {
  const system = request.system.reduce((sum, part) => sum + estimate(part.text ?? ""), 0)
  const messages = request.messages.reduce<number>((sum, message) => sum + estimate(JSON.stringify(message) ?? ""), 0)
  const tools = Object.entries(request.tools ?? {}).reduce(
    (sum, [name, tool]) => sum + estimate(name + (tool.description ?? "") + (JSON.stringify(tool.input) ?? "")),
    0,
  )
  return system + messages + tools
}
