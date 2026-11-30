---
id: ADR-040-host-code-amendment
title: ADR-040 修订草案：受管 OpenCode JS/TS 宿主代码例外
summary: 待 owner 签署的精确替代条款；保留磁盘插件数组封口，以四道护栏准入唯一宿主代码例外。
kind: adr
status: proposed
version: 1
amends: ADR-040
owners: [owner]
last_reviewed: 2026-11-30
---

# ADR-040 修订草案：受管 OpenCode JS/TS 宿主代码例外

## 效力与依据

**这是送签草案，不是生效 ADR。** 不修改或替换运行时加载的 [ADR-040](../../.claude/rules/adrs/ADR-040-extension-package-taxonomy.md)，不借草案宣称此前被否决的 Phase 4 已恢复。生效条文须由 owner 明确签署本版本；编排器才可把下列替代条款并入原 ADR，保留原文历史与本稿/设计链接，并在原 ADR 标明受替代的小节。ADR 修改合并前必须有签署记录；本草案合并也不得被当作放行生产宿主代码的授权。

产品选择已经批准：[alpha-work:INT-mcp-and-plugin-platform I-06 U-02/U-03](https://github.com/impharaon/alpha-work/blob/e0eebb026901837688e1a713ba29f797976ec36c/docs/intents/INT-mcp-and-plugin-platform.md)，U-03 原话「选 b，确认。」本稿只把该选择的架构边界具体化，不把作者的数值、接口和实现判断写成 owner 原话。技术细节的唯一来源是 [设计 v1](../specs/opencode-js-runtime-plugins/design.md) §4–6；独立设计审查尚未发生。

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

1. Code Puppy 允许用户在定制中心托管安装、启停、更新及卸载第三方 OpenCode JS/TS 运行时插件，来源包括 npm、Git 和本地包。安装记录、来源与完整性纳入 I-08 的唯一 PluginPackageV2 / packages.db；不另设逃生安装器。入口、依赖和构建输出按具体 revision 固定；运行不解析 floating tag。
2. 安装与列表必须显式标明 **「宿主代码 · 无沙盒」**；首次运行前经过独立风险确认。main 将确认绑定包、来源身份与作用范围；模型/renderer 的布尔声明不等于用户同意。原生来源也不能先执行再补记录。披露说明其具有本机用户权限，进程隔离和崩溃熔断均不是安全沙盒。
3. 项目 `.opencode/plugin/`、`.opencode/plugins/` 及项目配置里的插件遵守 ADR-049：未显式信任项目前不装载，沿既有项目身份与唯一闸门；项目 allow 不盖过该边界。信任、宿主代码同意、管理策略是合取关系，不互相代替。
4. 后台自动化仅 Auto，**在独立 OS 引擎进程运行，进程启动用途固定为 automation，第三方 JS 从模块求值前即禁止**。独立会话数据库及连接路由防止自动化 Session 被交互引擎恢复；不以会话级 hook/tool 过滤冒充顶层代码隔离。交互进程已加载模块不能进入自动化的模块图；自动化不可用时不回落交互引擎。
5. 每次求值前复用 `ManagedPolicy("plugin.use")`，同时绑定原始策略资源与固定实际入口，不能把包名换成绝对路径绕过 deny；用途、来源、同意、信任、隔离与完整性共同准入。通过现有 PluginModule/PluginSupervisor 激活，不另造执行循环。
6. 崩溃保护由 Electron main 持久监管：记录装载前检查点；首次非计划失败隔离相关第三方包，先持久提交再至多启动一次干净引擎，隔离不自动到期。应用重开识别未闭合启动，恢复仅由用户显式重试；准确阈值、归属、超时与恢复状态以设计 §5.2 为准。
7. **唯一宿主代码例外仅覆盖这个显式 opt-in 的 JS/TS 本体及同进程依赖。** 同包或其他包声明的 hook、monitor、LSP、本地 MCP、启动器仍须经 I-09 的唯一 ExecutionLifecycleHost.spawnSubprocess，在任意会话档位强制沙盒。任意宿主 JS 自行派生进程属于已披露的无沙盒风险，不宣称普通 wrapper 可以约束恶意宿主代码。
8. 磁盘 `plugin[]` / `plugins[]` 新增仍由现有 seal 拒绝。仅受管运行快照可在内存交给加载器；未同意、未知来源或尝试绕过准入的安装仍具名失败。不得自动激活 GUI/TUI 到 Electron main/renderer，不恢复旧 `opencode-plugin` profile、`engine:config` / `engine:plugin` capability 或 V1 引擎桥接。

### 新增窄接管与不变边界

为使前述准入发生在模块顶层代码之前，拟在 `packages/core/src/plugin/module.ts` 的 `PluginModule.load` 增加一次 Core 自有准入调用，并包装所返回 generation 的 effect 记录 setup 结果；逻辑归新的 `CodePuppyRuntimePlugins`，不复制上游加载器。该文件的新增窄接管、north-star 接管登记和失效时具名拒绝须与实现一起评审；此草案不授权改写 Core Session/调度算法。既有 ADR-049 读取点与 ManagedPolicy 是复用边界，不新增第二套信任/策略解释器。

其他条款继续有效：声明与来源分离、Bundle 的包形状、普通声明式资产路径、项目原生来源管理、磁盘 seal，以及第一方 ext 接缝。I-08 统一 IR/账本与 I-09 直推快照取代旧信封胶水的变化由各自原授权交付，本修订不复活或重新冻结旧系统。

### 替代判据①

受管 OpenCode JS/TS revision 具备风险同意且全部准入条件满足，在交互引擎经既有插件生命周期装载成功；同一插件在自动化进程、未同意、未信任项目、policy deny、完整性不符或隔离状态均在求值前拒绝。随意安装写磁盘 `plugin[]` / `plugins[]` 仍须失败。删掉求值前准入后，模块顶层哨兵使负向断言失败；只过滤 hook/tool 的实现不能通过自动化判据。崩溃后重开应用不得重载隔离包或自动重放 provider 工作。

## 签署条件

签署对象是本稿 v1 及设计 §4–6 的具体边界；记录 owner 原话、日期与审查 commit 后再并入生效 ADR。没有该记录时保持 `status: proposed`、设计 `status: draft`，不把签署栏预填为“已批准”。并入后在现行 ADR 链接此稿及设计，标注仅上述条款被部分替代，其他条款不整体废止。
