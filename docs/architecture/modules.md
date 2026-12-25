---
id: ARCH-modules
title: Code Puppy 模块地图
kind: architecture
status: active
summary: 标明桌面宿主、引擎、共享契约和上游工作区包的边界。
owners: [owner]
last_reviewed: 2026-12-25
review_after: 2027-06-22
---

# Code Puppy 模块地图

## 原生桌面职责与成功信号

从[工作区](../../codepuppy-desktop/Cargo.toml)定位模块，按[依赖和属主](../../scripts/native-architecture/baseline/architecture.json)、[契约](../../scripts/native-architecture/baseline/contracts.json)和[公开入口](../../scripts/native-architecture/baseline/module-standards.json)查细节。局部目标从职责和可观察结果得出，不另设每包目标文件。下表描述分工，是否实际接通须看入口证据。

| 入口 | 按什么边界修改和验证 |
|---|---|
| [桌面宿主](../../codepuppy-desktop/apps/desktop/src) | bootstrap 启动，composition 唯一装配，windows、navigation、commands、shell 管窗口与命令。bindings 转换动作，application 协调用例，runtime 监督任务与资源。追踪取消和释放 |
| [功能页面](../../codepuppy-desktop/features) 与 [UI](../../codepuppy-desktop/crates/codepuppy-ui) | 通用控件与各产品入口分开。验证从界面动作到快照更新，包括不可用原因 |
| [设置](../../codepuppy-desktop/crates/codepuppy-settings) 与 [存储](../../codepuppy-desktop/crates/codepuppy-storage) | 前者决定合并与写入，后者处理本地介质。验证保存、重开和失败恢复 |
| [会话](../../codepuppy-desktop/crates/codepuppy-session) 与 [引擎](../../codepuppy-desktop/crates/codepuppy-engine) | 前者处理草稿、准入及消息投影，后者适配 OpenCode。验证发送、取消与对账 |
| [其他领域和平台](../../codepuppy-desktop/crates) | account、models、cloud 管身份、目录和云操作。permissions、extensions、automation 管审批、扩展和调度。workspace、preview 管工作区与预览。platform 对接系统与外部网络。contracts 管共享无 I/O 类型。验证各自端口的输入、失败和回收 |

按需执行 `bun scripts/native-architecture/impact.ts --module codepuppy-session --compact`。改变端口时检查调用与实现，跟踪未解析项。跨域判断回到[权威登记](codepuppy-authority-registry.json)、[工程约束](constraints.md)与[原生门禁总表](../../scripts/native-architecture/README.md)；双端替换就绪度与能力对照见 [T22/T24/T25/T26 评估](../verification/2026-12-22-c6-t24-t25-t26-readiness/README.md)。

