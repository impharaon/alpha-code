---
id: VERIFY-opencode-js-runtime-plugins
title: JS/TS runtime plugins — implementation verification
summary: S17 的实际引擎、持久隔离、授权与界面验证；明确区分已执行证据和发行包／硬件验证缺口。
kind: verification
status: active
owners: [Code Puppy runtime maintainers]
last_reviewed: 2026-12-01
review_after: 2027-03-01
---

# 运行时插件验证

对象：[规格 v1](../specs/opencode-js-runtime-plugins/spec.md)、[设计 v6](../specs/opencode-js-runtime-plugins/design.md)、已签署的 [ADR-040 修订 v3](../decisions/ADR-040-host-code-amendment.md)。本记录只登记实际执行结果，不代替独立审计，也不声称所有 §8 子判据均已完成。

环境：macOS arm64，Bun 1.4.4，随包 Electron 42.3.3 / Node 24.15.0。测试使用临时 HOME、配置和数据库；没有访问生产凭据、发送模型请求、推送或发布。

## AC 与具名证据

以下 `bun test` 命令均在对应包目录运行。完整真实引擎场景属于 scenario/nightly；本次按 brief 明确要求执行。

| AC | 具名行为与检查入口 | 实际结果 |
| --- | --- | --- |
| AC-01 | `ui-mac: src/main/host-code-actions.test.ts` 的来源变化重新同意、原生链接确认；`host-code-consent.fast.test.ts` 的 sender / preview / request / revision / project / generation 幂等；`renderer/extensions/runtime-plugins.test.ts`；`./test-component/hub-three-pages.cases.ts` 的 runtime folder install | 通过；取消不调用 confirm，允许只提交一次，同来源免重复确认，换来源重新确认 |
| AC-02 | `./test-component/plugin-source-results.cases.ts`、`./test-component/ext-package-detail-wiring.cases.ts` | 12 / 15 通过；声明式安装保持直接提交，无风险框 |
| AC-03 | `host-code-supervisor.test.ts` 的 runtime view；`host-code-actions.test.ts` 的 native link management；实际 Solid 列表测试 | 通过；正常来自当前代 setup 检查点，停用／卸载与原生绑定同事务同步 |
| AC-04 | `host-code-supervisor.scenario.test.ts` 的 import-exit / import-throw / setup-throw / reserved-id、post-healthy crash、blocked event loop、import event-loop stall；`host-code-supervisor.test.ts` 的 relaunch / planned stop / suspend | 真实退出、导入异常、setup 异常、健康后崩溃、30 秒心跳丢失及 60 秒启动卡死均隔离；干净引擎能创建新 Session。未用真实供应商验证恢复后的模型回答 |
| AC-05 | `host-code-supervisor.test.ts` 的 exact failure / retry / second failure；真实 clean engine exit 场景；Solid quarantine retry 与 banner tests | 通过；无到期，显式 retry 后才再尝试；再次失败回到隔离；干净代再次失败进入现有恢复入口 |
| AC-06 | `host-code-supervisor.scenario.test.ts -t 'PIDs and databases'`；`server.test.ts` 的 automation spawn / on-demand starts；`automations/automation-cloud-refusal.test.ts` 的 history open | 实际交互 PID 17478、自动化 PID 17479，独立端口与 SQLite；同包顶层／setup 哨兵仅交互执行，关闭自动化后交互 `/api/info` 仍 200；不可用不借交互实例 |
| AC-07 | `install-from-source.test.ts`、`packages-store/store.test.ts`、`ext-ipc.test.ts`、`ext-write-channels.test.ts`、Core runtime admission test | 已执行入口拒绝、缺授权零求值及幂等检查通过；现有 IPC degraded version/corrupt ledger 两例保持可注册且写入结构化拒绝 |
| AC-08 | `core: test/codepuppy-runtime-plugins.test.ts`、`test/codepuppy-project-gate.test.ts`；`plugin: test/codepuppy-runtime-plugins.fast.test.ts`；`ext: src/plugin-fanout.test.ts` | 信任、作用域、授权与政策继续相与；原 npm 名、scoped range、别名、Git 资源及 raw / realpath deny 在 begin 前生效；扇出拒绝逃逸链接 |

## §8 的执行范围

