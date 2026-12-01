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
| AC-05 | `host-code-supervisor.test.ts` 的 exact failure / retry / second failure；真实 clean engine exit 场景；Solid quarantine retry 与 banner tests | 通过；无到期，显式 retry 后才再尝试；再次失败回到隔离；干净代进程退出／卡死才进入现有恢复入口；健康进程中的可定责单包失败只隔离该包 |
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

## Opus R1 修复与生产打包核验（2026-12-01）

范围为 R1 的一个 Blocker、一个 Major、四项 Minor 与打包依赖检查；本节是实现验证，不代替独立审计。首先合并指定 `origin/alpha`（`9f7704507ba3eb2b4bbaf34f9f6db6af6bd93cf5`），冲突处理保留 V2 catalog/advisory/Office/offline snapshot/degraded banner 与宿主代码／自动化链。没有恢复已退役的 catalog 安装通道。

| 发现 | 修正与具名证据 | 实际结果 |
| --- | --- | --- |
| 链式链接逃逸 | `host-code-prepare.test.ts`: `chained captured %s link is refused before Arborist can touch staging`；真实 superpowers capture 加 `b -> .`、七层 `eN -> e(N-1)/..`、根 node_modules 外链变体。spy 拦截 Arborist，红例只抛 `Arborist must not be called`，未让旧代码触及外部路径。prepare 先拒绝捕获的 node_modules 链接／非目录根节点，普通文件先写、链接后写，reify 前后各做一次物理包含校验与实化；祖先集合从运行树根开始，指回根的 `.` 链接在复制前拒绝，避免向自身递归复制。另一个非 node_modules 链式变体独立证明前置物理校验。 | 红：0 pass / 1 fail；绿：18 pass / 0 fail，两个链式变体均 `path-escape` 且 reify 调用数为零。 |
| respawn readiness 永久等待 | `sidecar-lifecycle.test.ts`: `respawn readiness rejects abandoned and current waiters on %s` 覆盖 unhealthy / recovery-required / retry-exhausted / spawn-throw / enforcement-gap；另有健康连接正例。替换前拒绝旧 Deferred，finally 拒绝未完成的新 Deferred；catch 的 failSync 也实际交给 Effect.runSync 执行。index 的整个 respawn（含退出与早返）使用该生命周期。 | 生命周期文件 21 pass / 0 fail；旧代／当前代等待者均结束，健康连接保留。 |
| 计划停止写库失败不应阻止退出 | `server.test.ts`: `kill/stop still terminates the child when planned-stop persistence throws`；`host-code-supervisor.test.ts`: `a failed planned-stop write leaves an actual exit eligible for quarantine`。kill 和 graceful stop 在 finally 执行；记账失败撤销内存 planned 标记，实际退出仍可保守隔离。 | targeted 红例均复现；实际 spawn listener 的两种停止动作及退出隔离回归通过。 |
| 看门狗范围 | `host-code-supervisor.test.ts`: `host-code watchdog never kills a plugin-free interactive/automation engine`。共享 hasHostCodeAttempts 只承认交互代的 live 尝试；automation 与 interactive 代号相同且后者有尝试时也不误杀。server 的既有启动超时仅为无宿主尝试的引擎兜底，宿主代码代继续由可暂停的监督器负责。 | 初始两例会误杀；修正后 supervisor 文件 13 pass / 0 fail，保留 suspend / resume 与 startup-stall 正例。 |
| clean 代单包失败 | `host-code-supervisor.test.ts`: `a exact/process failure in the clean generation distinguishes package quarantine from engine recovery`。单包归责只隔离该包，其他插件仍能 begin，健康代不转 Recovery；实际进程失败仍进入 Recovery。 | exact 旧断言已按本次裁决替换；正反两种路径通过。 |
| 预览信任版本 | `host-code-actions.test.ts`: `preview refuses stale project trust before resolving or preparing a source`。旧 prompt_version 在预览即拒绝；改为当前版本后才进入来源解析。 | 红例错误地返回 source-changed；修正后返回 project-untrusted，当前版本对照返回 source-changed。 |

本轮命令均在所属包目录执行，结果如下（有交集，不累计为一个总数）：