**模块内修改。** 先找[写入者和端口](../decisions/ADR-060-native-desktop-boundaries.md#模块内聚与最小接口)，再按[作用域与用例](https://github.com/impharaon/alpha-work/blob/main/docs/specs/codepuppy-native-upgrade/design.md#614-模块内部结构与接口分工)定位本次涉及的局部命令、只读快照、实际实现与结清路径。变更草稿先查 session，计划摘要查 automation，快照发布查 extensions 和 storage，配置实际生效查 engine。跨域路径由 application 衔接。按[回执边界](../decisions/ADR-059-native-runtime-lifecycle.md#回执失效后的责任)补独立反例。

## 同仓包与旧端实现参考

以下 Electron、TypeScript、IPC 组织仅解释对应包，不能据此约束原生内部实现。

同仓包一栏列出当前包清单里的依赖声明。具体运行路径见[架构概览](overview.md)；
已从当前树移除的模块保留固定提交的历史入口。
新增依赖须符合[架构约束](constraints.md)和[上游边界](upstream-integration.md)。

| 模块 | 职责 | 当前同仓依赖 | 不许依赖 | 共享概念的权威文件 |
| --- | --- | --- | --- | --- |
| `codepuppy-desktop/` | Rust + Rune 原生桌面候选工作区（1 个宿主入口 `apps/desktop`、7 个 `features/*` 功能包、15 个 `crates/codepuppy-*` 核心领域/UI/适配/契约包；生产尚未替换 Electron 客户端） | 内部严格按六层单向 DAG（`ADR-060`、`ADR-061`），通过独立进程连接受管 OpenCode 引擎 | `opencode-ai`（引擎专用）、`opencode-kit`（UI/Feature 禁用）、Electron/WebView 直连、跨领域互引 | [工作区](../../codepuppy-desktop/Cargo.toml)、[门禁](../../scripts/native-architecture/check.ts) |
| `packages/app/` | 上游应用界面和上下文 | `client`, `core`, `schema`, `session-ui`, `ui` | 见架构约束 | `git show 51a1d4930370e373177e32b86cf51d0ceb415c15:packages/app/package.json` |
| `packages/cli/` | 新引擎命令行入口 | `core`, `server`, `tui` | 见架构约束 | [入口](../../packages/cli/package.json) |
| `packages/client/` | 新引擎客户端和生成的协议接线 | `protocol`, `schema` | Core、Server 的运行时代码 | [入口](../../packages/client/package.json) |
| `packages/codemode/` | 工具编排的代码执行模块 | 无已核实的同仓清单依赖 | 见架构约束 | [入口](../../packages/codemode/package.json) |
| `packages/codepuppy-engine-native/` | 受管引擎构建时可换上的 Rust AI SDK：`src/` 是链接固定上游 `opencode-ai` 的 Node-API 模块，`engine/` 是适配层与引擎构建插件。凭据、钩子、发送与重试仍由引擎负责 | `ai`、`ai-rs` 的 `opencode-ai` | 桌面 crate、运行时开关、回退到 TypeScript | [构建插件](../../packages/codepuppy-engine-native/engine/vite.ts)、[适配层](../../packages/codepuppy-engine-native/engine/text-operations.ts)、[T12 记录](../verification/2026-12-24-t12-rust-ai-sdk-engine/README.md) |
| `packages/codepuppy-kernel/` | 纯 TS 插件包 V2 文法、生态适配器、目录解码、规范 JSON 与同步 SHA-256；跨进程和官网目录发布链共用 | 无运行时依赖 | Node、Electron、`@opencode/*` | [IR 与修订号](../../packages/codepuppy-kernel/src/plugin-package.ts)、[严格解码](../../packages/codepuppy-kernel/src/decoder.ts)、[目录](../../packages/codepuppy-kernel/src/plugin-catalog.ts)、[适配器](../../packages/codepuppy-kernel/src/plugin-conversion.ts)、[自包含 tarball](../../scripts/build-kernel-tarball.ts) |
| `packages/codepuppy-contracts-consumer/` | Code Puppy 消费跨仓固定契约的接线和测试 | 无已核实的同仓清单依赖 | 见架构约束 | [入口](../../packages/codepuppy-contracts-consumer/package.json) |
| `packages/console/` | 上游控制台 | 无已核实的同仓清单依赖 | 见架构约束 | `git show 5de6a1399db0a236190d2febdb3457b9660c9754:packages/console` |
| `packages/containers/` | 上游容器资料 | 无已核实的同仓清单依赖 | 见架构约束 | `git show 44fc9d2a651e72f8c9649d9a33555687d19c1a30:packages/containers` |
| `packages/core/` | 新引擎核心会话逻辑 | `effect-drizzle-sqlite`, `effect-sqlite-node`, `llm`, `plugin`, `schema` | Server | [入口](../../packages/core/package.json) |
| `packages/desktop/` | 上游桌面宿主 | 无已核实的同仓清单依赖 | 见架构约束 | `git show 51a1d4930370e373177e32b86cf51d0ceb415c15:packages/desktop/package.json` |
| `packages/docs/` | 上游文档站 | 无已核实的同仓清单依赖 | 见架构约束 | `git show 7d8f1bdab3b80e35358718924ad381d9674c523e:packages/docs` |
| `packages/effect-drizzle-sqlite/` | Effect 的 Drizzle SQLite 接线 | 无已核实的同仓清单依赖 | 见架构约束 | `git show 57b636df00d8ff81973f9406df655afea3cc91ab:packages/effect-drizzle-sqlite/package.json` |
| `packages/effect-sqlite-node/` | Effect 的 Node SQLite 接线 | 无已核实的同仓清单依赖 | 见架构约束 | `git show bd2f37bc904108fb0b4836c0473be02bfa48bb9c:packages/effect-sqlite-node/package.json` |
| `packages/enterprise/` | 上游企业应用 | `core`, `session-ui`, `ui` | 见架构约束 | `git show 6488d3da31b7767b880a01accad13b5cc5fb8f35:packages/enterprise/package.json` |
| `packages/ext/` | Code Puppy 宿主扩展及自有工具，引擎宿主（`host/`）、引擎包入口（`engine/`）、围栏插件源码（`native/`）与它们的构建脚本 | `codepuppy-kernel`, `codepuppy-contracts-consumer`, `plugin` | Electron main 私有模块 | [入口](../../packages/ext/package.json)；[引擎宿主 sidecar](../../packages/ext/host/main/sidecar.ts)、[引擎包入口](../../packages/ext/engine/engine-embed.ts)、[引擎包构建](../../packages/ext/scripts/build-engine.ts)、[围栏插件构建](../../packages/ext/scripts/build-fence-addon.ts)、[秘密来源采集](../../packages/ext/src/secret-files.ts)、[静态凭据值解析](../../packages/ext/src/secret-values.ts)、[工具结果遮盖与 shell 事务](../../packages/ext/src/secret-mask.ts)、[遮盖失败诊断形状](../../packages/ext/src/secret-diagnostics.ts)、[增量安全文本流](../../packages/ext/src/secret-stream.ts)、[认证密文暂存](../../packages/ext/src/secret-spool.ts)、[原页安全读视图](../../packages/ext/src/secret-read.ts)、[当前 env RHS 恢复](../../packages/ext/src/secret-mutations.ts)、[env diff 投影](../../packages/ext/src/secret-diff.ts)、[目录读例外](../../packages/ext/src/external-directory-rule.ts)、[共享名单风险标注](../../packages/ext/src/policy/risk.ts) |
| `packages/function/` | 上游后台函数 | 无已核实的同仓清单依赖 | 见架构约束 | `git show 51a1d4930370e373177e32b86cf51d0ceb415c15:packages/function/package.json` |
| `packages/http-recorder/` | HTTP 录制和回放 | 无已核实的同仓清单依赖 | 见架构约束 | [入口](../../packages/http-recorder/package.json) |
| `packages/httpapi-codegen/` | HTTP API 代码生成 | 无已核实的同仓清单依赖 | 见架构约束 | [入口](../../packages/httpapi-codegen/package.json) |
| `packages/identity/` | 上游身份模块 | 无已核实的同仓清单依赖 | 见架构约束 | [入口](../../packages/identity/) |
| `packages/llm/` | 新引擎模型协议和调用 | `schema` | 见架构约束 | `git show b6ccb66610a7d5acb71d1322cbb54387bcf0ff70:packages/llm/package.json` |
| `packages/opencode/` | OpenCode 1 引擎入口与运行逻辑 | `codemode`, `llm`, `plugin`, `protocol`, `schema`, `script`, `server`, `tui` | 见架构约束 | `git show fc7e4cf93e660ad5ddabb0c48ecc99e934ebfe95:packages/opencode/package.json` |
| `packages/plugin/` | 上游插件接口和类型 | 无已核实的同仓清单依赖 | 见架构约束 | [入口](../../packages/plugin/package.json) |
| `packages/protocol/` | 新引擎协议 | `schema` | Server | [入口](../../packages/protocol/package.json) |
| `packages/schema/` | 共享 schema、权限和工具分类；`codepuppy-video-progress.ts` 为视频处理进度/帧引用的纯类型与 metadata 校验 authority | 无已核实的同仓清单依赖 | Core、Protocol 或 Server | [入口](../../packages/schema/package.json)；[保护名单与发布判定](../../packages/schema/src/codepuppy-protected-files.ts) |
| `packages/script/` | 上游工作区脚本包 | 无已核实的同仓清单依赖 | 见架构约束 | [入口](../../packages/script/package.json) |
| `packages/sdk-next/` | 新引擎 SDK 组合 | `client`, `core`, `server` | 见架构约束 | `git show 97ccafce3bc294cc6b8f43e628acfc4e9c62f273:packages/sdk-next/package.json` |
| `packages/sdk/` | 上游兼容 SDK | 无已核实的同仓清单依赖 | 见架构约束 | [入口](../../packages/sdk/) |
| `packages/server/` | 新引擎服务入口 | `core`, `protocol` | 见架构约束 | [入口](../../packages/server/package.json) |
| `packages/session-ui/` | 上游会话组件 | `client`, `core`, `ui` | 见架构约束 | `git show 51a1d4930370e373177e32b86cf51d0ceb415c15:packages/session-ui/package.json` |
| `packages/slack/` | 上游 Slack 集成 | 无已核实的同仓清单依赖 | 见架构约束 | `git show 97ccafce3bc294cc6b8f43e628acfc4e9c62f273:packages/slack/package.json` |
| `packages/stats/` | 上游统计工具 | 无已核实的同仓清单依赖 | 见架构约束 | [入口](../../packages/stats/) |
| `packages/storybook/` | 上游 UI 展示 | 无已核实的同仓清单依赖 | 见架构约束 | `git show 767de0de2eecf33b2b76ac18a03e22a52395d9d1:packages/storybook/package.json` |
| `packages/tui/` | 上游终端界面 | `core`, `plugin`, `ui` | 见架构约束 | [入口](../../packages/tui/package.json) |
| `packages/ui-mac/` | Code Puppy Electron 宿主、桌面 IPC 和产品界面；`resources/video-mcp/` 为独立 Node 本机媒体服务，组件与身份消费启动器 authority；`scripts/build-video-runtime.ts` / `build-video-components.ts` 拥有随包两平台 native/helper 与 codec/source 产物，`pinned-files.json` 是运行期固定文件数据；`src/main/codepuppy-video-cloud.ts` 拥有平台视频在途恢复、范围拆分及结果缓存，二进制上传复用 `codepuppy-upload.ts` 的同意状态；`src/shared/project-artifact-path.ts` 拥有产物路径/命名，`project-directory-identity.ts` 拥有 ext 与媒体服务复用的只读项目身份；桌面操控：`packages/ext/host/shared/computer-use-service.ts` 是工具分类、宿主协议与模型可见提示的唯一声明，`scripts/build-cua-runtime.ts` 拥有随包 `cua-driver` 的钉住获取、打包核对与签名封口（`native/cua-driver/build/`），`resources/cua-mcp/` 为引擎拉起的桥接服务（只答静态清单、调用转给 main），`src/main/cua-daemon-host.ts` 在 main 托管驱动进程与启动令牌 | `codepuppy-contracts-consumer`；本机服务仅消费共享路径与准备后的组件，不能依赖 main | 渲染进程不得直接依赖 main 私有模块 | [入口](../../packages/ui-mac/package.json) |
| `packages/ui/` | 上游共用 UI 组件 | 无已核实的同仓清单依赖 | 见架构约束 | [入口](../../packages/ui/package.json) |
| `packages/web/` | 上游 Web 应用 | 无已核实的同仓清单依赖 | 见架构约束 | `git show 51a1d4930370e373177e32b86cf51d0ceb415c15:packages/web/package.json` |
| `bin` | 本地辅助入口 | 见入口 | 见架构约束 | [入口](../../bin/) |
| `github` | 上游 GitHub 集成 | 见入口 | 见架构约束 | `git show 450e7b92412c780a7b5a75226bb8d49aaca24e22:github` |
| `infra` | 上游基础设施定义 | 见入口 | 见架构约束 | `git show 51a1d4930370e373177e32b86cf51d0ceb415c15:infra/` |
| `install` | 上游安装入口 | 见入口 | 见架构约束 | [入口](../../install) |
| `nix` | Nix 构建定义 | 见入口 | 见架构约束 | [入口](../../nix/) |
| `perf` | 性能测量 | 见入口 | 见架构约束 | `git show 77264eb66ea85bc34cd0dae1f916b59cd0a5bb44:perf` |
| `script` | 上游工作区脚本 | 见入口 | 见架构约束 | [入口](../../script/) |
| `scripts` | Code Puppy 检查、构建和发布辅助（含 `native-architecture/` `G1–G11` 门禁与影响查询、`native-sdk-probe/` `T12` 受管引擎三路线验证与真实供应商逐轮命令、`native-package/` 原生候选包构建、两端共用的发布身份 `identity.ts`、脱离源码树校验、已发布旧端自更新到原生端的原地替换校验与 `T25` 基准运行器） | 见入口 | 见架构约束 | [入口](../../scripts/)、[原生架构检查](../../scripts/native-architecture/README.md) |
| `sdks` | SDK 源与分发辅助 | 见入口 | 见架构约束 | [入口](../../sdks/) |

## 依赖方向

新引擎以 Schema 为底层，Core 和 Protocol 在其上，Server 位于入口层。Client
消费 Schema 和 Protocol，SDK 组合由 sdk-next 持有。Code Puppy 桌面宿主通过已声明的
接缝使用引擎和 UI；渲染进程通过公开 IPC 访问宿主能力。上游包的工作状态不属于本组合的交付状态。

## 标准插件的配置与数据

`packages/ui-mac/src/main/sovereignty-migration.ts` 持有主权迁移收据、稳定复制与暂存发布；`user-data-migration.ts` 持有桌面白名单、同步 1a/1b 及凭据引用改写；`engine-data-migration.ts` 持有 Electron SQLite 快照、暂存校验/命名、DB 与持久目录发布。`engine-paths.ts` 派生并发布唯一 `EngineStoragePaths`，main 保留原始 XDG，sidecar 消费投影。`engine-global-config.ts` 持有 G4 有限导入与恢复，`engine-explicit-config.ts` 的 main 写者持有 G 出厂层、用户 last-good、identity/behavior；sidecar 只消费路径。共享模块的写点按 `process-fence-write-sites.tsv` 的 `main-only` 清单核对调用者。Core 的 `config/codepuppy-document-check.ts` 复用 Normalize/Info 校验，`codepuppy-document-shape.ts` 只提供该同步校验契约；`config/codepuppy-isolation.ts` 持有合法宿主判断。路径、最小 L3 与恢复顺序依照 [S14 设计](../design/data-sovereignty-migration-i45.md)，不另立配置或迁移框架。

`packages/ui-mac/src/main/plugin-package-config.ts` 是包选项的唯一写入方：设置沿现有文件事务提交，敏感值复用版本化 MCP secret resource，公开授权状态只含普通值和秘密是否已设置。`packages/ext/host/shared/installed-plugin-settings.ts` 持有私有设置形状、DATA 路径派生及模型可见普通选项读取；设置与 immutable generation/CAS 分开。

共享 `plugin-conversion.ts` 持有源 Invocation、工具规则词法和实际 skill 目录下 `agents/openai.yaml` 的转换。YAML policy 与 frontmatter 任一显式 false 都关闭自动调用；展示字段、MCP 工具依赖与命令/助手控制进入同一严格包模型，生成的 ESM 与宿主 decoder/schema 同步。

`plugin-package-data.ts` 消费 server 从实际 sidecar 围栏快照发布的 dataHome，创建和清理各包 DATA；更新/关闭保留，整包卸载不跟随目录内符号链接。`packages/ext/host/shared/plugin-mcp-config.ts` 在运行边界绑定规范化 MCP 的 Text/argv、选项和环境，随后消费 ext 的唯一 `projectServerConfig`。启动注入把 pluginTree MCP 保持为关闭的中和条目，ext 不解除该关闭；每次 engine ready 均经原 `convergeManagedMcp` 绑定并连接，磁盘模板不直接启动。`packages/ext/src/plugin-package-tools.ts` 在 awaited context hook 改长 MCP 函数的模型别名，保留定义对象和原执行身份。

本机 MCP 的私有网络绑定由 `packages/ui-mac/src/main/plugin-mcp-proxy.ts` 持有，已安装定义经主进程运行收敛铸造后，只走受控 sidecar 内存消息。既有 `network-egress-proxy.ts` 对绑定端点提供鉴权 HTTP pipe/CONNECT；各绑定单独跟踪和撤销流，不进入通用 host:port 表。显式 SSE 的 SDK POST 经实例私有代理头登记实际 URL；main 校验该代的已声明流、同源与源传输，先登记精确 POST 地址再转发，控制头不送服务端，流关闭/绑定撤销同步清除端点。私有代理拒连沿原 dial-failed 状态和登记前缀保留 TCP 层，桌面显示本机服务未运行；真实远端 HTTP 错误仍是 HTTP。`packages/util/src/codepuppy-plugin-mcp.ts` 在单个 MCP 实例提供 per-fetch 代理，保留 `NO_PROXY` 和普通出网权威。精确的 engine Fetch 组合点及会变红的证据见 `codepuppy-authority-registry.json` 的 `plugin-local-mcp`。

本机连接器在这台 Mac 上可连的东西（[DESIGN-connector-local-reach](../specs/connector-local-reach/design.md)）由 main 的三个模块回答，各自是唯一实现：

- [`app-bundles.ts`](../../packages/ui-mac/src/main/app-bundles.ts)：一个 bundle 的标识、显示名与按标识找到的已装位置，C4 与编辑器选择共用。
- [`app-endpoints.ts`](../../packages/ui-mac/src/main/app-endpoints.ts)：一个应用此刻开着的本机端口与套接字；只认不在 Code Puppy 进程树里、可执行文件位于围栏不可写且标识相符的 bundle 内的监听进程（原生 `listeningProcesses()` 一次读完）。
- [`container-connectors.ts`](../../packages/ui-mac/src/main/container-connectors.ts)：Docker Engine API 的唯一调用者，负责 Docker 状态、经策略代理钉镜像摘要、一次尝试的网络与中继与容器、stdio 代理、释放、退出清理和启动清扫；不运行 docker CLI，不读 `~/.docker`。

同根同时包含 plugin 与 marketplace 清单时，直接来源准备返回市场，原 `./` 根条目可选；未列出根插件时追加同一 capture 的根候选，不增加选择流程。

`plugin-package-config.ts` 的同一设置/DATA preparation 同时服务直接来源和签名 profile 的现有 admission。可选 MCP 版本沿声明的 floating token 位置绑定；清空恢复源 argv，建议由现有来源模块读取 metadata，缺席先返回、完成后由 hub 事件刷新，不阻塞授权读取。未绑定定义保留源文本；MCP 调用期复用严格 process renderer，缺环境变量只失败该 connector。非本机 plain-HTTP 地址同样保留在包定义中，运行收敛按原地址判据返回该 connector 的错误。模型别名映射同时交回 ext 的唯一 policy facts 查询，原 canonical identity 的停用/询问规则继续生效。

`packages/schema/src/mcp.ts` 单独持有 remote MCP 的可选传输轴（缺席/HTTP 与显式 SSE）；main 包投影和真源、ext 的唯一投影将其交给既有 `core/src/mcp/client.ts` 的 SDK 选择，不建立第二连接器客户端。S-12 的精确接管见 registry `plugin-mcp-transport`。内容入口 `createSourceInstaller` 在提交结果返回后的事件轮次调用SQLite 状态写者，再收敛 MCP/重载；同一入口取消被显式包状态动作取代的待激活任务，状态与凭据、投影在同一串行队列中发布。

`@opencode/plugin/codepuppy-package-runtime` 持有同进程、按 Location 分区且按代释放的 S-01 反向 renderer 与 S-04…S-07 固定 runtime 槽。`core/src/config/plugin/command.ts` 随 Location 注册/释放，原生和包指令共用源码先编译、后绑定值的 shell/process 原语；参数名顺序由 Invocation 传入，语法轴由 converter 合同生成，ext 不导入 core 执行器。

整包 command/agent 与 skill/MCP 的安装状态统一由 `packages-store/` 持有，IPC 的组件图和声明从同一次 SQLite 读取派生。`catalog.ts` 直接消费内核解码的 V2 manifest，验证 ZIP 字节数、摘要及完整文件树；解压只经 `packages/ext/host/shared/ooxml.ts` 的签名树有界读取，OOXML 原有防护不变，保留命令描述、委派、模型与授权；`projections.ts` 发布引擎和项目配置，`snapshot.ts` 发布只读运行快照。共享 converter 的 `pluginInstructionDefinition` 负责 metadata/body 分离。ext 只读取快照并按 revision 接收新版本，旧收据、JSON 安装账本、CAS/GC worker 和配置锁不再参与安装链；已发布改名迁移的历史读取封存在 `naming-migration-extensions.ts`，迁移步骤与撤销保持原样。

`packages/ext/src/plugin-package-invocation.ts` 将已安装包的 command/agent/skill 接到原 command、skill 与 subagent 执行器，沿唯一 PackageAllowSetV3 检查分项和项目范围。调用期工具规则由既有 policy 绑定，下一用户输入/idle 清除；paths 用实际文件工具完成事件，preload 与 memory 在子会话上下文绑定，模型建议/effort 从原模型目录解析。指令模板只经 S-01 的 core renderer，源 shell 规则匹配复用纯 ShellScan，未新增执行循环或模板解释器。包 settings.json 指定的助手在 setup transform 里成为 engine 默认（S-11）；每个会话第一条消息时，当时的默认被钉进会话 metadata，engine-adapter 不带 agent 时回到它，后来的默认只带新会话。

`packages/ext/src/plugin-package-styles.ts` 负责包输出样式：在现有斜杠命令入口注册 `output-style`，选择存进本会话 metadata；在 awaited context hook 里把样式正文加进下一次请求。keep-coding-instructions 为 false 时，只先去掉 engine 标为 default-coding 的 fallback 段和 ext 自己注入的、逐字相同的 agent prompt。只对主会话生效，包关闭后引用即清除。这项选择同时记进 engine 为 ext 持久保存的插件存储（I-26），之后新开的会话在第一条消息时沿用它；`default`、包在所有范围都关闭或被移除时清除，包更新保留。


会话 monitor 由同一包 runner 在真实 prompt/Invocation 启动，源 when 控制 always 或指定 skill；同包/entry/session 只启动一次。stdout 行（含最后残行）经原 synthetic/inbox 通知本会话，stderr 留在脱敏进程诊断。包/代/会话有效性校验与 hook 共用，关闭或换代取消 AppProcess 资源；安装/开关不自行启动，任务 scope 结束不停止仍属会话的 monitor。

S-06 只在原生 compaction 的实际采用前和成功发布后 await 同一 Location runtime；后台预计算不触发。手动拒绝/自动跳过/溢出失败由原生结果渠道呈现；通知在窗口持久化后运行，原生 opaque window 不伪造可读摘要。

S-08 由 ext 既有 awaited context/idle 屏障按实际 assistant message ID 收集终态工具批次，成功与校验失败都从原消息读取并交同一源身份投影。初始化历史作为水位，处理中与完成集合共用；空批次不发，附加上下文在下一请求前送达，idle 继续仍走原 synthetic。

S-04 在 core 配置读取及技能 watcher/重扫的发布链选取文件修订；被拒的旧字节继续经过原解析和当前项目信任，不回写用户文件，托管策略不可阻止。ext 同一 hook runner 按 occurrence/会话/处理器复用结果，当前包停用或更换即不再维持其拒绝。初次加载不冒充文件变更。

共享 converter 同时归一化 package/skill/agent hooks 与 session monitor 声明；`plugin-package.ts`、profile schema 和生成 ESM 保持同一形状。纯 `plugin-hook-events.ts` 持有事件名及五项无宿主时机原因，renderer 复用它展示逐项原因。该转换层不启动进程；S-01 的 bind-only shell 端口现与指令渲染共用 core 绑定函数，返回当前 executable/argv/每次调用的 env，值不进入命令源码；ext 的包进程消费者在同一运行边界接入。PackageAllowSetV3 的 bundle 根使用既有 root/effect/claim 算法表达整包活动与项目范围，不显示为组件行。


`packages/ext/src/plugin-package-process.ts` 消费 S-01 bind-only 结果与既有 AppProcess；`packages/ext/host/shared/plugin-mcp-config.ts` 的同一 process config 持有 OPTION/default/secret/DATA 绑定，MCP 与包进程复用。hook 的会话资源由 `plugin-package-hooks.ts` 管理，当前接通 package command 的 SessionStart/UserPromptSubmit awaited 阶段与原生 idle 上的 Stop（block/reason 由同 Session synthetic 继续），按真实历史生成私有 JSONL。PreToolUse 位于既有 policy 的 deny 与 confirm/pin 之间，复用 identity 的源工具/字段转换；allow/ask 仅绑定本次 session/message/call、最终输入及服务/包代际，ask 胜 allow，硬 deny 与安装询问保持原权威。UserPromptExpansion 在原命令/手动技能展开前执行；可提前指定的真实原生 message ID 贯穿 prompt_id，不另造会话输入。技能/助手 hooks 由同一 Invocation 的激活/释放管理，scoped 进程与迟到结果跟随 scope 撤销；Stop 继续同任务时延续该 scope。CLAUDE_SKILL_DIR 仍由同一个 process config 绑定。源文件路径在 identity 按真实 Location 解析为 Claude 格式。PermissionRequest 在原 policy 的真实 ask 产生卡片前消费当前工具调用，源 command JSON 的 allow/deny 沿最终绑定重判，BR-10 与硬 deny 仍保持原权威。PostToolUse 从真实 completed 工具终态取源工具输入/响应并将输出放回同一任务的下一次 context；PostToolUseFailure 消费 execute.after error，保留真实错误及中断标志。StopFailure 只消费 session.execution.failed 的真实 type/message，不当正常 Stop 或按 asyncRewake 产生恢复循环，异步上下文留待原会话下一次输入消费。prompt PreToolUse 沿同一 runner 先匹配，使用现有无工具 generate.text 与有效用户模型；ok=true 不生成放行。拒绝先留下原生工具错误，continueOnBlock=false 再于同任务下一次 awaited context 屏障结束，不丢理由或多跑一轮模型。包/配置/代际与会话生命周期收回进程和迟到上下文。`packages/ext/host/shared/plugin-package-runtime.ts` 是桌面连接状态投影的唯一列表，安装结果不把尚未接通的事件或 monitor 当已运行。

`packages/ext/src/plugin-package-language.ts` 是插件语言服务（lspServers / .lsp.json）唯一的运行端：每个 Location 按 packageId/entryId/项目根经既有 AppProcess 起 stdio 进程，同一 `pluginProcessConfig` 绑定 command/args/env 与 ROOT/DATA/OPTION；只由实际 read/edit/write/patch 工具结果与 main 预览成功打开的匹配后缀文件懒启动，诊断按 URI＋版本保存并附在同一工具结果上，filesystem.changed 只重发已打开文档。entry 运行状态只由它经既有私部 sidecar 消息报给 main，main 只存最新值供已装包行显示，不运行语言服务。


### 会话权限与执行围栏

`packages/util/src/codepuppy-execution.ts` 持有执行来源、不可伪造句柄、调用作用域和每个 Location 的档位判定入口。Core 的 Tool/Shell 与 Promise 适配器只向无命名空间的七个内置交互工具传递来源；内部 hooks 与其它工具清空来源。`packages/ext/src/policy/execution.ts` 绑定步骤与子代理的驱动档位，主进程 `network-egress-activity.ts` 独立核验根会话声明和无人值守身份。

macOS 的 `execution-host.ts` 在引擎导入前安装 `execution-spawn-floor.ts`，所有子进程与 PTY 默认经过 `sandbox-exec -p`，profile 仅在内存/匿名管道传递。Environment 与构建期 FSUtil 替换统一选择原始实现或 `execution-file-client.ts` / `execution-file-worker.ts` 的内核沙盒文件端口；直接文件调用归属登记在 `scripts/execution-file-sites.tsv`。`server.ts` 重新规划、试编译范围后推送修订，新文件工作进程就绪才确认；旧进程保持原范围并继续运行。无沙盒命令仅恢复本次调用的用户代理环境，进程内联网工具仍使用现有策略代理。非 macOS 保留四档 agent 权限，未安装系统围栏与代理围栏。依据：[ADR-051](../../docs/decisions/ADR-051-scheme-b-subprocess-sandbox.md)、[已批准设计](../design/safety-4tier-scheme-b.md)。

桌面四层路径由 `packages/ext/host/main/user-data-layout.ts` 的纯函数 `layoutPaths` 唯一派生；文件写入边界 `layer-file.ts` 复用原子文件原语并收紧到目录 `0700`、文件 `0600`。`codepuppy-secret-files.ts` 的 `credentialLayout` 分开 C1 拒读写清单和凭据表来源，旧来源根与迁移快照只参与保护，不进入凭据表。包级凭据按精确路径供扩展读取，不能代入 MCP 配置。

[`packages-store/`](../../packages/ui-mac/src/main/packages-store/) 持有主进程 SQLite 包账本的 schema、串行事务、恢复、只读内容树及运行期快照构造。首次 schema 同时包含宿主代码运行树、授权来源和装载尝试字段，`user_version = 1`；包树与运行树共用活引用并集和节点表。提交后队列按凭据回执、投影、重载、GC、done 排序，关闭等待队列完成后 checkpoint。恢复按投影隔离错误并报告待重试事务；开库或恢复严重失败时关闭未发布的连接，定制中心显式只读报错，聊天、引擎与设置继续启动。安装查询在首次账本尚不存在或明确降级时返回空集，现存但未恢复的账本继续拒读；官方连接器恢复在无可用账本时不发布可运行性。出网派生单独隔离包 MCP 读取失败，本代平台、直连与自定义提供商的地址仍由各自配置生成，失败的 MCP 不沿用旧代授权。快照契约在 `packages/ext/host/shared/extension-runtime-snapshot.ts`，消费者不依赖数据库写端；受管条目命名唯一实现在 `packages-store/names.ts`。官方连接器资源目录先登记到事务日志，GC 根据密钥路径、组件路径与未完成事务共同保留活代际；配置与密文目录共用恢复清理。`codepuppy-connection-store.ts` 通过同一队列读写 `connections`，连接记录不随包卸载删除；包移除在同一 SQL 提交内释放其组件绑定。会话级授权对缺少公开策略的 V2 目录包返回 uncurated 并引导常规启用；已安装组件身份从 `packages` / `components` 读取，授权只留在内存代际登记处。`native-sources.ts` 将全局和项目来源状态写入 `native_source_bindings`，引擎只经消息桥接获得状态。`codepuppy-builtin-policy.ts` 将策略与内部助手识别集合存入 `builtin_governance`，`state/engine/governance-materialized.json` 可由恢复重建，公开读端不暴露内部字段。项目信任由 `project-trust-truth-write.ts` 通过同一队列写入 `project_trust`，快照仅发布当前告知版本的决定；main 与 ext 共用只读快照读端，inode 仅用于确认框期间的目录替换校验。Ext 从启动文档指定的 `state/engine/runtime-snapshot.json` 读取包、默认助手与条目配置，目录监听只接收递增修订，并在订阅后补读一次以覆盖原子替换的注册窗口；不再读取旧包目录与技能允许集。`engine-config-inputs.ts` 只提供 sidecar 的派生路径与快照开关读取，避免将主进程投影写者和数据库所有者带入其导入图。`engine-explicit-config.ts` 合并用户层、包投影与自定义供应商，项目投影只管理 MCP 键，账本投影不改写用户全局配置。目录签名链只读取 `/catalog/v2/`，载荷字节只经内核 `decodePluginCatalogV2` 解码；`channel_state` 持久保存序号、文档摘要、目录版本和目标摘要，清除缓存不会清除防回滚基线；相同签名标记不重复创建事务，缓存集合发布失败会明确回退并报告。包 ZIP 下载限时八秒，禁止重定向并复查 HTTPS 及凭据，按签名字节数与摘要验证，再按 manifest 的完整 tree 校验；继续执行 Office 社区连接器退役策略。离线目录复用同一签名链；应用资源中的规范包声明只经内核 bundled 适配器读取。提供商密钥状态按用户层的 `providers.*.settings` 分类，只返回状态，不返回凭据值。

`layer-state.ts` 持有 `UserSettingsV1` / `AppStateV1` 的读取，`layer-store.ts` 将既有 store 名路由到对应字段或 `state/ui/`，同步更新保留兄弟字段。主进程在启动前发布 userData，sidecar 只消费启动文档中的路径。surface 故障诊断只进 `state/app.json.surfaceFailures`。`layout-cleanup.ts` 在独立根复制完成后、任何恢复前执行一次 R1=1A 清理；只操作新桌面根和旧共享 base 的本渠道条目，保留迁移收据与其他渠道数据。认证仅写 safeStorage 密文，不可用时保留在本次运行内存；`index.ts` 在引擎启动前打开并恢复包账本，向 `createDataClearAction` 注入 `closePackagesStore`；全部数据清除在删除状态前等待队列排空与 WAL checkpoint，并在移除只读安装树前恢复所属节点的写权限。

跨仓环境与限额由 `alpha-platform` 发布，`packages/codepuppy-contracts-consumer/src/config.ts` 消费两份锁定 JSON 并校验；桌面 main 的 `platform-config.ts` 在启动时加载，`endpoint-routing.ts` 持有同环境选路。每代 `server.ts` 将同一选择快照用于出网登记和 bootstrap，目录上限只与 `byok-adapters.ts` 的内置地址配对。非平台出网行和中国镜像环境仅由 `packages/ui-mac/src/shared/data/` 的两份只读 JSON 持有，main 与 renderer 共读；`plugin.ts` 在 post-activation tail 应用 bootstrap 模型超时。

定制中心直接显示包的 ownership 与 presentation，支持级别使用本地化文案；需要更高内核修订号的包以更新提示为主、目录 ID 为次，其他包仍可安装。renderer 在 IPC 不可用时从随包 V2 字节经内核解码派生只读浏览行，不借浏览投影授权安装。来源搜索按单条 manifest 的 MCP、技能或助手种类投影，多条目包显示为扩展包。目录包默认关闭，由常规启用通道按规范 manifest 摘要核对身份；公共目录不承载会话授权策略。

`packages/util/src/codepuppy-npm-reify.ts` 复用 npm 配置和 Arborist，在 main 指定的 staging 根准备依赖，始终禁止包脚本。`ui-mac/src/main/host-code-prepare.ts` 生成相对入口 shim、校验 TS 合同并实化树内链接；账本沿原 `package_files` 与运行树引用并集封存、校验和回收。`host-code-consent.ts` 持有窗口绑定的预览与幂等确认，`host-code-actions.ts` 将来源、原生引用和既有包动作交回唯一安装事务。

`schema/src/codepuppy-runtime-plugins.ts` 持有无服务依赖的准入数据与检查点 DTO；`plugin/src/codepuppy-runtime-plugins.ts` 持有跨 bundle 共享的准入端口、作用域投影和 Core 政策回调。Core 三处接管只连接现有模块生命周期，`codepuppy-project-gate.ts` 在 deny 文档后追加内存目标；sidecar 在扩展预载前绑定端口和解析守卫，ext 项目扇出在同一检查点链上拒绝链接逃逸。

- 自动化：[`automation-scheduler.ts`](../../packages/ui-mac/src/main/automation-scheduler.ts) 定时触发，本机任务 FIFO 串行跑在主引擎上（#2007 起不再按需起独立自动化引擎）；[`server.ts`](../../packages/ui-mac/src/main/server.ts) 隔离用途状态、数据库与显式配置，凭据和 MCP 代理向在场进程多播。自动化历史通过专用连接读取。


`host-code-supervisor.ts` 是 main 中宿主代码检查点、心跳与持久隔离的唯一所有者。现场故障和计划停止覆盖 importing / active / healthy；应用重开只处理 importing / active。隔离提交后至多恢复一个交互代，干净代再次失败进入现有恢复入口；显式 retry 重新核验来源授权与项目信任。电源暂停与恢复宽限由 main 的 powerMonitor 驱动，sidecar 只发消息，不开包账本。原生链接的包状态与发现绑定在同一事务内同步。

`renderer/extensions/runtime-plugins.tsx` 复用现有 Dialog、Button 和通知样式，消费 main 的风险预览、运行状态与恢复动作；`extension-hub.tsx` 连接来源安装与原生启用，会话工作区挂载隔离通知。自动化历史仍使用专用自动化连接，不回落到交互实例。[批准组件与落地入口](../design/current/customization-center/components.md)；[运行验证与边界](../verification/opencode-js-runtime-plugins.md)。

`packages/ui-mac/src/renderer/` 按 [ADR-056](../../docs/decisions/ADR-056-frontend-sovereignty-and-module-graph.md) 的四层单向图演进：`design-system/` → `services/`（只经 preload 转发 IPC，不持状态，不读 stores）+ `stores/`（window 级状态，可用 services）→ `features/` → `shell/`；方向由 `scripts/assert-frontend-design-system.ts` 判。其余目录（`codepuppy-ui/`、`sidebar/`、`extensions/` 等）是过渡实现，读的已是自有 stores/services 与原生 `@opencode/client`；冻结前端包、引擎适配器与 pin + 补丁已删除（`#1911`），迁移进度见 [桌面界面统一计划](../specs/desktop-ux-standardization/plan.md)。主窗口内原生视图（右栏预览、MCP 应用视图）的显隐与坐标只由 [`main/native-view-coordinator.ts`](../../packages/ui-mac/src/main/native-view-coordinator.ts) 决定：renderer 经 [`stores/native-view.ts`](../../packages/ui-mac/src/renderer/stores/native-view.ts) 认领唯一位置并上报模式与强模态，契约在 [`shared/native-view.ts`](../../packages/ui-mac/src/shared/native-view.ts)；独立外开的 HTML 预览窗口不受它管。