- **D1**：真实 Git copy 的两行相对 shim、`Host.resolve` 的 synthetic parent、内存注入与磁盘 seal 已测。实际 npm main-only 的 `is-even@1.0.0` 在 Electron main / utilityProcess 完成 reify、SRI 与 `Host.resolve` 探针。不能把这项库入口探针称为 npm V2 插件 setup 成功。
- **D2**：9 项 prepare 边界检查通过，含树外链接、树内链接实化、enum / namespace / 参数属性 / JSX / 依赖 TS / tsconfig paths。真实发布包 tarball 的受控 postinstall 变体在 `.npmrc ignore-scripts=false` 下仍不执行；直接 Arborist `ignoreScripts:false` 的阳性对照确实执行。运行树与 `package_files` 活引用、篡改、隔离保留、卸载 GC 由 `packages-store/store.test.ts` 覆盖。没有完成 npm / Git / local 三种来源各自完整 UI 安装→更新→停用→卸载的全部交叉组合。
- **D3①–②**：同意幂等与变化复验、原生首次关闭、链接状态同步、跨项目拒绝和 fanout 链接拒绝已有命名测试。未把原生实时编辑、所有入口和所有拒绝条件的笛卡尔积称为已执行。
- **D3③**：真实双进程已测；启动参数、数据库、安全检查、调度／解析的 automation-only 归属及历史连接另有单元／渲染证据。未对每种自动化触发形式分别重复 OS 级 PID 场景。
- **D3④**：真实重复非保留 ID 的后一个包持久 `failed`，未留在 importing；保留 ID 直接来自 reason 字段；实际导入／setup／exit(0)／SIGKILL／卡死／健康后故障、迟到检查点、重开、计划停止、600 秒模拟 suspend 和恢复宽限均有证据。原定 60 秒健康崩溃场景已通过一次；修正强杀后只重跑失败的两个 stall 用例，没有重复无改动的长时用例。
- **D4**：Core 测试确认第三方 GUI 不暴露；声明式派生器保持既有沙盒。实际发行包 setup 在 v6 复验中已通过；hook/tool 成功调用尚未实测，见下方具体记录。

## §10 运行期假设和限制

1. 实际 Electron main PID 51907 / utilityProcess PID 51910 的一次性探针输出 Node 24.15.0、`npmMain:true`、`sri:true`、`ERR_CODEPUPPY_PLUGIN_IMPORT_ESCAPE`、`erasableTs:true` 与 `ERR_UNSUPPORTED_TYPESCRIPT_SYNTAX`。机制使用 Code Puppy 自有 `codepuppy-npm-reify.ts`，上游 `npm.ts` 未修改。
2. `host-code-resolve-guard.scenario.test.ts` 在实际 Electron Node 下通过；覆盖 shim 同步解析、包内可擦除 TS、越根求值前拒绝、缺失运行树不阻断守卫注册。真实引擎场景使用生产 engine bundle、加载器、检查点请求者和 main 守护进程，只以 Node IPC 代替 Electron parentPort。
3. 心跳计时、暂停与 30 秒恢复宽限已用真实账本和受控时钟验证；main 已接 powerMonitor。**没有让使用中的电脑物理合盖睡眠**，不将模拟事件等同硬件验证。
4. v4 初次探针：实际 npm 发布包 **oh-my-opencode@5.1.90**，SRI `sha512-92Xrzpq3kR2gObJPpb/sKEQfxQ60z5YcCy2CnUDcoGDPxWbzqiCYWqXrq0PR3v6ZemfPxRAAqr0c5+HMsJ3shg==`，声明 server 为 `./dist/index.js`。调用真实 prepare 返回 `abi-incompatible`；发行树包含 `bin/platform.d.ts`、`dist/create-runtime-tmux-config.d.ts` 等。冻结 §4.2 的 `node_modules/**/*.ts` 拒绝条件也命中声明文件，故没有执行此包的 setup / hook。这是 v4 规则下的历史结果；声明文件排除已获编排器澄清，当前 v5 复验结果见下，不再将声明文件作为当前阻断依据。

## 界面实检

使用生产 `HostCodeConsentDialog`、`RuntimePluginRow`、`RuntimeQuarantineBanner` 与 canonical CSS 的临时 Vite / headless Chromium harness；main preload 仅换成自有安全视图 DTO。1280×900 和 900×800 均无页面异常或横向溢出；已人工查看实际 PNG。完整 ExtensionHub 的来源按钮→风险框→安装行由真实 Solid DOM 用例另外覆盖。这些图是实际组件证据，不是新设计稿。