- `bun run typecheck`：core（2,103 文件／2 projects）、plugin（341）、ext（1,430，含 cases）、util（121）、ui-mac（2,133，含 cases）全部通过。
- `bun test src/main/host-code-prepare.test.ts`：18 pass；最终 `server.test.ts + host-code-supervisor.test.ts + sidecar-lifecycle.test.ts + hub-view.test.ts`：136 pass / 1 条既有条件 skip / 0 fail；强化 automation 同代号对照后 supervisor 单文件 13 pass。
- `bun test src/main/host-code-supervisor.test.ts src/main/host-code-actions.test.ts src/main/hub-view.test.ts src/main/install-from-source.test.ts src/main/packages-store/store.test.ts src/main/old-name-scan.test.ts src/main/local-gate-parity.test.ts src/renderer/codepuppy-ui/upstream-anchors.test.ts src/renderer/extensions/runtime-plugins.test.ts`：161 pass / 0 fail。
- `bun test src/renderer/subprocess-cases.test.ts -t '定制中心三页结构'`：宿主通过，其真实组件子用例 49 pass；保留 S11-C 的三个 degraded banner 用例与 S17 风险确认用例。
- `bun test src/main/subprocess-cases.test.ts -t 'token renewal hot-applies'`：宿主通过，其子用例 8 pass；`sidecar-stop.test.ts + north-star-guard.test.ts`：46 pass。
- Core runtime admission 2 pass；plugin runtime host 2 pass；util bootstrap/reify 27 pass；ext fanout/authority-registry 19 pass。`bash scripts/north-star-guard.sh` 通过。`git diff origin/alpha -- packages/util/src/npm.ts` 为空；Core 接管文件仍仅 plugin/supervisor.ts、plugin/module.ts、plugin.ts。
- `affected-tests --list`：`all tests: .gate-tests changed (gate or declared global input)`。该范围来自本分支原有及合并保留的 reads 声明；本轮新增测试只在既有模块测试文件中，不新增全局 setup。按 brief 未运行全仓 gate／ship。

### 正式产物中的 TypeScript 与 Arborist

electron-vite 5 的 externalizeDeps 仅收集本应用 dependencies（再应用 include/exclude）；typescript 是开发依赖，Arborist 由 util 引入，二者在本配置下被 Rollup 打入产物。无需新增依赖、外部化选项或额外上游接管。实际生产 main 的 prepare 位置指向同 out/main 下的 TypeScript 与 Arborist chunk，而非运行时裸包导入；electron-builder 既有 `files: ["out/**/*", "resources/**/*"]` 包含这些 chunk。TypeScript AST／配置解析仍使用编译器 API；本轮没有另造解析器。

完整命令 `OPENCODE_CHANNEL=prod ALPHA_ENV=prod bun run build` 已执行：首次因尚未生成 Office Python 失败；运行现有 `bun ./scripts/build-office-runtime.ts` 准备构建前置产物后，prebuild 完整通过（含真实引擎 2.2.5 构建），随后 Node 驱动的 electron-vite 在加载配置时遇到 origin/alpha 已有 util 源模块 `.js` 路径解析问题：

```text
ERR_MODULE_NOT_FOUND: packages/util/src/codepuppy-connector-launch.js
imported from packages/util/src/codepuppy-document.ts
```

没有为此改写无关 util 或构建配置。使用 Bun 驱动同一生产 CLI：

```sh
OPENCODE_CHANNEL=prod ALPHA_ENV=prod bun --bun ./node_modules/electron-vite/bin/electron-vite.js build
```

main／preload／renderer 全部构建通过。实际 main 产物中 TypeScript chunk 约 9,808 kB、Arborist chunk 约 2,049 kB。构建时移除 Sentry 凭据环境，未上传 sourcemap 或发布。构建生成的已跟踪 Office 工具清单差异已还原，未混入提交。

另以同一生产 main 配置、同一 externalizeDeps 策略仅替换一次性探针入口为真实 prepare，在仓库外临时目录构建；目录中仅复制正式 dependencies 内的 effect，不提供 typescript／Arborist／util 的 node_modules，也不设置指向仓库的解析路径。Electron Node 24.15.0 实际运行：

```json
{"node":"v24.15.0","prepared":true,"nodes":11}
{"node":"v24.15.0","prepared":true,"nodes":21}
```

第二项使用固定 npm 归档 opencode-skills-hub@0.0.5 作为真实 file 依赖，由生产 Arborist 完成重建，并加入可擦除 TS 以实际调用打包的 AST API；enum 对照通过同一个打包入口返回 `HostCodeFailure: abi-incompatible`（退出 1，符合预期）。这是生产配置下的隔离 prepare 核验与实际 out/main 引用检查；没有运行安装版 app.asar，也没有声称已完成签名／notarization 或插件 hook/tool 的模型调用。探针与日志仅留在 /tmp，不加入常驻测试。

遗留去向：ARCH: 默认 Node 驱动的配置加载在 util 源模块 `.js` 引用失败（codepuppy-document.ts:4，origin/alpha 已有同句）——交构建维护 intent item；本轮以 Bun CLI 验证实际生产产物，未扩大实现范围。此前 D4 的真实 hook/tool 调用缺口仍保留，交编排器；未以本次 prepare 或打包探针替代该判据。

提交记录（不推送、不建 PR、不执行 ship）：

