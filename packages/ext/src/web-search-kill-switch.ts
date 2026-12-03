// web-search-kill-switch — ADR-009 B2 / ADR-046 D3、D6 的 web search 逃生开关在工具执行前的最终闸(#1897 起;
// 取代桌面云 MCP 时代那份开关模块里与 MCP 无关的那一半,ADR-055;旧模块随云 MCP 退役删除)。
//
// 开关的辖区(ADR-046 D3,owner 2026-09-24):**我们自己提供的两条搜网腿** —— 本地 keyless `websearch` 与原生
// `cloud_web_search` —— 以及按名字认出的第三方搜网工具(尽力拦截,不是保证,D6)。开关之外账户信号不参与:
// 登出 / 自带密钥 / 平台代付三态全放行(D1、D6)。
//
// 为什么在 `tool.execute.before`:注入面的 permission deny(ui-mac `cloud-web-search.ts` 的 applyWebSearchDenies)
// 只是可用性 —— 后置 allow / `approved` 都能顶掉它(#223 R2/R3)。本闸不查任何 permission ruleset,抛出点早于
// `ctx.ask`,故没有任何授权能覆盖它。判决读启动文档的 `webSearch.killSwitch`(`#1698`)。
//
// 云 MCP 时代的治理豁免(端点身份核验、`installCloudMcp` 装载握手、跨 Location 归属)随桌面云 MCP 退役一并删除:
// 原生 `cloud_web_search` 是 ext 自己注册的工具,同名冒领被 ADR-041 的身份账本拒绝,不再需要按端点认身份。
import { codepuppyBootstrap, type CodePuppyBootstrap } from "../../util/src/codepuppy-bootstrap"

/** 原生云搜网工具(`CLOUD_NATIVE_TOOLS` 的一员)。开关下它拿只点名开关的那一句。 */
const CLOUD_WEB_SEARCH_TOOL = "cloud_web_search"

/**
 * web search 的主权判决(ADR-009 B2):main 判一次 kill-switch 写进启动文档的 `webSearch.killSwitch`(`#1698`)。
 * 云侧与本地侧恒等于它(`#1411`)。参数是测试接缝,缺省取本进程已发布的文档(没有 ⇒ 抛,ext 没有无文档模式)。
 */
export function cloudWebSearchDenied(bootstrap: CodePuppyBootstrap = codepuppyBootstrap()): boolean {
  return bootstrap.webSearch.killSwitch
}

export function localWebSearchDenied(bootstrap: CodePuppyBootstrap = codepuppyBootstrap()): boolean {
  return bootstrap.webSearch.killSwitch
}

/**
 * 具名 web search 引擎词。只收**专职**网页搜索的产品名 —— `google` / `bing` 这类同时是文档、
 * 地图、邮件的品牌不收,免得把 `gdrive_search`、`bing_maps_search` 一类误杀(AC4)。
 * 这是启发式词表,**非穷尽**,加词不改变任何保证的形状。
 */
const SEARCH_ENGINE_WORDS = new Set([
  "web",
  "internet",
  "online",
  "brave",
  "exa",
  "tavily",
  "perplexity",
  "serper",
  "serpapi",
  "duckduckgo",
  "ddg",
  "searx",
  "searxng",
  "kagi",
])

/** 工具 id → 小写词元。切 `_` / `-` 等分隔符,并切 camelCase 边界(`websearchTool` → web…/Tool)。 */
function toolWords(tool: string): string[] {
  return tool
    .replace(/([a-z0-9])([A-Z])/g, "$1 $2")
    .split(/[^a-zA-Z0-9]+/)
    .filter(Boolean)
    .map((word) => word.toLowerCase())
}