[风险框 1280](opencode-js-runtime-plugins/risk-1280.png) · [风险框 900](opencode-js-runtime-plugins/risk-900.png) · [列表和通知 1280](opencode-js-runtime-plugins/list-1280.png) · [列表和通知 900](opencode-js-runtime-plugins/list-900.png) · [深色列表](opencode-js-runtime-plugins/dark-list-1280.png) · [深色风险框](opencode-js-runtime-plugins/dark-risk-900.png)

## 变更归属与检查

Core 仅接管 `plugin/supervisor.ts`、`plugin/module.ts`、`plugin.ts` 三处；`npm.ts` 与 `engine-plugin-seal.ts` 无差异。新检查点和渲染测试使用模块名，长时真实进程测试在 scenario 层。新 `.gate-tests` reads 仅声明 renderer 子用例和 scenario 的生产引擎输入；因本分支修改了该声明文件，本次 `affected-tests --list` 的原文范围行为 `all tests: .gate-tests changed (gate or declared global input)`。遵照 implement brief 未运行全仓门或 ship；完整 PR 门归编排器。

`server.test.ts:1172` 的联合运行污染来自测试进程遗留的环境快照／启动文档；测试夹具现在逐例撤销这两种状态。`server.test.ts + hub-view.test.ts + sidecar-stop.test.ts` 联合运行结果为 **108 pass / 1 skip / 0 fail**。


一次性变异验证（不加入常驻重复测试）：临时把 `ignoreScripts` 改 false、删去原来源政策资源、删去 projectable 项目作用域、从 package_files 活引用查询移除 runtime_digest，以及分别把 loadTarget 改为入口文件／运行树根。六项均在具名行为断言上红（非编译失败），随后用 scoped git restore 恢复原文件。npm node_modules 目标与同包多条目等剩余 D1 变体未执行，不据此声称 D1 全部变异通过。

相关检查：5 包 `bun run typecheck`（core / plugin / ext / util / ui-mac，含 cases）通过；north-star 通过；parity + old-name-scan + upstream-anchors 共 34 通过；authority-registry 与 fanout 共 19 通过；Core 闸门与 runtime 27 项、util bootstrap / npm 27 项、准备边界 9 项、IPC 子用例 34 项、数据库／路径／配置／seal 108 项通过。组件子用例 12 项，Hub 46 项，包详情 15 项，来源结果 12 项，工作区 37 项，automation renderer 39 项通过。

文档检查先用 portfolio 原路径失败（本机默认 checkout 不存在）；继而从同一 Alpha profile 派生仅当前仓的临时检查范围并映射至本 worktree。新增验证记录只使 docs/README 生成索引增加一行；未修复检查器报告的仓库旧 Project 链接和历史断链；当前检查共 57 项错误，其中 README 既有 INT-safety / INT-upstream-upgrade-readiness 引用因生成索引文件本次变更而由 warning 升为 error。未为消除此类既有错误改写保护文档。


收尾快速确认：5 包 typecheck 再次通过；Core 27、util 27、host-code / UX 27、old-name / parity / upstream-anchors 34，共 115 项通过。四个临时变异源文件无未提交差异；npm.ts 和 engine-plugin-seal.ts 对 origin/alpha 无差异，Core 接管仍仅三处。新增文档行没有引入旧名词元；现有历史链接保留。


## 声明文件澄清后的固定版本复验（设计 v5，2026-12-01）

按编排器批准的 §4.2 澄清，prepare 仅跳过声明文件的可执行 ABI 检查，仍对其字节生成 tree 节点与摘要；依赖目录内 tsconfig 的 paths 不参与检查。可执行依赖 TS、包自身非可擦除语法与 paths、ignoreScripts 和链接逃逸规则均保留。

回归采用原有 obra/superpowers capture 和真实 `opencode-skills-hub@0.0.5` tarball，只受控增添声明／可执行／配置成员。测试在未修代码上为 11 pass / 1 fail，失败为声明文件允许用例；修正后 `cd packages/ui-mac && bun test src/main/host-code-prepare.test.ts` 为 **12 pass / 0 fail**。正向用例同时覆盖包内 `dist/foo.d.ts` / `.d.mts` / `.d.cts`、依赖内对应声明（含 declare namespace / enum）、依赖 tsconfig paths，并核对六个声明文件的字节、哈希与 tree 节点。负向用例覆盖真实安装的依赖 `index.ts` / `index.mts`、包内 `src/bad.ts` enum 和包内 tsconfig paths，均保持 `abi-incompatible`。

