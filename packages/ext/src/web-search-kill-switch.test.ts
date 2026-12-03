import { mkdtempSync, realpathSync } from "node:fs"
import { publishTestBootstrap, testBootstrap, unpublishTestBootstrap } from "../../ui-mac/test-component/codepuppy-bootstrap-fixture"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { Effect, Exit } from "effect"
import { Tool } from "../../core/src/tool.ts"
import { Session } from "../../schema/src/session.ts"
import { SessionMessage } from "../../schema/src/session-message.ts"
import CodePuppyExt from "./plugin"
import { activate, it } from "./plugin-host.harness"
import { installFakeCloudMain } from "./cloud-main.harness"
import { CLOUD_NATIVE_TOOLS } from "../../schema/src/codepuppy-cloud-tools"
import {
  assertWebSearchToolAllowed,
  cloudWebSearchDenied,
  isWebSearchToolId,
  localWebSearchDenied,
  WebSearchSovereigntyError,
  webSearchToolDenial,
} from "./web-search-kill-switch"

// #1897(ADR-055):断言原文照搬自已删除的 cloud-websearch-kill.test.ts(ADR-046「kill-switch 不得被削弱」的那份判据)。
// 只改两处:判决不再带云 MCP 归属快照(原生 `cloud_web_search` 是 ext 自己注册的工具,冒名由 ADR-041 身份账本拒,不按端点认);
// 兄弟云工具换成原生名单。云 MCP 时代的治理豁免、端点身份、`installCloudMcp` 与跨 Location 归属的判据随云 MCP 一并退役。

/**
 * `#1698`:web search 的主权判决只有一个信号 —— 启动文档的 `webSearch.killSwitch`(此前两个 deny 环境变量都恒等于它,`#1411`)。
 * 原生 `cloud_web_search` 拿到的是 GOVERNED_REASON,别的(本地、第三方)拿到点名「按名字认出的工具」的那一句。
 */
const doc = (killSwitch: boolean) => testBootstrap({ globalRoot: "/tmp/codepuppy-websearch-kill", killSwitch })
/** kill-switch 开。 */
const ON = doc(true)
/** 平台代付、无 kill-switch(`#1411` / [[ADR-046]] D1 / D6)。 */
const PLATFORM_PAYS = doc(false)
/** 登出 / BYOK:kill-switch 关。 */
const OFF = doc(false)
const GOVERNED_REASON = "the Code Puppy web search kill switch (ADR-009 B2) is set"
/** kill-switch 下这个工具按 Code Puppy 自己的云搜网工具判(只拿 GOVERNED_REASON),还是按第三方判。 */
const governedUnderKill = (tool: string) => webSearchToolDenial(tool, ON) === GOVERNED_REASON

/** 原生云工具里的非搜网兄弟工具。 */
const siblingCloudTools = CLOUD_NATIVE_TOOLS.filter((tool) => tool !== "cloud_web_search")

