---
id: DESIGN-plugin-package-v2-and-config-4layer
title: 单一插件包格式、单一包账本与桌面四层数据布局 技术设计
summary: 桌面 userData 收成四层(settings.json / config.jsonc / credentials/ / state+cache+runtimes),凭据只进 credentials/ 且不再有明文登录令牌;21 套扩展存储收成主进程独占的一份 SQLite WAL 账本 state/packages.db 加按内容寻址的只读包目录,安装 / 更新 / 启停 / 卸载各是一次真事务;插件包格式 = 现有 PluginPackage 文法整体迁入 @codepuppy/kernel 并升为 PluginPackageV2,适配器随迁;alpha-web 只发一份按现有签名链签的 PluginPackageV2 目录,经 vendored 内核校验,不再钉 alpha-code 主进程源码
kind: tech-design
status: approved
spec: "spec.md"
spec_version: 1
review:
  rounds: 2              # 第 1 轮 REVISE(6B/4M/4m,eb6e97c656);第 2 轮聚焦复审 REVISE(4B/3M/5m,0faf7e5644),本版逐条处置,待复核
  reviewed_sha: "0faf7e5644"
  verdict: ""
owners: [owner]
last_reviewed: 2026-11-30
---

# DESIGN-plugin-package-v2-and-config-4layer｜单一插件包格式、单一包账本与桌面四层数据布局 技术设计

只写决定。文件清单、提交顺序与测试由各实现 lane 的 plan.md 写。§3、§7 已退役,编号不复用。

## 1. 基线