再次通过生产 reify / prepare 调用固定的 `oh-my-opencode@5.1.90`（沿用上述 SRI，ignoreScripts:true），实际输出：

```json
{"version":"5.1.90","prepared":false,"code":"abi-incompatible","error":"Error: abi-incompatible"}
```

只读检查最终 staging 依赖树，排除 `.d.ts` / `.d.mts` / `.d.cts` 后仍有 **1325 个可执行 TS/JSX 文件**；例如 `node_modules/zod/src/v4-mini/index.ts`、`node_modules/entities/src/escape.ts`、`node_modules/s-js/src/S.ts`。该闭包中 zod 为 4.6.7、entities 为 7.0.1、s-js 为 0.4.9。这些文件仍命中本次明确保留的可执行依赖 TS 拒绝规则。

**真实引擎 setup 仍未执行**：prepare 未产出可安装、可准入的运行树，不能绕过该闸门将包送入引擎。没有删掉依赖源码、放宽扫描到“仅可达文件”、另行构建或伪造 setup 成功；也不据此断言该包是否具备 V2 effect/setup。D4 的真实 setup + hook/tool 成功判据仍未闭合，当前具体阻断已从声明文件误拒改为可执行依赖 TS 合同。


## 休眠依赖源码澄清后的固定版本复验（设计 v6，2026-12-01）

本次只收窄依赖文件扫描：依赖内休眠 TS/JSX 源码照常哈希封存；共享入口解析之后，真实入口若落在 node_modules 且为可执行 TS/JSX 仍拒绝。包自身 AST / JSX / tsconfig paths、声明文件摘要、ignoreScripts、SRI、链接检查保持原合同。

回归在未修代码上为 **15 pass / 1 fail**，红例是带编译后 dist/index.js 与休眠 src/index.ts / index.mts / view.tsx 的真实 npm 依赖变体。修正后 `cd packages/ui-mac && bun test src/main/host-code-prepare.test.ts` 为 **16 pass / 0 fail**；正向逐个核对休眠源码的节点、字节和哈希，负向覆盖解析入口落在 node_modules 的 ts / mts / cts / tsx / jsx，以及包自身 enum / namespace / 参数属性 / JSX / tsconfig paths。`bun run typecheck`（含 cases）通过。

固定 `oh-my-opencode@5.1.90`、沿用上述 SRI 与生产 reify/prepare，输出：

```json
{"version":"5.1.90","prepared":true,"nodes":9465}
```

准备目录按生产 main 的调用方式采用 canonical realpath，生成的 shim 为两行相对导出 `../../node_modules/oh-my-opencode/dist/index.js`。随后以真实包账本 installPackage 安装／封存这 9465 个节点，授予测试夹具的显式 host-code 同意，经生产 engine bundle、resolve guard、RuntimePluginHost、begin / settle 与 main supervisor 装载，未替换发行包的入口或 setup。Electron Node 24.15.0 的实际结果摘录：

```json
{"pid":91035,"plugin":{"id":"oh-my-openagent","features":{"server":true},"state":{"status":"active"}},"package":{"package_id":"opencode:oh-my-opencode","crash_count":0,"tripped_at":null,"trip_reason":null},"attempt":{"phase":"active"}}
```

同一真实引擎已成功创建 Session（200）、模型预热（200）并返回插件 inventory；检查点 active 由 setup-complete 写入。探针结束按 planned-stop 正常关闭。该结果证明当前发行版实际装载和 setup 成功；**没有调用真实模型或单独验收一个该包 hook/tool 的执行结果**，不据此宣称整个 D4 已完成。

另用实际 Electron Node 24.15.0 直接导入依赖内 zod/src/v4-mini/index.ts，确认回退错误为 `ERR_UNSUPPORTED_NODE_MODULES_TYPE_STRIPPING`。这是独立的 Node 回退验证；现有加载失败／熔断证据见前文，不将独立检查冒充新的整链路熔断场景。

探针校正：最初临时 harness 存在 /tmp realpath 与打包入口匹配错误，另一次以 /tmp 别名准备导致 shim 相对路径偏移；这些失败均发生于探针自身设置，不作为发行包 ABI 失败证据。最终按生产 canonical staging 约定复验并核对上述实际状态。ARCH: prepare 的非 canonical dir 调用仍可能令 shim 路径偏移（host-code-prepare.ts 的 relative(dirname(shim), file)）；本次未扩展授权范围修复该独立观察，交编排器处置。
