---
id: PLAN-desktop-cloud-standardization
title: 桌面端云能力标准化 实施计划
summary: alpha-code 的桌面端云能力标准化实施切片。#1895 合入两份契约锁文件、分级解码与生成类型，建立主进程八域网关底座，并退役随包办公技能与 codepuppy_register 工具；跨仓规格与设计只给链接。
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
