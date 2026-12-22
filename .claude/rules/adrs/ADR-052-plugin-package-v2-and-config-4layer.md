---
id: ADR-052
title: 单一插件包格式、包账本与四层配置布局
summary: PluginPackageV2 与主进程单一 SQLite 账本统一插件事实，四层布局归每渠道桌面根，按 1A 保留四项并退役旧扩展存储。
kind: adr
status: accepted
date: 2026-11-30
owners: [owner]
last_reviewed: 2026-11-30
related: [ADR-040, ADR-044, ADR-047, ADR-048, ADR-050, ADR-053]
paths: [".claude/rules/adrs/ADR-052-plugin-package-v2-and-config-4layer.md"]
active_clauses: {"package":{"scope":"shared","rule":"统一插件包、安装账本和四层配置，各数据根独占写入。"}}
retired_clauses: {}
---

# 单一插件包格式、包账本与四层配置布局

## 依据与取代范围

owner 2026-11-30 原话：**「全部按照你的推荐。」** [DESIGN-plugin-package-v2-and-config-4layer §10 R1/R2](../../../docs/specs/plugin-package-v2-and-config-4layer/design.md#10-裁决与审查结论) 已记录：R1 选 **1A**，R2 授权新 ADR 取代旧根与旧落盘模型。裁决输入 [@81f1ba64c6](https://github.com/impharaon/alpha-code/blob/81f1ba64c6bc3195b99e4d8bed8126e69da123b0/docs/specs/plugin-package-v2-and-config-4layer/design.md#10-裁决与审查结论)；用户结果见 [SPEC-plugin-package-v2-and-config-4layer（draft）](../../../docs/specs/plugin-package-v2-and-config-4layer/spec.md)。本 ADR 的 accepted 只登记已作出的决定，不代表规格已批或生产已实现。

- 取代 [ADR-019](ADR-019-alpha-workdir.md) 的全局根、全局安装物及其旧桥接/配置落盘条款，特别是 #428 的 `<appData>/…-state/env/<environment>`；不改其项目自有目录精神或接管用户内容的边界。
- 取代 [ADR-028](ADR-028-extension-registry-v2.md) 的旧清单/receipt 格式及 §4/§5 落盘、§6/§7 依赖旧账本的事务/兼容安排。main 派生安装事实、严格解码、来源可信语义和项目作用域隔离继续有效，按本决定的新模型执行。

## 决定

1. **唯一规范插件包为 V2。** `PluginPackageV2` 的标识是 `schema: "codepuppy.plugin-package.v2"`；现有 PluginPackage 文法连同转换/解码迁入纯 TS `@codepuppy/kernel`，只做设计 §4.2 冻结的增量。目录、随包和现有生态适配器都产出它，诊断不静默丢弃。内核是共同校验权威，桌面、Ext 与 alpha-web 不另维护一份清单模型。alpha-web 发布一份按现有信任链签名的 V2 目录并消费同一校验器；签名与防回滚规则沿用，不把本 ADR 扩成运行时 JS 装载授权。
2. **唯一包账本为主进程独占的 `U/state/packages.db`（SQLite WAL）。** 包、条目、作用域、选项、密钥引用、授权及启停状态统一记录；已装内容放 `U/state/packages/<content-digest>/` 的只读目录。安装、更新、启停、卸载走同一事务及恢复协议，不再维护 `installs.json` 多格式、独立 MCP/授权账本、自研文件 WAL 或 CAS GC 进程。生成给引擎/项目的文件是投影，不是第二真源。完整字段、队列与提交后顺序只由设计 §4.3、§4.5、§5 定义。
3. **四层统一落在每渠道桌面根 U。** L1 `settings.json`＝用户偏好；L2 `config.jsonc`＝用户能力配置，全局与项目同一 V2 Schema；L3 `credentials/`＝凭据；L4 `state/`＝不可当缓存删除的应用状态，`cache/` 与 `runtimes/`＝可重建缓存/运行环境。路径表唯一正文是设计 §4.1，`user-data-layout.ts` 是实现路径权威。应用核心文件原子写入、文件 `0600`；凭据目录 `0700`，沿 Windows 本用户权限语义。凭据与普通配置分离，登录只持久化 safeStorage 密文，停用明文 `plain` 登录凭据；加密后端不可用时登录仅在本次运行内存保存。
4. **首次切换执行 1A，不迁旧扩展账本、不双读。** 对可解密的加密 `codepuppy-auth.json`（仅 `{ v: 1, enc }`）、加密 `codepuppy-byok-keys.json`、`codepuppy.env` 与 `codepuppy-db-backups/` 一次改名到 `credentials/auth.json`、`credentials/byok-keys.json`、`credentials/codepuppy.env`、`state/backups/`，不改变加密格式/身份。21 套旧扩展存储清空并退出所有读方，旧扩展需重装；不把保留登录/BYOK 说成保留扩展专属配置或密钥。清理只处理本渠道获准退役的扩展条目，其他未升级渠道不丢数据，细则见设计 §5、R21。
5. **与 S14 分工。** [ADR-053](ADR-053-data-sovereignty-independent-roots.md) 决定 U 的独立身份、引擎根与旧来源保留。S14 先复制到新 U，本决定转换/清理其中副本；不删除旧共享桌面根、旧共享会话库或原始一致快照。`state/engine/` 由 main 写、sidecar 读；引擎可写运行数据不放入宿主拒写的 `state/`。凭据输出遮盖仍由 [ADR-050](ADR-050-secrets-output-capture.md) 持有，本 ADR 不新增遮盖或 Core 秘密名单。

## 后果与边界

- 扩展状态只有一个提交点，重启能恢复完整旧/新状态；无法读取包账本时如实报错，不静默重建成“从未安装”。
- 正常加密凭据可继续登录和 BYOK；旧明文、不可解密的历史密文不保证延续。用户重装旧扩展，不提供旧账本兼容窗口。
- 旧版不读新四层路径，降级可能需重新登录/填密钥；新目录保留。会话迁移与两边分叉的完整降级语义以 ADR-053 及 S14 设计 §9 为准，不进行反向改名或双写。
- 本次只登记决定；生产接线、跨仓消费者切换及行为证据仍由对应实现提交。