/**
 * 命中判据 = 这个工具 id **看起来**是一个 web search。**尽力而为,不谎称穷尽**(#223 R6)。
 *
 * 原生云搜网工具是 `cloud_web_search`;MCP 工具 id 由引擎拼成 `<server>_<tool>`,用户自带的 exa remote MCP 落地为
 * `exa_web_search_exa`(前缀是 server 名、后缀是工具名自带的)。刻意不写死任何字面量:第三方把工具改名成
 * `web_search_v2` 之类时闸不能哑掉。兄弟云工具(`cloud_dispatch` / `cloud_status` / `cloud_web_fetch` …)
 * 一律不命中 —— AC4 要求的「不误杀」。
 *
 * 两条判据:
 *   ① 去掉全部分隔符后含 `websearch` / `searchweb` —— 覆盖 `web_search`、`web-search`、
 *      `search_web`、`websearchTool`、`exa_web_search_exa`、`web_search_v2` 等一切写法;
 *   ② `search` 与一个具名搜索引擎词**相邻** —— 覆盖 `brave-search`、`tavily_search`。
 *
 * ②**必须是相邻,不是「同时出现」**(#223 R7 out-of-round Minor):按集合判会把
 * `brave_translate_and_search`、`internet_archive_search` 一类第三方工具误杀,那与 AC4「不误杀」
 * 反向。相邻判据同时让实现与本注释宣称的口径一致(此前文档说相邻、实现按集合,是两张皮)。
 *
 * **已知漏洞(R6 实测,以回归钉住)**:非 ASCII 工具名经 `McpCatalog.sanitize`
 * (`[^a-zA-Z0-9_-]` → `_`)后只剩下划线,任何按名字的分类器都看不见它。因此「按名字关掉一切
 * 第三方 web-search MCP」**做不到**,ADR-009 已按此收窄宣称:第三方 web-search MCP 不在本票
 * 保证内,本闸对它是尽力拦截。
 */
export function isWebSearchToolId(tool: string): boolean {
  const glued = tool.toLowerCase().replace(/[^a-z0-9]/g, "")
  if (glued.includes("websearch") || glued.includes("searchweb")) return true
  const words = toolWords(tool)
  for (let i = 1; i < words.length; i++) {
    const [left, right] = [words[i - 1]!, words[i]!]
    if (left === "search" && SEARCH_ENGINE_WORDS.has(right)) return true
    if (right === "search" && SEARCH_ENGINE_WORDS.has(left)) return true
  }
  return false
}

/**
 * 判决单个工具 id。返回模型可见的拒绝理由;`undefined` = 放行。只有 kill-switch 置位才拒(ADR-046 D1/D6)。
 *
 * - 原生 `cloud_web_search`:只点名开关。
 * - 其它按名字认出的搜网工具(本地 `websearch`、第三方):点名开关,说清它关的是 Code Puppy 自己的两条腿与按名字认出的
 *   工具,并叫模型别去找替代(`#1461` 起不再宣称穷尽 —— 认不出名字的第三方搜网工具结构上关不掉)。
 *   刻意**不**在文案里写「认不出的照常可用」—— 那是在给模型指一条绕过用户开关的路。
 */
export function webSearchToolDenial(tool: string, bootstrap: CodePuppyBootstrap = codepuppyBootstrap()): string | undefined {
  if (!isWebSearchToolId(tool)) return undefined
  if (tool === CLOUD_WEB_SEARCH_TOOL)
    return cloudWebSearchDenied(bootstrap) ? "the Code Puppy web search kill switch (ADR-009 B2) is set" : undefined
  if (localWebSearchDenied(bootstrap) || cloudWebSearchDenied(bootstrap))
    return (
      "the Code Puppy web search kill switch (ADR-009 B2) is set; it turns off Code Puppy's own web search tools " +
      "— the local keyless one and the platform-hosted one — and any MCP tool it recognizes as web search " +
      "by name, this one included. Do not look for another web search tool: the switch means web search " +
      "is off on purpose for this session"
    )
  return undefined
}

export class WebSearchSovereigntyError extends Error {
  constructor(tool: string, reason: string) {
    super(
      `${tool} is unavailable: ${reason}. ` +
        "This is not a transient failure and no permission grant can lift it; do not retry. " +
        "Answer without web search and say so.",
    )
    this.name = "WebSearchSovereigntyError"
  }
}

/** `tool.execute.before` 的首行。命中即抛 —— 抛出点早于 `ctx.ask`,故 approved/后置 allow 够不着。 */
export function assertWebSearchToolAllowed(tool: string, bootstrap: CodePuppyBootstrap = codepuppyBootstrap()): void {
  const reason = webSearchToolDenial(tool, bootstrap)
  if (reason) throw new WebSearchSovereigntyError(tool, reason)
}
