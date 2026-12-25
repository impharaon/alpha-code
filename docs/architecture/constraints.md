---
id: ARCH-alpha-code-constraints
summary: "Architecture constraints and known deviations"
title: Architecture constraints and known deviations
kind: architecture
status: active
owners:
  - alpha-code maintainers
last_reviewed: 2026-12-25
review_after: 2027-06-22
---

# 架构约束与已知偏离

## 原生桌面与共用边界

以[生效条款](../decisions/DECISIONS.md)和[模块地图](modules.md)起步。约束只关联可验证边界，修改先回到对应决定、契约或已批准规格。当前偏离需要列明具体路径与影响，留在原属主处处理。

| 检查范围 | 应成立的边界 | 证据与局限 |
|---|---|---|
| 迁移与后续演进 | [ADR-060#boundaries](../decisions/ADR-060-native-desktop-boundaries.md#意图继承与行为验收) 覆盖全部模块及已迁移能力。每个适用行为分别证明兼容性与独立正确性 | 沿[模块地图](modules.md)核对真实消费者、有效依据、原观察与最终效果。删除有效能力和两代共同出错均须可检出。历史缺陷附修前反例、修正归属、修后与集成证据。缺项沿原任务回查 |
| 设置与状态 | 渠道隔离、读取无副作用、写入和决定权唯一。新原生数据根不回读旧用户数据 | G1、G2 与设置保存重开场景。已持有的旧端恢复义务限原范围 |
| 契约和依赖 | 共享类型无 I/O，端口由消费领域定义。生产者维护版本与样本 | G3、G4 和受影响的契约两端验证 |
| 宿主收敛 | ADR-060 的装配、协调、裁决和适配职责分离。绑定只翻译，功能模块保持公开接口 | G5 引用检查不能证明用例只写所属状态，另查跨域可变回执和适配器 I/O。基线已有适配器记录和端口转发，不能按导入名称一刀切。重复业务判断需在成功和恢复路径核对 |
| 执行与权限 | ADR-051#sandbox、ADR-033#permissions 对应执行时判定都在引擎进程内：ext 策略闸判产品策略，Core 判资源级权限，桌面不重复判定，围栏内容由 permissions 决定、platform 渲染，解除沙盒按单次调用授权 | 缺口清单见 [ADR-051 适用说明](../decisions/ADR-051-scheme-b-subprocess-sandbox.md#适用说明2026-12-23原生桌面沿用同一条款)所指的共享架构。原 `5ecc903e40` 缺口已部分推进，见该文 §5 在 `d02bb7848e` 的分项证据。按 EP-01～14 区分已测、待验与既有搁置项，单主引擎内自动化仍按会话隔离 |
| 生命周期 | ADR-059 对应需求激活、复用、取消和回收 | G6 验证唯一 `Production` 装配根与 10 项能力真实适配器接线，G7 验证 24 条状态转换、15 类资源租约、10 条失效轴与 13 项每轮硬零值；[受控输入](../../scripts/native-architecture/baseline)与正式运行证据分开。另验同根进程互斥、慢作业隔离、未消费回执上界和退出 |
| 产品入口与可访问性 | ADR-057、ADR-060、ADR-063 对应七大功能面真实动作派发、中文输入法与读屏语义角色 | G8 逐段核对 `view` → `intent_action` → `application` 执行分支、文本框 `TextInput` 无障碍角色、IME 组合/上屏及 7 个独立入口与 `hc05_full_journey` 非提前返回证明 |
| 上游、SDK 与候选包 | 沿官方接缝复用 Agent，新增 HTTP 入口按 ADR-002，接管按 ADR-048#sovereignty，Rust 清单归属按 ADR-061，模型协议换代按 ADR-037 | [上游守卫](../../scripts/north-star-guard.sh)、[上游集成](upstream-integration.md)；G9 校验固定上游清单、桌面 23 包零 `opencode-ai` 传递闭包、零桌面模型直发与 [T12 回执](../verification/2026-12-24-t12-rust-ai-sdk-engine/README.md)；G10 校验候选包零 Electron/开发路径泄漏、签名发布清单与 SBOM 及按平台诚实举证（见 [T26 评估](../verification/2026-12-22-c6-t24-t25-t26-readiness/README.md)） |
| 决定有效性 | ADR-062、ADR-063 对应唯一来源、部分条款按键和范围适用 | G11 按[实际选取逻辑](../../scripts/native-architecture/g11.ts)核对原生代码、门禁及验证记录。历史封存清单与新记录的归属、适用范围及取代状态决定覆盖范围，不能按单一日期推断。历史资料与工具私有配置无独立授权 |

入口与命令查[原生检查](../../scripts/native-architecture/README.md)。文件数量、目录模板和单个行数变化不能决定是否新增模块或架构决定。

### 模块内聚的复核边界

- [ADR-060#boundaries](../decisions/ADR-060-native-desktop-boundaries.md#模块内聚与最小接口) 适用于现有模块及后续改动。一个用例修改本域，绑定只读业务快照、转换动作。复核时从真实调用追到委托后的写者。G5 只对当前版本已核范围作结论，G6 需分正式、离线、未激活、外部实例与测试装配。额外消费者和无法识别的委托先查生产路径，不能把扫描结果自动视为许可。
- [ADR-059#runtime](../decisions/ADR-059-native-runtime-lifecycle.md#回执失效后的责任) 区分状态写者、回执有效期、租约、授权、重绘。G7 验证失效时原操作结清与资源归还，G8 再验相关窗口的可见结果。误投、重复副作用、契约读写破坏、正式入口挂替身按受影响能力处理。仍需提供能检出偏差的反例和合法降级正例。
- 计划中的查询与检查增强见[原任务实施顺序](https://github.com/impharaon/alpha-work/blob/main/docs/specs/codepuppy-native-upgrade/plan.md#模块内聚与接口标准化)。仅扩大扫描得到的提示不作为新增阻断条件。既有独立规模门沿用原范围。

## 既有包和旧端偏离

以下按列明的包与时期使用，旧端实现不外推到原生客户端。

只记事实:约束一句话,偏离写清位置、偏离了哪条、碰到它的票。不写优先级,排期在 GitHub Issues。

## 约束

- **K1 运行权限档位只有一个权威,且执行判定的那一层读得到它。** 「哪些 agent 是档位载体(全部批准 / 请求审批 / 只读)」只定义一次,做委派与审批判定的引擎能据此区分「用户选的档位」与「助手自带规则」,不在别处另写一份名单。
- **K2 一个概念只有一个权威,其余地方消费它。** 同一段判定或投影只实现一次;别处需要时调用它、读它给出的结果,不另写一份实现,也不手写它的替身。

- 桌面四层路径只由 `user-data-layout.ts` 派生；`credentialLayout.fence` 与 `.tables` 分别持有围栏和读表用途。迁移快照及旧来源的敏感位置只保护、不读表；包级密钥不能作为 MCP 凭据代入。设置与应用状态更新必须保留其他属主的兄弟字段；surface 故障诊断只属于应用状态。固定 W3 应用缓存锚经目录身份判定复用 HOME/受保护配置检查，不能借此扩大用户工作区资格。首启清理只作用于新桌面根与旧共享 base 的本渠道条目，迁移收据、保留来源及其他渠道条目不得删除。

## 已知偏离

| 位置 | 偏离 | 事实 | 碰到它的票 |
| --- | --- | --- | --- |
| `packages/ui-mac/src/renderer/codepuppy-ui/composer-state.ts:217`、`packages/ui-mac/src/renderer/codepuppy-ui/session-timeline/session-timeline-view.tsx:529` | K2 | 旧到新 agent 名(`alpha-` → `codepuppy-`)在渲染进程写了两条正则,各管一处;原先作为权威的 main 端映射表随命名迁移退役(`#1910` 2f)已删除。 | `alpha-code#1643`、`alpha-code#1649` |
| `packages/ui-mac/src/main/codepuppy-builtin-policy.ts`(`CODEPUPPY_INJECTED_AGENTS`)、`packages/ext/host/main/codepuppy-config-injection.ts`(载体的规则表) | K1 | 其余档位载体名单仍只在 ui-mac 主进程一份;引擎(`packages/opencode/src/session/prompt.ts` 的委派判定)只拿得到当前 agent 的规则集,区分不了档位限制与助手自带规则 —— 例如「全部批准」档手选计划助手时,计划助手自带的 `task: {general: "deny"}` 对用户点名 `@general` 同样生效。gate 靠规则落到 `*` 推断全部批准,未声明 `tool-policy-default` 的 agent 都放开(#1638)。`#1662`:OpenCode 2 把 `task` 改名 `subagent`(注入里的 agent 规则改名归 L5),委派判定从 v1 `session/prompt.ts` 移到 2.x 的 `subagent` 工具;Code Puppy 的执行闸在 `packages/ext/src/policy/catalog.ts` 读 `tool-policy-default`,其余档位载体名单仍只在 ui-mac。`#1699`:两个自动化载体及其档位改由 `packages/schema/src/codepuppy-unattended.ts` 唯一持有,`AUTOMATION_DEFAULTS` 与配置注入消费它,ext 的 `policy/unattended.ts` 按 main 在册名单与请求 agent 读取档位。其余载体、`CODEPUPPY_INJECTED_AGENTS` 与 `hub-tools.ts` 的前缀判断保留(方案 §10 O-4),本行偏离未全消除。 | `alpha-code#1573`、`alpha-code#1638`、`alpha-code#1662`、`alpha-code#1699` |
| `packages/opencode/src/tool/code-mode.ts:195-203` | K2 | Code Mode 子调用把 MCP 结果的 `isError` 投影成错误的那段,是 `packages/opencode/src/mcp/catalog.ts:68-74`(`McpCatalog.convertTool` 的 execute)的刻意镜像,同一概念两份;`catalog.ts` 是未接管的上游文件,放不进一份共用实现。`#1662`:两个文件随 v1 引擎一起删除;OpenCode 2 的 Code Mode 子调用走同一个 `Tool.execute`(`run`),Code Puppy 不再有自己的一份投影 —— 这一行在换代合入后可删。 | `alpha-code#1563`、`alpha-code#1662` |
| `packages/ui-mac/src/renderer/extensions/use-extensions.ts:463-484` | K2 | MCP 状态的种类以引擎 `MCP.Status`(SDK `McpStatus` 判别联合)为准,而定制中心对状态词做子串匹配(`connected` / `disabled` 用 `includes`,`needs_auth` / `pending` 判等),不消费引擎给出的状态种类。 | `alpha-code#1563`、`alpha-code#1668` |
| `packages/ui-mac/test-visual/main.tsx:32-70` | K2 | 视觉 harness 手抄了一份两段目录投影(平台段:V3 producer 行 → 模型行;BYOK 段:随包首启引导 × 适配器表 → provider 行)。生产投影在 `packages/ext/host/main/codepuppy-live-allowlist.ts`(`projectPlatformModels`)与 `packages/ext/host/main/codepuppy-models.ts`(`projectByokProviders`),两个模块引了含 `node:fs` 的依赖,浏览器 bundle 引不了。 | `alpha-code#1556` |
| `packages/ui-mac/src/main/ext-mcp-policy.ts:66-72`、`packages/ui-mac/src/main/codepuppy-office-instance.ts:131-142`、`packages/ext/host/shared/office-advisories.ts:194-200`、`packages/ext/src/policy/first-party-mcp.ts:41-46`(`#1662` 随 M2 从 `packages/opencode/src/mcp/codepuppy-first-party-mcp.ts` 搬来,未顺带合并) | K2 | 「Office main 模板 → 本 bundle 的具体命令」这一步(解释器槽、server 槽、workspace 槽的替换)各写了一份:写策略、启动迁移/重锚、安全校验的期望命令各自展开模板;引擎的声明定义判定把清单里模板的 `{codepuppyResources}` 换成清单所在资源根再逐 token 比对,是第四处。 | `alpha-code#1564`、`alpha-code#1565`、`alpha-code#1662` |
| `packages/ui-mac/src/main/ext-mcp-policy.ts:70,91`、`packages/ui-mac/src/main/codepuppy-office-instance.ts:132` | K2 | 随包 `python3` 的位置有两种派生:写策略与就绪事实用 `realpath(resourcesRoot())` 拼 `office-runtime/bin/python3`,启动迁移/重锚由 `realpath(server.py)` 截掉 `/office-mcp/server.py` 后缀再拼。 | `alpha-code#1564` |
| `packages/plugin/package.json:13` | 北极星(只增不改上游文件) | `./alpha-cloud-authority` 这一行 exports 是 alpha 对上游文件的改动,随 `19bdae9ff`(ADR-041)在 `#1247` / ADR-044 把守卫辖区扩到整棵 `packages/` **之前**进来,从未登记进 `UPSTREAM_EXCLUDES`;今天任何一次再改该文件,`scripts/north-star-guard.sh` 都判红(`#1572` 实跑 exit 1,因此分类模块改放 `packages/schema`)。`#1662`:换代后 `packages/plugin/package.json` 取 OpenCode 2 原样,`./*` 通配导出覆盖 `alpha-cloud-authority`,这一行改动不复存在 —— 这一行在换代合入后可删。 | `alpha-code#1572`、`alpha-code#1662` |
| `packages/ui-mac/src/renderer/codepuppy-ui/PermissionDialog.tsx:12` | `providers.ts` 转口规则(alpha 组件经 `codepuppy-ui/providers.ts` 借用 `packages/app`) | 以相对路径直引 `packages/app/src/context/permission-v1-adapter` 取 `isPermissionV1Fingerprint`:经 `@opencode-ai/app` barrel(含 `providers.ts` 转口)会把整个 app 拖进审批卡的测试运行时,vite 解析 `@/index.css` 失败;给 `packages/app` 加窄子路径导出又被 `surface-seam-contract.test.ts` 禁止(新增子路径需 ADR)。 | `alpha-code#1575`、`alpha-code#1668` |
| `packages/ui-mac/src/engine-adapter/contract/session.ts:8` | `providers.ts` 转口规则 | 引擎适配器的约定模块以相对路径直引冻结 app 的 `utils/session.ts` 取 `normalizeSessionInfo`:会话信息的代际转换冻结 app 自己的现用路径也在跑,约定复用它、不另写一份(DESIGN-upgrade-ui-contract §4.3 规则 3)。理由同上一行:经 barrel 会把整个 app 拖进运行时,给冻结 app 加子路径导出被 `surface-seam-contract.test.ts` 禁止。`#1697` 起从 `engine-adapter/frozen-shapes.ts` 挪来,那里原先转出的另外五个冻结函数已改为翻译器自有、不再引用。 | `alpha-code#1668`、`alpha-code#1697` |
| `packages/ui-mac/src/renderer/codepuppy-ui/session-workspace/session-composer-dock.tsx:12` | `providers.ts` 转口规则 | 直接从 `@opencode-ai/app` barrel 引入 `createPermissionChannelSource` / `useServerSDK` / `useServerSync`,不经 `providers.ts`(既有)。 | `alpha-code#1575`、`alpha-code#1668` |
| `packages/ui-mac/src/renderer/sidebar/codepuppy-sidebar.tsx:279`、`packages/ui-mac/src/renderer/codepuppy-ui/codepuppy-composer-model.tsx:465`、`packages/ui-mac/src/main/cloud-ipc.ts:179` | K2 | 钱包充值页地址(网站地址 + `/wallet?tab=recharge`)在三处各拼一遍:侧栏「充值」与模型选择器「余额不足」行在渲染进程用 `endpoints().web` + `CODEPUPPY_PATHS.wallet` 拼,生图卡与回合错误卡「充值」走的 `cloud-open-billing-page` 在主进程用写死的 `/wallet?tab=recharge` 拼。 | `alpha-code#1588` |
| `packages/ui-mac/src/main/index.ts` | 约束一节无对应编号:启动闸门接线的可执行验证缺口 | 当前 bun 1.3.14 无法链接 `index.ts` 的 `node:tls` 导出 `setDefaultCACertificates`;启动闸门接线只能靠源码锚或打包证据,可独立调用模块的行为测试不能证明这条接线。 | `#1632` |
| `packages/ui-mac/src/main/catalog-channels.ts:1009` | 约束一节无对应编号:刷新结果与持久化结果不一致 | coherent set 写缓存时忽略 `writeState` 返回值;刷新可能返回 `source: "remote"`,但目录实际未写入,后续同步重读仍无法判定。 | `#1632` |
| `packages/opencode/src/mcp/index.ts` | 约束一节无对应编号:状态词复用 | MCP 的 `pending` 同时表示首次启动、退避中、重试中三种状态。`#1662`:文件随 v1 删除;OpenCode 2 的 `pending` 只表示握手中(没有退避与重试态,退避本身未在 2.x 上重新握住,见 `docs/architecture/codepuppy-authority-registry.json` 的 `mcp-reconnect-backoff`)。 | `#1653`、`alpha-code#1662` |
| `packages/ext/src/hub-tools.ts`、`packages/ui-mac/src/renderer/extensions/use-extensions.ts:271` | K2 | `HubReasonCode` 的 code → 文案有两张表,分别由 agent 工具与定制中心 UI 维护。 | `#1658` |
| `packages/ui-mac/src/main/db-safety.test.ts`(`const sqlite3 = Bun.which("sqlite3")`)、`packages/ui-mac/src/main/platform/index.ts:49`(`sqliteBinary`) | K2 | DB 安全带的真 sqlite3 用例按 `PATH` 找 sqlite3,生产按 `platform.sqliteBinary()` 用固定绝对路径 `/usr/bin/sqlite3`(防劫持)。PATH 上排在前面的是另一份 sqlite3 时,用例测的不是生产那份二进制 —— 干净关闭的 WAL 库能不能只读打开、关库后留不留 `-wal`/`-shm` 都随构建而变(macOS 自带那份关库后保留它们)。2026-11-09 本机 PATH 上只有 `/usr/bin/sqlite3`,两者一致。 | `#1664` |
| `packages/ext/src/policy/identity.ts:54`(`normalizeToolName`)、`packages/ext/src/policy/gate.ts:36`(`evaluate`) | K2 | 扩展里的工具策略重述了 OpenCode 2 的两条规则:工具名规范化(`packages/core/src/tool/runtime.ts` 的 `normalizedName`)与规则求值(`packages/core/src/permission.ts` 的 `Permission.evaluate`,通配匹配本身直接 import `packages/core/src/util/wildcard.ts`)。引入上游这两个模块会把 core 的服务层整包带进扩展 bundle;两份由 `packages/ext/src/policy/identity.test.ts` 逐例对上游实现钉住,上游一改即红。 | `alpha-code#1662` |
| `packages/ext/src/policy/managed.ts:36,42`、`packages/ext/src/policy/index.ts:43` | K2 | 托管配置的系统目录与 MDM 偏好路径(上游 `packages/core/src/config/discovery.ts` 的 `systemDirectory` / `preferencePaths`)和数据根(上游 `packages/util/src/global-roots.ts`)在扩展里各重述一份:托管上限要自己读托管文档(合并后的 agent 规则里项目的 agent 规则排在托管 deny 之后),插件 Context 不给数据根。上游若挪路径,上限读到不存在的目录只会更严。 | `alpha-code#1662` |
