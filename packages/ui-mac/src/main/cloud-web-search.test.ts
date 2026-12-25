import { describe, expect, test } from "bun:test"
// #650:工具 id 不得手写第二份 —— 那正是让这道闸空了整整一个需求的原因。`#1897`(ADR-055):云腿是 ext 注册的原生插件工具,
// 它在引擎里的 id 就是 `CLOUD_NATIVE_TOOLS` 里的名字(插件工具不带命名空间);期望值一律从那份唯一名单取,不取被测模块的常量。
// 求值是 `@opencode/core/permission` 的 `evaluate`(有序规则表,取最后一条命中);注入写的是 2.x 的 `permissions` /
// `agents.<name>.permissions` 规则数组。
import { Permission } from "@opencode/core/permission"
import { CLOUD_NATIVE_TOOLS } from "../../../schema/src/codepuppy-cloud-tools"
import { applyWebSearchDenies, CLOUD_WEB_SEARCH_TOOL_ID, LOCAL_WEB_SEARCH_TOOL_ID } from "../../../ext/host/main/cloud-web-search"

/** 原生云搜网工具在名单里的那一员(期望值的来源,不是被测常量)。 */
const nativeCloudWebSearch = CLOUD_NATIVE_TOOLS.find((tool) => tool === "cloud_web_search")!
const siblingCloudTools = CLOUD_NATIVE_TOOLS.filter((tool) => tool !== nativeCloudWebSearch)
const registeredCloudTools = [nativeCloudWebSearch, ...siblingCloudTools]

type Rule = { action: string; resource: string; effect: "allow" | "deny" | "ask" }
const rule = (action: string, effect: Rule["effect"], resource = "*"): Rule => ({ action, resource, effect })
/** alpha 注入的三个 agent 都显式 `websearch` allow(codepuppy-config-injection.ts)。 */
const codepuppyAgents = (): Record<string, { permissions?: Rule[] }> => ({
  "codepuppy-automation": { permissions: [rule("websearch", "allow"), rule("shell", "deny")] },
  "codepuppy-readonly": { permissions: [rule("websearch", "allow"), rule("edit", "deny")] },
  "codepuppy-automation-standard": { permissions: [rule("websearch", "allow"), rule("edit", "allow")] },
})
/** 引擎的求值:取最后一条命中(`packages/core/src/permission.ts` 的 `evaluate`)。 */
const effectOf = (tool: string, ...rulesets: Rule[][]) => Permission.evaluate(tool, "*", ...rulesets).effect

describe("web search sovereignty denies", () => {
  test("kill switch removes both web search tools while the sibling cloud tools stay in the table", () => {
    const diagnostics: string[] = []
    const config = {
      permissions: [rule(CLOUD_WEB_SEARCH_TOOL_ID, "allow"), rule("shell", "allow")],
      agents: codepuppyAgents(),
    }

    applyWebSearchDenies(config, { killSwitch: true }, (message) => diagnostics.push(message))

    expect(registeredCloudTools.filter((tool) => effectOf(tool, config.permissions) === "deny")).toEqual([nativeCloudWebSearch])
    expect(config.permissions).toEqual([rule("shell", "allow"), rule(nativeCloudWebSearch, "deny"), rule(LOCAL_WEB_SEARCH_TOOL_ID, "deny")])
    expect(diagnostics).toHaveLength(1)
  })

  // `#1411`(REQ-1414 CODE-1,owner 2026-09-23 裁决):账户信号只决定云腿在不在,不决定本地腿在不在。
  // 这条臂是那条边被重新接上时**当场翻红**的反回归断言。
  test("no kill switch denies nothing — 账户态不动本地腿,两条腿都留在模型工具表里", () => {
    const config = { permissions: [rule("shell", "allow")], agents: codepuppyAgents() }
    const diagnostics: string[] = []

    applyWebSearchDenies(config, { killSwitch: false }, (message) => diagnostics.push(message))

    expect(config.permissions).toEqual([rule("shell", "allow")])
    expect(config.agents).toEqual(codepuppyAgents())
    expect(diagnostics).toEqual([])
  })

  // agent 级规则排在全局规则**之后**(evaluate 取 findLast),不压平这三个 agent 的话,全局 deny 对它们无效。
  test("no injected agent may re-allow a denied web search tool", () => {
    const config = { permissions: [] as Rule[], agents: codepuppyAgents() }
    applyWebSearchDenies(config, { killSwitch: true }, () => {})
    for (const agent of Object.values(config.agents)) {
      expect(effectOf(LOCAL_WEB_SEARCH_TOOL_ID, config.permissions, agent.permissions!)).toBe("deny")
      expect(effectOf(nativeCloudWebSearch, config.permissions, agent.permissions!)).toBe("deny")
    }
  })

  test("agent rules unrelated to web search stay untouched", () => {
    const config = { permissions: [] as Rule[], agents: codepuppyAgents() }
    applyWebSearchDenies(config, { killSwitch: true }, () => {})
    expect(effectOf("edit", config.agents["codepuppy-automation-standard"]!.permissions!)).toBe("allow")
    expect(effectOf("edit", config.agents["codepuppy-readonly"]!.permissions!)).toBe("deny")
  })

  // #223 R2 Blocker 1:一个只写 `*` allow 的 agent 必须也被压平;同一张表里的顺序也算数,deny 必须钉到**末位**。
  test("an agent wildcard cannot re-allow a denied web search tool", () => {
    const config = {
      permissions: [rule(LOCAL_WEB_SEARCH_TOOL_ID, "allow"), rule("*", "allow")],
      agents: {
        "wildcard-only": { permissions: [rule("*", "allow")] },
        "wildcard-after-deny": { permissions: [rule(LOCAL_WEB_SEARCH_TOOL_ID, "allow"), rule("*", "allow")] },
        "no-permission-block": {},
      } as Record<string, { permissions?: Rule[] }>,
    }

    applyWebSearchDenies(config, { killSwitch: true }, () => {})

    expect(effectOf(LOCAL_WEB_SEARCH_TOOL_ID, config.permissions)).toBe("deny")
    for (const agent of Object.values(config.agents)) {
      expect(agent.permissions?.at(-1)).toEqual(rule(LOCAL_WEB_SEARCH_TOOL_ID, "deny"))
      expect(effectOf(LOCAL_WEB_SEARCH_TOOL_ID, config.permissions, agent.permissions!)).toBe("deny")
    }
  })

  // 2026-11-12 I-09 退役「the sovereignty env channel name matches the engine-side reader」:它读 v1 引擎的
  // packages/opencode/src/tool/mcp-websearch.ts 与 websearch.ts(随 OpenCode 2 换代删除,`44b6938b2a`)。2.x 上读这个信号的是
  // ext 的执行钩子;`#1698` 起信号是启动文档的 webSearch.killSwitch,不再有信道名(websearch-copies.test.ts「`#1698` 主权判决与
  // 治理云 MCP 的身份只在启动文档里…」),真宿主上的拒绝由 packages/ext/src/plugin-host.test.ts「权威 · 联网搜索准入(L5r)」判。

  test("logged-out/BYOK leaves existing permissions unchanged", () => {
    const config = { permissions: [rule("shell", "allow")], agents: codepuppyAgents() }

    const diagnostics: string[] = []
    applyWebSearchDenies(config, { killSwitch: false }, (message) => diagnostics.push(message))

    expect(config).toEqual({ permissions: [rule("shell", "allow")], agents: codepuppyAgents() })
    expect(diagnostics).toEqual([])
  })
})

