---
id: DESIGN-data-sovereignty-migration-i45
title: 数据、存储与会话主权迁移技术设计
summary: 独立桌面目录、引擎数据与配置根，首次启动只复制并保留来源；冻结启动同步/异步分段、凭据引用改写与旧根 C1、WAL 快照、G4 由 main 写、与四层布局的边界、最小 L3 接缝及降级与清空的数据语义。
kind: tech-design
status: approved
version: 4
spec: "../specs/data-sovereignty-migration-i45/spec.md"
spec_version: 1
review:
  rounds: 2
  reviewed_sha: "3412b973ea"
  verdict: pending
owners: [owner]
last_reviewed: 2026-11-30
---

# 数据、存储与会话主权迁移

## 1. 基线与局部取代

本稿按 S14 派发书定稿技术决定；用户结果由 [SPEC-data-sovereignty-migration-i45 v0](../specs/data-sovereignty-migration-i45/spec.md) 持有。规格待 owner 批准，本设计保持 `status: draft`；§10 已裁决决定登记为 [ADR-053](../../.claude/rules/adrs/ADR-053-data-sovereignty-independent-roots.md)（accepted 不代表已实现）。覆盖派发项 D1–D5：旧决定取代、桌面复制、引擎迁库、G4 与 I-46 余项、并行边界和红绿判据。v2 按第 1 轮独立审计（Gemini 4 Neon，`REVISE`）逐项修订；v3 只修第 2 轮聚焦审计在 v2 上找到的 6 项残留，处置均见 §10。

