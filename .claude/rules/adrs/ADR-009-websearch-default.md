---
id: ADR-009
title: web search 默认策略 —— 登出/BYOK keyless 放开;登录态云优先权威 + 逃生开关跨本地/云
kind: adr
status: superseded
date: 2026-06-18
amended: 2026-08-03
related: [ADR-002, ADR-005, ADR-006, ADR-018, ADR-029, ADR-035]
paths: [".claude/rules/adrs/ADR-009-websearch-default.md"]
active_clauses: {}
retired_clauses: {"all":"ADR-046"}
---

> **效力见 [决策表](../DECISIONS.md)** · superseded。下文仅供追溯，不作为当前开发约束。 接替依据为 ADR-046。 决策 A 的继承范围见后继原文。

## 背景
opencode `websearch`(Exa/Parallel)默认只给官方 `opencode`(Zen)provider(`packages/opencode/src/tool/registry.ts` 的 `webSearchEnabled()` 闸门)。第三方 provider(DeepSeek 等)只有 `webfetch`。该工具由 sidecar **直连** Exa/Parallel、不带 opencode 鉴权,key 为可选(仅避公共端点限流)。

2026-07 平台把 `web_search` 做成 host-tool 端点族首员(key 恒在 gateway,per-call 计费归租户),并经 `cloud` MCP 薄壳暴露给已登录桌面端。E7(alpha-code#223)据此把 web search 主权从「一律 keyless 放开」收窄为「登录态门控 + 云优先」。本 ADR 因此从**单一决策**扩为**两态决策**,并登记 kill-switch 与失败诚实的类语义。E7 的完整勘破与替代否决见 `docs/design/2026-07-22-e7-cloud-web-search-baseline.md`。

## 就地修订 · 2026-08-03(凭证传递手段被取代;**决策实质不变**)

> owner 批准就地修订(不新开 ADR、不改编号);触发者 `alpha-code#733`(REQ-130)。
> **本条不是一次新决策。** web search 的默认行为、B1 的登录态门控、B2 的 kill-switch 语义
> 一个字都没变;变的只是本 ADR 下文反复引用的那条**凭证传递手段**已被取代。

**云 MCP 现在走标准 MCP OAuth。** 该 server 的定义里**没有任何凭证通道** —— 没有
`headers.Authorization`、没有 `{file:…}` 引用;它声明一个 OAuth 客户端(CIMD `clientId` +
本机回环 `redirectUri`),凭证由**引擎自己的 OAuth store 按 server URL 绑定持久化并自动刷新**
(`packages/opencode/src/mcp/auth.ts` / `oauth-provider.ts`)。下文 R5/R6 各段里
「含完整 URL 与 Authorization header」「`{file:}` 引用由 `installCloudMcp()` 自己解析」
「断言配置里连一个 URL / Authorization 头都不存在」等表述,描述的是**当时**的形态,
按史料保留;**当前形态以本条为准**。

**`ALPHA_CLOUD_TOKEN` 仍然是 B1 的判据。** 它继续被写盘、继续与 `ALPHA_CLOUD_MCP_URL` 一起
判定「平台代付」并驱动 web search 主权 —— B1 那一行**不必改**。它只是不再是云 MCP 的
Authorization 来源。**排障含义**:云 MCP 未授权时**轮换 `ALPHA_CLOUD_TOKEN` 没有用**,
正确动作是让用户在扩展中心走 `needs_auth` → 浏览器授权。

**`oauth: false` 从来不是中性设置** —— 这是本 ADR 当初没写下来、而事后咬了人的东西。
引擎 `packages/opencode/src/mcp/index.ts` 的 `const oauthDisabled = mcp.oauth === false` 决定
要不要构造 `McpOAuthProvider`;没有 provider,`@modelcontextprotocol/sdk` 的 401 分支
(`client/streamableHttp.js` 的 `response.status === 401 && this._authProvider`)整条不走。
⇒ 写下 `oauth: false` 的那一刻,该 server **结构上永远进不了 `needs_auth`**,凭证缺失只能
表现为 `failed`,而 `failed` 在产品面上没有任何补救入口。下文 R6 的中和条目
(`WITHHELD_CLOUD_MCP`)仍**故意**保留 `oauth: false` —— 那里要的正是「连都别想连」,
与这里说的缺陷方向相反,不要一并改掉。

活动合同见 `docs/contracts/platform-integration.md` 的 MCP facade / Secret transport 两段。

## 决策 A(2026-06-18,原始,现降级为登出/BYOK 兜底)

> 全部落 alpha 自有文件,零改 upstream。以下四条**仍成立**,但其适用面被决策 B 收窄到**登出 / BYOK** 一态。

1. **默认放开(登出/BYOK 态)**:`ui-mac/src/main/server.ts` 的 `preferAppEnv()` 注入 `OPENCODE_ENABLE_EXA`(默认 `"1"`,set-if-unset)→ 经 sidecar env 继承 → 对**任意 provider** 放开。**不改 `registry.ts` 闸门**。
2. **不做前端 key 入口**:终端用户默认拿 keyless + 限流的 websearch。
3. **秘钥基础设施**:`alpha-secrets.ts` 启动把 `alpha.env`(`KEY=VALUE`)灌进 `process.env`,**不覆盖已有**(shell 优先);`alpha.env` 已 gitignore。
4. **逃生开关**:`ALPHA_WEBSEARCH_DISABLE=1`(语义见决策 B §B2)。

## 决策 B(2026-07-22,E7 收编:登录态云优先 + kill-switch 语义)

已交付实现:cloud-first 选路 **#488**(PR#504)、kill-switch force-off + 云收敛 **#490**(PR#507)、caps 事实 **#491**(PR#510)、失败诚实 **#489**(2026-07-25,经 [[ADR-035]] L3 接管解锁)、冷启动时序修复 **#621**(2026-07-25)。

### B1. 登录态门控选择(云优先),抑制靠本地主权 force-off

- **已登录 / 平台付费**(`ALPHA_CLOUD_MCP_URL` + `ALPHA_CLOUD_TOKEN` 密钥文件同在):`cloud_web_search` 为**权威**;`applyWebSearchSovereignty()` **覆盖写 `"0"`**(非 `??`,压过用户 shell export)到 4 个 keyless flag —— `OPENCODE_ENABLE_EXA` / `OPENCODE_EXPERIMENTAL_EXA` / `OPENCODE_ENABLE_PARALLEL` / `OPENCODE_EXPERIMENTAL_PARALLEL`。模型面上只剩一个 web search 工具。**该闸在每次 sidecar fork 前重算**(`spawnLocalServer`,`syncSecretFiles` 之后),不是只在 `preferAppEnv` 里算一次 —— 两个判据在 `preferAppEnv` 时都还不成立(见「后果 · #621」)。**env force-off 之外还有两道闸**(2026-07-25 补,#223):注入面把本地工具 ID `websearch` 也写 `permission: "deny"`(`cloud-web-search.ts`,负责把工具从模型工具表滤掉),以及**不可覆盖的最终闸** `ALPHA_LOCAL_WEBSEARCH_DENY` —— 同一函数两个方向都写(置位/删除),经 `sidecar-env.ts` 白名单进 sidecar,由**两份已挂载的 websearch 副本**(`packages/opencode/src/tool/websearch.ts` 与 `packages/core/src/tool/websearch.ts`,2026-07-26 R3 补齐第二份)在 `execute` 首行消费 —— 见裁决 (b)。
- **主权基线的取点**(2026-07-25 补,#223):force-off 是覆盖写,会销毁用户真值,登出 respawn 要还原,故必须留底。基线必须在**登录 shell env 合入之后**、首次主权计算之前截取;取早了会把「用户 rc 里 `export OPENCODE_ENABLE_PARALLEL=1`」这类真值丢掉,首次已登出启动就换错 provider。
- **密钥同步失败 = 拒绝 fork**(2026-07-25 补,#223):`syncSecretFiles` 失败时不得继续 fork —— 登出删不掉旧 token 文件的话主权闸仍判 `platformPays=true`,新 sidecar 会带着已作废的 token 注册云工具;反向地登录写失败会静默回落 keyless。fail closed。
- **登出 / BYOK**:云暗(`sidecar.ts` 云 MCP 仅在上述密钥齐备时注册);仅 keyless 本地(决策 A 照常,4 flag 回到 set-if-unset 默认)。
- **权威判据**:登录态由 alpha-code **本地推导**(`alpha-auth.ts §③`),选路是本地开关的函数。**否决**任何「需 platform 回声选路状态」的方案(REQ-097 式跨仓无底洞)、以及「重排/改名远端工具」「description 引导」等非主权手段。

### B2. `ALPHA_WEBSEARCH_DISABLE` = 一开关一具名能力(web_search),跨本地 + 云,不误伤兄弟

- 置位 → 与登录态无关,同样 `applyWebSearchSovereignty()` 覆盖写 4 个 keyless flag 为 `"0"`(压过 shell export),**并**把本地工具 ID `websearch` 写 `permission: "deny"` + 置位 `ALPHA_LOCAL_WEBSEARCH_DENY`(裁决 (b),2026-07-25)。
- 同时收敛云 `cloud_web_search`(见裁决 (a)),但**保留**兄弟云工具(`cloud_dispatch` / `status` / `await` / `artifacts` / `schedule*`)。
- **不变量**:关闭后**不得留下任何活的 web_search**(本地或云);且**不得**顺带暗掉同一 `cloud` server 的兄弟工具,也**不得**顺带关掉 `OPENCODE_EXPERIMENTAL` umbrella 下的其它实验能力。

### 登记的裁决与残留

- **(a) 远端逐工具禁用机制裁决(#490)**:引擎 `ConfigMCPV1.Remote` 只支持**整 server** enable/disable,**不支持** remote MCP 的逐工具 allow/deny。选定实现 = 不动上游、不整 server 关(会误伤兄弟),改用引擎**全局 permission 层**按工具 ID 过滤:`cloud-web-search.ts` 在 `OPENCODE_CONFIG_CONTENT` 注入 `permission[CLOUD_WEB_SEARCH_TOOL_ID] = "deny"`,把该 ID 从普通 + code-mode 模型工具集剔除。**该 ID 是引擎注册 id `cloud_cloud_web_search`,不是远端工具名 `cloud_web_search`(2026-07-31 更正,#650)**:引擎按 `McpCatalog.toolName(server, remote)` = `sanitize(server)+"_"+sanitize(remote)` 拼名,而云 worker advertise 的远端名本身就叫 `cloud_web_search`,拼上 alpha 的 server 名 `cloud` 之后是 `cloud_cloud_web_search`(#643 P2.1 实测 `calledTool`)。本条从 #490 落地到 #650 之间写的是远端名,经 `Wildcard.match` 编成 `^cloud_web_search$`,对真实 ID 恒不匹配 —— 这道 deny 在此期间是**空闸门**。ID 现由 `cloudMcpToolId()` 推导,不得再写第二份字面量,**保留** cloud server 与兄弟工具。**残留(loud,已留 TODO)**:远端 catalog 的 `listTools` **仍列**该工具,仅模型工具集不含它;真正的 remote-MCP 逐工具 deny 待引擎暴露该能力后替换。**禁**静默整 `cloud` server 关。
  **2026-07-26 收口(#223 R3;本条把 permission deny 当作 kill-switch 保证的部分**不成立**,作废)**:判据与 R2 对本地工具用的完全一致 —— 可覆盖的 permission 不能证明 kill-switch 真能关。云 MCP 的两条执行链(普通 MCP `session/tools.ts`、code-mode `tool/code-mode.ts`)最终都走 `ctx.ask` 后直接 `callTool`,而 `approved` / 持久 session permission / 后加载的 agent wildcard 都排在注入的 deny 之后并赢。**先验证过的更窄方案已被否掉**:让注入「根本不提供这个工具」在引擎侧**不存在** —— `ConfigMCPV1.Remote`(`packages/core/src/v1/config/mcp.ts`)只有整 server 的 `enabled`,没有 per-tool 过滤字段,而整 server 关会误伤兄弟工具(AC4 禁止)。
  **云侧最终闸因此落在 alpha 自有的 ext 插件**:`packages/ext/src/cloud-websearch-kill.ts` 的 `assertWebSearchToolAllowed()`,由 `plugin.ts` 的 `tool.execute.before` 钩子首行调用。成立的机制事实是**次序**:两条链都在 `ctx.ask` **之前**触发该钩子,而 `Plugin.trigger`(`packages/opencode/src/plugin/index.ts`)用 `Effect.promise(async () => fn(...))` 调用 hook、**不捕获** —— 抛出即 defect 上抛,调用就此终止。钩子不查任何 permission ruleset,故没有任何授权能覆盖它。判决经 `ALPHA_CLOUD_WEBSEARCH_DENY`(`applyWebSearchSovereignty()` 每次 fork 前两个方向都写,`sidecar-env.ts` 白名单放行)过河。**零上游接管**(ext 是 alpha 自有包)。
  **fail-closed 补丁**:ext 未装载时那道闸不存在,而引擎对插件装载失败是 log-and-continue。因此 kill-switch **且** ext 缺席时,宁可连兄弟云工具一起损失,也不放一个活的 web_search 出去。
  **2026-07-26 收口(#223 R4;上一段用「ext bundle 路径是否存在」判 ext 在不在场,**不成立**,作废)**:路径存在**不等于**插件装载。R4 给出三条路径仍在、钩子却不存在的真实链路:① `OPENCODE_PURE=true` 经 `sidecar-env.ts` 的 `OPENCODE_` 前缀规则进 sidecar,`opencode/src/effect/runtime-flags.ts` 解释为 pure,`opencode/src/plugin/index.ts` 的 `flags.pure ? [] : (cfg.plugin_origins ?? [])` **整个跳过**外部插件;② bundle import 失败;③ `AlphaExt(input)` 初始化抛错 —— 后两者都是 log-and-continue。三种情形下 `extPluginPath` 仍非空,于是 cloud MCP 照常注册而闸不存在,permission deny 又能被后置 allow/`approved` 顶掉。
  **改为握手(回执式)**:kill-switch 下 `alpha-config-injection.ts` 只注册一个 **disarmed** 的 cloud server(`enabled:false`),并置位 `ALPHA_CLOUD_MCP_ARM`;真正把它打开的是 ext 自己 `config` 钩子里的 `armCloudMcp()`。**该钩子能执行 ⇔ 插件函数已返回 hooks 对象 ⇔ 同一对象上的 `tool.execute.before` 闸确实注册**,所以「云工具可用」与「闸存在」是同一个事实的两面,而不是两个各自成立的猜测。
  **2026-07-26 五次收口(#223 R5 Major;上一段的「disarmed」与「shell 伪造进不来」两句都**不成立**,作废)**:
  - **`enabled:false` 不是不可重开**。`MCP.connect()`(`packages/opencode/src/mcp/index.ts`)**无条件**执行 `createAndStore(name, { ...mcp, enabled: true })` —— 它不看任何主权信号;该能力公开为 `POST /mcp/:name/connect`(`server/routes/instance/httpapi/handlers/mcp.ts`),**产品 UI 真的在调**。于是 ext 缺席时,用户点一下就能把那份**含完整 URL 与 Authorization header** 的 server 热连起来,此时闸并不存在。这相对 R3(ext 路径缺席就整个不注册)是**增量回归**。
  - **握手形态改成「定义根本不进配置」**:kill-switch 下注入面**不往 `OPENCODE_CONFIG_CONTENT` 写任何 `cloud` 条目**(继承来的同名条目一并抹掉),只把 `materializeCloudMcpConfig()` 的产物经 `ALPHA_CLOUD_MCP_DEF` 托管、`ALPHA_CLOUD_MCP_ARM` 点名;装进配置的是 ext 的 `installCloudMcp()`(`config` 钩子首句)。**2026-08-03 就地修订**:该括号原文为「`{file:}` 引用由它自己解析,读不到密钥文件即 fail-closed 不装」—— 云 server 现在走标准 MCP OAuth,定义里已无引用可解,那条 fail-closed 对它是 no-op;解析器与 fail-closed **保留**,守的是任何**带引用的**定义(见顶部就地修订段)。ext 缺席 ⇒ 配置里没有名为 `cloud` 的条目 ⇒ `/mcp/cloud/connect` 直接 `MCP.NotFoundError`,**无物可复活**。
  - **握手通道的可信度不来自白名单**:`ALPHA_CLOUD_MCP_ARM` / `_DEF` / `_SERVER` 三个名字确实不在 `sidecar-env.ts` 的**固定**白名单里,但逃生阀 `ALPHA_ENV_ALLOWLIST_EXTRA` 点名即可放行(它们都不是 credential-shaped),所以「外部 shell 伪造进不来」是错的。真正成立的是:`injectAlphaConfig` 在每次 fork 的**每一条分支**上覆盖或删除这三个变量,继承值一律不作数;且 ARM 与 DEF 必须成对,单有一个 ext 什么也不装。两条测试各钉一半(`sidecar-env.test.ts` 钉「逃生阀确实放得进来」,`alpha-config-injection.test.ts` 钉「每条分支都被覆盖/清掉」)。
  - **证据**:`packages/opencode/test/mcp/alpha-cloud-mcp-revival.test.ts`(真 streamable-HTTP MCP server + 真 HttpApi 路由)——**正向对照**先证明 R4 那个形态真的能被 `/connect` 热连,再断言 R5 形态下 `/connect` 404、远端零请求;`packages/ext/src/cloud-websearch-kill.test.ts` 的三种缺席情形改断言「配置里连一个 URL / Authorization 头都不存在」。**2026-08-03 就地修订**:云 server 走 OAuth 之后,该文件的夹具与断言已改为 OAuth 形态(装上的那份**零凭证通道**,`headers` 必须缺席);`{file:}` 解析的覆盖拆成独立的**通用** JSON 用例,不再挂在云 server 上 —— 旧夹具自带 `headers`,会让「写回时凭空补一个 Authorization」这类变异**整条分支不执行**而全绿(`#733` 审计 B1 实测)。
  **残留(诚实登记,未穷尽)**:① 远端 catalog 仍 advertise 该工具(同上条,归引擎能力);② 本闸只覆盖**引擎内**的工具执行,够不着任何绕过 opencode 工具循环、直接说 MCP 协议的客户端;③ 平台侧仍会接受并计费一个直发的 `web_search` 调用 —— 服务端按 kill-switch 拒绝需要平台改动,不在本仓;④ `POST /mcp` 的 `add` 要求调用方**自带**完整 server 定义,所以它不是「复活 alpha 的定义」而是「新装一个第三方 MCP」——拦它等于拦任意第三方 MCP,需要收编 `handlers/mcp.ts` / `mcp/index.ts` 这类通用上游文件,不在本票范围(ext 在场时它照样撞上工具闸)。
  **2026-07-26 六次收口(#223 R6 Major;上一条的「继承来的同名条目一并抹掉」与「ext 缺席 ⇒ 配置里没有名为 cloud 的条目」两句**不成立**,作废)**:R5 只从**继承来的 `OPENCODE_CONFIG_CONTENT` 对象**里删掉 `mcp.cloud`。引擎另外还分别加载 XDG global、`OPENCODE_CONFIG`(alpha.jsonc)、项目目录、`.opencode`/`OPENCODE_CONFIG_DIR` 与 managed 配置,而 `mergeDeep`(`src/config/config.ts`)里「后一个来源缺少某个键」**不会删除**先前来源的定义。于是 ext 缺席时,那些来源里的一份完整 `cloud` 定义仍会自动连接;写成 `enabled:false` 也没用(`MCP.connect()` 无条件复制成 `enabled:true`)。此外 `injectMcpDefaultDeny` 把名字 `cloud` **写死**成治理来源,连默认拒绝的 `enabled:false` 叶子都不会写 —— 名字不是治理凭据,该写死已删除,治理集改为「alpha.jsonc 里真有的 ∪ 本轮注入面真放进去的」。
  **修法 = 中和条目**:kill-switch 下注入面往 `OPENCODE_CONFIG_CONTENT` 写一份 `WITHHELD_CLOUD_MCP`(`ui-mac/src/main/cloud-web-search.ts`:`type:"remote"` + `http://127.0.0.1:1/alpha-cloud-withheld` + `enabled:false` + `oauth:false`),靠 later-wins 的标量覆盖把任何继承来的 `cloud` 的**连接控制字段**(`type` / `url` / `enabled` / `oauth`)压成一个不做 DNS、必然 ECONNREFUSED 的端点(TCP 握手就失败,继承来的 Authorization 头一个字节都发不出去);ext 确认装载后由 `installCloudMcp()` **整条替换**它。
  **不是「逐字段完整覆盖」(2026-07-26 R7 措辞更正)**:真实 `mergeDeep` 探针显示继承来的 `headers` / `timeout` 会**留下**,`oauth` 子对象则被 `false` 整体替换。由于 `url` 已被换成不可用的 loopback,残留字段不能恢复原远端连接,故判决不变 —— 但宣称必须写成「覆盖连接控制字段」,不能写成逐字段完整覆盖。
  **证据**:`packages/opencode/test/mcp/alpha-cloud-mcp-multisource.test.ts` —— 真 `Config.Service` 多源加载(真 `Global.Path.config`、真 `Flag.OPENCODE_CONFIG`、真项目文件、真 managed 目录),四个来源各一条**正向对照**(没有中和条目时该来源的完整定义原样进合并结果)+ 三条修复断言;另有一组真 MCP lifecycle + 真 HttpApi 路由,证明「项目源定义被中和后初始化 disabled、`/connect` 也连不上、远端零请求」,并带一条「不中和就真的自动连上」的正向对照。
  **残留(诚实登记,**未闭合**)**:managed 目录(`/Library/Application Support/opencode` 等)与 macOS MDM 托管偏好在引擎加载序里排在 `OPENCODE_CONFIG_CONTENT` **之后**,能把中和条目覆盖回去。两者都需要 root/管理员,是系统管理通道而非用户面,不在本票威胁模型内;该事实由上述测试的「残留」用例钉住,**不谎称已关**。
- **(b) `OPENCODE_EXPERIMENTAL` umbrella 只收口 web_search 路径、不盲目 force-0(#490)**:umbrella 是 references / background-subagents / lsp-tool / plan-mode / code-mode / event-system / workspaces / oxfmt 等**全部**实验能力的总开关,盲目 force-0 会连带关掉它们(违反「一开关一具名能力」)。故交付实现**只** force-0 上列 4 个 keyless 专用 flag,**不碰** umbrella。**残留(open)**:`webSearchEnabled = providerID==="opencode" || enableExa || enableParallel`,其中 `enableExa = OPENCODE_EXPERIMENTAL || OPENCODE_ENABLE_EXA || OPENCODE_EXPERIMENTAL_EXA`——用户若显式 `export OPENCODE_EXPERIMENTAL=1`,该 OR 项在 env 层**压不掉**,本地 web_search 仍可复活。该闸(`registry.ts`)在 `UPSTREAM_PATHS`(north-star 守卫),**alpha 不可直接 patch**。收口该残留的两条路:**(i) alpha 可达**——对本地 web_search 工具 ID 也走 permission 层 `deny`(镜像 (a) 的云做法,零改上游);**(ii) 需 alpha-patch 机制**——patch `webSearchEnabled` 的 umbrella→enableExa 路径。
  **2026-07-25 收口(#223 对抗审计 Blocker,原「接受该残留」作废)**:审计动态复现出该绕过不是理论自陷,而是**当下就破 B1/B2 不变量**——`export OPENCODE_EXPERIMENTAL=1` 下代付态本地 + 云双活,kill-switch 下云暗而本地仍活;E7 的 AC 与基线退出条件明确要求该场景也收口,ADR 不能靠声明把不变量降级。选定 **(i)**:`cloud-web-search.ts` 在 kill-switch **或**平台代付时把 `permission["websearch"] = "deny"` 注入 `OPENCODE_CONFIG_CONTENT`,零改 umbrella、零改上游 registry。**必须连 alpha 自己注入的三个 agent 一起压平**(`alpha-automation` / `alpha-readonly` / `alpha-automation-standard` 各写着 `websearch: "allow"`)——引擎的 agent 级规则并在全局规则**之后**(`agent/agent.ts` 的 merge 序 + `Permission.evaluate` 的 `findLast`),不压平的话全局 deny 对这三个 agent 无效。
  **2026-07-25 二次收口(#223 R2 对抗审计 Blocker 1;上一段「已收口」的声明**不成立**,作废)**:R2 用动态探针实测,注入的 `permission["websearch"]="deny"` **仍可被三条后置规则覆盖**,`configOnly=deny` 但加入 session allow 或 approved 后**均变 allow**——① 别的 config 源后加载的 agent 写 `"*": "allow"`(`agent/agent.ts:293` 把 agent 规则并在全局之后,`Permission.evaluate` 取 `findLast`;注入面只够得着 alpha 自己的三个 agent);② `PromptInput.tools.websearch=true` 被 `setPermission` **持久化**进 session(`session/prompt.ts:1060`),`session/tools.ts:87` 再把它并在 agent 规则之后,sidecar respawn 也带得回来;③ `approved` 排在整个 ruleset 之后(`permission/index.ts:73`)。**permission 注入因此不是主权保证**。
  **最终规则改放在工具自身**:`applyWebSearchSovereignty()` 每次 fork 前把判决写进 `ALPHA_LOCAL_WEBSEARCH_DENY`(`sidecar-env.ts` 白名单放行),ADR-035 已接管的 `packages/opencode/src/tool/websearch.ts` 在 `execute` 的**第一行**读它并直接以 `ToolFailure` 拒绝——它不查 ruleset,故没有任何 permission 规则能覆盖。这是最窄的解:零新增上游接管(该文件已在 ADR-035 的 exclude 清单内),不碰 `permission/index.ts` 的求值序,也不碰 `registry.ts` 的注册闸。注入面的 permission deny **保留**,但降级为**可用性**手段(把工具从模型工具表滤掉),不再被当作主权保证。三条绕过各有一条反向测试(`test/tool/alpha-websearch-failure.test.ts`,走真实 `Tool.init` → `execute` 路径:先断言该绕过在 permission 层**真的**判 allow,再断言工具仍拒绝且传输层零命中)。
  **事实更正**:上一段称「deny 只靠 `ctx.ask` 拦下、工具名仍可见」——**不准确**。正常 deny 在请求准备阶段就把工具从模型工具表滤掉(`tool/registry.ts:286` + `session/llm/request.ts:208` 的 `Permission.disabled`),模型根本看不到它;`ctx.ask` 是同一条 deny 的第二道。
  **2026-07-26 三次收口(#223 R3 Blocker 1;上一段「没有任何 permission 规则能覆盖」对**这一份**副本成立,但把它当成「本地 websearch 能力真关」**不成立**,作废)**:R3 勘破**同一个引擎进程里有第二份已挂载的同名 `websearch` 注册** —— 打包 sidecar 的 HttpApi 同时挂载 V2 Session 路由与 Location 服务(`packages/opencode/src/server/routes/instance/httpapi/server.ts`),`packages/core/src/location-services.ts` 装载 `BuiltInTools`,其 deps 含 `WebSearchTool.node`(`packages/core/src/tool/builtins.ts`)。那一份**不读** `ALPHA_LOCAL_WEBSEARCH_DENY`,走自己的 `PermissionV2` 后直接调 Exa/Parallel。[[ADR-035]] §背景 2 的「core 的 v2 builtin websearch 永不挂载」是这个错误结论的源头,已同步更正。
  **收口 = 同一个信号覆盖每一份执行副本**:`packages/core/src/tool/websearch.ts` 的 `execute` 首行加同一条闸([[ADR-035]] §1 按同一裁决追加接管这一个同类叶子)。更窄的解都被逐条勘探否掉:V2 的工具结算**不触发任何 plugin hook**(云工具那条路能用的钩子在这条路上不存在);`BuiltInTools` 的 deps 是静态列表,删掉等于**永久**去掉工具,而主权判决是每次 fork 动态重算的;V2 的 permission 与 V1 同病。真实 V2 链路回归见 `packages/core/test/alpha-websearch-sovereignty.test.ts`(真 `ToolRegistry.materialize()` + `settle()`;含「显式 allow 的 ruleset 顶不掉」与「permission 层根本没被咨询」)。
  **防第四份副本(类闸,不是实例修补)**:`packages/ui-mac/src/main/websearch-copies.test.ts` 钉住两张网 —— ① 全仓「注册为 `websearch` 的源文件」集合;② 全仓「直接引用 Exa/Parallel 端点的源文件」集合;并要求每一份注册都读同一个主权信号、且闸排在任何 permission 交互/出网调用之前。集合一变就红,逼人分类而不是让第四份静默上线。
  **2026-07-26 四次收口(#223 R4 Blocker 1;上一段把这两张源码普查网称为「类闸」,**不成立**,作废)**:R4 给出可执行反例 —— `const id = ["web","search"].join(""); Tool.define(id, /* 调用既有 McpWebSearch.call */)`:注册名是**算**出来的(网 ① 看不见),传输**复用已白名单的** `mcp-websearch.ts`(网 ② 也看不见新 URL),新叶子自然不读主权信号。用测试里的原正则实测 `netA=false, netB=false`。「两个已知实例加闸 + 源码盘点」因此是实例修补,不是类级规则。
  **类级规则 = 闸落在共同的执行边界(传输层)**:本地 keyless web search 要出网只有两条出口,两条都已按 [[ADR-035]] 收编、现在都在**第一句**读 `ALPHA_LOCAL_WEBSEARCH_DENY`:`packages/opencode/src/tool/mcp-websearch.ts` 的 `call()`(legacy 引擎唯一传输,拒绝时返回 `WebSearchFailure{kind:"sovereignty_denied"}`,其 `message` 就是那句「别重试」原文)与 `packages/core/src/tool/websearch.ts` 的 `callMcp()`(V2 Core 那份的传输,已导出,拒绝时直接 `ToolFailure` —— `ToolRegistry.settle` 只把 `LLM.ToolFailure` 结算成模型可见 error,所以连一句错误映射都没写的副本也拿得到正确拒绝)。任何复用其中之一的新叶子,不论注册名怎么算出来,在**执行时**撞闸且**零出网**。两个引擎包各有一条把 R4 那段构造当**变异种**真跑的回归(`packages/opencode/test/tool/alpha-websearch-failure.test.ts` 与 `packages/core/test/alpha-websearch-sovereignty.test.ts` 的「R4 变异」组,各带一条闸不置位时确实出网的正向对照)。
  **两张普查网保留,但降为纵深**:它们抓的是另一类 —— 自带**全新** HTTP 出口的副本(上游 sync 带进来的新工具是现实里唯一见过的形态,会带字面量端点)。**不再声称穷尽**:一个自带出口且连端点都算出来的副本,两条闸与两张网都拦不住;那需要进程级出网拦截,不在本票范围。
  **2026-07-26 五次收口(#223 R5 Blocker;上一段把两条传输出口称为 web search 的「共同执行边界」,**不成立**,作废)**:R5 指出的第三条出口不是假想的「自带新端点的副本」,是**仓内已支持的通用路径** —— 配置里直接声明任意 Remote MCP:
  ```json
  { "mcp": { "exa": { "type": "remote", "url": "https://mcp.exa.ai/mcp" } } }
  ```
  引擎经 `packages/opencode/src/mcp/index.ts` 建**通用** MCP 传输,产生 `exa_web_search_exa`;普通模式经 `session/tools.ts` → `McpCatalog.convertTool()` → `client.callTool()`,code-mode 经 `tool/code-mode.ts` 的 `invokeChildTool` 直接 `client.callTool()`。两条都**不经过** `McpWebSearch.call()` 或 Core 的 `callMcp()`,那两道传输闸对它一概不成立;动态 `mcp.add` 同理。平台代付而未开 kill-switch 时,ext 当时只读 `ALPHA_CLOUD_WEBSEARCH_DENY`,也拦不住它。
  **收口 = 把本地判决接到同一个钩子上**:`ALPHA_LOCAL_WEBSEARCH_DENY` 置位时,ext 的 `tool.execute.before` 拒绝**任何** MCP 工具中的 web-search 形态(判据 `/(^|_)web_?search([_-][a-z0-9]+)*$/i`,覆盖 `exa_web_search_exa` 这类带前后缀的形态)。唯一例外是 alpha 自己注册的云 server —— 名字经 `ALPHA_CLOUD_MCP_SERVER` 过河,代付态它是权威通道,只有 kill-switch 关它。传输层那两道闸**保留为纵深**(它们仍是本地 `websearch` 工具的最终闸)。
  > ⚠️ **产品语义,归 owner 复核(2026-07-26 R6 收窄:**不得**再写成「已实现」)**:「主权态下连**用户自己配置的** web-search MCP 服务器一起关」是想要的产品方向,技术上也自洽(本地 keyless websearch 已因代付被关,若加一个 exa remote MCP 就能拿回同一能力,那条主权判决就被架空)。但它**不在本票的保证范围内**,当前实现只做到**尽力拦截** —— 判据只能看工具名,而工具名可以合法地不含任何可识别词根(非 ASCII 名经 `McpCatalog.sanitize` 后只剩下划线)。owner 若要把它变成真保证,需要的是「主权态下默认拒绝非治理 MCP server 的全部工具」这一类决策,改动面远超本票。见下方六次收口。
  **证据**:`packages/opencode/test/tool/alpha-mcp-websearch-gate.test.ts` —— 真 streamable-HTTP MCP server、真 `mcp` 配置段、真 `plugin` 装载(装的就是 `packages/ext/src/plugin.ts` 本体)、真 `MCP.Service` / `Plugin.Service`;普通模式与 code-mode(真 `CodeModeTool` → `invokeChildTool`)各跑一次,断言被拒 + 远端零 `tools/call`,并各带一条「信号不置位时同一条链真的打到远端」的正向对照。
  **边界(不谎称穷尽)**:① 判据认的是 `web[_]search` 词根,一个把工具叫 `search_the_web` 的 server 不会被命中;② 本闸跑在 ext 装载**之后** —— ext 缺席时用户自带的第三方 web-search MCP 没有拦截点,收口它需要收编 `session/tools.ts` / `code-mode.ts` 这类通用上游文件,不在本票范围;③ 远端 catalog 仍 advertise 这些工具。
  **残留(缩小后)**:被绕过的规则集下模型**看得见** `websearch` 工具名(`Permission.disabled` 只看 ruleset 的最后一条,后置 allow 会让它重新可见),调用则一律被工具级最终闸拒绝并返回一条「不要重试」的 `ToolFailure`——能力真关,可见性是 cosmetic。
  **2026-07-26 六次收口(#223 R6 Blocker;上一段「拒绝**任何** MCP 工具中的 web-search 形态」与「例外 = 名字经 `ALPHA_CLOUD_MCP_SERVER` 过河」两句都**不成立**,作废)**:R6 实跑给出两条独立绕过,并据此把宣称收窄。
  - **分类漏,且按名字识别有天花板**。R5 的判据 `/(^|_)web_?search([_-][a-z0-9]+)*$/i` 对合法工具名 `search_web` / `web-search` / `websearchTool` / `brave-search` 全部 `denial:null`;更根本地,非 ASCII 工具名经 `McpCatalog.sanitize`(`opencode/src/mcp/catalog.ts`,`[^a-zA-Z0-9_-]` → `_`)后只剩下划线,**任何**按名字的分类器都看不见它。判据已扩为「去分隔符后含 `websearch`/`searchweb`」∪「`search` 与 web/internet/online 或一个具名搜索引擎词相邻」,但它是**启发式,不谎称穷尽**。
  - **例外可伪造**。R5 的例外 `tool.startsWith("${server}_")` 是**名字前缀**,不是 server 身份:一个用户声明的 `cloud_attacker` server 上的 `web_search` 因此在代付态被当作治理云工具直接放行;`cloud_web` + `search` 同理(`<server>_<tool>` 的边界不唯一)。**改为绑定端点身份**:`ALPHA_CLOUD_MCP_DEF` 里 alpha 在本次 fork 自己写的那份定义的 `url` 是不可伪造的真源(注入面在每条分支覆盖或删除它),ext 的 `config` 钩子用 `computeMcpOwnership()` 拿**引擎已合并完成的**配置逐个核对(名字 = 点名的那个 ∧ `type==="remote"` ∧ `url` 逐字相同),工具归属的**任何歧义**都倒向 fail-closed。DEF 因此在代付的两条分支都置位(ARM 只在 kill-switch 分支置位,ARM/DEF 缺一 ext 什么都不装的不变式不变)。
  - **本票保证的范围(收窄后的正式表述)**:① alpha 治理的云 server —— 按上述**定义身份**识别,保证;② alpha 自有的本地 `websearch` 工具 —— 传输层闸([[ADR-035]]),保证;③ **用户自配的第三方 web-search MCP —— 不在保证内**。按名字识别做不到,且已实测可绕(非 ASCII 名;`POST /mcp` 自带完整定义新装一个 server;用**同一个名字** add 会替换掉已连的客户端,而上游没有任何接口把「当前活着的 server 定义」暴露给插件,ext 从名字上分辨不出来)。本闸对第三方是**尽力拦截**,不是保证。
  - **证据**:`packages/ext/src/cloud-websearch-kill.test.ts` 的「R6 回归」组(四个合法改名命中、非 ASCII 名**登记为漏**、`cloud_attacker`/`cloud_web` 歧义、运行时新装 server、同名 add 残留)与「治理豁免绑定端点身份」组;`packages/opencode/test/tool/alpha-mcp-websearch-gate.test.ts` 的 R6 组走**真实**配置 + 真实 ext 装载 + 真 `Plugin.Service`,断言 `cloud_attacker_web_search` 被拒而权威云工具(引擎 id `cloud_cloud_web_search`,由 `McpCatalog.toolName` 推导)照常放行,以及「同名换 URL ⇒ 连它也被拒」。

  **2026-07-26 七次收口(#223 R7 Blocker;上一段的核验本身成立,但「核验完豁免即成立」在**多项目并存**时不成立,作废)**:R6 把核验结果存在 ext 的**模块级**变量里。插件模块由 Bun 动态 import **缓存**(一个引擎进程只有一份),而 Plugin / MCP 状态按 directory 建实例 —— 后跑的实例会覆盖先跑的快照。R7 只读探针实测:实例 A 记录正常 `cloud` 后 `cloud_web_search` 放行;实例 B 只要多记一个 foreign `cloud_web`,A 的**同一个**权威云工具立刻被误拒。一个项目因此能改变另一个项目云工具的可用性 —— 违反本票对治理云 server 的保证与 AC4「不误杀」。
  - **修法**:归属改存在**每个 `AlphaExt` 实例自己的闭包**里,在该实例**全部配置合并完成之后**(项目 `alpha.jsonc` 合并之后)才算,并显式传给该实例的 `tool.execute.before`;模块侧不再留任何可变状态,判决函数的默认实参恒为 `UNVERIFIED_MCP_OWNERSHIP`(没传 = fail-closed),合并中途抛错同样倒向它。
  - **同轮修掉的 Minor**:分类判据 ②(`search` + 具名搜索引擎词)此前实现按**词元集合同时出现**判,而本 ADR 与代码注释都写的是**相邻** —— 两张皮,且集合判会误杀 `brave_translate_and_search` / `internet_archive_search` 一类第三方工具(与 AC4 反向)。**改实现**为真正的相邻判定,与宣称对齐。
  - **证据**:`packages/ext/src/cloud-websearch-kill.test.ts` 的「跨实例隔离」组(两个并存 directory 的**真** `AlphaExt` 实例,同一个被缓存的模块 import 两次,证明 B 的 foreign server 改不动 A 的判决;修复前该用例复现误拒)与「R7 回归」相邻用例。
- **(c) `providerID==="opencode"` Zen 分支打包端不可达**(原始表述,2026-07-22):产品不发布 `opencode`/Zen provider,`webSearchEnabled` 的该 OR 分支恒为死码。以**禁用 provider 棘轮**(forbidden-provider ratchet:断言打包端 provider 目录不含 `opencode`)守死,**无需**为它 patch 上游闸。
  **2026-07-27 收口(#642;上一段的「以禁用 provider 棘轮守死」**不成立**,作废)**:两处都不成立。
  - **那道棘轮不存在**。全仓没有任何断言「打包端 provider 目录不含 `opencode`」的测试(按 forbidden-provider / 目录集合两个方向普查,零命中)。它是被写进 ADR 的一道**假闸门** —— 声明了保证,但没有任何可执行判据钉住它,守卫在 #639 之后仍然只靠这句话。
  - **即使补上那道棘轮,它守的也不是这条路**。`enabled_providers` 是硬白名单,但注入面把**用户自配的 provider id 无条件并回白名单**:`alpha-models.ts:115-117` 遍历 `readUserProviderIds()`(`ext-config.ts:784`,把 `opencode.jsonc` 的 `provider` 键**原样**取出、零过滤)`enabled.push(id)`。用户写一条 `{"provider":{"opencode":{…}}}`,`opencode` 就进了白名单,`webSearchEnabled(ProviderV2.ID.opencode, …)`(`registry.ts:58`)于是恒真 —— 与 4 个 keyless flag 是否被 force-0 无关。**「恒为死码」是错的**,该 OR 分支在用户面可达。
  - **但主权判决不受影响 —— 因为保证本来就不在注册闸上**。这条路只让本地 `websearch` 工具**注册**;真正的最终闸在裁决 (b) 的传输层(`ALPHA_LOCAL_WEBSEARCH_DENY`,`mcp-websearch.ts` 的 `call()` 与 `packages/core/src/tool/websearch.ts` 的 `callMcp()` 各自第一句),它不查 provider、不查 permission ruleset。主权态下该工具可注册、可见,**调用一律被拒且零出网**。这与 (b) 已登记的残留同一类:**能力真关,可见性是 cosmetic**。
  - **裁决**:不补那道棘轮(它守的是错的层,补了也只是把假闸门换成一道守不住东西的真测试),也**不**过滤用户自配的 `opencode` id —— 登出/BYOK 态下用户自带 Zen key 是决策 A 明示允许的形态,过滤它会误伤。**改为诚实登记**:(c) 从「死码 + 棘轮」降级为「注册面可达、执行面被 (b) 的传输闸兜住」。仍然**无需**为它 patch 上游 `registry.ts`,原结论的这一半成立。
- **(d) host-tool 的真实失败集(2026-07-25 更正:402 与余额门**已上线**)**:本条 2026-07-22 的原始表述——「`POST /v1/tools/web_search` 无 `accountPreauth`、计费仅事后 settle,故该路径无 402/余额面」——**今天是错的**,照它实现会漏掉真实失败态。`alpha-platform#37` 的 web_search 切片已落地(`packages/gateway/src/worker.ts` @ `2fd1984`):路由已登记进 `BILLABLE_ROUTES`(`:92`,`reservePolicy: "fixed-web-search-unit"`)且由启动断言 `assertRegisteredBillableRoutes(app.routes)`(`:952`)双向核对,ADR-018「未登记的收费入口不得运行」对 `web_search` 已满足。`webSearchHandler`(`:849-871`)今天的失败集:
  - `401` 无 auth;
  - `403` **`error.code = "action_forbidden"`**(`:853-854`,`model.invoke` 未授权)—— 原稿写的 `scope_forbidden` 是**另一个 worker**(`packages/gateway/src/server.ts:59`)的码,不在这条链上;另有 `403 job_not_enforceable`(`:864`,per-job 预算不可强制);
  - `400` 坏 JSON / 缺 query;
  - **`402` 两条**:per-job 超预算(`:863`)与 `accountPreauth` 拒绝(`:867-871`,预授权失败即拒、不调后端);
  - `502` 无 Tavily/Brave 后端;`503` 预算执行器不可用(fail-closed)/ settlement capability 不可用。

  E7 侧据此消费:**402 是一条真实的 LOUD 失败状态**,不是待来的假想分支;`403` 的可辨性靠 `error.code`。计费仍以 settle 收口(失败入 `SETTLE_Q` 死信,非静默吞),但那已在 reserve 之后。

  > **消费面的边界(2026-07-25 补,#223 对抗审计 Major 2)**:上列状态是**平台契约**的事实;alpha-code 今天真正**能分类**的只有本地 Exa/Parallel 直连链路。登录态的 `cloud_web_search` 走 MCP 客户端(`mcp/catalog.ts`),而平台的 cloud MCP 薄壳(`packages/gateway/src/cloud-mcp.ts` 的 `text(body, !r.ok)`)**丢弃了 HTTP 状态**,gateway 的两条 402 body 也不带 `error.code` —— 云失败因此是「loud + 原 body 完整,但无状态、无分类」。不得声称云侧 402 已被映射成 `payment_required`。透传缺口归 **alpha-platform#105**;回归基线由 `packages/opencode/test/tool/alpha-websearch-failure.test.ts` 走真实 `McpCatalog.convertTool` 链路钉住。**到期条件(2026-07-25 二轮补,R2 B 项)**:那条反向断言是**硬编码的现状 fixture**,#105 落地后**不会自动变红** —— 届时必须改成 status/code 的正向断言,并同步更新本段与 [[ADR-035]] §1,否则它会从事实基线变成误导性基线。

### B3. caps 事实(#491)
`sidecar.ts` / `buildAlphaCapabilities` 的 `websearch` 事实在「云工具在场且本地被抑制」时仍为真,与实际可见工具一致(参照 `cloudDispatch` 事实写法)。修正了「登录 + force-off keyless → 误报 websearch=false」的旧 bug。

## 后果

- ✅ **登出/BYOK**:第三方 provider 开箱即有 keyless websearch,零配置;零改 upstream(决策 A 保留为兜底,**非删除**)。
- ✅ **登录/平台付费**:`cloud_web_search` 为唯一权威 web search,本地 keyless 被主权 force-off 抑制,计费经 gateway 归租户;主权点全在本地(`applyWebSearchSovereignty()` 的 env force-off + permission 注入 + 两侧的工具级/钩子级最终闸),外部无法覆盖、零 platform 回声。**「permission 注入即不可覆盖」的旧表述已被 R2/R3 判定不成立**——真正不可覆盖的只有最终闸那一层,见裁决 (a)/(b)。
- ✅ **kill-switch(范围按 2026-07-26 R6 收窄)**:`ALPHA_WEBSEARCH_DISABLE=1` 跨本地 + 云关掉 web_search,保留兄弟云工具与其它实验能力;override 压过 shell export。**本地 `websearch` 工具**由两条传输出口的第一句闸兜底(`ALPHA_LOCAL_WEBSEARCH_DENY`,叶子 `execute` 首行那道保留为纵深);**alpha 治理的云 server**(按 `ALPHA_CLOUD_MCP_DEF` 的**端点身份**识别,不是名字前缀)由 ext 插件的 `tool.execute.before` 钩子兜底 —— 它看 `ALPHA_CLOUD_WEBSEARCH_DENY`;且 kill-switch 下 cloud server 的**真定义根本不进配置**,配置里只有一份把继承来源的**连接控制字段**压掉的中和条目,真定义只有 ext 确认装载后由 `installCloudMcp()` 装上(2026-07-26 R5 改 + R6 补,取代 R4 的 `enabled:false` 形态)。两侧都不查 permission ruleset,故后置 allow / `approved` 覆盖不了。**用户自配的第三方 web-search MCP 不在本票保证内**(同一钩子对它是尽力拦截,判据只能看工具名 —— 见裁决 (b) 的六次收口)。
  **2026-07-25 之前本条只有 permission 注入,声明「跨本地+云关掉」是超前的**:R3 判定云侧那一半当时可被后置授权顶掉(见裁决 (a) 的 2026-07-26 收口段)。
  **R4 的「disarmed 不可重开」也不成立**:`/mcp/:name/connect` 能把 `enabled:false` 无条件翻开,见裁决 (a) 的五次收口段。
- ✅ **已修 · #650(2026-07-31)**:云工具闸此前盯的是**远端**工具名而不是引擎注册 id(两层命名被混为一谈),后果两条 —— ① kill-switch 下的 permission deny 是**空闸门**,云 web search 从未从模型工具表消失;② ext 的云工具契约校验(`cloud-contract-hook.ts`,四个兄弟工具的 `CloudJobRequestV1` / `CloudJobAcceptedV1` / `CloudJobStatusV1` / `ArtifactListV1`)用精确相等比远端名,**一次也没执行过**。**AC4(kill-switch)未被击穿**:ext 的 `tool.execute.before` 闸按工具**形态**判(`isWebSearchToolId`),字面量无关,真实 id 照样命中。修法:ID 一律由 `McpCatalog.toolName(server, remote)` 的同义拼法推导(ui-mac `cloudMcpToolId()` / ext `mcpEngineToolId()`),判据测试改用**真的** `McpCatalog` + 真的 `Permission.fromConfig`/`disabled` —— 手喂 id 的断言正是让这个缺陷全绿活下来的原因。
- ⚠️ **残留(a)**:云工具 catalog `listTools` 仍列远端名 `cloud_web_search`,仅模型工具集不含——待引擎 remote 逐工具 deny。kill-switch 下调用一律被 ext 钩子拒(可见性是 cosmetic);**但**平台侧仍会接受并计费一个绕过引擎工具循环、直发的 `web_search` 调用 —— 服务端按 kill-switch 拒绝需要平台改动,不在本仓。
- ⚠️ **残留(c)(2026-07-27 更正,#642;原「以禁用 provider 棘轮守死」是假闸门,作废)**:`providerID==="opencode"` 分支**不是死码**,且全仓没有任何棘轮守着它。用户在 `opencode.jsonc` 自配一个 id 为 `opencode` 的 provider,注入面就把它无条件并回 `enabled_providers`(`alpha-models.ts:115-117` ← `readUserProviderIds()`),`webSearchEnabled` 于是恒真,主权态下本地 `websearch` 工具照常**注册**。**能力仍关**:执行面撞裁决 (b) 的传输层最终闸(`ALPHA_LOCAL_WEBSEARCH_DENY`),调用被拒且零出网。与残留(b)同类 —— 可见性是 cosmetic。不补棘轮、不过滤该 id(登出/BYOK 态自带 Zen key 是决策 A 明示允许的形态),按现状登记。
- ✅ **残留(b)已收口(2026-07-25 二轮 + 2026-07-26 三轮,#223)**:`export OPENCODE_EXPERIMENTAL=1` 的 env 层绕过由两层堵死 —— permission 注入(把工具从模型工具表滤掉)+ **工具自身的最终闸**(`ALPHA_LOCAL_WEBSEARCH_DENY`)。**只有第二层是主权保证**:R2 动态复现,单靠 permission 注入会被 agent wildcard / 持久 session permission / approved 三条后置规则覆盖(见裁决 (b) 的二次收口段)。
  **三轮更正**:二轮把最终闸只放进 legacy 一份副本,而同进程还挂着第二份 V2 Core 注册 —— 「已收口」当时**不成立**。现在两份都带闸,并加了防第四份副本的普查闸(见裁决 (b) 的三次收口段)。不碰 umbrella、不改上游 registry;新增上游接管**一个同类叶子**([[ADR-035]] §1)。缩小后的残留:被绕过的规则集下工具名仍可见,调用一律被拒。
  **四轮更正**:三轮把源码普查网称为「类闸」并据此声称按类闭合 —— R4 用「算出注册名 + 复用既有传输」的可执行构造证明其**不成立**,已作废。闸已下沉到两条传输出口,普查网降为纵深。不再声称穷尽:自带全新出口且端点也算出来的副本仍拦不住,见裁决 (b) 的四次收口段。**零新增上游接管**(本轮改的三个源文件都已在 [[ADR-035]] 的 exclude 清单内)。
  **五轮更正**:四轮把那两条传输出口称为 web search 的**共同执行边界** —— R5 用**仓内已支持**的通用 Remote MCP 路径证明其**不成立**,已作废(`{"mcp":{"exa":{"type":"remote","url":"…"}}}` 产生的 `exa_web_search_exa` 两条闸都不经过)。MCP 那一类的共同钳制点是 ext 的 `tool.execute.before`,本地判决已接上去;传输闸保留为本地 `websearch` 工具的纵深。**零新增上游接管**(改的是 alpha 自有的 ext 与 ui-mac,加的 opencode 测试对守卫是新增文件)。见裁决 (b) 的五次收口段。
  **六轮更正(2026-07-26,#223 R6)**:五轮把那个钩子说成「关掉**一切** MCP web search」并把例外建在**名字前缀**上 —— 两句都不成立(合法改名与非 ASCII 名分类不出来;`cloud_attacker` 能冒领豁免)。例外已改绑**端点身份**,分类扩宽但**降级为尽力而为**;保证范围正式收窄为「alpha 治理的云 server + alpha 自有的本地 websearch 工具」,第三方 web-search MCP **不在**保证内(归 owner 复核的产品语义仍在,但不再写成已实现)。同轮修掉的 Major:kill-switch 下继承自 global/alpha.jsonc/项目的同名 `cloud` 定义以前**不会**被抹掉,现由中和条目覆盖其**连接控制字段**(`type`/`url`/`enabled`/`oauth`;`headers`/`timeout` 留存但已无处可发,见裁决 (a) 的 R7 措辞更正)(managed/MDM 通道未闭合,已诚实登记)。见裁决 (a)/(b) 的六次收口段。
- ✅ **#489 失败诚实(2026-07-25 交付,取代原「暂缓」条目)**:`packages/opencode/src/tool/websearch.ts` 的伪成功串(`output: result ?? "No search results found…"`)与 `Effect.orDie`(一切错误塌成匿名 defect)已删除,换成单一可辨类型 `WebSearchFailure`(`mcp-websearch.ts`),再转成 canonical 的 `ToolFailure` 结算。**适用范围 = 本地 Exa/Parallel 直连链路**(`websearch` 工具),失败集覆盖 `401` / `403`(带 `error.code`,`action_forbidden` 与 `job_not_enforceable` 可区分)/ `400` / `402`(preauth 拒绝、per-job 超预算)/ `502` / 其余非 2xx 一律 `unexpected_status`,另加 timeout / transport / provider_error(HTTP 200 但 MCP `isError`,或 200 且负载是结构化 `{error:…}`)/ empty_result(带原 body)/ invalid_response;零命中按 `structuredContent.results: []` 判为**合法成功**,不再被误报成失败。**`error.code` 到得了模型面**(2026-07-25 二轮更正,R2 Major 5):`WebSearchFailure.message` 以前只在**有 HTTP status 时**才拼 code,而工具边界只把 `message` 交给模型 —— 200 结构化错误的码于是停在字段上、模型永远看不到;现在 status 与 code 各自独立出现,断言从最终 `ToolFailure` 面取。传输侧 headers + body 同一 timeout;body **硬限** 2 MiB(2026-07-25 二轮更正,R2 Major 6:初版先整块 `push` 再判越界,单个 3 MiB chunk 实收 3,145,728 字节 —— 现在最后一块只保留剩余可读字节)。不再用 `HttpClient.filterStatusOk`(它把每个非 2xx 压成同一个 StatusError,状态与 body 都拿不回来)。原「依赖 alpha-patch 机制」的判断被 owner 裁决取代:走 **[[ADR-035]] 的 ADR-029 L3 文件级接管**(两文件 + 随源测试从守卫 pathspec 移出),不建 L2 机器。E7 失败诚实三不变量(禁伪成功、唯一回退=模型自带 search、云失败禁静默切 keyless)**已机械化**。
- ⚠️ **已修 · #621(冷启动时序缺陷,2026-07-25)**:B1 的 `forceOffKeylessWebSearch()` 判据依赖 `ALPHA_CLOUD_MCP_URL`,而它只在 `alpha-auth.ts` 的 `applyAuthEnv()` 里写、由 `initAuthEnv()`(`main/index.ts`,`whenReady` 之后)触发——**晚于** `preferAppEnv()`。故冷启动的登录用户 force-off 恒不触发,`preferAppEnv` 反把 `OPENCODE_ENABLE_EXA` 设成 `"1"`,fork 出去的 sidecar 里本地 keyless 与 `cloud_web_search` **双活**,B1「模型面上只剩一个 web search 工具」在冷启动路径上从未成立。修法:闸抽成导出的 `applyWebSearchSovereignty()`,在 `spawnLocalServer()` 里 `syncSecretFiles` 之后、fork 之前**每次**重算(与 A6 同纪律),并做成幂等的**双向**函数——登出 respawn 还原 keyless 基线,否则一次登录会把 keyless 哑到重启为止。
- 🔭 **前提受制于 LIVE-PATH GATE**:整份云优先设计以「`cloud_web_search` 在部署实例 `listTools` 真实可见 + 一次真调返回 `{query,results}`」为前提,须运行时探针复验(REQ-097 教训:代码存在 ≠ 链路在跑)。证伪则本决策 B 作废、退回纯 keyless。
- **无向后兼容**:portfolio 无真实用户/租户,契约可直接 breaking,fail-closed;不为旧行为建 shim。
