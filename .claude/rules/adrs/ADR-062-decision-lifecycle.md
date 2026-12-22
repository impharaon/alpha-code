---
id: ADR-062
title: 架构决策的生命周期、适用范围与 Agent 引用
kind: adr
date: 2026-12-22
status: accepted
owners: [alpha-code]
last_reviewed: 2026-12-22
summary: 从决策原文派生可执行条款和取代关系，按当前工程选择约束，历史只用于追溯。
related: [ADR-059, ADR-060, ADR-061]
paths: [".claude/rules/adrs/ADR-062-decision-lifecycle.md"]
active_clauses: {"governance":{"scope":"shared","rule":"按有效条款和作用域引用决策，历史用于追溯，按同一原文生成索引并检查。"}}
retired_clauses: {}
---

# 先确定哪些条款仍适用

## 依据

[原生架构收敛 U-23](https://github.com/impharaon/alpha-work/blob/main/docs/intents/originals/INT-codepuppy-native-upgrade.chat.md#u-23) 要求全量治理旧决定。以往只读状态会重新要求旧界面挂载，也可能误删项目隔离。决策原文保留在原路径。每次变更先查 [DECISIONS](../DECISIONS.md) 和实际消费端。跨仓按仓库限定编号。

## 决定

1. ADR 文件头是本仓效力的唯一维护点。每条有效规则用稳定键、适用范围和摘要标识，正文提供依据、细节与例外。原文中的旧状态、提案、历史实现及 related 链接仅供核对。[接管登记册](../../../docs/architecture/codepuppy-authority-registry.json)的 adr 字段保留来源，不能单独授权。接管权威查 ADR-048#sovereignty、[已批准换代规格](../../../docs/specs/opencode-generation-switch/spec.md)和各项守卫。新结论需要授权依据，日期、标题和实现现状都不能单独推翻决定。
2. accepted 仅在对应范围生效。partially_superseded 只能按仍有效的条款引用。superseded、deprecated、withdrawn 分别表示被替代、废弃、撤回，均仅供追溯。proposed 无约束力，trial 只在明确授权的试验内使用，二者都不进入常规开发视图。
3. 用 active_clauses 列出有效条款。retired_clauses 按失效条款指向接替决定，整篇退出可用 all。部分退出必须分开写保留内容和退出范围。禁止循环、未知目标和以提案代替正式裁决。后继文件明确继承的行为在后继条款中引用。废弃或撤回没有接替者时写明原因。
4. shared 为跨载体原则。native、legacy、engine、v1、delivery 分别描述原生桌面、旧客户端、引擎、仅 v1 的接口和交付工具。每次查询取指定范围与 shared 的并集。工作跨域时分别取证。跨引擎任务再查 `--scope engine`。旧端组件、协议代次与存量迁移不能自动成为新端前置条件。已批准的产品能力、授权、数据隔离和上游保护继续执行。采用决定与证明已实现分开记录。
5. 先从有效索引获取最小上下文。对外引用部分有效决定须使用 ADR 编号加井号和有效键。历史对照放在决策原文或明确的历史说明中，禁止用作任务、评审和验收门槛。索引缺失或漂移时先核对原文和后继，分歧只影响对应条款。私有实现演进沿用设计与测试，改变权威边界才修订相应决定。
6. 目录中的单篇原文通过 paths 限定为按需查阅，默认入口提供有效摘要。其他 Agent 也按同一索引取用。明确适用范围、替代内容、保留内容和验证方式，在同一变更重建索引。新增决定不得占用已有编号或外仓保留号。

## 可核验的记录格式

所有文件头都用单行字段，owners 兼容单层缩进列表。paths 只列原文自己的路径。有效和退出条款都用单行 JSON 对象，同一键不能同时出现。格式见[索引 Schema](../../../docs/decisions/adr-registry.schema.json)。

| 状态 | 有效条款 | 退出条款 | 其他要求 |
|---|---|---|---|
| accepted | 有 | 空 | 按范围识别 |
| partially_superseded | 有 | 有 | 逐条列出，不能写 all |
| superseded | 空 | 有 | 逐级跟踪接替依据 |
| deprecated、withdrawn | 空 | 可选 | review_note 写明原因 |
| proposed、trial | 空 | 可选 | review_note 写明提案或试验边界，允许记载已被后继处理的部分 |

本仓替代链不得成环，各分支必须通向仍有有效条款的决定、仓内同名且 approved 的 SPEC，或受控外仓记录。跨仓离线仅接受已核对的外部依据。018 的后继为 alpha-work:ADR-001，跨仓所有权见 alpha-work:ADR-003。010、011、013 归 alpha-platform，仅保留迁出映射，不能作为本仓约束。变更外仓决定时另核原仓效力。交互插件例外见[签署记录](../../../docs/decisions/ADR-040-host-code-amendment.md#签署条件与签署记录)。跨界工作同时查询 engine 和 native，例行原生查询不继承 v1 专用实现。

## 检查和边界

在仓库根运行 `python3 scripts/adr.py --scope native`。用 `python3 scripts/adr.py --scope native --require ADR-019#project` 验证单条引用。运行 `python3 scripts/adr.py --write` 从原文重建 [机器索引](../../../docs/decisions/adr-registry.json) 和决策表。运行 `python3 scripts/adr.py --check` 核对原文、派生结果、两个根入口、常驻规则、设计导航、替换和贡献指南及 CI 手册。G11 同时运行 `python3 scripts/test-adr.py` 验证正反例。结构化校验能拒绝失效引用，不能判断所有无编号散文的语义。评审仍需追溯修订依据和实际入口。