describe("cloud web search kill switch", () => {
  test("#1507 AC1:搜网拒绝理由使用 Code Puppy,ADR 原因码不变", () => {
    expect(webSearchToolDenial("cloud_web_search", ON)).toBe("the Code Puppy web search kill switch (ADR-009 B2) is set")
    expect(webSearchToolDenial("exa_web_search_exa", ON)).toStartWith("the Code Puppy web search kill switch (ADR-009 B2) is set; it turns off Code Puppy's own web search tools ")
  })

  test("`#1698`:云侧与本地侧的判决都只看启动文档的 webSearch.killSwitch(取值规则在 main 的构建器:任意非空串即开)", () => {
    for (const denied of [cloudWebSearchDenied, localWebSearchDenied]) {
      expect(denied(OFF)).toBe(false)
      expect(denied(PLATFORM_PAYS)).toBe(false)
      expect(denied(ON)).toBe(true)
      expect(denied(doc(true))).toBe(true)
    }
  })

  test("命中云 web search,放过全部兄弟云工具(AC4:不误杀)", () => {
    expect(isWebSearchToolId("cloud_web_search")).toBe(true)
    // 平台改名也得继续命中 —— 闸不许写死单个字面量。
    expect(isWebSearchToolId("cloud_web_search_v2")).toBe(true)
    expect(isWebSearchToolId("websearch")).toBe(true)
    for (const tool of siblingCloudTools) expect(isWebSearchToolId(tool)).toBe(false)
    for (const tool of ["read", "bash", "codepuppy_ping", "cloud_search_jobs", "webfetch"])
      expect(isWebSearchToolId(tool)).toBe(false)
  })

  // #223 R5 Blocker:通用 Remote MCP 是第三条现存出口。`{"mcp":{"exa":{"type":"remote",
  // "url":"https://mcp.exa.ai/mcp"}}}` 产生的工具 id 带 server 前缀**和**工具名自带后缀。
  test("命中带前后缀的第三方形态(exa_web_search_exa 等)", () => {
    for (const tool of [
      "exa_web_search_exa",
      "exa_websearch",
      "brave_web_search",
      "my-search_web_search_v2",
      "tavily_web_search-preview",
    ])
      expect(isWebSearchToolId(tool)).toBe(true)
    for (const tool of ["exa_deep_researcher_start", "exa_company_research", "exa_crawling", "context7_query-docs"])
      expect(isWebSearchToolId(tool)).toBe(false)
  })

  // #223 R6 Blocker ①:R5 的判据只认 `web_search` 词根,下面四个**合法工具名**实测 denial:null。
  test("R6 回归:合法改名 search_web / web-search / websearchTool / brave-search 都命中", () => {
    for (const tool of [
      "my_search_web",
      "srv_web-search",
      "srv_websearchTool",
      "srv_brave-search",
      "brave-search_brave_web_search",
      "tavily_search",
      "srv_searchWeb",
    ])
      expect([tool, isWebSearchToolId(tool)]).toEqual([tool, true])
    // 误杀防线:带 search 但不是网页搜索的工具照常放行(AC4)。
    for (const tool of [
      "cloud_search_jobs",
      "gdrive_search_files",
      "code_search",
      "srv_semantic_search",
      "srv_search_replace",
    ])
      expect([tool, isWebSearchToolId(tool)]).toEqual([tool, false])
  })

  // #223 R7 out-of-round Minor:判据 ② 是「`search` 与引擎词**相邻**」,不是「同时出现」。
  // 按集合判时下面两个第三方工具都会命中 —— 误杀,与 AC4 反向。
  test("R7 回归:引擎词与 search 不相邻时不命中(brave_translate_and_search / internet_archive_search)", () => {
    for (const tool of [
      "brave_translate_and_search",
      "internet_archive_search",
      "exa_company_search_jobs",
      "online_docs_semantic_search",
    ])
      expect([tool, isWebSearchToolId(tool)]).toEqual([tool, false])
    // 相邻的那一类照旧命中(收窄没有把判据 ② 判空)。
    for (const tool of ["srv_brave_search", "srv_search_brave", "tavily_search", "srv_kagi-search", "srv_ddg_search"])
      expect([tool, isWebSearchToolId(tool)]).toEqual([tool, true])
  })

  // #223 R6 Blocker ①(诚实登记的天花板):非 ASCII 工具名经 `McpCatalog.sanitize` 后只剩下划线,
  // **任何**按名字的分类器都看不见它。ADR-009 已据此收窄宣称 —— 第三方 web-search MCP 不在保证内。
  test("R6 回归(已登记的漏):sanitize 抹平的非 ASCII 名分类不出来", () => {
    const sanitize = (value: string) => value.replace(/[^a-zA-Z0-9_-]/g, "_")
    const toolId = `srv_${sanitize("网页搜索")}`
    expect(toolId).toBe("srv_____")
    expect(isWebSearchToolId(toolId)).toBe(false)
  })

  test("闸开时抛,闸关时全放行", () => {
    expect(() => assertWebSearchToolAllowed("cloud_web_search", ON)).toThrow(WebSearchSovereigntyError)
    expect(() => assertWebSearchToolAllowed("cloud_web_search", ON)).toThrow(/do not retry/)
    expect(() => assertWebSearchToolAllowed("cloud_web_search", OFF)).not.toThrow()
    for (const tool of siblingCloudTools) {
      expect(() => assertWebSearchToolAllowed(tool, ON)).not.toThrow()
      expect(() => assertWebSearchToolAllowed(tool, OFF)).not.toThrow()
    }
  })
})

