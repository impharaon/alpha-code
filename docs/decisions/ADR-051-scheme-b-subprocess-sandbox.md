---
id: ADR-051
title: 沙盒下沉到执行单元与调用级权限接缝
summary: 登记 Environment 新 L3 接管及 Tool、Shell、Promise adapter 既有接管扩展，默认派生围栏与文件工作进程共同承接内核边界。
kind: adr
status: accepted
date: 2026-11-30
owners: [owner]
last_reviewed: 2026-12-25
related: [ADR-029, ADR-048, ADR-050]
active_clauses: {"sandbox":{"scope":"shared","rule":"按会话步骤约束实际执行单元，解围限单次，使用时复核授权范围、有效性与实际目标，核对各平台边界。"}}
retired_clauses: {}
---

# 沙盒下沉到执行单元与调用级权限接缝

依据：[DESIGN-safety-4tier-scheme-b](../design/safety-4tier-scheme-b.md) §4、§6、§10；[四档权限规格](../specs/safety-4tier-scheme-b/spec.md)。owner 2026-11-30 原话「全部按照你的推荐。」批准新增 `packages/core/src/environment/environment.ts` L3 接管及 `tool.ts`、`shell.ts`、`adapter.ts` 的扩展范围（设计 §10 第 2 项）。当时的 accepted 只登记该接管授权，不表示规格、UX 或技术设计已经冻结，也不表示实现已完成。

## 接管边界

- **新增 L3：`packages/core/src/environment/environment.ts`**。只在本地驱动分派处接入执行宿主，文件与派生操作在调用时读取来源；受围栏文件操作交给内核约束的文件工作进程。远端驱动保持既有分支；未发布 Code Puppy 宿主时保留上游行为。七个 Files 方法、错误标签与 cause 保持既有契约，不逐个接管文件工具，不改 Location 为会话作用域。
- **扩展既有 L3：`packages/core/src/tool.ts`**。只为无命名空间的 shell/read/write/edit/patch/glob/grep 工具体建立调用级来源，其它工具与内部钩子显式清空；包括 Code Mode 嵌套回到同一路径的执行。保留 ADR-050 根进度遮盖边界，不新增同名工具拒绝。
- **扩展既有 L3：`packages/core/src/shell.ts`**。在 create 入口捕获来源，仅在派生 fiber 恢复，create.before、prepared、capture 钩子不携带来源；无围栏命令跳过 Homebrew 委派，受围栏委派保持原通道。不改捕获发布、背压与清理契约。
- **扩展既有 L3：`packages/plugin/src/promise/adapter.ts`**。跨 Promise 包装携带模块私有认证的来源句柄，在内置执行器恢复 Effect 作用域；丢失或伪造句柄按受围栏执行。保留 ADR-050 的事件分派。

执行来源、宿主端口与判定结果由 util 自有模块持有，util 不向上依赖 schema/core。`FSUtil` 通过构建期模块替换适配完整路径操作端口，属于 L1，磁盘上的 `packages/util/src/fs-util.ts` 不改、不加入 L3 排除。完整接口以设计 §4 为唯一权威。

## 理由与威胁边界

引擎进程自身的系统沙盒不能撤销，也不能派生无围栏子进程。会话级零重启切换要求引擎不再自套沙盒，由派生地板将未持有效一次性凭证的派生统一包入当前 profile。profile 通过 `sandbox-exec -p` 参数传递，不落可写盘。凭证与本次命令及参数绑定；只有内置交互工具候选经主进程确认用户对根会话选过无沙盒，才可解除。自动化一律拒绝解除。

内核边界从引擎进程移动到子进程、文件工作进程与经 FSUtil 适配器执行的路径操作。引擎进程内直接 `node:fs` 与网络不受内核约束，固定访问点依赖清单守卫，进程内网络依赖代理约定；进程内第三方 JS 仍属已披露的宿主代码风险，不宣称方案 B 隔离它。第三方扩展子进程、共享终端与命令子任务不能借会话解除围栏。

打开项目改为主进程推送 profile 修订，新文件工作进程就绪且确认后才生效；已运行子进程保持原 profile。owner 选择 AC-05(a)：终端新开、连接器重连，不静默终止已有进程。

## 未采用的替代

- 引擎级重启切档：不满足 owner U-50 选定的会话级零重启结果。
- 仅包装 Environment 派生：遗漏 AppProcess、原生 PTY 等绕行入口；采用默认派生地板。
- 在 TypeScript 写路径谓词：不能等价覆盖内核的软链、卷与大小写语义；文件操作交同一内核判定。
- 逐个接管 instructions、variable、prompt、skill、filesystem：增加多个 L3 且漏掉未来 FSUtil 调用；采用一处 L1 替换。

## 验证与北极星不变量

实现时在 `scripts/north-star-guard.sh` 的 `UPSTREAM_EXCLUDES` 只新增 environment.ts，既有三处沿用原登记；权威册登记 `execution-fence-scope`，机制引用设计 §4.4/§4.6/§4.9/§4.10。本次文档不提前改守卫或登记为已实现。

