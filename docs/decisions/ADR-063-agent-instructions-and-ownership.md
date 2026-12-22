---
id: ADR-063
title: 统一多 Agent 开发入口与按任务取用的工程依据
kind: adr
date: 2026-12-22
status: accepted
owners: [alpha-code]
last_reviewed: 2026-12-22
summary: 共享工程事实纳入 Git，入口只负责定位任务所需的权威契约和验收，不依赖个人工具配置。
related: [ADR-060, ADR-062]
active_clauses: {"entry":{"scope":"shared","rule":"从实际工作树的 AGENTS.md 和目标模块入口定位同一版本的职责、有效条款和验证，按任务去重，工具配置不另立权威。"}}
retired_clauses: {}
---

# 不同工具应当找到相同的工程依据

## 取舍

[U-24](https://github.com/impharaon/alpha-work/blob/main/docs/intents/originals/INT-codepuppy-native-upgrade.chat.md#u-24) 要求跨电脑、跨工具保留一致的架构判断。原有正文与长期目标处在单一工具的启动规则目录，其他工具依赖转述。把决定全部放在协调仓会让独立检出缺少本地验证依据，复制到各工具又会造成版本冲突。

## 决定

1. 协调仓负责组合目标、任务规格和[跨仓导航](https://github.com/impharaon/alpha-work/blob/main/governance/agent-entry.md)。产品目标放在[根目标](../../GOALS.md)，领域职责查[模块地图](../architecture/modules.md)。长期取舍由 `.claude/rules/adrs/` 迁往 `docs/decisions/`。同步修订 ADR-062 第 6 条与文件头约定，取消工具专用 paths 字段，改为按条款查询。按 ADR-062 取用有效条款，附属签署材料不能单独升级为现行决定。
2. [工程约束](../architecture/constraints.md)只把批准的边界对应到验证方法和偏离。可执行契约由生产者维护。新行为先有规格依据，跨功能且长期影响权威的选择才升为 ADR。流程偏好不升为产品限制。
3. 根 AGENTS.md 保存跨工具起步指令，CLAUDE.md 仅导入。局部指令只写相对父级的增量。提交共享入口与机器依据，不提交账号、个人设置或缓存。工具专用适配只调用共享入口。无需机器目录约定或符号链接。
4. 按任务和代码位置读取。跨域查询合并共同条款。分发版本、职责、相关决定、契约和验证入口，冲突时展开原文。静态检查可证明来源和依赖，无法证明某次模型会话理解了指令。成本按实际测量报告。

## 演进

G11 检查入口、效力与重复来源，G5 保护职责。路径变更连同现行链接与检查迁移。只有在新增独立长期取舍时才新增决定。按 ADR-060 演进私有模块，避免用行数、目录形状或固定包数代替职责判断。
