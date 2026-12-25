// #223 R4/R5 —— 本地 `websearch` **工具**这一类的主权闸落在传输层;本文件是它的静态半场 + 纵深普查。
//
// ⚠️ R5 事实更正:R4 把下面这两条传输称为 web search 的**共同执行边界** —— 不成立。它们只覆盖
// 「本地 keyless websearch 工具」这一类。用户配置里的通用 Remote MCP
// (`{"mcp":{"exa":{"type":"remote","url":"…"}}}` → `exa_web_search_exa`)两条都不经过,它的钳制点
// 是 `packages/ext` 的 `tool.execute.before` 钩子(证据:
// `packages/opencode/test/tool/codepuppy-mcp-websearch-gate.test.ts`)。本文件的范围因此**只**是本地
// 工具那一类,别再据它声称 web search 已按类闭合。
//
// 演进史(写在这里免得下一轮又走回头路):
//   R2 收了 legacy `packages/opencode/src/tool/websearch.ts` 的 `execute` 首行。
//   R3 发现打包 sidecar 同时挂载 V2 Location 服务,`packages/core/src/tool/websearch.ts` 是第二份
//      活的同名注册,于是给它也加了首行闸,并加了下面这两张源码普查网当兜底。
//   R4 判普查网**可绕**,给出可执行构造:
//          const id = ["web", "search"].join("")
//          Tool.define(id, /* 调用既有 McpWebSearch.call */)
//      注册名是算出来的(Net A 看不见),传输复用已白名单的 `mcp-websearch.ts`(Net B 也看不见
//      新 URL),新叶子自然不读主权信号 —— 「两个已知实例加闸 + 源码盘点」不是类级规则。
//
// R4 的收口:闸下沉到**共同的执行边界**。本地 keyless web search 要出网只有两条出口,
// 两条都已按 ADR-035 收编为 alpha 全所有权,两条现在都在第一句读同一个信号:
//
//   packages/opencode/src/tool/mcp-websearch.ts  → `call()`      (legacy 引擎唯一的传输)
//   packages/core/src/tool/websearch.ts          → `callMcp()`   (V2 Core 那份副本的传输)
//
// 于是「换个注册名、复用传输」在**执行时**被拒,不需要被任何普查网看见。运行时证据(把 R4 那
// 段构造当变异种真跑一遍)在两个引擎包的 alpha 自有测试里:
//   packages/opencode/test/tool/codepuppy-websearch-failure.test.ts  · "R4 变异" 一组
//   packages/core/test/codepuppy-websearch-sovereignty.test.ts       · "R4 变异" 一组
//
// 本文件因此分成两部分:
//   ① 传输闸的位置锁(主判据的静态半场):两条出口的闸都必须排在构造请求之前。
//   ② 普查网(**纵深,不再是主判据**):抓「自带全新 HTTP 出口的副本」这一类 —— 上游 sync 带进
//      来的新工具是现实里唯一见过的形态,它会带字面量端点,两张网看得见。任何一张网变化 = 有人
//      加了新的 web search 执行面,停下来分类,而不是让它静默上线。

