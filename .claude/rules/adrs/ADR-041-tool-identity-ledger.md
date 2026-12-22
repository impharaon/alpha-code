---
id: ADR-041
title: 工具身份与显示快照收编 —— 来源端建账、权限使用 canonical identity、回放只读首次持久化证据
status: accepted
date: 2026-08-09
kind: adr
owners:
  - alpha-code
last_reviewed: 2026-12-03
review_after: 2027-08-09
related: [ADR-029, ADR-038, "alpha-code:#731", "alpha-code:#878", "alpha-code:#538"]
paths: [".claude/rules/adrs/ADR-041-tool-identity-ledger.md"]
active_clauses: {"tool-id":{"scope":"shared","rule":"维护工具身份与显示快照，权限判定使用规范身份。"}}
retired_clauses: {}
---

# 工具身份与显示快照收编

## 背景与裁决依据

`docs/design/2026-07-31-tool-identity-baseline.md` 已逐一勘破 V1/V2 的注册、权限、执行与
持久化咽喉；`docs/design/2026-08-08-req125-tool-card-provenance/design.md` 已冻结工具卡
显示快照。`alpha-code#731` 的 owner 裁决批准为这两份已接受合同收编必要的上游 L3 文件，
`alpha-code#878` 负责把该裁决落成。

现有运行时只有 provider technical id/alias。它不足以恢复来源：plugin hook 只交付扁平别名，
MCP 配置不含远端工具名，HTTP MCP 没有可离线枚举的 inventory；同名工具还可能来自 builtin、
plugin、MCP、host 或 V2。因而从 alias、标题、URL、图标或 annotation 反推来源，结构上既不完备
也不唯一。L0/L1/L2 接缝只能在信息丢失后猜测，不能承载 fail-closed 身份与不可变回放证据。

## 决策

1. 工具来源在注册端生成唯一结构 `ToolIdentity = { source, origin, name }`；canonical key 只由
   共享 schema 的百分号转义函数生成。禁止 alias reverse、legacy entries 回退与第二份身份 schema。
2. 每次聚合以 `ToolAliasLedger` 同时检查 alias、canonical identity 与大小写折叠后的 canonical
   identity。碰撞、缺字段、非法 canonical escape 或非规范 canonical 编码一律拒绝，不做 last-wins。
3. ability 与 identity 是两个独立权限轴；任一轴的最终规则是 `deny "*"` 都隐藏工具。E5 workflow
   preapproval 与 E6 直接子任务执行只使用 canonical identity，不再拿 technical id 代替来源身份。
4. 唯一持久化形状是 schema 包的 `ToolDisplaySnapshotV1`，挂在首个 `ToolPart` 写入上：
   `identity + technicalId + authority`。后续 rename/delete/rebind、catalog 不可用或 replay 均不得覆盖。
   历史记录允许缺席，并保持 unknown；不得 live lookup 或推断补写。
   alpha-code#1576 起快照多一个可选字段 `location`（`local` 或 `remote` + 主机名）：注册时由宿主写，
   内置 / host / 插件为 `local`，MCP 由生效条目的去秘密传输事实派生；缺席即显示「位置未知」，无回填。
