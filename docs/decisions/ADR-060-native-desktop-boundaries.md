---
id: ADR-060
title: 原生桌面模块边界、决定权与演进
summary: 原生桌面按职责和生命周期组织，先验证可复用的模块边界，再让产品功能接入。保留单一装配根和每项业务的唯一决定方。
kind: adr
status: accepted
date: 2026-12-21
owners: [alpha-code]
last_reviewed: 2026-12-22
related: [ADR-041, ADR-052, ADR-053, ADR-055, ADR-056, ADR-057, ADR-058, ADR-059, ADR-061]
active_clauses: {"boundaries":{"scope":"native","rule":"唯一装配根，业务域独写，端口向内，状态按生命周期隔离，正式入口可验证。"}}
retired_clauses: {}
---

# 原生桌面模块边界、决定权与演进

## 依据与适用范围

依据 [alpha-work 联合升级原话 U-19、U-20](https://github.com/impharaon/alpha-work/blob/main/docs/intents/originals/INT-codepuppy-native-upgrade.chat.md#u-19)。适用于本仓 `codepuppy-desktop/` 的新增工作和逐步收敛。长期原则从此处读取，验收范围见 [alpha-work 架构基础规格](https://github.com/impharaon/alpha-work/blob/main/docs/specs/codepuppy-native-architecture/spec.md)。仅确立设计边界，不宣称正式接线完成，也不授权代际切换。

现有 [Workspace](../../codepuppy-desktop/Cargo.toml) 已隔离包级依赖。[窗口宿主](../../codepuppy-desktop/apps/desktop/src/shell.rs) 中的开发批次却同时承载多个领域。把文件拆小仍可能保留同一组写入者和阻塞链。新的判断依据是改一个用户动作时，业务由谁决定，外部效果由谁执行，失败由谁收回。

## 决定

1. **原仓、六层、单一装配根。** 当前基线为 1 个应用、7 个 feature、1 个 UI、10 个业务域、3 个适配器及 1 个零 I/O 契约包。先确定模块职责、允许的依赖、生命周期与验证路径，再扩展产品。应用负责启动、装配、用例协调、运行时、窗口、导航、命令、Rune 框架与功能绑定。生产结构按职责命名。开发批次仅用于计划、取证与历史测试。
2. **每项事实一个写入者。** Domain 定义输入、状态转换、错误、恢复与所需端口。业务域不相互依赖，跨域用例由应用传递类型化值。Feature 只依赖 UI 和共享契约，接收只读投影、发出动作。绑定负责映射。页面、绑定和运行时不重复判断模型可用性、授权、审批、安装准入或计费。
3. **共享边界小且可检查。** 领域以 Snapshot、Command、DomainError、Ports 为核心接口类别。公开服务、细粒度端口、载荷、Effect 与 Receipt 按消费者和用途显式登记。页面提供统一的 ViewProps、FeatureAction、view 入口。仅跨边界值、必要纯转换和通用基础端口进入 contracts。内部状态、业务算法和 I/O 保留在各自模块。允许内部合并文件、提取子模块及生成代码，无须创建空目录。
4. **适配器向内实现端口。** engine 独占 OpenCode 客户端、协议、连接与进程协调。platform 提供系统、凭据保护、网关和外部通信。storage 负责持久化介质与事务。允许 engine 单向复用 platform、storage。两者之间没有相互依赖。账号和云业务分别定义需要的 Gateway 能力。结算仍由平台服务决定。
5. **状态随作用域变化。** 应用、账号、服务器、窗口、工作区、会话分别拥有生命周期。窗口可以持有局部可变视图状态。领域独写业务事实，运行时按 [ADR-059](ADR-059-native-runtime-lifecycle.md) 监督任务、处理取消并分发回执。执行次序按资源和业务键确定。占用 UI 线程等待队列或回退同步执行违反此边界。
6. **正式入口可证明。** 对声明支持的能力，从同一生产装配入口验证触发、适配器、效果、回执和界面结果。允许离线、正常降级及尚未激活。真实请求在条件具备时仍无法取得实现，或测试替身冒充正式实现，均不能通过。按 [ADR-061](ADR-061-rust-workspace-ownership.md) 隔离桌面和引擎原生模块。
7. **开发入口从事实派生。** 模块索引、依赖、端口消费者和测试范围从契约登记、代码和 Cargo 图派生。按能力查询最小上下文。索引可再生，不能替代源定义或消除实际调用方的验证责任。

## 继承与变化

- [ADR-056](ADR-056-frontend-sovereignty-and-module-graph.md) 的产品前端主权、单向依赖和窗口等状态边界继续有效。Rust 端增加应用与账号作用域，六种作用域与现有四种租约所有者分别建模。[ADR-057](ADR-057-headless-design-system-and-ratchet-gate.md) 的统一交互与可验证性、[ADR-058](ADR-058-native-view-coordinator-and-rich-blocks.md) 的预览唯一来源及消息能力继续保留。旧端 SolidJS、Electron、IPC、CSS 及组件路径只在原载体中解释。
- 继承 [ADR-052](ADR-052-plugin-package-v2-and-config-4layer.md) 与 [ADR-053](ADR-053-data-sovereignty-independent-roots.md) 的数据隔离和独占写入。原生端按 U-15 从纯净渠道根启动，既有版本的一次迁移步骤不自动延伸到原生首启。项目目录不得取应用数据根作为默认值。保留 [ADR-055](ADR-055-cloud-native-tools-generation-switch.md) 的第一方云请求和外部 MCP 分工。
- 23 包是可审查的当前结构。新增能力先尝试现有业务域或适配器内部扩展。新增包时给出独立职责、依赖图、预期消费者、生命周期、替代方案及正反例，同步更新同源登记和对应门禁。只改私有文件组织时无需新 ADR。
- 旧条款与新需求冲突时先定位生效范围和接替依据。已有明确替代的部分按新依据执行。影响唯一决定权、用户能力或引擎代际时按对应决策流程局部修订，保留原文及未变条款。可独立验证的其他工作继续推进。不得以旧目录名、文件行数或固定包数单独否决有依据的演进。

## 代价与验证

端口与回执增加少量显式类型，换来跨功能独立开发和确定性复现。先以模型、设置和一次发送验证边界。更换底层传输时不改界面和领域规则，撤权与旧回执不能改变新状态。若必须向页面暴露数据库、网络或凭据，回到端口与装配边界修正，再扩大功能范围。

## 长期演进与复核（U-24）

本决定的 boundaries 条款同样约束拆分后的宿主。application 按用例协调领域端口，组合完成后不持有第二份可写领域状态，不直连外部服务。新增裁决回到业务属主。窗口、运行时、装配与绑定分别负责交互、资源监督、依赖和转换。按同一用户动作检查成功、取消与恢复是否由同一业务规则决定。

功能模块以公开入口、状态归属和依赖方向验收，内部文件可合并或拆分。多类无关变更反复触及同一协调器、跨域策略重复、阻塞或回收缺口才触发复核。文件行数和目录样式只作线索。以[约束与验证](../architecture/constraints.md)和实际依赖为准，既有规模门仍按其原适用范围执行。
