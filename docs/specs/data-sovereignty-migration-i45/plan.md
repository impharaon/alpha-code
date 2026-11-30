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