5. `alpha-cloud` authority 只可由现有 verified binding graph 的精确 MCP 定义校验产生，并同时持久化
   `bindingId` 与 `sha256:` evidence digest。域名、标题、图标、annotation 或相似 URL 均只能得到
   `not-asserted`。alpha-code#1576：注入定义里值为 `{file:}` 引用的 header 只核对装载条目有同名字符串
   header、不比值（令牌是凭据不是来源）；其余字段与键集合仍逐字相等，evidence 仍是注入定义原文。
   **新增 authority kind `alpha-bundled`（alpha-code#1578，2026-10-30）**：按本 ADR 末条另开的 owner 裁决
   （原话「路一」，[裁决评论](https://github.com/impharaon/alpha-code/issues/1578#issuecomment-6517703864)；
   第一方扩展插件并入同一证明见[编排器评论](https://github.com/impharaon/alpha-code/issues/1578#issuecomment-6525371445)）。
   形状同 `alpha-cloud`（`bindingId` + `sha256:` evidence digest），只在两处、只在随包清单核验成立时铸：
   `authorityForMcp` 在 #1565 的 `declaredFirstPartyTools` 成立时（文档工具命令与随包模板逐 token 相等、
   `server.py` 摘要与清单一致）；插件装载端在装载器结构化 `source = "file"`、所装载模块的 sha256 等于 main 经
   `ALPHA_EXT_BUNDLED_MANIFEST` 指定的随包清单时，只给清单列出的自有工具（`packages/opencode/src/plugin/alpha-bundled-plugin.ts`）。
   其余一律 `not-asserted`；插件旁边的清单不被读取。策略分类：MCP ⇒ 新类 `alpha-bundled`（默认 ask），插件仍是 `plugin`。
   回退只撤铸造、分类与设置组，schema 里 `ToolAuthority` 与 `ToolClass` 的 `"alpha-bundled"` 字面量保留，
   已持久化的快照与 `class:"alpha-bundled"` 策略记录照常可读、不触发整份隔离。
6. V1、V2 共享上述 schema 与 canonicalizer。V2 不另造兼容表、dual read 或迁移；SDK 只投影同一份
   可选持久化字段。

## 精确 L3 接管面

下列既有上游文件是本 ADR 的完整接管清单；north-star guard 只逐文件排除这些路径：

- `packages/schema/src/v1/session.ts`
- `packages/sdk/js/src/gen/types.gen.ts`（由 schema 生成）
- `packages/sdk/js/src/v2/gen/types.gen.ts`（由 schema 生成；已在 ADR-033 的生成物清单）
- `packages/opencode/src/mcp/index.ts`
- `packages/opencode/src/plugin/index.ts`
- `packages/opencode/src/tool/registry.ts`
- `packages/opencode/src/tool/code-mode.ts`
- `packages/opencode/src/session/tools.ts`
- `packages/opencode/src/session/processor.ts`
- `packages/opencode/src/session/llm.ts`
- `packages/opencode/src/session/llm/request.ts`
- `packages/opencode/src/session/prompt.ts`
  - 订正 · 2026-10-30(`alpha-code#1560`,REQ-236 T24 §2.4,方案 `docs/design/req236-catalog-and-model.md` §2.8):
    本文件追加登记**命令模型优先级**职责 —— `command()` 里 `taskModel` 的顺序改为
    `input.model → cmd.model → cmd.agent.model → currentModel`(上游把 `input.model` 排在第三),
    让用户显式选的模型压过命令 / 其 agent 绑定的推荐模型;客户端只在显式选择时带 `input.model`,
    不带时与上游逐条相同。具名窄补丁,块首尾有 `alpha:` 标注;同一订正覆盖下方 `prompt.test.ts`
    新增的对应用例。不新增接管路径,守卫排除表不变。
- `packages/opencode/test/session/compaction.test.ts`
- `packages/opencode/test/session/processor-effect.test.ts`
- `packages/opencode/test/session/prompt.test.ts`
- `packages/opencode/test/session/tools.test.ts`（2026-09-22 增补，见下方订正：上游新增的手写 mock 与本 ADR / ADR-038 / #1129 收编后变宽的接口不兼容；只补 mock 缺的成员，用例本体与断言逐字未变）
- `packages/opencode/test/provider/transform.test.ts`（更新直呼 `LLMRequestPrep.prepare` 的测试夹具，并断言 `strict:false` 复制后保留本 ADR 要求的完整 identity）
- `packages/opencode/test/tool/code-mode-integration.test.ts`
- `packages/opencode/test/tool/code-mode.test.ts`
- `packages/opencode/test/tool/registry.test.ts`
- `packages/core/src/tool/application-tools.ts`
- `packages/core/src/tool/registry.ts`

`packages/opencode/src/permission/index.ts` 已由 ADR-038 接管；本 ADR 只在其现有期限语义旁增加正交的
identity deny 判定，不扩大文件面。~~新增文件因 guard 的 DMR 策略不需要排除~~，但同样受本 ADR 所有：
`packages/schema/src/tool-identity.ts`、`packages/plugin/src/alpha-cloud-authority.ts`、
`packages/opencode/src/session/tool-display.ts` 及具名 `alpha-tool-identity` 闸门。

> **订正 · 2026-08-23** —— `#971` 实测 → `#1079` owner 裁决 `CHOICE=2` → `#1085` 落地。
> 上句「新增文件因 guard 的 DMR 策略不需要排除」按**永久**解读不成立，已划掉。
>
> 那句话把**一次性的**豁免写成了永久规则。守卫看的是 `--diff-filter=DMR`：新增确实是 `A`、不触发
> ——**但只在落地那一次**。文件一旦进了 `origin/alpha`，以后任何修改都是 `M`，守卫当场红。
> `#971` 的只读实测（2026-08-14）：
>
> ```
> $ sha=$(git log --diff-filter=M --format=%h -1 -- packages/opencode/test/tool/alpha-tool-identity.test.ts)
> 98acf36f8
> $ git diff --diff-filter=DMR --name-only ${sha}^..${sha} -- $UPSTREAM_PATHS "${EX[@]}"
> packages/opencode/test/tool/alpha-tool-identity.test.ts
> ```
>
> 后果落在最坏的位置：本 ADR 点名的 `alpha-tool-identity` 闸门与 `tool-identity.ts` 本体，是我们
> 最需要维护、却最难改的那批文件；而门红时最省事的反应是 `--no-verify`，那会把**所有**门一起关掉。
>
> **现在的规则**（[[ADR-043]]）：守卫用一条结构性谓词识别 UPSTREAM_PATHS 里的 alpha 自有文件 ——
> ①路径不在上游镜像 `origin/dev` 里 **∧** ②自报家门（basename 以 `alpha-` 开头，**或**文件里写着
> `north-star:alpha-owned`）。据此：
>
> - 本 ADR 的 `alpha-tool-identity` 闸门走①∧②的命名分支，**零登记**；「不需要排除」对它自本次
>   订正起才是永久为真的。
> - `packages/opencode/src/session/tool-display.ts` 与 `packages/schema/src/tool-identity.ts` 名字
>   不合约定，已各自写上 `north-star:alpha-owned` 一行；删掉那一行，对它们的每一次修改都会重新变红。
> - `packages/plugin/src/alpha-cloud-authority.ts` 不在 `UPSTREAM_PATHS` 内（`packages/plugin`
>   从来不在守卫辖区），与本条无关。
>   【更正 · 2026-10-30 `alpha-code#1572`:「`packages/plugin` 从来不在守卫辖区」在 ADR-044(`#1247`)之后
>   已不成立 —— 辖区改成整棵 `packages/` 减两张 carve-out,`plugin` 不在 carve-out 里。`alpha-cloud-authority.ts`
>   本身仍按 ADR-043 谓词(上游镜像无此路径 ∧ `alpha-` 前缀)零登记;但同一次落地加进 `packages/plugin/package.json`
>   的 `./alpha-cloud-authority` exports 一行改的是上游文件,今天再碰该文件守卫即红(`#1572` 实跑 exit 1),
>   已登记为 `docs/architecture/constraints.md` 的已知偏离。】
>
> 本订正**不改变**本 ADR 的任何接管决定：下方「精确 L3 接管面」那张表一条未动，它仍是逐文件的、
> 每条都受 `UPSTREAM_EXCLUDES` 与 ADR-029 §3 管辖。谓词管的是**从来不是上游的**文件，不是收编。

> **订正 · 2026-09-22** —— `alpha-code#1370` 一次性追平上游 `e11dbd020..fe3f3a41f`（PR #1401），owner 裁决
> 并入本 ADR、不另开。
>
> 上游 2026-09-01（`765ae641d`）新增 `packages/opencode/test/session/tools.test.ts`。它按**上游**接口手写
> mock；而本 ADR 与 ADR-038、`#1129` 收编的 `tool/registry.ts`（`tools()` 交出 `RegisteredTool[]`）、
> `session/processor.ts`（handle 的 `registerToolDisplay`）、`session/tools.ts`（`resolve` 依赖
> `AlphaToolPolicy.Service`）、`plugin/index.ts`（`tools()`）、`permission/index.ts`（`clearGrants`）把这些
> 接口**扩宽**了，于是它在 alpha 上 `bun run --cwd packages/opencode typecheck` 7 条红（纯上游
> `fe3f3a41f` 上 0 条）。
>
> 接管面 = **只补 mock 缺的成员**（`tools` / `clearGrants` / `pluginBinding` / `identity` /
> `registerToolDisplay`）并在测试 layer 挂 alpha 自有夹具 `test/fixture/alpha-tool-policy.ts` 的
> `inMemoryToolPolicyLayer()`；**生产签名零改动**，用例本体与断言逐字未变。这是让上游测试在 alpha 上
> 继续跑的最小改法。它是上面那批收编面的**测试兄弟**，不是新的收编决定 —— 本 ADR 已具名收编
> `transform.test.ts` 等同类上游测试，把它记进来是如实记账。后续每次 sync 合并到该文件时按
> union 解（两侧改动都保留），与 `transform.test.ts` 同一纪律。

守卫实现在 `scripts/alpha-check.sh` 与 `.github/workflows/alpha-ci.yml`，两张精确表必须保持 1:1。
不得以目录级排除覆盖未来文件。

## 被否决的方案

- **从 alias 或 legacy entries 反查来源。** 信息已经丢失，碰撞时无法诚实裁决。
- **回放时查询 live catalog/MCP。** 会让历史展示随删除、改名、重绑或故障漂移。
- **用 URL/标题/图标声明 Alpha Cloud。** 这些字段可由不受信来源伪造，无法绑定审核证据。
- **V1/V2 各持一份 schema 或做 dual read。** 会制造第二权威与迁移债，违背本期裁决。
- **只在 UI 修 badge。** UI 位于持久化之后，拿不到已经丢失的来源或首次执行证据。

## 后果、升级与回滚

正面结果是身份从注册到执行、权限、SDK 与 replay 使用同一条可审计证据链；错误绑定宁可缺席，
也不会显示假云权威。代价是 Alpha 持有上述 L3 fork 面，未来同步上游时必须逐文件人工复核身份不变量。

回滚顺序：先回滚消费与写入代码，再移除两张 guard 表中的 ADR-041 精确排除，最后回滚 schema/SDK。
`display` 是可选字段，无数据库迁移、无历史回填，旧记录仍可读取。回滚会失去来源级权限、可信工具卡
与不可变显示证据，但不会要求伪造 legacy 值或改写既有会话。

任何新增 source、authority kind、L3 路径或历史回填都必须另开 owner 裁决；本 ADR 不授权扩面。

## 修订(2026-12-03,`#1897` —— 原生云工具的铸造路径)

依据:[ADR-055](ADR-055-cloud-native-tools-generation-switch.md)(桌面云能力从云 MCP 切到原生插件工具,owner U-04「本机使用 接口，外部使用 mcp 的这个钉牢」)与已批设计 D-11(`DESIGN-desktop-cloud-standardization @ a429b70` §4 第 6 项)。

- **决策第 5 条补一条铸造路径。** `codepuppy-cloud` 权威除既有的「verified binding graph 的精确 MCP 定义校验」外,另可由插件装载端在**同时**满足两条时铸造:① 工具在随包清单里(`ALPHA_EXT_BUNDLED_MANIFEST` 所指清单核验通过,即 `alpha-bundled` 那条证明);② 名字在 `CLOUD_NATIVE_TOOLS`(`packages/schema/src/codepuppy-cloud-tools.ts`)里。铸出的身份为 `{ source: "plugin", origin: "codepuppy-cloud", name }`,权威 `{ kind: "codepuppy-cloud", bindingId: "native:codepuppy-cloud", evidenceDigest: APP_CLOUD_NATIVE_BINDING_DIGEST }`,固定应用级绑定(跨版本不失效)。第三方插件同名工具拿不到清单证明,仍为 `not-asserted`。
- **插件类规则(`:51-54` 的 `#1578` 分类)补一个分支。** 插件工具带 `codepuppy-cloud` 权威 ⇒ `codepuppy-cloud` 类;其余随包插件工具(`codepuppy_reload`、`codepuppy_document`、`codepuppy_hub_*` 等)保持 `codepuppy-bundled` 权威与 `plugin` 类。
- **不变。** MCP 绑定铸造路径原样保留;不新增 source、不新增 authority kind、不回填历史(历史 0.2.8 / 0.3.0 的 MCP 云工具记录照旧以 `source: "mcp"` 显示)。本条因此不触发上文「另开 owner 裁决」的条件。
- 判据:`packages/ext/src/policy/identity.test.ts`「#1897 I2 native cloud tools」、`packages/schema/test/codepuppy-cloud-tools.test.ts`。
