---
id: ADR-053
title: Code Puppy 数据、会话与配置独立根
summary: 独立桌面与引擎根承接一次只读来源迁移，以最小 L3 隔离配置与 Console；降级保留两边分叉，不双写、不覆盖回灌。
kind: adr
status: accepted
date: 2026-11-30
owners: [owner]
last_reviewed: 2026-11-30
related: [ADR-029, ADR-048, ADR-049, ADR-050, ADR-052]
paths: [".claude/rules/adrs/ADR-053-data-sovereignty-independent-roots.md"]
active_clauses: {"roots":{"scope":"shared","rule":"桌面、会话与引擎数据按渠道隔离。原生新装采用干净根，旧版本迁移步骤不自动延伸。"}}
retired_clauses: {}
---

# Code Puppy 数据、会话与配置独立根

## 依据与局部取代

owner 2026-11-30 原话：**「全部按照你的推荐。」** [DESIGN-data-sovereignty-migration-i45 §10](../../../docs/design/data-sovereignty-migration-i45.md#10-裁决与交接) 已记录批准：取代 ADR-047/R17、允许 `config/discovery.ts` 与 `plugin/internal.ts` 两处最小 L3 接管、接受 §9 凭据引用改写后的降级代价。裁决输入 [@81f1ba64c6](https://github.com/impharaon/alpha-code/blob/81f1ba64c6bc3195b99e4d8bed8126e69da123b0/docs/design/data-sovereignty-migration-i45.md#10-裁决与交接)；方向来源是 impharaon/alpha-work:INT-upstream-upgrade-readiness I-45。用户结果见 [SPEC-data-sovereignty-migration-i45（draft）](../../../docs/specs/data-sovereignty-migration-i45/spec.md)。accepted 登记该裁决，不宣称规格已批或实现完成。

- **仅取代** [ADR-047 后果中原第 289 行](ADR-047-opencode2-engine-generation.md#后果)“库与数据目录仍同路径/本票不搬目录”的结论及依赖它的共享根凭据处置；ADR-047 的引擎代次、其他产品权威与接管授权继续有效。
- 取代[启动配置设计 §4.7/R17、R23、§9/R24](../../../docs/specs/upgrade-bootstrap-config/design.md)中“数据根与会话库不动”、旧 G4 路径/sidecar 写方及直接回共享根的回退结论。G4 的允许导入清单、层序、归一化与托管策略权威继续沿用，差异以 S14 设计 §1、§4.4 为准。

## 决定

1. **桌面、会话/数据与配置根独立。** 桌面 U 使用 `<appData>/com.tide.codepuppy[.beta/.dev]`，复用现有打包身份，不改 bundle 或钥匙串身份；不继续与 `ai.opencode.desktop[.beta/.dev]` 共根。引擎按原始 XDG 基根派生 `codepuppy/<prod|beta|dev>/opencode` 的 data/cache/state；配置根 G 为 `U/state/engine/engine-global`。末段 `opencode` 只是内部文法，不是 standalone 的共享根。`engine-paths.ts` 是引擎派生权威，main 不修改自身 XDG，bootstrap v2、内外 Global、备份/恢复/清空/日志/围栏/插件数据共同消费同一结构。现有显式 DB 覆盖保留，默认迁移不替换它。四层树只由 [ADR-052](ADR-052-plugin-package-v2-and-config-4layer.md)及 S11 设计持有。
2. **一次复制、保留来源，SQLite 用一致快照。** 只有设计 §4.2 规定的 Code Puppy 产品痕迹才触发有限白名单复制；纯 OpenCode 安装不导入。共享历史可能包含双方历史内容，不伪造逐行归属。源只读，SQLite backup 包含 WAL 已提交尾部，立即释放源事务；只在暂存副本校验、命名改写及 checkpoint，校验后原子发布，原始一致快照独立保留。缺 SHM 的残件仅按设计 §5.2 的唯一暂存恢复例外处理，不拿裸拷库代替 backup。目标已有新数据优先，manifest/journal 与最后完成收据支持续做，不重复覆盖；清空先写 `cleared` 防回灌。
3. **独立 OpenCode 凭据不阻断启动。** 不带入或改写旧共享 `auth.json`，停止因它存在拒启；不清空合法 MCP OAuth 历史表。复制后的凭据引用在凭据表和 GC 前改指新 U；旧共享源中的凭据存放点与迁移保留区继续受 C1 保护。新旧源、快照、GC 及引用次序的唯一协议是设计 §4.2–§5。
4. **配置由 main 写、引擎只读；接管精确到必要加载点。** G4 导入层/出厂层、last-good、identity/behavior 均由 main 写；不重新合成第二份用户配置真源。新增 L3 `packages/core/src/config/discovery.ts` 排除 G/旧 standalone 根及其别名、子目录的项目上溯重入；在已有接管的 `packages/core/src/config.ts` 隔离 integrated、跳过宿主 wellknown 订阅与定时刷新。新增 L3 `packages/core/src/plugin/internal.ts` 在内置 generation 构造/激活前，仅于合法 Code Puppy bootstrap 宿主排除 Console（`OpencodePlugin.id`）。**不改 guarded 集合**，策略插件继续受保护，无 bootstrap 的上游宿主原行为保留。桌面 `engine.modelsFetch` 只能为 `false`，平台/BYOK/自定义节点来源不变。
5. **L3 的必要性与升级边界。** 配置/transform 不能改变 discovery 私有上溯判定，也不能移除 guarded Console；构建替换会使源码与产物行为分裂。采用上述最小源码接管，复用既有 FSUtil、Normalize/Info 和宿主判定，不另改 util/global、server/routes、provider/opencode 或上游 desktop。实现同步 north-star/authority registry 与升级反向判据，完整范围见设计 §6；本次文档不修改这些生产登记。秘密输出规则仍归 [ADR-050](ADR-050-secrets-output-capture.md)，不迁入 Core。

## 降级边界（设计 §9）

保留字节与可恢复会话，不承诺旧版自动显示新版全部写入。旧版回到旧根，新版产生的会话、草稿、配置和密文保留在新根；旧版期间的新写入保留在旧根。再升级只读新根，不重导旧快照，不自动合并分叉。回退不得用新 DB/快照覆盖旧共享库、搬回新 WAL/SHM、删除新目录或重置完成收据，禁止双写。

凭据引用改写作用于版本间共用的 `codepuppy-state`，旧版按旧 U 构建凭据表时可能报 MCP/包凭据缺失，需要重填；旧版 GC 可能删除旧 U 中已无引用的密钥版本。**完整密钥字节仍在新 U，再升级后可用**；不做反向改写或双份引用。`package-settings.json` 的 `dataHome` 同样指向新数据根。

回退前关闭 Code Puppy 自己的 sidecar/SQLite 连接；不要求关闭独立 OpenCode，不改它的文件或钥匙串。迁移失败沿既有恢复入口报告，不以空库或回共享根伪装成功。

## 后果

同机两产品与 Code Puppy 各渠道后续独立写入；旧来源和原始快照可恢复。迁移后清空仅作用本产品，不能让已删除数据从旧根复活。本 ADR 接受 §9 的降级代价，不承诺双向兼容；跨平台真 SQLite/打包与围栏证据仍由实现交付。