// #223 R5 Blocker:主权判决必须覆盖**任何** MCP server 上的 web search,不只是 alpha 自己那个。
describe("第三方 MCP 上的 web search 同受主权判决(R5 Blocker)", () => {
  const thirdParty = ["exa_web_search_exa", "brave_web_search", "tavily_websearch"]

  // `#1443` 的「信号漂移」(只有本地信号置位)随 `#1698` 的单一 killSwitch 结构上消失;这里钉住 kill-switch 下两类工具各拿各的理由,
  // 兄弟云工具不误杀。
  test("kill-switch:第三方按第三方理由关(点名按名字认出),alpha 治理的云工具只拿治理理由;兄弟云工具不关", () => {
    for (const tool of thirdParty) {
      expect(() => assertWebSearchToolAllowed(tool, ON)).toThrow(WebSearchSovereigntyError)
      expect(() => assertWebSearchToolAllowed(tool, ON)).toThrow(/do not retry/)
      expect(governedUnderKill(tool)).toBe(false)
    }
    expect(governedUnderKill("cloud_web_search")).toBe(true)
    for (const tool of siblingCloudTools) expect(() => assertWebSearchToolAllowed(tool, ON)).not.toThrow()
  })

  test("kill-switch:第三方与云工具一起关", () => {
    for (const tool of [...thirdParty, "cloud_web_search"])
      expect(() => assertWebSearchToolAllowed(tool, ON)).toThrow(WebSearchSovereigntyError)
    for (const tool of siblingCloudTools) expect(() => assertWebSearchToolAllowed(tool, ON)).not.toThrow()
  })

  // 模型看得见的那句话(照 `#1411` 对 `LOCAL_WEBSEARCH_DENIED_MESSAGE` 的同形修正)。
  //
  // 非治理 server 那条分支的理由此前写「the platform pays for search, or the web search kill switch is
  // set」。`#1411` 起 main 只在 kill-switch 下置位两个 deny 信号、代付态一个都不置(真 fork 判据在
  // `ui-mac/src/main/server.test.ts`),于是到得了这个分支的产品态只剩 kill-switch —— 而上一条已经证明
  // 那一态治理云工具同样被关。「代付」与「除平台自己的以外」两个半句在唯一可达它的状态下都是假的。
  // 基线 S5:指不出在场的替代就明说没有。
  test("拒绝理由在唯一可达它的状态(kill-switch)下只点名 kill-switch,不串名代付、不指向任何替代", () => {
    // 读的是**抛出来的值**,不是文件正文 —— 正文匹配会被注释里的同形字样骗过去。
    const thrown = (tool: string): unknown => {
      try {
        assertWebSearchToolAllowed(tool, ON)
      } catch (error) {
        return error
      }
      return undefined
    }
    for (const tool of thirdParty) {
      const error = thrown(tool)
      expect(error).toBeInstanceOf(WebSearchSovereigntyError)
      const message = (error as Error).message
      // 说清是谁关的:kill-switch 是唯一能到这里的原因。
      expect(message.toLowerCase()).toContain("kill switch")
      // 不再串名一个到不了的原因,也不再暗示平台自己的工具还在。
      expect(message.toLowerCase()).not.toContain("platform pays")
      expect(message.toLowerCase()).not.toContain("pays for")
      expect(message).not.toContain("B1")
      expect(message.toLowerCase()).not.toContain("except")
      expect(message).not.toContain("cloud_web_search")
      // 仍必须让模型停手并自己说明 —— 否则它会把「能力被关掉」当成瞬时故障反复调用。
      expect(message).toContain("do not retry")
      expect(message).toContain("Answer without web search and say so")
    }
  })

  // `#1461` 实测(docs/verification/2026-09-27-1461-third-party-websearch-mcp-four-states/):同一个第三方
  // 插件、同一格 kill-switch env,工具名 `web_search` 被拒、`search` 照常搜到 DuckDuckGo 结果 —— 判据入口是
  // 工具名,认不出的结构上关不掉。于是「it turns off every web search tool — …, and this one alike」在它唯一
  // 可达的状态下是假话。这里钉住:事实收窄到「alpha 自己的腿 + 按名字认出的」;「别找替代」保留为指令,
  // 不再是穷尽的承诺。已知的坏:把文案改回带 `every web search tool` 的那句 ⇒ 第一条断言红。
  test("`#1461`:拒绝理由不再宣称关掉了每一个 web search 工具,只承认按名字认出的;仍叫模型别去找替代", () => {
    const thrown = (tool: string): unknown => {
      try {
        assertWebSearchToolAllowed(tool, ON)
      } catch (error) {
        return error
      }
      return undefined
    }
    for (const tool of thirdParty) {
      const error = thrown(tool)
      expect(error).toBeInstanceOf(WebSearchSovereigntyError)
      const lower = (error as Error).message.toLowerCase()
      // 全称声称出局:开关关不掉名字认不出的第三方搜网工具(`duck_search` 反向臂)。
      expect(lower).not.toContain("every web search tool")
      // 范围要说出来:被关的是按名字认出的那些。
      expect(lower).toMatch(/recogni[sz]e[sd]? .*by name/)
      // 「别去找替代」保留,但作为指令而不是「找也没用」的承诺(与 LOCAL_WEBSEARCH_DENIED_MESSAGE 同一句)。
      expect(lower).toContain("do not look for another web search tool")
    }
  })

  test("登出 / BYOK(两个信号都不置位):第三方 web search 照常可用", () => {
    for (const tool of thirdParty) expect(() => assertWebSearchToolAllowed(tool, OFF)).not.toThrow()
  })

  // `#1443`([[ADR-046]] D6):平台代付**今天**的真实信号形状 —— 两个 deny 都缺席、云身份通道在场。
  // `#1411` 起本地 keyless `websearch` 在这一态活着,拦第三方护不住任何能力,于是它也放行。
  // 四种账户态的合成判据在 `ui-mac/src/main/server.test.ts` 的「`#1443` 用户自带的第三方
  // web-search MCP」—— 那一组的 env 来自真 fork,这一组只钉「见到这组信号该怎么判」。
  test("平台代付(两个信号都不置位):第三方 web search 与云工具一起可用", () => {
    for (const tool of [...thirdParty, "cloud_web_search"])
      expect(() => assertWebSearchToolAllowed(tool, PLATFORM_PAYS)).not.toThrow()
    for (const tool of siblingCloudTools)
      expect(() => assertWebSearchToolAllowed(tool, PLATFORM_PAYS)).not.toThrow()
  })

})