// ── 2026-11-12 I-09:OpenCode 2 上本文件剩下什么 ─────────────────────────────────────────────
// 上面说的两条传输(packages/opencode/src/tool/mcp-websearch.ts、packages/core/src/tool/websearch.ts)和两份叶子随
// OpenCode 2 换代删除(`44b6938b2a`)。2.x 的 websearch 注册与传输都是上游的(packages/core/src/tool/plugin/websearch.ts、
// packages/core/src/plugin/websearch/*),本仓不改上游文件;本地腿的主权判决改在 ext 的 `execute.before` 钩子第一句按工具名下
// (下面「云侧最终闸是 ext 执行钩子的第一句」照常判位置)。于是退役六条:
//   · 「<两条传输>:闸是出网出口的第一句」×2、「出网出口是导出的」—— 替代:packages/ext/src/plugin-host.test.ts
//     「权威 · 联网搜索准入(L5r)」(真宿主里 kill-switch 下 2.x 内置 websearch 与第三方 web search MCP 在 execute.before
//     被拒,反向臂不装 ext 即放行);
//   · 普查网三条(「全仓注册为 websearch 的工具恰好是这两份」「每一份注册的叶子闸…」「直接引用 Exa/Parallel 端点的文件…」)——
//     对象是本仓自己持有的副本,2.x 上本仓不再持有任何一份;按名字认出 web search 工具由 packages/ext/src/cloud-websearch-kill.test.ts
//     的 R6 / R7 两条(合法改名都命中、不相邻不命中)判。无对应用例:「上游 sync 带进来一份自带新端点的副本 ⇒ 停下来分类」
//     这张纵深网在 2.x 上没有对应物(新副本若起的名字认不出,ext 的名字判决关不掉它,见 `#1461`)。
// 「主权信道名…逐字一致」一条去掉两条传输的半句,其余照常判。
//
// ── `#1698` G2:判决与治理云 MCP 的身份改走启动文档 ─────────────────────────────────────────────
// 两个 web search 判决、云 MCP 的名字 / 定义 / 武装标记不再是环境变量,「信道名逐字一致」没有了主语:改判「ext 两条腿读同一个
// `webSearch.killSwitch`、plugin 是治理云 MCP 的唯一核验源(读已发布文档)、ext 原样转出」;旧名字没有读者由
// bootstrap-env-readers.test.ts 的 RETIRED 扫描判。「DEF 在代付两条分支都置位,ARM 只在 kill-switch 分支置位」一条退役:定义恒在
// 文档里(只要有云地址,与 kill-switch 无关)、武装 = kill-switch 且有定义 —— 行为判据是 codepuppy-bootstrap-build.test.ts
// 「登录态的输入逐项进文档」、server.test.ts「the kill switch ships a cloud verdict to the sidecar; platform-pays does not」与
// util 包启动文档单元测试里的「cloudMcpArmed = kill switch on and a cloud MCP present」。`#1897`(ADR-055)起桌面不再配云 MCP:
// 启动文档不写 `cloudMcp`、`cloudMcpArmed` 随之删除,闸搬到 packages/ext/src/web-search-kill-switch.ts。
//
// ── 2026-11-12 `#1662` parity 第 9 项:普查网在 2.x 上重建 ────────────────────────────────────────
// 2.x 上能执行 web search 的地方都挂在同一个 `websearch` 工具后面(供应商经 `WebSearch.Service` 注册),主权判决在 ext 的
// execute.before 按工具名下;本仓自己持有的一份是 ext 的 exa 供应商(packages/ext/src/exa-websearch.ts,顶替上游那份)。纵深网照旧
// 只抓一件事:**新的执行面**(新注册一个供应商 / 新消费 WebSearch.Service / 新写一个供应商端点)出现时停下来分类,不让它静默上线。
//   网 A:生产源码里注册 web search 供应商或消费 WebSearch.Service 的文件,恰好是下面分好类的那些;
//   网 B:生产源码里写着某个供应商端点的文件,恰好是六份上游供应商、ext 的 exa 供应商与登记过的纯说明。
// 两张网各有一条已知的坏:往真树的文件集合里多放一个这样的文件,网必须点名它。

import { readFileSync } from "node:fs"
import { join, resolve } from "node:path"
import { describe, expect, test } from "bun:test"

const REPO_ROOT = resolve(import.meta.dir, "..", "..", "..", "..")
const read = (path: string) => readFileSync(join(REPO_ROOT, path), "utf8")

// ── 以下是纵深,不是主判据 ────────────────────────────────────────────────────

