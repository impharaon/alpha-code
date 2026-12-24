---
id: ADR-061
title: 上游 Rust 工程与引擎原生模块的隔离
summary: 桌面、官方上游与引擎专用原生模块分开识别。同步依据来源和版本核验，桌面依赖边界与引擎代际另行验证。
kind: adr
status: accepted
date: 2026-12-21
owners: [alpha-code]
last_reviewed: 2026-12-24
related: [ADR-004, ADR-005, ADR-029, ADR-036, ADR-037, ADR-043, ADR-044, ADR-048, ADR-059, ADR-060]
active_clauses: {"rust":{"scope":"native","rule":"分清桌面工程、上游 Rust 来源及引擎专用模块，核对传递依赖与实际加载方。"}}
retired_clauses: {}
---

# 上游 Rust 工程与引擎原生模块的隔离

## 依据和问题

[alpha-work 联合升级原话 U-19、U-20](https://github.com/impharaon/alpha-work/blob/main/docs/intents/originals/INT-codepuppy-native-upgrade.chat.md#u-19) 要求先把能够长期演进的架构定清楚。对照 `4b2b518003` 的 [G4](../../scripts/native-architecture/rules.ts) 与[上游保护脚本](../../scripts/north-star-guard.sh)，前者对 Workspace 外工程同时检查包名与外部根目录，后者对 `packages/` 管辖范围另有判断。只放开一个路径既无法证明来源，也无法保证桌面没有直接链接模型协议库。

## 决定

| 范围 | 如何认定 | 可以消费的能力 |
|---|---|---|
| CodePuppy Desktop | 原仓 `codepuppy-desktop/`、登记的成员与实际 Cargo 依赖图 | 按 [ADR-060](ADR-060-native-desktop-boundaries.md) 消费领域与适配器。桌面不链接 `opencode-ai`。UI 与 Feature 不引入上游网络客户端、状态机或品牌主题 |
| OpenCode 上游 | 固定来源、提交和从该提交生成的 Cargo 清单，逐项区别未修改上游、自有文件和已授权接管 | 原样同步所需源码。`packages/desktop`、`process-daemon`、`ai-rs`、`cli-rs` 是候选版本的核对对象。源码在仓不能证明已接入或可由 UI 使用 |
| CodePuppy 引擎原生模块 | 独立于桌面构建、登记唯一加载方和产物。仅在隔离验证通过且有需要时创建 | 仅供受管引擎在原模型调用点消费官方 Rust AI SDK。不得成为第二个 Agent、第二条模型调用链或常驻 TS 业务宿主 |

OpenCode 保留回合、会话历史、工具执行、通用插件机制和模型协议。CodePuppy 保留产品规则、授权、调度、路由、凭据和受管扩展。服务端 Gateway 的计费、结算与鉴权责任不因本地 SDK 更换而转移。按需连接、必要钩子及释放沿用 [ADR-059](ADR-059-native-runtime-lifecycle.md)。

## 如何演进

1. 按 [ADR-029](ADR-029-upstream-sovereignty-ladder.md) 与 [ADR-048](ADR-048-upstream-updates-never-regress-codepuppy-authority.md) 先复用已有接缝。上游候选版本、Rust 包数量及目录随版本变化。以真实提交重新生成并核对差异，保留 [ADR-043](ADR-043-alpha-owned-files-under-upstream-paths.md) 的自有文件识别和 [ADR-044](ADR-044-north-star-jurisdiction-is-every-upstream-package.md) 的全树保护。来源不明、同名冒充和未登记接管应有可定位的失败。
2. 同步前同时验证上游保护与 G4，分别看源码归属、包名、成员、声明依赖和实际传递闭包。严禁将整个 `packages/` 或任意前缀作为豁免。引擎专用包若落在此处，只按已登记的精确包名、清单相对路径和唯一加载方三者一致识别，核对自有包归属及依赖闭包。桌面成员重名、同名异路径或错误加载方均拒绝，不能借此移出 Workspace。
3. `packages/codepuppy-engine-native/`、Node-API 和具体 ABI 是备选实现。先用隔离探针核对真实挂点、身份、权限、请求钩子、一次出站、流式事件、取消和打包。若官方接口已足够，直接复用。拒绝为了迁就目录约定维护空包或重复桥接。
4. 版本同步、引擎协议换代、模型调用接管和正式分发分别取证。按 [ADR-037](ADR-037-engine-generation-switch-is-its-own-change.md) 保持代际切换的独立决策与行为验证。一次请求只由一条生效路径受理，结果不明时按原 ID 对账。不得因本决定切换生产流量。

## 代价与检验

版本更新多一次来源清点，但可区分新增上游工程和自有越界。让固定提交的真实清单通过，同时注入伪上游包、桌面传递链接引擎专用库、同一输入模型双发的反例。源码归属和编译依赖见 [alpha-work 架构基础验收 HC-03](https://github.com/impharaon/alpha-work/blob/main/docs/specs/codepuppy-native-architecture/spec.md#基础验收)，SDK 实际调用和双平台打包见 [alpha-work 真实接入规格](https://github.com/impharaon/alpha-work/blob/main/docs/specs/codepuppy-native-integration/spec.md)。

## 构建输入与实际加载

消费旧端脚本和资源会使原生包在运行时独立、构建时仍依赖旧端。区分长期生产输入、共用契约和固定历史样本。长期输入由引擎或构建属主维护，新旧端按需消费。保留旧端维护与对照，不为移目录复制两套协议或资产。退役前另证原生构建可脱离旧端源码。

来源可追溯、可构建、进程实际加载、模型协议接管分别核验。候选自带独立 Node，不能用旧端内嵌版本的结果代签。Rust SDK 在官方引擎的单步模型接缝验证，桌面不接管回合。用候选摘要、实际进程及端点观测校验同一条路径，避免把不同构建的证据拼在一起。版本与三路六轴样本由[联合升级设计](https://github.com/impharaon/alpha-work/blob/main/docs/specs/codepuppy-native-upgrade/design.md)维护，主线集成不改变 ADR-037 的独立换代决定。
