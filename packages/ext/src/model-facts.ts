// model-facts — `#1665`(清点表 P5 / P9):v1 的 `chat.params` 钩子直接拿到 `provider.options.baseURL` 与 `model.api.id`;
// OpenCode 2 的 `session.hook.context` 只给 `Model.Ref`(`{ providerID, id }`)。线上模型名与端点从引擎自己的目录查:
// 插件 Context 的 `model.list()` / `provider.get()`(进程内直调服务,不走 HTTP)—— 与上游 `opencode.prompt.*` 插件在同一个
// 钩子里查模型的做法相同(`packages/core/src/plugin/optimize.ts` resolveModel)。
//
// 端点:模型级 `settings.baseURL` 覆盖 provider 级(2.x 的 overlay 次序);平台代理节点与 BYOK 节点都由注入写在 provider 上。
// 查不到 ⇒ 字段缺席(调用方据此不改请求,fail-closed 的那一支)。

import type { Plugin } from "@opencode/plugin"
import type { Invocation, ModelHint } from "@codepuppy/kernel"

export async function resolvePackageModel(context: Pick<Plugin.Context, "model">, hint: ModelHint | undefined, log: (line: string) => void): Promise<string | undefined> {
  if (!hint) return
  const models = (await context.model.list()).data
  const preferred = (await context.model.default()).data
  const matching = models.filter(model => "alias" in hint
    ? [model.family, model.id, model.name].some(value => value?.toLowerCase().includes(hint.alias.toLowerCase()))
    : model.providerID === hint.providerID && model.id === hint.modelID)
  const model = matching.find(model => model.providerID === preferred?.providerID) ?? matching[0]
  if (!model) {
    log("Package model hint " + ("alias" in hint ? hint.alias : hint.providerID + "/" + hint.modelID) + " is unavailable; using the current default")
    return
  }
  return model.providerID + "/" + model.id
}

/** The model of a chat as a subagent of it is given it. OpenAI's `persistent` reasoning stays with the chat, as in the `subagent` tool itself. */
export function handedOn(ref: { readonly providerID: string; readonly id: string; readonly variant?: string }) {
  const isOwn = !ref.variant || ref.variant === "default" || (ref.providerID === "openai" && ref.variant === "persistent")
  return `${ref.providerID}/${ref.id}${isOwn ? "" : "#" + ref.variant}`
}

/** Whether a model of the provider `named`, which the user did not choose, counts in a chat on `chat` (`suggestion_counts` of `codepuppy-models`). */
export type SuggestionCounts = (input: { chat: string; named: string }) => Promise<boolean>

/** {@link resolvePackageModel} for a chat nobody chose a model for: it would run on the default, and an extension does not change who pays. */
export async function suggestedPackageModel(context: Pick<Plugin.Context, "model">, hint: ModelHint | undefined, counts: SuggestionCounts, log: (line: string) => void) {
  const model = await resolvePackageModel(context, hint, log)
  const chat = model && (await context.model.default()).data
  const named = model?.slice(0, model.indexOf("/"))
  if (!chat || !named || named === chat.providerID || (await counts({ chat: chat.providerID, named }))) return model
  log("Package model hint " + model + " would change who pays; using the current default")
}

export async function packageEffortVariant(context: Pick<Plugin.Context, "model">, ref: { readonly providerID: string; readonly id: string }, effort: NonNullable<Invocation["effort"]>, log: (line: string) => void) {
  const model = (await context.model.list()).data.find(model => model.providerID === ref.providerID && model.id === ref.id)
  const exact = model?.variants.find(variant => variant.id === effort)
  if (exact) return exact
  const variants = model?.variants ?? []
  const index = ["low", "medium", "high", "xhigh", "max"].indexOf(effort)
  const variant = variants[Math.round(index * (variants.length - 1) / 4)]
  log("Package reasoning effort " + effort + " maps to " + (variant?.id ?? "the model default") + " for " + ref.providerID + "/" + ref.id)
  return variant
}

export type ModelFacts = {
  /** 线上模型名(2.x `Model.Info.modelID`)。 */
  readonly modelID?: string
  readonly baseURL?: string
  /** `capabilities.input` 里有没有 image;查不到 = undefined(「不知道」≠「不能」)。 */
  readonly image?: boolean
  /** `capabilities.temperature`(模型收不收采样温度);目录里没写或查不到 = undefined(#1700:只有 true 才发助手的温度)。 */
  readonly temperature?: boolean
  /** `#1896`:引擎目录里的窗口与输出上限(注入的目录值;自定义节点输出为 0);查不到 = undefined。 */
  readonly limit?: { readonly context: number; readonly output: number }
}

const baseURLOf = (settings: unknown) => {
  const value = (settings as { baseURL?: unknown } | undefined)?.baseURL
  return typeof value === "string" ? value : undefined
}

export async function modelFacts(
  context: Pick<Plugin.Context, "model" | "provider">,
  ref: { readonly providerID: string; readonly id: string },
): Promise<ModelFacts> {
  const models = (await context.model.list()).data
  const model = models.find((item) => item.providerID === ref.providerID && item.id === ref.id)
  const provider = await context.provider
    .get({ providerID: ref.providerID })
    .then((response) => response.data)
    .catch(() => undefined)
  const baseURL = baseURLOf(model?.settings) ?? baseURLOf(provider?.settings)
  const image = model?.capabilities.input.includes("image")
  const temperature = model?.capabilities.temperature
  return {
    ...(model ? { modelID: model.modelID, limit: { context: model.limit.context, output: model.limit.output } } : {}),
    ...(baseURL !== undefined ? { baseURL } : {}),
    ...(image !== undefined ? { image } : {}),
    ...(temperature !== undefined ? { temperature } : {}),
  }
}