- Spec:[SPEC-plugin-package-v2-and-config-4layer v0](spec.md)（draft，待 owner 批准），覆盖安装生命周期、四层配置与 R1 首启结果；本设计保持 `status: draft`。授权来源
  [impharaon/alpha-work:INT-mcp-and-plugin-platform @9fdabe4](https://github.com/impharaon/alpha-work/blob/9fdabe47be64653985081d9946738babeac25492/docs/intents/INT-mcp-and-plugin-platform.md)
  I-08、I-10 与 [impharaon/alpha-work:INT-unified-config @9fdabe4](https://github.com/impharaon/alpha-work/blob/9fdabe47be64653985081d9946738babeac25492/docs/intents/INT-unified-config.md)
  I-05(owner 2026-11-30 U-02「批准」;I-05 原文「仅确认意图方向,待后续立规格/工单」)。规模 L。
- 覆盖:I-05 四层布局、原子写 + `0600`、凭据与普通配置物理隔离、不再明文落 `refreshToken`;I-08 单一 IR、薄适配器、单一账本取代
  21 套存储与 `ext-transaction.ts` / `tx.lock` / CAS GC、卸载走事务;I-10 alpha-web 目录契约四合一、消费同一校验器、废除 8 读方钉死。
- 不覆盖(相邻、各自另有设计):I-09 主进程直推 `ExtensionRuntimeSnapshot` 与统一沙盒派生器;I-06 OpenCode JS/TS 运行时插件的装载与四道护栏
  的执行(本设计只给它们在 IR、账本与 sidecar→主进程上报通道里的表示,§4.2 / §4.3 / §4.5);I-05(MCP 平台意图)三生态转换规则本身;
  impharaon/alpha-work:INT-unified-config I-02 端点注册表。
- 背景:审计 [Scope 16 §3](https://github.com/impharaon/alpha-work/blob/7ecd2f3af66eb188620352328d0967dba66b1eb3/governance/audits/2026-11-30-full-portfolio/scope-16-mcp-plugin-ecosystem-audit.md)、
  [Scope 13 H-7/H-8/H-9/M-3](https://github.com/impharaon/alpha-work/blob/7ecd2f3af66eb188620352328d0967dba66b1eb3/governance/audits/2026-11-30-full-portfolio/scope-13-unified-configuration.md);
  ADR-019、ADR-028、ADR-040、ADR-044、ADR-048;已批设计 DESIGN-stored-credentials-fence、DESIGN-engine-config-fence、
  DESIGN-upgrade-extension-manifest、DESIGN-upgrade-bootstrap-config(本设计与它们的交界与改动逐条在 §10)。
- 本版是第 2 轮审查后的修订:第 1 轮 finding B1–B6 / M1–M4 / m1–m4 与第 2 轮 finding R2-B1–B4 / R2-M1–M3 / R2-m1–m5 及跨设计对齐一条,处置逐条在 §10 下表。
- 已裁决的长期决定登记在 [ADR-052](../../../.claude/rules/adrs/ADR-052-plugin-package-v2-and-config-4layer.md)；桌面独立身份、会话迁移与源保留边界由 [ADR-053](../../../.claude/rules/adrs/ADR-053-data-sovereignty-independent-roots.md)及 [S14 设计](../../design/data-sovereignty-migration-i45.md)持有。ADR accepted 不代替规格批准或实现证据。

## 2. 地面真相

源码基线 `alpha` @ `a628288895`(本分支的父);I-57 相关事实另读 `origin/alpha` @ `ce806350d1`(P-18);alpha-web @ `d385197`(只读)。

- **P-01 userData 已按渠道隔离。** `index.ts:517-520`:`app.setPath("userData", join(app.getPath("appData"), appId))`(测试经 `onboardingTestRoot`
  另设);`appId` 每渠道不同,因此三环境的 `<userData>` = `<appData>/<appId>`,互为兄弟、天然隔离。`index.ts:506-507` 设的是**显示名**
  `APP_NAMES[CHANNEL]`,不参与路径 —— 测试不得按 `APP_NAMES` 拼 `<userData>`。单实例锁在 `index.ts:597`。
- **P-02 今天有两套根。** ① `<userData>`:名字唯一来源 `user-data-layout.ts:4-27`(23 项)+ electron-store 文件 `opencode.settings` /
  `opencode.updater` / `default.dat`(`store-keys.ts`)+ 前端通用 store(`opencode.global.dat`、`opencode.workspace.*.dat`、`opencode.draft.*.dat`,
  经 `store.ts:12-23` 的 `getStore(name)`,`cwd = userData`)+ `remote-catalog.json`(`remote-catalog.ts:150`)+ 目录通道状态文件
  (`catalog-channels.ts:731` `writeState(userDataPath)`)+ `chat-archive-cursor.json`(`index.ts:1141`)。② `<appData>/codepuppy-state`
  (`codepuppy-environment.ts:72-77`):见 P-15 的完整居民清单。第二套根存在的理由之一是「引擎写不到」(`custom-provider-truth.ts:6`),
  因为 `<userData>` 属围栏可写集 W3(DESIGN-stored-credentials-fence P-06),靠两张拒绝清单开洞:CF(`process-fence-profile.ts:124`
  `configFenceLocations`,拒写)与 C1(`codepuppy-secret-files.ts:216-228` `credentialStores`,拒读写)。
- **P-03 凭据明文面。** `codepuppy-auth.ts:204-210`:safeStorage 可用时写 `{ v: 1, enc }`,不可用时以 `{ v: 1, plain }` 明文写登录凭据
  (含 30 天 `refreshToken`),两者都是裸 `writeFileSync`;`savePkce`(`codepuppy-auth.ts:532-537`)也是裸写。`shell-env-cache.ts:88` 以裸
  `writeFileSync`、默认 umask 写整份 shell 环境。审计 H-9 另列 7 处裸写(`codepuppy-byok-keys.ts:69`、`codepuppy-endpoints.ts:124`、
  `remote-catalog.ts:391`、`codepuppy-migrate.ts:146`、`engine-explicit-config.ts:108,357`、`catalog-channels.ts:733`;审计引用,未逐行复测)。
- **P-04 原子写原语已存在,但改名原语不刷盘内容。** `ext-atomic-fs.ts:93` `writeFileAtomicSync(file, data, { mode })`:同目录 tmp → fsync →
  rename → fsync 父目录。`renameAtomicSync`(`:104-108`)只 rename + fsync 目的父目录,**不** fsync 被移动树内的文件与子目录;
  `fsyncFileSync`(`:58`)与 `fsyncDirTreeSync`(`:116`)已存在。
- **P-05 卸载走不了事务的根因是两把非重入锁。** `ext-package-uninstall.ts:29-36`:事务引擎持 bundle 锁(`ext-bundle-lock.ts:59-60`,`ext-tx/tx.lock`)
  跑 `removeArtifacts`,agent 与 MCP 的配置删除内部再取 `withConfigWriteLock` ⇒「config busy」;于是卸载绕开 journal,先删盘再去账。
  两把锁都源于「安装器往 JSONC 配置里写条目」。
- **P-06 引擎看到已装扩展的唯一通道是主进程合成的显式文件。** `engine-explicit-config.ts:1-25`:OpenCode 2 只有一个显式槽,主进程把用户
  `codepuppy.jsonc` 与出厂层合成一份写进 `<userData>/codepuppy-engine-config/`(CF 拒写),引擎自己的显式文件监听(`packages/core/src/config/watch.ts`)
  重载;技能允许集变化靠 `engine-explicit-config.ts:201` 的 100ms `fs.watchFile` 轮询。安装器把装上的 agent / command / mcp 条目直接写进用户
  `codepuppy.jsonc`(如 `ext-package-tx-builders.ts:114-127`、`ext-install-planner.ts:1341`)。
- **P-07 主进程能直接用 SQLite,无新依赖。** `electron@42.3.3`(`packages/ui-mac/package.json:81`)内嵌 Node 24;引擎在同一运行时里用 `node:sqlite`:
  `packages/core/src/database/sqlite.node.ts:1` → `@effect/sql-sqlite-node@4.1.0`(`dist/SqliteClient.js:34` `import { DatabaseSync } from "node:sqlite"`);
  上游桌面主进程同样直接用(`packages/desktop/src/main/storage/database.ts:1`)。`node:sqlite` 是 Node 内置,macOS / Windows 同一份。
- **P-08 WAL 读者需要写 `-shm`。** SQLite WAL 模式下读连接要能写 `-shm` 共享内存文件;围栏内进程对 `state/` 拒写(§4.6)时,sidecar
  无法以 WAL 方式打开同一个库。这是 §4.5「sidecar 永不打开 packages.db」的直接原因(SQLite 文档 `wal.html` §「Read-Only Databases」;推断,未在围栏内实测)。
- **P-09 签名链已是 TUF 简化版。** alpha-web `contracts/catalog-channels/CONTRACT.md`:trust / snapshot / channel 指针 / advisories 四类文档,
  ed25519 签精确字节,`sequence` 防回滚、`expires` 防冻结,R1–R14 拒绝矩阵两端执行,snapshot 钉集合一致性。与本设计直接相关的三条:
  R6 `target.catalogVersion` 低于 last-known ⇒ 拒;R7 同 `catalogVersion` 不同 `sha256` ⇒ 拒;R9 载荷内 `version` ≠ `target.catalogVersion` ⇒ 拒装
  (`CONTRACT.md:65-68`)。
- **P-10 8 读方钉死仪式的来源。** alpha-web `contracts/extension-package/CONTRACT.md` §Host contract pin:编译器、生成物与每次构建钉
  alpha-code 的 `packages/ui-mac/src/shared/host-extension-package-contract` 聚合 SHA-256 与 producer commit,需要两个 alpha-code checkout
  验字节;`scripts/lib/host-asset-parsers.mjs` 引用 alpha-code 主进程模块。依赖方向是「alpha-code 宿主文法 → alpha-web 编译 → alpha-code 再 vendor 回去」的环。
- **P-11 `@codepuppy/kernel` 不存在。** `ls packages` 无此包;`git ls-tree origin/dev packages/` 无 `kernel`。north-star 守卫的自有包清单在
  `scripts/north-star-guard.sh:105` `CODEPUPPY_OWNED_PACKAGES`(ADR-044:声明的包若在上游镜像存在则守卫自红)。
- **P-12 已批「登记集合」尚未实现。** DESIGN-upgrade-extension-manifest §4.1 的 `CodePuppyExtensionSet` 落点 `packages/ext/src/codepuppy-extensions/`
  不存在。本设计因此不依赖它(§4.5)。
- **P-13 凭据表按首段认连接器。** `codepuppy-secret-files.ts:303-304`:`connector-by-server` 存放点里的文件须至少两层,`use = { kind: "connector",
  server: rel[0] }`;`codepuppy-credentials.ts:77`(util)只在 `entry.use.server === 正在装载的 MCP 服务器名` 时代入,`:145` 同规则用于引擎配置装载。
  现行 MCP 密钥落 `<mcpSecrets>/<server>/v-<hex>/<VAR>`(`codepuppy-mcp-secrets.ts:25`)。包级敏感选项也写在同一存放点,`server = graph.root.name`
  (`plugin-package-config.ts:102-110,153`)—— 与同名 MCP 服务器共用命名空间。ext 读包密钥按**精确路径**查进程内表、不看 `use`
  (`codepuppy-credentials.ts:125-133` `codepuppyCredential`;`plugin-package-hooks.ts:149-150`)。
- **P-14 围栏「末条胜出」,`<userData>` 下有必须围栏内可写的运行目录。** profile 先渲染放行(含 W3 `<userData>`)、再渲染 CF、最后渲染 C1
  (`process-fence-profile.ts:444-445`)。文档运行时只把程序目录 `document-runtime/libreoffice/` 拒写(`server.ts:461-467`,#1759 RT2;
  `document-runtime.ts:27-31`),每次校验在 `document-runtime/jobs/<uuid>` 写作业(`document-runtime.ts:73`),Python 宿主在其目录下建 `jobs/`
  (`document-python.ts:128`)。连接器子进程的 `TMPDIR` / `XDG_CACHE_HOME` / `XDG_DATA_HOME` / uv 目录与首方缓存都在 `connector-runtime/` 下
  (`connector-launchers.ts:178-190`)。`$CODEPUPPY_ENV_FILE` 是 CF-4 的一条(`process-fence-profile.ts:135,145`)。
- **P-15 `codepuppy-state` 的完整居民。** 每环境 `env/<env>/`:`codepuppy.jsonc`、`installs.json`、`skills-enabled.json`、`ext-store/`、`ext-tx/`、
  `plugins/`(`ext-fs-installer.ts:902`)、`automations/`(`codepuppy-automations.ts:16-17`)、`governance.json` 与 `governance-materialized.json`
  (`codepuppy-builtin-policy.ts:63-64`)、`instructions/` 与 `ecosystem-import.json`(`ecosystem-import.ts:162,207`);base 下按环境分文件:
  `mcp-servers/<env>.json`、`custom-providers/<env>.json`、`project-trust/<env>.json`、`fence-workspaces/<env>.json` 与 `<env>-write-locations.json`
  (`process-fence-workspaces.ts:51-62`)、`endpoint-route/<env>`(`codepuppy-endpoints.ts:198-202`,以 `{file:}` 交给引擎)、
  `connector-config/<env>/<name>/<ver>` 与 `connector-secrets/<env>/<name>/<ver>`(`official-connector-resources.ts:92-93`)、
  `egress-grants/sites.<env>.json`(记住的出网站点,`egress-grant-truth.ts:16-17`)与 `egress-grants/passes.<env>.jsonl`(出网放行记录,追加写,
  `network-egress-passes.ts:8`)—— 二者主进程独占(`egress-grant-records.ts:1,10-37`,经 `index.ts:1033-1034` 挂入;读端 `egress-grant-truth.ts`
  零写盘,写端 `egress-grant-truth-write.ts`);跨环境共享 `cas/`。另有读者按 base 直接拼路径:`official-connector-recipes.ts:48-52` 读
  `fence-workspaces/<env>.json`、`codepuppy-credential-table.ts:25` 用 `codepuppyGlobalRoot()`。启动时一次性预建 `env/{dev,prod,beta}` 三个目录
  (`codepuppy-environment.ts:174,256-262`)。
- **P-16 统一插件包文法已存在。** `shared/host-extension-package-contract/plugin-package.ts:161` `PluginPackage`(`codepuppy.plugin-package.v1`):
  `Entry`(`:115`)覆盖 skill / command / agent(带 `Invocation`,`:43`)、stdio 与 http/sse MCP(`timeouts`、`forwardEnvironment`、`floatingVersion`、
  `oauth: false | LoginNeed`)、hook(`matcher` / `if` / `timeoutSeconds` / `onFailure` / `order` / `scope`,`:84`)、monitor(`when`)、lsp
  (`LanguageServer` 含 `env` / `settings` / `initializationOptions`,`:98`)、output-style;值是带绑定的 `Text`(`pluginRoot` / `skillDir` / `projectDir` /
  `pluginData` / `secret` / `option` / `environment`,`:33`);`secrets: SecretNeed[]`、`options`、`materialization: "copy"(tree + treeDigest) | "link"`;
  `pluginTreeDigest` 用 `node:crypto`(`:4,198-204`)。`packages/ext/src/` 有 10 个非测试文件直接 import 该目录(`grep -rln host-extension-package-contract packages/ext/src | grep -v test`)。
  OpenCode 2 装插件接受绝对路径或 npm 规格(`packages/core/src/plugin/module.ts:107-113`)。包 id 规则 `^[a-z][a-z0-9-]{0,31}:[a-z0-9][a-z0-9._-]{0,127}$`
  (`codepuppy-package-envelope-v1.schema.json:29`)。
- **P-17 ext 运行期读盘真源。** `plugin-package-hooks.ts:134-153`:按包读 `ext-store/<key>/{current.json, plugin-settings.json}`、`skills-enabled.json`,
  各挂 100ms `watchFile`;language / skills / invocation / styles 同形。
- **P-18 凭据写盘后有回执推送(I-57)。** `origin/alpha` @ `ce806350d1`(本分支尚未包含):`sidecar-credentials.ts` 增 `credentialStoreWritten()`
  (主进程按当前磁盘建整表、带 `revision` 推给 sidecar)与 `credentialsPublished()`(等 sidecar 回执 `credentials.published`);`ext-ipc.ts` 的保存包密钥
  在返回前 `await credentialsPublished()` —— 保存返回时新凭据已在 sidecar 进程内表里。
- **P-19 BYOK 与钥匙串迁移的现行语义。** `codepuppy-byok-keys.ts:60-70`:safeStorage 不可用 ⇒ 拒存;`:194-207` 拒存时回滚内存(fail-closed)。
  `keychain-name-migration.ts:20-21` import `naming-migration` 与 `naming-migration-journal`,仅由 `index.ts:619-666` 调用。
- **P-20 端点与自定义节点的现行形状。** `CodePuppyEndpoints` 五键 `web / platform / account / cloud / mcp`(`codepuppy-endpoints.ts:34-41`);
  `CustomProviderRecord` 含 `compat` 与 `imageInput`(`custom-provider-truth.ts:41-49`)。
- **P-21 alpha-web 发布链的两处硬约束。** ECS 远端没有 `node_modules`,只收 3 个文件 `deploy/catalog-switch.mjs`、`scripts/lib/catalog-intake-core.mjs`、
  `scripts/lib/catalog-channels-core.mjs`(`scripts/catalog-publish.mjs:50`),`catalog-switch.mjs:28` 从 intake-core import `canonicalJsonBytes`;
  发布前比对已发布集合,任一已发布路径在候选里缺失 ⇒ `E_IMMUTABLE_REMOVED`(`scripts/lib/catalog-publish-core.mjs:204`)。
- **P-22 凭据引用判定按身份命中,单文件存放点靠文件自身的 `dev:ino`。** `credentialReferenceGuard`(`process-fence-plan.ts:647`)的判定集 =
  每条存放点规则路径的 `dev:ino` ∪ 调用方交入的 `fileIdentities`;对候选路径取 realpath 后逐级向上比对。工作区里指向一个单文件存放点
  (今天 `codepuppy.env`)的**硬链接**没有任何祖先落在存放点下,只能靠该文件自己的 `dev:ino` 命中 —— 今天它是规则路径本身。
  `connectorCredentials`(`package-mcp-activation.ts:226-235`)以 `readCredentialTable` 收集的读表文件身份作 `fileIdentities`。
  判据 `process-fence-credential-stores.test.ts:53-81`(硬链接到 `codepuppy.env` 与到目录存放点内文件均判 true)。
- **P-23 identity / behavior 由 sidecar 写。** `codepuppy-config-injection.ts:235` 在 `injectCodePuppyConfig` 内 `fs.writeFileSync` 写
  `<userData>/codepuppy-{identity,behavior}.md`;调用点 `sidecar.ts:327`,而 `sidecar.ts` 顶层 `getParentPort()`,即 sidecar 进程。
- **P-24 ext 运行期还读包级的四样东西。** `installed.description.provider` / `.name`(`plugin-package-hooks.ts:84-85`,claude-code 指令命名)、
  逐条目的引擎名 `installed.hostNames[entry.id]`(`plugin-package-hooks.ts:248,355`、`plugin-package-skills.ts:43,51`、`plugin-package-invocation.ts:81`,
  今天来自 `ext-store/<key>/current.json` 的 `hostNames`)、选项定义 `description.options`(`publicPluginOption`,`installed-plugin-settings.ts:34-39`,
  调用于 `plugin-package-hooks.ts:399`)与选项值 `PluginOptionValues = Record<string, string | number | boolean | { secret: string }>`
  (`installed-plugin-settings.ts:7`;敏感选项存 `{ secret }` 占位,值只经 `secretRefs` 取,`plugin-package-hooks.ts:150`)。

## 4. 接口契约

### 4.1 `<userData>` 四层布局与旧文件去向

`<userData>` 即每渠道一份的 Electron userData(P-01)，独立身份取 S14 §4.1 的 U。S14 先把有资格的旧桌面来源复制到新 U，本节布局转换与清理只操作新 U 内副本；旧共享桌面根、旧会话源库及 S14 原始一致快照保留。`<appData>/codepuppy-state` 的扩展存储按 R2/§5 分渠道退役，居民去向在下表。

```
<userData>/
  settings.json          L1 用户偏好与应用级设置   UserSettingsV1(§4.4)      主进程写;CF 拒写
  config.jsonc           L2 能力配置(用户手写)    CodePuppyConfigV2(§4.4)   用户 / 主进程写;CF 拒写
  credentials/           L3 凭据(目录 0700,文件 0600)  §4.7                仅主进程;C1 拒读拒写
    auth.json  pkce.json  byok-keys.json  codepuppy.env
    secrets/                          凭据表 inline 来源
    mcp/<server>/<txId>/<secretId>    凭据表 connector-by-server 来源(rel[0] = 引擎 MCP 服务器名,P-13)
    packages/<packageKey>/<txId>/<secretId>   凭据表 package-by-key 来源(§4.7)
    connectors/<name>/<version>/      官方连接器密文(不进凭据表)
  state/                 L4 应用自写状态(不手改;丢了等于丢「装过的东西 / 界面记忆」,不丢配置与凭据)   CF 拒写
    packages.db(-wal,-shm)            单一包账本(§4.3)
    packages/<hex>/                   按内容寻址、只读的已装包目录
    staging/<txId>/                   事务暂存(§5)
    engine/                           主进程写给引擎 / sidecar 读的文件:显式配置、模型底表、behavior / identity、
                                      runtime-snapshot.json(§4.5)、instructions/、endpoint-route、governance-materialized.json
    connectors/<name>/<version>/      官方连接器配置
    automations/                      自动化任务(文件形状不变)
    fence/                            workspaces.json、write-locations.json(形状不变)
    custom-providers.json             自定义节点记录(§4.4)
    egress/                           sites.json(记住的出网站点)、passes.jsonl(出网放行记录,追加写);形状不变,主进程独占
    ecosystem-import.json             生态导入一次性标记(形状不变)
    ui/<storeName>                    前端通用 store(IPC 名不变)
    app.json                          AppStateV1:一次性标记与待取回的云任务(§4.4)
    backups/                          DB 安全带备份
  cache/                 L4 缓存:任何时刻可删,下次自动重建   CF 拒写
    catalog/  models/  endpoints-discovered.json  shell-env.json
  runtimes/              L4 随需下载的运行环境(可重建)。围栏:只拒写程序目录,作业与临时目录围栏内可写(§4.6,P-14)
    pinned-files/                     CF 拒写
    connector-launchers/              CF 拒写
    document-runtime/libreoffice/     CF 拒写(#1759 RT2 既有机制,只换路径)
    document-runtime/jobs/ 与其余      围栏内可写
    connector-runtime/(含 first-party-cache/)   围栏内可写
  根下保留、本设计不动:Crashpad/(C1 照旧)、logs/、Partitions/ 与其它 Electron 自有项、engine-scratch-cwd/、package-managers/、
  opencode/(引擎 W3 锁)、chat-archive-cursor.json
```

旧 → 新。「删」= 新版本首次启动由 §5 的一次性清理删除（受上文 S14 源保留边界约束）；R1 已选 1A，表中 1B 仅为历史方案对照，不是实现分支(§10 R1)：

| 旧位置 | 去向 |
| --- | --- |
| `default.dat` 的 `settings.v3` | `settings.json` `.ui`(值形状 = `shared/settings-adapters.ts:2` `CodePuppySettings`,权威不变);旧文件删 |
| `opencode.settings` 的 `defaultServerUrl` / `wslServers` / `pinchZoomEnabled` | `settings.json` `.desktop`;旧文件删 |
| `opencode.settings` 的 `codepuppyCloudScheduleLastPull` / `codepuppyNewLayoutSeeded` / `codepuppyCustomAgentsSeeded` / `codepuppyCloudPendingRuns` | `state/app.json`;旧文件删 |
| `opencode.updater` | `settings.json` `.updater`;旧文件删 |
| `opencode.global.dat`、`opencode.workspace.*.dat`、`opencode.draft.*.dat` 等前端通用 store | `state/ui/<同名>`;旧文件删 |
| `codepuppy-endpoints.json`(端点钉选) | `settings.json` `.endpoints`;旧文件删 |
| `codepuppy-discovered-endpoints.json` | `cache/endpoints-discovered.json`;旧文件删 |
| `codepuppy-live-models.json`、`codepuppy-byok-catalog.json`、`codepuppy-applied-catalog.json` | `cache/models/`;旧文件删 |
| `remote-catalog.json`、目录通道缓存 | `cache/catalog/`(载荷字节);序号、版本与指针摘要进 `packages.db` `channel_state`;旧文件删 |
| `codepuppy-shell-env.json` | `cache/shell-env.json`(0600);旧文件删 |
| `codepuppy-engine-config/`、`codepuppy-behavior.md`、`codepuppy-identity.md` | `state/engine/`;旧位置删。identity / behavior 今天由 sidecar 写(P-23),而 `state/` 在 CF 里拒写:二者改由**主进程**在拉起 sidecar 之前写好(与 S14 的 I-45 同一方向),搬路径与改写方是同一个改动,不得分开落地 |
| `pinned-files/`、`connector-launchers/`、`connector-runtime/`(其下 `first-party-cache/` 随之,`connector-launchers.ts:186`)、`document-runtime/` | `runtimes/<同名>`;旧位置删 |
| `codepuppy-db-backups/` | `state/backups/`;1A 改名 / 1B 删 |
| `codepuppy-surfaces.json` | `state/app.json` `.surfaceFailures`(REQ-089 后仅脱敏故障诊断);旧文件删 |
| `codepuppy-auth.json` | `credentials/auth.json`;1A:仅当内容为 `{ v: 1, enc }` 时改名,`plain` 形态删;1B 删 |
| `codepuppy-byok-keys.json` | `credentials/byok-keys.json`;1A 改名(格式不变)/ 1B 删 |
| `codepuppy.env` | `credentials/codepuppy.env`;1A 改名 / 1B 删 |
| `codepuppy-pkce.json` | 删(握手临时值) |
| `codepuppy-secrets/`、`codepuppy-mcp-secrets/` | 删;新位置 `credentials/secrets/`、`credentials/mcp/`、`credentials/packages/` 随新装写入 |
| `codepuppy-connections/records.json` | `packages.db` `connections`;旧位置删 |
| `chat-archive-cursor.json` | 不动(根下保留) |
| `codepuppy-state/env/<env>/codepuppy.jsonc` 中用户手写部分 | `config.jsonc`;安装器写进去的 agent / command / mcp 条目不再存在于任何配置文件(§4.5);旧根删 |
| `codepuppy-state/env/<env>/{installs.json, skills-enabled.json, ext-store/, ext-tx/, plugins/}`、`codepuppy-state/{cas/, mcp-servers/, project-trust/}` | `packages.db` + `state/packages/`;CAS GC 调度与 worker 退役;旧根删 |
| `codepuppy-state/env/<env>/governance.json` | `packages.db` `builtin_governance`;旧根删 |
| `codepuppy-state/env/<env>/governance-materialized.json` | `state/engine/governance-materialized.json`(读者不变,只换路径);旧根删 |
| `codepuppy-state/env/<env>/automations/` | `state/automations/`(文件形状不变);旧根删 |
| `codepuppy-state/env/<env>/instructions/`、`ecosystem-import.json` | `state/engine/instructions/`、`state/ecosystem-import.json`(形状不变);旧根删 |
| `codepuppy-state/fence-workspaces/<env>.json`、`<env>-write-locations.json` | `state/fence/workspaces.json`、`state/fence/write-locations.json`(形状不变);旧根删 |
| `codepuppy-state/endpoint-route/<env>` | `state/engine/endpoint-route`(仍以 `{file:}` 交给引擎);旧根删 |
| `codepuppy-state/custom-providers/<env>.json` | `state/custom-providers.json`(§4.4);旧根删 |
| `codepuppy-state/egress-grants/sites.<env>.json`、`passes.<env>.jsonl` | `state/egress/sites.json`、`state/egress/passes.jsonl`(形状不变;读写方仍是 `egress-grant-{truth,truth-write,records}.ts` 与 `network-egress-passes.ts`,只换路径来源为 `layoutPaths`);旧根删 |
| `codepuppy-state/connector-config/<env>/…`、`connector-secrets/<env>/…` | `state/connectors/…`、`credentials/connectors/…`;旧根删 |
| `<project>/.codepuppy/installs.json` | `packages.db`(项目作用域行,§4.3);旧文件删(该项目首次被打开时) |
| `<project>/.codepuppy/codepuppy.jsonc` | 不动(用户 / 仓库所有);安装器只在其中维护本账本投影出的条目(§4.5) |
| 引擎数据目录(会话库、`auth.json` 处置等) | 由 S14 §4.3/§5 一次复制至独立根并保留源；ADR-053 局部取代 ADR-047 的共享根后果，不由本设计清理 |

路径的唯一来源:`user-data-layout.ts` 改为导出四层路径函数 `layoutPaths(userDataPath): LayoutPaths`(字段与上树一一对应,含上表「根下保留」
各项的名字,供一次性清理与 `data-clear` 判定),仍保持零依赖(其 AC8 不变)。任何模块不得自行拼上述路径。`codepuppy-environment.ts` 退化为
「本进程是哪个环境」(由渠道决定),不再建任何目录;`codepuppyGlobalRoot()` / `casBaseRoot` / `resolveCodePuppyStateBase()` 的全部调用方
(含 P-15 末尾两个直接拼路径的读者)改用 `layoutPaths`。

### 4.2 `PluginPackageV2`(`@codepuppy/kernel`,新包 `packages/codepuppy-kernel/`)

内核是纯 TS:零运行时依赖,不 import `node:*`、Electron、`@opencode/*`;ui-mac 主进程、`packages/ext`、alpha-web 三方共用同一份字节。

**IR 不另造**:`PluginPackageV2` = 现行 `PluginPackage` v1(P-16,`plugin-package.ts:161`)连同它的全部子类型(`Source`、`TreeNode`、`LinkedNode`、
`Text`、`PluginOption`、`McpTimeouts`、`Invocation`、`SecretNeed`、`LoginNeed`、`Hook`、`JsonTemplate`、`LanguageServer`、`Entry`、`PluginDefaults`、
`Diagnostic`、`MarketplaceEntry`)原样迁入内核,只做下列增量。现行 `decoder.ts` / `plugin-conversion.ts` 的解码与转换逻辑随迁;迁后
`host-extension-package-contract/` 删除(§8 lane C,排在 lane D 之后)。

```ts
export const KERNEL_REVISION = 3            // 每次给 PluginPackageV2 / 目录加字段或枚举值 +1;只增不减

export type PackageId = string              // 沿用 codepuppy-package-envelope-v1.schema.json:29 的 pattern(P-16)

// 增量 ①:身份、要求、来源归属、宿主代码风险。其余字段与 v1 逐个同名同型(显式列出,不用 Omit:v1 是带 materialization 判别的联合)
export type PluginPackageV2 = {
  schema: "codepuppy.plugin-package.v2"
  id: PackageId
  provider: Provider | "bundled"
  name: string; version?: string; description?: string                 // 同 v1
  source: SourceV2
  entries: EntryV2[]
  secrets: SecretNeed[]; options?: Record<string, PluginOption>; defaults?: PluginDefaults; diagnostics: Diagnostic[]   // 同 v1
  ownership: { authored: string; curated: boolean; distributed: "codepuppy" | "third-party"; supportTier: "first-party" | "curated" | "community" }
  requires: { kernelRevision: number; platforms?: ("darwin" | "win32")[] }
  risk: { hostCode: boolean }               // 有 opencode-plugin 条目 ⇔ true,解码时强制一致
} & (                                       // 同 v1(plugin-package.ts:173-176)
  | { materialization: "copy"; tree: TreeNode[]; treeDigest: Sha256 }
  | { materialization: "link"; link: { bindingId: Sha256; topLevel: LinkedNode[] } }
)

// 增量 ②:来源加一种随包形态;其余 kind(folder / git / listing / marketplace / mcp-registry / npm / created)原样
export type SourceV2 = Source | { kind: "bundled"; locator: string }   // locator = appResources 相对路径

// 增量 ③:I-06 选 B 的宿主代码条目
export type OpenCodePluginTarget =
  | { kind: "file"; entry: RelPath }                    // copy:必须是 tree 里的文件;link:相对链接根
  | { kind: "npm"; package: string; version: string }   // version = prepare 时解析出的确切版本(用户可填范围,账本只存确切值)
export type EntryV2 = Entry | (EntryBase & { kind: "opencode-plugin"; target: OpenCodePluginTarget; options?: Json })

export type KernelError = { code: KernelErrorCode; path: string; detail: string }
export type KernelErrorCode =
  | "schema" | "unknown-field" | "bad-id" | "bad-name" | "duplicate-entry" | "path-escape"
  | "missing-file" | "risk-mismatch" | "kernel-too-old" | "too-many-entries"
export function decodePluginPackageV2(input: unknown): { ok: true; value: PluginPackageV2 } | { ok: false; errors: KernelError[] }
export function canonicalJson(value: unknown): string        // = 现行 canonicalPluginJson(plugin-package.ts:204)迁入
export function sha256Hex(bytes: Uint8Array): string        // 纯 TS 同步实现(FIPS 180-4),内核唯一哈希;不用 WebCrypto(异步)也不用 node:crypto
export function pluginTreeDigest(tree: readonly TreeNode[]): Sha256   // 现行算法不变,只把 node:crypto 换成 sha256Hex
// manifestDigest = "sha256:" + sha256Hex(utf8(canonicalJson(pkg)))
```

- `LoginNeed.oauth.redirectUri?: string` 保留 MCP 的自定义 OAuth 回调地址；只接受无 userinfo、无控制字符的 HTTP(S) URL，转换与引擎投影保留到 `redirect_uri`。此可选字段不改变 `KERNEL_REVISION = 3` 或 SQLite DDL。
- 解码严格:未知键 ⇒ `unknown-field`(ADR-028 §3 照旧);`requires.kernelRevision > KERNEL_REVISION` ⇒ `kernel-too-old`,不再往下解。
  名字规则沿用现行解码器(`isExtensionName`)，PluginPackage 条目上限为 256；旧 V1 目录信封的 32 项上限不适用（R13 编排修订）。
- `hook.event` 是来源生态的事件名原文,本内核不解释(事件映射归 I-05 / I-09)。
- Revision 3 (`KERNEL_REVISION = 3`) 新增 `presentation?: PackagePresentation`，可带 `displayName`、`category`、`license`、`runtimeDep`（非空、至多 256 字符）及 `tools`（同样约束的字符串数组），拒绝未知键；导出 `requiredKernelRevision(pkg: PluginPackageV2): number`，有 `presentation` 返回 3，否则有 cloud 或 MCP `officialRecipe` 返回 2，其余返回 1。发布方用该值填写 `requires.kernelRevision` 与目录 `minKernelRevision`，不以全局 revision 代替。
- Revision 2 补齐现役一方载荷:stdio MCP 可带 `officialRecipe: "dbhub-readonly-v1"`,http/sse MCP 可带
  `officialRecipe: "github-remote-v1"`;严格沿用既有固定命令、空环境、GitHub URL/三项只读 headers、无 OAuth 与对应密钥要求,不匹配返回 `schema`。
  两种 recipe 均不接受 `timeoutMs`/`timeouts`;stdio recipe 另不接受 `forwardEnvironment`/`floatingVersion`/`cwd`。
  `EntryV2` 另含 `EntryBase & { kind: "cloud"; behavior: CloudBehaviorV1 | CloudPipelineBehavior }`:
  前者沿用 REQ-235 的表单 fields/fixed、holdUsd、upstreamData 及重名/选项/长度不变量;
  后者原样承载现用 catalog 的 pipelineKind、inputContract、budgetDefaults、budgetLimits、tier、upstreamData;
  inputContract 的 field 不重名、upstreamData 每项非空且 ≤ 500 字符、各项默认预算 ≤ 对应上限,两形均拒未知键。
- I-06 四道护栏在 IR 里只有 `risk.hostCode` 与 `opencode-plugin` 条目;护栏状态在账本(§4.3 `grants` 的 `host-code` 授权、`components.crash_count` /
  `tripped_at`),上报通道在 §4.5,执行归 I-06 / I-09。

**适配器**(同包,纯函数,不碰盘、不联网 —— ADR-040 方案 B 的纯度要求):输入沿用现行 `Capture`(P-16 `plugin-package.ts` 的 copy / link 两形)
由调用方读好后以内存形式交入,产出 `PluginPackageV2` 与 `Diagnostic[]`(映射不到的一律以诊断交出,不静默丢)。适配器集合 = 现行
`plugin-conversion.ts` 已有的 claude-code / codex / opencode / mcp-registry / skill 转换 + 新增 `bundled`(读 appResources 下的
`codepuppy-package.json`,即一份 `PluginPackageV2` JSON;主进程运行期把它解析到 `realpath(resourcesRoot())/<locator>/`,不再在启动时改写
任何已存配置,取代 `codepuppy-office-instance.ts` 等的重锚定)。`opencode` 适配器对 OpenCode JS/TS 插件产出 `opencode-plugin` 条目,
替代今天的 `native-js-plugin` 诊断;是否装载由 I-06 的授权与护栏决定。

### 4.3 `state/packages.db`(主进程独占)

**打开**(P-07):`node:sqlite` `DatabaseSync`,主进程启动时打开一次、整个进程生命周期复用。

1. `state/` 以 `0o700` 建;`packages.db` 不存在时先以 `openSync(path, "wx", 0o600)` 建空文件再关闭(umask 无关)。
2. 既有非空文件先只读检查 `PRAGMA user_version` 与 SQLite `quick_check`，在任何 WAL 写入 pragma 之前拒绝未知版本；已封存且没有 WAL 的文件用 SQLite immutable 只读连接检查，避免仅检查版本便新建 WAL/SHM；存在 WAL 时读取其中已提交的版本。未知版本与损坏文件不改写、不重建。
3. 版本可识别后打开写连接，再校验版本并配置 `PRAGMA journal_mode=WAL; synchronous=FULL; foreign_keys=ON; busy_timeout=5000;`；版本 0 ⇒ 建表并置 1。
4. 建表提交之后、以及每次打开时:对 `packages.db`、`-wal`、`-shm` 中存在者 `chmod 0o600`。

```sql
-- user_version = 1
CREATE TABLE packages (
  pkg             INTEGER PRIMARY KEY,                       -- 行身份,只在库内使用
  package_id      TEXT NOT NULL,
  scope           TEXT NOT NULL CHECK (scope IN ('global','project')),
  scope_key       TEXT NOT NULL,                             -- global:'';project:sha256(realpath(project))
  project_path    TEXT,                                      -- project 时必填:安装时的 realpath(显示 + 移动后 fail-closed)
  manifest_json   TEXT NOT NULL,                             -- canonicalJson(PluginPackageV2)
  manifest_digest TEXT NOT NULL,
  install_metadata_json TEXT,                                -- 严格非密钥 JSON:{commandSource?: CommandSourceBinding; mcpVersions?: Record<string,string>; linkView?: TreeNode[]}；命令来源收据仅 main 读取
  materialization TEXT NOT NULL CHECK (materialization IN ('copy','link')),
  content_digest  TEXT,                                      -- copy:= treeDigest,目录 state/packages/<hex>/;link:NULL
  link_root       TEXT,                                      -- link:链接根的 realpath;copy:NULL
  generation      INTEGER NOT NULL CHECK (generation >= 1),
  previous_digest TEXT,                                      -- 上一代 manifest_digest
  desired_state   TEXT NOT NULL CHECK (desired_state IN ('enabled','disabled')),
  installed_at    TEXT NOT NULL, updated_at TEXT NOT NULL,   -- ISO-8601 UTC
  UNIQUE (package_id, scope, scope_key),
  CHECK ((scope = 'global' AND scope_key = '' AND project_path IS NULL) OR (scope = 'project' AND scope_key <> '' AND project_path IS NOT NULL)),
  CHECK ((materialization = 'copy' AND content_digest IS NOT NULL AND link_root IS NULL) OR (materialization = 'link' AND content_digest IS NULL AND link_root IS NOT NULL))
);
CREATE TABLE package_files (                                 -- 内容目录的节点表(= TreeNode),供落盘校验与 GC;无引用即在 commit 事务内删
  content_digest TEXT NOT NULL, path TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('directory','file','symlink')), mode INTEGER,   -- 与 TreeNode 一致:symlink 无 mode
  bytes INTEGER, digest TEXT, target TEXT,
  PRIMARY KEY (content_digest, path),
  CHECK ((kind = 'symlink' AND mode IS NULL AND target IS NOT NULL) OR (kind <> 'symlink' AND mode IS NOT NULL AND target IS NULL))
);
CREATE TABLE components (                                    -- 条目归属 = owner 集合(沿用 V3 claims 语义,每行一个 owner)
  pkg        INTEGER NOT NULL REFERENCES packages(pkg) ON DELETE CASCADE,
  scope      TEXT NOT NULL, scope_key TEXT NOT NULL,
  kind       TEXT NOT NULL CHECK (kind IN ('skill','agent','command','mcp','hook','lsp','monitor','output-style','opencode-plugin','cloud')),
  name       TEXT NOT NULL,                                  -- 与运行时投影相同的包级受管名称
  entry_id   TEXT NOT NULL,                                  -- 条目的 id(包内唯一)
  component_digest TEXT NOT NULL,                            -- sha256(canonicalJson(entry + 其引用的节点))
  enabled    INTEGER NOT NULL DEFAULT 1,                     -- 取代 skills-enabled.json 与逐条目停用
  crash_count INTEGER NOT NULL DEFAULT 0, tripped_at TEXT,   -- I-06 护栏④ 熔断状态,只经 'report-crash' 写(§4.5)
  PRIMARY KEY (scope, scope_key, kind, name, pkg)
);
CREATE TABLE package_options (                               -- 取代 ext-store/*/plugin-settings.json 的非密钥值
  pkg INTEGER NOT NULL REFERENCES packages(pkg) ON DELETE CASCADE, key TEXT NOT NULL, value_json TEXT NOT NULL,
  PRIMARY KEY (pkg, key)
);
CREATE TABLE package_secrets (                               -- 只存引用,永不存值;一个 SecretNeed 可按消费方落多处(§4.7)
  pkg INTEGER NOT NULL REFERENCES packages(pkg) ON DELETE CASCADE,
  secret_id TEXT NOT NULL,                                   -- SecretNeed.id
  credential_path TEXT NOT NULL,                             -- credentials/mcp/<server>/<txId>/<secretId> 或 credentials/packages/<packageKey>/<txId>/<secretId> 的绝对路径
  tx_id TEXT NOT NULL,
  PRIMARY KEY (pkg, secret_id, credential_path)
);
CREATE TABLE grants (                                        -- 取代 ext-store/*/grants.json;'host-code' 即 I-06 护栏①
  pkg INTEGER NOT NULL REFERENCES packages(pkg) ON DELETE CASCADE, capability TEXT NOT NULL,
  granted_at TEXT NOT NULL, manifest_digest TEXT NOT NULL,   -- 授权绑定到具体版本;新版本 digest 变 ⇒ 授权不覆盖新增能力
  PRIMARY KEY (pkg, capability)
);
CREATE TABLE project_trust (                                 -- 取代 project-trust/<env>.json
  scope_key TEXT PRIMARY KEY, project_path TEXT NOT NULL, decision TEXT NOT NULL CHECK (decision IN ('trusted','denied')),
  decided_at TEXT NOT NULL, prompt_version INTEGER NOT NULL
);
CREATE TABLE connections (                                   -- 取代 codepuppy-connections/records.json;record_json = ConnectionRecordV1
  connection_id TEXT PRIMARY KEY, pkg INTEGER REFERENCES packages(pkg) ON DELETE SET NULL, record_json TEXT NOT NULL
);
CREATE TABLE native_source_bindings (
  scope_key TEXT NOT NULL,            -- '' for global, else project scope_key
  file TEXT NOT NULL,
  kind TEXT NOT NULL,
  entry TEXT NOT NULL,
  target TEXT NOT NULL DEFAULT '',    -- '' when optional target is absent
  desired_state TEXT NOT NULL CHECK (desired_state IN ('enabled','disabled')),
  removed INTEGER NOT NULL CHECK (removed IN (0,1)),
  updated_at TEXT NOT NULL,
  PRIMARY KEY (scope_key, file, kind, entry, target)
);
CREATE TABLE builtin_governance (                            -- 取代 env/<env>/governance.json;policy_json = 现行 BuiltinPolicy(normalizeBuiltinPolicy 清洗后)加私有 knownAgents;公开读取剥离 knownAgents，提交后从账本重建 governance-materialized.json，allowlist 恢复不依赖内存或旧投影
  id INTEGER PRIMARY KEY CHECK (id = 1), policy_json TEXT NOT NULL, updated_at TEXT NOT NULL
);
CREATE TABLE channel_state (                                 -- 目录签名链的防回滚状态(缓存可删,本表不可丢)
  document TEXT PRIMARY KEY,                                 -- 'trust' | 'snapshot' | 'channel:stable' | 'channel:preview' | 'channel:dev' | 'advisories'
  sequence INTEGER NOT NULL, sha256 TEXT NOT NULL, expires TEXT NOT NULL, verified_at TEXT NOT NULL,
  catalog_version TEXT,                                      -- channel:* 必填:last-known target.catalogVersion(R6)
  target_sha256 TEXT,                                        -- channel:* 必填:该版本载荷的 sha256(R7)
  CHECK ((document LIKE 'channel:%') = (catalog_version IS NOT NULL AND target_sha256 IS NOT NULL))
);
CREATE TABLE tx_log (                                        -- 取代 ext-tx/ journal 与 tx.lock
  tx_id TEXT PRIMARY KEY,
  op TEXT NOT NULL CHECK (op IN ('install','update','uninstall','set-state','save-config','report-crash')),
  state TEXT NOT NULL CHECK (state IN ('prepared','committed','done','aborted')),
  staging_dir TEXT,
  prepared_secret_dirs_json TEXT NOT NULL DEFAULT '[]',      -- 本 tx 新建的凭据代目录:prepare 中每建一个之前经 Staging.registerSecretDir 追加(§5)
  after_commit_json TEXT NOT NULL DEFAULT '[]',              -- AfterCommit 动作数组;不含任何待删路径
  created_at TEXT NOT NULL, finished_at TEXT
);
```

- 「用户自添 MCP 服务器」不设 `mcp_servers` 表:它是 `source.kind = "created"` 的单条目包(ADR-040「单组件包是组件数为 1 的 Bundle」,R7)。
- 同一作用域同名条目:`component_digest` 相同 ⇒ 多个 owner 共存(V3 语义);不同 ⇒ 安装被拒,`code: "component-conflict"`,点名占用方。
- copy 包目录 `state/packages/<hex>/` 一经落盘只读:文件 `mode & 0o111 ? 0o555 : 0o444`(保留 `TreeNode.mode` 的可执行位),目录 `0o555`,
  Windows 上文件设只读属性;内容 = `package_files` 的节点表。link 包不落盘、不改权限、不 GC(链接根是用户的目录)。
  不再有跨环境共享 CAS(三环境各自一份 userData,P-01);GC 不是后台进程,而是 after-commit 里按活引用现算的一步(§5)。
- `packageKey` = `sha256Hex(scope + "\n" + scope_key + "\n" + package_id)` 的前 32 位,prepare 时即可算出,跨代稳定。

**唯一写口**(`packages/ui-mac/src/main/packages-store/`,主进程):

```ts
export type PackagesStore = {
  /** 全部写操作串行进同一队列;commit 在一个 BEGIN IMMEDIATE 事务里跑。一个操作在队列里占位到 after-commit (a)–(e) 全部完成
   *  (或在 commit 之前失败并收尾为 aborted)为止,mutate() 也在此时才返回;下一个操作不会与它的 (d) gc 交错(§5) */
  mutate<T>(op: TxOp, prepare: (tx: Staging) => Promise<Prepared>, commit: (db: Writer, prepared: Prepared) => CommitResult<T>): Promise<T>
  read<T>(fn: (db: Reader) => T): T
  recover(): RecoveryReport          // 启动时一次,在引擎启动之前,见 §5
  /** 先拒收新的 mutate(抛 closed),再等队列排空(在途与已排队的操作各自到 (e) 或 aborted),然后 wal_checkpoint(TRUNCATE) 并关闭。
   *  data-clear 删 state/ 前 await 它 */
  close(): Promise<void>
}
export type Staging = {
  readonly txId: string
  readonly dir: string               // state/staging/<txId>/,begin 时已登记进 tx_log.staging_dir
  /** 在 mkdir 一个凭据代目录之前调用:用一个独立的小事务把 dir 追加进本 tx 的 tx_log.prepared_secret_dirs_json,提交后才返回。
   *  dir 必须恰为 credentials/mcp/<server>/<txId>、credentials/packages/<packageKey>/<txId>、
   * credentials/connectors/<name>/<txId> 或 state/connectors/<name>/<txId>;后两者 name ∈ OFFICIAL_CONNECTOR_NAMES。
   * 末段必须等于本 tx 的 txId,否则抛 integrity;全部登记仍使用 prepared_secret_dirs_json,不新增 DDL */
  registerSecretDir(dir: string): void
}
export type AfterCommit =                                        // 只描述动作,不携带待删路径
  | { kind: "credential-push" }                                  // 本 tx 写或删了凭据:I-57 推送并等回执
  | { kind: "runtime-snapshot" }                                 // 重写 state/engine/runtime-snapshot.json
  | { kind: "engine-projection" }                                // 重写 state/engine/ 的显式文件
  | { kind: "project-projection"; scopeKey: string }             // 重写该项目文档里由本账本投影的条目
  | { kind: "engine-reload"; scope: "global" | { project: string } }
  | { kind: "gc" }                                               // 按活引用现算并删除(§5)
```

`TxOp` = `tx_log.op`。错误统一为 `PackagesStoreError { code: "busy" | "component-conflict" | "scope-moved" | "integrity" | "db-version" | "io" | "closed", detail }`;
`scope-moved` = 项目行的 `project_path` 与当前 realpath 不符(ADR-028 §5 fail-closed 语义照旧,绝不退化为 global)。

### 4.4 L1 / L2 的形状

```ts
// settings.json —— 主进程经 writeLayerFile(§4.6)整份原子写;读失败 ⇒ 用默认值启动并把坏文件改名 settings.json.corrupt-<ts>,记一行
export type UserSettingsV1 = {
  v: 1
  ui: CodePuppySettings                                    // shared/settings-adapters.ts:2,形状与 typed Settings adapter 权威不变
  desktop: { defaultServerUrl?: string; wslServers?: unknown[]; pinchZoomEnabled?: boolean }
  updater: Record<string, unknown>                         // 原 opencode.updater 的键值,读写方不变
  endpoints: Partial<CodePuppyEndpoints>                   // codepuppy-endpoints.ts 的五键类型(P-20),原端点钉选;解析顺序仍为 env > 本字段 > 登录发现 > 内置
}
// state/app.json
export type AppStateV1 = { v: 1; cloudScheduleLastPull?: string; newLayoutSeeded?: boolean; customAgentsSeeded?: boolean; cloudPendingRuns: unknown[]; surfaceFailures?: Partial<Record<SurfaceId, SurfaceFailure>> }
// state/custom-providers.json —— 读写拆分照今天三文件,全归 lane L:custom-provider-truth.ts 只读与校验、零写盘(custom-provider-truth-write.test.ts
//   判它不进 sidecar 写盘闭包);custom-provider-truth-write.ts 是唯一写方,改调 writeLayerFile;custom-provider-records.ts 的路径改由 layoutPaths 给出。
//   provider-lifecycle.ts、network-egress-derived.ts 经读端读,API 不变
export type CustomProvidersV1 = { v: 1; providers: CustomProviderRecord[] }   // custom-provider-truth.ts:41-49 原类型(含 compat、imageInput)
```

- `config.jsonc` = `CodePuppyConfigV2`:**就是引擎 OpenCode 2 的配置文档 schema**(V2 键),用户手写;全局与项目(`<project>/.codepuppy/codepuppy.jsonc`)同一份 schema、
  同一个读取器。V1 单数键(`agent` / `command` / `mcp` 的 v1 写法)不再被 Code Puppy 读取或改写(H-7);出现时定制中心与启动日志报
  「config.jsonc 第 n 行使用了旧写法 `<键>`,请改为 `<V2 键>`」,引擎照常启动、该键不生效。**应用不改写用户的 `config.jsonc`**;
  自定义节点不进它,由主进程从 `state/custom-providers.json` 合成进 `state/engine/` 的显式文件(§4.5 同一条投影)。
- 前端 store IPC 不变:`window.api.store` 接受的名字与 `store-keys.ts` 的校验原样;`SETTINGS_STORE` / `UPDATER_STORE` / `RENDERER_SETTINGS_STORE` 三个名字
  在主进程被路由到 `settings.json` 的对应段(typed Settings adapter 的保护 `isRendererSettingsAuthorityTarget` 照旧);其余名字 ⇒ `state/ui/<名>`。

### 4.5 引擎与 sidecar 看到已装包的方式(I-09 落地前)

账本是唯一真源;引擎与 ext 读的都是主进程从账本**投影**出来的文件,每次提交后由 after-commit 动作重写,不再轮询:

- **全局作用域** ⇒ `state/engine/` 的显式文件(P-06 的既有通道,`engine-explicit-config.ts` 的 `writeExplicitConfig`)。以用户 `config.jsonc` 原文
  为底,合入已装包条目(enabled 的 agent / command / mcp、技能目录并入 `skills`)、自定义节点与出厂层;合并规则沿用 `composeExplicitDocument`
  (`engine-explicit-config.ts:80`):同名以用户条目为准、`skills` 取并集。100ms `watchFile` 删除;用户手改 `config.jsonc` 仍由 `watchExplicitSources` 的文件监听触发重写。
  投影写进 `mcp.servers` 的键 = 该 MCP 条目凭据目录的 `<server>`(同一函数算出,唯一权威在 packages-store;命名规则沿用今天受管 MCP 的命名)。
- **项目作用域** ⇒ 只在 `<project>/.codepuppy/codepuppy.jsonc` 中维护本账本投影的条目(ADR-030 MCP-only 例外照旧),由 after-commit
  `project-projection` 一次性写入;不在启动时补写、不覆盖用户手删(用户手删后定制中心显示该包「配置条目缺失」,用户点移除即收敛)。
- **sidecar 永不打开 `packages.db`**(P-08、R9)。今天在 sidecar 里直接读盘的真源 —— `project-trust-truth.ts`、`mcp-server-records.ts` 的读侧,以及 ext 的
  `plugin-package-{hooks,language,skills,invocation,styles}.ts` 读的 `ext-store/` 与 `skills-enabled.json`(P-17)—— 一律改读主进程每次提交后写出的
  只读投影 `state/engine/runtime-snapshot.json`(下),路径经启动文档下发。ext 对 `state/engine/` 目录挂一个变化监听(原子改名写),
  读到 `revision` 不大于已读者即丢弃。I-09 落地后同一结构改为经 SPI 推送,文件随之删除;字段在此冻结供 I-09 复用。

```ts
export type ExtensionRuntimeSnapshotV1 = {
  v: 1
  revision: number                                           // 每次提交 +1
  projectTrust: Array<{ scopeKey: string; projectPath: string; decision: "trusted" | "denied" }>
  enabledSkillDirs: Array<{ scope: "global" | { scopeKey: string }; dir: string }>
  packages: Array<{
    packageId: PackageId
    provider: Provider | "bundled"                           // = manifest.provider(P-24:claude-code 指令命名)
    name: string                                             // = manifest.name
    scope: "global" | { scopeKey: string; projectPath: string }
    manifestDigest: Sha256
    packageRoot: string                                      // 绝对路径:copy ⇒ state/packages/<hex>;link ⇒ link_root
    pluginData: string                                       // 今天 InstalledPluginSettingsV1.dataHome 的同一值
    hostCode: boolean                                        // 本快照中有已获授权的 opencode-plugin 条目时才为 true
    entries: Array<{
      entry: EntryV2                                         // 条目原样:command / args / event / matcher / handler / server …
      hostName?: string                                      // 该条目在引擎里的名字(MCP 服务器键 / 技能目录名…),今天 hostNames[entry.id],见 P-24;未投影进引擎的条目缺省
      enabled: boolean; tripped: boolean
      hostCode?: OpenCodePluginBinding                        // S17 §4.2：宿主代码条目的运行树与策略绑定
    }>
    secrets: SecretNeed[]                                    // 包的密钥声明原样
    optionDefs?: Record<string, PluginOption>                // = manifest.options(publicPluginOption 判 sensitive 与取 default 用)
    defaults?: PluginDefaults                               // = manifest.defaults；保留包的默认助手（BR-25 / S-11，S11-D 编排修订已批准）
    mcpVersions?: Record<string, string>                     // = install_metadata_json.mcpVersions；用户已选择的 MCP 版本，不含凭据
    options: Record<string, string | number | boolean | { secret: string }>   // = 今天 PluginOptionValues(package_options);敏感选项只存 { secret } 占位
    secretRefs: Record<string, string>                       // SecretNeed.id → credentials/ 下的 {file:} 引用;不含值;选哪一份见 §4.7
    grants: string[]
  }>
}
```

- 不变量:快照里没有任何凭据值。`opencode-plugin` 条目仅在包持有匹配当前 `manifest_digest` 的有效 `host-code` 授权时才可启用或进入快照 / 投影；未授权时其组件行保持 `enabled = 0`，尚未由 S17 准备的运行树与来源绑定为空。混合包仍安装并发布声明式条目，快照 `hostCode = false`；只有原生代码条目的包整体扣住。S11-D 不提供写入 `host-code` 授权的用户路径，只有存储测试显式种入授权；S17 接管风险同意与准备。
- **I-06 护栏④ 的上报通道**:sidecar → 主进程新增一条 parentPort 消息(与 `credentials.request` 同一条既有窄通道、同一套「形状不对即丢」解析):

```ts
export type PackageCrashReport = { type: "package.crash"; packageId: PackageId; scopeKey: string; entryId: string; at: string }
```

  主进程收到后以 `mutate("report-crash", …)` 对 `components` 该行 `crash_count + 1`,达到 I-06 的阈值时写 `tripped_at`;阈值与是否重置归 I-06,
  本设计只冻结消息形状与写口。

### 4.6 写入与权限边界

- 四层内每一次写都经 `writeLayerFile(path, data)`(`user-data-layout.ts` 旁的新函数,内部即 `writeFileAtomicSync(path, data, { mode: 0o600 })` + 写后
  `chmod 0o600` 兜既有文件);目录以 `0o700` 建。写失败抛出,原文件保持原样(原子写的性质)。`packages.db` 的文件模式见 §4.3「打开」。
  审计 H-9 列出的 9 处裸写与 `savePkce`(P-03)全部改走它;`core/src/config.ts:450` 的跨进程锁不在本设计(引擎侧,另议)。
  两处不是整份替换的写照旧、只收权限:`packages.db`(§4.3)与追加写的 `state/egress/passes.jsonl`(保留 `egress-grant-records.ts:25-35` 的
  追加与截断修复语义,`appendFileSync` 带 `mode: 0o600`,父目录 `0o700`)。
- Windows:`mode` 在 NTFS 上无效。`credentials/` 的保护靠 safeStorage(DPAPI)密文 + 目录只在用户 profile 下(ADR-026 §5 诚实降级口径);
  其它层在 Windows 上不额外加 ACL。
- **C1 围栏清单与凭据读表清单分开**(取代今天 `credentialStores()` 一张表两用):

```ts
export type CredentialLayout = {
  /** C1:拒读拒写;也是主进程 isStoreTarget 的判定集(落在其中的 {file:} 路径从不 readFile) */
  fence: Array<{ path: string; kind: "dir" | "file" }>
  /** 凭据表的来源:只读这些子目录;credentials/ 下其余文件(auth / pkce / byok-keys / codepuppy.env / connectors/)永不进表 */
  tables: Array<{ path: string; table: "secrets" | "connector-by-server" | "connector-by-run" | "package-by-key" }>
}
export function credentialLayout(input: { userDataPath: string; officialRuntimeParent?: string }): CredentialLayout
//  fence  = [credentials/(dir), Crashpad/(dir), officialRuntimeParent(dir,给出时)]
//  tables = [credentials/secrets → secrets, credentials/mcp → connector-by-server, credentials/packages → package-by-key,
//            officialRuntimeParent → connector-by-run]
```

  C1 规则在 profile 里的位置(最后的文件规则)与 DESIGN-stored-credentials-fence §4.5 一致,只换路径。
- **单文件凭据的身份照旧进判定集**(P-22):`fence` 只列 `credentials/` 目录后,`codepuppy.env` / `auth.json` / `pkce.json` / `byok-keys.json`
  不再是规则路径,工作区里指向它们的硬链接无法经祖先遍历命中。`connectorCredentials` 因此在建 `credentialReferenceGuard` 之前,对 `layout.fence`
  的每个条目(`Crashpad/` 除外)做**只 `lstat`** 的递归遍历 —— 不读内容、不跟随 symlink —— 把遇到的每个普通文件的 `dev:ino` 并入 `identities`,
  与 `readCredentialTable` 收集的读表文件身份一起交给 guard。遍历失败的子树记一行、跳过(其祖先目录身份仍在判定集里)。
  `packages/ext/src/policy/index.ts:117` 交给受保护根的是 `credentialLayout(...).fence`(§8)。
- **CF 清单**(`configFenceLocations`)对 `<userData>` 的部分换成:`settings.json`、`config.jsonc`、`state/`(subpath)、`cache/`(subpath)、
  `runtimes/pinned-files/`(subpath)、`runtimes/connector-launchers/`(subpath);`runtimes/document-runtime/libreoffice/` 照 #1759 RT2 由
  `planProtectedLocations` 保护(机制不变,只换路径);`$CODEPUPPY_ENV_FILE` 一条照旧保留(P-14);`credentials/codepuppy.env` 由 C1 覆盖。
  其余 CF 项 —— 引擎全局配置目录、`~/.opencode`、主目录级 `opencode.json`、工具策略文档 —— 不变。`<appData>/codepuppy-state` 两条(CF-1)
  与 `dat-files` 一条(前端 store 已进 `state/ui/`)随之删去。`runtimes/` 下作业与临时目录、`connector-runtime/` 不在任何拒绝规则里,
  经 W3 在围栏内可写。今天 `custom-provider-truth.test.ts` 与 `egress-grant-truth.test.ts` 以「真源不在可写集任何固定行之下」判引擎写不到它;
  迁入 `state/` 后它们位于 W3 之下,判据改为「CF 的 `state/` 行覆盖它」,由 V3 的真 sandbox 判(两份测试的改写归 lane L)。
- `{file:}` 引用:安装器投影出的条目只引用 `credentials/` 下的绝对路径;凭据表的读取规则、交接点(T1 / T2 / P / T2a)与代入位置清单
  全部照 DESIGN-stored-credentials-fence §4.1–§4.4 与 I-57(P-18),只换存放点路径与新增 `package-by-key` 一种来源。

### 4.7 凭据层

| 文件 | 内容 | 形式 |
| --- | --- | --- |
| `credentials/auth.json` | 登录凭据(含 `refreshToken`) | 仅 safeStorage 密文 `{ v: 1, enc }`(与今天密文形态同字节;`plain` 形态不再写也不再读)。safeStorage 不可用 ⇒ **不落盘**,本次运行内存保有,下次启动需重新登录(R8)。写失败不覆盖已有密文 |
| `credentials/pkce.json` | 登录握手临时值 | 0600 明文,经 `writeLayerFile`,握手结束即删(今天语义) |
| `credentials/byok-keys.json` | BYOK 与自定义节点密钥 | safeStorage 密文 `{ v: 1, enc }`(今天格式);不可用 ⇒ 拒存并回滚内存(今天的 fail-closed,P-19) |
| `credentials/connectors/<name>/<version>/` | 官方连接器密文 | 今天 `connector-secrets/` 的语义;不进凭据表 |
| `credentials/secrets/` | 引擎凭据表 inline 来源 | 今天 `codepuppy-secrets/` 的语义 |
| `credentials/mcp/<server>/<txId>/<secretId>` | 包内被 MCP 条目引用的密钥 | 明文 0600;`rel[0] = <server>` = 投影进 `mcp.servers` 的键(P-13 判据不变);代目录名 = 写它的 tx 的 `txId` |
| `credentials/packages/<packageKey>/<txId>/<secretId>` | 包内被 hook / lsp / monitor / 选项等非 MCP 消费方引用的密钥 | 明文 0600;进表为 `use: { kind: "package"; key: <packageKey> }` |
| `credentials/codepuppy.env` | 用户手写的 BYOK 密钥文件 | 只接受 impharaon/alpha-work:INT-unified-config I-01 的 BYOK 前缀白名单键,其余键忽略并记名字 |

- **一个 `SecretNeed` 按消费方落位**:被某 MCP 条目引用 ⇒ 在该条目的 `mcp/<server>/<txId>/` 下写一份;被非 MCP 条目或 `options` 引用 ⇒ 在
  `packages/<packageKey>/<txId>/` 下写一份;两类都有则两处各一份(同一值)。`package_secrets` 每处一行。
- **快照 `secretRefs[secretId]` 指向哪一份**:该 need 有任一非 MCP 消费方(hook / lsp / monitor / `options` …)⇒ 恒指 `credentials/packages/<packageKey>/<txId>/<secretId>`,
  哪怕它同时被 MCP 条目引用;只被 MCP 条目引用 ⇒ 指 `entries` 顺序中第一个引用它的 MCP 条目那一份。MCP 条目自己的 `{file:}` 由引擎投影
  (§4.5)直接写各自 `mcp/<server>/` 下的那份,不经 `secretRefs`。
- **新凭据用途 `package`**:`@opencode/util/codepuppy-credentials.ts` 的 `CodePuppyCredentialEntry["use"]` 增 `{ kind: "package"; key: string }`。
  引擎配置装载的代入判据(`connectorOf` / `inlineEntry`,P-13)对它恒不匹配 —— 任何 MCP 服务器(哪怕与包同名)都拿不到包级密钥;ext 照今天
  按精确路径 `codepuppyCredential(path)` 取值(该函数不看 `use`)。这同时消除今天「包级选项与同名 MCP 服务器共用 `<server>` 目录」的混淆(P-13)。
- 钥匙串条目名与 safeStorage 的使用方不变,本设计不引入新的钥匙串条目。`keychain-name-migration.ts` 随 `naming-migration*` 一并退役(它依赖后者,P-19):
  从未跑过它的机器上旧密文解不开,等同不存在(重新登录 / 重填密钥),与 R1 的 1B 结果一致。

### 4.8 alpha-web 目录 V2

载荷(alpha-web 生成,桌面消费):

```ts
export type PluginCatalogV2 = {
  schema: "codepuppy.plugin-catalog.v2"
  version: string                        // = channel 指针的 target.catalogVersion(R9);版本比较规则沿用 CONTRACT.md 现行
  generatedAt: string
  kernelRevision: number                 // 生成时所用内核的 KERNEL_REVISION
  packages: Array<{
    id: PackageId; minKernelRevision: number; manifest: unknown
    payloadUrl?: string; payloadSha256?: Sha256; payloadBytes?: number   // 包文件归档(ZIP);下载后按字节数与 sha256 校验,再按 tree 逐项校验
  }>
  // manifest 在 minKernelRevision <= 本机 KERNEL_REVISION 时以 decodePluginPackageV2 严格解码;否则不解、只保留 id 与 minKernelRevision
}
export function decodePluginCatalogV2(input: unknown, kernelRevision?: number):   // kernelRevision 缺省 = KERNEL_REVISION
  | {
      ok: true
      version: string                    // 供 R9 与 V7 比对 target.catalogVersion
      generatedAt: string
      kernelRevision: number
      usable: Array<{ manifest: PluginPackageV2; payloadUrl?: string; payloadSha256?: Sha256; payloadBytes?: number }>
      needsNewerApp: PackageId[]
    }
  | { ok: false; errors: KernelError[] }
// lane C 只经此函数取载荷字段,不在内核之外再解析原始 JSON
```

- **签名与发布链不变**:trust / snapshot / channel 指针 / advisories 四类文档、ed25519 签精确字节、R1–R14 两端执行,全部照 alpha-web
  `contracts/catalog-channels/CONTRACT.md` 现行条款;channel 指针所指的载荷换成 `PluginCatalogV2` 字节。桌面端 R5 / R6 / R7 的 last-known 值
  全部读写 `packages.db` `channel_state`(§4.3),删掉 `cache/` 不影响防回滚。
- **R14 目标命名空间**:S11-C 已批准的两端对齐使用 `^(package|mcp|skill|plugin|bundle|agent|cloud):[a-z0-9][a-z0-9-]*$` 校验 advisory 的 `catalogId`。
  授权仍按完整字符串精确匹配;大写、路径及 `command:*` 均拒绝,不剥前缀、不模糊匹配。
- **命名空间与切换**:v2 发布在 `/catalog/v2/`,与 v1 处于同一个 `/srv/codepuppy-catalog` 代(generation)树里、序号互不干扰。v1 **冻结不删**:
  已发布的 v1 文件在之后每一代里逐字节保留(发布端的不可变集合检查 `E_IMMUTABLE_REMOVED` 原样执行,P-21),v1 指针不再续签;过了 `expires`,
  旧桌面按既有过期规则拒用并回落随包快照(ADR-023)。
- **ECS 远端保持零依赖**:`catalog-switch.mjs` 与送到 ECS 的工具文件不 import `@codepuppy/kernel` 或任何 `node_modules`;`canonicalJsonBytes` / `utf8Compare`
  在 `catalog-intake-core.mjs` 退役前移入 `catalog-channels-core.mjs`,`SERVER_TOOL_FILES`(`scripts/catalog-publish.mjs:50`)保持为一张只含零依赖文件的封闭清单。
  内核只在发布机(alpha-web 本地 / CI)上用于生成与校验载荷。
- **一个载荷取代四套契约**:`catalog.json` 的 `CatalogEntry`、`extension-package` 的 `HostExtensionPackageV1` 编译产物、`extension-seed` 的 seed lock、
  `catalog-intake` 的策展 / 来源记录 —— 前三者合入 `packages[].manifest` + `payload*`;策展 / 来源记录是 alpha-web 内部的发布输入,不再是跨仓契约。
  alpha-web 的 `catalog-publish-core.mjs`、`bin/check`、`deploy/deploy.sh` 中硬编码的 `v1/`、`entries[].remoteAsset.files`、`seed:check` 与双 checkout 钉
  由 lane W 改接(成员设计细节)。
- **alpha-web 消费内核**:alpha-code 每次 `KERNEL_REVISION` 变更构建 `@codepuppy/kernel` 的自包含 ESM 包(tarball);alpha-web 把它放进自己仓库的
  `vendor/` 并以 `file:` 依赖引用,**锁文件里的完整性哈希是唯一的钉**。alpha-web 不 import、不执行 alpha-code 的任何其它文件;不需要第二个 checkout。
- **不再有双 PR 窗口**:alpha-web 用新语法发的包标 `minKernelRevision = 新值`;老版本桌面把它们列为「需要更新 Code Puppy」,其余包照常可装。
- **随包离线快照**:桌面打包时按 ADR-023 修订的既有做法,把已发布的 v2 集合(trust + snapshot + channel + 载荷,原字节)拷进资源目录,
  启动无网时按同一套验签读取;`extension-seed` 契约与 seed lock 退役,随包首方包由 `bundled` 适配器从 appResources 声明解析。

## 5. 数据与失败

**事务协议**(全部经 `PackagesStore.mutate`,单队列串行,主进程独占):

1. **begin**:一个小事务插 `tx_log(state='prepared', staging_dir = state/staging/<txId>/, prepared_secret_dirs_json = '[]')`。此时只知道 `txId` 与
   staging 目录;包 id、MCP 条目的 `<server>` 与 `packageKey` 要等 prepare 解码之后才知道。
2. **prepare**(不在 commit 事务内):取源 → 适配器 / 解码 → 写进 `state/staging/<txId>/` → 逐节点按 tree 校验 → 按 §4.3 设权限
   (文件 `mode & 0o111 ? 0o555 : 0o444`、目录 `0o555`、Windows 只读属性)→ 对每个文件 `fsyncFileSync`、对整树 `fsyncDirTreeSync`(P-04)→
   写密钥及官方配方:每个代目录(`credentials/mcp/<server>/<txId>/`、`credentials/packages/<packageKey>/<txId>/`、
   `credentials/connectors/<name>/<txId>/`、`state/connectors/<name>/<txId>/`,后两者 name ∈ OFFICIAL_CONNECTOR_NAMES)先 `tx.registerSecretDir(dir)`(§4.3,
   提交后返回)、再 `mkdir(0o700)`、再经 `writeLayerFile` 写文件 —— 盘上出现的每个凭据代目录在此之前都已登记在 `tx_log` 里。
   link 包跳过落盘,只记 `link_root = realpath`。
3. **materialize**:`state/packages/<hex>/` 不存在 ⇒ `renameAtomicSync(staging, target)`;已存在 ⇒ 按 `package_files` 复核后丢弃 staging(同内容复用)。
4. **commit**:一个 `BEGIN IMMEDIATE` 事务内完成 packages / components / options / secrets / grants 的全部改动;删除不再被任何 `packages` 行引用的
   `package_files` 行与被替换的 `package_secrets` 行;写 `after_commit_json`(只含动作,不含路径)并置 `state='committed'`。
5. **after-commit**(幂等,固定顺序):
   - (a) `credential-push`:`credentialStoreWritten()` 后 `await credentialsPublished()`(I-57,P-18)—— 引擎在 (b)(c) 之后读到新 `{file:}` 引用时,
     sidecar 进程内表里已有它;
   - (b) `runtime-snapshot`、`engine-projection`、`project-projection`;
   - (c) `engine-reload`(发出请求,不等待重载完成);
   - (d) `gc`:现算三类无活引用的路径 —— `state/packages/` 下不被任何 `packages.content_digest` 引用的目录、`credentials/{mcp,packages}/` 下不被任何
     `package_secrets.credential_path` 引用的 `<txId>` 目录、`state/staging/` 下没有非终态 `tx_log` 行的目录;删除前递归恢复可写位(Windows 清只读属性);
     遇 `EBUSY` / `EPERM` / `EACCES`(典型:Windows 上运行中的 MCP / LSP 二进制锁住包目录)记一行、跳过,留给下次启动的 `recover()`,不阻断本 tx;
     官方连接器代另按 `(name, txId)` 的活引用并集处理:来自 `package_secrets.credential_path` 中
     `credentials/connectors/<name>/<txId>/<file>`、存活 `components` 对应 manifest 条目引用的
     `state/connectors/<name>/<txId>/`、以及非终态 `tx_log` 登记路径。并集中的每一代同时保留密文与配置两处;
     GC 对 `credentials/connectors/` 与 `state/connectors/` 收集无引用代,删除前递归恢复写位(含 `0o400` 的 `dbhub.toml`),
     同样跳过并记录 `EBUSY` / `EPERM` / `EACCES`。官方密文路径记入现有 `package_secrets`,
     仍不属于 `credentialLayout().tables`,不会推入 sidecar 凭据表。
   - (e) 置 `done`。**`mutate()` 在 (e) 之后返回,队列也在此时才放行下一个操作**:紧接着的重装或 `close()` 不会与本 tx 的 (d) 交错
     (否则 tx2 刚提交引用的同内容目录可能被 tx1 现算时的旧活引用集删掉)。(d) 只做本地删除且对删不掉的目录不等待,时长有界;
     保存返回时新凭据已在 sidecar 进程内表里(a),与 I-57 语义一致。

**删除暂存与凭据代的统一做法**(恢复、prepare 失败收尾、(d) 共用):删之前先递归恢复可写位 —— POSIX 上目录 `chmod u+rwx`、文件 `chmod u+w`
(staging 里的节点已按 §4.3 设成 `0o555` / `0o444`,macOS 上不恢复就 `rm` 会 `EACCES`),Windows 上清只读属性;然后递归删除。

**启动恢复**(`recover()`,在任何读写与引擎启动之前):`prepared` ⇒ 按上述做法删 staging 与 `prepared_secret_dirs_json` 列出的全部目录(含官方密文与配置目录,先恢复写位),置 `aborted`;
`committed` ⇒ 重放 (b)(不重放 (a)(c):引擎尚未启动,启动时 T1 交出的整表即包含当前凭据),置 `done`;最后跑一次 (d)。
因为 GC 永远按**当时**的活引用现算、`after_commit_json` 里没有待删路径,一个旧 tx 的重放不可能删掉后来的 tx 又引用起来的同内容目录。
可达的失败窗口只剩两类:提交前崩溃(用户看到的仍是旧状态,staging 与新凭据代被收)与提交后崩溃(新状态已生效,投影下次启动补齐)。

| 失败 | 结果 | 用户看到 |
| --- | --- | --- |
| prepare 中取源 / 校验 / 写密钥失败 | 不进 commit;staging 与本 tx 已登记的凭据代按上述做法(先恢复可写位)删,置 `aborted` | 原因原文(I-07「透出真实错误」) |
| prepare 在 `registerSecretDir` 提交之后、`mkdir` 之前崩溃 | 登记了但盘上没有该目录;恢复时删除不存在的目录视为成功 | 无 |
| commit 违反约束(条目冲突、作用域移动) | 事务回滚,无盘面改动;staging 与凭据代按 `aborted` 收 | 具名错误 |
| `SQLITE_BUSY` 超过 5s | `busy`;不重试 | 「正在处理另一个扩展操作,稍后再试」 |
| (a) 回执超时(sidecar 不在或重启中) | 照 I-57 现行处理;不回滚已提交状态 | 照 I-57 |
| (b)(c) 某步失败 | 状态保持 `committed`,记一行;下次启动重放。`recover()` 按事务、按投影隔离失败，写入 `RecoveryReport.warnings`，保留失败事务待重试，继续其他事务、全局快照与 GC；可读账本仍保持打开 | 操作显示成功;引擎侧在重放后生效 |
| (d) 某目录删不掉 | 记一行,本 tx 照常 `done`;下次启动再收 | 无 |
| `packages.db` 损坏 / 版本不识 | 不打开、不重建；初始化失败关闭连接且不发布单例，`packagesStoreDegradedReason()` 保留故障；定制中心读取面显式报错、写入面返回结构化拒绝，其余功能照常启动，不因包账本失败退出应用 | 「扩展记录无法读取」 |

卸载与安装走同一协议(P-05 的死锁随「安装器不写全局配置」与单队列一起消失);整包卸载删 `packages` 一行即级联删条目、选项、密钥引用、授权,
对应的包目录与凭据代在 (d) 删除。`data-clear` 删 `state/` 前先 `await PackagesStore.close()`(排空队列后关库;Windows 上打开的库文件删不掉)。

**一次性清理**(新布局首次启动,在 `recover()` 之前、任何四层读写之前):判据 = `<userData>/state/packages.db` 不存在。

1. R1 已选 1A：对 §4.1 表标「1A 改名」的四项,在新位置不存在时 `renameSync(旧, 新)`(同卷;`auth` 只在内容为 `{ v: 1, enc }` 时改名);失败记一行、继续。
2. 删除 §4.1 表中标「删」的新 `<userData>` 下旧位置，不清理 S14 保留的旧共享来源。
3. `<appData>/codepuppy-state`(三渠道共用的旧 base)。按环境分文件的目录集合记为 **E** = `mcp-servers/`、`custom-providers/`、`project-trust/`、
   `fence-workspaces/`、`endpoint-route/`、`connector-config/`、`connector-secrets/`、`egress-grants/`(P-15)。
   - (a) 只删本环境的部分:递归删 `env/<本环境>/`;删 E 中每个目录里属于本环境的条目 —— `<env>.json`、`<env>`、`<env>/`、
     `fence-workspaces/<env>-write-locations.json`、`egress-grants/sites.<env>.json`、`egress-grants/passes.<env>.jsonl`(按 P-15 的确切命名,
     不做前缀匹配)。不碰其它渠道的任何条目。
   - (b) 收空目录,一律**非递归** `rmdir`(`ENOTEMPTY` / `ENOENT` ⇒ 保留 / 跳过):先 `env/` 下每个子目录(旧版本预建的空 `env/{dev,prod,beta}` 在此被收),
     再 `env/` 本身,再 E 中每个目录。
   - (c) 只有当 `readdirSync(base)` 此时恰为 `[]` 或 `["cas"]` 时,才递归删 `cas/` 并非递归 `rmdir(base)`;否则整棵 base 保留。
     于是一个还没升级、扩展为空(`env/prod/` 为空)但仍有 `fence-workspaces/prod.json`、`custom-providers/prod.json`、`project-trust/prod.json`
     或 `egress-grants/sites.prod.json` 的渠道,不会因为另一个渠道升级而丢数据;它升级时自己的 (a)(b) 收走这些文件,最后一个升级的渠道收走 base。
     base 下出现本设计不认识的条目(如残留临时文件)⇒ base 永久保留,方向安全(只占空间,不被任何代码读取)。
4. 删除失败记一行、继续启动;旧文件不被任何代码读取。项目目录里的 `installs.json` 在该项目首次被打开时删除。

## 6. 架构落点

| 新增/改动的代码 | 落在哪个模块 | 依赖谁 | 复用的已有权威 |
| --- | --- | --- | --- |
| `PluginPackageV2`、解码、适配器、目录 V2 解码、`KERNEL_REVISION`、纯 TS SHA-256 | 新包 `packages/codepuppy-kernel/`(`@codepuppy/kernel`) | 无 | `host-extension-package-contract/plugin-package.ts` 的类型与 `canonicalPluginJson` / `pluginTreeDigest`、`decoder.ts`、`plugin-conversion.ts`(迁入后原处删) |
| 四层路径、`writeLayerFile`、一次性清理、环境选择 | `packages/ui-mac/src/main/user-data-layout.ts`(+ 同目录清理模块)、`codepuppy-environment.ts`(退化) | `ext-atomic-fs.ts` | `USER_DATA_LAYOUT`(改造,仍零依赖) |
| `PackagesStore`、schema、事务、恢复、投影、快照 | `packages/ui-mac/src/main/packages-store/`(新目录) | `@codepuppy/kernel`、`node:sqlite`、`user-data-layout.ts`、`sidecar-credentials.ts` | `engine-explicit-config.ts`(投影写出)、`renameAtomicSync` / `fsyncDirTreeSync`、I-57 推送回执 |
| 凭据层布局、C1 / CF 清单、`package` 用途 | `codepuppy-secret-files.ts`、`process-fence-profile.ts`、`@opencode/util/codepuppy-credentials.ts` | `user-data-layout.ts` | 两张清单与凭据表的现有权威函数 |
| ext 运行期读快照、崩溃上报 | `packages/ext/src/plugin-package-*.ts`、`policy/*`、`plugin.ts` | `@codepuppy/kernel` | 现行 `plugin-package-*` 运行逻辑(只换输入源与 import 路径) |
| 目录 V2 消费 | `catalog-channels.ts`、`remote-catalog.ts` | `@codepuppy/kernel` | 现有验签与 R1–R14 实现 |
| 目录 V2 生成与发布 | alpha-web `scripts/` | vendored `@codepuppy/kernel`(仅发布机) | alpha-web 现有 channel 发布脚本 |

- 新目录 / 新模块:`packages/codepuppy-kernel/` —— 跨仓与跨进程(main / sidecar / alpha-web)共用的唯一插件包文法;放在 ui-mac 里会让 alpha-web
  继续 vendor 主进程源码(P-10)。落地该包的切片同改 `scripts/north-star-guard.sh:105` 的 `CODEPUPPY_OWNED_PACKAGES`、`docs/architecture/modules.md`
  与 `packages/ui-mac/electron.vite.config.ts` 的打包配置。`packages-store/` 收拢今天分散在 20 余个 `ext-*` 文件里的账本、锁、journal、CAS 与授权读写。
- 收敛(本设计授权内的删除):`ext-transaction.ts`、`ext-bundle-lock.ts`、`ext-cas.ts`、`ext-cas-gc*.ts`(含 `electron.vite.config.ts:59` 的 worker 入口)、
  `ext-receipt-v2.ts` 的账本读写、`ext-package-ledger-v3.ts`、`ext-capability-grants.ts`、`ext-skill-generations.ts` 的允许集、`mcp-server-records.ts`、
  `project-trust-truth.ts` 的写侧、`codepuppy-connection-store.ts` 的文件读写、`claude-plugin-intake.ts`(审计称 702 行死代码)、
  `packages/ui-mac/src/shared/host-extension-package-contract/`、`codepuppy-office-instance.ts` 的重锚定、`naming-migration*`、`keychain-name-migration.ts`。
- 架构约束:K2 更好 —— 插件包文法、账本、授权、作用域身份、凭据读表各剩一个权威;`naming-migration*` 与 `project-hidden-dir-migration.ts` 的旧名改写随旧根
  退役而无事可做(constraints.md 中这两行偏离届时由删除它们的切片一并移除)。K1 不涉及。
- 工程标准:新契约按领域命名(`PluginPackageV2`、`PackagesStore`、`UserSettingsV1`、`CredentialLayout`、`ExtensionRuntimeSnapshotV1`);名字规则、
  条目上限都沿用现行权威,本设计不新定上限。
- 被否决的替代:
  - 另造一份精简 IR(本设计初稿)—— 丢掉已交付的 hook / lsp / monitor / output-style / Invocation / Text 绑定 / link 模式(第 1 轮 B5);沿用现行 `PluginPackage` 只做增量。
  - 保留 JSON 文件、只给它们加锁 —— 21 份文件之间的一致性仍要自研 journal,即 P-05 的形状。
  - 每个环境 / 每个项目各一个 `.db` —— 项目作用域行需要与全局行在同一事务里判条目冲突。
  - sidecar 以只读方式直接读 `packages.db` —— P-08;且等于给围栏内进程一个第二读者。
  - 把已装条目或自定义节点写进用户 `config.jsonc` —— 用户配置与应用状态两份真源(H-7 的根)。
  - 自定义节点进 `packages.db` —— 它与包之间没有需要同事务判定的关系;放文件让 lane L 不依赖 lane D 的写口。
  - 包目录 GC 存待删路径、提交后重放 —— 同内容重装会被旧 tx 的重放删掉(第 1 轮 B2)。
  - `runtimes/` 并进 `state/` —— 围栏内必须可写的作业目录会被 CF 整目录拒写(第 1 轮 B3,P-14)。
  - alpha-web 以 npm 公共发布消费内核 —— 多一个对外发布面;vendored tarball + 锁文件完整性已足够。
- 安全面:不变量 ① 凭据值只在 `credentials/` 与主进程 / sidecar 进程内表,账本与快照只存引用;② 围栏内进程对 L1 / L2 / `state/` / `cache/` / `runtimes/` 的
  程序目录拒写、对 `credentials/` 拒读写;③ copy 包目录只读且逐节点校验,装后被改 ⇒ 下次启用前复核不过 ⇒ `integrity`;④ 授权绑定 `manifest_digest`,
  版本变更新增的能力不被旧授权覆盖;⑤ 无匹配当前 `manifest_digest` 的有效 `host-code` 授权时，`opencode-plugin` 条目保持停用且不进入投影与快照；混合包的声明式条目照常生效、快照 `hostCode = false`，纯原生包整体扣住;⑥ 包级密钥(`use.kind = "package"`)不会被代入
  任何 MCP 服务器的配置。

## 8. 拆分决定

跨仓一处(alpha-web),仓内按文件所有权分四条并行 lane 加一条内核 lane;各 lane 的文件清单与提交顺序写在各自 plan.md。

| 产出方(仓/负责) | 产出与设计小节 | 消费的契约 | 开工依赖 | 集成/验收依赖 |
| --- | --- | --- | --- | --- |
| alpha-code · lane K(内核) | `packages/codepuppy-kernel/` 全部(§4.2 迁入与增量、纯 TS SHA-256、§4.8 解码);tarball 构建脚本;守卫清单、模块地图与 `electron.vite.config.ts` 的内核打包配置 | 本设计 §4.2 / §4.8 | 无 | D、C、W 消费其导出 |
| alpha-code · lane L(布局与凭据,I-05) | `user-data-layout.ts`(`layoutPaths`、`writeLayerFile`)、一次性清理、`codepuppy-environment.ts` 退化、`store.ts` / `store-keys.ts` 路由、settings 读写、`codepuppy-auth.ts`(含 `savePkce`)、`codepuppy-byok-keys.ts`、`codepuppy-secret-files.ts` 与 util `codepuppy-credentials.ts`(`CredentialLayout`、`package` 用途)、`codepuppy-secrets.ts`、`shell-env-cache.ts`、`codepuppy-endpoints.ts`(含 endpoint-route)、`process-fence-{profile,plan,workspaces}.ts`、`document-runtime.ts` / `document-python.ts` / `connector-launchers.ts` 的路径、`custom-provider-{truth,truth-write,records}.ts` / `provider-lifecycle.ts` / `network-egress-derived.ts`、`egress-grant-{truth,truth-write,records}.ts` 与 `network-egress-passes.ts`(→ `state/egress/`)、`official-connector-recipes.ts:48-52`(工作区真源路径)、`codepuppy-credential-table.ts:25`(`mainCredentialStores` 改用 `layoutPaths` 与 `credentialLayout`)、`package-mcp-activation.ts` 的 `connectorCredentials`(§4.6 只 `lstat` 遍历)、`codepuppy-automations.ts`、`ecosystem-import.ts`、`catalog-refresher.ts`(模型目录缓存)、`data-clear*.ts`(经注入的关闭钩子 `await PackagesStore.close()`)、`naming-migration*` 与 `keychain-name-migration.ts` 的退役:§4.1、§4.4、§4.6、§4.7、§5 一次性清理 | §4.1 路径函数 | 无 | **第一个提交 = `layoutPaths` + `CredentialLayout` + CF 清单冻结**,合入后 D 才开工;真引擎围栏判据随它。这个提交把 `credentialStores` 换成 `credentialLayout` 时,**同时**改 `packages/ext/src/policy/index.ts:52,117`(import 与交给受保护根的 `credentialLayout(...).fence` 两行),不留兼容别名 —— 否则 ext 在 L 与 D 之间编译不过 |
| alpha-code · lane D(账本,I-08) | `packages-store/` 新目录;ui-mac 全部 `ext-*` / `plugin-package-*` / `engine-explicit-config.ts` / `codepuppy-config-injection.ts` / `codepuppy-builtin-policy.ts`(`builtin_governance`)/ `mcp-server-records.ts` / `project-trust-truth.ts` / `codepuppy-connection-store.ts` / `official-connector-resources.ts` 的改接与删除;identity / behavior 改由主进程在拉起 sidecar 前写入 `state/engine/`(`codepuppy-config-injection.ts:235` 与 `sidecar.ts:327` 的写盘移到主进程,P-23,与 S14 I-45 同向);`electron.vite.config.ts:59` 的 worker 入口删除;**`packages/ext/src/` 的迁移**(import 改 `@codepuppy/kernel`、改读运行期快照、发 `package.crash`):§4.3、§4.5、§5 事务与恢复 | K 的类型;L 第一个提交的 `layoutPaths` / `CredentialLayout` | L 的第一个提交合入;K 的 §4.2 类型可先按本文实现,不等 K 合入 | 与 L 同版本发布(两者共用一次性清理) |
| alpha-code · lane C(目录消费) | `catalog-channels.ts`、`remote-catalog.ts`(`channel_state` 读写)、随包快照脚本、删除 `host-extension-package-contract/`:§4.8 桌面侧 | K 的 `decodePluginCatalogV2`;D 的 `PackagesStore` | K 合入 | **删除旧合同目录排在 D 合入之后**;W 的 v2 发布可达 |
| alpha-web · lane W(I-10) | v2 载荷生成、沿用签名链发布到 `/catalog/v2/`、v1 冻结保留、`catalog-channels-core.mjs` 收 `canonicalJsonBytes`、删除四套契约与 host pin、`catalog-publish-core.mjs` / `bin/check` / `deploy.sh` 改接、vendored 内核;其成员设计引用本文 §4.8 | §4.8 + vendored 内核 | K 的首个 tarball | C 的真机取数 |

仓内共享文件逐处归属:`index.ts`、`server.ts` 由 L、D 各自只改一处启动 / 接线调用;`packages/ext/src/policy/index.ts:52,117` 两行归 L 的第一个提交,ext 其余迁移归 D;`ext-ipc.ts` 归 D(IPC 名字与载荷形状不变,只换实现);
`sidecar.ts` 归 D(`package.crash` 路由);`electron.vite.config.ts` 的内核配置归 K、worker 入口删除归 D。冲突由后合入者解决。
发布顺序:K → L 第一个提交 → (L 其余、D 并行,同一个桌面版本)→ C(删旧合同目录在 D 之后)→ C 与 W 同一天切换(C 的桌面版发出前 W 不停续签 v1)。

**验证判据**(每条都能对已知的坏变红):

| # | 判据 | 已知的坏 |
| --- | --- | --- |
| V1 | 强制 safeStorage 不可用时登录:`<userData>` 下任何文件不含 refresh token 字节;重启后需要重新登录 | 今天 `codepuppy-auth.ts:209` 写出 `plain` |
| V2 | 四层内主进程写出的每个文件在 POSIX 上为 `0600`、目录 `0700`;首启新建的 `packages.db` / `-wal` / `-shm` 均为 `0600`;H-9 九处与 `savePkce` 无一处仍是裸 `writeFileSync` | 今天 `shell-env-cache.ts:88` 为默认 umask;只在打开前 chmod 时首建文件为 `0644` |
| V3 | 真引擎 + 生产围栏:读 `credentials/` 任一文件 EPERM;写 `settings.json` / `config.jsonc` / `state/` / `cache/` / `runtimes/pinned-files/` / `runtimes/connector-launchers/` 任一位置 EPERM;**同时**一次文档转换(LibreOffice 作业写 `runtimes/document-runtime/jobs/`)与一个连接器启动(`connector-runtime/` 下 TMPDIR)成功;引擎照常回答 | 从 CF 删去 `state/` 后写成功;把 `runtimes/` 并进 `state/` 后文档转换 / 连接器 EPERM |
| V4 | 在 begin / prepare / materialize / commit / after-commit 各点注入一次进程退出,重启后账本、包目录、凭据代、投影要么全旧要么全新;卸载后同会话重装同内容包、再在 GC 前退出,重启后该包目录仍在且可用 | 今天 `ext-transaction.ts` 的 16 个崩溃点之间的组合;按存储路径重放 GC 删掉活包 |
| V5 | 整包卸载(含 agent + MCP 条目)在一次事务内完成,无 `config busy` | P-05 |
| V6 | sidecar 进程树中无任何打开 `packages.db` 的句柄;引擎照常列出已装 MCP;ext 的 hook / LSP / 技能在 `ext-store/` 与 `skills-enabled.json` 不存在时照常工作(只读快照) | 快照缺 `packageRoot` / 条目定义时 hook / LSP 失去输入源 |
| V7 | 目录含一个 `minKernelRevision = KERNEL_REVISION + 1` 的包:其余包可装,它显示「需要更新 Code Puppy」;篡改载荷一个字节 ⇒ 整个集合被拒(R13);删掉 `cache/` 后喂旧序号(R5)、旧版本(R6)、同版本换字节(R7)⇒ 被拒;载荷 `version` ≠ 指针版本(R9)⇒ 拒装 | 序号 / 版本存缓存时删缓存即可回滚;载荷缺 `version` 时 R9 无从判 |
| V8 | alpha-web 发布脚本闭包中不含 alpha-code 除内核 tarball 以外的任何文件;钉只有锁文件完整性一处;送到 ECS 的文件不 import `node_modules` | 今天 `host-asset-parsers.mjs`;`catalog-switch.mjs` import 已删的 intake-core |
| V9 | 新版本首启后 §4.1 标「删」的旧位置全部不存在、`codepuppy-state` 在所有渠道都升级后不存在;应用以干净状态启动、可安装;选 1A 时无需重新登录、BYOK 仍可用 | 只在 `env/` 为空时删 base,而旧版本预建的空 `env/{dev,beta}` 让它永不为空;反过来只看 `env/` 为空就删 base:未升级的 prod 渠道扩展为空、但有 `fence-workspaces/prod.json` / `egress-grants/sites.prod.json` 时,dev 升级会把它们一并删掉 |
| V10 | 装一个带 MCP 密钥与 hook 密钥的包:引擎装载该 MCP 时代入成功(连接器认证通过);一个与包同名的另一个 MCP 服务器引用包级密钥路径 ⇒ 代入空串 | 密钥目录首段为 `<pkg>` 整数时 MCP 代入恒为空串 |
| V11 | macOS 上装一个带可执行 MCP / LSP 二进制的 copy 包,启用后能启动 | 全部文件设 `0444` 抹掉可执行位 ⇒ `EACCES` |
| V12 | 工作区里建 `credentials/codepuppy.env`(及 `auth.json`)的硬链接,作为 `{file:}` 引用交给连接器装载:`isStoreTarget` 判 true、文件从不被 `readFile` | `fence` 只列 `credentials/` 目录、不做身份遍历时硬链接判 false,`codepuppy.env` 内容被读出代入(P-22) |
| V13 | 安装一个带 symlink 节点的 copy 包:`package_files` 插入成功;手工插一行 symlink 带 `mode` 或 file 带 `target` ⇒ CHECK 拒绝 | `mode INTEGER NOT NULL` 让每个带 symlink 的包 commit 失败 |
| V14 | 卸载后立刻同内容重装、并在重装 commit 后立即 `close()`:重装后的包目录存在且可用,`close()` 在两次操作的 (e) 之后才关库 | `mutate()` 在 (c) 返回时,tx1 的 (d) 按旧活引用集删掉 tx2 刚引用的目录 |
| V15 | 在 prepare 写密钥的每一步注入退出(`registerSecretDir` 前 / 后、`mkdir` 后、写文件后):重启后 `credentials/{mcp,packages}/` 下不存在未被任何 `package_secrets` 或非终态 `tx_log` 引用的 `<txId>` 目录;staging 已设 `0o555` 时恢复也能删干净 | 先 mkdir 后登记 ⇒ 崩溃后留下无人认领的凭据代;删前不恢复可写位 ⇒ macOS `EACCES` |

## 9. 回滚

本设计删除旧位置的数据(§5 一次性清理),不可逆。回滚 = 装回旧版本:旧版本看到的是空的旧根,等同新装 —— 需重新安装扩展、重新登录;
选 1A 时登录凭据、BYOK 密钥、`codepuppy.env` 与 DB 备份已被改名到新位置,旧版本同样读不到(需重新登录 / 重填);新布局的四层文件留在原处、
不被旧版本读取。不设兼容期、不做双写(R1)。alpha-web 侧回滚 = 恢复续签 v1 命名空间的指针(v1 文件始终在,§4.8)。

## 10. 裁决与审查结论

| 送审前裁决 | 依据与适用版本 |
| --- | --- |
| R1 **不迁移旧扩展数据、不设双读**;新版本首启一次性清理旧位置。**owner 2026-11-30 裁决选定 1A**（原话「全部按照你的推荐。」）：在同一次清理里把已加密的 `codepuppy-auth.json`(仅 `{ v:1, enc }`)、已加密的 `codepuppy-byok-keys.json`、`codepuppy.env` 与 `codepuppy-db-backups/` 一次性 `rename` 到新位置(约 15 行,格式不变、无双读、无兼容层),21 套扩展旧存储照样清空 —— 升级后不用重新登录、不用重填 BYOK,只需重装扩展。 | CLAUDE.md 原则 6(owner 2026-11-13「不要考虑向后兼容」)、原则 9;先例 ADR-019 #428 修订「零读取、零迁移、零 dual-read」;第 1 轮审计核实 1A 技术可行(P-03、P-19);owner 2026-11-30 拍板「全部按照你的推荐。」 |
| R2 `<appData>/codepuppy-state` 退役,四层统一在每渠道一份的 `<userData>`;全部现役居民有去向(P-15、§4.1);owner 2026-11-30 已授权（原话「全部按照你的推荐。」）由 lane L 起草新 ADR 取代 ADR-019 的全局根条款与 ADR-028 §4/§5 的落盘部分 | P-01、P-02、P-15;owner 2026-11-30 拍板「全部按照你的推荐。」 |
| R3 凭据存放点物理迁入 `credentials/`。DESIGN-stored-credentials-fence「凭据文件留在原处」是那份工作为免迁移所做的范围选择,不是不变量;它的 C1 规则、最后文件规则位置、凭据表与交接点全部原样沿用,只换路径并新增 `package-by-key` 来源 | 该设计 §5「不做迁移:存放点的位置、格式、权限都不变」;P-13 |
| R4 DESIGN-upgrade-extension-manifest「磁盘上的文件不改形状」对安装器写入的条目不再成立:已装条目改由账本投影,不在用户文档里;用户文档由引擎直接读这一条不变。其 `CodePuppyExtensionSet` 未实现(P-12),本设计不依赖它;它实现时,§4.5 的两种投影即其「用户 / 项目作用域登记」的来源 | P-06、P-12 |
| R5 项目作用域安装记录从 `<project>/.codepuppy/installs.json` 移入主账本(随项目移动 ⇒ `scope-moved` fail-closed,与 ADR-028 §5 同语义) | ADR-028 §5 |
| R6 alpha-web 的 v1 命名空间冻结不删、不再续签;旧桌面在 v1 指针过期后按既有规则回落随包快照,自动更新走另一条 feed 不受影响。派发书「过渡期兼容 v0.2.x」不设(冻结不是兼容层:v1 不再更新) | CLAUDE.md 原则 6;P-09、P-21(删 v1 会被 `E_IMMUTABLE_REMOVED` 拒) |
| R7 不设 `mcp_servers` 表:用户自添服务器是 `created` 来源的单条目包 | ADR-040;K2 |
| R8 safeStorage 不可用时不落盘登录与 BYOK 凭据。受影响平台只有无钥匙串的 Linux(未支持);macOS 钥匙串与 Windows DPAPI 恒可用,支持平台上用户无感 | P-03、P-19;ADR-026 §1 |
| R9 sidecar 永不打开 `packages.db`;它需要的一切经 `ExtensionRuntimeSnapshotV1` 投影,它要写的(崩溃上报)经 `package.crash` 消息交主进程 | P-08、P-17 |
| R10 alpha-web 以 vendored tarball + 锁文件完整性消费内核,不做 npm 公共发布;ECS 远端不依赖内核 | P-10、P-21 |
| R11 目录按包携带 `minKernelRevision`,取代整份目录严格拒绝,消除双 PR 窗口 | P-10;ADR-028 §3 的严格性在包级保留 |
| R12 ADR-040「任何安装路径不写 `plugin[]`、不在引擎进程内跑第三方代码」与 I-06 选 B 的冲突不在本设计;本设计只在 IR / 账本 / 上报通道里表示 `hostCode`、`opencode-plugin` 条目与授权,不新增装载路径 | impharaon/alpha-work:INT-mcp-and-plugin-platform U-03;ADR-040 判据① |
| R13 PluginPackage 条目上限为 256；旧 V1 目录信封的 32 项上限不适用于真实插件包；`KERNEL_REVISION = 3` 不变 | S11-D 编排修订；真实 `@unfrgivn/opencode-config@3.0.6` 含 60 项 |
| R14 「state/ 可重建」措辞订正:I-05 原文的「可重建」只适用于 `cache/` 与 `runtimes/`;`state/` 是应用自写、不手改的状态,丢失等于丢装过的扩展,但不丢配置与凭据 | I-05 原文 |
| R15 IR 不另造:`PluginPackageV2` = 现行 `PluginPackage` v1 迁入内核 + 身份 / 要求 / 归属 / 宿主代码风险 / `bundled` 来源 / `opencode-plugin` 条目的增量 | P-16;CLAUDE.md 原则 6「复用现有权威」 |
| R16 `runtimes/` 是 `<userData>` 下与 `state/`、`cache/` 并列的 L4 目录,只把程序目录列入 CF;`runtimes/pinned-files/` 与 `connector-launchers/` 新入 CF 是**推断**围栏内进程不写这两处,由 V3 的真连接器启动验证,不成立时退回今天的不拒写 | P-14 |
| R17 凭据读表清单与 C1 围栏清单分开(`CredentialLayout`);新增 `package` 凭据用途,包级密钥永不被代入 MCP 配置 | P-13 |
| R18 事务 GC 不存待删路径,按活引用现算并容忍删不掉;after-commit 顺序 = 凭据推送回执 → 快照与投影 → 重载请求 → GC → done;`mutate()` 在 done 之后返回,单队列在此之前不放行下一个操作,`close()` 先排空队列 | P-04、P-18;第 1 轮 B2、第 2 轮 R2-M1 |
| R20 凭据代目录在 prepare 中逐个登记(`Staging.registerSecretDir`,独立小事务,登记提交后才 mkdir),不在 begin 预登记 | 第 2 轮 R2-M2:begin 时包 id 与 `<server>` 尚未解码 |
| R21 旧 base 只在全部按环境分文件的目录与 `env/` 都被非递归收空、base 只剩 `cas/` 时才删 | P-15;第 2 轮 R2-B1 |
| R19 自定义节点放 `state/custom-providers.json`,不进用户 `config.jsonc`、也不进 `packages.db` | P-20;§6 被否决的替代 |

| 轮/审查版本与范围 | 审计方 | finding 及处置 | 改了什么/验证证据 | 没改的及去向 |
| --- | --- | --- | --- | --- |
| 第 1 轮 · `eb6e97c656` · 全文(§4.3/§5 事务恢复、§4.6 围栏与凭据、§4.8/§10 目录与 I-06 边界、§8 lane、R1) | Gemini 4 Neon(xhigh,跨家族只读对抗审计),`RECOMMEND: REVISE` | **B1** 凭据代目录 `<pkg>/<generation>` 在 prepare 时不可知、恢复找不到、破坏 `rel[0]=<server>` —— 采纳 | 改 `credentials/mcp/<server>/<txId>/` + 非 MCP 的 `credentials/packages/<packageKey>/<txId>/` 与 `package` 用途;`tx_log.prepared_secret_dirs_json` 先登记后创建(§4.3、§4.7、§5,P-13,R17,V10) | — |
| 同上 | 同上 | **B2** Windows 锁 / 只读位 / 未 fsync / 重放删活包 —— 采纳 | prepare 内按可执行位落权并逐文件 + 整树 fsync;after-commit 改为推送 → 投影 → 重载 → 按活引用现算 GC,删前恢复可写位、`EBUSY` 等留待下次;commit 内删无引用 `package_files`(§4.3、§5,P-04,R18,V4,V11) | — |
| 同上 | 同上 | **B3** CF 整拒 `state/` 打断文档作业与连接器写盘、漏 `$CODEPUPPY_ENV_FILE`、C1 与读表耦合 —— 采纳 | 新增 L4 `runtimes/`(程序目录入 CF、作业与临时目录可写);保留 `$CODEPUPPY_ENV_FILE` CF 条;`CredentialLayout` 分 `fence` / `tables`(§4.1、§4.6,P-14,R16,R17,V3) | `pinned-files/` 与 `connector-launchers/` 入 CF 为推断,由 V3 验证(R16) |
| 同上 | 同上 | **B4** 旧根遗漏现役居民、`env/` 永不为空 —— 采纳,且补齐审计之外的 `instructions/`、`ecosystem-import.json`、`plugins/`、`governance-materialized.json`、`connector-config/`、`connector-secrets/` | §4.1 全部居民有去向(含 `builtin_governance` 表);清理改为删本环境部分后逐个非递归 `rmdir` 空目录再判 `env/` 空(§4.1、§4.3、§5,P-15,V9) | — |
| 同上 | 同上 | **B5** IR 与快照缺运行期字段、`opencode-plugin` 装不下 npm 源、无崩溃上报、ext 迁移无主 —— 采纳 | IR 改为现行 `PluginPackage` 迁入 + 增量(含 `opencode-plugin` 的 `file | npm` 与 `options`);快照带 `packageRoot` / 条目原样 / `options` / `secretRefs`;新增 `package.crash` 与 `report-crash`;ext 迁移归 lane D、C 删旧合同排在 D 后(§4.2、§4.3、§4.5、§8,P-16,P-17,R15,V6) | 护栏阈值与执行归 I-06 |
| 同上 | 同上 | **B6** 目录 V2 缺 `version` / `payloadBytes`、`channel_state` 不能判 R6/R7、ECS 零依赖与 v1 切换撞 `E_IMMUTABLE_REMOVED` —— 采纳 | 载荷加 `version` 与 `payloadBytes`;`channel_state` 加 `catalog_version` / `target_sha256`;v1 冻结不删;ECS 工具文件保持零依赖、`canonicalJsonBytes` 移入 `catalog-channels-core.mjs`(§4.3、§4.8,P-21,R6,R10,V7,V8) | alpha-web 脚本改接细节归 lane W 成员设计 |
| 同上 | 同上 | **M1** 端点键名不符、自定义节点回写用户配置 —— 采纳 | `endpoints: Partial<CodePuppyEndpoints>`;自定义节点进 `state/custom-providers.json`,经显式文件投影;三个读写模块归 L(§4.4、§4.5,P-20,R19) | — |
| 同上 | 同上 | **M2** 首建 `.db` / `-wal` / `-shm` 落默认 umask —— 采纳 | 预建 `0600` + 建表后与每次打开 chmod 三文件(§4.3,V2) | — |
| 同上 | 同上 | **M3** BYOK 语义写错、`keychain-name-migration.ts` 依赖被删模块 —— 采纳 | BYOK 明示 fail-closed + 回滚内存、`auth.json` 写失败不覆盖密文;`keychain-name-migration.ts` 随 `naming-migration*` 退役(§4.7,P-19) | — |
| 同上 | 同上 | **M4** lane 文件错配与漏主、L/D 耦合未解 —— 采纳 | §8 重排:`catalog-refresher.ts` 归 L;漏项逐个落主;共享文件逐处归属;L 第一个提交冻结路径与围栏清单后 D 开工;`PackagesStore.close()` 接 data-clear;C 删旧合同在 D 后(§4.3、§8) | — |
| 同上 | 同上 | **m1** `<userData>` 公式 —— 采纳 | P-01 订正为 `<appData>/<appId>`,注明测试勿按 `APP_NAMES` 拼 | — |
| 同上 | 同上 | **m2** 漏列根下子项 —— 采纳 | §4.1 增「根下保留」行,`layoutPaths` 带其名字 | — |
| 同上 | 同上 | **m3** 内核同步 SHA-256 与零依赖矛盾 —— 采纳 | 内核内置纯 TS 同步 `sha256Hex`(§4.2) | — |
| 同上 | 同上 | **m4** `savePkce` 裸写 —— 采纳 | 改走 `writeLayerFile`(§4.6、§4.7,P-03,V2) | — |
| 同上 | 同上 | ARCH-NOTE I-57 回执时序 —— 采纳 | after-commit (a) 推送并等回执,`mutate()` 返回语义与 I-57 一致(§5,P-18,R18) | 本分支基线尚不含 `ce806350d1`,lane D 开工前须 rebase 到含它的 `alpha` |
| 同上 | 同上 | ARCH-NOTE Bun Windows `node:sqlite` 关闭后钉住 WAL 句柄 | 不改设计;lane D 单测清理按 `packages/desktop/src/main/storage/state.test.ts:11` 同法处理 | 归 lane D plan.md |
| 第 2 轮 · `0faf7e5644` · 聚焦复审第 1 轮改动(§4.1 居民、§4.3 DDL 与写口、§4.5 快照、§4.6 凭据身份、§4.8 解码签名、§5 事务与清理、§8) | Gemini 4 Neon(聚焦复审,跨家族只读),`RECOMMEND: REVISE`;确认第 1 轮架构改动全部落地 | **R2-B1** 漏现役居民 `egress-grants/`;§5 步骤 3 只看 `env/` 空就删 base,会删掉未升级渠道的按环境文件 —— 采纳 | `egress-grants/` 入 P-15、§4.1(→ `state/egress/{sites.json,passes.jsonl}`,读写方不变)、§5、§8 lane L;步骤 3 改为只删本环境条目 → 非递归收空 `env/` 与全部按环境目录 → base 只剩 `cas/` 时才删(§2 P-15、§4.1、§4.6、§5,R21,V9) | — |
| 同上 | 同上 | **R2-B2** `fence` 只列 `credentials/` 目录后单文件凭据失去 `dev:ino`,硬链接绕过 `isStoreTarget` —— 采纳 | 保留 `fence` / `tables` 分开;`connectorCredentials` 对 `layout.fence`(除 `Crashpad/`)只 `lstat` 递归遍历,把普通文件身份并入 `identities`(§4.6,P-22,V12) | — |
| 同上 | 同上 | **R2-B3** 快照缺 `provider` / `name` / `optionDefs` / 带 `{ secret }` 的 `options` / 条目 `hostName` —— 采纳 | `ExtensionRuntimeSnapshotV1.packages[]` 补齐五项(§4.5,P-24) | — |
| 同上 | 同上 | **R2-B4** `decodePluginCatalogV2` 返回丢 `version` 与 `payload*` —— 采纳 | 冻结签名改为返回 `version` / `generatedAt` / `kernelRevision` 与逐包 `{ manifest, payloadUrl?, payloadSha256?, payloadBytes? }`;lane C 不在内核外解析原始 JSON(§4.8,V7) | — |
| 同上 | 同上 | **R2-M1** `mutate()` 在 (c) 返回,重装或 `close()` 与旧 tx 的 GC 竞态 —— 采纳 | 队列占位到 (e),`mutate()` 在 (e) 后返回;`close()` 改 `Promise<void>`、先拒新操作再排空队列(§4.3、§5,R18,V14) | — |
| 同上 | 同上 | **R2-M2** begin 时 `<server>` / `packageKey` 未知却要预登记凭据代 —— 采纳(选「逐个登记」而非把取源挪到 begin 前,取源要写 staging) | 新增 `Staging.registerSecretDir`,prepare 中先登记(独立小事务)再 mkdir;begin 只登记 staging(§4.3、§5,R20,V15) | — |
| 同上 | 同上 | **R2-M3** `package_files.mode NOT NULL` 与 symlink 节点无 `mode` 冲突 —— 采纳 | `mode INTEGER` 可空 + kind/mode/target 三者一致的 CHECK(§4.3,V13) | — |
| 同上 | 同上 | **R2-m1** lane L 首个提交使 ext 编译断裂;两处直接拼 base 路径的读者无主 —— 采纳 | L 的首个提交同时改 `packages/ext/src/policy/index.ts:52,117`,不留别名;`official-connector-recipes.ts:48-52`、`codepuppy-credential-table.ts:25` 归 L(§2 P-15、§4.6、§8) | — |
| 同上 | 同上 | **R2-m2** 自定义节点读写合并会破坏 `custom-provider-truth-write.test.ts` 的闭包判据 —— 采纳 | 保持三文件拆分,三者归 L(§4.4、§8);同形的 egress 三文件同样处理 | — |
| 同上 | 同上 | **R2-m3** 恢复与 prepare 失败删 `0o555` staging 会 `EACCES` —— 采纳 | 删除暂存与凭据代统一先递归恢复可写位(Windows 清只读属性)(§5,V15) | — |
| 同上 | 同上 | **R2-m4** `first-party-cache/` 重复列为根下项 —— 采纳 | §4.1 表中改为随 `connector-runtime/` 迁移(`connector-launchers.ts:186`) | — |
| 同上 | 同上 | **R2-m5** 同一 `SecretNeed` 两份时 `secretRefs` 指哪份未定 —— 采纳 | 有非 MCP 消费方 ⇒ 指 `credentials/packages/…`;只被 MCP 引用 ⇒ 指第一个 MCP 条目那份(§4.7) | — |
| 同上 | 同上 | 跨设计对齐(S14 I-45)identity / behavior 由 sidecar 写,迁入 CF 拒写的 `state/engine/` 后写不了 —— 采纳 | 改由主进程在拉起 sidecar 前写入,与搬路径同一改动,归 lane D(§4.1、§8,P-23) | S14 设计不在本仓,对齐依据为派发书转述的 I-45 |
| 同上 | 同上 | 新发现(本轮作者自查):`passes.jsonl` 是追加写,不能走整份替换的 `writeLayerFile`;两份真源测试的「不在可写集固定行之下」判据迁入 `state/` 后不再成立 | §4.6 列为只收权限的例外(`appendFileSync` 带 `0o600`);判据改为 CF 的 `state/` 行覆盖,由 V3 判 | — |

### S11-L Step 2 编排裁定（2026-11-30）

- REQ-089 已退役 surface 模式；`SurfaceFailure` 是运行状态，归 `AppStateV1.surfaceFailures`，更新保留兄弟字段，损坏按空并记一行，写失败照旧 fail-closed。
- `endpoint-routing.ts`、注册表加载器及 `endpointRouteSelection()` 独占归 S13-C；S11-L 保留端点 API，仅迁移钉选、发现缓存与引擎路线文件。