- `2103f1e5de62e3bf17ce81add5b5f6a41e427f14` Merge remote-tracking branch 'origin/alpha' into feat/wave2-s17-runtime-plugins
- `3c28f1aff20ab8bc2e504996031063a7f23a03d7` test(runtime): reproduce pre-reify chained symlink escape
- `6c60784a1ae2122686ab180b7b0583b65a2350d5` fix(runtime): contain and materialize captured tree before reify
- `9261f2980744755ea6bbbe9c31884d8775c43da6` test(runtime): reproduce recovery watchdog and trust failures
- `52cc8965b7ef34682b1f36340672f598f5f0749d` test(desktop): cover unsettled respawn readiness waiters
- `22375cad0cc8f46c8f8c333f16205b20e228472a` fix(runtime): settle respawns and constrain host-code recovery
- `29becaa5b439e2cd1f9d8e5d2da33143049cd42a` fix(runtime): preserve suspend-aware startup timeout ownership

## Ship Run 1：测试宿主、IPC 咽喉与实采夹具修正（2026-12-01）

本轮只修 brief 列出的八组失败及同一嵌入式装载链上的旧夹具，不改生产 RuntimePluginHost、第一方 realpath 判定、保留 ID、缺授权拒绝、原生 npm/Git 托管要求或熔断阈值。brief 写作 bootstrap v2；当前冻结代码的共享常量已经为 3，因此测试引用 CODEPUPPY_BOOTSTRAP_VERSION 并补齐 interactive purpose，不把生产协议降回 v2。旧版本拒绝测试与运行快照自己的 v1 保持原样。

**激活失败的实际原因**：通用 codepuppy-engine 只有在 bundledManifest 用例填写 extPlugin，普通用例中的真实 ext 因而不能通过第一方路径识别；探针既没有绑定测试 main 的授权端口，又使用 codepuppy.test / codepuppy.upstream-probe 保留 ID。修正为始终声明实际 ext 路径与清单路径（清单只有明确需要工具来源证明的用例才生成），普通探针用非保留 ID，测试 main 通过共享 test fixture 明确授予确切 realpath。第三方探针照常走生产 admit → begin → settle；未知路径继续拒绝。直接启动的 observer、retry 探针与 fanout 夹具使用同一个授权入口；没有按任意临时目录放行或给保留 ID 开例外。

| 组 | 实际修正／命令（各包目录） | 结果 |
| --- | --- | --- |
| Bootstrap／Core | 更新四个旧 Core bootstrap 夹具与 connector-launch-generation，引用共享常量；`core: bun test test/codepuppy-project-watch.test.ts test/codepuppy-mcp-runtime.test.ts test/codepuppy-runtime-plugins.test.ts test/codepuppy-plugin-console-sovereignty.test.ts test/codepuppy-local-launch.test.ts test/codepuppy-discovery-sovereignty.test.ts test/codepuppy-config-sovereignty.test.ts` | 77 pass / 0 fail，含 Console 排除与准入／保留 ID 负向臂 |
| 嵌入式／upstream probes | `ext: bun test`，包含上游探针、项目插件隔离与 setup-order；当前实际范围为 75 文件，非 brief 中的 68。`ui-mac: bun test src/engine-adapter/engine-cases.test.ts` | ext 1013 pass / 0 fail；适配器 11 个宿主通过，子用例共 43 项 |
| 就绪与官方连接器 | `ui-mac: bun test src/main/connector-launch-generation.test.ts src/main/sidecar-ext-ready.test.ts src/main/official-connectors-recovery.test.ts`。官方连接器夹具按两次真实 fork 验证代号轮换；退出回调断言等待失败协调结束 | 5 pass / 0 fail |
| IPC 咽喉 | runtime-plugins 全部经 extIpc；warning 包装递归覆盖 hostCode 命名空间、每次调用重读桥。`ext-ipc-warning.test.ts + ext-ipc-chokepoint.test.ts + runtime-plugins.test.ts` | 嵌套 warning 红例 1 fail 后修正；文件集 28 pass / 0 fail |
| 只读文件清点 | execution-file-sites.tsv 的 metadata 所有者登记四项 lstat / realpath 包含检查；不扩大文件内容 I/O 权限。`execution-file-sites.test.ts` 随下方守卫文件集运行 | 通过，未知／重复／陈旧登记的负向臂保留 |
| 实际重采样 | 仓根 `bun packages/ui-mac/test-fixtures/engine-adapter-sampler/sample.ts`；临时 HOME、真实 CLI 引擎与本机模型桩；输出 fixtures written，17 份 JSON 由采样器生成，未手改身份 stamp | 退出 0；fixture-identity 5 pass，15 个直接夹具消费文件合计 178 pass / 0 fail |
| R5／时间线 | 自动化连接身份必须先由所属引擎 IPC 取得，再 await recordWorkspaceOpen；服务器选择及导航均在记录之后。结构检查只允许 R5 的这一个只读身份查询前缀，其余记录点仍先记录；时间线 fragment 恢复括号形态，保留 banner 与唯一 timeline 宿主 | project-writable-navigation、execution-file-sites、ext-ipc-chokepoint、session-timeline 文件集 24 pass；自动化真实渲染 39 pass；Hub 49 个组件子用例通过 |
| 宿主代码安装拒绝 | package-plugin.wiring 验证 consent-required、无 components／grants、缺安装行不能启用。两项旧 chat/folder 原生代码用例也改为同样的求值前拒绝；声明式 Git／Registry 安装正例继续执行 | package-plugin 宿主 1 pass；entrypoints 五个子用例通过 |

