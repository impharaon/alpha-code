// codepuppy(#1963): DESIGN-v033-core-reliability §4.9.3 —— 冷启动诊断的共享接缝,零秘密(只记名字、阶段、毫秒)。
// 插件激活在批次上设 `InActivation`;State 的通知在同一纤程里运行,MCP 收敛读它判断这次收敛是否落在激活内。
import { Context, Effect } from "effect"

export const InActivation = Context.Reference<boolean>("@codepuppy/Plugin/InActivation", { defaultValue: () => false })

/** 等就绪闩的是谁:按当前 span 名(`SessionPrompt.*` = 准入前,`SessionRunner.*` = 运行器),其余记 other。 */
export const activationCaller = Effect.currentSpan.pipe(
  Effect.map((span): "prompt" | "runner" | "other" =>
    span.name.startsWith("SessionPrompt.") ? "prompt" : span.name.startsWith("SessionRunner.") ? "runner" : "other",
  ),
  Effect.orElseSucceed(() => "other" as const),
)
