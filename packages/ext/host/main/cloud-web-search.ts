/**
 * 云 web search 在引擎里的工具 id。#1897(ADR-055):原生插件工具 `cloud_web_search`,不再是云 MCP 拼出来的
 * `codepuppy_web_search`;名字的唯一来源是 `packages/schema/src/codepuppy-cloud-tools.ts` 的 `CLOUD_NATIVE_TOOLS`。
 */
export const CLOUD_WEB_SEARCH_TOOL_ID = "cloud_web_search"
/** 引擎内置的本地 keyless web search 工具 ID(`packages/opencode/src/tool/websearch.ts`)。 */
export const LOCAL_WEB_SEARCH_TOOL_ID = "websearch"

// `#1667`:OpenCode 2 的权限规则是有序数组 `{ action, resource, effect }[]`(`Permission.Ruleset`,求值取 `findLast`)。
type Rule = { action: string; resource: string; effect: "allow" | "deny" | "ask" }
type AgentConfig = { permissions?: Rule[] }

type EngineConfig = {
  permissions?: Rule[]
  agents?: Record<string, AgentConfig | undefined>
}

/** web search 的主权判据,由 `injectCodePuppyConfig` 从启动文档推导(`#1698`)。 */
export type WebSearchSovereignty = {
  /** 启动文档的 webSearch.killSwitch(main 按 CODEPUPPY_WEBSEARCH_DISABLE 判):与登录态无关的能力总闸。**两条腿的在场性只由它决定**(ADR-046 D1)。 */
  killSwitch: boolean
}

/**
 * 把 ADR-009 / ADR-046 的 web search 主权判决落到引擎 permission 层。
 *
 * - **云 web search(`cloud_web_search`)** 与 **本地 `websearch`**:仅 kill-switch 时 deny(ADR-046 D1/D3)。账户信号只决定
 *   云腿在不在(主进程推来的云能力就绪态),不参与这里。
 * - 为什么还需要本地那条 permission deny:#223 对抗审计(2026-07-25)动态复现 —— env 层的 4 个 keyless flag force-off
 *   **压不住** umbrella(`enableExa = OPENCODE_EXPERIMENTAL || OPENCODE_ENABLE_EXA || OPENCODE_EXPERIMENTAL_EXA`)。
 *   收口走 ADR-009 裁决 (b) 的路 (i):对本地工具 ID 也走 permission deny,零改上游 registry、不碰 umbrella。
 *
 * agent 级 permission 在引擎里排在全局规则**之后**(`Permission.evaluate` 取 `findLast`),所以 alpha 自己注入的 agent
 * 里的 `"*": "allow"` 会把全局 deny 顶掉 —— 必须一并压平。
 *
 * **本函数不是主权保证,只是可用性**(#223 R2 Blocker 1 裁决):它让被 deny 的工具从模型工具表里消失,免得模型看见一个
 * 必失败的工具。不可覆盖的最终规则在 ext 的 `tool.execute.before`(`packages/ext/src/web-search-kill-switch.ts`),
 * 由启动文档的 webSearch.killSwitch 驱动(`#1698`)。
 */
export function applyWebSearchDenies(
  config: EngineConfig,
  state: WebSearchSovereignty,
  diagnostic: (message: string) => void = console.error,
) {
  if (!state.killSwitch) return
  const denied = [CLOUD_WEB_SEARCH_TOOL_ID, LOCAL_WEB_SEARCH_TOOL_ID]
  diagnostic(
    `[alpha-code#223] web search kill switch is set — denying ${denied.join(" and ")} (the four keyless env flags cannot suppress the local tool under OPENCODE_EXPERIMENTAL=1)`,
  )
  config.permissions = pinDeny(config.permissions ?? [], denied)
  for (const agent of Object.values(config.agents ?? {})) {
    if (!agent) continue
    // #223 R2:无条件写(并钉到末位),一个只写 `"*": "allow"` 的 agent 的 wildcard 排在全局 deny 之后就赢。
    agent.permissions = pinDeny(agent.permissions ?? [], denied)
  }
}

/**
 * 把 deny 钉成规则表的**最后一条**。2.x 的 `Permission.evaluate` 取 `findLast`(`packages/core/src/permission.ts`),
 * 写在前面的 deny 会被同一张表里后面的 `*` allow 顶掉。先删掉同一动作的旧规则再追加 = 移到末位。
 */
function pinDeny(rules: Rule[], denied: string[]): Rule[] {
  return [
    ...rules.filter((rule) => !denied.includes(rule.action)),
    ...denied.map((action) => ({ action, resource: "*", effect: "deny" as const })),
  ]
}