R5 一次性反向核验：把 servers.add 移回 recordWorkspaceOpen 之前，`bun test src/main/project-writable-navigation.test.ts -t 'each record point'` 为 0 pass / 1 fail；随后 scoped git restore 恢复已提交的生产顺序。未放宽现有运行时权限，也未改门控阈值。时间线的真实组件宿主耗时约 6 秒，直接使用 Bun 默认 5 秒时曾超时；以 `bun test --timeout 30000` 执行上述固定文件集全部通过，未修改测试超时或生产计时器。

额外直接宿主同步：created-plugin、install-from-source、package-mcp-oauth 给既有 observer 确切授权并声明真实 ext；engine-plugin-policy 的 nativeSources 状态来自测试 main 的已授权路径，未知路径禁用，未经托管的 npm 说明符明确不执行；项目不信任与用户 deny 负向臂保留。六项策略子用例及三个直接宿主通过。无人值守用例此前只接 hub host，S17 已把名单回执移到 automation 所有的 unattendedRuns；测试传输现接生产 unattendedRuns 的 attach / acknowledge / detach，16 个无人值守子用例通过，不更改调度器或生产隔离策略。

检查：五包 bun run typecheck 均通过（core 2,103 文件／2 projects，plugin 341，ext 1,431 含 cases，util 121，ui-mac 2,134 含 cases）；old-name-scan + upstream-anchors + local-gate-parity 34 pass；north-star 通过；git diff --check 通过。`affected-tests --list` 仍为 `all tests: .gate-tests changed (gate or declared global input)`，来自既有分支声明；本轮没有修改全局 test setup 或新增第四处 Core 接管。没有 push、PR、merge 或 ship。

**尚未解决的额外观察**：扩大到 `src/main/engine-cases.test.ts` 后，bootstrap-launch-parity.engine.cases.ts 的记录断言实际通过（1 pass），但 afterAll 在 engine.close 等待 120 秒超时。将 mock SSE 提前停止的一次确认仍复现，已还原该尝试，没有提交超时延长、跳过或吞掉清理。该文件不在本轮指定的失败清单中，根因尚未归属；按 scope discipline 交编排器决定后续去向，不能声称整个 ship 已全绿。该扩大运行初始 19 个宿主通过、7 个失败，另外六个失败宿主已分别修正并定向通过；未重复运行整个 main 宿主表。

本轮预期外规模主要是必要的实采产物：17 份 JSON，7,413 行新增／7,558 行删除（含动态 ID、时间戳、身份与真实事件内容变化）。新增共享授权夹具放在 plugin/test；超出初始点名文件的直接宿主变动均为同一准入／回执所有者变化所需。保留此前 D4 hook/tool 模型调用的独立验证缺口，本轮不冒称补齐。

实现提交：
- `cf3782a526b8456270741920067508370c46621d` test(extensions): cover warnings from nested host-code IPC
- `d7b46216813e5e99973778404ebade2d1b804c83` test(runtime): align embedded harnesses with bootstrap and admission
- `b3f6c305a75d6752611c747f6964771e5d5f4b60` fix(extensions): use IPC chokepoint and preserve navigation ordering
- `eee9f039ef33811e4d1a816d93c3e653e5d5257b` test(runtime): authorize direct engine fixtures through current owners
- `273ba13825bad8a5e6b21f1c29e02459baabe349` test(adapter): resample fixtures against S17 engine identity

文档合同检查另如实记录：复用 Alpha 单仓 profile 并用 checkout-parent 映射到本 worktree，`check-docs-contract --changed-since 4d9e42e884796bae21ca57999488582680527eaa` 为 58 errors / 267 warnings。首项为 README 的配置 Project 链接缺失，本验证记录中的历史 INT-safety / INT-upstream-upgrade-readiness 引用亦因本次触碰而列为错误；本轮新段未引入这些引用。没有改写历史记录或无关文档来消红，交文档治理去向；文档合同检查不计为通过。初次未传 checkout-parent 的 repo.missing 是调用配置问题，已校正后取得上述实际扫描结果。
