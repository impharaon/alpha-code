---
id: ARCH-codepuppy-decision-index
title: 决策日志与当前适用范围
summary: 按生效条款查询产品决策、退役范围及接替依据。
kind: architecture
status: active
owners: [alpha-code]
last_reviewed: 2026-12-22
---

# 决策日志与当前适用范围

以 [ADR-062](ADR-062-decision-lifecycle.md) 为准。进入任务先选范围，`python3 scripts/adr.py --scope native` 只返回原生和共享条款。可重复传入 `--scope`，共享键只返回一次。按需读对应正文，用 [JSON 索引](../decisions/adr-registry.json) 查来源和退役范围。使用 `python3 scripts/adr.py --check` 核对一致性。

## 原生升级时如何选用旧决策

- 桌面职责和[意图继承与行为验收](ADR-060-native-desktop-boundaries.md#意图继承与行为验收)查 ADR-060，生命周期查 ADR-059，Rust 工程与引擎边界查 ADR-061。平台结算、产品权限及上游保护按各自有效条款执行。旧客户端实现细节仅解释旧端，禁止将其用作原生实现前提。
- 按适用条款查原文修订、后继、已批准规格和实际入口。只引用 active_clauses，部分生效时使用带条款键的编号，如 `ADR-019#project`。提案、仅供追溯、废弃、撤回及试验记录均不能作为常规开发约束。取代箭头表示前往下一份记录，继续追到有效依据。
- [引擎换代规格](../specs/opencode-generation-switch/spec.md) 和 ADR-037 分别管既有批准和后续切换纪律。旧 v1 接口不决定现行代次。[交互插件规格](../specs/opencode-js-runtime-plugins/spec.md)及ADR-040#host-code 的签署范围限定受管例外。自动化隔离与磁盘数组封口继续有效。
- 仅改私有实现无需另立决定。改变决策时在原文记录依据、保留条款、替代范围和证据，运行 `python3 scripts/adr.py --write` 同步两份派生视图。分歧只影响相关条款。按 ADR-063 迁移目录，[旧索引及历史注释](https://github.com/impharaon/alpha-code/blob/792a9ed80aadc7d68ee7e54f91c7ed9f7a17028b/.claude/rules/DECISIONS.md)仅供追溯。
- 跨仓归属见 [协调仓决策登记簿](https://github.com/impharaon/alpha-work/blob/main/governance/architecture-decision-registry.md)。010、011、013 已迁至 alpha-platform，勿复用本仓编号。

## 生成的决策表

<!-- G11 begin -->
| 决策 | 状态 | 当前适用条款或查阅提示 | 已退出条款 → 接替依据 |
|---|---|---|---|
| [ADR-001](ADR-001-opencode-submodule.md) | superseded | 仅供追溯 | all → ADR-005 |
| [ADR-002](ADR-002-backend-seams.md) | accepted | shared · `seams` 后端优先采用公开插件、工具、MCP 与进程接缝，例外按上游接管登记核对。 | — |
| [ADR-003](ADR-003-frontend-appinterface.md) | superseded | 仅供追溯 | all → ADR-016 |
| [ADR-004](ADR-004-upgrade-isolation-ci.md) | trial | 早期隔离方案处于试验记录，现行上游保护由 029、043、044、048 和实际守卫确定。 | — |
| [ADR-005](ADR-005-fork-pivot.md) | accepted | shared · `fork` 保持原仓 fork 与上游同步，差异按现行接管和保护规则核对。 | — |
| [ADR-006](ADR-006-runtime-worlds.md) | accepted | legacy · `packaging` 旧桌面的构建工具与随包 Node 运行环境分别验证。 / shared · `ext` 自有引擎扩展须预打包为自包含 ESM，不依赖运行时解析 TypeScript。 | — |
| [ADR-007](ADR-007-brand-transform.md) | partially_superseded | shared · `brand` 产品外观和本地化由自有界面控制，保护上游源码。 | brand-transform → ADR-056 |
| [ADR-008](ADR-008-sidebar.md) | superseded | 仅供追溯 | all → ADR-056 |
| [ADR-009](ADR-009-websearch-default.md) | superseded | 仅供追溯 | all → ADR-046 |
| [ADR-012](ADR-012-ui-mac-channel.md) | accepted | legacy · `channels` 旧端发行渠道、标识和隔离按随包配置核对，不能据此发布新端。 | — |
| [ADR-014](ADR-014-extension-hub.md) | partially_superseded | shared · `hub` 定制中心统一呈现扩展，安装形态和来源准入按现行包规范。 | legacy-bridge → ADR-052 |
| [ADR-015](ADR-015-prompt-optimization-strategy.md) | accepted | shared · `prompts` 保留上游提示底座与能力感知身份叠加，核对实际请求合并结果。 | — |
| [ADR-016](ADR-016-frontend-takeover.md) | superseded | 仅供追溯 | all → ADR-056 |
| [ADR-017](ADR-017-desktop-auth-deeplink.md) | accepted | shared · `callback` 桌面授权回调核对系统注册、PKCE 和请求归属。 | — |
| [ADR-018](ADR-018-req-lifecycle.md) | superseded | 仅供追溯 | all → alpha-work:ADR-001 |
| [ADR-019](ADR-019-alpha-workdir.md) | partially_superseded | shared · `project` 保留项目自有目录、项目范围和用户内容边界。 | global-root → ADR-052 / global-install → ADR-052 / persistence → ADR-052 |
| [ADR-020](ADR-020-frontend-freeze.md) | superseded | 仅供追溯 | all → ADR-034 |
| [ADR-021](ADR-021-cloud-data-boundary.md) | accepted | shared · `data` 显式云派发按项目首次同意，优先 diff，默认保护 denied_paths。序列化超过 1MB 或输入命中密钥须拒发并说明，隐式通道按原告知与退出规则。 | — |
| [ADR-022](ADR-022-automations.md) | accepted | shared · `schedule` 本地调度和任务权限隔离，按当前账号、渠道与自动化场景恢复。 | — |
| [ADR-023](ADR-023-external-ecosystem-adaptation.md) | accepted | shared · `import` 外部生态在安装时转换并保留来源，采用当前包格式。 | — |
| [ADR-024](ADR-024-ecosystem-inheritance-default-deny.md) | accepted | shared · `inheritance` 默认拒绝外部生态继承，用户同意后转换导入，不恢复隐式继承。 | — |
| [ADR-025](ADR-025-user-workspace-alpha-dir.md) | partially_superseded | shared · `workspace` 按修订维护用户可见工作目录，新会话保留未选项目语义，不能用应用数据根代替。 | global-root → ADR-052 |
| [ADR-026](ADR-026-windows-platform-support.md) | accepted | shared · `platforms` 支持 macOS 与 Windows，各自核验系统接缝及产物。 | — |
| [ADR-027](ADR-027-alpha-product-kernel.md) | partially_superseded | shared · `kernel` 保留内核与产品接缝的职责边界及非前端能力。 | app-interface → ADR-056 / freeze-base → ADR-056 / frontend-exports → ADR-056 / frontend-fallback → ADR-056 |
| [ADR-028](ADR-028-extension-registry-v2.md) | partially_superseded | shared · `source` 保留来源校验、严格解码、安装事实派生和项目隔离。 | manifest → ADR-052 / receipt → ADR-052 / layout → ADR-052 / ledger-compat → ADR-052 |
| [ADR-029](ADR-029-upstream-sovereignty-ladder.md) | accepted | shared · `upstream` 先复用上游公开接缝，按主权阶梯核对获准接管范围。 | — |
| [ADR-030](ADR-030-project-scope-generation-recall.md) | accepted | shared · `project-install` 项目范围的受管安装按正文限制执行，保留 MCP 专项例外及遗留清理边界。 | — |
| [ADR-031](ADR-031-hybrid-user-memory.md) | proposed | 混合记忆提案不单独新增约束，按已批准的记忆需求与适用引擎核对。 | — |
| [ADR-032](ADR-032-artifact-timeline-preview-ia.md) | superseded | 仅供追溯 | all → ADR-058 |
| [ADR-033](ADR-033-permission-kernel-takeover.md) | accepted | shared · `permissions` 按已登记的权限接管维护引擎权限语义与验证责任。 | — |
| [ADR-034](ADR-034-frontend-rolling-pin.md) | superseded | 仅供追溯 | all → ADR-056 |
| [ADR-035](ADR-035-websearch-tool-takeover.md) | accepted | shared · `search-errors` 按登记的上游工具接管范围处理搜索失败，核对实际执行副本。 | — |
| [ADR-036](ADR-036-single-engine-generation-for-session-send.md) | partially_superseded | shared · `generation` 同一会话发送链保持单一引擎代次，历史 v1 路径只说明当时版本，生产换代另行决策。 | forced-v1 → SPEC-opencode-generation-switch |
| [ADR-037](ADR-037-engine-generation-switch-is-its-own-change.md) | accepted | shared · `switch` 生产引擎代次切换独立决策、清点能力并验证，不随其他功能切换。 | — |
| [ADR-038](ADR-038-v1-permission-ask-deadline.md) | accepted | v1 · `approval-deadline` 旧引擎 v1 审批期限仅对该代次的请求适用。 / engine · `deadline` 审批等待必须有期限，超时只结束原请求并按失败处理，绝不放行。 | — |
| [ADR-039](ADR-039-model-catalog-v2-hard-cut.md) | accepted | shared · `catalog` 平台模型目录只消费当前一代 ModelCatalogV4，禁止双读。独立的 ByokCatalogV2 按自身契约解析。 | — |
| [ADR-040](ADR-040-extension-package-taxonomy.md) | partially_superseded | shared · `host-code` 保留扩展准入和磁盘插件数组封口，受管交互插件按已批准的托管规格及签署范围核验，自动化保持隔离。 | all-host-code → SPEC-opencode-js-runtime-plugins |
| [ADR-041](ADR-041-tool-identity-ledger.md) | accepted | shared · `tool-id` 维护工具身份与显示快照，权限判定使用规范身份。 | — |
| [ADR-042](ADR-042-oauth-callback-brand.md) | accepted | shared · `oauth-brand` 保留授权回环页品牌与成功、失败反馈，核对当前平台回调实现。 | — |
| [ADR-043](ADR-043-alpha-owned-files-under-upstream-paths.md) | accepted | shared · `owned-files` 以结构化规则识别上游路径中的自有文件。 | — |
| [ADR-044](ADR-044-north-star-jurisdiction-is-every-upstream-package.md) | accepted | shared · `coverage` 保护全部上游包，仅允许明确登记的例外。 | — |
| [ADR-045](ADR-045-memory-injection-seam.md) | accepted | v1 · `memory` v1 记忆注入接缝只适用于该代次，其他代次按对应规格验证。 / engine · `injection` 按授权及启用状态注入有界记忆，保持项目隔离，按实际代次核验注入钩子。 | — |
| [ADR-046](ADR-046-web-tools-two-legs-account-routing.md) | partially_superseded | shared · `search` 账号决定云端能力，本地搜索不受登录态强制关闭。继承默认开放、密钥入口与存放限制及逃生开关。 | cloud-mcp → ADR-055 |
| [ADR-047](ADR-047-opencode2-engine-generation.md) | proposed | 换代提案本身不授权切换，按已批准的换代规格执行。 | frontend-adapter → ADR-056 / shared-root → ADR-053 |
| [ADR-048](ADR-048-upstream-updates-never-regress-codepuppy-authority.md) | partially_superseded | shared · `sovereignty` 上游更新不得交回已接管的能力，保留产品权威、回归防护和接管清点。 | frontend-pin → ADR-056 / frontend-patch → ADR-056 |
| [ADR-049](ADR-049-project-opencode-config-behind-trust.md) | accepted | shared · `project-trust` 仅在信任边界内读取项目配置，按修订排除桌面退役的隐式发现。 | — |
| [ADR-050](ADR-050-secrets-output-capture.md) | accepted | shared · `redact` 在引擎发布输出前遮盖敏感值，验证实际发布链。 | — |
| [ADR-051](ADR-051-scheme-b-subprocess-sandbox.md) | accepted | shared · `sandbox` 按会话步骤约束实际执行单元，解围限单次，使用时复核授权范围、有效性与实际目标，核对各平台边界。 | — |
| [ADR-052](ADR-052-plugin-package-v2-and-config-4layer.md) | accepted | shared · `package` 统一插件包、安装账本和四层配置，各数据根独占写入。 | — |
| [ADR-053](ADR-053-data-sovereignty-independent-roots.md) | accepted | shared · `roots` 桌面、会话与引擎数据按渠道隔离。原生新装采用干净根，旧版本迁移步骤不自动延伸。 | — |
| [ADR-054](ADR-054-mcp-2026-skills-and-tasks-seams.md) | accepted | shared · `mcp` MCP 技能按需读取并核对摘要同意，任务事件及终态可对账。 | — |
| [ADR-055](ADR-055-cloud-native-tools-generation-switch.md) | accepted | shared · `cloud` 第一方云能力与外部 MCP 分工，真实请求由自有受管路径发出。 | — |
| [ADR-056](ADR-056-frontend-sovereignty-and-module-graph.md) | accepted | shared · `frontend` 产品前端与单向模块图归 CodePuppy，保护上游，按当前载体实施。 | — |
| [ADR-057](ADR-057-headless-design-system-and-ratchet-gate.md) | accepted | shared · `ui` 统一设计系统、交互语义和可验证性，旧组件库不限定原生实现。 | — |
| [ADR-058](ADR-058-native-view-coordinator-and-rich-blocks.md) | accepted | shared · `preview` 预览来源唯一，协调时间线富块和产物操作。 | — |
| [ADR-059](ADR-059-native-runtime-lifecycle.md) | accepted | native · `runtime` 最小启动、按需激活、连接复用、回收、统一监督与退出排空。 | — |
| [ADR-060](ADR-060-native-desktop-boundaries.md) | accepted | native · `boundaries` 唯一装配根，业务域独写，端口向内，状态按生命周期隔离，正式入口可验证。 | — |
| [ADR-061](ADR-061-rust-workspace-ownership.md) | accepted | native · `rust` 分清桌面工程、上游 Rust 来源及引擎专用模块，核对传递依赖与实际加载方。 | — |
| [ADR-062](ADR-062-decision-lifecycle.md) | accepted | shared · `governance` 按有效条款和作用域引用决策，历史用于追溯，按同一原文生成索引并检查。 | — |
| [ADR-063](ADR-063-agent-instructions-and-ownership.md) | accepted | shared · `entry` 从实际工作树的 AGENTS.md 和目标模块入口定位同一版本的职责、有效条款和验证，按任务去重，工具配置不另立权威。 | — |
<!-- G11 end -->