// ─────────────────────────────────────────────────────────────────────────────
// #650 —— 这道 permission deny 曾是**空闸门**,而上面每一条用例都全绿:注入面写的 id 与引擎真实注册的 id 不是同一个,两边又都
// **手喂**同一个错值,断言自然成立。本组的纪律照旧两条:
//   ① 期望的 id 只从**唯一名单**(`CLOUD_NATIVE_TOOLS`)取,不取被测模块的常量;
//   ② 判据是**引擎自己的** `Permission.evaluate` 的返回值,不是「config 里那个键等于某字符串」。
// `#1897`(ADR-055)起云腿是原生插件工具,不再有「远端名 → 引擎 id」那一步拼名;0.3.0 及以前那次真机取证(#643)只钉 MCP 拼名,
// 随云 MCP 退役一并删去。
// ─────────────────────────────────────────────────────────────────────────────
describe("#650 云 web search 闸按引擎真实 id 命中", () => {
  test("生产常量 = 名单里的原生云搜网工具", () => {
    expect(CLOUD_WEB_SEARCH_TOOL_ID).toBe(nativeCloudWebSearch)
  })

  const registeredTools = () => [...registeredCloudTools, LOCAL_WEB_SEARCH_TOOL_ID, "shell"]
  const hidden = (...rulesets: Rule[][]) => new Set(registeredTools().filter((tool) => effectOf(tool, ...rulesets) === "deny"))

  test("kill-switch:引擎的求值真的拒掉云 web search,兄弟云工具一个不少", () => {
    const config = { permissions: [rule("shell", "allow")], agents: codepuppyAgents() }
    applyWebSearchDenies(config, { killSwitch: true }, () => {})
    expect([...hidden(config.permissions)].sort()).toEqual([nativeCloudWebSearch, LOCAL_WEB_SEARCH_TOOL_ID].sort())
  })

  test("kill-switch:Code Puppy 注入的 agent 也压得住(agent 规则排在全局之后,取 findLast)", () => {
    const config = { permissions: [] as Rule[], agents: codepuppyAgents() }
    applyWebSearchDenies(config, { killSwitch: true }, () => {})
    for (const [name, agent] of Object.entries(config.agents)) {
      const hiddenHere = hidden(config.permissions, agent.permissions!)
      expect([name, hiddenHere.has(nativeCloudWebSearch)]).toEqual([name, true])
      expect([name, siblingCloudTools.filter((tool) => hiddenHere.has(tool))]).toEqual([name, []])
    }
  })

  test("无 kill-switch:两条腿都不被拒,引擎一个都不许藏", () => {
    const config = { permissions: [] as Rule[], agents: codepuppyAgents() }
    applyWebSearchDenies(config, { killSwitch: false }, () => {})
    expect([...hidden(config.permissions)]).toEqual([])
    const webSearchIds = [nativeCloudWebSearch, LOCAL_WEB_SEARCH_TOOL_ID]
    for (const [name, agent] of Object.entries(config.agents)) {
      const hiddenHere = hidden(config.permissions, agent.permissions!)
      expect([name, webSearchIds.filter((id) => hiddenHere.has(id))]).toEqual([name, []])
    }
  })
})
