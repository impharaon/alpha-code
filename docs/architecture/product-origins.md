---
id: ARCH-codepuppy-product-origins
title: 产品定位与工程术语沿革
summary: 旧版定位、排除项、技术说明和术语的追溯入口。
kind: architecture
status: active
owners: [alpha-code]
last_reviewed: 2026-12-22
---

# 产品定位与工程术语沿革

以下固定版本保留当时的条件与例外，不能据此恢复旧端技术要求。当前产品范围见[产品目标](../../GOALS.md)，实现边界见[约束](constraints.md)，有效条款见[决策表](../decisions/DECISIONS.md)。

| 原始资料 | 现在查什么 |
|---|---|
| [POSITIONING](https://github.com/impharaon/alpha-code/blob/63a157a4f750411a727beb2fed57554b0456c08e/.claude/rules/POSITIONING.md) | 产品目标的用户画像。竞品对比属于当时背景 |
| [GOALS](https://github.com/impharaon/alpha-code/blob/63a157a4f750411a727beb2fed57554b0456c08e/.claude/rules/GOALS.md) | 产品目标和成功信号。实现方式随产品演进 |
| [NON_GOALS](https://github.com/impharaon/alpha-code/blob/63a157a4f750411a727beb2fed57554b0456c08e/.claude/rules/NON_GOALS.md) | 产品范围与重评条件见根目标，工程禁区查约束与上游守卫 |
| [ARCHITECTURE](https://github.com/impharaon/alpha-code/blob/63a157a4f750411a727beb2fed57554b0456c08e/.claude/rules/ARCHITECTURE.md) | 模块职责与工程约束。旧桌面实现查旧客户端分区 |
| [GLOSSARY](https://github.com/impharaon/alpha-code/blob/63a157a4f750411a727beb2fed57554b0456c08e/.claude/rules/GLOSSARY.md) | 领域术语按契约和模块属主解释。旧称和缩写用于历史检索 |

## 常用术语

- 宿主负责桌面装配。引擎负责 Agent 回合。受管进程是启动与回收的对象。
- 接管登记记录偏离上游的事实，不能独立授予修改权限。
- 领域端口由使用能力的领域定义，适配器实现外部交互。消息投影只反映可观察的会话状态。
- 渠道隔离、配置与凭据按[存储和设置职责](modules.md)解释。云端计量与本地展示的权威分属服务端和产品端。
