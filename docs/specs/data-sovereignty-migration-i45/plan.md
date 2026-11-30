---
id: PLAN-data-sovereignty-migration-i45
title: 数据与会话主权迁移实施计划
summary: S14 A–D 的文件边界、原子接线顺序及身份、恢复、WAL、凭据、配置隔离和清空的正反证据。
kind: plan
status: active
spec: SPEC-data-sovereignty-migration-i45
design: DESIGN-data-sovereignty-migration-i45
owners: [owner]
last_reviewed: 2026-11-30
---

# PLAN-data-sovereignty-migration-i45｜数据与会话主权迁移实施计划

依据提交为 `4fc451e87431819e87237d80bf4830de80944c0e`：[规格 v1](spec.md)、[设计 v3](../../design/data-sovereignty-migration-i45.md)、[ADR-053](../../../.claude/rules/adrs/ADR-053-data-sovereignty-independent-roots.md)。本文件只承接这些决定的实施与证明，不修改冻结输入。G4 未被 S14 取代的导入、归一化、引用及层序规则消费[原设计 §4.7](../upgrade-bootstrap-config/design.md#47-code-puppy-自有的引擎全局配置目录g4)。

本次为单实施者负责 A–D 的高风险持久数据变更，按 `delivery-spec §1` 使用独立计划。编排器核对本计划后，同一实施会话按恢复 brief 的 `Phase:` 填各节“核对”，再实施。工作范围始终是指定 worktree 与 `feat/wave2-s14-sovereignty`；不派发子代理，不 push、开 PR、合并或操作真实用户数据。

提交次序为 A 准备 → A/B 完整切根接线 → C → D。A 可先提交尚未进入生产调用链的迁移实现和共享类型；`APP_IDS`、bootstrap v2 的正式切换与全部 B 消费方在同一个接线提交激活，避免新根提前暴露给旧 Global/围栏/安全带。C、D 完成前不将本分支当作可发布版本。此处是提交编排，数据、配置及完成收据契约仍逐字以设计为准。

## A：桌面复制、启动分段与凭据引用

- 依据：规格 v1 AC-01–AC-06；设计 v3 §4.1–4.2、§5.1、§8 V1/V2/V5/V7/V8，固定提交同上。
- 核对：`85cac2555f` · 编排器（本会话 2026-11-30 恢复 brief）· `Phase: IMPLEMENT`，A/B/C/D 全部 PASSED；依据 spec v1、design v3、ADR-053。

### 改动

| 文件 | 改什么 |
| --- | --- |
| `packages/ui-mac/src/main/sovereignty-migration.ts`（新增） | 三片共用的严格 marker 读写、有限复制与 manifest 恢复；只服务本设计，复用 `ext-atomic-fs.ts`，不建立通用迁移框架。 |
| `packages/ui-mac/src/main/user-data-migration.ts`（新增） | 来源资格、精确白名单、1a journal、1b 引用改写；消费 layout、历史名表和凭据存放点清单。 |
| `packages/ui-mac/src/main/user-data-layout.ts`、`naming-migration-map.ts` | 复用并补齐本票所需路径常量；不复制历史名称映射。 |
| `packages/ui-mac/src/main/index.ts`、`migrate.ts` | 在 A/B 接线提交切换 `APP_IDS`、保留有限用途的 `LEGACY_APP_IDS`、隔离 sessionData；接入设计 §4.2.3 段界，删除 Tauri 导入模块及调用。 |
| `packages/ui-mac/src/main/naming-migration-db.ts` | 同步 DB 命名步只收显式目标 database；暂存改写复用本模块已有 SQL，不在旧来源库运行。 |
| `packages/ui-mac/src/main/codepuppy-secret-files.ts`、`process-fence-plan.ts` | 同一 `credentialStores()` 清单加入迁移树与存在的 L 六项，L 项不进凭据表；其余引用和 C1 消费同一清单。 |
| `packages/ui-mac/src/main/data-clear.ts`、`data-clear-boot.ts` | data 级删除前持久写三片 `cleared`；排除 marker 本身，删除本次暂存；有效引擎根由 B 输入，不再标作共享。 |
| `packages/util/src/codepuppy-bootstrap.ts`、`packages/ui-mac/src/main/codepuppy-bootstrap-build.ts` | 共享 `EngineStoragePaths` 类型与 bootstrap v2 严格校验；正式版本切换、构建器和所有 bundle/夹具在 A/B 接线提交同时更新。`modelsFetch` 字面量约束也在此一次落地，D 消费。 |
| 同模块新测试；现有 `brand-guard`、`keychain-boot-order`、`naming-migration-db`、`codepuppy-secret-files`、`codepuppy-mcp-secrets`、`data-clear`、bootstrap 测试 | 替换旧行为断言，表驱动验证资格、恢复和引用；不增加票号命名文件。 |
| `packages/ui-mac/src/renderer/codepuppy-ui/settings-surface-ratchet.test.ts` | 删除对退役 Tauri 路径的旧约束，保留设置 owner 保护，并验证该第二导入入口已退出生产。 |

### 顺序

1. 建立迁移模块与共用类型。测试先覆盖来源缺席/纯 OpenCode/有资格、现名与历史名冲突、越界链接、稳定复制失败、manifest 内已发布条目的续做。先验证失败臂，再提交实现；新增文件有同模块测试。
2. 同步完成 1b 的全局 token 改写与现有配置锁接入；从实际 MCP truth writer、插件 settings writer 产生引用夹具，记录生成入口。测试嵌入 Bearer、多 token、不命中字符串、词法/canonical L、历史名与词法 U。
3. 待 B 消费方齐备，在 A/B 接线提交落下身份、三片 marker、boot 同步段、bootstrap v2、旧导入退役与 clear。源码顺序锚做变异反向臂；真实入口证据另外执行，锚不冒充运行证据。

### 风险

首启已有 `logs/` 等条目、1a 后崩溃、L 的未完成改名 journal、引用改写中断与清空删除中断，均可能造成漏迁或回灌。按设计的恢复表逐边界注入故障；不通过覆写目标、undo 来源或在读者/GC 增设路径映射补救。凭据夹具使用测试 writer 的值，不读取本机凭据或钥匙串秘密。

### 证明

| AC / 设计判据 | 测试/证据 | 层与运行时机 | 缺少行为为什么会失败 |
| --- | --- | --- | --- |
| AC-01、AC-04 / V1 | `user-data-migration.test.ts`、`brand-guard.test.ts`：三渠道、平台路径输入；纯上游含未知 dat、浏览器 profile；有资格来源只复制白名单，来源摘要不变 | integration，受影响 PR 与 nightly；每步末相关文件一次 | 旧 ID、整树/通配 dat 导入、恢复 `migrate()` 任一项会串入来源 sentinel。 |
| AC-03 / V2 | 同模块测试：暂存前/发布中/1a 发布后/1b 中/marker 前后逐边界重启；目标后写值与冲突副本；源 running journal 只归档 | integration，受影响 PR 与 nightly | 提前 marker、重判 existing-target、遗漏日志忽略项或复制 running journal，分别使引用留 L、跳过首迁、覆盖目标或触及旧 undo。 |
| AC-02、AC-04 / V5 | 同模块引用例 + `codepuppy-mcp-secrets.test.ts`、`codepuppy-secret-files.test.ts`：通过真实凭据表解析，再将版本文件调为 GC 合格年龄执行真实 GC | integration，受影响 PR 与 nightly；不用 sleep 等十分钟 | 只认整段 token、只认 canonical、缺历史名、realpath(U) 或漏引用时解析失败或新版本被 GC 删除。 |
| AC-03 / V2 | `keychain-boot-order.test.ts`：1a、1b、异步 DB 与首 fork 的位置；搬移调用的变异副本 | integration（源码锚），受影响 PR 与 nightly | 违反设计 §4.2.3 任一段界必须报违例；仅该证据不宣称真实启动成功。 |
| AC-05 / V8 | `data-clear.test.ts` + 同模块恢复测试：第一次 remove 前检查三个 cleared；删除中断后启动迁移；L/旧 DB sentinel | integration，受影响 PR 与 nightly | 删除后才写、删除 marker、旧 shared 路径仍在清单或重新读来源都会失败。 |
| AC-06 / V7 | 同模块恢复测试：迁移后目标/来源各自写入，再次执行新读方；对比源、新目标、原始备份 | integration，受影响 PR 与 nightly；完整桌面切换作一次性验收 | 删除 marker、重新导入或反向覆盖会改变任一侧独有数据。 |

### 偏离记录

2026-11-30 最终接线：本次恢复已完成 APP_IDS/LEGACY_APP_IDS、旧 Tauri 迁移退役、同步 1a/1b、v2 bootstrap 与 C1 接线。`data-clear` 只消费已发布的 EngineStoragePaths，先写三个 cleared 收据；按 brief 的旧根不触碰要求，退役 `.opencode` 桥链删除与旧源悬空引用清理，原行为断言同片更新为来源保留。生产入口错误沿已有启动错误框报告片段与目标路径，onboarding 验证不弹框。

`c14a751df9` 只提交尚未进入生产调用链的 A 准备模块与模块图指针：严格收据、稳定白名单复制、1a/1b 与凭据引用改写。`user-data-migration.test.ts` 7 pass；三个临时变异（去掉嵌入 token 改写、去掉 logs 忽略、破坏 1a-published 恢复）分别 exit 1，恢复后绿色。此证据只覆盖模块行为；APP_IDS、boot、C1、clear 和 bootstrap 的生产切换仍随 B 原子接线，不宣称 A 已验收。

## B：引擎根、SQLite 快照与安全边界共同切换

- 依据：规格 v1 AC-01–AC-06；设计 v3 §4.3、§5.2、§6、§8 V3/V4/V5/V7/V8。
- 核对：`85cac2555f` · 编排器（本会话 2026-11-30 恢复 brief）· `Phase: IMPLEMENT`，A/B/C/D 全部 PASSED；依据 spec v1、design v3、ADR-053。

### 改动

| 文件 | 改什么 |
| --- | --- |
| `packages/ui-mac/src/main/engine-paths.ts` | 唯一派生 EngineStoragePaths，继续复用 `resolveDbPath`；区分有效配置根与 standalone 来源。 |
| `packages/ui-mac/src/main/engine-data-migration.ts`（新增） | Electron `node:sqlite` backup、源事务释放、残件暂存恢复、校验/命名/checkpoint、持久目录复制和发布；消费 A marker/manifest。 |
| `packages/ui-mac/src/main/server.ts`、`shell-env.ts`、`sidecar.ts` | 原始根与探针投影分开；trustedRoots 恢复 main，给每代 sidecar 投影；结构化传递给围栏、探针、插件 DATA 和启动文档。 |
| `packages/ui-mac/engine/engine-embed.ts`、`src/main/env.d.ts`（如声明受影响） | 外层 Global 的完整替换；侧进程 import 前投影保证内层 Global/Flock/ext 一致。只同步受影响的虚拟模块声明。 |
| `packages/ui-mac/src/main/db-safety-boot.ts`、`db-safety.ts`、`naming-migration-db.ts` | 预检、菜单备份/恢复和命名步消费有效目标；保留显式 DB 及现有 Windows 安全带边界。 |
| `packages/ui-mac/src/main/logging.ts`、`engine-legacy-credentials.ts` | 日志仅轮转 D/log；凭据检查只看 D，旧 standalone auth 不读取/导入/拒 fork。 |
| `packages/ui-mac/src/main/process-fence-profile.ts`、`process-fence-plan.ts`、`scripts/process-fence-write-sites.tsv` | W3/W4/W5/state、CF-8/CF-11 与 C1 同次切换；准备迁移树父目录后再规划 C1。 |
| `packages/ui-mac/src/main/index.ts`、`data-clear.ts`、`data-clear-boot.ts`、`plugin-package-data.ts` | 四处旧 engineDataDir 消费退役；boot/respawn 的悬挂清扫、mcp-auth sweep、清空和 DATA 发布接入结构。 |
| 现有 `engine-server-options`、`server`、`shell-env`、`db-safety`、`process-fence-*`、`engine-legacy-credentials`、`sidecar-engine-host` 测试及对应 cases | 钉住生产调用参数、两次 respawn、真正可写/拒读边界；更新固定条数只随实际新增/退役 case。 |
| `docs/architecture/modules.md`、`docs/runbooks/uninstall.md` | 新模块 owner 指针与清空路径清单同步；不改保护资产或无关卸载流程。 |

### 顺序

1. 在临时目录使用现有 `test-component/engine-sandbox.ts`、`sidecar-engine-host.cases.ts` / `naming-resume.engine.cases.ts` 的真引擎写入入口生成实际 schema/会话样本。Node backup 适配只用 Electron 固定依赖；不加 sqlite 包、不用 Bun sqlite 代签。
2. 实现迁库模块并验证有 WAL 尾消息的 backup、busy、缺主库残件、缺 SHM 暂存重放、发布冲突与每个恢复边界。原始快照在命名改写前保存；备份轮转不删除该快照。
3. 一个 A/B 生产接线提交同时激活有效路径、两层 Global、XDG、围栏、DB 安全带、凭据检查、日志、扫尾及 A 启动段。该提交中不保留任何从 main 原始 XDG 再推有效根的生产读方。
4. 更新上述变更行为的完整测试文件一次。真实 Electron WAL 与真围栏用指定场景一次，结束全部前台命令后再提交。

### 风险

源持锁时间、缺 SHM 分支为取计数重开源、验证前释放遗漏、快照被命名改写、DB 与 W4 不一致、shell 缓存回写 main、显式 DB 被覆盖都触及数据边界。各风险直接在其真实依赖验证；不修改 `util/global.ts`、`server/routes.ts`、引擎数据库迁移定义或 Session 运行逻辑。

### 证明

| AC / 设计判据 | 测试/证据 | 层与运行时机 | 缺少行为为什么会失败 |
| --- | --- | --- | --- |
| AC-01 / V4 | `engine-server-options.test.ts` 既有路径组：三渠道、绝对/相对/内存覆盖，bootstrap 字段一致；沿现有文件扩展，不另起路径测试文件 | integration（现有文件分类），受影响 PR 与 nightly | 默认落共享根、覆盖被重解释或结构别名不等即失败。 |
| AC-02、AC-03 / V3 | 新迁库模块测试的 Electron 子进程：实际引擎建库，保留 writer、关自动 checkpoint、提交尾消息；迁后读原 ID，源再写不进入新库；原始快照与改写目标分开检查 | integration 用最小 SQLite 样本；真引擎全链用 `engine-data-migration.scenario.test.ts`（新增层），nightly，并在本次 brief 要求下人工定向执行一次 | 裸拷主 DB/immutable 丢尾消息；源后写串入或 ID 改写失败。 |
| AC-02、AC-03 / V3 | 同模块 Electron 例：backup 返回进入校验前，让独立 writer checkpoint；残件分支统计源打开次数及文件摘要，检查 staging replay 的完整性/水位 | integration，受影响 PR 与 nightly；Electron 运行，不能由 Bun 替代 | 源读事务未释放则 checkpoint busy；残件取源计数、写源或无 WAL 重放均失败。 |
| AC-01、AC-04 / V4 | `server.test.ts`、`shell-env.test.ts`：实际导出三个原始 XDG，经 probe/cache 套用及两次 spawn/respawn，比较 main 和各 bootstrap | integration，受影响 PR 与 nightly | trustedRoots 改回投影 env 或恢复 main 赋值会改 main/叠目录。 |
| AC-02、AC-04 / V4/V5 | `engine-legacy-credentials.test.ts`、现有轮转 cases：旧 auth/mcp-auth/log sentinel 不变；新 D 选择；持久目录清单含 plugin-data 全部可读 | integration；真实引擎读方另在场景中检查 | 旧 auth 拒 fork、sweep/轮转碰旧根、漏任一持久目录或 DATA 未改指即失败。 |
| AC-01、AC-04 / V4/V5 | `process-fence-profile.test.ts`、`process-fence-plan.test.ts`、`process-fence-credential-stores.test.ts`；真 Seatbelt 覆盖 D 的 DB/WAL/log/锁可写、旧根无默认写、L 六项/迁移树不可读 | integration，受影响 PR 与 nightly；端到端 agent 访问放现有 `stored-credentials-fence.engine.scenario.test.ts` | 恢复旧 W4/C1、只保护 CF 或误将 D 纳入拒写会造成 sentinel 可读/写或正常引擎写失败。 |
| AC-05、AC-06 / V7/V8 | A 恢复/clear 用例消费 B 的真实结构；新旧 DB/草稿分别写入再升级；保留快照与 marker | integration + 一次性桌面切换证据 | 重新导入、反灌、clear 删除 legacy 或回灌已删数据即失败。 |

### 偏离记录

2026-11-30 最终接线：设计 v4 的 pre-open Case A/Case B 已接线，替代本节前述 v3 blocker。真实 Electron 验证主库独存、非空 WAL 无 SHM、活跃 writer 三臂；前两臂比较 dev/ino/size/mtime/hash/目录清单，后一臂在暂存校验之前让 writer checkpoint，busy=0。DB 安全带、W4/CF/C1 与迁移一起切根；main XDG 快照保留原值，shell probe 与 respawn 不回填投影值。

2026-11-30 实施探针返回 `SEAM-CHANGE-NEEDED`，涉及设计 v3 §5.2 步骤 1/3 及 §10 R4。实际 Electron 42.3.3 / Node 24.15.0 / SQLite 3.51.3 中，`new DatabaseSync(source, { readOnly: true, timeout: 5000 })` 并不因 WAL 库缺 SHM 而失败；读操作会在来源目录创建 SHM/WAL。首次缺 SHM 残件探针结果为 `before=[source.db,source.db-wal]`、`after=[source.db,source.db-shm,source.db-wal]`，查询成功。关闭 writer 后只留主库的 WAL 库也有同一问题，不能只处理“非空 WAL”一臂。

可重复证据：在 `packages/ui-mac` 执行 `ELECTRON_RUN_AS_NODE=1 ./node_modules/.bin/electron /tmp/alpha-code-s14-sqlite-source-mutation.cjs`，exit 0；输出 `before=[source.db]`、`count=1`、`whileOpen=after=[source.db,source.db-shm,source.db-wal]`。脚本仅在系统临时目录使用真实 SQLite 建表/提交/关闭，再按冻结步骤只读打开；没有访问真实安装数据。上述文件列表是观察结果，不是期望迁移行为。

最小待修订处：缺 SHM 的 WAL 模式来源（含主库独存）必须在首次 SQLite 打开前判定，按稳定身份/大小/时间与 SHM 缺席证据复制至暂存，仅打开暂存完成恢复/backup/验证；冻结文稿目前只允许“只读打开失败后，非空 WAL”这一文件复制例外。是否采用此修订由编排器/设计阶段裁决，实现不自行修改冻结文稿或引入其他回退。

A/B 生产切根因此未执行；C/D 接线依赖同一结构及顺序，未发布半套。未完成的 B/C/D 草稿已从工作树撤回，保存在 `/tmp/alpha-code-s14-draft-20261130.patch`（127614 bytes，SHA-256 `aab6da97f1c954a8fec6e7918348d366388823177ea7f00ec8667d6aeb8ebdb5`）；在 `c14a751df9` 上 `git apply --check` exit 0，可供恢复参考，不能作为已验收实现。实际到阻断约 35 分钟（10:50 UTC 开始），未达到一个工作日预估的两倍。临时探针不代签真实会话、三系统打包/密钥或 V3 完整验收。

## C：G4 与 main 唯一写方

- 依据：规格 v1 AC-01、AC-03、AC-04、AC-06；设计 v3 §4.4、§6、§8 V5/V6，及未取代的原 G4 §4.7。
- 核对：`85cac2555f` · 编排器（本会话 2026-11-30 恢复 brief）· `Phase: IMPLEMENT`，A/B/C/D 全部 PASSED；依据 spec v1、design v3、ADR-053。

### 改动

| 文件 | 改什么 |
| --- | --- |
| `packages/core/src/config/codepuppy-isolation.ts`、`codepuppy-document-check.ts`（新增） | 复用合法 bootstrap 宿主判断；复用 JSONC、Normalize、Info 做既定校验，不另写 schema。 |
| `packages/core/src/config/discovery.ts`、`packages/core/src/config.ts` | 仅批准的 discovery canonical/子目录排除、integrated 归空和 wellknown 订阅/定时循环跳过。 |
| `packages/ui-mac/src/main/engine-global-config.ts`（新增） | main 的有限 G4 导入、旧有效导入收据采用、实体复制/引用重写和整批发布；复用 A 收据。 |
| `packages/ui-mac/src/main/engine-explicit-config.ts`、`codepuppy-config-injection.ts`、`server.ts` | main 写 G 出厂层、last-good、identity/behavior；原 main watcher 更新同一投影；sidecar 只读路径，退役 composeExplicitDocument 和旧生成物。 |
| `packages/ui-mac/src/main/ext-config.ts`、`ext-fs-installer.ts`、`mcp-default-deny.ts`、`engine-config-dangling.ts`、`codepuppy-migrate.ts`、`engine-config-truth-boot.ts` | 原 G4 明列的直接消费方换到正确根；健康检查复用校验器，已有恢复提示沿原入口。 |
| `scripts/north-star-guard.sh`、`scripts/process-fence-write-sites.tsv`、`docs/architecture/codepuppy-authority-registry.json` | 精确登记接管、main-only 写点及 `engine-data-config-sovereignty`，带真实 host/no-host 证据。 |
| `.claude/rules/adrs/ADR-047-opencode2-engine-generation.md` | 按 S14 §6 只同步精确接管面，不改其他既定决定；ADR-053 本身不改。 |
| Core `test/config/discovery.test.ts`、`test/config/config.test.ts`、校验器同模块测试；ui-mac 现有 explicit/injection/配置围栏测试 | 现有模块文件加双臂、last-good 与 watcher 用例；新模块测试只覆盖自己的行为。 |
| `.gate-tests`、`docs/architecture/modules.md` | 给实际增加用例的 Core 现有测试文件补精确 runner/依赖，不把整个 Core suite 纳入；补新 owner 指针。 |

### 顺序

1. 完成校验器及有限导入，在真实仓内 JSONC 样本上与上游解析函数交叉验证；新模块暂不接生产。校验导入键必须在归一化后筛选，禁止依赖原始键黑名单。
2. 同一 C 接线提交接入 main 写盘、sidecar 只读、G/last-good 的唯一 watcher、调用者换根和三处配置隔离点；不将用户与出厂层再合成为真源。
3. 同步 registry、写盘表、north-star 和选择器，相关文件一次验证；真实无 ext 反向臂复用既有 engine scenario，避免 ext 治理替 L3 掩盖缺陷。

### 风险

只换目录漏掉主进程安装/健康检查，或 sidecar 残留任一写点，都会在真围栏下失败。导入软链/旧键与错误 last-good 判定会改变有效策略；沿原 G4 测试层序、相对引用和用户拒绝保留，不新增解析器或另一个配置 owner。`.gate-tests` 修改会让本 PR 的全部 fast/integration 被选择，这是补上现有 Core 测试入口的明确成本；不因此在 lane 内运行全门。

### 证明

| AC / 设计判据 | 测试/证据 | 层与运行时机 | 缺少行为为什么会失败 |
| --- | --- | --- | --- |
| AC-04 / V5 | `core/test/config/discovery.test.ts`：G/standalone 本身、子目录、目录链接/文件别名；合法 bootstrap 与无文档两臂 | integration，受影响 PR 与 nightly；补精确 selector | 恢复 includes 或去 hosted 条件，分别造成 legacy 重入或改变普通宿主发现。 |
| AC-04 / V5/V6 | `core/test/config/config.test.ts`：集成文档两臂；模拟 credential switch/WellKnown update 与测试时钟十分钟 | integration，受影响 PR 与 nightly | 删除 hosted 跳过就触发 refresh/HTTP spy；无文档对照必须保留原订阅行为，不以真实等待十分钟实现。 |
| AC-01、AC-04 / V5 | `engine-global-config.test.ts`、校验器测试：旧键规范化、只复制来源内实体、引用、同名命令、旧导入收据、空来源和整批崩溃恢复 | integration，受影响 PR 与 nightly；夹具标明现有配置/上游 fixture 来源 | 放宽导入或原样复制链接会带入 provider/plugin/policy 或覆盖出厂命令；重新导入破坏目标后写值。 |
| AC-03、AC-04 / V5 | `engine-explicit-config.test.ts`：坏用户配置保留 last-good，重启同样保留；技能/用户变化走同一 main watcher；注入测试核路径 | integration，受影响 PR 与 nightly | 合成旧文件、坏文件覆盖或 watcher 漏输入会丢用户拒绝/不更新配置。 |
| AC-04 / V5 | 现有 `engine-config-fence.engine.scenario.test.ts` 与 `codepuppy-config-injection-engine.scenario.test.ts`：G 写拒绝、main 修改仍生效；无 ext 对照的模型白名单/配置层序 | scenario，nightly；本次定向执行一次 | 将 last-good/identity/behavior/G 写回 sidecar 即 EPERM；删 L3 后无 ext 反向臂确实恢复被隔离内容。 |

### 偏离记录

2026-11-30 最终接线：main 的文档检查复用编译引擎导出的实际 normalizer/schema，经既有 virtual:opencode-server 边界传入；新增纯类型模块避免 ui-mac 类型程序反向装载 Bun 内核。G4、用户 last-good 与 identity/behavior 的 main 写端同 A/B 根接线落一个逻辑提交，避免中间提交缺写端。恢复原包停用命令投影到 last-good：writeUserEngineConfig 显式接收既有 globalRoot，真实包命令停用/恢复断言由红转绿。main 测试宿主补充实际 storage owner 与 state 目录初始化；所有病例独立子进程运行，未改变生产默认值。

暂无。除表中明确调用链及机械登记，不扩张到其他配置/插件重构。

## D：Console 与模型来源余项

- 依据：设计 v3 §4.5、§6、§8 V6；bootstrap 字面量校验已归 A 的同一次 v2 变更。
- 核对：`85cac2555f` · 编排器（本会话 2026-11-30 恢复 brief）· `Phase: IMPLEMENT`，A/B/C/D 全部 PASSED；依据 spec v1、design v3、ADR-053。

### 改动

| 文件 | 改什么 |
| --- | --- |
| `packages/core/src/plugin/internal.ts` | 内置 generation 构造/激活前，经 C 宿主判断只过滤 Console ID，guarded 集合不改。 |
| `packages/ui-mac/src/main/engine-server-options.ts`、`engine-server-options.test.ts` | 桌面 start models.fetch 固定 false；替换旧“用户可重新开启 models.dev”断言。 |
| `packages/core/test/plugin.test.ts`、ui-mac 现有 config-injection engine scenario/cases | host/no-host、guarded policy、真实 `/api/plugin` 和平台/BYOK/自定义目录证据。 |
| `scripts/north-star-guard.sh`、authority registry、ADR-047 精确接管面 | Console L3 与已有 `upstream-model-sources-not-loaded` 同步，带上游升级反向探针和 §9 数据边界。 |

### 顺序

1. 使用 C 的同一宿主判定，落 Console 过滤及双臂；不修改 ProviderPlugins 全表、guarded 或已交付的移除清单。
2. 核 A 的严格解析已拒绝 true/缺失/非布尔及错误路径，并核 server options 不受环境 `false/0` 重新开启；不新增第二份 modelsFetch 校验或旗标。
3. 跑 D 相关文件一次，随后仅一次扩大到直接 import/mock/枚举受影响 exports 的相关集合。运行四包 typecheck、north-star、old-name、authority、文档检查、`git diff --check` 和最终 `affected-tests --list`，记录 scope 后 clean commit。

### 风险

过滤过晚会先激活 Console；改 guarded 会破坏普通宿主 policy。双臂在真实 list/启动入口核验，源码存在字符串不是证据。

### 证明

| AC / 设计判据 | 测试/证据 | 层与运行时机 | 缺少行为为什么会失败 |
| --- | --- | --- | --- |
| I-46 / V6 | `core/test/plugin.test.ts` 的 list 两臂：host 无 Console、无 bootstrap 保留；两者 policy 均受保护 | integration，受影响 PR 与 nightly；精确 selector 随 C/D 同步 | 删除过滤 Console 回来，或 hosted 条件/guarded 被改时对照失败。 |
| I-46 / V6 | util bootstrap 与 ui-mac options/build 测试：`modelsFetch: true`、缺席、错类型皆为 `invalid`/`engine.modelsFetch`；环境 false/0 仍关 fetch | integration（既有文件分类），受影响 PR 与 nightly | 改回任意 boolean 或环境可恢复 fetch 就会接受负例。 |
| AC-04 与 I-46 / V6 | `codepuppy-config-injection-engine.scenario.test.ts` 对应 cases 扩展现有 I-46 断言；`/api/plugin`、实际模型目录、policy 移除尝试 | scenario，nightly；本次定向执行一次 | Console 或 S10 项恢复、平台/BYOK/自定义目录丢失或 policy 可关闭即失败。 |

### 偏离记录

2026-11-30 最终接线：modelsFetch 字面量 false 随 A 的同一次 v2 解析切换；Console minimal L3 保持独立收口提交，guarded 集合不变。新 config 文件的 PR runner 只选本次 hosted/no-host 一例：原文件的五个 I-13 已知红此前不在门内，不借本票扩张接管。runner 使用真实计数 floor，避免路径包装把 -t 当文件名。

收口提交：A/B/C 整体切根已提交为 `fe131193ed`；本次 D 提交仅收 Console 构造前过滤、host/no-host 双臂、真引擎清单断言和精确接管登记。modelsFetch 的 false 字面量已在前一提交生效。

暂无。实现预估一个工作日，主要成本为迁移恢复和真实运行时证明；每 AC 核实际耗时，达到预计两倍时按 brief 返回具体缺口，不扩成仓库治理。

## 共用验证与交接

开发按改动 case → 本步完整行为文件一次 → 交回前直接相关集合一次执行。不运行整个包、`bin/check` 或 `gate run`。bug 修复若在实施中出现，遵守独立红测试提交后再修复；新能力先证明反向臂，再记录绿色。临时 mutation 还原只使用 scoped `git restore`；不接触用户文件。

新测试的模块依赖使用静态或 literal dynamic import；磁盘样本/cases 路径必须 literal 或落 `.gate-tests.reads`。真实引擎跨流程证据进入现有场景层或本模块新增 `.scenario.test.ts`；本 brief 点名的场景本次人工定向执行一次，日常 PR 不选 scenario。Electron SQLite 子进程必须使用仓内 `electron` 42.3.3（`ELECTRON_RUN_AS_NODE=1`），报告实际 Node/SQLite 版本与调用命令；fixture/runner 只在临时目录生成。macOS 真应用启动/密钥与 Windows/Linux 打包验收未运行时明确标缺口，不用结构测试代签。

实施结束的固定检查：在 `packages/core`、`packages/ext`、`packages/ui-mac`、`packages/util` 分别 `bun run typecheck`；根目录 `bash scripts/north-star-guard.sh`；ext 下 `bun test src/policy/authority-registry.test.ts`；ui-mac 下 `bun test src/main/old-name-scan.test.ts src/main/local-gate-parity.test.ts src/main/process-fence-write-sites.test.ts`。相关集合从变更 exports 的 import/mock 及清单枚举者确定，列出实际文件，不全包执行。

文档 impact 为架构与数据/安全：模块 owner 指针写 `docs/architecture/modules.md`，清空操作写 `docs/runbooks/uninstall.md`，精确接管写既定 registry/ADR 的指定段落。索引用 canonical `delivery-docs/scripts/docs_index.py --repo-dir . --write` 生成；本仓无自己的同名脚本。文档检查使用 Alpha profile `/Users/pharaon/app/alpha-work/governance/delivery-profile.yml`。该 CLI 默认寻找 `/Users/pharaon/app/alpha-code`，不能直接定位本 worktree；以同一脚本的 `check_repo(Path.cwd(), repository, coordination_repo, project.url, 'origin/alpha')` 入口消费 profile 的实际值，检查本树，另核本计划相对链接。该机器路径仅是本次检查坐标，不进入产品默认值。

计划阶段基线（`4fc451e874`，2026-11-30）：ui-mac 的 brand/keychain/clear/secret 四文件 74 pass；settings ratchet/options/bootstrap-build/shell-env.fast 四文件 47 pass；db-safety/credential-stores/config-fence 三文件 47 pass；util bootstrap 22 pass；ext authority-registry 5 pass，共 195 pass、0 fail、13 files。基线仍断言旧行为，不能作为本票 V1–V8 的绿色证据。

计划阶段文档检查：相对链接 4 项及生成索引通过；portfolio CLI 因默认 checkout 布局与其他仓库 ref 缺失退出 1。上述 `check_repo` 明确检查本 worktree 后仍退出 1，现有旧链接、`docs/evidence/`、历史额外 plan 文件及 README 未解析 intent ID 均在报告内；新计划无 finding。按 brief 只返回这些既有文档债，不修历史/保护资产，不称整个文档合同已通过。

最终实施回执逐项列 AC 与 V1–V8 的实际 command/exit、反向结果、跨平台缺口、提交和 migration ID；保留已定 R1–R10。`affected-tests --list` 的实际 scope 原文附回执；若因 `.gate-tests` 必要变更得到 all-tests，明确原因并交 ship，lane 不运行全门。保护资产、未知问题和可选观察不借实施修改。

### 本次阻断交接的实际检查

以下针对保留的 `c14a751df9` A 准备代码；不将原行为的绿色冒充 S14 生产验收。

- 四包各自 `bun run typecheck` 均 exit 0：core 2085 files / 2 projects、ext 1384 files、ui-mac 2088 files、util 117 files。
- ui-mac：`bun test src/main/user-data-migration.test.ts src/main/old-name-scan.test.ts src/main/local-gate-parity.test.ts src/main/process-fence-write-sites.test.ts`，exit 0，52 pass / 4 files。
- ext：`bun test src/policy/authority-registry.test.ts`，exit 0，5 pass。
- 根目录：`bash scripts/north-star-guard.sh`，exit 0，zero upstream package edits。
- 文档：canonical `docs_index.py --repo-dir . --check`、ui-mac `bun test src/main/docs-gates.test.ts`（3 pass）、`git diff --check` 均 exit 0；不等同于整个文档合同债已清零。
- `affected-tests --list`，exit 0，scope 原文 `affected tests: 80 of 796 test files`；只列范围，没有运行整套。
- AC-01/03/04/06 的 V1/V2/V5/V7 仅有 A 模块的局部证据；AC-02 的完整 V3、生产 V4/V5/V6、AC-05 的 V8 与整体验收均未完成。未触发的检查/场景不报告通过。原有文档合同债沿计划阶段记录交编排器处理；本次不修历史文档。

### 2026-11-30 编排器修订后恢复

`Phase: IMPLEMENT`：编排器已批准设计 v4 §5.2/§10 的打开前 Case A/Case B 技术修订，解除上文 SQLite seam 阻断；spec v1 与其余冻结决定不变。先提交修订，再恢复草稿，按 A/B 原子接线 → C → D 顺序。Case A 同时验证干净关闭 WAL 主库与非空 WAL 残件：来源文件清单/内容不变、暂存尾行完整；Case B 验证活跃 writer 的 backup 与立即释放。草稿不是已验收实现，逐项接线并核验后才提交；完成后清理本次 `/tmp/alpha-code-s14-*` 工件。


### 2026-11-30 最终实施检查回执（Phase: IMPLEMENT）

依据：SPEC v1、DESIGN v4（编排器批准的 §5.2/§10 amendment，`f5c93596ab`）、ADR-053；`85cac2555f` 的 A/B/C/D 核对保持 PASSED。实现自检为 Codex / GPT-6；没有自行进行独立审查、push、PR 或 merge。

| AC / V | 具名命令与实际结果 |
| --- | --- |
| AC-01 / V1 | ui-mac `bun test src/main/user-data-migration.test.ts`：7 pass；身份/资格、boot-created 项忽略、existing-target 优先、未完成 naming 日志隔离与恢复。新根/Global/围栏路径由同一 EngineStoragePaths 消费。 |
| AC-02 / V3 | `bun test src/main/engine-data-migration.test.ts`：1 pass，子进程打印 Electron 42.3.3 / Node 24.15.0 / SQLite 3.51.3；Case A 干净 WAL 主库与 WAL 残件 source before===after；Case B WAL 尾行完整且备份返回后、暂存校验前来源 checkpoint busy=0。原始快照、plugin-data 与缺主库残件错误均覆盖。 |
| AC-02 / V3/V7 | `bun test src/main/engine-data-migration.scenario.test.ts`：1 pass，真实引擎 API 产生消息与迁移水位；裸主库复制的负臂缺尾消息，backup 后原 Session ID 可读、可续写，两边后续提交互不进入另一边。 |
| AC-03 / V2/V4 | `keychain-boot-order.test.ts` 的顺序锚及变异副本；`user-data-migration.test.ts` 的 Bearer 嵌入、lexical/canonical、alpha-secrets/alpha-mcp-secrets 与真实 GC；`server.test.ts` 63 pass / 1 skip，含 shell probe 与两次 fork 的 main XDG 不变及无双重嵌套。 |
| AC-04 / V5 | Core discovery/document/plugin 三文件 29 pass；config 专属 runner 1 pass / 52 filtered（host/no-host 与订阅/刷新）；G4、last-good、SQLite、credential-stores 四文件 16 pass。`codepuppy-config-injection-engine.scenario.test.ts` 1 pass（子进程 26 条）；`process-fence-config-fence.test.ts` 1 pass（真实 Seatbelt，多攻击/已知坏臂，D 的正常写入保留）；Standalone auth 拒绝闸真实宿主通过。仍有下列端到端围栏缺口，不宣称 V5 全绿。 |
| AC-05 / V8 | `data-clear.test.ts`、`req053-clear-wiring.cases.ts`：清空前写 cleared、删除中断后不回灌、来源 sentinel/链接保留；后者 5 pass。 |
| AC-06 / V7 | user-data/G4 marker 恢复、engine-data publish/preflight 中断重启与已有目标优先；真实 WAL scenario 的新旧分叉续写。未运行真实日用安装的降级/钥匙串动作，不以源码锚冒充。 |
| I-46 / V6 | Core Console 双臂与 guarded policy、util true/缺失/错类型拒绝、ui-mac options 的环境值不能重启 fetch；真实 WAL scenario 的 `/api/plugin` 无 Console、policy 在。 |

负臂实跑并还原：禁用 pre-open Case A、以主库复制替换 backup、保留来源读事务/连接、去掉 Console 过滤、放宽 modelsFetch 为 boolean、删除 discovery hosted 隔离、恢复 integrated/wellknown 循环，分别 exit 1；还原后对应目标文件绿色。A 准备阶段另三个负臂见本节原记录。临时变异没有提交。

包命令回归证据：`bun test ./src/main/package-hub-lifecycle.engine.cases.ts -t 'package command switch'`：1 pass / 7 expects；`bun test src/main/engine-cases.test.ts -t 'desktop package lifecycle'`：完整 11 条子例通过。MCP 真源测试 6 pass、自定义节点真实引擎 4 pass、包准入 26 pass、源码安装 59 pass、包账户 4 pass、包更新文件通过、main IPC builders/mixed/secret/provider 逐文件通过。旧日志轮转改为唯一 D/log，真实 fork 时归档：3 条子例通过。bootstrap parity 记录由真实运行重新采样，新增 factory 轴保留原策略/技能/命令断言，没有丢掉旧显式层的覆盖。

固定检查：core/ext/ui-mac/util 各自 `bun run typecheck` exit 0（2090 files/2 projects、1387、2097、117）；`north-star-guard.sh` exit 0；authority registry 5 pass；local-gate-parity 与 write-sites 均通过；old-name 双向扫描通过；`git diff --check` 与 canonical docs index check exit 0。最终汇总数以收口命令记录为准。

测试范围：`affected-tests --list` exit 0，scope 原文 **`all tests: .gate-tests changed (gate or declared global input)`**，773 个 PR 层文件。原因是精确新增 Core 三个 runner 和 lazy normalizer / 实际 schema 的 disk-read 依赖声明，选择器按自身合同扩到 all；没有改变所有 PR 的常驻全跑规则，也没有运行 `gate run`。恢复指令要求的 `affected-tests run` 已执行一次、exit 1；新根/分层导致的旧夹具失败逐文件修正并重跑，不重复整套。该次还暴露原先未纳入的 I-13 五个旧红（ADR-047 已列名），新 config runner 已实测只跑本票一例，不改旧行为或放松断言。

**未完成的证明 / 遗留去向**：

- `test-component/engine-sandbox.ts:60` — `engine-config-fence.engine.scenario.test.ts` 在断言全局根属于沙箱时失败；只读 onLoad 探针逐模块使用 `git show 4fc451e874:<file>` 的原始源码也失败，尚未进入本票断言。交编排器/测试隔离 intent item，不修无关 fixture；V5 保持未完成。
- `stored-credentials-fence.engine.cases.ts:285` — C1 production 臂的假 main write-scope 调用在围栏内 realpath 凭据目录报 EPERM；另一个旧 injection 写失败触发器已按 sidecar 只读更新。一次基线确认在 fence void 探针提前失败，不能据此宣称同一错误已证实为基线；此项仍是 V5 验证缺口，交编排器判定。
- `process-fence-engine.test.ts:347` — 6 pass / 1 fail，界外落盘为零、PTY/MCP 正常，但 shell 输出被既有遮盖流程替换为“这次输出没能遮盖，已隐藏”；唯一基线确认因先前用例未选中而 fenced 未初始化，未证明同一失败的基线。交编排器/输出遮盖测试 intent item，不删除原断言。
- 计划阶段已记载的全仓文档合同债仍交原治理项；本次仅检查当前索引与 S14 指针，不修历史文档。

因此状态为 **PARTIAL（AC-04 / V5 端到端证明未齐）**；A/B/C/D 的授权实现与其它证据均保留供独立审查。无新增 owner 决策、无外部状态变更。迁移 ID：`sovereignty-user-data-v1` / `sovereignty-engine-data-v1` / `sovereignty-engine-config-v1`。

逻辑提交顺序偏离：A/B 生产根切换与 C 的 main 写端/配置隔离一起提交，原因是同一 bootstrap v2 与 G/CF/C1 输入不能落半套；D Console 接管另一个提交，modelsFetch 按冻结要求已随 A 切换。实际开发含一次运行时 amendment 与最终测试恢复，仍在原“一个工作日”预估内，没有扩为仓库治理。

#### 初始文件表之外的直接调用链同步

以下文件各自只为同一 root/bootstrap/main 写端合同或其枚举断言同步，不借机修其它问题：

| 文件 | 必要原因 |
| --- | --- |
| `packages/core/src/config/codepuppy-document-shape.ts` | 同调用链的路径消费者或共享纯投影复用；避免再推导旧根或在 sidecar 写 main 所有的数据。 |
| `packages/core/test/codepuppy-document-check.fast.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/core/test/codepuppy-local-launch.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/core/test/codepuppy-mcp-runtime.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/core/test/codepuppy-project-watch.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/native/codepuppy-fence/test/packaged-main.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/native/codepuppy-fence/test/packaged-window-main.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/boot-dangling-sweep.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/bootstrap-launch-parity.engine.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/bootstrap-launch-parity.record.json` | 改变事实后的真实样本、精确写点/旧名或权威登记机械同步。 |
| `packages/ui-mac/src/main/cloud-sidecar-config.ts` | 同调用链的路径消费者或共享纯投影复用；避免再推导旧根或在 sidecar 写 main 所有的数据。 |
| `packages/ui-mac/src/main/codepuppy-behavior.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/codepuppy-bootstrap-build.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/codepuppy-config-injection-engine.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/codepuppy-config-injection.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/codepuppy-credential-table.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/codepuppy-credential-table.ts` | 同调用链的路径消费者或共享纯投影复用；避免再推导旧根或在 sidecar 写 main 所有的数据。 |
| `packages/ui-mac/src/main/codepuppy-provider-status.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/codepuppy-sidecar-wiring.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/community-excel-retirement.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/config-injection-throat.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/connector-credential-read.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/connector-launch-generation.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/created-plugin.engine.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/custom-provider-derivation.engine.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/directory-write-approval.engine.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/endpoint-route-fence.engine.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/endpoint-route.engine.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/engine-config-dangling.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/engine-config-fence.engine.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/engine-config-truth-boot.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/engine-data-migration.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/engine-data-migration.engine.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/engine-db-records.engine.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/engine-legacy-credentials.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/engine-plugin-policy.engine.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/engine-plugin-seal.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/ext-config.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/ext-fs-installer.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/ext-ipc.ts` | 同调用链的路径消费者或共享纯投影复用；避免再推导旧根或在 sidecar 写 main 所有的数据。 |
| `packages/ui-mac/src/main/ext-security-boundaries.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/ext-uncurated-bodies.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/fence-write-denied.engine.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/install-from-source.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/mcp-server-derivation.engine.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/mcp-server-derivation.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/naming-before-v1-conversion.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/naming-migration-db.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/naming-migration.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/net-failure-real-stack.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/network-egress.engine.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/package-admission.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/package-command-engine-visibility.engine.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/package-command-engine-visibility.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/package-effect.engine.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/package-update.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/permission-ask-timeout.engine.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/plugin-entrypoints.engine.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/plugin-package-accounts.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/process-fence-compile.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/process-fence-config-fence.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/process-fence-extension.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/process-fence-wiring.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/project-writable-ipc.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/project-writable.engine.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/relay-wiring.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/sidecar-bootstrap-gate.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/sidecar-stop.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/store-keys.fast.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/stored-credentials.engine.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/test-isolation.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/websearch-account-tool-table.engine.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/websearch-prompt-tool-parity.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/src/main/workspace-identity-firmlink.fixture.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/test-component/codepuppy-bootstrap-fixture.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/test-component/codepuppy-composer-model.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/test-component/codepuppy-engine.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/test-component/credential-main-helper.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/test-component/ext-install-catalog-result.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/test-component/generation-fence.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/test-component/local-package-namespace.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/test-component/official-connectors-recovery.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/test-component/package-builders-wiring.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/test-component/package-install-engine-reload.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/test-component/package-mixed-bundle.wiring.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/test-component/package-plugin.wiring.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/test-component/package-secret-recovery-wiring.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/test-component/provider-ipc.wiring.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/test-component/req053-spawn-rotation.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/test-component/req053-spawn-throat-latch.cases.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/ui-mac/test-live/packaged-natives/packaged-engine-natives.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `packages/util/src/codepuppy-bootstrap.test.ts` | 现有宿主/夹具消费 bootstrap v2、EngineStoragePaths 与 main 先写 G 的顺序；替换明确编码旧根/合成层的断言，保留原负臂。 |
| `scripts/old-name-exceptions.tsv` | 改变事实后的真实样本、精确写点/旧名或权威登记机械同步。 |

### 2026-11-30 独立审计修复：历史 C1 名称

依据 Claude Opus 审计 `2d2ccf52-0e50-450d-bade-21f301b9ae33` 与本轮修复指令：已合并 `origin/alpha` 的 S9 Scheme B / kernel，merge `4caa74695e`。保留 S14 independent roots、main-only G4 和 S9 spawn floor / file worker；合并验证 `bun test src/main/process-fence-profile.test.ts src/main/server.test.ts` 114 pass / 1 skip，ui-mac typecheck exit 0。

Major 负臂提交 `2bc28e96f6`：`bun test src/main/process-fence-credential-stores.test.ts -t 'current and historical legacy'` exit 1，`alpha-secrets` 缺少 deny-only 行。修复从命名迁移权威映射增加 L 下六个历史名称，全部 `table: false`；同文件全跑 4 pass，12 个现行/历史位置全部在 C1 且凭据表不含 L 项。

Minor 1：三条 hosted/no-host 判据移至 `packages/core/test/codepuppy-{config,discovery,plugin-console}-sovereignty.test.ts`，经已有 Code Puppy runner 选择，三文件 3 pass。三个上游测试逐字恢复 `origin/alpha`，从 UPSTREAM_EXCLUDES 与精确临时 runner 移除，authority registry 路径同步；生产 L3 接管不变。

Minor 2/3：显式 OPENCODE_DB 的非 DB 历史回归先提交 `badbc64b92`，未修复时 target/artifacts/sentinel 为 ENOENT；修复只跳过两个 SQLite 快照，七个白名单目录仍按 manifest、目标优先与 marker-last 发布。`bun test src/main/user-data-migration.test.ts src/main/engine-data-migration.test.ts` 10 pass；包含既有 Electron WAL Case A/B。凭据引用改用 USER_DATA_LAYOUT 六个明确键，取消位置切片。package-settings 的 dataHome 是 strict decoder 必需且允许的键；真实 readInstalledPluginSettings 验证有/无原 dataHome 两臂迁后均完整解码，secretRefs 指向新根，无需改 decoder 或增加兼容路径。

### 审计后引擎夹具重采

`bun packages/ui-mac/test-fixtures/engine-adapter-sampler/sample.ts` exit 0，以当前提交 `df45e4b781` 的真实 CLI 引擎、隔离 HOME/XDG、本机脚本模型重采 17 份 JSON；没有手改 `_engine` 身份。`sessionScopedAlways` 的三个观测均为 1、回复 200。`fixture-identity.test.ts` 随六文件固定守卫运行（61 pass）；15 个直接读取夹具的适配器测试文件 180 pass。这里只同步授权 Core/S9 事实产生的真实样本，不改变翻译器或断言。

### S9 合并后的 V5 闭合与最终复核

本节取代上文旧回执的三个 V5 未闭合项；没有改规格/设计或增加生产 API。`engine-sandbox.preload.ts` 在任何 Core 静态导入前冻结隔离根，并按生产 EngineStoragePaths 投影子进程 XDG；两层 Global 捕获同一组路径。共享宿主从 sandbox 的原始 homes 构建 bootstrap，避免预载后再次嵌套。Bun 的 tsconfig alias 不经 runtime onResolve，因此预载对 Config 消费方复用真实 `fenced-fs-util.ts`，不是伪造文件系统。新 helper 只用于场景夹具，仍在 nightly；读盘依赖在 `.gate-tests` 明写。

S9 下引擎自身不关进 Seatbelt：两个源引擎场景改用生产 execution host / file worker，记录实际 worker PID，保留攻击断言、坏臂、来源字节不变与引擎零拒绝；拒绝校准改判真实 file-worker PID。缺失预建目录的坏臂改问 worker，不能再断言未自封的引擎会被内核拦住。注入失败臂从实际 read-boundary 故障保留 main 的 last-good；空表坏臂明确交空 T1/P，不能把引擎自己读盘当作主进程交表。CF 假 main 补齐包管理器与 R5 write-scope 的真实回复，复用原宿主实现；早期等待超时的诊断运行均停止，未提高超时或放松断言。

`process-fence-engine.test.ts` 现在编译当前生产 engine/ext/worker，运行 Electron Node 42.3.3；退役其旧自封预载。W1 增加界外探针目录作已知坏臂，同一工作负载在生产 profile 下 shell/PTY/MCP 界内落盘、界外零落盘，shell 仍输出 EPERM 与 done。真实原生资源复制到隔离目录，保留 PTY canonical 模块身份。S9 引擎不自封，所以 TCP 与进程内交接均能重载；生产交接仍为进程内。合并冲突同调用链的 net-failure 宿主补齐 standaloneConfigDirectory 与同一 storage profile，驱动在引擎 import 前投影 XDG。

实测命令（测试/类型检查从对应包目录运行，仓库脚本从根目录运行）：

- `bun test src/main/engine-config-fence.engine.scenario.test.ts`：1 pass，四个臂全部通过；普通窗口 engine PID 0 次拒绝、攻击子进程 9 次，窗口后的真实 file worker 有 1 次策略目录写拒绝。
- `bun test src/main/stored-credentials-fence.engine.scenario.test.ts`：1 pass，五个臂全部通过；production/tools 的 engine PID 均 0 次存放点拒绝，子进程分别 38/10 次，tools 的 worker PID 正校准通过。
- `bun test src/main/process-fence-engine.test.ts`：7 pass；`bun test src/main/process-fence-config-fence.test.ts`：1 pass。
- 共享宿主最终接线后 `bun test src/main/engine-cases.test.ts`：26 pass，含 11 条包生命周期子例与 last-good 命令停用/恢复。
- 六文件固定守卫（old-name/local-gate-parity/write-sites/execution-file-sites/north-star-drift-metrics/fixture-identity）：61 pass；authority registry：5 pass；适配器真实夹具读方：180 pass。
- core/ext/ui-mac/util 各自 `bun run typecheck` exit 0：2096 files/2 projects、1391、2112、119；`bash scripts/north-star-guard.sh` exit 0；`git diff --check` exit 0。
- Major 一次性内核证据 `bun /tmp/s14-audit-legacy-c1.ts`：Electron 42.3.3，L 下 12 个现行/历史名称共 24 次 read/write 全部 EPERM，凭据表为空；去掉 C1 的同脚本 24 次全部成功。只用临时合成值，不碰 owner 数据。

最终 `affected-tests --list` exit 0，scope：`all tests: .gate-tests changed (gate or declared global input)`，785 个 PR 层文件。去掉本票临时接管的上游 runner，保留既有 codepuppy-* runner；新增动态编译/读盘依赖声明仍使本 PR 选择全量 PR 层，不改变其它 PR 的默认范围。本轮未跑 full gate、未重复全仓 affected run。

AC-01/V1、AC-02/V3、AC-03/V2/V4、AC-05/V8、AC-06/V7 的原迁移与负臂证据保持；AC-04/V5/V6 现在由上述 S9 真内核场景与既有 Core 双臂/false 字面量证据闭合。四项审计发现均已处理。本轮新增范围限于三份自有 Core 测试、17 份授权重采样本及真实围栏夹具/冲突调用链；没有修改新生产架构、依赖、迁移 ID 或 owner 决策。

收口补充：真实网络栈 `bun test src/main/net-failure-real-stack.test.ts` 5 pass；路径/凭据/启动参数/SQLite 的七个直接相关文件 180 pass；最终 server 文件 63 pass / 1 个既有 skip；最终六文件守卫再次 61 pass，文档索引 exit 0。上述均为修复后实际结果，不包含被终止的诊断运行。约 50 分钟的本轮工作（含收尾 origin 增量）限于六项指令；17 份样本的生成差异单独提交 `6a0db32142`。截至本节，本轮审计项及 V5 无未解项；未执行 push、PR 或 PR merge。

收尾时共享 origin/alpha 前进到 `4f24d0f2c8`（Kernel revision 3 的可选 presentation 与 requiredKernelRevision），已用 `ce72f03c9b` 干净合并；不涉及 S14/S9 接线。Kernel 两个变更测试文件 26 pass，四包 typecheck 再次 exit 0，fixture identity 5 pass、north-star exit 0。引擎运行时依赖闭包未变，无须再改或重采夹具身份。最终状态 DONE：本轮六项全部完成，原三个 V5 缺口已闭合。

### 2026-11-30 ship gate 三个旧测试宿主收尾

按编排器对 `4464d17c7f` 的定向退回，仅修正三个旧测试文件及其宿主契约，不改变 S14 生产行为：

- `reload-coordinator.test.ts` 仍以实际 main watcher 与真实 Core normalizer 验证「发出 reload 前同步刷新」，改读用户 last-good 层，并断言用户命令未混入 factory 层。仓库代码唯一失效的 `writeExplicitConfig` import/call 已移除；历史设计文档中的旧名称不作改写。
- `community-excel-retirement.test.ts` 的四个旧断言改为同时保留 standalone home 与 XDG 文件的原始 bytes，包括 malformed 输入和退休环境变量存在的分支；Code Puppy 自身的配置叶/收据仍按实际 teardown 验证。测试的 G 与 standalone XDG 不再共用目录。生产函数经 `removeMcpLeafCopiesUnlocked` → `legacyConfigPaths` 只枚举 Code Puppy truth 与 `EngineStoragePaths.config/opencode.json`，未发现 standalone 写入；仅纠正本函数注释。
- `ext-package-detail-wiring.cases.ts` 的宿主缺少 main 存储所有者初始化，实际安装中的配置消费者在结果返回前因 `engine storage paths have not been initialized` 抛错；通过现有 `configureMainEngineStorage` 与 `engineGlobalConfigDirectory` 初始化实际测试 U/G。单独失败安装用例即转绿，随后所有 15 个 renderer 子进程用例通过；无放宽断言、轮询或用例计数。

上述均保留原 integration 层与既有 host/import 依赖，不增加用例、全局声明或选择器规则。最初指定三文件命令复现 `28 pass / 6 fail / 1 error`；修改后验证：

```text
bun test --cwd packages/ui-mac src/main/reload-coordinator.test.ts src/main/community-excel-retirement.test.ts src/renderer/subprocess-cases.test.ts
45 pass / 0 fail / 203 expect() calls，exit 0（18 个隔离 renderer hosts 均通过）
bun test --cwd packages/ui-mac ./test-component/ext-package-detail-wiring.cases.ts
15 pass / 0 fail，exit 0
bun test --cwd packages/ui-mac src/main/engine-explicit-config.test.ts
7 pass / 0 fail，exit 0
bun run --cwd packages/ui-mac typecheck
No type errors in 2,112 files，exit 0
rg -n 'writeExplicitConfig' packages/
零命中（rg exit 1）；全仓其余命中仅为历史设计/计划文本，无失效代码引用
git diff --check
exit 0
affected-tests --list
exit 0；all tests: .gate-tests changed (gate or declared global input)
785 个 PR 层文件；为本分支此前 .gate-tests 改动导致的范围，本次未改变声明、未跑 full gate。
```

额外文件仅为 `community-excel-retirement.ts` 的现状注释与本计划的验证记录；无新增模块或设计偏差。已核 Codex / GPT-6；本轮未 push、开 PR 或 merge。
