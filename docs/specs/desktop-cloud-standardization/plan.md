---
id: PLAN-desktop-cloud-standardization
title: 桌面端云能力标准化 实施计划
summary: alpha-code 的桌面端云能力标准化实施切片。#1895 合入两份契约锁文件、分级解码与生成类型，建立主进程八域网关底座，并退役随包办公技能与 codepuppy_register 工具；#1896 把平台模型目录从 ModelCatalogV3 单路径硬切到 V4，真实窗口与输出上限进引擎，插件不再越过剩余窗口余量；#1897 把桌面云能力从云 MCP 切到 10 个原生 cloud_* 插件工具与主进程 HTTP，退役云连接器并加上四层感知对齐门；#1898 落三面代理、四市场中继、签名目录推进与模型目录热更新；跨仓规格与设计只给链接。
kind: plan
status: active
spec: impharaon/alpha-work:SPEC-desktop-cloud-standardization
design: impharaon/alpha-work:DESIGN-desktop-cloud-standardization
owners: [alpha-code desktop maintainers]
last_reviewed: 2026-12-03
---

# PLAN-desktop-cloud-standardization｜桌面端云能力标准化 实施计划

## #1895 双锁分级契约与主进程八域网关底座（Phase 1 消费端）

- 依据：
  - [alpha-code#1895](https://github.com/impharaon/alpha-code/issues/1895)。
  - [规格 v1 @ ce13523545f5f9d0981892be25fb094ec958bd2f](https://github.com/impharaon/alpha-work/blob/ce13523545f5f9d0981892be25fb094ec958bd2f/docs/specs/desktop-cloud-standardization/spec.md) 的 AC-03，以及 AC-02 的主进程底座部分。
  - [设计 @ 同一提交](https://github.com/impharaon/alpha-work/blob/ce13523545f5f9d0981892be25fb094ec958bd2f/docs/specs/desktop-cloud-standardization/design.md) 的 §4「数据」、§5.4、§6、§8（Phase 1 消费端）和 §10（D-03）。
  - 契约钉点：`impharaon/alpha-platform@989d7ec28d29869453db1ac4aa44056a70200e70` 与 `impharaon/alpha-web@c57db7a2eb79ab4fd3033c8bebb840a3131e7bc1`。
  - 实现起点：`alpha-code@9317e6e233`。
- 核对：`b6ce3587b7` · 编排器 · 通过

本节只安排本仓的实施顺序与证明，接口和失败边界以所链设计为准。下列内容**不在本切片**：

- `ModelCatalogV3→V4` 的单路径硬切（#1896）。本片只编译 V4 的 Postel 校验器，生产入口仍解码 V3。
- 退役 `mcp.servers["codepuppy"]`、`CODEPUPPY_MCP_TOKEN` 与 MCP 补丁、收窄 sidecar 出网围栏（#1897 / Phase 2，按 ADR-037 独立成票）。
- `@codepuppy/ext` 原生云工具，以及 `CloudRunTracker` 消费 `CloudJobSseEventV1` 的帧处理（Phase 2）。

不改 `packages/core`；不改任何上游文件，north-star 守卫仍应无新命中。AC-02 本片只交付它依赖的主进程网关底座，不宣称已满足。

### 改动

路径相对仓根。标“新”的文件只服务本切片。不引入新的运行时依赖或测试框架。

**单元 1 — 双锁分级契约与目录投影**

| 文件 | 改什么 |
| --- | --- |
| `packages/codepuppy-contracts-consumer/alpha-platform.lock.json`、`alpha-web.lock.json`（新） | 两份锁分别钉 `989d7ec…` 与 `c57db7a…`，逐文件记录源路径、vendor 路径与 sha256。删除旧的 5 份锁：`alpha-platform-{contract,model-catalog,video-understanding,cloud-mcp}.lock.json`、`alpha-web-contract.lock.json`。 |
| `packages/codepuppy-contracts-consumer/scripts/vendor-codepuppy-contracts.ts` | `UPSTREAMS` 收为两条 commitBound 条目，经 `git show <pin>:<path>` 取字节。来源仓库由 `CODEPUPPY_PLATFORM_CONTRACT_SOURCE` / `CODEPUPPY_WEB_CONTRACT_SOURCE` 给出，代码里不写本机路径。`--check` 保留 #754（gitInRepository）与 #769（无来源时声明「来源未核验」）两条既有语义，并增加生成类型的漂移比对。 |
| `packages/codepuppy-contracts-consumer/vendor/alpha-platform/**`、`vendor/alpha-web/**` | 改为两个 vendor 根，平台侧保留 `contracts/...` 相对路径，`config.ts` 的 import 因此不动。原 `vendor/alpha-platform-model-catalog/` 并入 `contracts/v2\|v3\|v4/`；`vendor/alpha-platform-video-understanding/` 并入 `contracts/v1/video-understanding.schema.json` 与 `contracts/v1/fixtures/video-understanding/`；`vendor/alpha-platform-cloud-mcp/` 并入 `packages/gateway/test/fixtures/mcp-legacy-tools-list.json`。从新钉点补入的有：`alpha-wire-contracts.schema.json` 中新增的 `$defs`（`ApiErrorV1`、`CloudJobSseEventV1`、各同步工具结果）、`contracts/v4/model-catalog.schema.json`、`contracts/v1/cloud-pipeline-registry.json`，以及 alpha-web 的 `web-chat-archive/*.v1.schema.json`。 |
| `packages/codepuppy-contracts-consumer/scripts/generate-contract-types.ts`（新） | 确定性的 JSON Schema → TS 生成器，只覆盖 vendored schema 实际用到的关键字：`type/properties/required/additionalProperties/const/enum/items/$ref/anyOf/oneOf/allOf/propertyNames/prefixItems`（`if/then` 不生成类型）。遇到未支持的关键字直接抛错，不静默跳过。由 vendor 脚本调用；`--check` 只比较输出，不写文件。 |
| `packages/codepuppy-contracts-consumer/src/types.generated.ts`（新，生成物） | 生产端的闭合形状。文件头标注生成来源与两份锁的 sha，禁止手改。 |
| `packages/codepuppy-contracts-consumer/src/types.ts` | 改为对生成类型起别名。只在 decode 后置条件有收窄时做窄化，例如 `TokenClaimsV1 = Extract<Gen.TokenClaimsV1, { token_use: "platform_access" }>`。对外导出的名字不变。 |
| `packages/codepuppy-contracts-consumer/src/contract-tiers.ts`（新） | 定义 `STRICT_CLOSED_CONTRACTS` 与 `POSTEL_READ_CONTRACTS` 两个成员表和 `postelSchema()` 转换。转换递归把 `additionalProperties: false` 改为 `true`；对白名单属性名（`code/reason/kind/phase/action_id/provider/model/windows`）的枚举改写为 `anyOf: [{ enum }, { type: "string", minLength: 1 }]`。`schema_version/status/frame/event/min_plan/trust/role/source/key` 等语义枚举与数值边界保持原样。 |
| `packages/codepuppy-contracts-consumer/src/decode.ts` | 由两个 Ajv2020 实例组成（仍是惰性编译，renderer CSP 不变）：strict 实例编译原 schema，postel 实例用同一 `$id` 编译转换后的副本。`decodeContract` 按契约所在分级选用实例。`validateFixture` 恒用 strict 实例，作为生产端一致性判据。`EXPECTED_VERSION` 补上 `ModelCatalogV4: 4` 与 `ByokCatalogV2: 2`。 |
| `packages/codepuppy-contracts-consumer/src/error.ts`、`src/index.ts` | `expected_version` 联合类型加宽到 4；导出新契约与分级表。 |
| `packages/codepuppy-contracts-consumer/src/contract-tiers.test.ts`（新）；`src/contracts.test.ts`、`src/model-catalog-v2-consumer.test.ts`、`scripts/vendor-lock-degradation.test.ts` | 新文件放分级判据（见证明表 C1–C5）。另三份测试只做 vendor 路径与夹具条数的机械同步。 |
| `packages/ui-mac/src/main/codepuppy-models.json` | 把 `byokCatalog` 换成 `alpha-platform@989d7ec:packages/gateway/src/byok-catalog.json` 的字节（catalog_version 7，10 个模型都带 `context_window` 与正数 `max_output_tokens`）。 |
| `packages/ui-mac/src/main/codepuppy-live-allowlist.ts` | `isValidByokCatalog` 改为调用严格的 `ByokCatalogV2` 解码，删除手写的宽松检查。 |
| `packages/ui-mac/src/main/codepuppy-models.ts` | 在 `engineModel` 的 `split` 之前对目录来源的 variant 选项做白名单投影：只保留 `reasoningEffort/reasoning/thinking`（与生产端 schema 的 variant 闭合集一致），`COMPATIBLE_KEYS` 中的路由/凭据键（`apiKey/baseURL/headers/body/extraBody`）一律丢弃，不交给 `compatibleModel`。这一层与契约解码层各自独立成立。 |
| `packages/ui-mac/src/main/codepuppy-account-contract.ts`（删）、`codepuppy-account.ts` | 删除 `onlyKeys` 与导出的键集合。账户摘要改用 Postel `AccountSummaryV1` 解码，再在 `codepuppy-account.ts` 做 active/inactive 投影；未知字段与新分类码都能通过。 |
| `packages/ui-mac/src/main/codepuppy-account.test.ts`、`codepuppy-web-contract-fixtures.test.ts`、`codepuppy-live-allowlist.test.ts`、`codepuppy-models.test.ts`、`byok-catalog-adopt.cases.ts` | 改为断言生产端严格夹具与 Postel 容错两条腿，见证明表 A1–A3、B1–B3。 |
| vendor 路径机械同步：`packages/ext/src/video-understanding.test.ts`；`packages/ui-mac/test-visual/{pages,main}.tsx`；`test-component/effective-catalog.fixture.ts`；`renderer/codepuppy-ui/tooltip.browser.test.ts`；`src/main/{codepuppy-cloud-jobs,catalog-refresher,models-catalog-v2.wiring,image-input-capability.engine,byok-catalog-adopt,engine-config-fence.engine,codepuppy-platform-catalog}.cases.ts`；`src/main/{codepuppy-models,codepuppy-video-cloud,codepuppy-video-transport,cloud-remote-names-pin}.test.ts`；`src/main/fixtures/cloud-mcp-tools.ts` | 只改路径常量；生产端 v3 夹具的条数由字面量 `17` 改为读取夹具长度（`models-catalog-v2.wiring.cases.ts`、`codepuppy-platform-catalog.cases.ts` 共 5 处），不改判据。 |
| `scripts/old-name-exceptions.tsv` | 只同步本单元触及文件的精确条数与新锁文件名的文件名层登记。 |
| `docs/contracts/platform-integration.md`、`docs/contracts/byok-availability.md`、`docs/runbooks/ci.md`、`docs/README.md` | 前三份改为两份锁文件名与分级规则；`docs/README.md` 补本计划的索引行（见偏离记录 3）。 |

**单元 2 — EndpointRouter、MainCloudHttpClient 与泛化上传**

| 文件 | 改什么 |
| --- | --- |
| `packages/ui-mac/src/main/main-cloud-http-client.ts`（新） | `MainCloudHttpClient` 分两层。<br>核心是 `send(auth, url, init) → Response`：<br>• `auth` 为 `{ tokenDomain: "platform_access"; purpose; token? }`、`{ tokenDomain: "archive_access" }` 或 `{ tokenDomain: "none" }`。<br>• 按 `(tokenDomain, purpose)` 单飞刷新，401 至多刷新并重试 1 次。<br>• 重试前比对 `authIdentityEpoch`，身份代变了就不重试（承接 #601 `refreshLockedAtEpoch`）。<br>• 每个请求带 `x-request-id`；只对 502/503/504 与连接失败做有界重试（承接 cloud-jobs 既有 `DISPATCH_MAX_ATTEMPTS = 3`），且只用于幂等或带幂等键的请求。<br>`request<T>(auth, url, init, decode)` 包在外层：错误码优先读 `ApiErrorV1.error.code`，读不到时回落既有 `httpErrorCode`；`ContractIncompatibleError` 交给 `reportContractFailure`。失败日志只记 `classifyNetFailure` 的层与码，不记 token 和 query。 |
| `packages/ui-mac/src/main/main-cloud-http-client.test.ts` / `.cases.ts`（新） | 判据 H1–H7。#601 的跨窗口用例从 `codepuppy-auth.cases.ts` 迁到这里的生产组合。 |
| `packages/ui-mac/src/main/codepuppy-account-request.ts`（删）、`codepuppy-account.ts`、`codepuppy-auth.cases.ts` | `createAuthedGet` 并入客户端；账户读经 `request()` 发出；auth cases 改为驱动真 `refreshTokens` 加客户端。 |
| `packages/ui-mac/src/main/catalog-channels.ts`、`scripts/sync-catalog-snapshot.mjs`、`catalog-channels.test.ts`、`remote-catalog.test.ts` | 删除 `CHANNEL_BASE_URL` 字面量，导出 `channelBaseUrl(web = resolveEndpoints().web)`，即 `${web}/catalog/v2`；`deps.baseUrl` 注入点保留。快照脚本显式取 prod 注册表的 web。测试里的源码字面量断言改为行为断言：默认地址随 `web` 变化。手写 R2 校验器本片不动。 |
| `packages/ui-mac/src/main/codepuppy-cloud-jobs.ts`、`codepuppy-cloud-schedules.ts`、`codepuppy-platform-models.ts`、`catalog-refresher.ts`、`codepuppy-web-upload-consent.ts` | 删掉各自的 `authed()`、`fetchWithBoundedRetry` 与 bearer 拼接，改经客户端发送；各模块的 DI 钩子（`fetcher`/`fetchImpl`/`web`）保留。BYOK 目录用 `tokenDomain: "none"`，不带凭据（I4）。 |
| `packages/ui-mac/src/main/chat-archive-uploader.ts`、`moderation-keywords.ts`、`index.ts` | 模块签名不变。在 `index.ts` 注入 `fetch: (input, init) => client.send({ tokenDomain: "archive_access" }, input, init)`。chat-archive 对本机引擎的 Basic 认证调用**不经**客户端。 |
| `packages/ui-mac/src/main/codepuppy-upload.ts`、`cloud-ipc.ts`、`packages/ui-mac/src/preload/types.ts` | `CloudUploadIntent` 泛化为 `{ kind: CloudPipelineKind; input? }`，`kind` 取自 vendored `cloud-pipeline-registry.json`，未知 kind 具名拒绝。code-review 的「同 sender 单待决」规则保留；`prepareVideo` 不变。 |
| `packages/ui-mac/src/main/platform-error-code-gate.test.ts` | 轴② 成员表同步：加入 `main-cloud-http-client.ts`，移除已删或不再直接 import 咽喉的成员。 |
| 同目录既有宿主：`codepuppy-cloud-jobs`、`codepuppy-cloud-schedules`、`catalog-refresher`、`cloud-ipc` 的 `.cases.ts`；`codepuppy-upload.test.ts`、`codepuppy-web-upload-consent.fast.test.ts`、`chat-archive-uploader.test.ts`、`moderation-keywords.test.ts`、`codepuppy-account.test.ts` | 断言改为观察客户端发出的真实请求（URL、bearer 用途、`x-request-id`、重试次数）；`scripts/module-size-ratchet.tsv` 只在实际越线时同步。 |

**单元 3 — 退役随包办公技能与 codepuppy_register**

| 文件 | 改什么 |
| --- | --- |
| `packages/ui-mac/resources/factory-skills/`（整目录删） | 唯一内容是 `office-docs/`。 |
| `packages/ui-mac/src/shared/document-resources.ts`、`src/main/document-generation.ts` | `skills` 改由预装的 `package:office` 解析：在 `installedPackages(userData)` 中找全局作用域、已启用的 `package:office`，取 `sourceName === "office-docs"` 的技能条目，拼接 `join(root, entry.directory)`。未安装或已停用时抛具名的文档环境错误，不回落到别的路径。 |
| `packages/ui-mac/scripts/bundled-runtimes.manifest.ts` | 删除 `factory-skills` 资源条目。 |
| `scripts/assert-seed-assets.sh` | 删除对 `factory-skills/office-docs/SKILL.md` 的 `need_file` 检查。REQ-105/REQ-135 的 SKILL.md 内容检查改为从 `package:office` 种子 ZIP 读取（`bun` + `readPluginPackageArchive`），并把 `factory-skills` 加入已退役资源列表。 |
| `packages/ui-mac/resources/NOTICE.txt` | 删除 “Bundled document and design skills” 中关于 factory-skills 的段落，许可声明随 `package:office` 的既有条目保留。 |
| `packages/ui-mac/src/main/document-resources.test.ts`、`document-generation.test.ts`、`packages/ext/src/document-render.test.ts` | 改为解压 `package:office` 种子 ZIP 到临时目录取 cjs 与技能文件；补一条「未安装 ⇒ 具名失败」。 |
| `packages/ext/src/register.ts`、`register.test.ts`（删）；`codepuppy-tools.ts`、`context-injection.ts`、`context-injection-inventory.snapshot.txt`、`project-config.test.ts` | 删除 `codepuppy_register` 工具、`TOOL_TEXT` 条目与快照中对应的 4 行，以及 `project-config.test.ts` 的 3 处引用；删除随之不再使用的 import（`projectRootFor`、`readConsent`、fs）。 |
| `packages/ext/src/{plugin,reload-scheduler,engine-transforms}.ts`、`packages/ui-mac/src/main/{engine-plugin-seal,ecosystem-import}.ts`、`packages/ui-mac/test-fixtures/plugin-helper/skill/SKILL.md`、`docs/architecture/engine-command-and-event-surface.md` | 只改注释与说明文字。`naming-migration-map.ts` 的历史改名映射不动。 |
| `scripts/old-name-exceptions.tsv`、`scripts/process-fence-write-sites.tsv` | 只同步本单元触及文件的精确条数与行。 |

### 顺序

1. **单元 1。** 先在旧实现上跑 C1–C5、A1–A3、B1–B3 的新断言，并记下实际失败（旧 `isValidByokCatalog` 接受夹带 `baseURL` 的目录；旧 `onlyKeys` 拒绝未知字段）。之后落锁、vendor、生成器、分级解码、目录投影与账户投影，并同步路径、条数与文档。相关检查：
   - contracts-consumer 的四份测试与 `check:vendor`；
   - `codepuppy-account`、`codepuppy-web-contract-fixtures`、`codepuppy-live-allowlist`、`codepuppy-models` 与 `byok-catalog-adopt`；
   - 上表列出的路径同步宿主；
   - contracts-consumer 与 ui-mac 的 typecheck。
2. **单元 2。** 先写 H1–H7 与 E1–E2，在旧实现上记录失败（例如 schedules/models 遇 401 不刷新，catalog-channels 不随 `web` 变化）。再落客户端、九个模块的接线、`index.ts`/`cloud-ipc.ts` 装配与上传泛化。相关检查：上表宿主、`codepuppy-auth` 的 #601 用例迁移，以及 `platform-error-code-gate`。
3. **单元 3。** 先让 D1–D3 与 R1 在旧树上表达期望。再删资源与工具，改解析、种子守卫、NOTICE、注释和台账。相关检查：
   - `document-resources`、`document-generation`、`document-render`；
   - `register` 的残留扫描、`context-injection` 快照、`project-config`；
   - `assert-seed-assets.sh`、`first-party-seed`。

每个单元结束时提交一次：只跑相关测试与受影响包的 typecheck，并用 `affected-tests --list` 核对相关检查是否跑齐。不跑全门、不跑整包。不推送、不开 PR、不合并。

### 风险

1. **Ajv strict 模式与 `anyOf` 改写冲突**：`strictTypes` 可能拒绝改写后的 schema，所以 postel 实例单独配置，strict 实例保持原样。C3 断言两套实例对同一份生产端夹具得出相同结论，避免改写意外放宽闭合集。
2. **生成类型与既有消费者不兼容**：生成形状是闭合的，消费者里对枚举做穷举分支的地方遇到新码时只在运行时容错，类型层面不会提示。单元 1 跑 ui-mac typecheck 时逐处确认，有收窄需求就在 `types.ts` 显式表达，不手改生成文件。
3. **vendor 搬家波及约 20 份测试**：路径同步按 `grep` 两条独立轴（旧目录名、旧锁文件名）核对剩余命中为 0；文档与已归档计划中的历史引用不改。
4. **`old-name-exceptions.tsv` 要求精确条数**：每触及一个文件都要同步它的条数，新锁文件名会命中文件名层。用守卫自己的 `--list` 输出核对，不手估条数。
5. **401 刷新扩大到 cloud-jobs/schedules/models**：刷新只能在身份代不变时重试；登出或换号后必须不再携带旧 token 重发（H3）。
6. **chat-archive 的本机引擎调用误走客户端**：会把 Basic 认证换成平台 bearer。E2 观察本机调用的认证头与目的地。
7. **`package:office` 未安装或被停用**：文档生成须具名失败而非找不到文件（D2），首次启动的预装路径由既有 `first-party-seed` 覆盖。
8. **`catalog-channels.ts` 已超 800 行软线**：本片只删常量、改默认基址，不扩写；越线时同步棘轮表而不拆文件。

### 证明

以下名称是实施时要落实的检查项，不表示本次 PLAN 已运行或通过。`.cases.ts` 一律只由同名 `.test.ts` 宿主运行。

| AC / 证据项 | 测试/证据 | 缺少行为为什么会失败 |
| --- | --- | --- |
| AC-03 · C1 两份锁 | `vendor-lock-degradation.test.ts` 与 `check:vendor`：锁目录恰好两份；逐文件 sha 与 `git show <pin>:<path>` 一致；无来源时声明「来源未核验」 | 留下旧锁、哈希不符或静默跳过校验，都会被集合断言或哈希比对拦下。 |
| AC-03 · C2 生成类型无漂移 | `check:vendor` 重新生成并与 `types.generated.ts` 逐字节比对；人为改一个 schema 字段时 `--check` 失败 | 手改生成文件或忘记重新生成，都会让比对失败。 |
| AC-03 · C3 严格闭合 | `contract-tiers.test.ts`：严格集每个契约都拒绝加一个未知顶层或嵌套键的样本，生产端夹具在两套实例下都通过 | 把严格契约放进 Postel 集，或改写误伤了闭合集，未知键样本就会通过。 |
| AC-03 · C4 Postel 容错 | 同宿主：Postel 集每个契约加未知字段与新分类码（`code/reason/kind/...`）都能解码且不抛 `ContractIncompatibleError`；`schema_version` 不符或缺必填字段仍被拒 | 不做改写，未知字段会抛错；改写过宽（打开 `schema_version`/`status`），错版本也会通过。 |
| AC-03 · C5 版本门 | 同宿主：`ByokCatalogV2` 收到 `schema_version: 3` 被拒；`ModelCatalogV4` 只编译、生产入口仍是 V3 | 缺少 `EXPECTED_VERSION` 条目时错版本会被放行。 |
| AC-03 · B1 目录层拒注入 | `codepuppy-live-allowlist.test.ts`：远端 BYOK 目录在 `variants` 中夹带 `baseURL`/`apiKey`/`headers`/`extraBody`，`isValidByokCatalog` 判为 false；v7 种子判为 true | 旧的宽松检查会接受注入样本，或拒绝带 `context_window` 的合法种子。 |
| AC-03 · B2 投影层拒注入 | `codepuppy-models.test.ts`：绕过解码直接把含路由/凭据键的 variant 交给 `engineModelConfig`，引擎配置的 `settings`/`body` 中不出现这些键，`reasoningEffort` 保留 | 去掉白名单后，`compatibleModel` 会把 `baseURL`/`apiKey` 写进 `settings`。 |
| AC-03 · B3 种子 | `byok-catalog-adopt.cases.ts`：随包种子与生产端 v7 字节一致，10 个模型都带 `context_window` 与正数 `max_output_tokens` | 沿用 v5 种子会缺字段，被严格解码拒收。 |
| AC-03 · A1–A3 账户 | `codepuppy-account.test.ts` 与 `codepuppy-web-contract-fixtures.test.ts`：生产端严格夹具正常解码（A1）；加未知字段与新码仍得出同一 active/inactive 投影（A2）；缺必填或错版本仍报契约失败（A3） | 保留 `onlyKeys` 会在 A2 失败；投影丢字段或放宽必填会在 A1/A3 失败。 |
| AC-02 底座 · H1 bearer 与用途 | `main-cloud-http-client.test.ts`：每个调用点发出的 bearer 用途与 tokenDomain 正确；`none` 请求不带 `authorization` | 调用点自拼 token，或 BYOK 带上凭据，都会被请求记录拦下。 |
| AC-02 底座 · H2 单飞 401 | 同宿主：并发 N 个请求同时收到 401，只刷新 1 次，每个请求重试 1 次；刷新后仍 401 时以 `auth` 失败结束，不再循环 | 无单飞会刷新 N 次；无上限会无限重试。 |
| AC-02 底座 · H3 身份代 | 同宿主：刷新过程中身份代变化时，不带旧 token 或新身份重发，请求以 not-authenticated 结束（#601） | 去掉代比对，旧请求会以新身份重放。 |
| AC-02 底座 · H4 有界重试 | 同宿主：502/503/504 至多 3 次，4xx 不重试；非幂等请求不重试 | 删掉上限或对 POST 盲目重试，次数断言会失败。 |
| AC-02 底座 · H5 错误码 | 同宿主：`ApiErrorV1` 信封给出 `error.code`；旧信封回落 `httpErrorCode`；散文不进入错误码 | 只读旧信封时新错误会塌成 `http-<status>`。 |
| AC-02 底座 · H6 契约失败上报 | 同宿主：解码失败调用 `reportContractFailure`，返回具名契约错误 | 吞掉解码失败时，健康面板不会显示。 |
| AC-02 底座 · H7 日志不泄密 | 同宿主：失败路径下日志里没有 token、query 与响应正文，只有网络层与码 | 直接打印 URL 或 headers，合成凭据的匹配断言会失败。 |
| AC-02 底座 · E1 八域经 EndpointRouter | `catalog-channels.test.ts`、`codepuppy-endpoints.test.ts`：`web` 被覆盖后，频道、上传同意、存档、敏感词各自发往新 `web`；平台、云、账户各自跟随 `resolveEndpoints()`；生产源码中不再有云域名字面量（两条独立检索轴） | 留着字面量，换环境时会继续打到 prod。 |
| AC-02 底座 · E2 接线 | 各模块既有宿主：经生产装配后，请求真的走客户端（记录到 `x-request-id`）；chat-archive 的本机引擎调用保留 Basic 认证、不带平台 bearer | 漏接线时请求没有 `x-request-id`；误接线时本机调用会带上平台 bearer。 |
| AC-02 底座 · U1 泛化上传 | `codepuppy-upload.test.ts`、`cloud-ipc.cases.ts`：注册表中的每个管线 kind 都能走准备、同意、发送；未知 kind 具名拒绝；code-review 单待决与视频路径行为不变 | 只认 code-review 时，其它 kind 会被拒；规则丢失时并发待决会叠加。 |
| 设计 §6 · D1–D3 办公技能 | `document-resources`、`document-generation`、`document-render`：从 `package:office` 解析到技能目录且能渲染（D1）；未安装或停用时具名失败（D2）；`resources/` 下不再有 `factory-skills`，随包清单不再声明它（D3） | 资源仍在、指向旧路径，或缺包时报 ENOENT，各对应一条失败。 |
| 设计 §6 · S1 种子守卫 | `scripts/assert-seed-assets.sh`：从 `package:office` ZIP 读出的 SKILL.md 通过 REQ-105/REQ-135 内容检查；`factory-skills` 重新出现时守卫失败 | 守卫仍读旧路径会报文件缺失；没有退役清单时目录可能悄悄回来。 |
| 设计 §6 · R1 register 退役 | `context-injection` 快照、`project-config.test.ts`，以及生产源码中 `codepuppy_register` / `register.ts` 零命中的扫描 | 残留注册或 `TOOL_TEXT` 会让快照与扫描失败。 |

### 偏离记录

1. 2026-12-03 · **`DesktopReleaseManifestTrustV1` 不 vendor。** 它的生产端是 alpha-code 自己（`docs/contracts/desktop-release-manifest.trust.json`）。`alpha-web@c57db7a` 的 `contracts/desktop-release-manifest/CONTRACT.md` 自述为消费方，只 vendor 信任根副本、不带 schema；从下游拷回来会形成循环依赖。它的严格闭合要求已由 `packages/ui-mac/src/main/release-manifest.ts:487` 的 `validateTrustDoc` 承担，本片不重复。设计 §4 把它列入严格集，这里按实际所有权处置。
2. 2026-12-03 · **`vision` 不是上传 kind。** `VisionRequestV1` 以内联方式（≤256 KiB）发送图片，不走 `MainUploadService`。泛化只覆盖 `cloud-pipeline-registry.json` 中的管线 kind。
3. 2026-12-03 · **frontmatter 引用与索引行。** 派单写的是裸 `SPEC-…`；按 docs 契约，跨仓引用必须写成仓限定 id（`impharaon/alpha-work:SPEC-…`，先例见 `PLAN-domestic-cloud-connectivity`）。本 PLAN 提交按派单只含本文件，`docs/README.md` 的索引行随单元 1 的首个提交补上；在此之前，`docs_index.py --check` 会报本文件缺索引。
4. 2026-12-03 · **生成器自写、不引新依赖。** 只覆盖 vendored schema 实际用到的关键字，遇到未支持关键字时失败。若改用 `json-schema-to-typescript`，需另行批准依赖。
5. 2026-12-03 · 单元一 · **账户摘要解码器放在新文件 `codepuppy-account-summary.ts`。** 计划写的是收进 `codepuppy-account.ts`；该文件引入 electron，`bun test` 无法加载。解码器与投影搬到不依赖 electron 的新文件，`codepuppy-account.ts` 只调用它，旧的 `codepuppy-account-contract.ts` 删除。
6. 2026-12-03 · 单元一 · **`alpha-web` 锁多钉 6 个样例文件。** 除计划列出的 schema 外，还钉了 3 份聊天存档消费方夹具与目录信道的 3 份测试向量（`trust.json`、`stable.json`、`snapshot.json`），供分级测试用生产方自己的样例，不手写替身。该锁共 32 个文件。
7. 2026-12-03 · 单元一 · **`ModelCatalogV3` 归严格集。** 设计 §4 未点名 V3。它是本片生产入口仍在解码的那一代，由 #1896 整代退役，不在原地放宽。
8. 2026-12-03 · 单元一 · **BYOK v7 目录带出的四个 gemini-4 档位行。** 随包引导目录换成 `alpha-platform@989d7ec` 的 v7 后，`codepuppy-models.test.ts` 的档位来源判据要求每个档位有实测出处。新增的 `VERIFIED_TIERS` 行引用该提交 `packages/gateway/src/models.config.json` 里 `reasoningWire` 已记录的实测，没有新测量。
9. 2026-12-03 · 单元一 · **顺手修正一个过期的宿主条数。** `subprocess-cases.scenario.test.ts` 对 `catalog-refresher.cases.ts` 登记 15 条，实际自 `c2328c4638`（2026-11-30）起就是 16 条，本片改为 16。
10. 2026-12-03 · 单元二 · **#601 跨窗口用例留在 `codepuppy-auth.cases.ts`。** 计划写的是迁到 `main-cloud-http-client` 的 cases；该用例改为驱动真 `getAccessToken`/`refreshTokens`/`getAuthIdentityEpoch` 加客户端的生产组合，判据不变，留在原宿主可复用其 auth 夹具，不另建 `.cases.ts`。H1–H7 全在 `main-cloud-http-client.test.ts`。
11. 2026-12-03 · 单元二 · **H3 收紧了一条旧断言。** `codepuppy-account.test.ts` 的 R1 Major1 原期望「旧身份的请求得到 `unauthorized` 且刷新 1 次」；按 H3，刷新前先比对身份代，旧身份的请求以 `not-authenticated` 结束、刷新 0 次，新身份的读照常刷新一次。
12. 2026-12-03 · 单元二 · **上传同意与敏感词不改模块本体。** `codepuppy-web-upload-consent.ts` 既有的 `fetcher` 注入点由 `cloud-ipc.ts` 交给客户端（`platform_access` / `cloud.dispatch`，令牌钉死为 prepare 时那一张）；`moderation-keywords.ts` 的 `fetch` 由 `index.ts` 注入 `archiveFetch`。两处都是计划允许的「DI 钩子保留」。
13. 2026-12-03 · 单元二 · **`isExplicitUploadKind` 放在 `codepuppy-upload-manifest.ts`。** `cloud-ipc.cases.ts` 与 `cloud-job-notify.cases.ts` 桩掉了整个 `./codepuppy-upload`；判定若住在那里，两个宿主会在加载期失败。`cloud-ipc` 在打开文件选择框之前就具名拒绝未知 kind，新增错误码 `upload-kind-unsupported`。
14. 2026-12-03 · 单元二 · **cloud-jobs 的成功体包一层再拆。** 任务状态体自带 `status`（可能还有 `error`）字段，不能按字段名判断失败；`authed` 与显式上传把解码结果包成 `{ decoded }`，失败面去掉 HTTP `status` 后与原形状一致。首版按字段名剥 `status`，被 `cloud-events-route.cases.ts` 的 #1894 两条用例拦下。
15. 2026-12-03 · 单元二 · **两份引擎用例的云 MCP 桩随单元一的钉版补 `structuredContent`。** 单元一把 `mcp-legacy-tools-list.json` 换成 `alpha-platform@989d7ec` 的版本，工具表带 `outputSchema`；引擎因此要求成功回执带 `structuredContent`。`cloud-mcp-direct-tools.engine.cases.ts` 与 `endpoint-route.engine.cases.ts` 的桩照该提交 `packages/gateway/src/cloud-mcp.ts` 的 [I-03] 形状回执（原文本块 + 同一对象）。`endpoint-route.engine.scenario.test.ts` 的 E1 在本片之前的 `9317e6e233` 上同样失败（回合 `interrupted`），不属本片，未处理。
16. 2026-12-03 · 单元二 · **`platform-error-code-gate` 成员表。** 移除 `codepuppy-account-request.ts`（已删）、`codepuppy-cloud-jobs.ts`、`codepuppy-cloud-schedules.ts`（不再直接 import 咽喉），加入 `main-cloud-http-client.ts`。
17. 2026-12-03 · 单元三 · **技能目录的解析放在新的 main 模块。** 计划写在 `document-resources.ts`/`document-generation.ts` 里改；`shared/document-resources.ts` 不能依赖主进程包账本，所以新增 `src/main/document-office-skills.ts`（`officeDocsSkillsDirectory`），由 `document-generation.ts` 调用；共享的资源投影去掉 `skills`（引导投影从来不用它）。没装、被停用或缺技能时抛 `OfficeSkillsUnavailableError`（`code: "office-skills-unavailable"`）。
18. 2026-12-03 · 单元三 · **NOTICE 改指向 `package:office`，不删署名。** 计划写「删除关于 factory-skills 的段落」；但改编自 Anthropic 的 docx、xlsx、pptx、pdf、theme-factory 仍在预装种子 ZIP 里随应用分发，Apache-2.0 署名必须保留。段落改为指向该包，并写明 frontend-design、canvas-design 不在应用包内。
19. 2026-12-03 · 单元三 · **种子守卫用一个小脚本读 SKILL.md。** `scripts/assert-seed-assets.sh` 调新增的 `packages/ui-mac/scripts/print-seed-office-skill.ts`，它经 `seedPackageFiles`（内部即 `readPluginPackageArchive`，并逐文件核对大小与摘要）读出 `office-docs/SKILL.md` 再做 REQ-105/REQ-135 检查；`factory-skills` 进入退役资源列表。测试共用 `test-component/office-package-fixture.ts`：解包种子，或经生产的预装对账装进真包账本。
20. 2026-12-03 · 单元三 · **两份写盘/文件访问台账与扫描下限。** 删掉 `codepuppy-tools.ts` 在 `process-fence-write-sites.tsv`（3 行）与 `execution-file-sites.tsv`（5 行）的登记；`process-fence-write-sites.test.ts` 的「扫描器没瞎」下限随之从 40 调到 30（实测 41 → 38）。
21. 2026-12-03 · 单元三 · **勘破文档只加更正。** `docs/architecture/engine-command-and-event-surface.md` 是勘破记录，只在该节加一条带日期的更正，不改写原文。
22. 2026-12-03 · R1 审计（codex / gpt-6.1-sol，3 Major）· **对话存档钉住令牌与身份代。** 上传器在一趟 idle 开头先取身份代、再取令牌，交给 `archiveSend`（`archive_access` + `token` + `expectedEpoch`）；客户端对钉住的令牌不续期、不换成当前账号的令牌，身份代已过就一次都不发；有界重试的每次退避后对带凭据的请求再比一次身份代。上传器每次发送前也比对，换了账号就停、游标不动。敏感词表仍用不钉住的 `archiveFetch`。
23. 2026-12-03 · R1 审计 · **插件目录默认传输经客户端。** `catalog-channels.ts` 不注入 `fetchImpl` 时用 `setCatalogChannelDefaultFetch` 装上的传输；`index.ts` 在模块求值时装上 `main-cloud-http` 的 `catalogChannelFetch`（`none` 域：带 `x-request-id`、无 authorization）。`catalog-channels.ts` 对 `main-cloud-http` 零引入（PR 门首版用了动态 import，改掉）；没装就调用 = 具名失败，不退回裸 fetch。判据在 `remote-catalog-transport.cases.ts`（子进程，mock 掉 electron / 认证 / 日志，3 条：没装 / 装上 / 注入优先），登记进 `subprocess-cases.test.ts` 与 `.gate-tests`。
25. 2026-12-03 · PR 门 · **随 #1895 的数据或退役同步的测试。** ext P5 用读数不同的两个 MiniMax 模型与一个目录外模型（钉版后目录里每个模型都有读数，且读数取自测试启动文档）；`visible-brand-copy.test.ts` 把退役的 `codepuppy_register` 拒绝文案按惯例记为 0 次；`naming-migration-map.ts` 增 `RETIRED_PLUGIN_TOOL_NAMES`，历史 `alpha_register` 仍迁移到 `codepuppy_register`，§12 对退役名改判「不在 `TOOL_TEXT` 里」；composer 模型用例的 `REMOTE_PRICING` 改从上游 V3 producer fixture 推。
24. 2026-12-03 · R1 审计 · **变体的 `reasoning` / `thinking` 子对象只认推理标量。** 一张表 `VARIANT_REASONING_SCALARS`（contracts-consumer）：严格层编译时用 `closeVariantReasoning` 把两个子对象收成闭合对象（vendor 字节不动，producer 校验同样收紧，真实生产方目录照常通过）；`catalogVariantOptions` 按同一张表重建子对象、空了丢掉。V4 仍走 Postel 读取，那一层的防线是投影。

可选项（不在本片，按需另立）：

- `catalog-channels.ts` 的手写 R2 校验器改用编译后的严格校验器。
- `shared/catalog-curation.ts` 的 `CATALOG_BASE_URL` 是签名目录内容里 URL 的身份常量（`:225` 用它与签名引用逐字比对），不是路由端点，本片不改。
- BYOK `context_window` 进入引擎上限，属 V4/AC-01 切片。

## #1896 ModelCatalogV3→V4 单路径硬切与真实模型上限（ADR-037 独立代际切换）

- 依据：
  - [alpha-code#1896](https://github.com/impharaon/alpha-code/issues/1896)（票面的能力清点表即 ADR-037 决策 3 的清点；本片实读后的坐标订正见下方「能力清点订正」）。
  - [规格 v1 @ ce13523545f5f9d0981892be25fb094ec958bd2f](https://github.com/impharaon/alpha-work/blob/ce13523545f5f9d0981892be25fb094ec958bd2f/docs/specs/desktop-cloud-standardization/spec.md) 的 AC-01（真实窗口与输出上限、输出不越过剩余余量）与 AC-03（`ModelCatalogV4` 展示层 Postel 读取）。
  - [设计 @ 同一提交](https://github.com/impharaon/alpha-work/blob/ce13523545f5f9d0981892be25fb094ec958bd2f/docs/specs/desktop-cloud-standardization/design.md) 的 §2 前两行、§4「API」第 3 项与「数据」、§5 第 5 项、§8 Phase 1、§10 D-06..D-10。
  - [ADR-037](../../../.claude/rules/adrs/ADR-037-engine-generation-switch-is-its-own-change.md)、[ADR-039](../../../.claude/rules/adrs/ADR-039-model-catalog-v2-hard-cut.md)。
  - 契约钉点：`impharaon/alpha-platform@562d806df8a5dd24c5faccf3584001c1e5c1a7f1`（alpha-platform#652：`GET /v1/models` 只发 V4、根上带 `edition`、新增 `contracts/v4/fixtures/invalid/v3-shaped-catalog.json`）。与 `989d7ec` 相比，锁内只有 `contracts/v4/model-catalog.schema.json` 与 `contracts/v4/fixtures/producer/model-catalog.json` 变了（`edition`），`contracts/v2/*` 与 `byok-catalog.json` 字节未变，随包 BYOK v7 引导目录不动。
  - 实现起点：`alpha-code@faf3986384`。
- 核对：2026-12-03 orchestrator (agy / Gemini 4 Carbon High) 核对通过（AC-01、AC-03、ADR-037、ADR-039 及 D-15 核实一致）

本节只安排本仓的顺序与证明，契约与失败边界以所链设计为准。**不在本切片**：

- 原生云工具、退役 `mcp.servers["codepuppy"]` / `CODEPUPPY_MCP_TOKEN` 与收窄出网围栏（#1897，按 ADR-037 另成 PR）。
- 目录零重启热更新与离线平台种子（设计 §8 Phase 3，AC-04）。本片**不新增随包平台目录**：`#1556` AC1 已删除随包平台清单，现行启动路径（`codepuppy-live-allowlist.ts` `readCatalogSnapshot` → `pinAppliedCatalog`）在没有有效快照时平台段为空，不读任何种子。
- 平台侧 `GET /v1/models` 部署与桌面发包的同窗口切换（票面「集成/验收依赖」）。
- 任何界面改动（票面「界面影响：无」）。

不改上游文件：`packages/core` 只被 ext 以只读 import 消费（`@opencode/core/session/model-request` 的 `outputLimit`、`@opencode/core/util/token` 的 `Token.estimate`，包导出为 `./*` 通配），north-star 守卫应无新命中。

**能力清点订正**（票面写于 `#1895` 合入之前，坐标已漂移，结论不变）：① 凭证面在 `codepuppy-platform-models.ts:76-80`（经 `MainCloudHttpClient`，`platform_access` / `model.invoke` / optional）；BYOK 目录匿名拉取在 `catalog-refresher.ts`。② `seesImages` 在 `packages/ext/src/plugin.ts:248`，读 `model-facts.ts:64` 的 `capabilities.input`。③ 余量覆盖在 `plugin.ts:384-401`：平台节点 `delete event.options.maxTokens`，BYOK 经 `byok-output-cap.ts` 无条件抬到 bootstrap 读数。④ 引擎投影在 `codepuppy-models.ts:361`，`#1894` 之后是 `limit: { context: 128_000, output: 0 }`，不再是票面写的 `{ 0, 0 }`。⑤ 缓存：`codepuppy-live-allowlist.ts:88-106` 的 `isValidCatalogSnapshot` 是 LKG 与已应用目录两处读回的唯一判据。⑥ 审批面：无。

**输出余量的落法**（设计 §5 第 5 项 `Math.min(cap, Math.max(1, contextWindow - estimatedInputTokens))`）：引擎在 `context` / `compaction` 两类请求里已按剩余窗口算好 `maxTokens`（`packages/core/src/session/model-request.ts:95-103` `outputLimit`，`:297-299`），`generate` / `title` 不给值、走供应商默认。ext 不再删除也不再无条件抬高，只做一件事：对目录给了真实输出上限的模型（`limit.output > 0`，即平台与 BYOK；自定义节点为 0 不碰），设引擎给的值为 `v`、引擎不看窗口时的值为 `r = outputLimit(limit)`：

- `v` 缺席（`generate` / `title`）⇒ 原样不动；
- `v < r` ⇒ 引擎已按剩余窗口收窄，原样保留；
- 否则 ⇒ `maxTokens = max(v, min(limit.output, max(1, limit.context − estimatedInputTokens)))`，`estimatedInputTokens` 用引擎同一个 `Token.estimate` 计本次请求的 system、messages 与工具定义。

后一条只在 `limit.output` 大于引擎自身上限 `OUTPUT_TOKEN_MAX = 256_000`（`model-request.ts:56`）时生效，保住 `SPEC-byok-output-limits` AC-01 与今天平台节点交给网关时已有的高于 256000 的输出能力，不新增上限。抬升读数改由注入的 `limit.output` 提供，同源于已应用 BYOK 目录，于是 bootstrap 里的 `byokOutputCaps` 读数没有读者，整条链在单元 4 删除。

### 改动

路径相对仓根。标“新”的文件只服务本切片。不引入新依赖。

**单元 1 — 钉版与生产入口单路径硬切（AC-03，ADR-037 切换本体）**

| 文件 | 改什么 |
| --- | --- |
| `packages/codepuppy-contracts-consumer/alpha-platform.lock.json`、`scripts/vendor-codepuppy-contracts.ts`（`UPSTREAMS` 平台条目，现 `:78-82`） | commit 改为 `562d806…`；删去 `contracts/v3/` 三条；加入 `contracts/v4/fixtures/invalid/v3-shaped-catalog.json`；V4 schema 与 producer fixture 的 sha 随钉点更新。 |
| `packages/codepuppy-contracts-consumer/vendor/alpha-platform/contracts/{v3,v4}/**` | 删除整个 `v3/`；`v4/` 由 vendor 脚本从钉点取字节刷新。 |
| `packages/codepuppy-contracts-consumer/scripts/generate-contract-types.ts`、`src/types.generated.ts`（生成物） | 去掉 `ModelCatalogV3` 条目后重新生成。 |
| `packages/codepuppy-contracts-consumer/src/decode.ts`、`src/contract-tiers.ts`、`src/types.ts`、`src/error.ts` | 从 `SCHEMAS`、`REFS`、`STRICT_CLOSED_CONTRACTS`、`ContractValues` 中删除 `ModelCatalogV3`；`EXPECTED_VERSION = { ModelCatalogV4: 4, ByokCatalogV2: 2 }`；`ModelVariants` 改从 `Gen.ModelCatalogV4` 派生；`ModelCatalogV4` 留在 `POSTEL_READ_CONTRACTS`，变体推理子对象的白名单仍由 ui-mac 的 `catalogVariantOptions` 投影承担（#1895 偏离记录 24）。注释同步。 |
| `packages/codepuppy-contracts-consumer/fixtures/consumers/alpha-code-1556/model-catalog-v3.json`（删）→ `alpha-code-1896/model-catalog-v4.json`（新） | 本仓的模型目录消费方钉样改为 V4：包装形状不变，`contract: "ModelCatalogV4"`，`consumer_version` 沿用当前出货版本，`value` 取钉点 V4 producer fixture 的 `value`。旧钉样里 9 个 id 已不在当前目录中。 |
| `packages/ui-mac/src/main/codepuppy-platform-models.ts` | `decodeJsonContract("ModelCatalogV4", …)`；语义拒绝的 `expected_version: 4`；每行多映射 `limits: { context: limits.context_window, output: limits.max_output_tokens }` 与 `imageInput: capabilities.image_input`，并写进快照。`edition` 取 V4 根。 |
| `packages/ui-mac/src/main/codepuppy-live-allowlist.ts`、`src/preload/types.ts`（`PlatformLiveModel`） | `CatalogSnapshotModel` 增 `limits`（两个正安全整数）与 `imageInput`（布尔）；`isValidCatalogSnapshot` 要求二者。于是 0.3.0 留下的 V3 LKG 与 V3 时代的已应用目录都由同一判据判无效，平台段为空，直到第一份 V4 刷新落盘后的下一次 fork；不删旧文件、不迁移（ADR-039 §2）。头部注释改为 V4。 |
| `packages/codepuppy-contracts-consumer/src/{contract-tiers,contracts,model-catalog-v2-consumer}.test.ts`、`scripts/vendor-lock-degradation.test.ts` | 见证明表 K1–K3。负例一律取上游的 `v4/fixtures/invalid/v3-shaped-catalog.json`，不手写替身。 |
| `packages/ui-mac/src/main/codepuppy-platform-catalog.cases.ts`（PR 层）、`models-catalog-v2.wiring.cases.ts`（ADR-039 §4 生产入口闸，场景层）、`codepuppy-live-allowlist.test.ts` | 见证明表 G1–G4。`subprocess-cases.test.ts` / `subprocess-cases.scenario.test.ts` 只同步条数与标题。 |
| 夹具路径机械同步：`packages/ui-mac/src/main/{codepuppy-models.test,catalog-refresher.cases,engine-config-fence.engine.cases,image-input-capability.engine.cases,release-prep.test,shipped-version-propagation.test}.ts`；`test-component/effective-catalog.fixture.ts`；`test-visual/{pages,main}.tsx`；`src/renderer/codepuppy-ui/tooltip.browser.test.ts` | `contracts/v3/fixtures/producer/…` → `contracts/v4/…`；快照写入映射补 `limits` / `imageInput`；consumer pin 路径换新。判据不改。 |
| `.claude/rules/adrs/ADR-039-model-catalog-v2-hard-cut.md` | 追加带日期的修订段：登记 `#1556` 的 V2→V3（当时未记）与本片的 V3→V4；两次都是同一 `GET /v1/models` 路径的单路径硬切，无双读、无旧缓存迁移；V4 归 Postel 读，变体防线在投影；能力清点与反向变红证据指向 #1896 PR。`last_reviewed` 更新。 |
| `scripts/old-name-exceptions.tsv` | 只按守卫 `--list` 同步本单元触及文件的条数（新 consumer pin 目录名会命中外部锚点层）。 |

**单元 2 — 真实窗口、输出上限与看图能力进引擎（AC-01 投影）**

| 文件 | 改什么 |
| --- | --- |
| `packages/ui-mac/src/shared/codepuppy-model-types.ts` | `PlatformModel` 增 `limit: { context; output }` 与 `imageInput`；`ByokProvider` 增逐模型 `limits`（与现有 `imageInput` 映射同形）。 |
| `packages/ui-mac/src/main/codepuppy-live-allowlist.ts`（`projectPlatformModels`） | 投影带出快照的 `limits` 与 `imageInput`。 |
| `packages/ui-mac/src/main/codepuppy-models.ts` | `projectByokProviders` 取 `context_window` / `max_output_tokens`；`InjectedModel` 与 `V1Model` 增 `limit`；平台段 `modalities: inputModalities(m.imageInput)`（替换 `:225` 的恒 `false`，取生产方的 `capabilities.image_input`；钉点里平台行全部为 `false`，与网关聊天入口拒收图片一致）；`engineModel` 写 `limit: model.limit ?? { context: CONSERVATIVE_CONTEXT_WINDOW, output: 0 }`，保守窗口只留给没有目录上限的自定义节点（`#1894`）。 |
| `packages/ui-mac/src/main/codepuppy-models.test.ts` | `#1894` 那条（`:329`）改为断言真实值；`:1272-1276` 自定义节点保持保守值。见 L1。 |
| `packages/ui-mac/src/main/image-input-capability.engine.cases.ts`、`engine-cases.test.ts` | 同一台真引擎加 L2：`GET /api/model` 的 `limit` 逐模型等于目录值。`engine-cases.test.ts` 只同步条数与标题。 |
| `packages/ui-mac/src/main/engine-explicit-config.ts`（视 L2 结果） | 仅当真引擎显示 models 底表的 `limit: { 0, 0 }` 盖过内联值时，在 `governedModelsBase` 写同一份 `limit`；否则不动。 |

**单元 3 — 插件输出预算不越过剩余窗口（AC-01 余量）**

| 文件 | 改什么 |
| --- | --- |
| `packages/ext/src/output-budget.ts`（新）、`output-budget.fast.test.ts`（新） | 纯函数 `fitOutputBudget({ limit, current, estimatedInputTokens })`，按上方「输出余量的落法」三条；`r` 调 `@opencode/core/session/model-request` 的 `outputLimit`，不复制引擎常数。 |
| `packages/ext/src/model-facts.ts` | `ModelFacts` 增 `limit`（取自 `context.model.list()` 的模型）。 |
| `packages/ext/src/plugin.ts:384-401` | 两条腿换成一次 `fitOutputBudget`；`estimatedInputTokens` 用 `Token.estimate`；删去 `platformOutputCap` 与 `byokOutputCap` 的 import 与调用。 |
| `packages/ext/src/platform-output-cap.ts`、`platform-output-cap.test.ts` | 删除 `platformOutputCap` 与它的用例，只留平台凭据头在用的 `isPlatformProvider`；文件头注释改写。 |
| `packages/ext/src/plugin-host.test.ts` | 改写 P5 两条，以及「权威 · 压缩请求的组装」「权威 · 起标题请求的组装」两条（共用 `assembledOn`，`:393-449`）里「平台节点不发 maxTokens」的断言，见 O1、O3。 |
| `packages/ui-mac/test-component/codepuppy-engine.ts`、`packages/ui-mac/src/main/image-input-capability.engine.cases.ts` | 模型桩的 `requests` 多记一项 `maxTokens`（请求体 `max_tokens`）；同一台真引擎加 O4。 |
| `docs/architecture/codepuppy-authority-registry.json`（`l1r-output-caps`） | 改 `decision` 为「平台与 BYOK 请求带目录真实输出上限，只在引擎没有按剩余窗口收窄时向上贴近 `min(上限, 窗口 − 估算输入)`；自定义节点保持上游值」；`mechanism` 指向 `packages/ext/src/output-budget.ts`；`tests` 换成 O1、O4 的用例名；`note` 记 #1896 与设计 §5 第 5 项。这是同一项权威换握法，不是退役（ADR-048 决定 3）。 |

**单元 4 — 退役 `byokOutputCaps` 读数链（仅删除）与文档**

| 文件 | 改什么 |
| --- | --- |
| `packages/ext/src/byok-output-cap.ts`、`byok-output-cap.test.ts`（删） | 读数由注入的 `limit.output` 取代，同源于已应用 BYOK 目录。 |
| `packages/util/src/codepuppy-bootstrap.ts`、`codepuppy-bootstrap.test.ts`；`packages/ui-mac/src/main/codepuppy-bootstrap-build.ts`、`codepuppy-bootstrap-build.test.ts`；`byok-adapters.ts`（`byokOutputCaps`）；`test-component/codepuppy-bootstrap-fixture.ts`；`byok-catalog-adopt.cases.ts` | 删除 `byokOutputCaps` 字段、构建与夹具。同一构建内由 main 写、sidecar 读，无跨版本读者。`byok-catalog-adopt.cases.ts:59` 断言「采纳后的目录产出这些读数」，改为断言 `projectByokProviders(result.catalog)` 的逐模型 `limits`（同一组值）；「每个目录模型都有上限」由 `ByokCatalogV2` 必填 `max_output_tokens` 的严格解码承担（`SPEC-byok-output-limits` AC-03）。 |
| `docs/contracts/platform-integration.md`、`docs/contracts/byok-availability.md:141`、`docs/runbooks/model-catalog-updates.md` | V3→V4、钉点与锁内文件清单；运行手册的「平台模型清单尚未获取」排障条补上「升级后旧 V3 缓存失效」。 |
| `scripts/old-name-exceptions.tsv` 等台账 | 只同步被删文件的条目，按各守卫自己的 `--list` 核对。 |

### 顺序

1. **单元 1。** 先在 `faf3986384` 的生产代码上落 G1–G3 与 K2 的新断言，记下实际失败（V4 响应被 V3 严格解码拒为 `contract-incompatible`；V3 形状响应被接受；旧 V3 LKG 仍被当作有效快照）。再改钉版、vendor、生成器、解码与分级、生产入口、快照判据、consumer pin、路径同步和 ADR-039 修订。相关检查：
   - contracts-consumer 四份测试与 `check:vendor`；
   - `codepuppy-live-allowlist.test.ts`，以及 `subprocess-cases.test.ts` 中 `codepuppy-platform-catalog` 一条；
   - 路径同步宿主与 `release-prep`、`shipped-version-propagation`；
   - contracts-consumer 与 ui-mac 的 typecheck。
   单元结束时按名跑一次 ADR-039 §4 的生产入口闸：`subprocess-cases.scenario.test.ts -t "models-catalog"`。它属场景层（同文件有 `#1500` 的真实 8 秒超时用例），本片只跑这一次。
2. **单元 2。** 先让 L1、L2 在单元 1 的树上表达期望并记录失败（平台、BYOK 均为 `128_000 / 0`）。再改类型、投影与引擎模型。相关检查：`codepuppy-models.test.ts`，`engine-cases.test.ts -t "image"`，ui-mac 与 ext 的 typecheck。L2 若显示底表盖过内联值，同一单元改 `engine-explicit-config.ts` 并在偏离记录登记。
3. **单元 3。** 先写 O1–O4，在单元 2 的树上记录失败（平台 `maxTokens` 被删；BYOK 被抬到读数、越过收窄值）。再落 `output-budget.ts`、`plugin.ts`、`model-facts.ts`、`platform-output-cap.ts` 与登记册。相关检查：`output-budget.test.ts`、`platform-output-cap.test.ts`、`plugin-host.test.ts -t "P5|请求的组装"`、`packages/ext/src/policy/authority-registry.test.ts`、`engine-cases.test.ts -t "image"`，以及 ext 的 typecheck。
4. **单元 4。** 删除读数链，同步台账与文档。相关检查：`codepuppy-bootstrap.test.ts`、`codepuppy-bootstrap-build.test.ts`、`subprocess-cases` 中 `byok-catalog-adopt` 一条、`plugin-host.test.ts -t "P5"`，以及 util、ext、ui-mac 的 typecheck。随后用 `grep` 两条独立检索轴核对残留为 0（`byokOutputCaps` 与 `byok-output-cap`，`ModelCatalogV3` 与 `contracts/v3/`），文档与已归档计划中的历史引用除外。
5. **反向变红（一次性，结果写进 PR，ADR-037 决策 4 第 4 条）。** 在 `/tmp` 下另克隆一份并 `git checkout -q --detach faf3986384`，**生产代码取起点**；把最终提交的 G1–G4、L1–L2、O1–O4 测试文件，以及它们读的新夹具（`v4/fixtures/invalid/v3-shaped-catalog.json`、新 consumer pin、刷新后的 V4 fixture）用 `git show <final>:<path> > <path>` 覆盖过去，再跑这些用例，记录每条的红法。第二步在最终树的同一临时克隆里，只把 `packages/ext/src/plugin.ts` 换回起点版本，O1 与 O4 必须变红。临时克隆用字面路径删除。

每个单元结束时提交一次：只跑上面列出的相关检查与受影响包的 typecheck；最后用 `affected-tests --list` 核对范围。不跑全门、不跑整包。不推送、不开 PR、不合并。

预计规模：L（一个 PR，四个提交单元，每个单元不超过 15 个实质文件）。预计时间：单元 1 约 60 分钟（含一次约 3 分钟的场景闸），单元 2 约 35 分钟，单元 3 约 45 分钟，单元 4 约 30 分钟，反向变红约 15 分钟。

### 风险

1. **升级后的首个会话平台段为空。** 0.3.0 留下的 V3 LKG 失效，又没有随包平台种子；刷新成功不触发换代（`#1555`），要等下一次 fork 才生效。这与今天的新装机首个会话相同，不是新增状态类。离线种子与零重启应用归 Phase 3（AC-04）。本片用 G3 钉住「失效而不是半真读取」，并在回执中交编排器判断是否把 Phase 3 提前。
2. **发布窗口。** 平台切到 V4 后，0.3.0 桌面会把 V4 判为契约不兼容并保留旧 LKG（`#681` 语义）。桌面新包在平台部署之前发出，则平台段为空并亮 Banner（ADR-039「后果」同型）。发布顺序归集成依赖，本片不加双读。
3. **引擎合并内联 `limit` 与 models 底表 `limit: { 0, 0 }` 的先后。** 这一点从未在真引擎上验证过：`#1894` 只在投影层断言。L2 会暴露；改法见单元 2 末行。
4. **插件的输入估算偏低。** 只影响 `limit.output > 256_000` 且接近窗口满的那一次抬升；引擎已按剩余窗口收窄的值（`v < r`）从不被调高。真实窗口进引擎后自动压缩恢复，通常先压缩、后到达这个状态。O1 用一次 `v < r` 的样本钉住「不调高」。
5. **两份规格的措辞。** `SPEC-byok-output-limits` AC-01 写的是「等于实测最大值」，新规格 AC-01 要求「不超过剩余余量」。长上下文下按较新的已批规格；短上下文下二者一致。登记为规格修订观察项，不改那份规格。
6. **V4 走 Postel 后变体子对象是开放的。** 防线是 `catalogVariantOptions` 投影；G4 从生产入口证明夹带的路由或凭据键到不了引擎配置。
7. **consumer pin 换名。** `release-version.ts` 按目录枚举钉样，`release-prep.test.ts` 与 `shipped-version-propagation.test.ts` 列了字面路径；漏改会在单元 1 的相关检查里红。
8. **`old-name-exceptions.tsv` 要求精确条数。** 每个触及的文件都要同步，按守卫自己的 `--list` 核对，不手估。

### 证明

以下名称是实施时要落实的检查项，不表示本次 PLAN 已运行或通过。`.cases.ts` 一律只由同名或登记的 `.test.ts` 宿主运行。

| AC / 证据项 | 测试/证据 | 层与运行时机 | 缺少行为为什么会失败 |
| --- | --- | --- | --- |
| AC-03 · K1 钉版 | `vendor-lock-degradation.test.ts` 与 `check:vendor`：平台锁 commit 为 `562d806…`；锁内无 `contracts/v3/`；含 `v4/fixtures/invalid/v3-shaped-catalog.json`；逐文件 sha 与 `git show <pin>:<path>` 一致；生成类型无漂移 | fast：受影响 PR 与夜间 | 留着 v3、漏钉负例或哈希不符，集合断言与比对会失败。 |
| AC-03 · K2 单一代际 | `contract-tiers.test.ts`：`CONTRACT_NAMES` 不含 `ModelCatalogV3`；`ModelCatalogV4` 在 Postel 集；上游 V3 形状负例被 V4 解码拒绝，`expected_version: 4`、`received_version: 3` | fast | 留着 V3 条目，或 `EXPECTED_VERSION` 缺 V4，相应断言失败。 |
| AC-03 · K3 Postel | 同宿主：V4 producer 值加未知顶层、行级、`limits`/`capabilities` 内字段仍能解码；缺 `limits` 或 `schema_version: 3` 仍被拒 | fast | 未进 Postel 集时未知字段会抛；改写过宽时错版本也会通过。 |
| AC-03 · G1 生产入口正向 | `codepuppy-platform-catalog.cases.ts`（`#681` 那组改为 V4）：V4 producer 值经 `syncLiveAllowlist` → LKG → `pinAppliedCatalog` → `getEffectiveCatalog`，basis、双倍数、`display` 逐字段保留；磁盘快照每行带 `limits` 与 `imageInput`，值等于 wire | integration（子进程）：受影响 PR 与夜间 | 入口仍解码 V3 时 V4 响应整份被拒、LKG 不写。 |
| AC-03 · G2 生产入口反向 | 同宿主与 `models-catalog-v2.wiring.cases.ts`：同一入口喂上游 V3 形状负例，结果是 `contract-incompatible`，contract-health 记 `model-catalog`、期望 4、收到 3；LKG 不写；已有 V4 LKG 字节不变 | integration；wiring 文件属场景层，单元 1 末按名跑一次 | 把入口退回 V3，V3 响应被接受、断言红。这就是 ADR-039 §4 的持久负闸。 |
| AC-03 · G3 旧缓存卫生 | 同宿主：磁盘上放一份 0.3.0 形状的 V3 LKG 与已应用目录（取 V3 负例的行，按旧映射写入），`readCatalogSnapshot`、`readAppliedPlatformSnapshot` 都为 null；picker 为 `static`；引擎配置平台段为空；下一次 V4 刷新覆盖它 | integration | 判据不要求 `limits` 时旧缓存被当成有效读回，平台模型带着 `128_000 / 0` 进引擎。 |
| AC-03 · G4 变体防线 | 同宿主：V4 响应在 `display.variants.*.reasoning` / `thinking` 里夹带 `apiKey`、`baseURL`、`headers`，经生产入口与 `engineModelConfig(buildCodePuppyModelConfig(…))` 后，引擎配置的 `settings` / `body` 不含这些键，`reasoningEffort` 等白名单标量保留 | integration | 去掉 `catalogVariantOptions` 投影时这些键会进引擎请求设置。 |
| AC-01 · L1 投影 | `codepuppy-models.test.ts`：`engineModelConfig` 中平台每个模型 `limit` 等于快照行的两个值、`capabilities.input` 由 `imageInput` 决定；BYOK 每个模型等于 v7 引导目录的两个值；自定义节点仍是 `128_000 / 0` | fast | 恒写保守值，或漏接 BYOK，逐模型对比会失败。 |
| AC-01 · L2 真引擎上限 | `image-input-capability.engine.cases.ts`：同一台生产注入的真引擎，`GET /api/model` 逐个注入模型的 `limit` 等于目录值，平台与 BYOK 都不出现 0 或 128000；手段自证：同一份注入去掉内联 `limit` 后结果变化 | integration（真引擎）：受影响 PR 与夜间 | 底表盖过内联值，或投影没写 `limit`，引擎读到的仍是 0 或保守值。 |
| AC-01 · O1 钩子层余量 | `plugin-host.test.ts`（改写 P5）：平台与 BYOK 模型在 `context` / `compaction` 上，`v < r` 时原样保留；`v = r` 且 `limit.output > 256000` 时抬到 `min(limit.output, 窗口 − 估算)`；自定义节点与 `title` / `generate` 不动；反向臂：不装 ext 时等于引擎值 | integration（真插件宿主）：受影响 PR 与夜间 | 旧实现会删除平台 `maxTokens`，或把 BYOK 抬过收窄值，断言失败。 |
| AC-01 · O2 纯函数边界 | `output-budget.fast.test.ts`：三条规则与边界（窗口 ≤ 估算 ⇒ 1、`limit.output = 0` ⇒ 不动、`current` 非数 ⇒ 不动） | fast | 规则缺失或边界写反，对应用例失败。 |
| AC-01 · O3 压缩与起标题请求组装 | `plugin-host.test.ts` 的「权威 · 压缩请求的组装」「权威 · 起标题请求的组装」：「平台节点不发 maxTokens」改为「平台节点的 `maxTokens` 不被删除」；反向臂不变 | integration | 保留删除时断言失败。 |
| AC-01 · O4 真引擎请求 | `image-input-capability.engine.cases.ts`：真引擎加真 ext，经会话 API 发一句，模型桩收到的 `max_tokens`：大窗口平台行 `deepseek-v4-flash`（`384000 > 256000`）短提示时等于 384000；把一行改成小窗口（窗口 40000、上限 30000）配长提示时小于 30000，且 `max_tokens + ⌈字符数 / 4⌉ ≤ 40000`；手段自证：去掉注入的 `limit` 后小窗口那条变成 32000 | integration（真引擎）：受影响 PR 与夜间 | 旧 ext 会删除平台 `max_tokens`（缺席）；没有真实上限时引擎回落 32000 或 256000。 |
| 权威保持 · A1 | `authority-registry.test.ts`：`l1r-output-caps` 仍在役，机制文件与测试名都存在 | fast | 漏改登记册时找不到旧测试名或旧机制函数，变红。 |
| ADR-037 · R0 反向变红 | 顺序第 5 步的一次性记录（命令与每条失败断言），写进 PR 正文 | one-time | 不是常驻测试；G2 是同一反向的持久版本。 |

### 偏离记录

1. 2026-12-03 · PLAN · **不新增随包 V4 平台种子。** 派单写「如现行离线 / 启动路径需要，提供或更新随包 V4 种子」。实读现行路径不读任何平台种子：`#1556` AC1 已删除随包平台清单，`readCatalogSnapshot` 为 null 时平台段为空。离线种子归设计 §8 Phase 3（AC-04）。
2. 2026-12-03 · PLAN · **设计 §5 第 5 项公式的落法。** 只在引擎没有按剩余窗口收窄时生效，收窄判断用引擎导出的 `outputLimit`，估算用引擎的 `Token.estimate`，ext 不另持一份常数（见上方「输出余量的落法」）。下限沿用公式的 1，引擎自身的 1024 下限只作用于它自己算出的值。
3. 2026-12-03 · PLAN · **整代退役 V3。** 删除 V3 的 vendor、解码条目、生成类型与本仓的 V3 consumer pin；V3 负例只取钉点的 `v4/fixtures/invalid/v3-shaped-catalog.json`。`#1895` 偏离记录 7 已写明 V3 由本票整代退役。
4. 2026-12-03 · PLAN · **退役 `byokOutputCaps` 读数链。** 派单未点名；但它是 BYOK 越过余量的那条腿，真实 `limit.output` 进引擎后已无读者。按「旧行为与测试同改」在单元 4 单独删除，不与单元 3 的新逻辑混在一个提交里。
5. 2026-12-03 · PLAN · **ADR 落点。** 不另立新 ADR，在 ADR-039 追加修订段（ADR-037 决策 2 第 3 条允许「显式引用一条已 accepted 的 ADR」；V3→V4 是 ADR-039「后果」里预定的「新 generation」）。
6. 2026-12-03 · 单元 3 · **ext 镜像引擎的 256000，不 import `outputLimit`。** 「输出余量的落法」原写 `r` 调 `@opencode/core/session/model-request` 的 `outputLimit`。实测把它 import 进预打包的 ext（ADR-006，依赖全部内联），bundle 从 3.5 MB 涨到 10.6 MB，会话运行时连同其 Effect 服务被整份打进插件。改为在 `output-budget.ts` 镜像这一个常数（`ENGINE_OUTPUT_TOKEN_MAX`）；`output-budget.test.ts` 的漂移闸对多个上限逐值比对引擎真实的 `outputLimit`，引擎改了上限即红，引擎仍是唯一权威。`Token.estimate` 照计划 import（663 字节）。
7. 2026-12-03 · 单元 3 · **同步 ADR-047 的权威摘要行。** 该表注明「以登记册为准」；`l1r-output-caps` 登记换握法后，摘要行同改，避免留下过期副本。
8. 2026-12-03 · R1 审计 · **输入估算按 UTF-8 字节，并沿用引擎的估算误差与余量。** 审计（agy / gemini-4-carbon，Major）指出：按字符 / 4 会把一个中日韩文字算成 0.25 token，又缺引擎 `outputLimit` 的 `ESTIMATE_ERROR = 0.15` 与 `WINDOW_HEADROOM = 0.01`；百万窗口、943,718 上限的模型遇到约 18 万字中文对话时会拿满上限，输入加输出越过窗口。改为 `windowRoom = min(上限, max(1, ⌊窗口 × 0.99⌋ − ⌈估算 × 1.15⌉))`，估算取 UTF-8 字节 / 4；两个常数与 256000 一样镜像，由 `output-budget.fast.test.ts` 与引擎 `outputLimit` 逐值比对。`packages/ext/src/plugin.ts` 里的抬升改为在请求组装、诊断与输出风格之后登记，它们追加的 system 文字计入估算。
9. 2026-12-03 · R1 审计 · **测试分层与读取声明。** `output-budget.test.ts` 改名 `output-budget.fast.test.ts`（纯内存，归 fast 层）；`.gate-tests` 里 `model-catalog-v2-consumer.test.ts` 的 `reads` 从 `alpha-code-1556/**` 改为 `alpha-code-1896/**`，V4 consumer pin 变动时选中该测试。非登记册锚定的 `describe` 标题去掉票号。
10. 2026-12-03 · 收口 · **补登记单元 1–4 随改、未进上方改动表的文件。** 都是 V3→V4 与 limits 进引擎的直接连带，没有改动表之外的新行为：
    - 契约消费包（单元 1，单一代际的解码与类型）：`packages/codepuppy-contracts-consumer/src/contract-tiers.ts`、`packages/codepuppy-contracts-consumer/src/error.ts`、`packages/codepuppy-contracts-consumer/src/types.ts`、`packages/codepuppy-contracts-consumer/src/types.generated.ts`（`check:vendor` 重生）、`packages/codepuppy-contracts-consumer/scripts/vendor-codepuppy-contracts.ts`（平台条目改钉 `562d806`、去 v3、加负例），以及新 consumer pin `packages/codepuppy-contracts-consumer/fixtures/consumers/alpha-code-1896/model-catalog-v4.json`。
    - 主进程与类型（单元 1–2）：`packages/ui-mac/src/preload/types.ts`（契约失败的代际注释改 V4，平台行加 `limits` / `imageInput`）、`packages/ui-mac/src/main/codepuppy-models.json`（`_note` 改述 V4）。
    - 测试与夹具（单元 1–4，取 V4 producer 行或注释改 V4，断言含义不变）：`packages/ui-mac/test-component/effective-catalog.fixture.ts`、`packages/ui-mac/test-component/codepuppy-bootstrap-fixture.ts`（单元 4 删 `byokOutputCaps`）、`packages/ui-mac/test-component/codepuppy-composer-model.cases.ts`、`packages/ui-mac/test-component/new-session-workspace.cases.ts`、`packages/ui-mac/test-component/session-second-send.cases.ts`、`packages/ui-mac/test-component/use-projects.cases.ts`、`packages/ui-mac/src/main/codepuppy-reasoning-badge-parity.engine.cases.ts`、`packages/ui-mac/src/main/codepuppy-reasoning-badge-parity.test.ts`、`packages/ui-mac/src/renderer/codepuppy-ui/model-picker-core.test.ts`（AC1 由快照构造 OpenRouter 路由行）、`packages/ui-mac/src/renderer/codepuppy-ui/tooltip.browser.test.ts`、`packages/ui-mac/test-visual/main.tsx`、`packages/ui-mac/test-visual/pages.tsx`（视觉夹具改读 V4 producer）。
    - 文档（单元 1、3、4）：`.claude/rules/adrs/ADR-047-opencode2-engine-generation.md`（偏离 7 的权威摘要行）、`docs/README.md`（索引重生）、`docs/runbooks/distribution.md`（consumer pin 路径）、`docs/contracts/byok-availability.md`（窗口与输出上限随条目进引擎）。
11. 2026-12-03 · PR 门 · **门内四项失败的修正。** ① `packages/ext/src/context-injection.test.ts`：偏离 8 把输出预算单独登记在诊断与输出样式之后，四条请求钩子各多一个共用回调；② 的不变量改为 context 9 个、其余各 2 个（组装器 + 输出预算），并钉住输出预算排在组装器之后、MCP 别名之前。② `packages/ui-mac/src/main/server.test.ts`：`#1555` AC1 预置的平台快照补 `limits` / `imageInput`（V3 形状被 `isValidCatalogSnapshot` 判无效）。③ `packages/ui-mac/src/main/main-build-contract.test.ts`：节点入口用例改用私有 packaged-engine 夹具，不再复制门并行期间被引擎构建测试删改的共享 `dist-engine/assets`（`ENOENT lstat`）。④ `packages/ui-mac/src/engine-adapter/fixtures/*.json`：ext 源码变了，按 `packages/ui-mac/test-fixtures/engine-adapter-sampler/sample.ts` 重采，`fixture-identity.test.ts` 钉的源码身份随之更新。

可选项（不在本片）：

- 把 `models-catalog-v2.wiring.cases.ts` 中 `#1500` 的真实计时用例拆到场景层，让 ADR-039 §4 的 IPC 入口闸进入 PR 层。
- `platform-output-cap.ts` 只剩 `isPlatformProvider`，可并入 `platform-credential-header.ts` 后删文件（改名会触及 `old-name-exceptions.tsv`）。

## #1897 原生云工具与桌面云 MCP 退役（ADR-037 独立代际切换）

- 依据：
  - [alpha-code#1897](https://github.com/impharaon/alpha-code/issues/1897)。
  - [规格 v2 @ a429b7056b48f7c994e50892e93529cecd4d02a4](https://github.com/impharaon/alpha-work/blob/a429b7056b48f7c994e50892e93529cecd4d02a4/docs/specs/desktop-cloud-standardization/spec.md) 的 AC-02、AC-08、AC-09、AC-10。
  - [设计 @ 同一提交](https://github.com/impharaon/alpha-work/blob/a429b7056b48f7c994e50892e93529cecd4d02a4/docs/specs/desktop-cloud-standardization/design.md) 的 §4「API」第 6–9 项（D-11、D-12、D-16、D-18）、§4「配置」中 `CODEPUPPY_MCP_*` 的退役行、§5 第 6、11、12 项、§6 v2 各行、§8 Wave D 桌面行、§10 留档第 4 行。
  - [ADR-037](../../../.claude/rules/adrs/ADR-037-engine-generation-switch-is-its-own-change.md)、[ADR-041](../../../.claude/rules/adrs/ADR-041-tool-identity-ledger.md)、[ADR-046](../../../.claude/rules/adrs/ADR-046-web-tools-two-legs-account-routing.md)、[ADR-048](../../../.claude/rules/adrs/ADR-048-upstream-updates-never-regress-codepuppy-authority.md)。
  - 钉点：`impharaon/alpha-platform@f54a3ee2ed91c8260670e4da7121fc47b3735afd`（同步生图路由、`art_tool_` 产物、`/mcp` 工具表含 `image_generate`）；`impharaon/codepuppy-plugins@a72457f538fe556aa8890ab54a4705b99e1b89e7`（Tier 2 技能、`cloud-tasks` 删 `cloud:image`）。
  - 实现起点：`alpha-code@f80be5b8fb`。
- 核对：计划 `b4a08ac419` · orchestrator (agy) · pass

本节只安排本仓的顺序与证明，契约与失败边界以所链设计为准。**不在本切片**：

- 出网代理决策与下发、四市场中继回退、目录按通道整组推进（#1898）。不改 `network-egress-upstream.ts`、`plugin-sources.ts`、`remote-catalog.ts`、`catalog-refresher.ts`、`models-ipc.ts`。
- 平台侧路由与 `/mcp` 的 `image_generate`（alpha-platform）、Tier 2 技能正文（codepuppy-plugins#27）：本片只钉它们的产物。
- 同窗发版与生产探针（Wave F）。
- 不改上游文件。`packages/core/src/mcp/client.ts:533-535` 读 bootstrap 的 `cloudMcp`；util 的该可选字段保留，main 不再写它，那段分支休眠（见风险 5）。

### 只读档核对（设计 §10 留档第 4 行）

结论：**不需要 `SEAM-CHANGE-NEEDED`**。只读档不会自动放行付费云工具。依据：

- 分类：`classifyTool`（`packages/schema/src/codepuppy-tool-policy.ts:138-166`）改后，原生云工具归 `codepuppy-cloud` 类；`classDefaultState` 对非 builtin 一律给 `ask`。
- 交互档：只读档 `codepuppy-readonly`（`codepuppy-config-injection.ts:364-387`）写 `["plugin:*","ask"]`，`tool-policy-default` 只豁免 `plugin:*:<HUB_READ>`。于是 `catalogRules`（`packages/ext/src/policy/catalog.ts`）在不豁免时为付费工具追加一条 canonical `ask`，每次调用都先审批。
- 无人值守：`unattendedGateVerdict`（`packages/ext/src/policy/gate.ts:336-348`）读的是解析器的类默认，不读档位豁免。

| 档位 | 付费云工具（`cloud_dispatch`、`cloud_image_generate` 等） | 只读状态（`cloud_account_status`、`cloud_status`、`codepuppy_access`） |
| --- | --- | --- |
| 交互只读 `codepuppy-readonly` | 每次询问（`plugin:*` ask，类默认不豁免）；`cloud_image_generate` 写盘前先问 | 今天询问；本片加豁免后直接执行 |
| 请求审批 `codepuppy-ask`（`:433`） | 询问 | 本片加豁免后直接执行 |
| 默认 build / 无沙盒（`:417`） | 直接执行，与今天同类的云 MCP 工具一致 | 直接执行 |
| 自动化只读 `codepuppy-automation`（`:334`） | `deny("readonly")` | 同样被拒：豁免不进无人值守判定。AC-09 只要求交互只读与请求审批放行，这里不放宽 |
| 自动化标准 `codepuppy-automation-standard`（`:460`） | 直接执行，与今天一致（`packages/ext/src/policy/unattended-policy.test.ts`「标准档默认询问的 MCP 工具直接执行,零 Asked」） | 直接执行 |

`:334`、`:460` 两处按设计照写豁免，在无人值守判定下不改变结果，由 P3 钉住。

### ADR-037 能力清点（决策 3 六轴）

| 轴 | 新代次（原生插件工具 → `hubBridge` → 主进程 HTTP）是否具备 | 证据 |
| --- | --- | --- |
| 凭证面 | 具备 | `MainCloudHttpClient` 按 `RoutePurpose` 取 `platform_access`（`main-cloud-http-client.ts:29,83-88`；`contracts-consumer/src/types.ts:42`）。旧代次是 MCP `Authorization: {file:CODEPUPPY_MCP_TOKEN}`（`cloud-sidecar-config.ts`）加 core 的受治理 fetch（`core/src/mcp/client.ts:533-535`）。用途分配：`/v1/tools/*` → `model.invoke`；作业 → `cloud.dispatch` / `cloud.read`；产物 → `artifact.read`；账户预检 → `account.read`。单元 2 首步用 `git show f54a3ee:packages/gateway/src/worker.ts` 逐路由核对，不符即记偏离。 |
| 工具运行时 | 具备 | ext 的 2.x 插件工具面（`packages/ext/src/plugin.ts:200-203`，`codemode: false` 先例 `codepuppy-tools.ts`）；执行跨进程走 parentPort 请求/回复（`hub-view.ts:498` 起，视频先例 `:558`）。 |
| 插件钩子挂载点 | 具备 | 插件工具与 MCP 工具同走 `execute.before` 唯一咽喉（`policy/gate.ts:2`）；显示快照 `policy/display.ts:19`；搜索开关今天挂在 `plugin.ts:292`。 |
| 事件/投影面 | **缺，本片补** | 时间线与卡片只认 `source:"mcp" && origin:"codepuppy"`（`cloud-facade-identity.ts`、`timeline-model.ts:812`、`cloud-run-core.ts:85`、`tool-card-model.ts:150-166,351-366`）。原生工具的 part 不会被认成云卡片。单元 3 用 `cloudFacadeOperationName` 统一。异步回流沿 `session.synthetic` 先例（`document-check.ts:62-67`、`document-host-bridge.ts:49,100`）。 |
| 持久化面 | 具备，两代同表 | 工具 part 都存在引擎会话里，快照在 `state.metadata.codepuppyDisplay`；产物在 `.codepuppy/runs/<id>/`（`cloud-run-tracker.ts:272`、`cloud-ipc.ts:82-118`）。不新增表、不迁移。 |
| 审批面 | **缺，本片补** | `classifyTool` 的 plugin 分支恒为 `"plugin"`，原生工具会落进随包扩展类；只读放行点不认它（`catalog.ts:72`、`plugin.ts:581`、`codepuppy-config-injection.ts:334-460`）。单元 1 补。 |

两项缺口都在单元 1、3 补上之后才退役旧路（单元 3）。决策 5 的入口枚举，最终树上全部只走新代次：

- 聊天 Agent 的模型工具调用；
- 定制中心 `CloudFormBox` 派发；
- 自动识图（`cloud-vision` 钩子）；
- 视频理解；
- Code Mode（原生工具 `codemode: false`，不进 Code Mode 目录）。

### 改动

路径相对仓根。标“新”的文件只服务本切片。不引入新依赖。

**单元 1 — 钉版、共享原语、身份与策略类、只读放行、ADR（AC-08、AC-09 地基）**

| 文件 | 改什么 |
| --- | --- |
| `packages/codepuppy-contracts-consumer/alpha-platform.lock.json`、`packages/codepuppy-contracts-consumer/scripts/vendor-codepuppy-contracts.ts`、`vendor/alpha-platform/**`、`packages/codepuppy-contracts-consumer/src/types.generated.ts`（重生）、`packages/codepuppy-contracts-consumer/scripts/generate-contract-types.ts`、`packages/codepuppy-contracts-consumer/src/decode.ts`、`packages/codepuppy-contracts-consumer/src/types.ts`、`packages/codepuppy-contracts-consumer/src/contracts.test.ts` | 改钉 `f54a3ee…`（偏离 10）。锁内变化只有 9 个文件：`alpha-wire-contracts.schema.json`、`artifact-descriptor.schema.json`、`cloud-pipeline-registry.json`、`cloud-pipelines.schema.json`、4 份 `fixtures/invalid/cloud-input-image-*.json`、`video-understanding.schema.json`、`mcp-legacy-tools-list.json`（新增 `image_generate`）。 |
| `packages/codepuppy-contracts-consumer/src/contract-tiers.ts` | `ImageGenerationResultV1` 进 Postel 集，与其余同步工具结果同级；输入 `ImageGenerationInputV1` 由本仓生产，留严格集。 |
| `packages/ui-mac/resources/first-party-plugins.lock.json`、`packages/ui-mac/resources/catalog-v2/preinstall-seed.json` 与种子 ZIP（`packages/ui-mac/resources/catalog-v2/packages/package.core-skills-1be87330f65e369289e8c431463d0bc18da91bb8ce98a6fd4e38e991f35c9784.zip`） | 用 `bun scripts/sync-preinstall-seed.ts --release <tag>` 换到从 `a72457f` 构建的发布。**依赖**：该发布尚不存在（最新 `v2026.12.02.2` 落后一个提交），见风险 1。 |
| `packages/schema/src/codepuppy-cloud-tools.ts`（新） | `CLOUD_NATIVE_TOOLS`、`CLOUD_READ_ONLY_TOOLS`、`CLOUD_SERVICE_ORIGIN`、`CloudOperation`、`isCloudFacadeTool`、`cloudFacadeOperationName`、`RETIRED_MODEL_IDENTIFIERS`、`RETIRED_PERMISSION_KEYS`、`CloudToolFailureV1`、`CloudImageGenerate{Input,Result}V1`，逐字照设计 §4 第 6、8、9 项。文件名合 ADR-043 谓词。 |
| `packages/schema/src/codepuppy-tool-policy.ts`（`:138-166`） | `classifyTool` 的 plugin 分支：`codepuppy-cloud` 权威 ⇒ `"codepuppy-cloud"`，其余仍为 `"plugin"`（`#1578 AC5`）。 |
| `packages/ext/src/policy/identity.ts`（`:240` 附近） | 只在 `own`（随包清单 SHA 已核验）存在且 `CLOUD_NATIVE_TOOLS` 含 `technicalId` 时铸造：`origin: CLOUD_SERVICE_ORIGIN`、`codepuppy-cloud` 权威、`bindingId: "native:codepuppy-cloud"`、`APP_CLOUD_NATIVE_BINDING_DIGEST`、`readable: codepuppy:<name>`。`location` 取主进程推送的云主机（单元 2），未到时省略，显示「位置未知」（ADR-041 §4）。第三方插件同名工具拿不到 `own`，仍为 `not-asserted`。 |
| `packages/ext/src/hub-tools.ts`、`packages/ext/src/plugin.ts`（`:580-582`）、`packages/ext/src/policy/catalog.ts`（`:72`）、`packages/ui-mac/src/main/codepuppy-config-injection.ts`（`:334,385,417,433,460`） | 只读放行：`plugin:codepuppy-cloud:<CLOUD_READ_ONLY_TOOLS>`，以及与 `HUB_READ_ACTIONS` 同形的 `plugin:*:codepuppy_access`。付费工具不加。 |
| `.claude/rules/adrs/ADR-041-tool-identity-ledger.md`（`:41`、`:51-54`） | 带日期的修订段：新增「随包清单 SHA 核验 + `CLOUD_NATIVE_TOOLS` 命中」原生铸造路径，MCP 绑定铸造路径不变。不新增 source 或 authority kind，不回填历史。 |
| `.claude/rules/adrs/ADR-055-cloud-native-tools-generation-switch.md`（新）、`.claude/rules/DECISIONS.md` | ADR-037 决策 2 第 3 条要求的独立决策：桌面云能力从云 MCP 切到原生插件工具加主进程 HTTP；附本节的能力清点与入口枚举；反向变红证据指向 PR。DECISIONS 补一行。 |
| `docs/specs/desktop-cloud-standardization/plan.md`（frontmatter `summary`）、`docs/README.md` | 补 #1897 的一句摘要并重生索引（见偏离 1）。 |
| `packages/schema/test/codepuppy-cloud-tools.test.ts`（新）、`packages/ext/src/policy/identity.test.ts`、`packages/ext/src/policy/cloud-native-policy.test.ts`（新） | 判据 I1–I4、P3（P1、P2 见偏离 8）。 |

**单元 2 — 云能力就绪态、主进程原生云 RPC 与 ext 工具注册（AC-02、AC-08、AC-10）**

| 文件 | 改什么 |
| --- | --- |
| `packages/ui-mac/src/main/codepuppy-auth.ts`（`deriveState` `:277-299`、`publish` `:310`、`applyAuthEnv` `:359-397`） | 拆成 `routesPlatformModels`（只决定 `CODEPUPPY_BASE_URL`；为假时清除应用写入的那份）和 `CloudAccessState`（`ready \| recovering \| logged-out`，只看凭据与续期态，不看模式）。新增 `onCloudAccessChanged`；本单元仍照写 `CODEPUPPY_MCP_TOKEN`，单元 3 删。 |
| `packages/ui-mac/src/main/cloud-native-tools.ts`（新）、`packages/ui-mac/src/main/cloud-native-tools.test.ts`（新，偏离 17） | 主进程执行面，经 `MainCloudHttpClient`（`viaMainCloudHttp`）：<br>• 同步：`web_search`、`web_fetch`、`vision`、`decide`、`image_generate` 走平台源的 `/v1/tools/*`（`model.invoke`），`account_status` 走 `/v1/cloud/account-status`（`account.read`）。<br>• `cloud_image_generate`：经 `downloadCloudArtifactTo` 流式下载并校验 SHA-256，写到 `<project>/.codepuppy/runs/<artifact_id>/artifacts/image.png` 或解析到项目根内的 `output_path`（拒 `..`、绝对路径与符号链接逃逸）。校验失败不落目标路径。<br>• 异步：`cloud_dispatch` 受理即 `tracker.track({ directory, runId, origin: { sessionID, messageID, partID } })`（不经 `MainUploadService`，偏离 13）；`image-generation` kind 具名拒绝（N7）；`cloud_status`、`cloud_cancel` 直读或直写。<br>• 失败一律映射成 `CloudToolFailureV1`：`ApiErrorV1` 原样；本机未登录为 `not-authenticated` + `next: "codepuppy_access"`；网络或契约失败取客户端分类码并保留 `request_id`。 |
| `packages/ui-mac/src/main/main-cloud-http-client.ts` | `request` 的 `init.apiErrorDetail` 开关：拒绝正文里 `ApiErrorV1` 的 `message`、`retryable`、`request_id`、`allowance` 原样带出；错误码仍只经 `httpErrorCode` 判定。 |
| `packages/ui-mac/src/shared/cloud-native-bridge.ts`（新）、`packages/ui-mac/src/main/codepuppy-sidecar-messages.ts`、`packages/ui-mac/src/main/hub-view.ts`（parentPort 分发 `:498` 起） | 请求/回复 `codepuppy.cloud.call`（及 `.call.cancel`），严格解析，形状同 `shared/video-understanding.ts`。推送 `codepuppy.cloud.access`：`{ state, host? }`，ext 启动时拉一次（`access.get`）、变化时推。回流 `codepuppy.cloud.run-ready` 与三态回执 `…run-admission`（偏离 18）；宿主在接上时补推未受理的 run。 |
| `packages/ui-mac/src/main/cloud-ipc.ts`、`packages/ui-mac/src/main/ext-ipc.ts`、`packages/ui-mac/src/main/index.ts` | `cloud-ipc.ts` 导出 `cloudNativeTools`、`cloudNativeAccess` 与 `onCloudRunReady`：产物完整核验落盘且 manifest 有发起会话时推 `run-ready`。`ext-ipc.ts` 的 `registerExtIpcHandlers` 收 `cloud` 依赖注入两个 sidecar 宿主（交互与自动化）；`index.ts` 接线就绪态变化与回流（偏离 22）。`cloud-run-tracker.ts` 不改（`origin` 已有）。 |
| `packages/ext/src/cloud-tools.ts`（新）、`packages/ext/src/cloud-tools.test.ts`（新）、`packages/ext/src/cloud-main.harness.ts`（新） | 8 个经 main 直接执行的 `cloud_*` 工具（`cloud_vision`、`cloud_video_understand` 见下两行），均 `options: { codemode: false }`；四个同步请求 schema 取自 `@codepuppy/contracts-consumer` 的 `cloudToolRequestSchema`。同步调用超时按工具单独给（风险 3）。`subscribeCloudRuns` 经 `context.session.synthetic({ delivery: "queue", resume: true })` 精确 ID 投递本地产物路径，以消息 metadata `codepuppyCloudRun.runId` 认出已投过。harness 只替 parentPort 的 main 一端。 |
| `packages/codepuppy-contracts-consumer/src/decode.ts` | 新增 `cloudToolRequestSchema(name)`：四个同步工具的请求 schema 原样取自已钉的 wire 契约。 |
| `packages/ext/src/hub-bridge.ts` | `HubBridge` 增 `cloudCall`、`cloudAccess`、`refreshCloudAccess`（2 秒预算）、`onCloudRun`（按处理者聚合三态回执）。 |
| `packages/ext/src/cloud-access.ts`、`packages/ext/src/codepuppy-tools.ts` | `cloudAccessState` 改读主进程推送，不再看 MCP 的 Authorization 引用。`codepuppy_access` 先刷新一次，返回 `{ logged_in, state, cloud_tools_enabled: state === "ready", login_hint }`（偏离 19）。 |
| `packages/ext/src/plugin.ts:200-205`、`packages/ext/src/policy/index.ts` | 与 `createCodePuppyTools`、`createHubTools` 同处注册原生云工具；`registerPolicy` 收主进程推来的云主机，作原生工具的 `location`。就绪态在激活时拉取但不等待（偏离 20）。 |
| `packages/ext/src/context-injection.ts`（`TOOL_TEXT` `:297`）、`packages/ext/src/context-injection-inventory.snapshot.txt` | 10 个 `cloud_*` 的说明；新 sink `cloud-run-return` 与包装 `cloud-run.return`（回流消息正文）。完整措辞在单元 4。 |
| `packages/ui-mac/scripts/export-codepuppy-names.ts`（`:61-89`） | 新增 `cloudTools` 一层（`CLOUD_NATIVE_TOOLS` 与各自的 `readable`），插件工具层排除它们。 |
| `packages/ext/src/cloud-vision.ts`、`packages/ext/src/cloud-vision-hooks.ts` | 自动识图经 `hubBridge` 调主进程 `vision`，不再读 `modelProxyBaseURL` 或 MCP 令牌。原生 `cloud_vision` 由识图钩子提供，入参 `{ image, question }`（偏离 15）。`messages.transform` 的历史回放同时认 `cloud_vision` 与 `codepuppy_vision`；MCP 那份覆盖单元 3 删。 |
| `packages/ext/src/video-understanding.ts` | 原生 `cloud_video_understand`：`tool.transform` 中取已核验随包 `understand` 的执行体，移出模型工具表（偏离 14）。 |
| `packages/ui-mac/src/main/codepuppy-auth.cases.ts`、`packages/ui-mac/src/main/hub-view.test.ts`、`packages/ui-mac/src/main/cloud-ipc.cases.ts`、`packages/ext/src/cloud-vision.test.ts`、`packages/ext/src/video-understanding.test.ts` | 判据 S1、N5（宿主补推与三态、main 只推完整且有发起会话的 run）、R1、R2。 |
| `packages/ui-mac/src/main/hub-read-approval-verified.engine.cases.ts`、`packages/ui-mac/src/main/engine-cases.test.ts`、`packages/ui-mac/test-component/codepuppy-engine.ts` | 偏离 8 的 P1、P2：真引擎三档中，交互只读与请求审批两档的云状态查询与 `codepuppy_access` 零询问，只读档的 `cloud_dispatch`、`cloud_image_generate` 各问一次、拒绝后零请求到 main；同时核对真引擎铸出 `codepuppy-cloud` 身份。测试宿主的假 main 补答 `codepuppy.cloud.access.get` 与 `codepuppy.cloud.call`。 |

**单元 3 — 退役桌面云 MCP，统一时间线与定制中心（仅删除与收敛，AC-02、AC-08、AC-09）**

| 文件 | 改什么 |
| --- | --- |
| `packages/ui-mac/src/main/cloud-sidecar-config.ts`（删）、`codepuppy-config-injection.ts`、`engine-explicit-config.ts`、`codepuppy-bootstrap-build.ts`、`codepuppy-endpoints.ts`、`codepuppy-secret-files.ts`、`codepuppy-auth.ts`（`mcpAccessToken`、`CODEPUPPY_MCP_TOKEN`、`CODEPUPPY_CLOUD_MCP_URL`） | 引擎配置里不再出现 `mcp.servers["codepuppy"]`，也不再有 `WITHHELD_CLOUD_MCP`；bootstrap 不再写 `cloudMcp`；令牌不再落盘、不再进 env。 |
| `packages/ext/src/cloud-websearch-kill.ts`（删）→ `web-search-kill-switch.ts`（新）；`plugin.ts:238,256-271,292-293,334,481-485,528`；`attachment-reader-hooks.ts:23`、`cloud-contract-hook.ts` | 搬走与 MCP 无关的那半：`webSearch.killSwitch` 下拒绝 `"cloud_web_search"` 与本地 `"websearch"`，第三方按名字尽力拦截。断言原文照搬，ADR-046 D3、D6 不变。删除 MCP 治理与安装（`installCloudMcp`、`computeMcpOwnership`、`resolveFileRefs`）、`cloud-vision-hooks` 的 execute 覆盖，以及 `video-understanding.ts` 的 250 ms 双轮询。`mcpEngineToolId` 的读者改用 `identity.ts` 的 `mcpEffectiveName`。 |
| `packages/ext/src/video-understanding.ts` | 原生 `cloud_video_understand` 在 `tool.transform` 中拿到随包 `codepuppy-video` 的 `understand` 执行体，用作本地 prepare，然后经 `editor.remove` 移出模型工具表。主进程推送状态变化，ext 不再轮询（风险 2）。 |
| `packages/ui-mac/src/main/server.ts:351-375`（`refreshConfiguredEgressDestinations`） | sidecar 放行集合不再含 endpoint 的 `cloud` 与 `mcp` 两个键；`platform`、`web`、`account` 不动（偏离 2）。 |
| `packages/ui-mac/src/renderer/background-problem-watcher.tsx:36-46`、`src/main/ext-ipc.ts:329`（`ext-cloud-withheld`）、`src/preload/{index.ts:301,types.ts:894}` | 删除云 MCP 监听与对应 IPC。 |
| `packages/ui-mac/src/renderer/{codepuppy-ui/cloud-run-watcher.tsx,index.tsx}` | 删除 `<CloudRunWatcher />`：受理即由主进程跟踪。`cloud-run-track` IPC 保留，`cloud-image-card.tsx:134` 仍用它对历史 run 重新跟踪。 |
| `packages/ui-mac/src/main/hub-view.ts:306-318`、`renderer/extensions/{extension-hub.tsx:317,342,2418,2478,extension-detail.tsx:19,48,627,752,1480}` | 删除 `CloudConnectorRow`、`{ kind: "cloud-connector" }` 与 `CLOUD_MCP_SERVER_NAME`。`cloudRecovering()` 只读 `CloudAccessState === "recovering"`。`row.kind === "cloud"` 就绪 = `ready` 且 `cloud_dispatch` 在已实例化工具表中。 |
| `packages/ui-mac/src/renderer/extensions/{cloud-dispatch-box.tsx（删）,cloud-dispatch-box.test.ts（删，仍有效的判据移入 cloud-form-box.test.ts）,cloud-form-box.tsx,cloud-job-lifecycle.ts}`、`src/main/cloud-ipc.ts:334` | `CloudDispatchBox` 并入 `CloudFormBox`。`cloud-dispatch` IPC 带上 `directory`，主进程受理即 `track`。生命周期不再自己 `saveRun`，改读 `cloud-run-state` 与 `cloud-run-saved`（偏离 4）。 |
| `packages/ui-mac/src/renderer/codepuppy-ui/{cloud-facade-identity.ts,cloud-run-core.ts（删，偏离 23）,session-timeline/timeline-model.ts:725,741,811-812,session-timeline/cards/{tool-card-model.ts:150-166,345-366,cloud-image-card.tsx}}` | 改由 `isCloudFacadeTool` / `cloudFacadeOperationName` 判定，`CODEPUPPY_CLOUD_RULES` 以 `CloudOperation` 为键。`plugin` + `codepuppy-cloud` 归入云类别。生图卡片同时渲染同步 `cloud_image_generate` 工具段与历史 `image-generation` 作业段。 |
| `docs/architecture/codepuppy-authority-registry.json`、ADR-047 摘要行 | `cloud-connector-credential-per-request` 改为 `retired`，附 owner U-05 原话「定制中心是否应该退役 cloud 的 连接器/mcp」、日期与出处（ADR-048 决定 3）。`adr035-websearch` 的机制改指 `web-search-kill-switch.ts`，测试名同步。`adr041-authority-minting` 增加原生铸造测试，保留 MCP 那组。 |
| `.claude/rules/adrs/ADR-046-…md` | 不变量「`cloud-websearch-kill.test.ts` 必须全绿且断言不改」后补带日期的指针：断言原文搬到 `web-search-kill-switch.test.ts`，依据 ADR-055（风险 4）。 |
| 约 33 份引用云 MCP 的测试 | 只覆盖已退役路径的删；仍有效的判据改用原生路径。逐份去留记入单元提交说明，按两条检索轴（`CLOUD_MCP_SERVER_NAME`、`codepuppy_` 云短名）核对残留为 0。 |
| `docs/contracts/platform-integration.md`、`docs/design/PAGE-MAP.md:57` | 删云 MCP 小节，写原生工具与用途；PAGE-MAP 去掉 `#cloud-connector`。 |

**单元 4 — 四层感知与对齐门（AC-09，ADR-005）**

| 文件 | 改什么 |
| --- | --- |
| `packages/ui-mac/src/main/codepuppy-identity.ts`、`engine-explicit-config.ts:382` | 第 0 层：`ready` 时列出当轮实际注册的 `cloud_*`；`recovering` 或 `logged-out` 时写「内置云能力存在，先调用 `codepuppy_access`」。`codepuppy-identity.ts` 保持零 import，名单由调用方传入。 |
| `packages/ext/src/context-injection.ts`（`:297-354`） | 第 1 层：10 个工具加 `codepuppy_access` 的用途、计费与边界；删除 `codepuppy_dispatch`、`codepuppy_web_search` 等旧名。 |
| `packages/ext/src/cloud-tools.ts`、`packages/ui-mac/src/main/server.ts` 的出网拒绝文案 | 第 3 层：`CloudToolFailureV1` 的 `next` 与 sidecar 出网拒绝都点名边界，要求不要原样重试，并给出下一步。 |
| `packages/ui-mac/src/main/websearch-prompt-tool-parity.test.ts` | 名单取实际实例化的工具表（`createCodePuppyTools` + `createHubTools` + 原生云工具工厂）。判官读生产写出的身份文件、`TOOL_TEXT`、`codepuppy-agents.ts` 生成的 2.x 规则，以及种子 ZIP 中 core-skills 的 `SKILL.md`。拒绝 `RETIRED_MODEL_IDENTIFIERS` 与 `RETIRED_PERMISSION_KEYS`。 |
| `packages/ui-mac/src/main/cloud-native-tools.engine.cases.ts`（新，由 `engine-cases.test.ts` 宿主） | ADR-037 生产入口闸，模板为 `cloud-mcp-direct-tools.engine.cases.ts`：真引擎、真 ext、脚本化模型、真主进程 RPC 宿主（parentPort 桩法同 `package-hub-lifecycle.engine.cases.ts:174`）、本地 HTTP 桩，见 G1–G3。 |

**R1 修正 — 审查 R1 采纳的六条 Major（第 3 条按编排器裁决不改，偏离 48）**

| 文件 | 改什么 |
| --- | --- |
| `packages/ui-mac/src/main/cloud-native-tools.ts`、`packages/ui-mac/src/main/cloud-native-tools.test.ts` | Major 1：`cloud_image_generate` 在建目录前、建目录后与最终改名时各核一次目标仍在项目内（父目录 realpath 在项目根下、目标不是符号链接），出界即 `output-path-outside-project`，不写。Major 2：在途调用按「连接 + 请求号」记，`call(request, connection)`、`cancel(id, connection)`。 |
| `packages/ui-mac/src/main/hub-view.ts`、`packages/ui-mac/src/main/hub-view.test.ts`、`packages/ui-mac/src/main/index.ts`、`packages/ui-mac/src/main/cloud-native-tools.engine.cases.ts` | Major 2：宿主以该连接的 `post` 作连接身份传给执行面。Major 4：`codepuppy.cloud.run-admission` 为 `admitted` / `missing` 时调新的 `admissionSettled`，main 从待会话受理清单去掉该 run。 |
| `packages/ui-mac/src/main/cloud-run-tracker.ts`、`packages/ui-mac/src/main/cloud-run-tracker.test.ts`、`packages/ui-mac/src/main/cloud-ipc.ts`、`packages/ui-mac/src/main/store-keys.ts`、`packages/ui-mac/src/main/layer-store.ts`、`packages/ui-mac/src/main/layer-state.ts` | Major 4：带会话来源、全部落盘的 run 先记进 `state/app.json` 的 `cloudAwaitingAdmission`，再交给 sidecar；会话回执才去掉；启动时 `resumeCloudRunDelivery` 重交一次，只重推，不重下。 |
| `packages/ext/src/cloud-vision.ts`、`packages/ext/src/cloud-vision-hooks.ts`、`packages/ext/src/cloud-tools.ts`、`packages/ext/src/cloud-vision.test.ts` | Major 5：识图结果带上 main 给的 `CloudToolFailureV1`；模型显式调 `cloud_vision` 失败时抛 `cloudToolError(failure)`。登记过的失败块只给自动转写。`cloudToolError` 可另带 metadata（视频画面引用）。 |
| `packages/ui-mac/src/main/websearch-prompt-tool-parity.test.ts` | Major 6：A2 增加两条测试。四层（身份文件各账户态、`TOOL_TEXT`、种子技能正文、回流句）里点名的每个 `cloud_*` / `codepuppy_*` 都要在 A1 的真工具表里；另验证「call cloud_nonexistent」会被点名。 |
| `packages/ui-mac/src/main/codepuppy-artifact-download.ts`、`packages/ui-mac/src/main/codepuppy-artifact-download.test.ts`、`packages/ui-mac/src/main/codepuppy-cloud-events.ts`、`packages/ui-mac/src/main/cloud-events-route.cases.ts`、`packages/ui-mac/src/main/subprocess-cases.test.ts` | Major 7：产物下载不传 `fetchImpl` 时、以及事件流，都走 `mainOutboundFetch`（#1898 的 main 出网传输）。cloud-events-route 用例数 5 → 6。 |

**合并门前修正 — 全量门里的三处断言（偏离 54）**

| 文件 | 改什么 |
| --- | --- |
| `packages/ext/src/context-injection.ts`、`packages/ext/src/context-injection-inventory.snapshot.txt`、`packages/ui-mac/src/main/cloud-native-tools.ts` | 项目隐藏目录名改取 `PROJECT_HIDDEN_DIR`（`#1569 AC7`）：`cloud_image_generate`、`cloud_dispatch` 的说明，以及 `output-path-unavailable` 的文案。`cloud_dispatch` 的示例 kind 去掉 `office-report`（已钉的流水线登记里没有它）。库存快照重生，只有 `cloud_dispatch` 一行（340 → 325 字节）。 |
| `packages/ui-mac/src/main/process-fence-wiring.test.ts` | sidecar 放行集合按偏离 2 收窄后，断言改为三个平台主机放行、`alpha-cloud.tidelabs.click` 拒绝，日志行由 7 个目的地改为 6 个。启动之后的断言放进 `try / finally`，失败时也会停掉监听。 |
| `packages/ui-mac/src/main/image-input-capability.engine.cases.ts` | O4 的长提示由 60,000 字改为 36,000 字。 |

### 顺序

1. **单元 1。** 先写 I1–I4、P1–P3，在 `f80be5b8fb` 上记下失败：分类为 `plugin`；只读档询问 `cloud_status`。再落钉版、schema、铸造、放行与两份 ADR。相关检查：contracts-consumer 四份测试与 `check:vendor`、`first-party-seed`、schema 新测试、`identity`、`resolver`、`register-policy`、`codepuppy-config-injection` 的既有宿主，以及 schema、ext、ui-mac 的 typecheck。种子发布不在时，单元 1 先落其余部分，种子留 `BLOCKED` 交编排器。
2. **单元 2。** 先写 S1–S3、N1–N7、R1–R2 并记下失败。再落就绪态、主进程 RPC、桥、ext 工具与注册。本单元结束时新旧两条腿并存。这只是 PR 内的中间提交，不合入、不发布（风险 6）。
3. **单元 3。** 只删除与收敛，不加新能力。先跑 T1–T3、H1–H2、E1 记录失败：今天时间线不认原生 part；连接器行还在；sidecar 仍放行云主机。再删除。之后按两条独立检索轴核对：`mcp.servers["codepuppy"]`、`CODEPUPPY_MCP_TOKEN` 与 `WITHHELD_CLOUD_MCP` 一条，`cloud-websearch-kill` 与 `CloudConnectorRow` 一条，生产源码命中均为 0。
4. **单元 4。** 先把 A1–A2 写成会失败的样子（向 `TOOL_TEXT` 写入 `codepuppy_await` 应变红），再落文字与对齐门。G1–G3 在本单元末按名跑一次 `engine-cases.test.ts -t "cloud-native"`。
5. **反向变红（一次性，写进 PR，ADR-037 决策 4 第 4 条与 ADR-005）。** 在 `/tmp` 下另克隆一份并 `git checkout -q --detach f80be5b8fb`，生产代码取起点，用 `git show <final>:<path> > <path>` 覆盖进最终的 G1–G3、A1–A2、T1–T3 测试与新夹具，跑这些用例并记录每条怎么红。第二步在最终树的临时克隆里分别做三件事，各自重跑：
   - 撤掉 `plugin.ts` 的原生工具注册：G1 与 A1 必须红；
   - 恢复 `mcp.servers["codepuppy"]` 注入：G2 必须红；
   - 向技能正文写入 `codepuppy_await`：A2 必须红。

   临时克隆用字面路径删除。

每个单元结束提交一次，只跑相关检查与受影响包的 typecheck，并用 `affected-tests --list` 核对范围。不跑全门、不跑整包，不推送、不开 PR、不合并。

预计规模：XL（一个 PR、四个提交单元；单元 3 文件最多，以删除为主）。预计时间：单元 1 约 60 分钟（不含等种子发布），单元 2 约 120 分钟，单元 3 约 120 分钟，单元 4 约 75 分钟，反向变红约 20 分钟。

### 风险

1. **种子发布不存在。** `a72457f` 还没有 codepuppy-plugins 发布，`sync-preinstall-seed.ts` 只认发布或本地目录。缺它时 A2 读到的仍是旧 core-skills 正文（含 `codepuppy_await`），对齐门必红。处置：编排器先让 codepuppy-plugins 出发布；不手造种子。`cloud-tasks@1.1.0` 经签名目录发布（Wave F），不在本仓种子里。
2. **视频的本地准备依赖随包 MCP。** 主进程多段编排要的本地 prepare 只在随包 `codepuppy-video` 的 `understand` 里。本片用 `tool.transform` 组合，不覆盖它的执行体。若 2.x 的 `editor.remove` 之后拿不到被移除工具的执行体，视频这一项退回编排器，按 `AC-OVERPROMISED` 判断是否拆出，其余九个工具照常。
3. **`hubBridge` 默认 20 秒超时。** 生图与视频远超 20 秒，必须按工具单独给超时，并接通调用中断（`signal`），由 N2 断言。
4. **ADR-046 的不变量点名了被删的测试文件。** 断言原文照搬到新文件、逐字不改；ADR-046 只加指针，不改决策。
5. **core 的休眠分支。** `core/src/mcp/client.ts:533-535` 仍读 `cloudMcp`。main 不再写，该分支永不进入；上游文件不改，由 E1 证明配置里无该条目。`ARCH:` 留档，改上游另议。
6. **单元 2 与单元 3 之间两代并存。** 仅限 PR 内的中间提交；最终树由 G2 与两条检索轴证明只剩新代次。
7. **出网收窄误伤平台主机。** 若某环境里 `platform` 与 `cloud` 是同一主机，按键排除会连平台一起挡掉。E1 按主机断言：平台主机仍放行，云主机只在不同主机时被挡。
8. **历史卡片名不在 `CloudOperation` 里。** 0.2.8 的 `schedule_*`、`await`、`artifacts` 等不在新联合类型中。`cloudFacadeOperationName` 对历史 MCP 记录原样返回短名，规则表保留这些键只作渲染，T2 用历史夹具钉住。
9. **复审范围大。** 单元 3 改动面宽、以删除为主，建议双模型对抗审只看单元 1、2、4 的新行为和单元 3 的检索轴结果。

### 证明

以下名称是实施时要落实的检查项，不表示本次 PLAN 已运行或通过。`.cases.ts` 一律只由登记的 `.test.ts` 宿主运行。

| AC / 证据项 | 测试/证据 | 层与运行时机 | 缺少行为为什么会失败 |
| --- | --- | --- | --- |
| AC-08 · I1 分类 | `packages/schema/test/codepuppy-cloud-tools.test.ts`：`codepuppy-cloud` 权威的 plugin ⇒ `codepuppy-cloud` 类；`codepuppy-bundled` 的 plugin ⇒ `plugin` 类 | fast | plugin 分支不改时原生工具落进 `plugin` 类。 |
| AC-08 · I2 铸造 | `identity.test.ts`：随包清单核验命中加名单命中 ⇒ 原生身份与权威；第三方插件同名 ⇒ `not-asserted`；随包但不在名单 ⇒ `codepuppy-bundled` | fast | 去掉 `own` 前提时第三方能冒领；去掉名单判断时 `codepuppy_reload` 会变成云类。 |
| AC-09 · I3 识别与操作名 | 同 schema 测试：新 part 与 0.2.8/0.3.0 MCP part 得到相同的 `CloudOperation`；第三方 plugin 不被识别 | fast | 只认 MCP 时新 part 返回 undefined。 |
| AC-09 · I4 退役名单 | 同宿主：名单与设计逐字相等 | fast | 名单漂移即红。 |
| AC-09 · P1 只读放行 | `register-policy.test.ts`：交互只读与请求审批两档调用 `cloud_status`、`cloud_account_status`、`codepuppy_access` 均不产生审批请求 | integration（真插件宿主） | 不写放行点时这三项被问。 |
| AC-09 · P2 付费仍问 | 同宿主：只读档调用 `cloud_dispatch`、`cloud_image_generate` 产生一次身份审批，拒绝后计数为 0 | integration | 把付费工具误加进放行时不再询问。 |
| AC-09 · P3 无人值守不变 | `unattended-policy.test.ts`：自动化只读档的付费与只读云工具都 `deny("readonly")`；标准档直接执行 | integration | 若豁免进入了无人值守判定，只读档会放行。 |
| AC-08 · S1 就绪与模式解耦 | `codepuppy-auth.cases.ts`：平台账号切到 BYOK 模式时 `CloudAccessState` 仍为 `ready`，`CODEPUPPY_BASE_URL` 被清除；续期中为 `recovering`；登出为 `logged-out` | integration | 沿用 `mode === "platform"` 时 BYOK 下云工具消失。 |
| AC-08 · S2 不重启生效 | `cloud-tools.test.ts`：推送从 `logged-out` 到 `ready` 后同一 ext 实例的下一次调用成功，引擎代号不变 | fast | 靠 bootstrap 时要重启才生效。 |
| AC-08 · S3 未登录 | 同宿主：`logged-out` 时任一 `cloud_*` 返回 `not-authenticated` 且 `next: "codepuppy_access"`；`codepuppy_access` 给出登录入口 | fast | 文字化失败或缺 `next` 即红。 |
| AC-02 · N1 同步经主进程 | `cloud-native-tools.cases.ts`：6 个同步工具各发出 1 个请求，URL、bearer 用途、`x-request-id` 正确；sidecar 侧无出网 | integration（子进程） | 仍走 MCP 或 sidecar 直连时主进程记录不到请求。 |
| AC-02 · N2 超时与中断 | 同宿主：生图超过 20 秒仍完成；调用中断后主进程请求被取消 | integration | 沿用默认超时会在 20 秒报错。 |
| AC-10 · N3 生图落盘 | 同宿主：默认路径与 `output_path` 两例都写入，SHA-256 等于描述符；`..` 与符号链接逃逸被拒；校验失败时目标路径不存在、无临时文件残留 | integration | 不校验、不原子写或不检查路径，各对应一条失败。 |
| AC-02 · N4 异步受理即跟踪 | 同宿主：`cloud_dispatch` 受理后 `CloudRunTracker` 有该 run 且带会话来源；上传走 `MainUploadService` | integration | 只回 job id、不 `track` 时无跟踪记录。 |
| AC-02 · N5 回流 | `cloud-run-tracker.test.ts`：产物核验落盘后向发起会话精确投递一次 `run-ready`，收到回执后不再投递；会话不存在时不重试 | integration | 不推或重复推，次数断言失败。 |
| AC-09 · N6 错误码原样 | 同宿主：402 `account_allowance_exhausted`、`account_wallet_insufficient` 原样进 `code`，`request_id` 保留 | integration | 改写成散文或丢 `request_id`。 |
| AC-10 · N7 历史生图 | `cloud_dispatch` 收到 `image-generation` kind 被具名拒绝 | integration | 仍可派发异步生图。 |
| AC-02 · R1 识图 | `cloud-vision.test.ts`：自动识图经桥调主进程，sidecar 不读 `modelProxyBaseURL` 与 MCP 令牌 | integration | 留着 sidecar 直连即红。 |
| AC-02 · R2 视频 | `video-understanding.test.ts`：原生工具调用随包 prepare，主进程编排多段；模型工具表中不再有 `understand` | integration | 覆盖执行体或轮询残留即红。 |
| AC-09 · T1 时间线 | `timeline-model.test.ts`、`cloud-run-core.test.ts`：原生 `cloud_dispatch` 与 MCP `dispatch` 两份 part 产生相同的云任务条目 | fast | 不改判定时原生 part 显示成普通工具。 |
| AC-09 · T2 卡片规则 | `tool-card-model.test.ts`：两代各一份夹具（含 0.2.8 `schedule_*`、`await`）类别与标题一致 | fast | 规则仍按 MCP 短名查，原生名查不到。 |
| AC-10 · T3 生图卡片 | `test-component/session-timeline.cases.ts`：同步工具段的完成与失败、历史 `image-generation` 作业段都渲染图片卡 | fast（组件层） | 只认作业段时同步工具结果不显示。 |
| AC-08 · H1 连接器退役 | `test-component/hub-three-pages.cases.ts`、`ext-package-detail-wiring.cases.ts`、`hub-view.test.ts`：连接器页无第一方云行与详情；`hub-view` 不读 `CLOUD_MCP_SERVER_NAME` | fast（组件层） | 行或详情仍在即红。 |
| AC-08 · H2 表单就绪 | `hub-three-pages.cases.ts`、`src/renderer/auth-recovery.test.ts`、`cloud-form-box.test.ts`：表单卡片就绪只随 `CloudAccessState` 与 `cloud_dispatch` 是否实例化变化，与模式无关；`recovering` 时为未就绪 | fast | 仍绑 `onPlatform()` 时 BYOK 下未就绪。 |
| AC-02 · E1 配置与出网 | `engine-explicit-config.test.ts`、`server.test.ts`：生成的引擎配置无 `mcp.servers["codepuppy"]`、无 `CODEPUPPY_MCP_TOKEN`、bootstrap 无 `cloudMcp`；sidecar 放行集合不含云主机，平台主机仍在 | integration | 任一残留即红。 |
| AC-09 · K1 搜索开关 | `web-search-kill-switch.test.ts`：照搬原断言；开关下 `cloud_web_search` 与 `websearch` 被拒，非开关态放行 | fast | 搬迁丢断言时条数对比失败。 |
| AC-09 · A1 对齐门（工具） | `websearch-prompt-tool-parity.test.ts`：每条说明都对应已实例化工具，每个实例化工具都有说明；撤掉原生注册即红 | fast | 名单取 `TOOL_TEXT` 键时看不出未实例化。 |
| AC-09 · A2 对齐门（文字与权限键） | 同宿主：身份文件、`TOOL_TEXT`、2.x 规则、种子技能正文中无退役名与退役权限键；写入 `codepuppy_await` 即红 | fast | 不读种子正文时旧技能文字漏过。 |
| AC-02/08/10 · G1 生产入口：聊天 | `cloud-native-tools.engine.cases.ts`：已登录 BYOK 会话里模型调 `cloud_web_search` 与 `cloud_image_generate`，本地桩收到主进程请求，时间线识别出云卡片，图片文件存在且哈希一致 | integration（真引擎）：单元 4 末按名跑一次，之后受影响 PR 与夜间 | 未注册时模型工具表里没有它们，调用失败。 |
| AC-02 · G2 生产入口：无 MCP | 同宿主：引擎 `GET` MCP 状态中无 `codepuppy` 服务；恢复注入后本条红 | integration | 两代并存时被发现。 |
| AC-02 · G3 生产入口：表单 | 同宿主：经 `cloud-dispatch` IPC 从表单派发，受理即跟踪，产物落盘 | integration | 表单仍走旧生命周期 `saveRun` 时跟踪记录缺失。 |
| 权威保持 · AR1 | `authority-registry.test.ts`：`cloud-connector-credential-per-request` 为 `retired` 且带 owner 原话；`adr035-websearch` 的机制与测试存在；`adr041-authority-minting` 含原生用例 | fast | 删条目不留退役记录，或机制文件路径过期。 |
| ADR-037 · R0 反向变红 | 顺序第 5 步的一次性记录 | one-time | 不是常驻测试；G2、A1、A2 是持久版本。 |

### 偏离记录

1. 2026-12-03 · PLAN · **frontmatter 摘要与索引行随单元 1。** 本 PLAN 提交只含本文件的新节，`summary` 与 `docs/README.md` 随单元 1 首个提交补上，同 #1895 偏离 3。
2. 2026-12-03 · PLAN · **出网收窄在 `server.ts`。** 派单写 `network-egress-derived.ts`；实读 sidecar 放行集合由 `server.ts:351-375` `refreshConfiguredEgressDestinations` 从 endpoint 各键推出，收窄落在那里。
3. 2026-12-03 · PLAN · **视频用组合，不覆盖执行体。** 设计只写注册原生 `cloud_video_understand`；多段编排需要随包 MCP 的本地 prepare，本片在 `tool.transform` 中取用并移出工具表（风险 2）。
4. 2026-12-03 · PLAN · **`createCloudJobLifecycle` 保留。** 设计 §6 写净删 `startCloudJobLifecycle`；仓内无此名，实名 `createCloudJobLifecycle`（`renderer/extensions/cloud-job-lifecycle.ts:56`），合并后仍是 `CloudFormBox` 的显示生命周期。本片只去掉它的 `saveRun`，落盘交主进程跟踪。
5. 2026-12-03 · PLAN · **bootstrap 的 `cloudMcp` 字段保留不写。** 上游 `core/src/mcp/client.ts` 编译依赖该可选字段，不改上游文件（风险 5）。
6. 2026-12-03 · PLAN · **新立 ADR-055，不就地修 ADR-046。** 代际切换按 ADR-037 要一条独立 ADR；ADR-046 只加指针（风险 4）。DECISIONS 现缺 ADR-054 一行，属观察项，不在本片补。
7. 2026-12-03 · PLAN · **云主机经推送消息给 ext。** 原生工具的 `location` 主机与就绪态同一条 `codepuppy.cloud.access` 推送，不扩 bootstrap。主机缺席时省略 `location`。
8. 2026-12-03 · 单元 1 · **P1、P2 移到单元 2 的真引擎宿主。** 原写在 `register-policy.test.ts`；只读放行是否生效要看工具真注册进插件宿主之后的规则求值，原生工具在单元 2 才注册。改为在 `hub-read-approval-verified.engine.cases.ts`（带随包清单的真引擎，三档）加原生云工具的用例。单元 1 落 `cloud-native-policy.test.ts`：类默认、只读名单精确到云服务来源、P3 无人值守判定。
9. 2026-12-03 · 单元 1 · **只读名单一处定义。** `packages/ext/src/hub-tools.ts` 新增 `TIER_READ_ONLY_RESOURCES` / `isTierReadOnlyTool`（随包助手查找 / 状态 + `codepuppy_access` + 云状态查询），`plugin.ts`、`policy/catalog.ts`、`codepuppy-config-injection.ts` 都读它，不各写一份。两个自动化档的档位伪动作改为 `{ "*": "ask", ...只读豁免 }`，无人值守判定不读它（P3）。
10. 2026-12-03 · 单元 1 · **契约补 5 条请求与生图结果。** `WebSearchRequestV1`、`WebFetchRequestV1`、`VisionRequestV1`、`DecideRequestV1`、`ImageGenerationInputV1` 进严格集（桌面产出，发送前校验）；`ImageGenerationResultV1` 进 Postel 集；生成根同步。平台未发布生图结果样例，`contract-tiers.test.ts` 用生产方严格 schema 先判通过的最小值，同其余四个同步工具结果。
11. 2026-12-03 · 单元 1 · **云 MCP 远端名钉扎随钉版。** `/mcp` 新增 `image_generate`（只给外部 Harness）；`cloud-remote-names-pin.test.ts` 改为十一个名字，双向等式排除它（桌面云 MCP 认不出即拒，fail-closed）。该文件在单元 3 随云 MCP 一起处置。
12. 2026-12-03 · 单元 1 · **种子用本地发布目录同步。** `bun scripts/sync-preinstall-seed.ts --from-dir <release v2026.12.03.1>`，与 `--release v2026.12.03.1` 产出同一份锁与 `preinstall-seed.json`（编排器已核对）。
13. 2026-12-03 · 单元 2 · **`cloud_dispatch` 不经 `MainUploadService`。** 原生派发的入参只有文本与已在云上的引用；本机文件上传仍只走定制中心表单的同意流程（ADR-021 §4）。N4 只断言受理即跟踪并带会话来源。
14. 2026-12-03 · 单元 2 · **视频编排留在 ext。** 原写主进程复用 `createMainVideoService` 多段编排；本机 prepare 只在随包 `codepuppy-video` 的 `understand` 里，执行体在 ext 进程内拿得到、主进程拿不到。原生 `cloud_video_understand` 直接用该执行体（start / prepare / query 沿用随包实现），并把 `understand` 移出模型工具表；随包服务未核验时具名失败。`cloud_video_understand` 不在桥工具里。
15. 2026-12-03 · 单元 2 · **原生 `cloud_vision` 由识图钩子提供。** 它要用本会话的图片登记簿解析 `image` 引用，与自动识图共用缓存；入参为 `{ image, question }`（引用或 base64），不是文件路径。
16. 2026-12-03 · 单元 2 · **`endpoint-route.engine.cases.ts` 的 E4 不再覆盖识图。** sidecar 不再直连识图，相应腿删去；识图的出网经主进程，由 `cloud-native-tools.test.ts` 的 N1 判。
17. 2026-12-03 · 单元 2 · **主进程判据是普通测试。** `cloud-native-tools.test.ts` 直接注入执行面的依赖，不需要 `mock.module`，因此不做 `.cases.ts`、不进 `subprocess-cases.test.ts`。N5 的判据分在三处：`cloud-ipc.cases.ts`（main 只推完整、有发起会话的 run）、`hub-view.test.ts`（宿主补推与三态回执）、`cloud-tools.test.ts`（ext 精确投递一次、会话不在答 `missing`）。`cloud-run-tracker.test.ts` 不改。
18. 2026-12-03 · 单元 2 · **回流回执三态。** 交互与自动化两台引擎都收到推送：`admitted`（已投或此前投过）、`missing`（本台有该目录、会话不在）两态 main 删掉这份待投；`elsewhere`（本台没有该目录）保留，下次接上再推。投递抛错按 `elsewhere` 答。
19. 2026-12-03 · 单元 2 · **`codepuppy_access` 的 `recovering`。** 续期中 `logged_in: true`、`cloud_tools_enabled: false`；调用前先向主进程刷新一次就绪态。
20. 2026-12-03 · 单元 2 · **就绪态拉取不阻塞激活。** 插件激活时 `refreshCloudAccess` 不等待；主进程接上时本就先推一次。未知态下 ext 不拦，由主进程按同一判据判。
21. 2026-12-03 · 单元 2 · **已有测试随注册调整。** `plugin-host.test.ts` P1/P8 改按 `TOOL_TEXT` 键核对并加「`cloud_` 不进 Code Mode」；`cloud-websearch-kill.test.ts` 的宿主用例改用真原生工具加假 main（原先测试自己注册的同名工具与原生工具撞名）；`context-injection.test.ts`、`cloud-access.test.ts` 改读主进程推送；`cloud-ipc.cases.ts`、`cloud-job-notify.cases.ts`、`cloud-result-scrub.cases.ts` 的 `./codepuppy-auth` 桩补 `cloudAccessState`；`packages/ui-mac/native/codepuppy-fence/test/packaged-window-main.ts` 的宿主桩补两个新方法；`subprocess-cases.test.ts` 的 cloud-ipc 用例数 19 → 20。`codepuppy-names-export.test.ts` 的改名前夹具补空 `cloudTools` 并加该层的反例；`naming-migration-wiring.test.ts` 的远端名等式点名 `image_generate`（单元 1 钉版新增、没有 alpha 时代旧名，偏离 11 的连带）。
22. 2026-12-03 · 单元 2 · **云依赖在 `index.ts` 接线。** 原写 `ext-ipc.ts` 直接注入；那样 `ext-ipc.ts` 要静态引入 `codepuppy-auth`（带 electron `app`），隔离运行的 ext-ipc 用例拿不到它。改为 `registerExtIpcHandlers` 收 `cloud` 参数，`index.ts` 传入 `cloud-ipc` 的执行面并接两路推送。
23. 2026-12-03 · 单元 3 · **`cloud-run-core.ts` 整体删除。** 表里写改它的判定；受理即由主进程跟踪后，它唯一的读者 `cloud-run-watcher.tsx` 删除，它再无读者，一并删去（连同 `cloud-run-core.test.ts`）。T1 只落在 `timeline-model.test.ts`。
24. 2026-12-03 · 单元 3 · **登出态的模型工具表含原生云工具。** 原生工具恒注册，调用时才判登录（S3）。`websearch-account-tool-table.engine.cases.ts` 登出臂改断言「两条搜网腿都在」，kill-switch 臂不变。
25. 2026-12-03 · 单元 3 · **两份引擎用例退役。** `cloud-credential-hot.engine.cases.ts`（云 MCP 每次请求现读凭据，登记项 `cloud-connector-credential-per-request` 转 `retired`）与 `cloud-mcp-direct-tools.engine.cases.ts`（云 MCP 直连工具），连同后者唯一的样本 `test-component/fixtures/cloud-mcp-production-samples.json` 及其三行旧名例外。
26. 2026-12-03 · 单元 3 · **结果契约钩子退役。** `cloud-contract-hook.{ts,test.ts}` 校验的是治理云 MCP 工具的结果；原生云工具的结果在主进程按钉住的契约解码，钩子随云 MCP 删去。
27. 2026-12-03 · 单元 3 · **endpoint 的 `mcp` 键仍解析。** 登录发现文档仍带它，`codepuppy-endpoints.ts` 照常解析；sidecar 放行集合按键排除它（偏离 2），main 不再写 `CODEPUPPY_CLOUD_MCP_URL`。
28. 2026-12-03 · 单元 3 · **续期信封里的 `mcp_access_token` 不读。** 平台仍可能下发它；解码不报错，不存、不导出。旧版本存下的 `mcpAccessToken` 留在密文里不读，不做迁移。旧版本留下的 `CODEPUPPY_MCP_TOKEN` 文件由 `syncSecretFiles` 的清理分支删除（不在 wanted 集）。
29. 2026-12-03 · 单元 3 · **身份能力行暂取就绪态。** `writeEngineConfigForFork` 收 `cloudAccessState()`，能力行 `cloudDispatch` 先等于 `ready`；文字改写在单元 4。
30. 2026-12-03 · 单元 3 · **就绪判定一处定义。** 主进程与定制中心都用 `shared/cloud-native-bridge.ts` 的 `cloudAccessOfAuth`；`use-extensions` 里为云 MCP 重连做的 kick 删除。
31. 2026-12-03 · 单元 3 · **两处无读者的辅助删除。** util bootstrap 的 `cloudMcpArmed` 与 `shared/codepuppy-config.ts` 的 `mcpGateway`。`cloudMcp` 可选字段保留（偏离 5），测试夹具仍可透传，以覆盖休眠的 ADR-041 MCP 铸造路径。
32. 2026-12-03 · 单元 3 · **定制中心生命周期。** 表单不再调用 `saveRun`：任务完成后读主进程推送的 `cloud-run-state`，交付为 `saved` 时由项目目录与 run id 得出结果目录，`failed` 时显示「没能存到本机」；任务本身失败直接收尾。`cloud-save-run` IPC 保留（`cloud-ipc.cases.ts`、`cloud-job-notify.cases.ts` 仍直接测它）。
33. 2026-12-03 · 单元 3 · **测试去留（逐份，补「约 33 份」那一行）。** 删：`cloud-mcp-header.test.ts`、`cloud-remote-names-pin.test.ts`（只覆盖云 MCP 头与远端名钉扎）、`cloud-dispatch-box.test.ts`（仍有效的判据移入 `cloud-form-box.test.ts`）。改用原生路径：`cloud-web-search.test.ts`、`codepuppy-config-injection.test.ts`、`config-injection-throat.test.ts`、`server.test.ts`、`hub-view.test.ts`、`websearch-copies.test.ts`、`upload-boundaries.fast.test.ts`、`attachment-read-roundtrip.test.ts`、`visible-brand-copy.test.ts`、`plugin-host.test.ts`、`register-policy.test.ts`、`naming-migration-wiring.test.ts`。`mcp-needs-auth-wiring.cases.ts` 以云连接器为样本的 needs_auth 用例改用通用远程 MCP，只覆盖云连接器的删去（23 → 15）。`codepuppy-auth.cases.ts` 的云 MCP 凭据用例改为「不存不导出」（67 → 66）。`credential-hot-apply.cases.ts` 的凭据在场性改变改由旧客户端 id 的登录触发（强制刷新前不物化，alpha-web#283 AC4），这是剩下唯一的在场性来源。`relay-wiring.cases.ts` W2 改为平台主机放行、云主机 403，W3 的拨号失败改用平台主机。`endpoint-route.cases.ts` R1 只留模型地址。`stored-credentials.engine.cases.ts` 的读不出项改用 `CODEPUPPY_CLOUD_TOKEN`。
34. 2026-12-03 · 单元 3 · **启动记录重新生成。** `bootstrap-launch-parity.record.json` 的差异：无 `mcp.servers.codepuppy`、密钥文件无 `CODEPUPPY_MCP_TOKEN`、引擎里的 codepuppy MCP 记 `null`、不再记云桩的凭据头；另有单元 1 写入各档 `tool-policy-default` 的只读豁免（单元 1 未刷新这份记录）。用例去掉云桩。
35. 2026-12-03 · 单元 3 · **i18n 与组件层。** 只属云连接器行与旧派发框的 16 个键从 en、zh 删去。`hub-three-pages.cases.ts` 的登录态桩改为每条用例可设，H1、H2 两条（49 → 51）；`session-timeline.test.ts` 宿主计数 134 → 136（T3 两条）。`test-visual/cloud-preflight.tsx` 的旧式管线场景改挂 `CloudFormBox` 的 `spec` 分支。
36. 2026-12-03 · 单元 4 · **身份能力位改为 `{websearch, cloudReady}`，名单作第二个参数。** 登记簿按布尔能力位枚举身份变体；名单由 `identityCloudTools(caps)` 从 `websearch` 推出（kill-switch 是 `cloud_web_search` 被拒的唯一来源），咽喉测试双向核对与生产相等；登记 id `+cloudDispatch` 改为 `+cloudReady`。未就绪那一行写「引擎启动时未就绪」：身份文件在每次 fork 前写，会话中登入不重写，那一行引导先调 `codepuppy_access` 核对。就绪身份 963 / 1024 字节，`CAP_IDENTITY` 未改。
37. 2026-12-03 · 单元 4 · **出网拒绝文案在 `network-egress-proxy.ts`。** 计划写 `server.ts`；拒绝正文由代理的 `denialBody` 产出。未登记目的地的拒绝末尾加 `EGRESS_POLICY_NEXT_STEP`（不要原样重试；自家云服务走 `cloud_*`；别的主机告诉用户被拦的是哪个）。等审批超时与审批不可用两格本身就是「批了再试」，不加。
38. 2026-12-03 · 单元 4 · **失败输出两行。** `cloudToolError` 的 message 第一行是按 `next` 写的指引（不含 `{`），第二行是 `CloudToolFailureV1` 的 JSON；时间线从第一个 `{` 取 JSON，判卡不变。
39. 2026-12-03 · 单元 4 · **对齐门 A1 走真 `CodePuppyExt.setup`。** 名单取 ext 在 `tool.transform` 里真加进去的工具（记账的 Context 与 ext 的 `recordingContext` 同形；那份带上游测试目录，ui-mac 不引用），不直接调三个工厂，所以撤掉 plugin.ts 的注册即红。A2 读种子里全部第一方包的 `SKILL.md`（不只 core-skills）；退役权限键在技能正文里只按「键」形态判（`bash:`、`"bash":`），正文里的英文词不算。
40. 2026-12-03 · 单元 4 · **A2 当场查出 `list` 死规则。** 三个注入 agent（`codepuppy-automation`、`codepuppy-readonly`、`codepuppy-automation-standard`）带 `["list","allow"]`，2.x 没有 `list` 工具。`codepuppy-config-injection.ts` 删去这三行，`bootstrap-launch-parity.record.json` 同步删这三条。
41. 2026-12-03 · 单元 4 · **G3 在 `cloud-ipc.cases.ts`。** 计划写「同宿主」；表单派发不经引擎，入口是 main 的 `cloud-dispatch` IPC。G3 在该宿主里驱动真 handler 与真 tracker（网络与磁盘为桩）：受理即跟踪到 `saved`，拒绝不跟踪；`subprocess-cases.test.ts` 计数 20 → 21。G1、G2 在新的 `cloud-native-tools.engine.cases.ts`：main 一侧是生产的入站解码、`createCloudNativeTools`、`MainCloudHttpClient` 与产物下载，打本机 HTTP 桩。会话模型走测试宿主的模型节点，就绪态由 main 给，与平台或自带密钥无关，未单独造 BYOK 节点。时间线判卡用同一条规则（`isCloudFacadeTool`、`cloudFacadeOperationName`）判引擎写出的显示快照。
42. 2026-12-03 · 单元 4 · **单元 3 遗留的红在本单元修。** `codepuppy-names-export.test.ts` 仍期望服务器键 `codepuppy` 与函数名 `codepuppy_dispatch`（单元 3 改了导出器，没改这份测试）。现改为只剩 Office 四个键、`cloud_dispatch` 在场；重名用例改用第二个 `cloud_dispatch` 来源。
43. 2026-12-03 · 单元 4 · **第 1 层文字。** `TOOL_TEXT` 的十个云工具与 `codepuppy_access` 在单元 1–2 已写入；本单元只给 `cloud_cancel` 标「Free」。
44. 2026-12-03 · 单元 3（单元 4 补记）· **单元 3 未逐份点名的文件。** 下列文件在 `5212d772c9` 里改动，计划的「改动」表与上面各条都没有点名，按理由补记：
    - 时间线与工具卡并入原生云工具（T1–T3；生图卡加生成、拒绝两态；云工具判定改用 schema 的 `isCloudFacadeTool` / `cloudFacadeOperationName`）：`packages/ui-mac/src/renderer/codepuppy-ui/session-timeline/timeline-model.ts`、`packages/ui-mac/src/renderer/codepuppy-ui/session-timeline/cards/tool-card-model.ts`、`packages/ui-mac/src/renderer/codepuppy-ui/session-timeline/cards/tool-card-model.test.ts`、`packages/ui-mac/src/renderer/codepuppy-ui/session-timeline/cards/cloud-image-card.tsx`、`packages/ui-mac/src/renderer/codepuppy-ui/cloud-facade-identity.ts`、`packages/ui-mac/test-component/session-timeline.cases.ts`。
    - 定制中心与派发框合并（偏离 32、35；`cloud-dispatch-box.tsx` 删去并入 `cloud-form-box.tsx`；`preload/types.ts` 去掉 `cloudWithheld` 与旧 `dispatch`；云服务不再是 MCP，「被 kill-switch 扣下」的判别随之删去）：`packages/ui-mac/src/renderer/extensions/cloud-dispatch-box.tsx`、`packages/ui-mac/src/renderer/extensions/cloud-form-box.tsx`、`packages/ui-mac/src/renderer/extensions/cloud-job-lifecycle.ts`、`packages/ui-mac/src/renderer/extensions/extension-hub.tsx`、`packages/ui-mac/src/renderer/extensions/extension-detail.tsx`、`packages/ui-mac/src/renderer/extensions/use-extensions.ts`、`packages/ui-mac/src/renderer/extensions/cloud-preflight.test.ts`、`packages/ui-mac/src/renderer/extensions/upload-consent-dialog.test.ts`、`packages/ui-mac/src/renderer/extensions/upload-consent-test-runtime.ts`、`packages/ui-mac/test-visual/cloud-preflight.tsx`、`packages/ui-mac/src/renderer/i18n/en.ts`、`packages/ui-mac/src/renderer/i18n/zh.ts`、`packages/ui-mac/src/preload/types.ts`、`packages/ui-mac/src/renderer/codepuppy-ui/background-problem-watcher.tsx`、`packages/ui-mac/src/renderer/codepuppy-ui/background-problem-watcher.test.ts`。
    - 云 MCP 定义与令牌退役（偏离 25–31、34；`cloud-web-search.ts` 只留两个搜网工具 id 与 deny；旧 OAuth 记录清扫改认 `LEGACY_CLOUD_MCP_ORIGIN`；文档质量宿主不再设云 MCP 地址与令牌；样本夹具删去，旧名例外表随之删行）：`packages/ui-mac/src/main/cloud-web-search.ts`、`packages/ui-mac/src/main/cloud-mcp-auth-sweep.ts`、`packages/ui-mac/src/main/cloud-mcp-auth-sweep.test.ts`、`packages/ui-mac/src/main/codepuppy-bootstrap-build.test.ts`、`packages/ui-mac/src/main/codepuppy-secret-files.test.ts`、`packages/util/src/codepuppy-bootstrap.ts`、`packages/util/src/codepuppy-bootstrap.test.ts`、`packages/ui-mac/src/shared/codepuppy-config.ts`、`packages/ui-mac/src/shared/codepuppy-config.test.ts`、`packages/ui-mac/test-component/codepuppy-bootstrap-fixture.ts`、`packages/ui-mac/src/main/bootstrap-launch-parity.engine.cases.ts`、`packages/ui-mac/src/main/package-hub-lifecycle.engine.cases.ts`、`packages/ui-mac/scripts/document-quality/host.ts`、`packages/ui-mac/test-component/fixtures/cloud-mcp-production-samples.json`、`scripts/old-name-exceptions.tsv`。
    - 引用改指与注释订正，行为不变（`mcpEngineToolId` 改用 `policy/identity` 的 `mcpEffectiveName`；连接预算的订阅方 5 → 4，`cloud-run-watcher` 已删）：`packages/ext/src/attachment-reader-hooks.ts`、`packages/ext/src/attachment-reader-hooks.test.ts`、`packages/ext/src/exa-websearch.ts`、`packages/ext/src/plugin-fanout.ts`、`packages/ext/src/plugin-host.harness.ts`、`packages/ui-mac/src/main/cloud-job-notify.ts`、`packages/ui-mac/src/main/mcp-default-deny.ts`、`packages/ui-mac/src/main/naming-migration-map.ts`、`packages/ui-mac/src/main/cloud-dispatch-gate.cases.ts`、`packages/ui-mac/src/engine-adapter/connection-budget.engine.cases.ts`、`packages/ui-mac/src/renderer/automations/schedule-refusal-copy.ts`、`packages/ui-mac/src/renderer/codepuppy-ui/artifact-workbench/workbench-state.ts`、`packages/ui-mac/src/renderer/codepuppy-ui/ext-trust-watcher.tsx`。
    - 权威与门的登记（kill-switch 闸搬家的指针、`cloud-connector-credential-per-request` 退役、PAGE-MAP 去掉 `#cloud-connector`、读入表随文件增删，单元 4 加 `cloud-native-tools.engine.cases.ts`）：`.claude/rules/adrs/ADR-046-web-tools-two-legs-account-routing.md`、`.claude/rules/adrs/ADR-047-opencode2-engine-generation.md`、`docs/design/PAGE-MAP.md`、`.gate-tests`。
45. 2026-12-03 · 单元 4 · **引擎适配器采样夹具重采。** 本分支改了 schema 与 util（`fixture-identity.test.ts` 读 `packages/**` 去掉 ext / ui-mac / codepuppy-* 的摘要），按门前清理重跑采样器，`packages/ui-mac/src/engine-adapter/fixtures/` 整目录重写；读这些夹具的 15 份适配器测试全绿。
46. 2026-12-04 · 合并 `origin/alpha` · **合入 #1898。** 合并提交 `03f40af0e9`（第二父 `57ce9be16a`）。本文件冲突处保留 `## #1897` 与 `## #1898` 两节。17 份引擎适配器夹具先取 `origin/alpha` 一侧，R1 修正后再跑采样器重采（偏离 45 同一条门前清理）。合并带进的 `docs/runbooks/model-catalog-updates.md` 归 #1898 节（第 9 条偏离），本节不改它。
47. 2026-12-04 · R1 Major 1 · **生图落盘时再核一次项目边界。** 失败码 `output-path-outside-project`，`next: "none"`。残余：若在下载期间把目标父目录换成指向外部的符号链接，`.part` 会短暂写到外部；最终改名前的核验拒绝改名，下载器随后删除 `.part`，用例断言外部目录最后为空。彻底消除需要按目录句柄写入，本片不做。
48. 2026-12-04 · R1 · **第 3 条不改。** 编排器裁决拒绝第 3 条，`video-understanding.ts` 的结构保持单元 2、3 的样子。
49. 2026-12-04 · R1 Major 2 · **连接身份取 `post`。** server.ts 对同一个 sidecar 的 `receive` 与 `attach` 传同一个 `postCodePuppy`，所以用它作连接身份，执行面以 WeakMap 存放（连接断开后可回收）。连接参数是必填，没有可以退回的共享默认键。
50. 2026-12-04 · R1 Major 4 · **回执沿用 `codepuppy.cloud.run-admission`，`missing` 也算结案。** 派单写的 `codepuppy.cloud.run.ack` 就是已有的三态回执，不新增消息。`admitted` 与 `missing` 都从磁盘清单去掉：两台引擎共用同一个引擎库，`missing` 表示会话已不在，与偏离 18 的内存语义一致。`elsewhere` 留着，下次启动再交。单元 2 写的「`cloud-run-tracker.ts` 不改」与偏离 17 的「`cloud-run-tracker.test.ts` 不改」自此失效。交出回流（`ready`）从 `cloud-ipc.ts` 的 `afterRunSaved` 移进 tracker，先落盘再推。`cloud-save-run` IPC 那条路改调 `tracker.awaitAdmission`，行为不变。清单不按账户分区：会话在本机引擎库里，与登录身份无关。
51. 2026-12-04 · R1 Major 5 · **本机判出的识图失败也走 `CloudToolFailureV1`。** 平台或桥给的失败原样抛出，桥失败的码与 `callCloud` 一致（`cloud-bridge-timeout` / `cloud-bridge-unavailable`）。解不开图、回答没有正文、发送抛错这几类没有平台失败体：以失败类为 code、`next: "none"`；未登录用 `NOT_AUTHENTICATED`。
52. 2026-12-04 · R1 Major 6 · **第 2 层读全部第一方包的 `SKILL.md`，唯一例外按上下文去掉。** 范围同偏离 39，不只 core-skills。逐条核实后只有 `from codepuppy_office import` 一种写法不算工具（Office 技能让脚本导入的 Python 模块；它不是配置键或环境变量）。同名写成「调用它」仍会被点名。第 3 层是 `CLOUD_RUN_RETURN_TEMPLATE`。
53. 2026-12-04 · R1 Major 7 · **改默认值，不改调用方。** 生产调用方（`codepuppy-cloud-jobs.ts`、原生生图）不传 `fetchImpl`，改默认值就覆盖了两条路；事件流没有注入口，直接用 `mainOutboundFetch`。组合根未安装传输时它就是全局 `fetch`，原有用例不受影响。
54. 2026-12-04 · 合并门 · **全量门查出三处断言。** ① `attachment-path.test.ts` 的 `#1569 AC7` 查出三处 `.codepuppy` 字面量（单元 2 写入），改取常量。② `process-fence-wiring.test.ts` 仍期望 sidecar 放行云主机；偏离 2 收窄后它应被拒。该用例原先在监听停掉之前就抛了，漏掉的服务让同文件后续钩子超时。③ `image-input-capability.engine.cases.ts` 的 O4：工具表多了 10 个原生 `cloud_*`（24 → 34），60,000 字的长提示连同工具说明越过了自动压缩线（40000 窗口留 16000，超过 24000 先压缩）。压缩后主请求里找不到长提示，改为 36,000 字（约 9,000 token）后仍收窄到 30000 以下，O4 两条都过。

可选项（不在本片）：

- 引擎侧逐次核验原生云工具调用（类似 MCP 绑定的逐次证据）。
- 自动化只读档放行免费的云状态查询（需要改无人值守判定，AC-09 未要求）。
- 云能力就绪态变化时重写身份文件，会话中登入后下一步即列出名单（今天靠未就绪那一行引导先调 `codepuppy_access`）。

## #1898 三面代理、四市场中继、签名目录推进与模型目录热更新

- 依据：
  - [alpha-code#1898](https://github.com/impharaon/alpha-code/issues/1898)，本次派单所附更新正文 `child-4a-v2.md`；实施起点 `alpha-code@f80be5b8fbe59589d5518dc7b318caf0aa2379ce`。
  - [规格 v2 @ a429b7056b48f7c994e50892e93529cecd4d02a4](https://github.com/impharaon/alpha-work/blob/a429b7056b48f7c994e50892e93529cecd4d02a4/docs/specs/desktop-cloud-standardization/spec.md) 的 AC-04、AC-06、AC-07。
  - [设计 @ 同一提交](https://github.com/impharaon/alpha-work/blob/a429b7056b48f7c994e50892e93529cecd4d02a4/docs/specs/desktop-cloud-standardization/design.md)：§4「数据」D-15、事件/配置第 10–11 项，§5 第 5、7–10 项，§6，§8 Wave E，§10 D-09（D-06..D-10 合并行）、D-13、D-14、D-15。合同与裁决以这些链接为准，本节只排落点、提交与证据。
  - [ADR-039](../../../.claude/rules/adrs/ADR-039-model-catalog-v2-hard-cut.md) 及其 #1896 修订；架构约束 `docs/architecture/constraints.md` K2（判定、投影与持久化各复用现有属主）。
- 核对：计划 `0a66360737` · orchestrator (agy) · pass

三单元顺序提交，不拆并行实现。目标实施预算合计约 15–25 分钟（单元 1：6–10，单元 2：5–8，单元 3：4–7）；下表为代码核实后的范围，约 12–15 个主改文件，另有启动协议、preload 与选择器等小范围接线，预计共 19 个运行文件，测试复用既有宿主。达到时间或规模上限两倍时按派单返回实证与缺口，不扩成架构重做。

本 PLAN 只追加本节，不改其他切片或文档元数据。实施不触碰 #1897 的 `packages/ext/src/*`、`packages/schema/src/*`、`cloud-ipc.ts`、`network-egress-derived.ts`、`hub-view.ts`、`extension-hub.tsx`、`alpha-platform.lock.json`、`first-party-plugins.lock.json`；`codepuppy-auth.ts` 仅按续派授权接线 `exchangeCode` / `doRefresh` 两处传输（偏离 12），不改 #1897 的身份/云能力 hunks；R1 续派另授权 `codepuppy-config-injection.ts` 仅修改原 `:299–316` 模型块，不改其 HUB_READ_ACTIONS / permissions 或 `packages/ext/**`。`index.ts` 只做代理刷新、目录订阅及反馈注册。显式登出/换号的 `respawnSidecar("identity-change")` 保留。不做平台种子、旧缓存迁移、新依赖、窗口刷新或发布操作。

### 改动

路径相对仓根；“复用”行是实读入口，不预设修改。

| 文件 | 改什么 |
| --- | --- |
| `packages/ui-mac/src/main/network-egress-upstream.ts` | 单元 1：作为 main 内上游代理判定的唯一属主，落实设计第 10 项的 `UpstreamProxyDecision`、`upstreamProxyDecision()` 与 `egressProxyEnvFor(origins)`；按 env/system/direct 刷新隔离 Session 的 `setProxy`，不再把首次 `mode: "system"` 永久缓存。复用 `parseEgressRoutes`，不复制 Chromium token 解析。 |
| `packages/ui-mac/src/main/main-cloud-http.ts` | 单元 1：装配可刷新传输，env 用可替换的环境代理 dispatcher，其他决策用 Electron `net.fetch`；现有客户端闭包每次取当前传输。保留凭据域、401/身份仲裁与错误分类，提供同一传输给非认证下载；`catalogChannelFetch` 经现有 `setCatalogChannelDefaultFetch` 注入。 |
| `packages/ui-mac/src/main/codepuppy-auth.ts`、`packages/ui-mac/src/main/codepuppy-auth.cases.ts`、`packages/ui-mac/src/main/subprocess-cases.test.ts` | AC-06 续派收口：仅将 `exchangeCode` / `doRefresh` 的 fetch 接到纯模块 `mainOutboundFetch`；既有 OAuth 样本驱动真实回调与续期，分别验证 system/env 决策下使用已配置传输，同时保持旧全局 fetch 注入；宿主只同步新增用例数。 |
| `packages/ui-mac/src/main/server.ts`、`packages/ui-mac/src/main/sidecar-protocol.ts` | 单元 1：启动消息携带 main 解析的 `EgressProxyEnvV1`，同一控制通道传后续更新并做解析；在 `preferAppEnv` 的缓存应用、异步 fresh 应用完成后通知重算（它现在返回 void，不能仅在调用后立刻再算一次）。更新现存 sidecar 与后续 spawn 的值；不等待远端请求、不重启进程。 |
| `packages/ui-mac/src/main/sidecar.ts`、`packages/ui-mac/src/main/execution-host.ts` | 单元 1：接收启动/更新的代理环境，豁免执行在每次 spawn 消费最新值，替代一次捕获的 `originalProxyEnvironment`。sidecar 只消费代理数据，绝不 import Electron `session` 或自行 `resolveProxy`；受围栏流量继续走本机策略代理。模型目录续派由 sidecar 在注入后安装进程内 inline-config source，每次 Config 装载重新 prepareSidecarEnv；启动失败及 stop 撤销 source。 |
| `packages/ui-mac/src/main/package-manager-execution.ts` | 单元 1：main 内受管下载在启动子进程前直接调用 `egressProxyEnvFor`，使用实际目标源与设计规定的主要下载源次序；不再冻结 generation 初建时的用户代理。 |
| `packages/ui-mac/src/main/pinned-files.ts`、`packages/ui-mac/src/main/packages-store/catalog.ts` | 单元 1：默认生产传输取统一代理决策，保留已有 DI。pinned 文件的每个实际 URL 在 system 下经 `resolveProxy(url)`，保留 `redirect: "manual"`、目标白名单、Range 与哈希校验；包 ZIP 保留 `redirect: "error"` 与完整性校验。 |
| `packages/ui-mac/src/main/plugin-sources.ts` | 单元 1 接统一 main 传输；单元 2 把四市场检索、详情与安装归档接入同一有界中继回退。复用 `CODEPUPPY_GITHUB_RELAY_HOST` 和现有超时/失败类型，npm tarball 先验源再改写，不放宽归档 integrity。 |
| `packages/ui-mac/src/main/remote-catalog.ts`、`packages/ui-mac/src/main/catalog-channels.ts` | 单元 2：移除 `:133,166` 的 stable 假定，已有合法旧 LKG 也要比较随包候选；按实参 channel 复用整组验签、R13 与 DB 防回滚判据。整组校验后先原子落 payload/状态，再提交整组高水位；复跑收敛。保留其他通道状态与全部已装包记录，不另造签名或 sequence 判定器。 |
| `packages/ui-mac/src/main/index.ts` | 单元 1 接代理重算；单元 3 接 `onDownloadedCatalogChanged` 的本机应用与通知、注册反馈 IPC，退出时退订。沿用当前 sidecar generation，不为目录变化递增或进入 respawn 队列。 |
| `packages/ui-mac/src/main/models-ipc.ts`、`packages/ui-mac/src/main/ext-ipc.ts` | 单元 3：在 models IPC 属主封装已应用目录通知；复用 `pinAppliedCatalog(userData, generation)` 原子写后广播 `models-catalog`，读取仍走 `getEffectiveCatalog`。目录语义变更且本代已有 `models.json` 时，models-ipc 在 reload 前按同一 bootstrap 重建治理模型底表；普通显式文件写入不再承担目录同步。ext-ipc 仅给组合根暴露既有 ReloadCoordinator 的请求入口，发 global、空 items、非 force、非 connectorChange 的目录重载请求，交现有 ext ReloadScheduler 等待空闲；不新建 coordinator，也不直调引擎 reload。 |
| `packages/ui-mac/src/preload/index.ts`、`packages/ui-mac/src/preload/types.ts`、`packages/ui-mac/src/renderer/codepuppy-ui/codepuppy-composer.tsx` | 单元 3：增加目录变化订阅/退订，选择器重读已应用视图；不重挂窗口、不清空在途对话状态。preload 同时暴露反馈提交方法，renderer 不持 token、不直连 web；不新增反馈页面。 |
| `packages/ui-mac/src/main/feedback-ipc.ts`（新） | 单元 3：窄 IPC 提交入口，经 `MainCloudHttpClient` 向 EndpointRouter 的 web 域 `POST /api/feedback`，请求/响应沿用该端点合同；返回既有错误表达，不加后台循环重试，不把导出日志变成自动上传。 |
| R1 续派：`packages/ui-mac/src/main/engine-explicit-config.ts`、`packages/ui-mac/src/main/codepuppy-config-injection.ts`、`packages/ui-mac/src/main/main-outbound.ts`、`packages/ui-mac/src/main/codepuppy-endpoints.ts` | 显式 writer 恢复 origin/alpha 的 tryCodePuppyBootstrap 读法，不读取 main 的 fork map；内联层保留完整供应商配置，热更新由下一行的进程内 source 提供。统一 main 传输为 Electron manual redirect 返回可检查的 3xx，并保留取消/流；健康探针消费同一传输。其余 R1 修复落原有 `network-egress-upstream.ts`、`models-ipc.ts`、`feedback-ipc.ts` 行：扫描可表达的 HTTP(S) 路由、目录语义相同不重载、移除注释未登记旧名。 |
| 模型擦除续派：`packages/util/src/codepuppy-credentials.ts`、`packages/core/src/config.ts`、`packages/core/test/codepuppy-explicit-models-reload.test.ts` | 与 I-20 同形的 Symbol.for 进程内槽提供 installCodePuppyInlineConfigSource / readCodePuppyInlineConfig；未安装时原样返回 content。Config 每次 load 在凭据代入前读取 source，取消 explicit-model 覆盖；连接安全字段与完整模型表来自 sidecar 的新鲜注入。自有测试覆盖无 source 的空 explicit、同一 Config reload 的新增/上限/删除与连接锁定；上游 `test/config/config.test.ts` 保持 origin/alpha。 |
| PR gate 续派：`packages/ui-mac/src/main/install-from-source.test.ts`、`packages/ui-mac/src/renderer/codepuppy-ui/session-workspace/permission-single-surface.test.ts` | 安装器按源站统计 npm tarball，区分中继尝试与实际源站取回；补齐 renderer 的目录订阅桩。原有 composer-model 订阅/退订对部分 harness 容许缺省，生产 preload 普查仍强制完整绑定。 |
| PR gate 续派：`packages/ui-mac/test-component/codepuppy-engine.ts`、`packages/ui-mac/src/main/bootstrap-launch-parity.engine.cases.ts`、`packages/ui-mac/src/main/bootstrap-launch-parity.record.json` | 两个既有引擎夹具及启动记录恢复 origin/alpha，合成请求模型只在 content，不再为错误优先级镜像到 explicit。原有 main-outbound 改用结构类型，index 在 ready 后惰性取 net/session，server 无实际上游代理时围栏原始环境为 `{}`；plugin-sources 的外部 MCP URL 前缀校验避开产品路由 dispatch 表达式。 |
| Pre-ship 续派：`packages/ui-mac/src/engine-adapter/fixtures/*.json` | Core / util 最终提交固定引擎包 tree 后，运行既有 sample.ts 实引擎采样，刷新夹具数据与 `_engine` 身份；不手改 tree ID，提交夹具后再验 fixture-identity。 |
| 复用：`packages/ui-mac/src/main/sidecar-env.ts:290`、`packages/ui-mac/src/main/catalog-refresher.ts:50`、`packages/ui-mac/src/main/codepuppy-models.ts:87,146`、`packages/ui-mac/src/main/codepuppy-live-allowlist.ts:215`、`packages/ui-mac/src/main/engine-explicit-config.ts:86,190`、`packages/ui-mac/src/main/reload-coordinator.ts` | 分别复用 `SIDECAR_EGRESS_NO_PROXY`、下载变化订阅、已应用目录投影、原子应用写入、配置重建与现有 reload 请求链。复用 main 的既有显式文件同步和调度链；平台目录的完整模型配置由 sidecar 安装的 inline source 重读，治理模型底表仅在目录变更时同步。 |
| 既有测试文件 | 按下表补最小行为用例，旧 stable-only、下载≠应用以及源站独占 URL 断言在同提交更新。`packages/ui-mac/src/main/endpoint-route.engine.cases.ts:274` 只改 E1 失败记录的真实 host 断言；它属 scenario，不扩大到 E1–E6 全组运行。新增反馈模块可有同名测试；不建票号测试文件。 |

### 顺序

1. **单元 1 — `feat(desktop): unify live proxy inheritance (#1898)`，AC-06 / D-13。** 先在旧实现上让 P1–P3 的相关用例变红，再落 `env > system > direct` 判定与传输、启动协议/更新消息、两个执行面、下载默认传输与 `preferAppEnv` 回调。env 时隔离 Session 使用 `proxyRules: "http=...;https=..."` 与 `proxyBypassRules: "<local>,127.0.0.1,localhost,[::1]"`；system/direct 分别设对应 mode。目标源在 main 以 `session.defaultSession.resolveProxy` 解析，子进程的两种 NO_PROXY 恒消费既有回环常量，清掉旧决策残留代理键。保留 net.fetch 的 `credentials: "omit"`、调用方 redirect、signal、SSE 流和自定义头。提交前只跑 P1–P3 所在相关文件一次及 ui-mac `bun typecheck`；检查点是三面得到同一决策且异步环境刷新后无需 respawn 即改变后续请求。
2. **单元 2 — `fix(desktop): advance coherent catalogs and relay marketplaces (#1898)`，AC-06 / D-14、AC-07 / D-15。** 接单元 1 的传输，先让 M1、C1–C2 的回归用例变红。Claude/Codex 既有 `/raw/` 清单与两家 allowlisted repo 的 `/codeload/<owner>/<repo>/tar.gz/<ref>` 安装归档都经中继；OpenCode 的 `/npmjs/-/v1/search?...`、包元数据与已校验 `registry.npmjs.org` 的 `dist.tarball` 改写到 `/npmjs/...`；官方 MCP 走 `/mcp-registry/v0.1/...`，路径保留 `%2F`、查询保留既有白名单参数。每个请求最多中继一次（10s）→ 源站一次，429/超时/5xx 回退，两侧均失败沿用可观察错误与显式重试；第三方非白名单 GitHub 仓库直取源站。随后修随包候选推进：先比较当前通道完整五元组与持久高水位，任何成员倒退/同序换摘要/钉合失败整组不动；成功写文件后才记 DB，中断后重跑补齐高水位且不重装/清空 packages。同步 E1 host 断言。提交前完整运行 `plugin-sources.test.ts`、`remote-catalog.test.ts`、`catalog-channels.test.ts` 各一次与 ui-mac typecheck；E1 实引擎证据归夜间/Wave F。
3. **单元 3 — `feat(desktop): hot apply model catalogs and submit feedback (#1898)`，AC-04 / D-09。** 先落实 H1–H3/F1 的失败证据。订阅下载变化后复用原子 pin，成功才广播；经现有配置重建与 ReloadCoordinator → ReloadScheduler 发非强制重载，空闲前不触发 location reload，同账号续期不 respawn。preload/选择器接事件并可退订，反馈经 web 域的客户端与 main IPC 注册。提交前跑 `reload-coordinator.test.ts`、`engine-explicit-config.test.ts`、反馈模块测试及选择器既有 component 宿主的相关文件一次，并跑 ui-mac typecheck；保留原子写失败时不广播的断言。首个实施提交已填本节核对；每个单元有自己可回看的 commit，不等最后一次集中提交。

实施迭代只跑正在改的具名用例；单元末跑该行为文件一次；全片返回前按 literal import、mock 的被改导出与枚举断言检索更广直接消费者，只跑尚未覆盖的相关集一次，并执行 `affected-tests --list` 回报 scope 行。`.cases.ts` 经既有宿主按名选中，宿主条数只随实际用例增减同步；不为这些用例改全局 setup 或扩大所有 PR 的选择范围。真实计时、真实引擎与完整在途会话证据均属 scenario/一次性验收，不塞进 PR 层；除后续 brief 另指名，不在 lane 运行。推送守卫与 PR gate 由后续 ship 负责，本轮与实施 lane 均不跑整包、全门或 `scripts/codepuppy-check.sh`。

### 风险

1. **进程边界或旧代理残留。** `network-egress-upstream` 的 Session 实际在 main，`execution-host` 在 sidecar；只传可序列化环境并在更新时替换旧值，防止把策略代理地址当用户代理、或把 main 的 Electron import 带入 sidecar。P1/P2 同时看新子进程与已有进程收到的更新。
2. **启动时序。** `preferAppEnv` 缓存命中后仍会后台 apply fresh；只刷新 index 同步调用点会漏掉第二次。P2 必须覆盖“fork 后 fresh 才到”，并观察无需第二次 fork 的后续流量。PAC 不同目标的具体环境选择沿设计第 10 项，main 请求继续逐 URL 解析。
3. **半写导致目录永久拒绝。** 只删除 stable 条件不够；先提交 DB 会让重跑拒绝尚未写成功的文件。C2 在文件写前与文件写后/DB 提交前分别注入失败，重开同一 store 复跑，检查已装包与高水位，不靠删库恢复。
4. **下载通知不等于安全重载。** 原子应用、前端刷新、配置重建、空闲 reload 要走同一条已查明链；强制 reload 或 connectorChange 会打断会话/触发重启。H1/H2 检查忙时零 reload、空闲一次 reload、当前请求前缀字节不变与后续回合新目录生效。不修改 #1897 正在接的身份/云能力链。
5. **离线目录与平台计价混淆。** 签名扩展目录的随包 snapshot 可以推进；平台 V4 计价目录不能随包。#1896 已实现缺 `limits` 的 V3 cache 失效；这里继承 ADR-039 修订后的平台空段/静态无计价退化与 BYOK 随包目录，不重复实现 cache validator，不改 `limit.context <= 0` 或技能索引。
6. **跨仓证据。** 本地测试能证明 URL/回退次数、整组校验和 IPC 接线，不能声称香港中继已部署或大陆真实网络已畅通；Wave F 消费中继部署与 web `sequence >= 2` 发布结果后补探针。本计划不修改上游配置、快照签名或锁文件。

### 证明

以下是 IMPLEMENT/验收阶段的检查，PLAN 不运行测试、不声称 AC 已通过。测试名中的 P/M/C/H/F 是本表证据坐标，不进入新增文件名或 describe 标题。

| AC | 测试/证据 | 层与运行时机 | 缺少行为为什么会失败 |
| --- | --- | --- | --- |
| AC-06 · P1 三面决策 | `packages/ui-mac/src/main/network-egress-upstream.test.ts`、`packages/ui-mac/src/main/package-manager-execution.test.ts`：env/system/direct、HTTPS/HTTP、回环、PAC 多源选择；观察 Session setProxy/resolveProxy 参数和真实受管子进程环境。复用本文件已有 CONNECT peer 样本 | integration：受影响 PR、夜间；单元 1 末 | 固定 system 时 env 覆盖无效；下载器只还原旧 env 时 system 代理缺席；残留变量/NO_PROXY 错误让回环错误走代理。 |
| AC-06 · P2 启动与推送 | `packages/ui-mac/src/main/server.test.ts` 既有 FakeChild/startCalls 与 shell-cache 用例：缓存先应用，fork 后异步 fresh 到达；检查启动命令与同一 child 后续更新、豁免执行读新值，fork 次数不增加 | integration：受影响 PR、夜间；单元 1 末；副作用测试保持现有隔离方式 | 只在 index 启动时计算会缺第二条更新；execution-host 捕获旧对象会生成旧代理环境；sidecar 调 Electron 会在其运行环境失败。 |
| AC-06 · P3 main 传输语义 | `packages/ui-mac/src/main/main-cloud-http-client.test.ts`、`packages/ui-mac/src/main/pinned-files.test.ts`，以及 `remote-catalog-transport.cases.ts` 的 `subprocess-cases.test.ts` 具名宿主：刷新前后请求切换传输，headers/signal/流/redirect 不丢；pinned 手工处理允许的跳转 | integration：受影响 PR、夜间；单元 1 末 | dispatcher 固化时第二次请求仍走旧代理；net.fetch 适配破坏 body 流/取消或把 manual 改掉会直接违反响应/下载断言。 |
| AC-06 · P4 认证请求继承 | `codepuppy-auth.cases.ts` 的 `proxy decision routes login and refresh through the configured main outbound transport`：清除代理变量后断言 Mac 的 system 决策，再设环境代理断言 env 决策；各自经真实 OAuth 回调、`refreshTokens` 捕获授权码/续期两次传输，断言未绕回全局 fetch。完整既有认证宿主、`auth-renewal.test.ts`、`main-build-contract.test.ts` 同验 | integration：受影响 PR、夜间；授权续派末，沿用 `.gate-tests` 的字面依赖，不扩大所有 PR 范围 | 任一调用恢复为全局 fetch，配置传输会缺对应 grant，默认 fetch 次数不再为零；Electron 依赖泄漏会使纯 Node 构建契约失败。 |
| AC-06 · M1 四市场检索与安装 | `packages/ui-mac/src/main/plugin-sources.test.ts`：复用 `test-fixtures/plugin-helper/` 的 Claude/Codex 实录清单与归档、`registry/github-registry-{search,version}.json`、`opencode/npm/{search,metadata}.json` 与 `package.tgz`/`provenance.json`；中继 200 不取源站，429/5xx/受控 abort 后恰好一次 origin，两侧失败可重试；保留 `%2F`/query，非白名单 GitHub 直取原址，伪 tarball origin 在请求前拒绝 | integration：受影响 PR、夜间；单元 2 末；10s 用受控时钟/abort，不常驻实等 | 任一市场遗漏改写会缺预期 relay URL；丢转义/查询会错记录；原 get 的限流等待若留下会多次请求而非一次回退。 |
| AC-06 · E1 路由证据 | `packages/ui-mac/src/main/endpoint-route.engine.cases.ts` E1：断言生产 `egress.connect` 失败事件真实记录的 host，保留原路由切换行为与耗时界限 | scenario：`endpoint-route.engine.scenario.test.ts` 夜间；Wave F 可按名一次性记录 E1，不在本轮运行 E1–E6 | host 指错时找不到那条真实失败事件，不能用宽泛删断言伪绿。 |
| AC-04 / AC-07 · R1 引擎真实装载 | `engine-explicit-config.test.ts` 证明 writer 不读取另一个 recorded fork 的平台表；`packages/core/test/codepuppy-explicit-models-reload.test.ts` 在同一 Config 实例的 watched reload 验证 source 重读，未安装 source 时原 content 保持；`codepuppy-platform-catalog.cases.ts` 的 `live engine Config reload...` 执行真实 Config.load / ConfigProviderPlugin，以 sidecar 同形 source 消费新目录：冷启动下载、新增/删除模型、limits / input / variants 更新、治理底表新 ID、baseURL / apiKey 锁定与空平台表 allow-list；`unchanged downloaded catalog...` 保留 fetchedAt 单独变化不 reload 的断言 | integration：受影响 PR、夜间；续派末，沿用既有子进程宿主与临时目录 | 回到 explicit 空表覆盖时无 source 对照失败；不重读 source 会留下旧行/上限；不更新治理底表会缺新增 ID；弱化内联连接优先级会暴露项目端点覆盖。 |
| AC-06 · R1 Chromium 下载与健康探针 | `main-outbound.test.ts` 的 Electron manual redirect / abort 用例与 `pinned-files.test.ts` 的非 env 适配下载，用 ClientRequest 的 redirect / response 事件真实经过生产适配器与下载器；`network-egress-upstream.test.ts` 的 SOCKS-only / SOCKS→HTTP / split PAC / 解析失败表；`endpoint-route.cases.ts` 的 relay health configured transport 用例 | integration：受影响 PR、夜间；R1 末；事件夹具取安装版 Electron 定义，未冒充真实生产网络探针 | 误用 net.fetch(manual) 会触发桩错误；缺 302 Location 下载器不能完成；只读第一 PAC 或不容忍 SOCKS 会丢代理/中断；裸 fetch 不会进入健康探针配置传输。 |
| AC-07 · C1 激活通道/整组单调 | `packages/ui-mac/src/main/remote-catalog.test.ts`、`packages/ui-mac/src/main/catalog-channels.test.ts`：从随包 `resources/catalog-v2/snapshot.json`、`test-fixtures/catalog-v2/producer.json` 与既有 alpha-web testvectors 构造版本场景；stable/preview/dev 各自测试 sequence 1→较新合法组，已有有效缓存亦推进；一成员倒退、同序换摘要或 R13 不匹配整组不写，无该通道的 bundle 不借用 stable | integration：受影响 PR、夜间；单元 2 末；签名测试沿用既有测试签名器与真实格式样本 | stable 硬编码会令 preview/dev 不推进；只看“缓存存在”会卡在 1；逐文档采纳或仅验签会让坏组改变字节/高水位。 |
| AC-07 · C2 崩溃收敛与包保留 | 同 `remote-catalog.test.ts`：用既有 package-store fixture 安装真实 producer 包；在原子状态写失败、状态已写但 DB 失败两处截断，重开再跑同一候选；比较 packages 表记录与已装文件、最终高水位与有效目录 | integration：受影响 PR、夜间；单元 2 末 | DB 先写会在重跑时丢 LKG；文件失败却记高水位、或删库重建，会在失败中间态或已装包比对处失败。 |
| AC-04 · H1 本机热应用链 | `packages/ui-mac/src/main/reload-coordinator.test.ts`、`packages/ui-mac/src/main/engine-explicit-config.test.ts`：驱动下载变化订阅→真临时目录 pin→通知→非 force reload 请求；重建 provider 配置读新平台/BYOK 行；pin 写失败不广播、不排 reload。复用 #1896 的 V4 consumer fixture 与随包 ByokCatalogV2 | integration：受影响 PR、夜间；单元 3 末；跨模块验证复用本文件已有真实 ReloadScheduler 组合 | 少订阅仍读旧应用文件；只通知 picker 不重建配置则引擎配置仍旧；force/connectorChange 设置错误会被请求参数与重启计数拦下。 |
| AC-04 · H2 选择器与在途回合 | `packages/ui-mac/src/renderer/codepuppy-ui/codepuppy-composer-model.component.test.ts` 的既有 component harness 验证通知后重读、退订与保留当前选择；Wave F 在运行中的 Electron 应用记录一次生产入口验收（命令/操作与输出入 PR 证据）：忙时更新平台/BYOK，当前 turn 前缀不变，空闲后下一回合读新目录，sidecar PID/generation、窗口 reload 次数不变；不把这次测量新增为常驻 IPC 单测 | component integration：受影响 PR、夜间；真实在途回合 scenario：夜间/Wave F，后续 brief 指名才在 lane 运行 | 只广播没有订阅时旧模型仍在；中途强制 reload 会中断/改变前缀；用 respawn 代替 reload 会改变 PID/generation 或刷新窗口。 |
| AC-04 · H3 身份隔离保持 | 复用 `subprocess-cases.test.ts` 中 `credential-hot-apply.cases.ts`、`codepuppy-auth.cases.ts` 的具名既有用例；只读核对 `codepuppy-auth.ts` 的 identity-change 调用仍在，纯续期不进入目录/身份 respawn | integration：最终相关集一次；完整身份在途验收归 Wave F | 去掉 identity-change 会使旧身份交付未中止；把目录变化挂进身份路径会让纯目录/续期增加 fork。 |
| AC-04 · F1 反馈 IPC | `packages/ui-mac/src/main/feedback-ipc.test.ts`（新增模块的同名宿主）：经注册的 handler 提交，观察 web 域 `/api/feedback` 的 POST/body 与客户端 request-id，响应/网络错误透传；以端点真实样例作请求/响应夹具。`packages/ui-mac/src/main/ipc-channel-binding-census.test.ts` 核对 preload/main 配对 | integration：受影响 PR、夜间；单元 3 末；端点实发探针归 Wave F | 漏注册/错走 platform 域/renderer 直发或未接客户端，实际 handler 请求与错误断言失败。 |
| AC-07 · 已交付前提保持 | 复用 `codepuppy-platform-catalog.cases.ts` 的旧 V3 cache 拒绝与 BYOK 离线行为（经 `subprocess-cases.test.ts` 按名运行），检查本 diff 无平台计价 seed、无 packages.db 删除；技能保护继承 Phase 0 `limit.context <= 0` 闸，不另写第二套 | integration：最终相关集一次；diff 检查为一次性证据 | 放回 V3 LKG 会让平台段出现缺 limits 行；添加静态计价或删库无法通过数据与范围核对。 |

文档证据仅为本节人工核实、链接/路径存在性、`git diff --check` 与只读文档合同检查；不写标题/措辞测试。测试依赖使用字面 import/fixture 路径，只有实际新增动态读盘才补对应 `.gate-tests` reads，不能改为全树扫描。Wave F 再核真实系统代理/仅环境代理下的登录、清单、SSE，以及香港中继/源站至少一侧可达的四市场检索安装和两侧失败提示；这不是本轮 PLAN 的已完成证据。

### 偏离记录

1. 2026-12-03 · PLAN · **必要接线文件明确列出。** 派单的约 12–15 文件估算未完整计入 `server.ts`、`sidecar-protocol.ts`（启动/控制消息）、`ext-ipc.ts`（复用现有 reload 请求方）及 `packages/ui-mac/src/preload/index.ts`、`packages/ui-mac/src/preload/types.ts`、`packages/ui-mac/src/renderer/codepuppy-ui/codepuppy-composer.tsx`（通知的真实消费者）；表中逐项列明，预计运行文件约 19 个。它们是同调用链的最小接线，不扩大到 #1897 排除文件。`sidecar-env.ts`、`catalog-refresher.ts`、`codepuppy-models.ts` 与 `codepuppy-live-allowlist.ts` 优先原样复用。
2. 2026-12-03 · PLAN · **场景证据不混入轻量实施测试。** E1–E6 的当前入口是 scenario 宿主；catalog refresher/IPC wiring 同样已有 scenario 宿主。只安排必要断言同步与夜间/Wave F 证据，不承诺在 15–25 分钟 lane 内跑完整实引擎/真实计时集。本轮不跑测试套件，后续 ship 再执行 PR 门与推送守卫。

3. 2026-12-03 · 单元 1 · **无 Electron 的默认传输接缝。** 新增 `packages/ui-mac/src/main/main-outbound.ts` 与 `packages/ui-mac/src/main/main-outbound.test.ts`，只保存 main 注入的 fetch，不 import Electron/auth；`main-cloud-http.ts`、包 ZIP、marketplace、pinned 文件静态消费它，避免纯 Node/sidecar 构建入口动态 import 主进程云客户端。`packages/ui-mac/src/main/sidecar-env.ts` 从复用改为新增 `EgressProxyEnvV1` 与 `withEgressProxyEnv`（保留 Redacted 环境值，统一删除旧代理别名）；启动沿用 `fence.originalProxyEnvironment` 字段，sidecar 用 getter 消费当前推送值，不修改 `installExecutionHost` 的调用签名。
4. 2026-12-03 · 单元 1 · **相关测试同步。** `packages/ui-mac/src/main/network-egress-upstream.test.ts` 新增环境→系统热切换/多源解析/回环用例，旧系统测试清除测试进程代理变量；`packages/ui-mac/src/main/server.test.ts` 给 Electron 边界补 system resolver，并在真实异步 shell refresh 用例中钉住回调先见缓存、后见 fresh；`packages/ui-mac/src/main/package-manager-execution.test.ts` 将原用户代理夹具放到 main 环境，保持命令级 unset 的原行为。红证据：新代理用例在旧实现因缺 `upstreamProxyDecision` 失败（0 pass / 1 fail），实现后 1 pass。所有测试按续派规则经 `gate slot --`。

5. 2026-12-03 · 单元 2 · **整组提交复用 DB 属主。** `packages/ui-mac/src/main/packages-store/channel-state.ts` 抽出原防回滚比较供磁盘已验状态复用，并给 `recordChannelVerification` 加同步发布回调：在既有序列化事务内重验高水位、写原子状态文件、再写 DB 行，避免另写高水位 SQL。`catalog-channels.ts` 的 `advanceCatalogSnapshot` 校验整组、当前磁盘与 DB 三者，回调内再读当前状态合并其他通道。`readCachedCatalog` 现在显式接受 channel，不保留 stable 隐式值。
6. 2026-12-03 · 单元 2 · **证据与替代断言。** `packages/ui-mac/src/main/plugin-sources.test.ts` 新增真实四市场样本的 relay-only 安装/检索和 429/503 单次回源；原限流等待改为一次回源，原缓存用例精确列出新增中继 URL，失败源重试用例同时让 relay/origin 失败。`packages/ui-mac/src/main/catalog-channels.test.ts` 覆盖 stable/preview/dev、低序拒绝、文件写失败、DB trigger 中断、重开 store 后相同输入收敛；`packages/ui-mac/src/main/remote-catalog.test.ts` 在实际安装 GitHub/Supabase 后复刷确认记录仍在。`packages/ui-mac/src/main/endpoint-route.engine.cases.ts` E1 取注册表 preferred.platform 的真实 host，并同步新的 system resolver 测试边界。两条新行为用例在旧实现分别因缺中继与缺整组推进函数失败；单元相关集 117 pass / 0 fail。

7. 2026-12-03 · 单元 3 · **热应用与真实选择器接线。** `models-ipc.ts` 增加原子 pin→通知→请求重载的应用入口，`index.ts` 先订阅再触发 boot refresh，避免首份快速下载漏通知；`ext-ipc.ts` 返回的本机目录重载入口复用 interactive/automation 两个现有 coordinator，不 force、不标 connectorChange。实读发现弹出选择器自己也持有目录状态，因此除原表的 composer 外，还需 `packages/ui-mac/src/renderer/codepuppy-ui/codepuppy-composer-model.tsx` 订阅/退订并重读目录；`packages/ui-mac/test-component/preload-stub.ts` 与 `packages/ui-mac/test-component/codepuppy-composer-model.cases.ts` 同步新订阅能力、覆盖开着选择器时的事件与卸载退订。这个共享组件夹具的直接消费者会进入受影响选择，不改全局 setup 或测试层。
8. 2026-12-03 · 单元 3 · **契约与证据。** `packages/ui-mac/src/main/feedback-ipc.ts` / `packages/ui-mac/src/main/feedback-ipc.test.ts` 以 `alpha-web@c93a2072dc03afe4413d1b790c6c8484a21e23cd` 的 `app/api/feedback/route.ts`、`lib/user-reports.ts` 与 `tests/user-reports.test.mjs` 正样本核实公开匿名 JSON 提交（分类 ux/model/other），经客户端 none 域，沿用客户端的 HTTP/network 错误分类，不复制上游内容长度校验或限流。`packages/ui-mac/src/main/codepuppy-platform-catalog.cases.ts` 新增原子应用、同 generation、忙时零 reload/空闲一次 reload、写失败零通知的真实 scheduler 组合，并把平台/BYOK 的下一次 fork 断言改为同代热应用；`packages/ui-mac/src/main/subprocess-cases.test.ts` 对应宿主 18→19。选择器新用例在旧实现因无订阅而红，热应用用例因缺应用入口而红；在途真实 turn 前缀/PID/窗口证据仍按 H2 留给 Wave F，不冒充本地桩已覆盖。
9. 2026-12-03 · 单元 3 · **行为文档同步。** `docs/runbooks/model-catalog-updates.md` 的 BYOK 探针与生效时机原写“等下一次引擎启动”，本次改为目录立即原子应用、引擎空闲后下一回合生效，保留显式身份变更重启。该文件是这次行为变化的直接 runbook 属主，不改其他文档或受保护规则。
10. 2026-12-03 · 收尾 · **AC-06 接缝缺口及续派授权。** 首轮发现 `packages/ui-mac/src/main/codepuppy-auth.ts:650,888` 的 OAuth 换令牌/续期仍直接调用 Node 全局 fetch，因原排除边界交回编排器。编排器核实它们距 #1897 的 `:277–397` hunks 超过 250 行后，明确授权本片仅将两处请求接入已实现的无 Electron 依赖 `main-outbound.ts`；续派按偏离 12 补齐，不装全局 fetch hook、不改身份处理。
11. 2026-12-03 · 收尾 · **范围与本机证据。** 实际约 23 个运行文件、13 个测试/夹具文件、2 份文档（含本计划），比最初约 19 个运行文件多出的传输、共享环境、DB 发布与真实选择器落点均已在偏离 3、5、7 说明；本轮约 32 分钟（含 gate slot 排队），未运行 scenario 或全门。单元 1 相关命令合计 132 pass / 1 skip（既有无 HOME 子例），单元 2 三文件 117 pass；单元 3 反馈 1 pass、热应用宿主 19 子用例、选择器宿主 127 子用例、reload/config/census/build 33 pass；更广直接消费者 68 pass + 7 隔离宿主通过。最终 census/build/反馈复核 11 pass，ui-mac typecheck 通过。真实在途 turn、生产大陆网络及 Wave F 发布证据按原计划交集成验收。
12. 2026-12-03 · AC-06 续派 · **认证传输接线收口。** 按本次编排器授权，仅在 `codepuppy-auth.ts` 静态导入纯 `mainOutboundFetch` 并替换 `exchangeCode` / `doRefresh` 两次调用，保留显式身份变更 respawn 与续期语义；无 Electron-only 或 `main-cloud-http` 动态 import。`codepuppy-auth.cases.ts` 复用既有 OAuth 响应样本增加 system/env 表驱动 integration 用例，静态 import 使选择器可追踪；非 Mac 只运行 env 分支，`subprocess-cases.test.ts` 对应计数为 Mac 68、其他平台 67。移除接线时新用例实测 0 pass / 2 fail（配置传输缺少两个 grant），接线后 2 pass / 0 fail。所有运行命令均在 `packages/ui-mac` 通过 `gate slot --`：`bun test ./src/main/codepuppy-auth.cases.ts -t 'proxy decision routes login and refresh'` 2 pass；`bun test src/main/subprocess-cases.test.ts -t 'purpose-keyed platform access token bundle auth flow'` 1 宿主 pass（完整认证 68 子用例）；`bun test src/main/main-build-contract.test.ts src/main/auth-renewal.test.ts src/main/main-outbound.test.ts` 18 pass（分别 5、12、1）；`bun run typecheck` 2,179 文件零类型错误。`affected-tests --list` 为 `affected tests: 380 of 814 test files`，未扩大所有 PR 选择范围；本计划 frontmatter/本地链接与文档索引只读检查通过。续派共改 1 个运行文件、2 个既有测试文件及本计划，约 6 分钟；偏离 10 的接线缺口关闭，真实网络与在途会话证据仍归 Wave F。

13. 2026-12-03 · R1 续派 · **回归证据与范围增补。** 审查 delta 明确授权注入模块原 `:299–316` 的模型块，权限/HUB 与 ext 仍排除。复用 `packages/ui-mac/src/main/engine-explicit-config.test.ts`、`packages/ui-mac/src/main/codepuppy-platform-catalog.cases.ts`、`packages/ui-mac/src/main/codepuppy-config-injection.test.ts`、`packages/ui-mac/src/main/main-outbound.test.ts`、`packages/ui-mac/src/main/pinned-files.test.ts`、`packages/ui-mac/src/main/network-egress-upstream.test.ts`、`packages/ui-mac/src/main/endpoint-route.cases.ts` 及 `packages/ui-mac/src/main/subprocess-cases.test.ts`。旧实现红证据均经包内 `gate slot -- bun test`：main fork 重建缺少 platform provider；实际 Config/Provider 装载链在 Location 重建后仍含已删除 `gemini-4-neon`；SOCKS 探测抛 EPROXYCONFIG；相同目录触发 1 次多余 reload；relay 探针未进入配置传输；Electron manual 适配器导出缺失。新增均属 integration，使用既有 V4 producer 与 Chromium/Electron 事件样本，真实 Config.load 与 provider 插件运行在隔离临时目录；模型更新/删除断言不依赖手工合并逻辑。`endpoint-route.test.ts` 与 `codepuppy-platform-catalog.test.ts` 当前不存在，分别由既有 endpoint-route / effective catalog 子进程宿主执行（8 / 21 子例），不新增票号宿主、不扩大 PR 全选范围。
14. 2026-12-03 · R1 实施 · **六项修复与核验。** main 显式层读取 `generationBootstrap(purpose) ?? tryCodePuppyBootstrap()` 并核对 userData，完整写 providers / policies / model；内联模型块只去掉各 provider 的 models，保留 settings / name / package / policies / provider allow-list 原属主。适配器为 manual 使用同一 Electron Session 的 net.request，截获 3xx 后取消跟随，正常响应保留流、AbortSignal 与自定义头，不向 Node/sidecar 加 Electron runtime import；`index.ts` 仅局部替换非 env 调用。系统发现按目标顺序扫描 HTTP(S)，SOCKS-only 或失败返回回环 bypass，不改环境代理优先级；无需另改 server。热应用在 pin 前后比较现有 getModelCatalog 的语义投影（不含 fetchedAt）；通知照常、仅内容变更才请求 reload。反馈注释改为中性中文；健康探针静态消费 mainOutboundFetch。

R1 核验命令均从 `packages/ui-mac` 经 `gate slot --`：`bun test src/main/engine-explicit-config.test.ts src/main/codepuppy-config-injection.test.ts src/main/network-egress-upstream.test.ts src/main/main-outbound.test.ts src/main/pinned-files.test.ts src/main/codepuppy-endpoints.test.ts src/main/old-name-scan.test.ts src/main/main-build-contract.test.ts src/main/ipc-channel-binding-census.test.ts` 首次 105 pass / 1 fail（自定义节点旧 inline-model 断言）；把同一断言移至实际 explicit 输出后，`bun test src/main/codepuppy-config-injection.test.ts src/main/network-egress-upstream.test.ts` 44 pass / 0 fail。其余已通过文件不重跑，各文件最终为 12 / 32 / 12 / 2 / 13 / 15 / 10 / 5 / 5 pass，合计 106。`bun test src/main/subprocess-cases.test.ts -t 'effective catalog|endpoint route authority'` 2 宿主通过（目录 21、路由 8 子例）。更广直接消费者 `mcp-server-derivation.test.ts`、`config-injection-throat.test.ts`、`reload-coordinator.test.ts`、`ecosystem-import.test.ts`、`cloud-mcp-header.test.ts`、`codepuppy-builtin-policy.test.ts`、`codepuppy-behavior.test.ts` 同次 81 pass。`bun run typecheck` 2,185 文件零类型错误；新增测试的模态/变体断言按实际引擎 Schema 校正为输入数组与保留标准 none 档，删除/上限回归判据未放宽。`affected-tests --list` 为 `affected tests: 386 of 814 test files`，无全选。R1 共 8 个运行文件、8 个既有测试文件及本计划，约 20 分钟；不改 ext、权限/HUB hunks、锁文件或生产状态。真实外网与在途 turn 的 Wave F 证据范围不变。

15. 2026-12-03 · PR gate 续派 · **按六项确定失败收口。** 恢复 `injectCodePuppyConfig` 的完整 providers（含 models / limits / capabilities / variants）；模型优先级修正在 `packages/core/src/config.ts` 的装载边界，explicit 提供 models 时整表替换启动 content 的同名表，空表也有效；content 的 settings / name / package / env / options 等仍在项目文档之后。main 重写显式文件后同步已有治理底表，避免新 ID 缺席。`main-outbound.ts` 仅保留请求/响应事件的最小结构类型，零 Electron namespace/runtime import；index 恢复原顶层 import 锚，ready 后再惰性取 net/session。MCP 上游 URL 用正则校验版本前缀；renderer 补订阅桩并允许部分 harness 缺省；npm 下载计数只认源站；围栏消息没有实际 HTTP(S) 上游时记录 `{}`，子进程回环绕过不变。完整注入恢复后先复现目录用例 20 pass / 1 fail（删除行残留），再由 Core 修正转绿。现有引擎夹具原本只往 content 补请求模型，新优先级使 turn-failure 的 6 个平台用例收到 model unavailable；在 `test-component/codepuppy-engine.ts` 与 `bootstrap-launch-parity.engine.cases.ts` 把夹具模型同步给 explicit 后恢复，未放宽凭据/错误断言。启动 record 仅增补 R1 已新增的 explicit providers / policies，不改凭据头或代理断言。本轮 8 个运行文件、8 个既有测试/夹具文件、1 个记录与本计划，共 18 文件；无 ext/schema/权限块/锁文件变更，无新增依赖或配置开关，合为续派要求的一个提交。

16. 2026-12-03 · PR gate 续派 · **核验与基线区分。** 所有运行均包 `gate slot --`；ui-mac 的 bun test 从包目录执行。`bun test src/shared/route-authority-ratchet.test.ts src/main/keychain-boot-order.test.ts src/main/install-from-source.test.ts src/renderer/codepuppy-ui/session-workspace/permission-single-surface.test.ts src/main/byok-key-migration.test.ts src/main/codepuppy-reasoning-badge-parity.test.ts src/main/engine-explicit-config.test.ts src/main/codepuppy-config-injection.test.ts src/main/old-name-scan.test.ts src/main/main-outbound.test.ts src/main/pinned-files.test.ts src/main/main-build-contract.test.ts src/main/ipc-channel-binding-census.test.ts` 为 206 pass / 0 fail。修正夹具后的 `bun test src/engine-adapter/engine-cases.test.ts src/main/engine-cases.test.ts -t 'turn-failure.engine.cases|bootstrap-launch-parity'` 为 2 宿主通过（9 + 1 子例）；`bun test src/main/byok-key-migration.test.ts src/main/codepuppy-reasoning-badge-parity.test.ts src/main/subprocess-cases.test.ts src/main/engine-cases.test.ts -t '迁移|远程目录新增|手段自证|桌面提交层|矩阵|effective catalog|image-input-capability'` 为 8 pass（包含命中的 naming-resume 宿主 2 子例；目录 21、图片 6 子例）；`codepuppy-platform-catalog.test.ts` 仍不存在，用 effective catalog 既有宿主验证。更广直接消费者 `server.test.ts`、`package-manager-execution.test.ts`、`plugin-sources.test.ts`、`codepuppy-composer-model.component.test.ts` 为 130 pass / 1 个已有 skip / 0 fail，未重跑。根 `bun run typecheck` 由 turbo 在各包执行，为 40/40 通过，涵盖 ui-mac、core、ext、schema、contracts-consumer。`affected-tests --list` 为 `affected tests: 412 of 814 test files`，Core 配置与共享引擎夹具带来选择范围扩大，无全选。

额外 Core 直接消费者：包内 `bun test test/config/config.test.ts test/config/reload.test.ts test/config/provider.test.ts` 为 104 pass / 5 fail，新增优先级断言通过。5 项均是既有 wellknown 装载/策略/恢复/诊断断言：`packages/core/test/config/config.test.ts:439`、`:575`、`:893`、`:986`、`:1119`；在同一 gate slot 内临时恢复 `af94cbd05e` 的 `src/config.ts`，只运行这 5 个具名用例，仍为 0 pass / 5 fail，随后还原本轮改动。基线命令/输出在 `/tmp/1898-gate-core-baseline.log`，最终类型与精确失败集日志在 `/tmp/1898-gate-final-workspace-types.log`、`/tmp/1898-gate-failing-files.log`、`/tmp/1898-gate-engine-green.log`、`/tmp/1898-gate-final-model-paths.log`。遗留交编排器判定旧 wellknown 断言去向，本轮不扩修；server 的已登记 `#1859` skip 保持原状。未跑 bin/check / gate run / codepuppy-check，未 push / PR / merge。

17. 2026-12-03 · Pre-ship 续派 · **上游边界与夹具身份。** `packages/core/test/config/config.test.ts` 恢复为 origin/alpha 字节；上一轮增加的显式模型优先级断言迁到 `packages/core/test/codepuppy-explicit-models-reload.test.ts`（ADR-043 自有命名，沿用 `.gate-tests` 的 Core 测试 glob，无门控声明变更）。集成层运行真实 Config 装载，增加仅 content 启动的对照，不引入测试层或运行 API。包内 `gate slot -- bun test test/codepuppy-explicit-models-reload.test.ts` 为 1 pass / 0 fail（8 断言）。先提交这份最终 Core 树，再以 `gate slot -- bun packages/ui-mac/test-fixtures/engine-adapter-sampler/sample.ts` 取真实样本；夹具另一个提交不再修改 Core，最终提交后复验其 tree 身份。偏离 16 的 wellknown 观察保留为历史证据，本轮不重跑或修复旧用例。

18. 2026-12-03 · Pre-ship 实测 · **固定树后重采。** Core 测试迁移提交 `c1dd542000` 的 `packages/core` tree 为 `cd2c0c7f67d645f2282e99daaeeea35af8e2cded`。既有 sampler 完整运行退出 0，重采 `packages/ui-mac/src/engine-adapter/fixtures/` 下 17 份 JSON：approval-actions、catalog、command、continue、events、files、lineage、parity、passthrough、permission-asked、permission-reply、question、read-tool、routes、todo、tools、turn-diff；各 `_engine.packages["packages/core"]` 均等于该 tree，时间/事件 ID/真实响应随样本更新，不手改身份。`gate slot -- bash scripts/north-star-guard.sh` 为 `zero upstream package edits`、退出 0；Core 包内 `gate slot -- bun run typecheck` 为 2,116 文件零类型错误；Core 新测试 1 pass、ui-mac 的 fixture-identity / execution-file-sites 两文件 7 pass、ext 的 authority-registry 5 pass，共 13 pass / 0 fail。采样和检查日志在 `/tmp/1898-surgical-sampler.log`、`/tmp/1898-surgical-north-star.log`、`/tmp/1898-surgical-core-types.log`、`/tmp/1898-surgical-core-test.log`、`/tmp/1898-surgical-ui-tests.log`、`/tmp/1898-surgical-ext-tests.log`。`affected-tests --list` 为 `affected tests: 416 of 815 test files`，新文件按原 glob 选中，无全选。提交夹具只触碰 ui-mac 与本计划，不改变已固定的 Core tree；按续派在该提交后另验 fixture-identity。

重采后一次性运行 14 个直接读取夹具的既有 adapter 测试文件（command-reply、permission-reply、failure-code、tool-display、todo-route、file-watcher、permission-shape、event-projection、projection-parity、tool-shapes、staged-attachment、turn-diffs、passthrough-reads、contract-cases）：包内 `gate slot -- bun test` 为 173 pass / 0 fail，日志 `/tmp/1898-surgical-fixture-consumers.log`；仅回放该次真实样本，不另跑引擎剧本或全量门。

19. 2026-12-03 · codepuppy/m 擦除续派 · **先保留回归证据。** 编排器将七项门控失败归到同一 Config 装载规则，授权改为与 I-20 同形的进程内 inline-config source。先把自有 `packages/core/test/codepuppy-explicit-models-reload.test.ts` 的旧优先级断言替换为未安装 source 的真实契约：explicit 的空 models 不得抹掉独立 content 中的模型。Core 包内 `gate slot -- bun test test/codepuppy-explicit-models-reload.test.ts` 在未修复实现上为 0 pass / 1 fail，收到 `{}` 而非内联 stale 模型，日志 `/tmp/1898-inline-red.log`。后续实现恢复 writer / 测试宿主原行为，由 sidecar 在每次 Config 装载时提供新鲜内联配置；治理底表更新归目录应用入口。此条取代偏离 14–17 的 explicit-model 覆盖方案，其他代理与目录验收不变。

20. 2026-12-03 · 模型刷新源实施 · **默认配置契约不再由 explicit 改写。** `packages/util/src/codepuppy-credentials.ts` 增加两个获授权 source 函数；默认逐字返回 fallback，source 使用进程内 Symbol.for 槽，sidecar 安装并在启动失败/stop 清理。Core 在每次 load、凭据代入之前读取；取消整个 explicit 模型覆盖分支。`engine-explicit-config.ts`、`test-component/codepuppy-engine.ts`、`bootstrap-launch-parity.engine.cases.ts` 与 `.record.json` 均恢复 origin/alpha 字节，移除镜像合成模型的补偿。models-ipc 只在语义变化、已有治理底表时用同代 bootstrap 重建 models.json 后请求 reload；原有 fetchedAt 去重保留。真实 Config/Provider 测试按 sidecar 同形注册 source 并 finally 撤销，验证新目录模型集合/limits/图像能力/variants/删除、连接锁定及治理底表新增 ID。main writer 的隔离用例验证 recorded-fork 不污染显式平台模型表。

包内命令全部经 gate slot：Core `bun test test/codepuppy-explicit-models-reload.test.ts` 为 2 pass / 0 fail（15 断言，含同一 Config 的 watched reload）；ui-mac `bun test src/main/engine-explicit-config.test.ts src/main/endpoint-route-fence.engine.test.ts src/main/main-build-contract.test.ts` 为 18 pass（12 / 1 / 5）；既有 effective catalog 子进程宿主完整 21 子例通过，实际宿主文件仍为 `subprocess-cases.test.ts`。两个引擎宿主按 `attachment-codemode-read|local-artifacts|desktop package lifecycle|sidecar-stop-pending-approval|unattended-run|bootstrap-launch-parity` 筛选，6 宿主通过（分别 3 / 1 / 11 / 3 / 16 / 1 子例）。七项原失败及启动 parity 全部转绿，不改 ext 或测试宿主计数。更广直接消费者：util 既有 credentials 15 pass，Core stored-credentials 5 pass，ui-mac execution-file-sites / sidecar-credentials / config-injection / IPC census 共 54 pass；根 `gate slot -- bun run typecheck` 经 turbo 在各包执行为 40/40，通过全部工作区类型检查。north-star-guard 退出 0、zero upstream package edits。日志统一在 `/tmp/1898-inline-{core,ui-full,ui-iterate,engine-seven,workspace-types,util-related,core-related,ui-related,north-star}.log`。本次定稿改动 11 个代码/测试/记录文件及本计划；按续派先提交 Core / util，再运行 sampler 刷新 17 份夹具，最终提交后另验身份。

21. 2026-12-03 · 刷新源定稿后重采 · 回归提交 `01d231fd16`、实现提交 `3c34215cc1` 后，Core tree 固定为 `fdf8dabc2f7e8fcf9fc4423d6ad71c8864872b11`，util tree 为 `cf11e36b89bea0d9ce5c9b3bb1d542aefcc4c2a7`。根目录 `gate slot -- bun packages/ui-mac/test-fixtures/engine-adapter-sampler/sample.ts` 退出 0，真实重采原有 17 份 JSON，逐份核对两个包的 `_engine` tree 一致；无手写样本或身份。ui-mac 包内 `gate slot -- bun test` 运行 fixture-identity 与偏离 18 的 14 个直接夹具消费者，共 178 pass / 0 fail（573 断言），日志 `/tmp/1898-inline-fixtures.log`；采样日志 `/tmp/1898-inline-sampler.log`。最终夹具提交仅含 `packages/ui-mac/src/engine-adapter/fixtures/*.json` 及本计划，不改变已固定的引擎包树，按 brief 在提交后另验 fixture-identity。`affected-tests --list` 为 `affected tests: 427 of 815 test files`，相较上一轮 416 增加 11，来自已有 util 凭据模块与 Core 装载链的静态依赖；无 `.gate-tests` 或全选规则变更。文档索引检查为 current、本计划 frontmatter/本地链接零 findings；plan-drift 在实现提交后为 66 changed file(s), all in the plan。本轮约 12 分钟，连同重采共 29 个文件；未运行全门、未 push / PR / merge，未触碰并行 lane 的 ext / schema / 权限块。