依据：[上游升级意图 I-45/I-46/I-47](https://github.com/impharaon/alpha-work/blob/e0eebb026901837688e1a713ba29f797976ec36c/docs/intents/INT-upstream-upgrade-readiness.md)、[Scope 14 支柱 B/C](https://github.com/impharaon/alpha-work/blob/e0eebb026901837688e1a713ba29f797976ec36c/governance/audits/2026-11-30-full-portfolio/scope-14-upstream-seam-sovereignty.md)、[四层配置意图 I-05](https://github.com/impharaon/alpha-work/blob/e0eebb026901837688e1a713ba29f797976ec36c/docs/intents/INT-unified-config.md)。代码基线 `a628288895f0de870cd6cea08bedc36eede5e44f`；另消费 S10 `e772ea4d47e560bd4d4cac8c02d806fbed2dd09f` 的 I-46 增量与 S11 [`0faf7e5644`](https://github.com/impharaon/alpha-code/blob/0faf7e5644d0498dd9c73c9de076d1b15724704b/docs/specs/plugin-package-v2-and-config-4layer/design.md) 的四层布局，不重复实现。

**以下局部决定已由 owner 2026-11-30 裁决并登记在 ADR-053；其他条款仍有效，规格/设计批准状态见上文：**

| 旧条款 | 替代决定 |
| --- | --- |
| [启动配置设计 §4.7、R17](../specs/upgrade-bootstrap-config/design.md)：`<globalRoot>/engine-global`、只换配置根，「数据根与会话库不动」 | 本稿 §4.1–4.4：三个根均独立；G4 放入本渠道 `U/state/engine/engine-global`；复制后旧根保留 |
| 旧 G4 §4.7 及其表 C4、R23：sidecar 监听重写出厂层、`<globalRoot>/codepuppy.engine.jsonc` 存用户最后可用副本 | 本稿 §4.4：G 的导入层、出厂层与 `U/state/engine/user-last-good.jsonc` 全部由 **main** 写；sidecar 只读 |
| [ADR-047 后果第 289 行](../../.claude/rules/adrs/ADR-047-opencode2-engine-generation.md#后果)：共享库、数据目录，本票不搬目录 | 本稿 §4.3、§5、§9：独立根与 SQLite 一致快照；不得因独立 OpenCode 的 `auth.json` 阻断正常启动 |
| 旧 G4 §9/R24：revert 后直接回共享根即为回滚 | 本稿 §9：恢复旧读方不会覆盖新根；两边后续写入各自保留，不做双写或覆盖式回灌 |
| 旧 G4 §4.7/R23 对 Console 的间接隔离 | §4.5：在宿主内置插件装载入口排除 Console，策略插件继续受保护 |

上述局部 supersession 现由 [ADR-053](../../.claude/rules/adrs/ADR-053-data-sovereignty-independent-roots.md) 登记；不能把整份 ADR-047 标为失效。生产接管与 authority registry 同步仍由实现 PR 交付，本次仅落文档。派发书指定 `docs/design/`，因此本稿位置是对通用 `docs/specs/<slug>/design.md` 规则的本次明确例外，唯一有效正文在此。

## 2. 地面真相与调查边界

只核对能改变路径、复制、启动顺序、配置发现、凭据引用和插件装载决定的事实；以下入口已闭合，不追查 I-47 的 Effect 合并或扩展账本改造。P-13 起为第 1 轮审计后、P-21 起为第 2 轮审计后在同一代码基线复核的事实。

| 编号 | 事实与证据（除另注外均为代码基线） |
| --- | --- |
| P-01 | `ui-mac/src/main/index.ts:212–216,487,517–521` 把桌面数据设为 `appData/ai.opencode.desktop[.beta/.dev]`；上游 `desktop/src/main/constants.ts:18–20` 使用相同 ID。打包身份早已是 `com.tide.codepuppy[.beta/.dev]`，见 `ui-mac/electron-builder.config.ts:83–92`。`brand-guard.test.ts:28–34` 逐字冻结运行时 `APP_IDS` 的旧值 |
| P-02 | `user-data-layout.ts:4–28`、`store-keys.ts:1–14`、`codepuppy-app/src/utils/persist.ts:27–30,349–363` 给出真实文件名、设置键和前端 store 文法；`store.ts:12–27` 延迟打开 store，允许在第一次读前完成切根 |
| P-03 | `codepuppy-environment.ts:71–79,144–169` 的现行宿主真源是 `appData/codepuppy-state/env/<env>`，不是 `~/.codepuppy`；`naming-migration.ts:93–147` 会改名与撤销，不能直接在共享旧桌面目录运行它 |
| P-04 | `util/src/global-roots.ts:4–19` 在模块求值时捕获 XDG，拼接末段 `opencode`；`util/src/global.ts:50–84` 已有 `Global.layerWith`，只覆盖 `data` 不会自动重算 `log/repos/bin` |
| P-05 | 实际嵌入入口是 `ui-mac/engine/engine-embed.ts:62`；`server/src/routes.ts:134` 在内部重新创建 `Global`；仅改外层服务不足以隔离数据 |
| P-06 | `engine-paths.ts:17–42`、`db-safety.ts:36–53`、`engine-legacy-credentials.ts:29–31`、`data-clear.ts:27–29` 当前重复消费旧数据根；`sidecar.ts:323–326` 在引擎 import 前设置 state；ext 的 `policy/index.ts:87–89` 仍按环境算数据根（已登记 K2 偏离） |
| P-07 | `engine-legacy-credentials.ts:34–60` 因共享 `auth.json` 拒 fork；引擎迁移 `core/src/database/migration/20260805200742_import_legacy_credentials.ts:18–28` 从 `Global.Service.data` 读它，而非从 `database.path` 的父目录读 |
| P-08 | `db-safety-boot.ts:48–71` 自行推导目标，Windows 因无可信 sqlite CLI 跳过安全带；`db-safety.ts:58–62,210–244,291–301` 已明确 WAL 不能用 `immutable=1` 绕过，恢复不能混入旧 `-wal/-shm` |
| P-09 | `process-fence-profile.ts:53,65–69,127–172` 的 W3/W4、CF-1/8/11 与 `configFenceLocations` 是围栏权威；W2（当前环境根）与 W6（`<XDG_CONFIG_HOME>/opencode`）已删，环境根改为 CF-1 拒写（`:140–141,172`），配置目录为 CF-8（`:152`） |
| P-10 | 实际配置加载器为 `core/src/config.ts`；`:317–340` 仍合入 integrated，wellknown 文档已被既有 I-13 L3 移除；但 `:394–430` 仍订阅 `Credential.Event.Switched` / `WellKnown.Event.Updated` 并每 10 分钟 `wellknown.refresh()`（快照非空时）。`config/discovery.ts:78–81` 用 `globalRoots.includes(current)` 精确比较，子目录不被排除；`util/src/fs-util.ts:269` 已有 `FSUtil.contains` |
| P-11 | `core/src/plugin/internal.ts:246–255,306–323` 提供内置插件列表，`guarded = {OpencodePlugin.id, ConfigPolicyPlugin.Plugin.id}`（`:306`）使二者不能经配置移除；S10 移除 29 个 provider 及 models.dev/wellknown/browser，但 Console 尚在。`engine-server-options.ts:65–69` 仍允许环境把 models fetch 打开；`util/src/codepuppy-bootstrap.ts:42,243` 只要求 `engine.modelsFetch` 是任意 `boolean` |
| P-12 | 本机一次性临时库探针：Electron **42.3.3 / Node 24.15.0 / SQLite 3.51.3** 有 `node:sqlite.DatabaseSync` 与 `backup`；只读源连接备份含未 checkpoint 的 WAL 尾行，目标 `integrity_check=ok`、checkpoint `busy=0`，源关闭 WAL 后仍能只读打开，退出 0。另核固定读事务：快照 1 行、源另连后写至 2 行，backup 仍为 1 行，退出 0。仅证明该运行时能力，不冒充真实会话迁移或 Windows 验收 |
| P-13 | `migrate.ts:15–34,76–98` 是上游 Tauri→Electron 迁移：新 store 无 `tauriMigrated` 时扫描 `ai.opencode.desktop[.beta/.dev]` 下**全部** `*.dat` 并写入当前 userData 的同名 store；`index.ts:904` 每次启动无条件调用（onboarding 测试除外）。在 macOS/Windows 上该目录就是旧 Electron userData。唯一非生产读者是 `settings-surface-ratchet.test.ts:9,81–87`。ui-mac 只有 electron-builder 打包（`electron-builder.config.ts`，ADR-003/012），未发现 Code Puppy 发过 Tauri 版的证据（推断） |
| P-14 | 凭据存放点唯一清单 `codepuppy-secret-files.ts` 的 `credentialStores()`：userData 下 6 项 `codepuppy-secrets/`、`codepuppy-mcp-secrets/`、`codepuppy.env`、`codepuppy-auth.json`、`codepuppy-pkce.json`、`codepuppy-byok-keys.json`（名取 `user-data-layout.ts:10–27`）+ `Crashpad`，同一清单经 `process-fence-plan.ts:557,598–619` 落成 C1，也供 main 的别名判断；`planCredentialStores` 对每项先 `realpath(dirname)`，父目录不存在即抛错。sidecar 凭据表按 `path.resolve` 后的绝对路径精确查（`util/src/codepuppy-credentials.ts:125–133`）。`gcMcpSecretVersionsLocked`（`codepuppy-mcp-secrets.ts:534–575`）把配置里未被 `{file:}` 引用、且早于 10 分钟（`:28`）的版本文件删除。`{file:}` 引用是写死的绝对路径（`:41,224`），存于 `codepuppy-state` 的 `codepuppy.jsonc`、`mcp-servers/<env>.json`（`mcp-server-truth*.ts`）与 `ext-store/*/package-settings.json` 的 `secretRefs`（`shared/installed-plugin-settings.ts:8`） |
| P-15 | 启动顺序（`index.ts`）：`setPath("userData")` `:517` → `chdir(ensureEngineScratchCwd(U))` `:525` 建 `U/engine-scratch-cwd` → `initLogging()` `:529`（其内 `logging.ts:39` 调 `rotateServerLogs()`，轮转 `XDG_DATA_HOME/opencode/log` 与 `U/opencode/log`，`logging.ts:162–184`）→ `initCrashReporter()` 建 `U/Crashpad` → 单实例锁 `:597` 建 `U/Singleton*` → `runNamingMigrationBoot` `:619` → `runNamingMigrationDbStep` `:646` → `runKeychainRenameStep` `:657` → 环境根冻结 `:665–667`。`keychain-boot-order.test.ts:184–188` 要求改名步在锁、`app.setName`、`runNamingMigrationDbStep` 之后且在第一个 `yield*` 之前。`runNamingMigrationDbStep` 以 `resolveDbPath(env)` 定库（`naming-migration-db.ts:108–118`），即今天的共享旧库。`runNamingMigrationBoot` 读到 `running` 日志就立即 `undoAll()`（`naming-migration.ts:105–118`），没有只读恢复模式。`otherChannelUserData` 只列现行 `APP_IDS`（`index.ts:626`）；`otherChannelRunning` 只把可执行名匹配 `Code Puppy|Code Puppy Beta|alpha-code` 的进程算作在跑（`naming-migration.ts:429–440`） |
| P-16 | G4 写方：现行显式配置写入与其输入监听都在 main（`engine-explicit-config.ts:109,189–205`，注释「监听跑在 main 里」），写盘登记表把它们登记为 `main-only`（`scripts/process-fence-write-sites.tsv:69–79`）。`codepuppy-identity.md` / `codepuppy-behavior.md` 今天由 sidecar 侧注入直接写进 userData（`codepuppy-config-injection.ts:228–238`） |
| P-17 | `data-clear.ts:19,157`：级别只有 `credentials | data`；`engine-auth`、`engine-mcp-auth`、`engine-data` 三项标 `shared: true` 并写「与 opencode CLI 共享」（`:51–71,190–194`），仅在 `includeShared` 时删（`:229`）。清空不写任何防回灌记录 |
| P-18 | main 的引擎 XDG 消费点：`server.ts:364,372` `preplanConfigFenceRoots` 与 `:386–398` `planProductionFence` 读 `process.env`/`sidecarEnv`；`:532,554,573` `resolveShellProbeRoots` 读 `process.env`；`:625` 在 main 里写 `process.env.XDG_STATE_HOME ??= userDataPath`；`:714` 建 `sidecarEnv`；`:924` `publishPluginDataHome(...dataHome)`。`codepuppy-bootstrap-build.ts:49` 导出变量表只有 `OPENCODE_CONFIG_DIR`、`XDG_CONFIG_HOME`、`XDG_DATA_HOME`、`CODEPUPPY_USER_WORKSPACE_DIR` |
| P-19 | 插件包数据目录 = `<dataHome>/opencode/plugin-data/<sha256(packageId)>`（`shared/installed-plugin-settings.ts:26–28`，`plugin-package-data.ts:16–30`）；`InstalledPluginSettingsV1.dataHome` 是落盘字段（`:8`），被 `shared/plugin-mcp-config.ts:71,85`、`ext-package-uninstall.ts:119`、`plugin-package-config.ts:46,57` 与 ext `plugin-package-invocation.ts:93,199` 直接读 |
| P-20 | S11 `0faf7e5644`：P-01 定义每渠道 `<userData> = <appData>/<appId>`（未写 ID 值）；§4.1 四层树把显式配置、模型底表、behavior/identity 放进 main 写、sidecar 读的 `state/engine/`，DB 安全带备份在 `state/backups/`；但 `:176` 对旧位置「删」、`:199` 写引擎数据目录「不动」、R1（`:682`）「不迁移旧数据」并待 owner 拍板 |
| P-21 | 单实例锁之前对 U 的写入只有四处：`engine-scratch-cwd/`（`index.ts:525`）、`initLogging()`（`:529`）经 `logging.ts:26,111–115` 的 `initRunDirectory()` 无条件建 `U/logs/<stamp>/`（启动时间线也写进去）、`initCrashReporter()`（`:539`）建 `U/Crashpad`、锁（`:597`）建 `U/Singleton*`；`:536–600` 之间别无 userData 写入。`app.whenReady()` 在 `:813`，晚于 §4.2.3 的 ①–⑦ |
| P-22 | `shell-env.ts:7–26`：`applyTrustedShellEnvironment` 对 8 个根键（`HOME`、4 个 `XDG_*`、`OPENCODE_CONFIG_DIR/CONFIG/DB`）把 `context.env[key]` 写回目标环境，只有列在 `defaults` 里的键才删除。`server.ts:532–546` 的 `resolveShellProbeRoots` 把同一份根值同时放进探针子进程的 `env`；`:573–578` 的 `preferAppEnv` 以 `process.env` 为目标调用它。因此 `env` 里放什么，用户导出过的根键在 main 里就变成什么 |
| P-23 | `{file:}` 引用的路径形状：MCP 密钥引用由 `codepuppy-mcp-secrets.ts:38–41,223–224` 以 `path.join(userDataPath, …)` 拼出，是**词法**路径（不 realpath）；凭据表键为 `codepuppy-secret-files.ts:268` 的 `path.resolve(store.path)`，查表为 `util/src/codepuppy-credentials.ts:125–128` 的 `path.resolve`，同为词法形。云 MCP 的头把令牌嵌在字符串中间：`"Bearer {file:…CODEPUPPY_MCP_TOKEN}"`（`cloud-sidecar-config.ts:4`）；`secretRefs` 每个值是整段 `{file:…}`（`shared/installed-plugin-settings.ts:12`）。#1569 改名器的路径前缀表（`naming-migration.ts:230–239`）只改写 `join(layout.userData, 旧名)`，即**运行它的那个 U** 下的旧名；凭据存放点的 6 个历史名见 `naming-migration-map.ts:15–34` 的 `LEGACY_USER_DATA`：`alpha-auth.json`、`alpha-pkce.json`、`alpha-byok-keys.json`、`alpha-secrets`、`alpha-mcp-secrets`、`alpha.env` |
| P-24 | `data-clear.ts:28` 的 `engineDataDir(env, home)` 按 `XDG_DATA_HOME` 推出旧共享 `…/opencode`。生产调用者共四处：`index.ts:985–988` `runBootDanglingSweep`、`:1002` `sweepLegacyCloudMcpAuthEntry`（`cloud-mcp-auth-sweep.ts:57–77` 会改写 `<data>/mcp-auth.json`）、`:1603–1607` respawn 前的 `sweepEngineConfigDanglingUnlocked`、`data-clear-boot.ts:70`。命令：`grep -rn "engineDataDir(" packages/ui-mac/src/main --include=*.ts` |

外部语义依据：[Electron appData/userData](https://www.electronjs.org/docs/latest/api/app#appgetpathname)、[safeStorage 的平台密钥提供方](https://www.electronjs.org/docs/latest/api/safe-storage)、[SQLite online backup](https://www.sqlite.org/backup.html)、[checkpoint 返回值](https://www.sqlite.org/pragma.html#pragma_wal_checkpoint)、[WAL 只读与共享内存](https://www.sqlite.org/walformat.html)。P-12 以实际 Electron 版本为准，不能拿系统 Node 的版本代替。

## 4. 接口契约

### 4.1 路径与四层布局的交界

渠道使用现有 `AppEnvironment = prod | beta | dev`；未打包仍为 dev，不跨渠道搬入。`A = app.getPath("appData")`，`U = A/<桌面数据 ID>`。复用打包身份，**不修改 bundle ID、安装路径、应用名或钥匙串名**。

| 渠道 | 桌面数据 ID | macOS | Windows | Linux |
| --- | --- | --- | --- | --- |
| prod | `com.tide.codepuppy` | `~/Library/Application Support/com.tide.codepuppy` | `%APPDATA%\com.tide.codepuppy` | `${XDG_CONFIG_HOME:-~/.config}/com.tide.codepuppy` |
| beta | `com.tide.codepuppy.beta` | 同上目录加 `.beta` | 同上目录加 `.beta` | 同上目录加 `.beta` |
| dev | `com.tide.codepuppy.dev` | 同上目录加 `.dev` | 同上目录加 `.dev` | 同上目录加 `.dev` |

表中是默认值；生产用 Electron 返回的绝对 `A`，不手拼 Windows HOME。同渠道旧根 `L = A/ai.opencode.desktop[.beta/.dev]`，是唯一迁移来源。`sessionData` 指向新 U 的独立 Chromium 存储（测试态继续用测试根）；旧 `Singleton*`、浏览器 profile 均不接管。运行时 `APP_IDS` 改为上表值，`LEGACY_APP_IDS` 保留旧三值，仅供 §4.2 来源判定、§4.2.3 的锁检查与 §4.3 围栏段的 C1。

四层布局的**唯一权威是 S11 `0faf7e5644` §4.1 的 `U/` 树**；本稿只补它没写的两件事：`U` 的 ID 值（上表）与引擎 D/C/S 的位置（§4.3）。I-45 先切 **U 的身份**并保留当前文件读法；I-05 才做字段整合。下表只列交界，不另立树：

| 层 | 最终位置（以 S11 为准） | I-45 边界 |
| --- | --- | --- |
| 偏好 | `U/settings.json` | I-45 暂存复制的 `default.dat`、`opencode.settings`、`opencode.updater`，I-05 转换这些**新 U 内副本** |
| 能力 | `U/config.jsonc` | I-05 接入前仍由启动文档 `paths.userConfig` 指向现行环境的 `codepuppy.jsonc`；接入时一次换指针，不双读。G4 出厂层/导入层是低优先级引擎输入，不是第二份用户真源 |
| 凭据 | `U/credentials/`（C1） | I-45 先复制原有密文及现行 secret 文件，并改写引用（§4.2.2）；不改密钥身份、不要求重新登录、不把新明文写进 marker |
| 宿主状态/缓存 | `U/state/`（CF）、`U/cache/` | G4 固定为 `U/state/engine/engine-global`；用户最后可用副本 `U/state/engine/user-last-good.jsonc`；迁移收据与暂存 `U/state/migrations/`（**C1**，§5.1）；原始快照 `U/state/backups/` |
| 引擎运行数据 | 下文 D/C/S；引擎拥有会话、日志、repos、锁等写入 | **不放在宿主 `state/` 内**；W4/W5 仅放行引擎根，CF/C1 保护原样保留 |

`user-data-layout.ts` 拥有 U 内路径名；`engine-paths.ts` 拥有引擎命名空间派生，DB 文件名及覆盖优先级仍调用既有 `resolveDbPath`，传入有效 XDG，不重写另一份推导。现行 `codepuppy-state` 的 CAS/安装/授权真源不在 I-45 内搬迁或删除，只按 §4.2.2 改写其中指向旧 U 的引用；I-05 接入后的账本替换由 I-05 自己负责。

### 4.2 切片 1：userData 首启复制（同步）

#### 4.2.1 来源资格与白名单

**来源资格**：L 内至少有一项现行 `codepuppy-auth.json`、`codepuppy-byok-keys.json`、`codepuppy-connections/records.json`，或 `codepuppy-naming-migration/journal.json` 的 `status === "complete"`；历史 `alpha-*` 仅按现有 `LEGACY_USER_DATA` 有限表识别。判的是产品痕迹与结构，不读秘密做识别。没有产品痕迹的纯上游安装直接新建 U，记 `outcome: "empty"`，**不扫描、不导入它的任何 store、`*.dat` 或会话库**。文件名不是凭据授权证明。

**Tauri 迁移退役**：`migrate.ts` 与 `index.ts:904` 的调用在切片 A 删除（P-13）。新 U 没有 Tauri 前身；有资格的旧 Electron 根中的 `.dat` 只经下表白名单复制，纯上游根永不被读。不保留「按资格门控后再扫 `*.dat`」的第二条路径。

有资格时，**复制白名单到新 U 的同名相对位置**；不使用 `codepuppy-*`、`*.dat` 通配整搬：

| 类别 | 精确白名单 |
| --- | --- |
| 现行凭据/连接 | `codepuppy-auth.json`、`codepuppy-pkce.json`、`codepuppy-byok-keys.json`、`codepuppy-secrets/`、`codepuppy-mcp-secrets/`、`codepuppy.env`、`codepuppy-connections/` |
| 用户内容/偏好 | `codepuppy-endpoints.json`、`codepuppy-surfaces.json`、`default.dat`、`opencode.settings`、`opencode.updater` |
| 前端状态 | `opencode.global.dat`；整名匹配 `^opencode\.(workspace|draft)\.[A-Za-z0-9._-]+\.[A-Za-z0-9._-]+\.dat$`、`^opencode\.window\.[A-Za-z0-9._-]+\.dat$` 的普通文件（文法来自 P-02，不猜新格式） |
| 恢复/去重证据 | `codepuppy-db-backups/`、`chat-archive-cursor.json`、`artifact-quota-machine-id`；`codepuppy-naming-migration/` **仅当其 `journal.json` 的 `status === "complete"`** 时整目录复制到同名位置（作为已完成收据，新 U 的改名器读到即跳过） |
| 可重建但首启保留的缓存 | `codepuppy-live-models.json`、`codepuppy-byok-catalog.json`、`codepuppy-applied-catalog.json`、`codepuppy-discovered-endpoints.json`、`codepuppy-shell-env.json`、`remote-catalog.json`、`catalog-channel-state.json` |
| 更早的 Code Puppy 名称 | 只复制 `naming-migration-map.ts:15–34` 的 `LEGACY_USER_DATA` 精确值；若对应现名也在，现名生效、旧名字节留在迁移保留区。改名器只在新 U 上操作 |

`codepuppy-identity.md`、`codepuppy-behavior.md` 不复制：它们是每代注入生成的文件，切片 C 起由 main 写到 `U/state/engine/`（§4.4）。L 中 `codepuppy-naming-migration/journal.json` 为 `running`（或任何非 `complete`）时：**不复制到 `U/codepuppy-naming-migration/`**；把该目录只读归档到 `U/state/migrations/user-data/legacy-naming-journal/`，并在 marker 的 `notes` 记 `legacy-naming-journal-unfinished`。新 U 的改名器不会看到它，按新 U 与环境根的实际状态重新规划；不对 L 执行任何 undo。

不复制 `Local State`、`Preferences`、`Cookies`、`Network`、`Local Storage`、`IndexedDB`、`Partitions`、`Cache`、`GPUCache`、`Crashpad`、`Singleton*`、锁/临时文件、未知文件。`pinned-files`、`connector-launchers`、`connector-runtime`、`first-party-cache`、`document-runtime` 和 `package-managers` 用既有固定清单在新根准备；不把旧可执行文件当新信任证据。`codepuppy-engine-config/` 是生成物，在新 U 重建。

共享历史根中的通用 store 和 DB 没有可靠的逐值产品归属列。**有产品痕迹时复制的是历史共享视图的快照，可能含上游写过的偏好/会话；不伪称能自动分出每行是谁的。**来源始终保留，纯上游安装不导入。新会话/草稿自切换起各自隔离。

加密文件按字节复制，保持现行 `Code Puppy` / `Code Puppy Beta` / `Code Puppy Dev` 名字及 OS 密钥后端；使用现有 auth/BYOK 解密探针核对副本（在钥匙串改名步之后的既有探针位置，P-15），其他密文由其既有 reader 核对。Windows 同一用户 DPAPI、Linux 同一 secret-store 后端需要打包实测，不能以 macOS 结果代签。不得为了通过探针改名、删除上游 OpenCode 的钥匙串项。旧 PKCE 只保留字节，不据此自动重放登录。

**目标已有数据**（`existing-target`）的判定只在 user-data 片既无 marker、也无 §4.2.3 的 1a 日志时进行，并忽略启动期必然先于切片 1a 出现的条目（P-21）：`engine-scratch-cwd/`（`index.ts:525`）、`logs/`（`index.ts:529` → `logging.ts:111–115`）、`Crashpad/`（`:539`）、`Singleton*`（`:597`），以及**唯一子项是 `migrations/` 的 `state/`**（`state/` 下另有任何条目，如 `state/engine/`、`state/backups/`，就计入）。除此之外 U 内任一条目存在即视为目标已被使用，不复制，记 `existing-target`。启动顺序以后若在切片 1a 之前新增对 U 的写入，必须同步加进这张忽略表，否则首次升级会被误判为 `existing-target` 而跳过迁移；V2 的首启用例守住这一点。

#### 4.2.2 凭据引用改写（切片 1 的一部分）

复制后，L 内凭据存放点的 `{file:}` 绝对引用必须在任何凭据表构建、MCP 密钥 GC 或 ext 读取之前改指新 U，否则凭据表查不到值，GC 会把新 U 的版本文件判为未引用而删除（P-14）。

```ts
// ui-mac main，切片 1b 内同步执行；唯一改写规则
type CredentialRefRemap = {
  // L 的两种形：path.resolve(L) 与 realpathSync(L)（去重；L 不存在时本片不运行）。
  // 引用由 path.join(userData, …) 写成（P-23），用户目录含符号链接时与 canonical 形不同，两种都要认。
  fromPrefixes: readonly string[]
  // path.resolve(U)：与凭据表键 path.resolve(store.path) 同形（P-23）；不用 realpath，否则查表落空
  to: string
  // 存放点名映射：credentialStores() 的 6 个现名映到自己；LEGACY_USER_DATA 的 6 个历史名映到现名：
  //   alpha-auth.json → codepuppy-auth.json      alpha-pkce.json   → codepuppy-pkce.json
  //   alpha-byok-keys.json → codepuppy-byok-keys.json  alpha-secrets → codepuppy-secrets
  //   alpha-mcp-secrets → codepuppy-mcp-secrets  alpha.env         → codepuppy.env
  names: ReadonlyMap<string, string>
  rewrite(value: string): string
}
// rewrite：对字符串中每个 /\{file:([^}]+)\}/g 记号（可嵌在字符串中间，如 "Bearer {file:…}"）取出 p；
// 若存在 prefix ∈ fromPrefixes 与 [old, cur] ∈ names，使 base = path.join(prefix, old) 满足
// p === base 或 p 以 base + path.sep 开头，则该记号换成 `{file:${path.join(to, cur)}${p.slice(base.length)}}`；
// 其余记号与记号外的文本逐字不变。无任何记号命中时返回原值。
```

L 下的历史名引用只出现在跳过 #1569 改名、从更早版本直升的安装里：L 的历史名文件经 §4.2.1 最后一行白名单复制进 U 后，由步骤 ④ 的改名器在 U 内改成现名，但改名器的路径前缀表只认运行它的那个 U（P-23），配置里指向 `L/alpha-*` 的引用两步都不会改；本表的历史名一行就是为此而设，且直接映到现名，与 ④ 之后 U 内的实际文件名一致；④ 返回 `failed` 时启动 `app.exit(1)`（`index.ts:634–638`），⑦ 不会在改名未完成时运行。若同一存放点的现名与历史名在 L 中同时存在，§4.2.1 已定现名生效，引用同样映到现名。

作用范围（只这三类文件，均在当前环境根 `codepuppy-state/env/<env>` 及其兄弟目录内）：`codepuppy.jsonc` 中所有字符串值；`mcp-servers/<env>.json` 中所有字符串值；`ext-store/*/package-settings.json` 的 `secretRefs`。改写在既有配置锁内对每个文件用 `writeFileAtomicSync`；内容不变则不写。改写后的值不再以任何 `fromPrefixes` 开头，重复执行幂等，崩溃后从头再跑即可，无需 undo。所有文件处理完才写 user-data marker（§4.2.3 步骤 ⑦）；`files` 记被改写的相对路径，不记内容。同一步把 `package-settings.json` 的 `dataHome` 改为本代 `EngineStoragePaths.dataHome`（§4.3，P-19），使 ext 与 main 读到的插件数据目录落在新 D。

#### 4.2.3 启动分段（冻结在 `keychain-boot-order.test.ts`）

```
① setPath(userData=U) → chdir(U/engine-scratch-cwd) → initLogging()（不再轮转引擎日志）→ initCrashReporter()
② app.requestSingleInstanceLock()
③ 切片 1a：U 白名单复制（同步，源只读）→ 日志记 phase "1a-published"  ← 新增，锁之后、改名器之前；不写 marker
④ runNamingMigrationBoot（只在新 U 上；otherChannelUserData = 其他现行渠道 U ∪ 三个 LEGACY_APP_IDS 的 A/<id>）
⑤ runNamingMigrationDbStep(journal, { database: EngineStoragePaths.database })  ← 目标库，首迁时不存在 ⇒ 无操作
⑥ runKeychainRenameStep
⑦ 环境根冻结（index.ts:665–667）→ 切片 1b：凭据引用改写 → 写 user-data marker     ← 同步，仍在第一个 yield* 之前
   ——— 第一个 yield* ———
⑧ 切片 2（异步）：DB 快照 → 暂存库命名改写 + 校验 → 发布 → 目标库 DB 安全带预检 → engine-data marker
⑨ 切片 3：main 写 G 与 user-last-good（§4.4）→ engine-config marker
⑩ 首次 sidecar fork
```

user-data 片拆成两段，跨重启的唯一进度记录是 `U/state/migrations/user-data/journal.json`（与 manifest 同目录，§5.1 的 C1 与原子写规则照用）：

```ts
type UserDataMigrationJournal = {
  v: 1
  environment: "prod" | "beta" | "dev"
  source: string                       // canonical L
  phase: "1a-staging" | "1a-published" // 1a 进行中 / 白名单全部发布进 U、尚未完成 1b
  manifest: { path: string; sha256: string; size: number }[]  // U 内相对路径；不带内容
}
```

步骤 ③ 每次启动按下表处理，**只有步骤 ⑦ 写 user-data marker**：

| marker | journal | 步骤 ③ | 步骤 ⑦ |
| --- | --- | --- | --- |
| 在（任一 outcome） | — | 不读 L | 不运行 |
| 无 | `1a-staging` | 按 §5.1 只续做/清理 manifest 明确属于本次的暂存与发布项，全部发布后改记 `1a-published` | 运行 1b，写 marker |
| 无 | `1a-published` | **不重新复制、不写 marker、不判 `existing-target`**，直接进入 ④ | 幂等重跑 1b（§4.2.2），再写 marker（`outcome: "copied"`） |
| 无 | 无 | 先判来源资格与 `existing-target`（§4.2.1）；需要复制时先写 `1a-staging` 再复制，完成后改记 `1a-published`；`empty`/`existing-target` 不写日志 | 有日志则运行 1b 并写 `copied`；否则只写 `empty`/`existing-target` marker |

④–⑥ 在 `1a-published` 重启时照常执行：改名器、目标库命名步与钥匙串改名都按各自既有日志/判定幂等（④ 读到 U 内已完成的改名收据即跳过；中途崩溃留下的 `running` 日志由它在**新 U** 上按既有规则撤销，不触及 L）。marker 写入后 journal 可留作收据，不再被读。

①–⑦ 全部同步，`keychain-boot-order.test.ts` 加三条段界：切片 1a 在 `requestSingleInstanceLock` 之后、`runNamingMigrationBoot` 之前；切片 1b 与 user-data marker 在 `runKeychainRenameStep` 之后、第一个 `yield*` 之前，且在任何凭据表/GC/`initByokKeys` 之前；切片 2 在第一个 `yield*` 之后、首个 sidecar fork 之前。⑤ 不再读 `process.env` 推导共享旧库；`runNamingMigrationDbStep` 的输入改为显式目标库路径。④ 加入旧 ID 不会因上游 OpenCode 在跑而阻断：锁检查只认 Code Puppy 可执行名（P-15）。

### 4.3 切片 2：引擎根、Global 与会话库

main 在改写任何环境前捕获合法的原始 XDG 基根（沿 `usableExportedPaths` 的绝对路径规则；未设使用已有默认）。记为 `Bdata/Bcache/Bstate`，缺省分别为 `~/.local/share`、`~/.cache`、`~/.local/state`；`E` 是渠道。

```ts
// engine-paths.ts 的唯一派生；都是绝对路径，不增加环境开关。
type EngineStoragePaths = {
  dataHome: string   // Bdata/codepuppy/E
  cacheHome: string  // Bcache/codepuppy/E
  stateHome: string  // Bstate/codepuppy/E
  data: string       // dataHome/opencode   = D
  cache: string      // cacheHome/opencode  = C
  state: string      // stateHome/opencode  = S
  database: string   // 默认 D/opencode.db；未打包仍 D/opencode-<channel>.db
  config: string     // U/state/engine/engine-global = G
}
```

默认正式库因此是 `~/.local/share/codepuppy/prod/opencode/opencode.db`；beta/dev 替换渠道段。末段 `opencode` 是现有上游 `roots(app)` 的内部文法，不是上游共享根。Windows/macOS 同样用上述引擎 XDG 算法，与 Electron 的 `appData` 算法分开。

**现有显式 DB 覆盖能力保留**：`OPENCODE_DB=:memory:` 不迁库；相对文件名在 D 下解释；绝对文件路径保持显式选择（用平台 `isAbsolute`，包含 Windows 盘符/UNC），记 `explicit-database`，不当默认库复制/替换。未显式覆盖的桌面启动必须完全脱离旧共享根。不新增外部覆盖开关或悄悄清除现有覆盖。

启动文档从 v1 **一次升为 v2**（合并旧 G4 预留的 v2）：保留原有字段，新增必填 `paths.engineStorage: EngineStoragePaths` 与绝对 `paths.standaloneConfigDirectory`。结构的所有值须为绝对路径，唯 `database` 还允许 `:memory:`。`paths.database`、`paths.engineConfigDirectory` 必须分别等于结构中的 `database/config`，不符抛 `CodePuppyBootstrapError("invalid", path)`。同一版把 `engine.modelsFetch` 的类型收紧为字面量 `false`：值不是 `false`（含 `true`、缺失、非布尔）一律 `CodePuppyBootstrapError("invalid", "engine.modelsFetch")`。所有 bundle 同批更新并严格校验，不接受半新半旧。standalone 路径只用于 main 导入和配置发现排除，不能作为引擎的实际全局配置根。

注入机制固定为：

1. **main 不改自己的 `process.env.XDG_*`**：删除 `server.ts:625` 的 `XDG_STATE_HOME` 赋值。从原始环境算一次 `EngineStoragePaths`，DB 迁移、备份、清理、日志轮转、围栏与本代 bootstrap 都消费它。每次 respawn 从原始环境重建，不对已加 `codepuppy/E` 的值再嵌套。
2. **main 侧消费方直接收结构**：`resolveShellProbeRoots`、`preplanConfigFenceRoots`、`planProductionFence`、`publishPluginDataHome` 与 `sidecarEnv` 的构造（P-18）各增一个 `engineStorage: EngineStoragePaths` 输入，路径只从它取，不经 `process.env` 间接读。探针上下文把「给探针子进程的环境」与「写回 main 的可信根值」分成两份，否则用户导出过的 `XDG_*` 会经 `applyTrustedShellEnvironment` 把投影值 `B*/codepuppy/E` 写进 main，respawn 时再叠一层（P-22）：

   ```ts
   // shell-env.ts
   type RootKey = "HOME" | "XDG_CONFIG_HOME" | "XDG_DATA_HOME" | "XDG_STATE_HOME" | "XDG_CACHE_HOME"
                | "OPENCODE_CONFIG_DIR" | "OPENCODE_CONFIG" | "OPENCODE_DB"
   export type ShellProbeFenceContext = {
     profile: string
     // 只给探针子进程（probe / queryGoInstallTarget）：XDG_DATA_HOME/CACHE_HOME/STATE_HOME = engineStorage.*Home，
     // 其余根键与今天相同；从不写回 main
     env: Readonly<Record<string, string>>
     roots: EngineRoots & { stateHome: string; engineConfigDirectory: string }  // stateHome = engineStorage.stateHome
     // 写回 main 的唯一来源：今天 context.env 中不在 defaults 里的根键值（HOME，及用户实际导出且经
     // usableExportedPaths 通过的键），即原始 B* 值；未导出的键不出现。取代 defaults 字段。
     trustedRoots: Readonly<Partial<Record<RootKey, string>>>
   }
   // applyTrustedShellEnvironment(target, source, context)：Object.assign(target, source) 后，对每个 RootKey，
   // trustedRoots 有值写该值，无值删除；不读 context.env 的根键。
   ```

   `resolveShellProbeRoots` 每次从 main 的 `process.env`（按机制 1 永远是原始值）重算 `trustedRoots`，因此登录 shell 探针或缓存带回的投影值、respawn 与重启都不会进入 main，也不会叠路径。`sidecarEnv` 在捕获包管理器既有用户环境快照**之后**才写入三个引擎 XDG。`codepuppy-bootstrap-build.ts:49` 的导出表补 `XDG_CACHE_HOME`、`XDG_STATE_HOME`，三个 XDG 一致导出原始用户值。
3. **日志轮转**：`initLogging()` 不再调 `rotateServerLogs()`；`rotateServerLogs(paths: EngineStoragePaths)` 只轮转 `D/log`，只在 `EngineStoragePaths` 确定后、每次 fork 前（`server.ts:856` 位置）调用。main 不再改写旧 `XDG_DATA_HOME/opencode/log`。
4. sidecar **在任何引擎/ext 模块 import 之前**，把进程 `XDG_DATA_HOME/CACHE_HOME/STATE_HOME` 设为结构的三个 `*Home`。不再用 `userData` 补 `XDG_STATE_HOME`。这使 `Global.Path`、Flock 及仍按 XDG 读根的 ext 消费同一值。
5. `engine/engine-embed.ts` 在 `LayerNode.compile(group, { replacements: [...] })` 中使用现有 `Global.node.replace(Global.layerWith(...))`，显式给 `data=D, log=D/log, repos=D/repos, cache=C, bin=C/bin, state=S, config=G`，其他字段沿用上游默认。`start()` 仍显式给 `database.path` 和 `config.directory`。内部 `server/routes.ts` 的 `Global.layerWith({config})` 从**已隔离**的 `Global.Path` 取其余默认值，因此两层一致，**不为此新增 server/routes.ts L3**。不改 util 的上游 `Global` 实现。
6. `engine-legacy-credentials.ts` 的 dataDir 改消费 D；旧共享 `auth.json` 既不复制也不因其在场拒 fork。导入迁移只能看到新 D；仍保留对 D 内异常 `auth.json` 的既有检查，不向用户新增搬文件步骤。旧共享目录告警改成首次迁移日志，不再每次扫描。
7. `db-safety-boot.ts`、菜单备份/恢复、`naming-migration-db.ts`、`data-clear.ts`、日志发现、工具策略路径均接收同一个有效目标，禁止再次用 main 的原始 XDG 推导。`data-clear.ts:28` 的 `engineDataDir(env, home)` **退役**：它的四个生产调用者（P-24：`index.ts:987` `runBootDanglingSweep`、`:1002` `sweepLegacyCloudMcpAuthEntry`、`:1607` respawn 的 `sweepEngineConfigDanglingUnlocked`、`data-clear-boot.ts:70`）一律改收 `EngineStoragePaths.data`，不再触碰旧共享 `<XDG_DATA_HOME>/opencode/mcp-auth.json` 等上游文件；退役后 P-24 的命令非测试零命中，新代码无法再拿 main 的原始 XDG 推出引擎数据根。Windows 的迁库不依赖缺失的 sqlite CLI；既有 DB 安全带 Windows 限制不借本票扩大重写。

**围栏**：W3 只换成新 U；W4 = D，W5 = C，额外 state 可写行 = S。`process-fence-profile.ts`、planner/写盘登记表消费同一结构，移除旧共享 data/cache/state 的默认可写项。CF-11 的工具策略仍位于 D 下，并保留末尾拒写；CF-8 同时保护 G、`U/state/engine/` 与旧 standalone 配置根（只读保护不等于自动导入）。C1 由 `credentialStores()` 一份清单给出，本稿改为：

```ts
credentialStores(input: {
  userDataPath: string            // U
  legacyUserDataPath?: string     // L；仅当 L 存在时由 main 传入（planCredentialStores 要求父目录可 realpath）
  officialRuntimeParent?: string
}): CredentialStore[]
// 新增：U/state/migrations（dir, table:false）—— 整棵拒读拒写（§5.1）
// 新增：L 下同名 6 项 codepuppy-secrets/、codepuppy-mcp-secrets/、codepuppy.env、codepuppy-auth.json、
//       codepuppy-pkce.json、codepuppy-byok-keys.json（kind 同 U 侧，table:false，不进凭据表）
```

L 的其他条目（上游 OpenCode 自己的文件）不加任何规则。不因迁移自动把旧数据根或其别名加入 W1/X1；用户原有项目目录的显式打开授权语义不变。**不能把整棵 U 或 D 加入 CF 拒写而让引擎失去日志/SQLite/WAL/锁写入能力**。

### 4.4 切片 3：G4 配置目录、写方与层序

选 **ADR 登记的最小 L3**，不用 Vite 文本替换或构建时配置注入。目录为 G，不新建 `~/.codepuppy/`，不继续把 `~/.config/opencode/` 当运行根；这与 S11 `state/engine/`「main 写、sidecar 读」的定位一致。

**写方（冻结）**：G 下的导入层与导入记录、出厂层 `G/opencode.jsonc`、用户最后可用副本 `U/state/engine/user-last-good.jsonc`，以及 `codepuppy-identity.md` / `codepuppy-behavior.md`（移至 `U/state/engine/`），**全部由 main 写**：首次在 fork 前，之后在 main 内现有的输入监听回调里（`engine-explicit-config.ts:189–205` 的监听扩展到出厂层与 last-good），沿该文件既有的原子写；写盘登记表 `process-fence-write-sites.tsv` 把新增写点登记为 `main-only`。**sidecar 对 G 与 `U/state/engine/` 只读**；`codepuppy-config-injection.ts:228–238` 的 identity/behavior 写盘迁到 main，sidecar 只把 main 给出的路径加入 `instructions`。G 在 CF-8、`U/state/` 在 CF 拒写之下，任何 sidecar 写都会 EPERM，这是预期而非缺陷。旧 G4 的 `<globalRoot>/codepuppy.engine.jsonc`（落在 CF-1 环境根）作废。

旧 G4 的归一化后允许清单、实体复制/引用重写、出厂同名项排除、用户最后可用副本的判定规则继续有效，见[旧设计 §4.7](../specs/upgrade-bootstrap-config/design.md#47-code-puppy-自有的引擎全局配置目录g4)；只改上述写方与路径。若旧 `globalRoot/engine-global` 已存在有效导入记录，复制它和记录，不重新导入 standalone。否则从 `standaloneConfigDirectory` 按旧允许清单首次复制，**不带 providers/policies/plugins/mcp、依赖或 auth**；来源缺失也发布空导入记录。不做双向同步。

| 层序 | 本稿有效行为 |
| --- | --- |
| managed policies | 保留系统/MDM 的现行权威，不借产品改名换组织策略身份 |
| integrated / wellknown | Code Puppy 宿主不装载：integrated 在唯一加载点归空；wellknown 文档沿既有 I-13；`config.ts:394–430` 的 `Credential.Event.Switched` / `WellKnown.Event.Updated` 订阅与 10 分钟 `wellknown.refresh()` 在 Code Puppy 宿主下整段不启动（同一 L3 文件、同一宿主条件），迁过来的 `kv` 中 `wellknown:sources` 因此不会在 OAuth 切换或定时器上联网 |
| G 的导入层 / 出厂层 / 目录条目 | 沿旧 G4 顺序；出厂策略先于用户/项目策略，导入层不能重开上游 provider/插件 |
| 用户最后可用副本 / 项目 / 内联 / managed settings | 沿旧 G4 与现行项目信任、托管策略顺序，不新加一份解析器或合成真源 |

`config/discovery.ts:78–81` 仅扩展原有「全局来源不能经项目上溯重入」：对 G、旧 standalone 根及其 canonical 别名，用 `FSUtil.contains(root, current)` 判定，当前目录是这些根**或其任一子目录**都不上溯；身份判定复用 FSUtil，不只比字符串。`core/src/config.ts` 只在配置文档组装点隔离 integrated 并跳过上述 wellknown 循环，缺少 Code Puppy bootstrap 的普通宿主保持原行为。两处业务判定复用旧 G4 规定的自有 `codepuppy-isolation.ts`；该文件尚未存在，由切片 C 明确新增。

`codepuppy-explicit.json` 的合成读方在 G4 接入时退役，新根只清掉该生成物；禁止在旧共享 userData 里删除文件。I-05 的包账本可以向 G4 提供出厂投影输入，不能恢复「把用户配置与出厂层拼成唯一用户真源」的旧做法。

### 4.5 I-46 余项：关闭 guarded Console 与 models fetch

在 `core/src/plugin/internal.ts` 的 `PluginInternal.list` 中、内置 generation 构造及 effect 激活**之前**，有合法 Code Puppy bootstrap 时从内置候选中过滤 `OpencodePlugin.id`（`opencode.provider.opencode`）。无 bootstrap 的上游宿主原样。**`guarded` 集合不改**：policy 仍不可移除，Console 在上游宿主仍受保护。过滤只针对该 ID，不影响 `opencode.config.provider`、`opencode.provider.dynamic` 或插件系统本身。

沿 S10 保留空 `modelsSnapshot: "{}"` 和 32 项移除清单；Code Puppy 的 `engine.modelsFetch` 在启动文档中只能是 `false`（§4.3），`start().models.fetch` 固定 `false`。`OPENCODE_DISABLE_MODELS_FETCH` 只保留上游宿主的含义，在桌面宿主设为 `false/0` 也不能恢复 models.dev 来源；Code Puppy 平台/BYOK/自定义节点目录刷新完全照旧，不新增替代开关。

## 5. 复制事务、SQLite 与失败窗口

### 5.1 三片共同的完成收据

每片一份原子 marker：`U/state/migrations/sovereignty-user-data-v1.json`、`sovereignty-engine-data-v1.json`、`sovereignty-engine-config-v1.json`。不是看目标目录或 DB 存在就断言完成。

```ts
type SovereigntyMigrationRecord = {
  v: 1
  slice: "user-data" | "engine-data" | "engine-config"
  environment: "prod" | "beta" | "dev"
  source: string | null        // canonical 来源；无来源时 null
  target: string               // canonical 目标
  outcome: "copied" | "empty" | "existing-target" | "explicit-database" | "cleared"
  files: string[]              // 已发布/已改写的相对路径；不带内容/密钥/令牌
  notes: string[]              // 固定词表：legacy-naming-journal-unfinished | db-wal-without-shm-recovered；无则 []
}
```

必填、无额外键；v/片名/环境/目标与本次不符不算完成。任一片的 marker 存在（含 `cleared`）即不再读来源。目录 0700、文件 0600（Windows 用本用户目录权限），沿 `ext-atomic-fs.ts` 的 `writeFileAtomicSync`：同目录临时文件→fsync→rename→父目录同步。marker 在内容校验与发布完成后最后写入。

**`U/state/migrations/` 整棵在 C1**（§4.3）：暂存与冲突保留区会含明文 `codepuppy-secrets/`、`codepuppy-mcp-secrets/`、`codepuppy.env` 副本，CF 只拒写不拒读，故不能只放 CF。sidecar 从不读该树；只有 main 读写。

源以只读句柄访问，复制前后核对普通文件身份/大小/时间，变化就重取该文件，不把半次写入当完整文件。符号链接解析后只允许来源树内实体，越界/损坏保留来源并记录，绝不沿链接写源或目标；目录不保留可指回源的链接。安全相关条目无法取得稳定副本时，沿既有启动恢复错误路径结束本次迁移，不偷偷空库启动或回共享根。

暂存与 manifest/journal 都在 `U/state/migrations/<slice>/`。先记录待发布清单再逐项发布；启动消费者等本片 marker 落盘后才读。新目标既有条目优先，不覆盖；来源冲突副本留在本片保留区并写收据。崩溃后只清理/续做 journal 明确属于本次的暂存和发布项；缺 marker 不能据此覆盖已经使用过的目标。engine-data、engine-config 两片 copy 完成、marker 未写时，凭 manifest 的路径+摘要核对后补 marker；user-data 片的 copy 完成只把日志记为 `1a-published`，marker 一律由 §4.2.3 步骤 ⑦ 在 1b 之后写，崩溃恢复按 §4.2.3 的表处理。

**「清空所有数据」不回灌**：`data-clear.ts` 在 `level === "data"` 时，先把三个 marker 原子改写为 `outcome: "cleared"`（`source` 保留、`files: []`），再执行删除；删除清单排除 `U/state/migrations/` 的 marker 文件本身（暂存与保留区照常删）。之后启动看到 `cleared` 即新建空数据，不从 L 或旧共享库复制。切根后 `engine-auth`、`engine-mcp-auth`、`engine-data` 三项的 `engineData` 根是 D（Code Puppy 自有），去掉 `shared: true` 与「与 opencode CLI 共享」文案，随 `data` 级别一并删除；L 与旧共享库永不在清空范围内。

### 5.2 会话 SQLite：备份 API，目标 checkpoint，绝不裸拷三文件

迁库源为旧规则实际选中的同渠道 DB（打包 prod/beta 历史上都为 `Bdata/opencode/opencode.db`；未打包为旧分支后缀库）。仅在 §4.2 证明这是存量 Code Puppy 安装、无本片 marker 且新默认目标尚未被使用时首拷。旧 `.db` 不存在但有 `-wal/-shm` 残件属于恢复错误，不能记 `empty`；三者都不存在才由新引擎正常建库。

1. **打开前检查与快照**：首次 `DatabaseSync` 打开来源之前，以只读 fd 读取 SQLite 100 字节头（第 18、19 字节均为 `2` 即 WAL 模式），并 stat 主库、`-wal`、`-shm`。**Case A：WAL 模式且 SHM 缺席**，无论只有主库还是同时有 WAL，均不得打开来源 SQLite，直接进入步骤 3。**Case B：非 WAL 模式，或 WAL 模式且 SHM 已存在**，执行 `new DatabaseSync(source, { readOnly: true, timeout: 5000 })`（busy 等待 5000 ms）。`BEGIN` 后在同一连接读取实际表、迁移水位、会话/消息/part 等行数与 ID 范围，固定读快照；随即 `await backup(sourceConnection, stagingPath)`。`backup` 因 `SQLITE_BUSY`/`SQLITE_LOCKED` 失败时，在同一读事务内重试，至多 3 次、间隔 500 ms；仍失败返回具名错误 `db-snapshot-busy`（含源路径与阶段）。不加 `immutable=1`，不对源执行迁移/UPDATE/DELETE/checkpoint。API 缺失/源无法读时返回真实错误，不回退裸 `copyFile`。
2. **立即释放源**：`backup` 返回后**立刻** `COMMIT` 结束源读事务并 `close()` 源连接，再做任何校验；`integrity_check` 与 checkpoint 只在已释放源读标记之后、对暂存库执行，不让源 WAL 因本进程的读标记无法回收。
3. **Case A：打开前缺 SHM**：只读 fd 复制前后，立即确认 SHM 均缺席，主库与 WAL（若有）的 `(dev, ino, size, mtimeMs)` 相同，且 WAL 的存在性未改变。满足时仅在暂存复制主库及存在的 WAL，**只打开暂存副本**读写重放 WAL，继续步骤 4–6。非空 WAL 存在才在 marker `notes` 记 `db-wal-without-shm-recovered`；干净关闭、无非空 WAL 时 `notes: []`。若期间出现 SHM 或文件变化，立即进入 Case B，只读 backup 路径重试一次；仍不可读返回 `db-snapshot-unreadable-wal`。来源目录不得因迁移创建 SHM/WAL；源文件在任何分支都不被删除或改名。这是本节唯一文件级复制例外；不能先尝试打开来源再判断是否需要该例外。
4. **暂存库校验与命名改写**：从步骤 1–2 进入时，在暂存库验证 `integrity_check=ok`，迁移水位、行数/ID 与步骤 1 在源事务内取得的值一致；不在活源上用两个时间点的 COUNT 当一致性证据。从步骤 3 的 Case A 进入时没有源事务（从未打开来源 SQLite），不存在可比的步骤 1 计数：只在 WAL 重放后的暂存库上验证 `integrity_check=ok`、schema 与迁移水位可读，不与任何源计数比较，也不为取计数再去打开源；水位与本版引擎的前后关系照旧由步骤 6 发布后的 DB 安全带预检判定。随后在暂存库上执行 `naming-migration-db.ts` 的同一组改写语句（映射式改写，对已是新名的行无变化——推断，由切片 B 的用例核实）；失败即丢弃暂存，不需要 undo 日志。不凭模型/provider 字段猜测会话归属，不重写会话 ID。
5. **完整快照**保留所有历史表，包括已有 credential/KV；复制不等于准许其激活。旧磁盘 `auth.json` 永不带入 D，Console/integrated/wellknown 读方由 §4.4–4.5 关闭。MCP 的合法 OAuth credential 继续存在，不得为移除上游登录而整表清空（`core/src/mcp/index.ts:234,346`）。
6. **checkpoint 与发布**：在暂存库连接上执行 `PRAGMA wal_checkpoint(TRUNCATE)`，要求 `busy=0` 且 WAL 页全部 checkpoint（非 WAL 的 `log=checkpointed=-1` 也有效）。关闭全部暂存连接并重新验证可独立打开；不发布非空目标 WAL，不混入源 SHM，仅清理自己暂存的零长 WAL/SHM。原始一致快照另留 `U/state/backups/sovereignty-import.db`，不受普通备份轮转删除。fsync 暂存库，确认最终目标不存在，原子发布到 D；若目标已被使用，保留它与旧源，不覆盖。发布后在目标上执行既有 DB 安全带预检（需前进时先备份），然后写 marker、启动引擎。

复制/校验/磁盘满/目标冲突/进程崩溃均不改来源；失败留下可恢复的暂存信息，沿现有错误/Recovery 通道报告文件与阶段，不新加一次确认、导入向导或固定等待。再次启动可续做；任何失败都不能当 `empty` 成功。源在快照之后新增的提交仍在源库，是分叉点以后上游的数据，不自动追尾同步。

**DB 外的数据**同一 engine-data 片按 §5.1 复制旧 D 下的 `artifacts/`、`plan/`、`snapshot/`、`tool-output/`、`shell/`、`codepuppy-tool-policy/`、`plugin-data/` 到新 D 同名位置（`codepuppy-tool-policy/` 仍由 CF-11 拒写保护；实际读方为 `core/src/artifact.ts:216`、`plugin/plan.ts:31`、`snapshot.ts:96`、`tool-output.ts:16`、`shell.ts:35`、`ext/src/policy/resolver.ts:330`、`shared/installed-plugin-settings.ts:26–28`）。`package-settings.json` 的 `dataHome` 已在 §4.2.2 改为新 dataHome，与此处复制后的 `plugin-data/` 对齐。不复制 log、repos 缓存、可执行缓存、锁或其他 auth 文件；缓存正常重建，所有来源仍保留。若实际会话仍需 `opencode-next.db` 的既有转换，给该库也做同样的 SQLite 快照放入新 D，沿现有 V1Migration 转换，不裸拷/另写转换器。项目目录（包括历史建在旧 `worktree/` 下的 Git 工作树）是用户工作区身份，不在本票搬家或改写 project/session 的目录字段；历史消息中的绝对输出路径也不做全文替换。

## 6. 架构落点与接缝登记

沿[模块图](../architecture/modules.md)及[约束 K1/K2](../architecture/constraints.md)：main 拥有路径、迁移 IO 与 G4/identity/behavior 写盘；util 自有 bootstrap 只校验/传递；core 只读宿主决定；sidecar 与 ext 消费路径，不反向 import Electron main。没有新包、新依赖、影子 DB 或第二套配置解析器。

| 边界 | 唯一权威 / 实现片必须同步的消费方 |
| --- | --- |
| 桌面身份与复制白名单 | `user-data-layout.ts` 的名字、现有渠道判定、打包身份；index 在延迟 store 前切根。迁移逻辑留在 ui-mac main；`migrate.ts` 删除 |
| 凭据存放点 | `codepuppy-secret-files.ts` 的 `credentialStores()` 一份清单同时供 C1、别名判断与引用改写的范围判定 |
| 引擎存储 | `engine-paths.ts` 一次派生；bootstrap、db-safety、清理/恢复、日志、process-fence、shell 探针、插件数据根、凭据检查消费同一结果；保留 ext XDG 镜像的既有守卫，不扩张 K2 偏离 |
| G4 | 自有 `codepuppy-isolation.ts` + 已定 `codepuppy-document-check.ts`（均需实现）；写盘只在 main（`engine-explicit-config.ts` 一处监听）；复用上游 Normalize/Info/FSUtil，禁止手写另一套 schema |
| 新增精确 L3 | `packages/core/src/config/discovery.ts`：旧全局根及子目录排除；`packages/core/src/config.ts`：integrated 隔离与 wellknown 循环跳过（已有 ADR-049 接管面，零新增文件）；`packages/core/src/plugin/internal.ts`：宿主内置 Console 过滤 |
| 不增加的 L3 | util/global、server/routes、provider/opencode、wellknown、上游 desktop 均不为本稿改写；不改变 Session 执行或 v1/v2 入口 |

**`internal.ts` 为何必须 L3（ADR-029 §3）**：L0 的配置移除指令 `-opencode.provider.opencode` 被 `guarded`（`internal.ts:306`）拒绝，而派发书冻结 `guarded` 不改，所以插件/配置层够不到它；L1 构建期改写只作用于打包后的引擎 bundle，`bun test` 与真引擎用例直接加载源码，会出现「单测里 Console 在、正式包里不在」的两种行为，判据无法在同一份代码上变红，因此只能在 `PluginInternal.list` 的源码上按宿主条件过滤。

实现片须在 ADR-047 的精确接管面与 north-star 登记这三个配置/插件边界（`scripts/north-star-guard.sh` 的 `UPSTREAM_EXCLUDES` 是唯一真源，`local-gate-parity.test.ts` 已校验各处一致，无需改 workflow），并在 authority registry 登记 `engine-data-config-sovereignty`；Console 扩充 S10 既有 `upstream-model-sources-not-loaded`。登记必须带宿主条件、上游升级探针、反向臂、归属 `ui-mac runtime/config` 和 §9 的回退边界；不只改 allowlist 让 guard 变绿。

不选：整目录 rename/软链旧根（会接管上游）；构建期替换（源码/产物分裂）；只改 `database.path` 或外层 Global（P-05/P-07 漏洞）；直接删 guarded Console（破坏上游宿主）；恢复共享根双写（两份 DB 不能无损自动合并）；新建 `~/.codepuppy`（新增第三套宿主真源）；保留 `migrate()` 并按资格门控（与白名单复制是同一份 `.dat` 的第二条导入路径）；由读者在查表/GC 时把旧 U 前缀映射到新 U（凭据表、GC、MCP truth、ext 四处各写一份映射，且 GC 判错的代价是删密钥）；sidecar 写 G 或 last-good（落在 CF-8/CF 之下必然 EPERM，P-09/P-16）。

## 8. 并行切片交接与验收契约

以下是派发书要求的最小并行边界，具体文件内步骤由实现者的执行计划持有；不另立 live 状态表。

| 产出方 | 产出 / 消费契约 | 开工与集成依赖 |
| --- | --- | --- |
| A：桌面复制与共享路径 | §4.1–4.2、§5.1；拥有 U 身份、`APP_IDS`/`LEGACY_APP_IDS`、layout 路径、marker、启动分段、`migrate.ts` 退役、凭据引用改写、data-clear 防回灌、bootstrap v2 共享改动。同步更新 `brand-guard.test.ts:28–34` 冻结的 `APP_IDS` 值与 `settings-surface-ratchet.test.ts` 中随 `migrate.ts` 退役的 Tauri 用例；`keychain-boot-order.test.ts` 加 §4.2.3 段界 | 可先做；先交共享契约，B/C 不另改同一版形状 |
| B：引擎数据与迁库 | §4.3、§5.2；拥有 EngineStoragePaths、Global/XDG、main 侧 XDG 接线（含探针上下文 `trustedRoots` 拆分与 `engineDataDir` 退役）、日志轮转、DB 安全带/围栏/C1 一组切换、`plugin-data/` 复制 | 可先写隔离用例；接入依赖 A 的 v2 契约；**根/Global/W4/C1/安全带同片接线**，不发布半套 |
| C：G4 | §4.4；配置导入、main 写的出厂层/last-good/identity/behavior、两处 L3（discovery 子目录、config.ts integrated 与 wellknown 循环） | 可与 B 并行；消费 A 路径，集成时消费 B 已独立的数据根 |
| D：I-46 余项 | §4.5；Console L3、`modelsFetch` 字面量 `false` 校验 | 基于 S10 `e772ea4d47` 可独立开工；与 C 共用 bootstrap 宿主条件；不能把 S10 当 Console 已完成 |
| I-05 消费方 | §4.1 交界、G、迁移收据及 CF/C1；字段转换与四层树由它拥有（S11 `0faf7e5644`） | 不阻塞 A/B/D；布局实现不得删除旧共享来源，或把 B 的引擎根纳入宿主 state 整棵拒写 |

### 风险矩阵

| 风险 | 后果 | 本稿的消解 / 验收 |
| --- | --- | --- |
| 上游与 Code Puppy 同时在旧根留下内容 | 串库、误删上游数据 | 产品痕迹门槛、有限白名单、源只读、`migrate.ts` 退役；允许上游继续运行；快照后各自写入 |
| 凭据引用仍指旧 U | 登录/连接器失效、GC 删掉新 U 密钥、旧根明文对 agent 可读 | §4.2.2 引用改写先于凭据表与 GC，认嵌入记号、词法/canonical 两种 L 与历史名；L 的 6 项与 `state/migrations/` 进 C1 |
| 改名器在新 U 撤销旧日志 | 回写共享旧库或越界 `exit(1)` | 只复制 `complete` 日志；未完成日志只读归档；DB 改名只作用于暂存库 |
| 崩溃或目标已有新数据 | 重复导入覆盖新会话 | manifest→发布→marker；user-data 片以 `1a-published` 日志跨越 ④–⑥，marker 只在 1b 后写；目标优先、冲突字节保留；`existing-target` 忽略启动期条目（含 `logs/`、仅含 `migrations/` 的 `state/`） |
| WAL 尾部、SHM 或进程未关闭 | 丢最后一次用户消息/损坏 | SQLite backup 含 WAL；源事务在备份后立即释放；缺 SHM 的残件只在暂存目录重放 |
| Global/XDG/Seatbelt/备份目标不一致 | 引擎越界写、改写上游日志或空库启动 | 两层 Global 与 main 结构化输入逐项对账；main 不改自身 XDG，探针投影值不写回 main；只轮转 D/log；`engineDataDir` 退役 |
| 清空所有数据后旧数据回来 | 用户删掉的登录/会话复活 | `cleared` marker 先于删除写入；L 永不在清空范围 |
| G4 写方落在拒写区 | 每次配置变化 EPERM | 全部写点归 main 并登记 `main-only`；sidecar 只读 |
| G4 别名重入、Console 偷带配置/模型、wellknown 定时联网 | 上游配置或免费模型回来 | 三处精确 L3、host/no-host 双臂；policy 始终不可关闭 |
| I-05 删除旧根或保护范围冲突 | 数据丢失、SQLite 被 CF 拒写 | 本稿迁移保留契约优先；宿主 state 与引擎 D/C/S 分开 |

### 红/绿判据（给执行计划落成现有测试文件内用例）

| 判据 | 绿 | 必须能变红的反向臂 |
| --- | --- | --- |
| V1 身份/共存 | 三系统三渠道的 U 精确匹配；纯上游目录（含未知 `*.dat`）不导入，新 U 无任何来自 L 的 store 键；混装源白名单副本可用，源内容及上游钥匙串不变；未知文件/浏览器 profile 未复制 | 恢复旧 APP_IDS、整树复制或恢复 `migrate()` 调用，至少一项失败 |
| V2 幂等/崩溃 | 从真实启动入口首启（U 内已有 ① 产生的 `engine-scratch-cwd/`、`logs/<stamp>/`、`Crashpad/`、`Singleton*` 与 `state/migrations/`）得到 `copied` 而非 `existing-target`；暂存前/发布中/1a 发布后 1b 前（④–⑥ 之间任一处）/引用改写中/marker 前后中断再启；`1a-published` 重启后不重新复制、最终 marker 只在 1b 完成后写且引用已指向 U；目标后写值不被覆盖、冲突副本还在、源无丢失；L 有 `running` 改名日志时新 U 无 `codepuppy-naming-migration/journal.json`、源未被 undo | 只以目录存在作完成、重复覆盖目标、复制未完成日志、忽略表去掉 `logs/` 或 `state/`（首启变 `existing-target`）、或 `1a-published` 重启时在 ③ 补 marker/判 `existing-target`（引用停在 L）即失败 |
| V3 真实会话 + WAL | 从既有真引擎用例生成实际 schema 和会话，保持写连接、关闭自动 checkpoint，另提交尾消息；复制后原 ID/尾消息可读；源继续写，新库不串入；完整性与水位正确；备份返回后源读事务已结束（源侧 checkpoint 可推进）；`-wal` 有而 `-shm` 无的残件在暂存恢复且源字节不变，并按 §5.2 步骤 4 的残件分支通过校验（不打开源取计数） | 裸复制主 `.db` 或 `immutable=1` 后尾消息缺失；校验期间仍持有源读事务；残件分支因缺步骤 1 计数而失败或为取计数打开源；只测 API 返回成功不算通过 |
| V4 路径/围栏 | `engine-paths`、外/内 Global、Flock、ext、备份/恢复/清空、shell 探针、插件数据根、启动与 respawn 的悬挂清扫及 `mcp-auth.json` 清扫均指向有效根；main 的 `process.env.XDG_*` 启动前后不变——含用户导出了 `XDG_DATA_HOME/CACHE_HOME/STATE_HOME` 且经过登录 shell 探针、缓存套用与两次 respawn 的情形；旧共享 `mcp-auth.json` 字节不变；旧 `XDG_DATA_HOME/opencode/log` 未被轮转；新根 DB/WAL/log/锁可写；旧根及别名无默认写权限；respawn 不叠路径；既有 artifact/plan/工具策略/插件数据可读 | 只改外层或只改 DB 路径、W4 恢复旧值、恢复 `server.ts:625`、`applyTrustedShellEnvironment` 改回读 `context.env`（导出的 `XDG_*` 在 main 里变成 `…/codepuppy/E`，respawn 后变成 `…/codepuppy/E/codepuppy/E`）、任一 P-24 调用者改回 `engineDataDir`、漏复制 DB 外持久内容任一项即失败 |
| V5 凭据/配置 | 旧共享 `auth.json` 存在仍能启动且文件不变；新 D 无该文件；迁移后 MCP/包密钥经新 U 路径解析成功，10 分钟后 GC 不删新 U 版本文件——三种引用各一例：嵌在 `"Bearer {file:…}"` 中间的头、经符号链接的用户目录写下的词法形 L、跳过 #1569 直升安装中指向 `L/alpha-mcp-secrets/…` 与 `L/alpha-secrets/…` 的引用（改写后指向 `path.resolve(U)/codepuppy-*` 且凭据表查得到）；真围栏下 agent 读 L 的 `codepuppy-mcp-secrets/` 与 U 的 `state/migrations/` 均被拒；G4 过滤规范旧键/链接，旧全局根及其子目录不重入；坏用户配置保留最后可用副本；sidecar 写 G 被拒且配置变化仍生效 | 去掉引用改写、只匹配整段 `^\{file:…\}$`（嵌入头漏改）、只认 canonical 形 L、去掉历史名映射、目标改用 realpath(U)、去掉 L 的 C1 行、恢复 integrated、恢复精确 `includes` 比较或把 last-good 写回 sidecar 即失败 |
| V6 I-46 | 真引擎 `/api/plugin` 无 Console 及 S10 移除项；平台/BYOK/自定义节点可用；`engine.modelsFetch: true` 的启动文档被拒；模拟 OAuth 切换与推进 10 分钟不触发 `/.well-known/opencode` 请求；policy 仍不可移除 | 去宿主 Console 过滤，Console 回来；放宽为任意 boolean，`true` 被接受；去 wellknown 循环跳过即发出请求；无 bootstrap 宿主仍保持原内置行为 |
| V7 降级/再升级 | 新旧根各写一条会话/草稿，换回旧读方再回新读方，两份数据与备份都在，marker 不让旧快照覆盖新数据 | 回滚时把新 DB 复制覆盖旧库，或再升级重新导入即失败 |
| V8 清空 | 清空所有数据后重启：新 U/D 为空、三个 marker 为 `cleared`、L 与旧共享库字节不变且未被导入；在删除中途杀进程再启同样不导入 | 不写 `cleared` 或删除后才写，旧登录/会话复活即失败 |
| V9 四层交界 | I-05 把新 U 副本转换至 settings/config/credentials/state/cache；引擎 D 仍可写，G/配置/凭据/迁移区仍受 CF/C1 保护 | 把宿主 state 与引擎 D 合并后整棵拒写或清理旧共享来源即失败 |

优先扩展现有 `engine-paths`、`db-safety`、`process-fence-profile`、`codepuppy-secret-files`、`codepuppy-mcp-secrets`、`engine-legacy-credentials`、`codepuppy-config-injection`、`engine-server-options`、`keychain-boot-order`、`data-clear`、配置发现/加载与 sidecar host 用例，不建票号测试文件。新迁移模块可有同模块测试。夹具来自这些真实入口产生的 SQLite/schema、现有 store writer 与 G4 的真实 JSONC 样本，记录来源，不手写另一个系统的伪格式。

实现者按三层规则迭代改动用例、每步相关文件一次、交回前相关集合一次；规模/时序 sweep 与整项目测试不在本片。Electron `node:sqlite` 例须在实际 Electron 执行，Bun 的 sqlite 不能代签。`affected-tests --list` 报 scope，必要的磁盘读取用 literal/import 或 `.gate-tests.reads` 保持可选中。正式打包 Windows、Linux 后端与 macOS 真围栏证据由对应执行者提交，P-12 不代替这些验收。

## 9. 回退与零数据丢失的含义

**保留字节与可恢复会话，不承诺旧版本自动显示新版本所有写入。**旧二进制不认识新路径，revert 后会回到它原来的桌面根/会话库；迁移前的源和原始一致快照都保留，新版产生的会话、草稿、配置与密文继续完整留在新根。再升级只读新根，不覆盖或重新拷贝旧根。旧版期间新增的数据继续保留在旧根，不自动合并回新库。

**凭据引用改写的降级后果**：§4.2.2 改写的是新旧版本共用的 `codepuppy-state`。降级后旧版按旧 U 建凭据表，查不到指向新 U 的引用，相关 MCP 连接器/包密钥在旧版里报缺凭据；旧版的密钥 GC 会把旧 U 中已无引用的版本文件在 10 分钟后删除。**密钥字节仍完整保存在新 U**，再升级后引用与新 U 一致、立即可用；`package-settings.json` 的 `dataHome` 同理指向新 D。旧版若需在降级期间使用这些连接器，需要重新填写密钥——这是本稿接受的降级代价，不做反向改写或双份引用。

回退前关闭 Code Puppy 自己的 sidecar 与 SQLite 连接；不关闭上游 OpenCode，不改它的文件或钥匙串。回退程序不得把快照覆盖到旧共享 `.db`、搬回新 WAL/SHM、删新目录或重置 marker。若要求两边分叉后的全部会话在任意旧版本实时可见，需要另一份合并/兼容契约，本稿不声称已实现。

迁移中回退：未完成目标仅由自己的 manifest 续做/清理，源照旧；已发布目标保留。G4/S10/路径切片的代码可各自 revert，但实际发回旧根的版本必须按本节整体数据语义验证，不能把「代码 revert 成功」当作数据已回灌。

## 10. 裁决与交接

| 冻结决定 | 依据 |
| --- | --- |
| R1 复用 `com.tide.codepuppy[.beta/.dev]` 作桌面数据 ID；不换 bundle/密钥身份 | P-01/P-02；派发书已定 |
| R2 有限复制、marker-last、源保留；共享历史无法伪造逐行产品归属 | P-02/P-03；本次明确迁移与零数据损失要求 |
| R3 XDG 投影加完整外层 Global；不新增 server/routes L3；main 不改自身 XDG，消费方收结构化输入 | P-04/P-05/P-18；内部 Global 默认须与外层一致 |
| R4 SQLite backup 读 WAL，源事务在备份后立即释放，checkpoint 只作用暂存；打开前头检查发现 WAL 模式缺 SHM 时，只在暂存恢复（含干净关闭库） | P-08/P-12；v4 编排器技术修订及下述实际 Electron 探针；不在来源创建 SHM/WAL |
| R5 G4 位于 `U/state/engine/engine-global`，采用 discovery/config 最小 L3；G4、last-good、identity/behavior 全部 main 写 | P-09/P-16；旧 G4 的允许清单/层序保留，取代其 R17 目录、写方及数据不动条款 |
| R6 Console 在内置候选处排除，guarded policy 不动，桌面 models fetch 在启动文档层只能为 `false` | P-10/P-11；消费 S10 已交付部分 |
| R7 降级保留两边分叉，不反向覆盖共享库；凭据引用改写的降级代价如 §9 | §9；数据迁移的明确回退范围 |
| R8 `migrate.ts` 退役，纯上游根永不被读 | P-13；白名单复制已覆盖有资格的 `.dat` |
| R9 启动分为同步段（锁后复制→改名器→目标库命名步→钥匙串→引用改写）与异步段（DB 快照→暂存改名→发布→安全带），改名器只见已完成日志 | P-15；保留 `keychain-boot-order` 不变量并冻结新段界 |
| R10 L 的 6 项凭据存放点与 `U/state/migrations/` 进 C1；清空用 `cleared` marker 防回灌 | P-14/P-17 |

**与 S11 的交界**：S11 [`0faf7e5644`](https://github.com/impharaon/alpha-code/blob/0faf7e5644d0498dd9c73c9de076d1b15724704b/docs/specs/plugin-package-v2-and-config-4layer/design.md) 的 P-01 已把 `<userData>` 定为每渠道 `<appData>/<appId>`，与本稿 §4.1 的 `U` 是同一个目录；本稿只补 ID 值。**四层树以 S11 §4.1 为唯一权威**，本稿不另画树；本稿在其中占用的路径只有 `state/engine/engine-global/`、`state/engine/user-last-good.jsonc`、`state/migrations/`、`state/backups/sovereignty-import.db`，均与 S11 的「main 写、sidecar 读 / CF」定位一致，`state/migrations/` 额外在 C1。S11 把 `codepuppy-identity.md` / `codepuppy-behavior.md` 放进 CF 拒写的 `state/engine/`，前提是写方先从 sidecar（`codepuppy-config-injection.ts:228–238`）改到 main——本稿 §4.4 冻结了这一改动，S11 实现时须消费它，不能只搬路径。

**S11 交界已对齐**：[S11 当前设计](../specs/plugin-package-v2-and-config-4layer/design.md)与 [ADR-052](../../.claude/rules/adrs/ADR-052-plugin-package-v2-and-config-4layer.md) 记录 owner 选定 1A；布局清理作用于新 U 内副本及本渠道获准退役的旧扩展存储，不删除本稿保留的旧共享桌面根、旧会话源库或原始一致快照。引擎根以本稿/ADR-053 为准，四层树仍以 S11 为准；identity/behavior 的 main 写方按本稿 §4.4 消费，不只搬路径。

### 审查结论

| 轮/审查版本与范围 | 审计方 | finding 及处置 | 改了什么/验证证据 | 没改的及去向 |
| --- | --- | --- | --- | --- |
| R1 / `004b210fd4` 全文 | Gemini 4 Neon（只读，`REVISE`） | B1 Tauri `migrate()` 扫纯上游根：采纳 | §4.2.1 退役、R8、V1；P-13 | — |
| 同上 | 同上 | B2 旧 U 绝对密钥引用与旧根明文出 C1：采纳 | §4.2.2 改写、§4.3 C1 扩展、§9 降级代价、R10、V5；P-14 | 历史 `alpha-*` 凭据名只在跳过 #1569 改名的直升安装中存在（推断），不加 C1 行；如需处理按 `delivery-review` §5 回意图 |
| 同上 | 同上 | B3 同步不变量 vs 异步 backup、未完成改名日志、旧渠道锁：采纳 | §4.2.3 分段与段界、§4.2.1 只复制 `complete` 日志、§5.2 步骤 4 暂存改名、R9、V2；P-15 | — |
| 同上 | 同上 | B4 G4 写方落在 CF-8/CF-1：采纳 | §4.4 写方冻结、§1 取代表、R5、V5；P-09/P-16 | — |
| 同上 | 同上 | M1 清空回灌与 `shared: true`：采纳 | §5.1 `cleared` 与清单调整、V8；P-17 | — |
| 同上 | 同上 | M2 迁移区只有 CF：采纳 | §5.1、§4.3 C1 | — |
| 同上 | 同上 | M3 main XDG/日志/导出表/消费方接线及 `existing-target`：采纳 | §4.3 机制 1–3、§4.2.1 判定、V4；P-15/P-18 | — |
| 同上 | 同上 | M4 `plugin-data/` 与 `dataHome`：采纳 | §5.2 DB 外清单、§4.2.2；P-19 | — |
| 同上 | 同上 | M5 WAL 快照契约：采纳 | §5.2 步骤 1–3、V3 | — |
| 同上 | 同上 | M6 S11 对照：采纳 | §4.1、§10 交界段；P-20 | — |
| 同上 | 同上 | m1 wellknown 订阅与定时刷新：采纳 | §4.4 层序表、V6；P-10 | — |
| 同上 | 同上 | m2 `modelsFetch` 收紧为 `false`：采纳 | §4.3、§4.5、V6；P-11 | — |
| 同上 | 同上 | m3 discovery 子目录：采纳 | §4.4、V5；P-10 | — |
| 同上 | 同上 | m4 `internal.ts` L3 理由与 `brand-guard.test.ts`：采纳 | §6 理由段、§8 A 行 | — |
| R2 / `3412b973ea` 相对 `004b210fd4` 的增量 | Gemini 4 Neon（只读，聚焦复核） | 第 1 轮 B1、B4、M1、M2、M4、M5、M6、m1–m4 判为已闭合 | — | — |
| 同上 | 同上 | B1 `logs/`（`initLogging()` 先于锁建 `U/logs/<stamp>/`）与仅含 `migrations/` 的 `state/` 不在 `existing-target` 忽略表，首次升级全部被误判：采纳 | §4.2.1 忽略表与「先判日志」前提、V2 首启用例与反向臂；P-21 | — |
| 同上 | 同上 | M1 用户导出的 `XDG_*` 经 `applyTrustedShellEnvironment` 把投影值写回 main 并在 respawn 叠层：采纳 | §4.3 机制 2 的 `ShellProbeFenceContext.trustedRoots` 拆分、V4；P-22 | — |
| 同上 | 同上 | M2 引用改写漏嵌入记号、词法/canonical 路径不符、跳过 #1569 的 `L/alpha-*` 引用两步都不改：采纳 | §4.2.2 `CredentialRefRemap` 重写（全局记号正则、两种 L 形、6 个历史名映到现名、目标 `path.resolve(U)`）、V5；P-23 | — |
| 同上 | 同上 | M3 1a 与 1b 之间崩溃后 ③ 提前补 marker 或判 `existing-target`：采纳 | §4.2.3 `UserDataMigrationJournal` 与恢复表、§5.1 补 marker 规则限 engine 两片、V2；P-21 | — |
| 同上 | 同上 | m1 `index.ts` 的 `engineDataDir` 调用者仍指旧共享根：采纳，实读为四处（另有 `index.ts:1607`、`data-clear-boot.ts:70`） | §4.3 机制 7 退役 `engineDataDir`、V4；P-24 | — |
| 同上 | 同上 | m2 §5.2 步骤 3 进入步骤 4 时无源计数可比；§4.1 的 `§4.3.6` 笔误：采纳 | §5.2 步骤 4 残件分支、V3；§4.1 引用改为 §4.3 围栏段；顺带订正 §4.2.1 的 `LEGACY_USER_DATA` 行号为 `:15–34` | — |

v3 只改上表第 2 轮各行指向的段落，R1–R10 未重开。是否对 v3 相对 `3412b973ea` 的增量再审由编排器按 `delivery-review` §2 决定；通过后由编排器记录 `verdict`，再把本稿确切版本交给实现者。

**owner 2026-11-30 裁决记录（原话「全部按照你的推荐。」）**：批准取代 `ADR-047`/R17、批准 `packages/core/src/config/discovery.ts` 与 `packages/core/src/plugin/internal.ts` 两处最小 L3 接管，并接受 §9 凭据引用改写后的降级边界（新目录完整保留字节；退回旧版时旧版里 MCP/插件凭据需重填，重新升级后立即可用）。

**交接**：依据版本见 §1；已核为 P-01–P-24；已定勿重开为 R1–R10 及派发书四条已定决定；下一步待规格批准后按 §8 分派，先统一 bootstrap v2、路径与启动分段，再集成数据/G4；遗留去向为实现 PR 的精确接管/registry 同步，以及真实打包验收。I-47 的单 Effect/内核抽取不构成本稿实施前提，也不在本稿设计或实施。仍属推断、待实现期核实的：Code Puppy 无 Tauri 前身（P-13）；命名改写对已改名行无变化（§5.2 步骤 4）；缺 SHM 的残件判据在 Windows 上的可观测性（§5.2 步骤 3）。

**v4 编排器技术修订（2026-11-30，实施恢复 brief）**：批准 §5.2 打开前 Case A/Case B 分流；规格 v1 不变，强化 AC-02/AC-04，R1–R3/R5–R10 不变。依据 Electron **42.3.3 / Node 24.15.0 / SQLite 3.51.3** 实测，只读连接并不会因缺 SHM 而必然失败，反而创建来源 SHM/WAL。探针原始结果（临时目录路径省略，文件名与值逐字保留）：

```json
{"before":["source.db","source.db-wal"],"whileOpen":["source.db","source.db-shm","source.db-wal"],"row":{"n":1},"after":["source.db","source.db-shm","source.db-wal"]}
{"before":["source.db"],"count":1,"whileOpen":["source.db","source.db-shm","source.db-wal"],"after":["source.db","source.db-shm","source.db-wal"]}
```

复现命令为 ui-mac 下 `ELECTRON_RUN_AS_NODE=1 ./node_modules/.bin/electron /tmp/alpha-code-s14-sqlite-source-mutation.cjs`，exit 0（成功复现矛盾，不代表迁移通过）。实现期据本修订分别证明两种 Case A 来源目录文件与字节不变，以及 Case B 尾消息一致与 backup 后立即释放源读事务。编排器已授权实施者同步本节、§5.2 与 plan.md；未归因于 owner 的新决定。