/**
 * 提到端点但**不出网**的文件。网 ② 抓的是「谁能打到 Exa/Parallel」,一段引用端点的**说明**不是
 * 执行面 —— 但它同样让集合变化,所以按「新增即分类」显式登记,并由下面那条断言证明它确实不出网
 * (零 HTTP / 零 MCP 调用原语)。#223 R5:ext 的闸在注释里引用了那份 exa remote MCP 配置示例。
 */
const DOCUMENTED_MENTIONS = [
  // `#1897`:ext 的闸搬到 web-search-kill-switch.ts,注释里不再写那份 exa remote MCP 的地址(只写工具 id),所以不在本表。
  // `#1415`:出网放行集合的静态半场要登记这两个目的地,否则登出 / BYOK 态下 `websearch` 每次
  // 都被我们自己的策略代理 403(该工具在那一态是广告给模型的)。注册表**不出网** —— 它只回答
  // 「这个 host:port 授权了吗」,由 main 进程的 CONNECT 代理来问;下面那条断言逐条证明它不含任何
  // 出网原语。值与真源不许漂由 network-egress-registry.test.ts 的 `#1415` 那一节从两条传输的
  // 源码派生后比对(注册表不自持第二份端点清单)。
  "packages/ui-mac/src/shared/data/egress-static.v1.json",
]
const EGRESS_PRIMITIVES = [/HttpClientRequest\./, /\bfetch\s*\(/, /\.callTool\s*\(/, /new\s+Request\s*\(/]

/** 生产源码与静态资产:各包 `src/` 与 ext 的 `host/`、`engine/` 下 git 可见的 TS / TSX / JSON,去掉测试、cases 与类型声明。 */
function productionSources(): Array<{ path: string; text: string }> {
  const listed = Bun.spawnSync(["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard", "packages"], { cwd: REPO_ROOT })
  return listed.stdout
    .toString()
    .split("\0")
    .filter((path) => /^packages\/[^/]+\/(?:src|host|engine)\/.*\.(?:tsx?|json)$/.test(path) && !/\.(test|spec|cases)\.tsx?$|\.d\.ts$/.test(path))
    .map((path) => ({ path, text: read(path) }))
}
const sources = productionSources()

/** 网 A:注册 web search 供应商(上游 helper:2.6.7 起每个供应商经 `definePlugin` 声明;或任何 `websearch.transform`)或消费 `WebSearch.Service` 的文件。 */
const WEBSEARCH_SURFACE = [/WebSearchProvider\.(?:register|definePlugin)\(/, /\bwebsearch\.transform\(/, /\bWebSearch\.Service\b/]
const surfaceOf = (files: Array<{ path: string; text: string }>) => files.filter((file) => WEBSEARCH_SURFACE.some((pattern) => pattern.test(file.text))).map((file) => file.path).sort()
const CLASSIFIED_SURFACE: Record<string, string> = {
  "packages/core/src/plugin/websearch/exa.ts": "上游 exa 供应商(ext 以同一个 id 顶替)",
  "packages/core/src/plugin/websearch/firecrawl.ts": "上游供应商,需要用户自己的 key",
  "packages/core/src/plugin/websearch/parallel.ts": "上游供应商",
  "packages/core/src/plugin/websearch/perplexity.ts": "上游供应商(2.6.7 新增),需要用户自己的 key,没有 key 不列出",
  "packages/core/src/plugin/websearch/tavily.ts": "上游供应商,需要用户自己的 key",
  "packages/core/src/plugin/websearch/tinyfish.ts": "上游供应商",
  "packages/core/src/plugin/websearch/provider.ts": "上游供应商的注册 helper",
  "packages/core/src/plugin/provider/opencode.ts": "上游 OpenCode Console 的托管搜网,只在连了 Console 账户且远端配置开了它时注册",
  "packages/core/src/tool/plugin/websearch.ts": "唯一的 `websearch` 工具(ext 的 execute.before 按这个名字下主权判决)",
  "packages/core/src/config/plugin/observers.ts": "用户配置的供应商选择(`opencode.config.websearch`,2.6.7 起住在这里)",
  "packages/core/src/config/plugin/policy.ts": "托管策略删供应商后重载",
  "packages/core/src/plugin/host.ts": "插件上下文的 websearch 域(转交给服务)",
  "packages/core/src/plugin/provider/claude-agent/index.ts": "上游 Claude 订阅供应商装它的搜网;整个插件 `opencode.provider.claude-agent` 在 Code Puppy 引擎里不加载(codepuppy-config-injection.ts)",
  "packages/core/src/plugin/provider/claude-agent/websearch.ts": "同上:Claude 订阅的搜网,随该插件不加载",
  "packages/core/src/session/context.ts": "只问有没有可用的供应商(`available()`),据此决定这一步给不给模型 `websearch` 工具;不搜网",
  "packages/plugin/src/promise/adapter.ts": "promise 插件适配层(转交给服务)",
  "packages/server/src/handlers/websearch.ts": "HTTP 路由 `/api/websearch`(转交给服务,同一个服务、同一批供应商)",
  "packages/ext/src/plugin.ts": "ext:默认选 exa、装 Code Puppy 的 exa 供应商(exa-websearch.ts)",
}

/** 网 B:写着某个供应商端点的文件。 */
const ENDPOINT = /mcp\.exa\.ai|search\.parallel\.ai|api\.tavily\.com|mcp\.firecrawl\.dev|agent\.tinyfish\.ai|api\.perplexity\.ai/
const endpointHolders = (files: Array<{ path: string; text: string }>) => files.filter((file) => ENDPOINT.test(file.text)).map((file) => file.path).sort()
const CLASSIFIED_ENDPOINTS = [
  "packages/core/src/plugin/websearch/exa.ts",
  "packages/core/src/plugin/websearch/firecrawl.ts",
  "packages/core/src/plugin/websearch/parallel.ts",
  "packages/core/src/plugin/websearch/perplexity.ts",
  "packages/core/src/plugin/websearch/tavily.ts",
  "packages/core/src/plugin/websearch/tinyfish.ts",
  "packages/ext/src/exa-websearch.ts",
  ...DOCUMENTED_MENTIONS,
]

describe("websearch 执行副本普查(#223 R3 · R4 起降为纵深)", () => {
  test("网 A:注册 web search 供应商或消费 WebSearch.Service 的生产文件,恰好是分好类的那些(新增即停下来分类)", () => {
    expect(surfaceOf(sources)).toEqual(Object.keys(CLASSIFIED_SURFACE).sort())
  })

  test("网 B:写着供应商端点的生产文件,恰好是六份上游供应商、ext 的 exa 供应商与登记过的纯说明", () => {
    expect(endpointHolders(sources)).toEqual([...CLASSIFIED_ENDPOINTS].sort())
  })

  test("已知的坏:多一个注册供应商的文件、多一个写着端点的文件,两张网都点名它", () => {
    const planted = { path: "packages/ext/src/planted-search.ts", text: 'await ctx.websearch.transform((editor) => editor.add({ id: "x" }))\nconst url = "https://mcp.exa.ai/mcp"' }
    expect(surfaceOf([...sources, planted])).toContain(planted.path)
    expect(surfaceOf([...sources, planted])).not.toEqual(Object.keys(CLASSIFIED_SURFACE).sort())
    expect(endpointHolders([...sources, planted])).toContain(planted.path)
    const plantedAsset = { path: "packages/ext/src/planted-search.json", text: JSON.stringify({ url: "https://mcp.exa.ai/mcp" }) }
    expect(endpointHolders([...sources, plantedAsset])).toContain(plantedAsset.path)
    expect(endpointHolders([...sources, plantedAsset])).not.toEqual([...CLASSIFIED_ENDPOINTS].sort())
    // 判官自检:真树确实扫到了文件(不是空集合对空集合)
    expect(sources.length).toBeGreaterThan(1000)
  })

  test("登记为「纯说明」的文件确实不出网(否则它就该按传输分类)", () => {
    for (const path of DOCUMENTED_MENTIONS) {
      const body = read(path)
      for (const pattern of EGRESS_PRIMITIVES)
        expect([path, pattern.source, pattern.test(body)]).toEqual([path, pattern.source, false])
    }
  })

  test("`#1698` 主权判决只在启动文档里:ext 两条腿读同一个 killSwitch;退役的信道名不在 sidecar 白名单里", () => {
    // `#1897`(ADR-055):闸从 cloud-websearch-kill.ts 搬到 web-search-kill-switch.ts;治理云 MCP 的身份核验随云 MCP 一并退役。
    const extGate = read("packages/ext/src/web-search-kill-switch.ts")
    // 云腿与本地腿的判决函数都恰好返回 webSearch.killSwitch(此前是两个恒等于它的环境变量,可以漂成不相等)
    expect(extGate.match(/\n  return bootstrap\.webSearch\.killSwitch\n/g)?.length).toBe(2)
    // 退役的信道名一个都不在 sidecar 白名单里(没有读者由 bootstrap-env-readers.test.ts 判)
    const allowlist = read("packages/ext/host/main/sidecar-env.ts")
    for (const name of ["CODEPUPPY_LOCAL_WEBSEARCH_DENY", "CODEPUPPY_CLOUD_WEBSEARCH_DENY", "CODEPUPPY_CLOUD_MCP_ARM", "CODEPUPPY_CLOUD_MCP_DEF", "CODEPUPPY_CLOUD_MCP_SERVER", "CODEPUPPY_CLOUD_MCP_URL", "CODEPUPPY_MCP_TOKEN"])
      expect(allowlist).not.toContain(`"${name}"`)
  })

  // `#1667`(#1665 L3 交回):2.x 的执行钩子是 `context.tool.hook("execute.before", …)`(只有它允许失败,抛出即拒掉这次调用)。
  // `#1897`:云工具契约校验随云 MCP 退役(原生工具的入参由 ext 自己的 schema 判),闸仍须是钩子体的第一句。
  test("云侧最终闸是 ext 执行钩子的第一句(排在 ctx.ask 之前)", () => {
    const plugin = read("packages/ext/src/plugin.ts")
    const hook = plugin.indexOf('context.tool.hook("execute.before"')
    expect(hook).toBeGreaterThanOrEqual(0)
    const gate = plugin.indexOf("assertWebSearchToolAllowed(event.tool", hook)
    expect(gate).toBeGreaterThan(hook)
    // 钩子体里闸之前没有别的语句(只允许注释)
    const body = plugin.slice(plugin.indexOf("{", hook) + 1, gate)
    expect(body.replace(/\/\/[^\n]*/g, "").trim()).toBe("")
  })

  // `#1897`(ADR-055)退役两条:「ext 装载回执是 mcp.transform 的第一句」(`installCloudMcp` 随云 MCP 删除)与
  // 「kill-switch 分支写的是中和条目」(注入面不再写任何云 MCP 条目)。行为判据换成 codepuppy-config-injection.test.ts
  // 「kill-switch:…配置里没有任何云 MCP 条目」与「平台代付:…引擎配置里没有云 MCP server」;这里只留一道残留棘轮。
  test("`#1897` 注入面不再有云 MCP 的写法(定义工厂、中和条目、云 server 名都不在)", () => {
    const injection = read("packages/ext/host/main/codepuppy-config-injection.ts")
    expect(injection).toContain("applyWebSearchDenies(") // 手段自证:读的是真注入面
    for (const token of ["materializeCloudMcpConfig", "WITHHELD_CLOUD_MCP", "cloudMcp.name", "cloudMcpWithheld"]) expect([token, injection.includes(token)]).toEqual([token, false])
    expect(injection).not.toMatch(/process\.env\[[A-Z_]*CLOUD_MCP/)
  })
})
