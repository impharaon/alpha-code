---
id: ADR-040-host-code-amendment
title: ADR-040 修订草案：受管 OpenCode JS/TS 宿主代码例外
summary: 待 owner 签署的精确替代条款；保留磁盘插件数组封口，以四道护栏准入唯一宿主代码例外。
kind: adr
status: proposed
version: 3
amends: ADR-040
owners: [owner]
last_reviewed: 2026-11-30
---

# ADR-040 修订草案：受管 OpenCode JS/TS 宿主代码例外

## 效力与依据

**这是送签草案，不是生效 ADR。** 不修改或替换运行时加载的 [ADR-040](../../.claude/rules/adrs/ADR-040-extension-package-taxonomy.md)，不借草案宣称此前被否决的 Phase 4 已恢复。生效条文须由 owner 明确签署本版本；编排器才可把下列替代条款并入原 ADR，保留原文历史与本稿/设计链接，并在原 ADR 标明受替代的小节。ADR 修改合并前必须有签署记录；本草案合并也不得被当作放行生产宿主代码的授权。

产品选择已经批准：[alpha-work:INT-mcp-and-plugin-platform I-06 U-02/U-03](https://github.com/impharaon/alpha-work/blob/e0eebb026901837688e1a713ba29f797976ec36c/docs/intents/INT-mcp-and-plugin-platform.md)，U-03 原话「选 b，确认。」本稿只把该选择的架构边界具体化，不把作者的数值、接口和实现判断写成 owner 原话。技术细节的唯一来源是 [设计 v3](../specs/opencode-js-runtime-plugins/design.md) §4–6；v1 经第 1 轮跨家族独立审查（REVISE）修订为 v2，v2 经第 2 轮聚焦复审修订为 v3，复审待安排。

## 替代清单

| ADR-040 现行位置 | 本修订的准确作用 |
| --- | --- |
| 决策三标题、首段及第 1 项“任何安装路径写 plugin[]” | 明确磁盘 `plugin[]` / `plugins[]` 仍禁止新增；允许新的受管运行快照在内存投影固定入口，不授权安装器写用户引擎配置。 |
| 决策三第 2 项“任何用户可达的装一个 npm 包当插件入口”、第 3 项“为第三方可执行载荷新增 host profile” | 仅为下文定义的受管 OpenCode JS/TS 宿主代码分支解除绝对禁令。npm/Git/本地同一准入，不恢复旧 profile/engine capability，不向一般载荷开放 host profile。 |
| 决策四条件③“不引入引擎进程内的第三方代码执行” | 增加“下文四护栏完整成立的受管 OpenCode JS/TS 例外”；其他新增种类仍受条件③约束，来源与执行种类仍分开。 |
| 被否决的方案 C 的绝对拒绝、该节 plugin[]/hooks 执行形态对照、后果正面第 2 点、文末判据① | 原论证保留为历史，只在与新例外冲突处由下文替代；不能再以“同权限执行面已全部消失”描述启用了例外的产品。旧实现和旧设计不因此变现行权威。 |
| 后果 4 与 ADR-049 的“允许后原样加载” | 项目信任的唯一 authority 与来源分类不变；信任不是宿主代码风险同意，也不豁免自动化禁载、政策或熔断。用户原生文件仍由引用管理，不改写其格式。 |
| 后果 5 的 `.alpha/plugins/*.js` 扇出（当前为 `.codepuppy/plugins/*.js`） | 既有 `ext.loadProjectPlugins` 必须在 import 前经 Plugin 纯端口调用同一 Core 准入、同意和检查点；项目已信任也不能绕过 automation 禁载。它不成为独立安装通道，本修订不另建扇出。 |

## 拟并入 ADR-040 的新条款

### 三之一、唯一宿主代码例外：受管 OpenCode JS/TS 插件

1. Code Puppy 允许用户在定制中心托管安装、启停、更新及卸载第三方 OpenCode JS/TS 运行时插件，来源包括 npm、Git 和本地包。安装记录、来源、完整性与授权只存在 I-08 的唯一 `PluginPackageV2`（`opencode-plugin` 条目）与唯一 `packages.db`，以设计 §4.2 对其的加法为准；不另设类型族、平行表或逃生安装器。入口与依赖闭包按具体 revision 固定，依赖安装不执行任何包脚本；运行不解析 floating tag。原生配置里的 npm/Git 插件规格不由引擎安装，只能经托管安装进入。
2. 安装与列表必须显式标明 **「宿主代码 · 无沙盒」**；首次运行前经过独立风险确认。确认记为该包行的一条 `host-code` 授权，绑定 manifest 摘要与来源身份；同来源更新由 main 在更新事务里重新盖章，来源变化或声明式包首次带入宿主代码须重新确认，此外没有到期或逐版本确认。所有写入口遇缺授权一律不写并返回需要确认；模型/renderer 的布尔声明不等于用户同意。原生来源也不能先执行再补记录。披露说明其具有本机用户权限，进程隔离和崩溃熔断均不是安全沙盒。
3. 项目 `.opencode/plugin/`、`.opencode/plugins/` 及项目配置里的插件遵守 ADR-049：未显式信任项目前不装载，沿既有项目身份与唯一闸门；项目 allow 不盖过该边界。信任、宿主代码同意、管理策略是合取关系，不互相代替。
4. 后台自动化仅 Auto，**在独立 OS 引擎进程运行，进程启动文档的用途固定为 automation，第三方 JS 从模块求值前即禁止**。独立会话数据库及连接路由防止自动化 Session 被交互引擎恢复；main 的进程级状态按用途分开，自动化引擎的启停不得影响交互引擎的连接器、凭据发布或恢复；不以会话级 hook/tool 过滤冒充顶层代码隔离。交互进程已加载模块不能进入自动化的模块图；自动化不可用时不回落交互引擎。
5. 每次求值前复用 `ManagedPolicy("plugin.use")`，同时绑定原始策略资源与固定实际入口，不能把包名换成绝对路径绕过 deny；用途、来源、同意、信任、隔离与完整性共同准入。通过现有 PluginModule/PluginSupervisor 激活，不另造执行循环。
6. 崩溃保护由 Electron main 持久监管：sidecar 不打开账本，装载前须等 main 持久提交的检查点，超时或出错即不装载；就绪前与就绪后的引擎失败走同一熔断入口；首次非计划失败隔离相关第三方包，先持久提交再至多启动一次干净引擎，隔离不自动到期；main 主动停止引擎前先标记计划停止，系统睡眠不计入心跳超时。应用重开识别未闭合启动，恢复仅由用户显式重试；准确阈值、归属、超时与恢复状态以设计 §5.2 为准。
7. **唯一宿主代码例外仅覆盖这个显式 opt-in 的 JS/TS 本体及同进程依赖。** 同包或其他包声明的 hook、monitor、LSP、本地 MCP、启动器仍须经 I-09 的唯一 ExecutionLifecycleHost.spawnSubprocess，在任意会话档位强制沙盒。任意宿主 JS 自行派生进程属于已披露的无沙盒风险，不宣称普通 wrapper 可以约束恶意宿主代码。
8. 磁盘 `plugin[]` / `plugins[]` 新增仍由现有 seal 拒绝。仅受管运行快照可在内存交给加载器；未同意、未知来源或尝试绕过准入的安装仍具名失败。第三方目标只装 server 入口，不激活 GUI/TUI；第三方模块不得使用 `opencode`、`codepuppy` 保留 id；运行树不含符号链接，模块解析不得逃出其来源根。不恢复旧 `opencode-plugin` profile、`engine:config` / `engine:plugin` capability 或 V1 引擎桥接。

### 新增窄接管与不变边界

为使前述准入发生在模块顶层代码之前，进入引擎的唯一通道是 ADR-049 闸门 `finish` 在每次配置装载时追加的一份 Code Puppy 自有内存文档，只投影托管 `copy` 包的条目（全局包，或作用域等于当前已信任 Location 的项目包），目标是该条目在已准备运行树里的入口目录；原生 `link` 来源（`.opencode/plugin(s)`、配置路径、`.codepuppy/plugins`）不经此文档，仍由引擎原发现路径或既有扇出装载，并过同一准入；任何宿主代码状态变化都换代重启交互引擎。准入规则本体在新的 Code Puppy 自有模块 `packages/plugin/src/codepuppy-runtime-plugins.ts`（进程级槽，两份 ESM bundle 共享），上游文件只调用。须新增以下三处 L3 窄接管，各在 `scripts/north-star-guard.sh` 的 `UPSTREAM_EXCLUDES` 加一条，并按 ADR-048 登记进权威登记册、带反向臂测试：

| 文件 | 为什么挂不了钩子 | 唯一改动 |
| --- | --- | --- |
| `packages/core/src/plugin/supervisor.ts` | `PluginModule` 拿不到 Location，准入需要当前目录；按 id 去重发生在全部装载之后，被丢弃者的 setup 永不调用 | `nodeDeps` 加 `Location.node`，把 `directory` 传给 `modules.load`；去重丢弃宿主代码 generation 时回报装载失败检查点 |
| `packages/core/src/plugin/module.ts` | 插件 API 没有求值前挂点；`plugin.use` 判定是唯一早于求值的位置 | 求值前准入、只装 server 入口、保留 id 拒绝、装载检查点；所有拒绝/失败返回 `blocked`，不让 supervisor 保留旧代 |
| `packages/core/src/plugin.ts` | setup 失败后恢复旧代发生在内核激活循环内 | 宿主代码 generation 失败时不恢复旧代 |

另改 Code Puppy 自有文件（无需 exclude）：`core/src/config/codepuppy-project-gate.ts`（注入文档；原生插件默认关闭、取不到状态不放行）、`util/src/codepuppy-bootstrap.ts`（启动用途必填）、`ui-mac/src/main/sidecar.ts`（在 ext 预载前绑定端口；解析守卫；心跳）、`ext/src/plugin-fanout.ts`（拒绝符号链接并走同一准入）。上游 `plugin.check` / `plugin.update` 只作用于清单里的 package 来源，托管目标是本地目录、原生 npm/Git 规格已在准入被拒，二者都到不了引擎侧安装，无需接管。本草案不授权改写 Core Session/调度算法；既有 ADR-049 读取点与 ManagedPolicy 是复用边界，不新增第二套信任/策略解释器。

其他条款继续有效：声明与来源分离、Bundle 的包形状、普通声明式资产路径、项目原生来源管理、磁盘 seal，以及第一方 ext 接缝。I-08 统一 IR/账本与 I-09 直推快照取代旧信封胶水的变化由各自原授权交付，本修订不复活或重新冻结旧系统。

### 替代判据①

受管 OpenCode JS/TS revision 具备风险同意且全部准入条件满足，在交互引擎经既有插件生命周期装载成功；同一插件在自动化进程、未同意、未信任项目、policy deny（含原包名、别名与实际路径）、完整性不符、原生 npm/Git 规格、取不到 main 状态或隔离状态均在求值前拒绝。随意安装写磁盘 `plugin[]` / `plugins[]` 仍须失败。删掉求值前准入后，模块顶层哨兵使负向断言失败；只过滤 hook/tool 的实现不能通过自动化判据。崩溃后重开应用不得重载隔离包或自动重放 provider 工作。

## 签署条件与签署记录

签署对象是本稿 v3 及设计 v3 §4–6 的具体边界；并入生效 ADR 时在现行 ADR 链接此稿及设计，标注仅上述条款被部分替代，其他条款不整体废止。

- **owner 签署记录（2026-11-30）**：owner 原话「全部按照你的推荐。」（签署本稿 v3 `a4756e11cf` 及设计 v3 §4–6 边界，审查基线 `6e6dbc7d37`；授权进入 `delivery-spec` + `delivery-ux` 补齐风险确认页规格与渲染帧后再将替代条款并入 `.claude/rules/adrs/ADR-040-extension-package-taxonomy.md` 并冻结设计）。