- 引擎解除自身围栏、派生地板、文件工作进程、FSUtil 替换、直接文件访问清单、修订推送与旧扩展签发退役必须原子落地，不出现中间裸奔状态。
- 实现证明涵盖真实 Electron 派生原语、shell 模式、fork IPC、打包 PTY 只包一次及 Code Mode；去掉地板的反向臂应暴露围栏外执行。最小 profile 的命令行 S0 不替代这些证据。
- 文件工作进程用生产 profile 拒读凭据存放点、拒写保护配置；FSUtil 路径含软链的用例在撤掉适配器后必须失败。错误保留现有类型与 errno，工作进程故障不退回裸文件操作。
- 验证跨 Promise 来源恢复、其它工具与钩子清空、不同 Location 登记及在途步骤/子代理档位冻结；自动化、命令子任务与第三方扩展不得取得无围栏执行。
- 凭据主进程保管与 ADR-050 输出遮盖四档保留；不改变 Schema → Core/Protocol → Server 依赖方向，不切换引擎代际 API。升级上游时复核上述四处接缝与 L1 端口。

已核：Codex（GPT-6）按已授权设计登记，未新增接管或产品限制；遗留实测与批准条件归设计 §2/§10，规格与 UX 仍待 owner 审批。

## 修订（2026-12-06，`#1919`）：声明式变更在 Location 级收敛，不重启引擎

依据：owner 2026-12-06 裁决（编排器转述，记于 [DESIGN-v033-core-reliability](../specs/v033-core-reliability/design.md) §2「已定勿重开」①）：声明式插件 / MCP / 连接器变更在 Location 级收敛，**不重启** sidecar 引擎进程；只有宿主可执行代码变更才重启引擎。机制与收敛表以该设计 §4.4、§4.5 为唯一权威（R28），本段只登记对本 ADR 的影响。

- **重启范围收窄。** 引擎重启只剩宿主可执行代码一类：`opencode-plugin` 组件与原生 `plugin` 来源（`origin: "host-code"`，Location 空闲后经重启队列执行）。包 MCP 安装 / 启停 / 卸载（含自建连接器）由托管收敛逐 Location 生效；全局与项目包 agent / command、技能路径经显式层与热加载生效；技能内容、原生来源开关、模型目录、连接器工作区走非强制 Location 重载。三者都不重启引擎。
- **进程围栏不变。** 连接器增删不改变 `PlanProcessFenceInput`，不发 `FenceRevisionCommand`；本 ADR 的修订推送仍只管写入范围。
- **出网放行集热替换。** 账本提交在托管 MCP 收敛之前整份替换动态半场；派生失败照旧清空（fail-closed），移除连接器后只会更严。fork 时那一次刷新保留。
- **单一启动方。** 托管包 MCP 在显式热层只以中和形态出现，连接只由托管收敛经引擎运行时覆盖层控制；配置层不得独立启动它。
- **凭据恢复同一方向。** 拉取超时与读表失败不再重启引擎，改为推当前整表并请求一次非强制 `credential-recovery` 重载（DESIGN-v033-core-reliability §4.6；DESIGN-stored-credentials-fence §4.2 的同步记录）。
- **不变项。** 上文接管清单、派生地板、文件工作进程与四档会话权限的判据不变；本修订不新增接管、不新增用户确认或等待。

## 适用说明（2026-12-23）：原生桌面沿用同一条款

`#sandbox` 不变。原生候选包随带同一个引擎宿主，派生地板、文件工作进程与调用级来源照常生效。围栏内容、修订推送和解除授权的桌面一侧改由 Rust 承接，职责与缺口见[原生执行与权限](https://github.com/impharaon/alpha-work/blob/main/docs/specs/codepuppy-native-upgrade/execution-permissions.md)。上文「规格与 UX 仍待 owner 审批」是 2026-11-30 当日状态，[四档规格](../specs/safety-4tier-scheme-b/spec.md)已于当日及 2026-12-09 获批。

## 2026-12-25 增补 · 生效与失效共用同一权威

沿用 `#sandbox`。根会话曾经获得的高权限不足以证明下一步仍可用，站点曾经获批也不足以证明这次到达了授权对象。把可恢复的用户选择、在途步骤的档位和仅供一次执行的许可分开，能在不打断正常工作的情况下收回后续权限。

- 步骤绑定生效时的档位和来源，调用按次核验。撤销、取消、代次与作用域变化由原属主处理，过期回执不能恢复权限。
- 受管出口区分申请对象、获批范围、环境证据与执行目标。更换网络不自行改写授权。平台提供事实，授权归既有属主。页面与编排层不得另建判定。
- 沿用 [ADR-060](./ADR-060-native-desktop-boundaries.md) 的唯一决定权和双重验收。按[四档](../specs/safety-4tier-scheme-b/spec.md)与[联网](../specs/tool-network-egress/spec.md)核对旧能力和独立效果，特定地址、交互和验证样例留在专项规格与设计。新增限制或额外步骤须有明确用户决定。