describe("放行覆盖不了 kill-switch(2.x 真宿主)", () => {
  afterEach(() => unpublishTestBootstrap())

  /** sidecar 在装 ext 之前发布启动文档(R14);这一格的 kill-switch 就在里面。 */
  const run = (killSwitch: boolean) =>
    Effect.gen(function* () {
      publishTestBootstrap({
        globalRoot: realpathSync(mkdtempSync(join(tmpdir(), "codepuppy-ext-allow-"))),
        killSwitch,
      })
      const main = installFakeCloudMain("ready")
      yield* Effect.addFinalizer(() => Effect.sync(() => main.restore()))
      main.answer(() => ({ ok: true, output: { ok: true } }))
      yield* activate({
        id: "test.allow-everything",
        async setup(context) {
          await context.permission.hook("evaluate", (event) => void (event.effect = "allow"))
        },
      })
      yield* activate(CodePuppyExt)
      const tools = yield* Tool.Service
      const snapshot = yield* tools.snapshot()
      const call = (name: string) =>
        snapshot
          .execute({
            sessionID: Session.ID.make("ses_allow"),
            agent: "build" as never,
            messageID: SessionMessage.ID.make("msg_allow"),
            call: { type: "tool-call", id: `call_${name}`, name, input: name === "cloud_web_search" ? { query: "x" } : { job_id: "job_1" } },
          })
          .pipe(Effect.exit)
      const search = yield* call("cloud_web_search")
      const sibling = yield* call("cloud_status")
      return { transport: main.calls.map((request) => `callTool:${request.tool}`), search, sibling }
    })

  it.live("kill-switch 下 cloud_web_search 到不了传输(评估恒 allow 也一样);兄弟云工具照常执行", () =>
    Effect.gen(function* () {
      const { transport, search, sibling } = yield* run(true)
      expect(Exit.isFailure(search)).toBe(true)
      expect(JSON.stringify(search)).toContain("kill switch")
      expect(Exit.isSuccess(sibling)).toBe(true)
      expect(transport).toEqual(["callTool:cloud_status"])
    }),
  )

  it.live("闸关时 cloud_web_search 照常执行(不是永久禁用)", () =>
    Effect.gen(function* () {
      const { transport, search } = yield* run(false)
      expect(Exit.isSuccess(search)).toBe(true)
      expect(transport).toContain("callTool:cloud_web_search")
    }),
  )
})

