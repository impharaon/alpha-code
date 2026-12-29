// codepuppy(#1963): DESIGN-v033-core-reliability §4.9.3 —— 冷启动诊断的共享接缝,零秘密(只记名字、阶段、毫秒)。
// 插件激活在批次上设 `InActivation`;State 的通知在同一纤程里运行,MCP 收敛读它判断这次收敛是否落在激活内。
import { Context, Deferred, Effect, Exit } from "effect"
import type { Source } from "@opencode/schema/plugin"
import { tryCodePuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"
import type { Location } from "../location.js"

export const InActivation = Context.Reference<boolean>("@codepuppy/Plugin/InActivation", { defaultValue: () => false })

/** 等就绪闩的是谁:按当前 span 名(`SessionPrompt.*` = 准入前,`SessionRunner.*` = 运行器),其余记 other。 */
export const activationCaller = Effect.currentSpan.pipe(
  Effect.map((span): "prompt" | "runner" | "other" =>
    span.name.startsWith("SessionPrompt.") ? "prompt" : span.name.startsWith("SessionRunner.") ? "runner" : "other",
  ),
  Effect.orElseSucceed(() => "other" as const),
)

// codepuppy(#366) ── the activation of a folder, for MCP. `Plugin` is built on MCP, which so cannot ask for
// `Plugin.awaitActivation` itself: it asks here, and `plugin.ts` answers with that very wait.
const folders = new WeakMap<Location.Interface, Deferred.Deferred<Effect.Effect<void>>>()

/**
 * The wait until the plugins of `location` are active. Before that the assistant of a chat may be missing, and so may a
 * rule that asks. If the folder closes first, whoever waits is interrupted.
 */
export const activationIn = Effect.fnUntraced(function* (location: Location.Interface) {
  const begun = yield* Deferred.make<Effect.Effect<void>>()
  folders.set(location, begun)
  yield* Effect.addFinalizer(() => Deferred.succeed(begun, Effect.interrupt))
  return Effect.flatten(Deferred.await(begun))
})

/** Says what there is to wait for in `location`. The first answer stands. */
export const activatesIn = (location: Location.Interface, activation: Effect.Effect<void>) => {
  const begun = folders.get(location)
  if (begun) Deferred.doneUnsafe(begun, Exit.succeed(activation))
}
// codepuppy ── end

// codepuppy(#366) ── whether Code Puppy's approval rules stand in a folder, for `Permission`. They are registrations of our
// own plugin: where the host gave the engine that plugin and it is not active, the engine would judge by the rules of the
// assistant alone and let run what has to be asked for. Written by `plugin.ts` only; read where `Permission` judges and
// where `Tool` executes. Where the host gave no plugin of ours, a folder is judged as upstream judges it.
/** The id of `CodePuppyExt` (packages/ext/src/plugin.ts). */
export const CODEPUPPY_PLUGIN = "codepuppy.ext"
/** The folder of our plugin, when the host gives it. */
export const givenPlugin = () => tryCodePuppyBootstrap()?.paths.extPlugin
export const isCodePuppyPlugin = (plugin: { readonly id: string; readonly source?: Source }) =>
  plugin.id === CODEPUPPY_PLUGIN || (plugin.source?.type === "local" && plugin.source.path === givenPlugin())
/** `reloading`: plugins are being exchanged, ours or some behind it. `missing`: ours is not active after that. */
type RulesAway = "reloading" | "missing"
/** What the model reads when a permission or a tool is refused for it. */
export const approvalRulesReason: Record<RulesAway, string> = {
  missing:
    "Code Puppy's approval rules are not active in this folder, so nothing was run. Restarting the engine brings them back.",
  reloading: "Code Puppy's approval rules are being reloaded in this folder, so nothing was run. Try again.",
}
const rulesAway = new WeakMap<Location.Interface, RulesAway>()
export const approvalRulesAway = (location: Location.Interface) => rulesAway.get(location)
export const setApprovalRules = (location: Location.Interface, rules: "stand" | RulesAway) =>
  void (rules === "stand" ? rulesAway.delete(location) : rulesAway.set(location, rules))
// codepuppy ── end
