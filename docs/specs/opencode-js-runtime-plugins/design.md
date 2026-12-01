---
id: DESIGN-opencode-js-runtime-plugins
title: OpenCode JS/TS 运行时插件托管技术设计
summary: Option B 的宿主代码准入、独立自动化引擎、完整性绑定与进程外崩溃熔断；附实现分工和可证伪判据。
kind: tech-design
status: approved
version: 6
spec: spec.md
spec_version: 1
review:
  rounds: 2              # 第 1 轮 Gemini 4 Neon 跨家族审计 REVISE(5B/4M/3m),v2 处置;第 2 轮聚焦复审确认其全部关闭、新发现 2B/1M/3m,v3 逐条处置见 §10,待复审
  reviewed_sha: "6e6dbc7d37"
  verdict: pending
owners: [owner]
last_reviewed: 2026-12-01
---

# OpenCode JS/TS 运行时插件托管技术设计

## 1. 基线

- 用户可见规格：[OpenCode JS/TS 运行时插件托管规格 v0](spec.md)（`draft`），与配套 `docs/design/2026-11-30-js-runtime-plugin-ux/frame.html` 一起待 owner 批准；当前工作树尚无帧文件，待 UX 任务补齐版本引用。本设计保持 `status: draft`，不以 ADR 签署代替规格与界面批准。
- 产品依据：[已接受意图 I-06、I-08、I-09](https://github.com/impharaon/alpha-work/blob/e0eebb026901837688e1a713ba29f797976ec36c/docs/intents/INT-mcp-and-plugin-platform.md)，[U-02/U-03 原话](https://github.com/impharaon/alpha-work/blob/e0eebb026901837688e1a713ba29f797976ec36c/docs/intents/originals/INT-mcp-and-plugin-platform.chat.md#u-03)。U-03：「选 b，确认。」四道护栏按 I-06 原文执行。
- 运行权限依据：[alpha-work:INT-safety I-71（Scheme B）](https://github.com/impharaon/alpha-work/blob/e0eebb026901837688e1a713ba29f797976ec36c/docs/intents/INT-safety.md)：后台自动化仅 Auto；其他第三方扩展子进程在所有档位始终沙盒运行。
- 账本与 IR 依据：S11 单一插件包格式与单一包账本设计 `docs/specs/plugin-package-v2-and-config-4layer/design.md`（本仓分支 `design/plugin-pkg-v2-and-config-4layer` @ `0faf7e5644`，draft，round 1 已修订；该提交尚未推送，故不给链接）。本稿**只对其 §4.2 IR、§4.3 DDL、§4.5 上报通道做增量**（§4.2），不另建类型族或表。
- 代码勘察基线：`alpha-code@6e6dbc7d37`（与 `ce806350d1` 之间只有本特性的两次文档提交，`git diff --stat ce806350d1 6e6dbc7d37` 只列 3 个文档文件）。本稿覆盖 brief 的 D1 ADR、D2 生命周期、D3 四护栏、D4 平台协调、D5 分工/验证；不虚构 SPEC 或 AC 编号，不重做 S4a 声明式半片。
- **冻结前置（缺一不得升 `approved`）**：① owner 签署 [ADR 修订草案](../../decisions/ADR-040-host-code-amendment.md) v3（2026-11-30 签署已记录于该稿）；② 本特性用户可见部分（风险页、列表标签、隔离与恢复状态、各写通道的拒绝表现）以 [规格 v0](spec.md)（`draft`）及配套 UX 渲染稿一起送 owner 批准；③ 独立复审本稿 v3。§4.3 的文案与流程在 ②之前只是**提议**，不是冻结项；本稿冻结的是 main/Core 的契约与失败语义。本提交不改生产代码、现行 ADR、Issue 或 Project。

## 2. 地面真相

只勘察安装 → 注入 → 模块求值 → 自动化选引擎 → 进程退出这条链；已有合法端口或明确新增端口后停止勘察。代码定位中的 `core/`、`ui-mac/`、`ext/`、`util/`、`plugin/`、`server/` 均相对 `packages/`；行号用于复核，符号为定位权威。

| 证据 | 承重事实（`6e6dbc7d37`） |
| --- | --- |
| P-01 | [ADR-040 决策三、四、方案 C 与判据①](../../../.claude/rules/adrs/ADR-040-extension-package-taxonomy.md)禁止安装写 `plugin[]` 和引擎内第三方代码；`ui-mac/src/main/engine-plugin-seal.ts:109` 的 `sealEnginePluginAdditions` 封住磁盘 `plugin`、`plugins` 新增。项目原生来源已有后果 4 的信任例外。 |
| P-02 | `core/src/plugin/module.ts:44–57` 在 npm 解析、`Host.resolve`、`Host.load` / `sources.read` **之前**判 `ManagedPolicy(..., "plugin.use", target)`，去版本只按最后一个 `@` 切；`:168` 的 `loadServer` 求值后才验证 default 的 `id + effect/setup`。验 ABI 本身会执行顶层代码。 |
| P-03 | `core/src/plugin/supervisor.ts:142–148` 的 `PluginSupervisor.activate` 只从 `ConfigPluginSource.operations()` 取装载目标；`sdk.all()` / `instance.all()` 是宿主已求值的 Plugin 值，不是装载目标。`core/src/config/plugin/source.ts:76–81` 每次 `operations()` 重读 `config.entries()` 再 `scan`。`core/src/config.ts:270–275` 的 `options.content` 在 `start()` 时定型。 |
| P-04 | [ADR-049](../../../.claude/rules/adrs/ADR-049-project-opencode-config-behind-trust.md)的唯一规则在 `core/src/config/codepuppy-project-gate.ts`；已接管的 `config.ts` 每次 load 调它的 `finish`（`codepuppy-project-gate.ts:609`），`finish` 已经在这里产出一份 `plugin.use` deny 文档（`:586`）。`ui-mac/engine/engine-embed.ts:78` 的 `startEngine` 在 `start()` 前安装闸门。 |
| P-05 | `ui-mac/src/main/index.ts:1135–1136` 将同一个 `serverReady` 给调度器和解析器；`automation-scheduler.ts:245–296`、`automation-llm.ts:44–62` 先取得引擎/创建会话，后登记 unattended。会话登记挡不住此前的模块求值。 |
| P-06 | `ui-mac/src/main/plugin-sources.ts:74` 的 `createPluginSources` 持有 capture；`:261–267` 校验 npm integrity；`:452–457` 钉 Git commit。`install-from-source.ts:105` 排除 OpenCode 整包，`:467` 的 `sourceOf` 丢弃 Git/本地定位信息。`ext-ipc.ts:1468–1504` 与 `:1312` 是写通道登记。 |
| P-07 | `ui-mac/src/main/server.ts:639` 的 `spawnLocalServer`、`:1186` 的 `onExit`；`:155` `SIDECAR_SERVICE_NAME`、`:156` 启动停滞 60 秒。`index.ts:319–323` 的 `handleSidecarExit` 在 `!server`（未就绪）时直接返回 —— 就绪前死掉的代不进入自愈。`engine-runaway-guard.ts:1–5` 只是日志失控计数。 |
| P-08 | `packages/kernel`、`packages/engine-host`、`PluginPackageV2` / `ExtensionRuntimeSnapshotV1` 仍是设计（S11 / I-09），不在代码基线；不能当现成接口。 |
| P-09 | `PluginModule` 只支持 V2 的 `effect/setup`。[`oh-my-openagent` 入口](https://github.com/code-yeongyu/oh-my-openagent/blob/0f5e564e27b4290d550be60c1c879e38be125dc6/packages/omo-opencode/src/index.ts)有 `setup`；这不是 npm 发行包或功能兼容的证明。 |
| P-10 | `ext/src/plugin.ts:625` 调 `ext/src/plugin-fanout.ts:163` 的 `loadProjectPlugins`；`:190–193` 只 `join(dir, f)` 后 `importModule`，不做 `lstat`/`realpath`，项目 `.codepuppy/plugins/*.js` 可以是指向任意位置的符号链接。 |
| P-11 | `source.ts:147–157`：配置里的绝对路径若是**文件**，记一条 warning 后丢弃，只有目录能进入；`Operation` 不带来源文档路径或 Location。`module.ts:20–24` 的 `PluginModule.make` 只取 `Config`、`Watcher`，没有 `Location`；`supervisor.ts:236–246` 的 `nodeDeps` 无 `Location.node`。 |
| P-12 | `module.ts:119–161` 解析并 watch `./gui-experimental` 入口、把 `features.gui/tui` 与 `gui` bundle 放进 generation；`server/src/handlers/plugin.ts:16–27` 把 bundle 交给客户端。 |
| P-13 | `supervisor.ts:54–69`：`load` 抛错 ⇒ 记失败但**保留**旧 generation（`:74–84` 的 `retained`）；返回 `{ blocked: true }` ⇒ 删除旧 generation 与失败记录。`core/src/plugin.ts:168–178`：setup 失败时恢复 `fallback.plugin`（旧代）。 |
| P-14 | `codepuppy-project-gate.ts:528`、`:538`：原生插件来源一律 `active: true`；`:555–557`：首次 load 拿不到 main 状态时「native declarations apply」—— 失败即放行。 |
| P-15 | `util/src/codepuppy-bootstrap.ts:185`、`:276`：启动文档挂在 `globalThis[Symbol.for("codepuppy.bootstrap")]`；`ui-mac/src/main/sidecar.ts:213` 先 `acceptCodePuppyBootstrap`，`:241` 才 `extPreload`。`plugin/src/codepuppy-package-runtime.ts:20–22` 用进程级 `Symbol.for` 槽跨 ESM bundle 共享。`plugin/package.json:31` 有 `"./*"` 通配导出。`sidecar.ts:66` 已调用 `registerHooks`。 |
| P-16 | `plugin/src/source.node.ts:34`、`:45`：落在 `node_modules` 下的文件不走本地源加载，交回 Node 默认解析 —— Node 24 不剥离 `node_modules` 内的 TS。 |
| P-17 | `server.ts` 的进程级单例：顶层 `let`（`:128`、`:202`、`:213`、`:262`、`:358`、`:630`、`:633`）；`:647–648` 每次 spawn 消费 `consumeDanglingSweepCredit` 并 `clearOfficialConnectorRuntime`；`:857`/`:869` 恢复/清除官方连接器运行态；`:876–878` 单个 `explicitConfigWatch`；`:886` 固定 `serviceName`；`:1055` `installConnectorLaunchState`；`:1112`、`:1150`、`:1265` 单路凭据与 MCP 代理发布。`ui-mac/src/main/codepuppy-unattended.ts:5` 的 `createUnattendedRuns`。 |
| P-18 | `ui-mac/src/main/engine-paths.ts:14–25` 的 `engineDatabasePath`：打包用 `resolveDbPath`，开发态以 `opencode-<channel>.db` 填 `OPENCODE_DB`，可得 `:memory:`。`windows.ts:252–254` 只对 `[engineConnection, ...wsl]` 补 Authorization；`renderer/automations/automation-panel.tsx:104`、`:344` 只接收一个 `serverKey`。 |
| P-19 | `server/src/handlers/plugin.ts:36–46`、`:67–80`：`plugin.check` / `plugin.update` 只接受当前清单里 `source.type === "package"` 的目标；`core/src/plugin/update.ts:40` 才调 `npm.check`。`util/src/npm.ts:58–60` 用 `npm-package-arg` 解析规格，`:224`、`:378` 的 reify 带 `ignoreScripts: true`。 |
| P-20 | S11（P 基线见 §1）：`EntryV2` 的 `opencode-plugin` 变体 `target: { kind: "file"; entry } \| { kind: "npm"; package; version }`（S11 design.md:240–243）；DDL `packages`/`components`（含 `crash_count`、`tripped_at`）/`grants(pkg, capability, granted_at, manifest_digest)`/`tx_log`（S11 :280–351）；`package.crash` + `report-crash`（S11 :455–458）；R9「sidecar 永不打开 packages.db」（S11 :690）。 |
| P-21 | `plugin/src/host.ts:25–64` 的 `Host.resolve`：不带 `name` 时，目录的 `package.json` 同时有 `name` 与 `exports` 才按包名解析（`:30`），否则只试 `<dir>/server`、`<dir>/index`（`util/src/runtime/import.node.ts:20–49` 按扩展名补全），**不看 `main`**；带 `name` 时从 `<directory>/package.json` 解析裸说明符 `<name>/server`、`<name>`，`exports` 与 `main` 都生效。`source.ts:166–176`：目录目标解析不出 server/gui 入口 ⇒ 静默丢弃（`:172`）；入口 realpath 不在目录 realpath 之内 ⇒ 丢弃（`:174–176`）。 |
| P-22 | S11 存储与回收（S11 :289、:297、:299–303、:361–364、:561–569）：copy 包 `packages.content_digest = treeDigest`（适配器源树，不含 reify 产物），目录 `state/packages/<hex>/` 只读；`package_files` 以 `content_digest` 为键；commit 第 4 步删除不被任何 `packages` 行引用的 `package_files` 行；after-commit (d) 删除不被任何 `packages.content_digest` 引用的 `state/packages/` 目录。link 包 `content_digest` 为 NULL、只记 `link_root`，不落盘、不 GC。S11 运行期快照的 `packages[]` 带 `scope: "global" \| { scopeKey, projectPath }` 与 `packageRoot`（S11 :430–447）。 |
| P-23 | `core/src/plugin/supervisor.ts:99–114`：所有 operation 装载完后才按 id 去重，后出现者转成失败记录丢弃，其 `effect` 永不被调用。 |
| P-24 | `core/src/plugin/source-directory.ts:21–31`：`.opencode/plugin(s)` 的发现**跟随符号链接**（`:26–28`），单个 `.js`/`.ts` 文件与目录都是目标；`module.ts:116–119` 对单文件本地目标直接当 server 入口装载。`ext/src/plugin-fanout.ts:84` 的 `projectPluginContext` 只包住经 `loadProjectPlugins` 装载的项目插件。 |
| P-25 | `codepuppy-project-gate.ts:423–431`：每次配置装载的 `begin` 先 `realpath` Location 目录、只读一次 `trusted`；`finish`（`:609`）在同一闭包里执行，因此拿得到本次装载的规范目录与信任结论。 |

## 4. 接口契约

### 4.1 ADR 替代边界

精确条文以 [修订草案 v3](../../decisions/ADR-040-host-code-amendment.md) 为唯一文本。本设计选择：**S11 账本管理安装；进入引擎的唯一通道是 ADR-049 闸门 `finish` 在每次配置装载时追加的一份 Code Puppy 自有内存文档；不往磁盘 `plugin[]` / `plugins[]` 加条目**。磁盘 seal 保留。

替代的是 ADR-040 决策三第 2/3 项、决策四条件③、方案 C 的绝对禁令及判据①中与「受管 OpenCode JS/TS 宿主代码」冲突的部分；决策三第 1 项收窄为禁止安装修改磁盘数组。Bundle/来源与载荷分离、声明式路径、非 JS 扩展的沙盒边界不变；旧 Phase 4、旧 profile/engine capability 不复活。ADR-049 的项目分类与信任记录不重建，其「允许后原样加载」对插件增加本例外的同意、用途与隔离合取。

### 4.2 S11 的 IR / 账本 / 上报增量（唯一形状）

不存在 `HostCodePayload`、`HostCodeRevision`、`HostCodeConsent` 或任何平行表；下面是对 S11 原文的**加法**，S11 下一版须逐字并入，二者共用一份 DDL。S11 尚未发布，`user_version` 仍为 1，不写迁移。

**IR（S11 §4.2 增量 ③ 的加法）** —— 只加一个来源事实：

```ts
export type OpenCodePluginTarget =
  | { kind: "file"; entry: RelPath }
  | { kind: "npm"; package: string; version: string; integrity: Sri } // + integrity:registry dist.integrity 原文,缺失 ⇒ 解码 `schema`
export type Sri = `sha512-${string}` // 只收 sha512;其他算法 ⇒ 解码 `schema`
```

Git 与本地包走 S11 的 `copy` 物化（`content_digest` 已是树摘要），不需要 IR 增量。

**运行期绑定** —— main 在 prepare 之后派生，包、目录、适配器都不能填写，所以不进 IR（进 IR 会让每次重建改变 `manifest_digest`，也会让包作者预填政策资源）。它落在 S11 的同一张 `components` 表，并随 S11 运行期快照的条目下发。绑定按包的物化方式分两种 —— 托管安装有固定运行树，原生来源保留实时编辑、没有运行树：

```ts
export type OpenCodePluginBinding =
  | {
      materialization: "copy"              // 托管安装(npm / Git / 本地复制)
      sourceKey: string                    // main 由规范来源身份生成:npm 包名 / Git URL + 子目录 / 本地 realpath
      policyResources: readonly string[]   // main 绑定的原始 npm 名 / 来源路径;§4.4 第 3 步逐个查 plugin.use
      runtimeDigest: Sha256                // 运行树的 pluginTreeDigest(= components.runtime_digest)
      runtimeRoot: string                  // = <userData>/state/runtime/<runtimeDigest 的 hex>,main 派生;§4.4 解析守卫的根
      loadTarget: string                   // = <runtimeRoot>/.entries/<entryKey>,main 派生;每条目一个只含 server.mjs 的目录
    }
  | {
      materialization: "link"              // ADR-049 原生来源:.opencode/plugin(s)、配置里的路径、.codepuppy/plugins
      sourceKey: string                    // 来源文件/目录的 realpath
      policyResources: readonly string[]
    }
// S11 ExtensionRuntimeSnapshotV1.packages[].entries[] 的加法
entries: Array<{ entry: EntryV2; enabled: boolean; tripped: boolean; hostCode?: OpenCodePluginBinding }>
// 不变量:entry.kind === "opencode-plugin" ⇔ hostCode 存在;hostCode.materialization 等于所在包的 materialization;
//        copy 的 loadTarget 在 runtimeRoot 之内,runtimeRoot 不在任何 packageRoot 之内(运行树与 S11 包树是两棵树)
```

`runtimeRoot`、`loadTarget` 由 `runtimeDigest` 与 `entryKey` = `sha256Hex(utf8(entry_id))` 的前 32 位派生（与 S11 `packageKey` 同法，S11 :365；大小写不敏感的文件系统上不同 id 也不碰撞），不入库 —— 与 S11 的 `packageRoot` 由 `content_digest` 派生同形。

**DDL（写进 S11 §4.3 的 `CREATE TABLE` 原文）**：

```sql
-- packages:加一列
  source_key TEXT,                          -- manifest 的 risk.hostCode = true 时由 mutate 强制非空;其余 NULL
-- components:加三列与三条 CHECK;crash_count 改为仅诊断的失败次数
  runtime_digest        TEXT,                -- copy 包的 opencode-plugin 条目必填;link 包与其他 kind 为 NULL
  policy_resources_json TEXT,                -- JSON 字符串数组
  trip_reason           TEXT CHECK (trip_reason IN ('load-failed','engine-exit','startup-stall','heartbeat-lost','incomplete-start','reserved-id')),
  CHECK ((kind = 'opencode-plugin') = (policy_resources_json IS NOT NULL)),
  CHECK (kind = 'opencode-plugin' OR runtime_digest IS NULL),
  CHECK ((tripped_at IS NULL) = (trip_reason IS NULL)),
  -- 跨表不变量(CHECK 表达不了,由唯一写口 mutate 强制):opencode-plugin 条目 runtime_digest IS NOT NULL ⇔ 所在 packages.materialization = 'copy'
-- grants:加一列与一条 CHECK
  source_key TEXT,
  CHECK ((capability = 'host-code') = (source_key IS NOT NULL)),
-- 新表:装载尝试(只有 main 写;sidecar 不打开本库,S11 R9)
CREATE TABLE host_code_attempts (
  attempt_id        TEXT PRIMARY KEY,         -- main 生成的 UUID
  pkg               INTEGER NOT NULL REFERENCES packages(pkg) ON DELETE CASCADE,
  entry_id          TEXT NOT NULL,
  directory         TEXT NOT NULL,            -- 发起装载的 Location 目录(realpath);同一包可在多个 Location 并发装载
  engine_generation INTEGER NOT NULL,         -- 交互引擎代号(server.ts 的 sidecarGen)
  runtime_digest    TEXT NOT NULL,            -- copy:固定运行树摘要(= components.runtime_digest);link:本次观察到的 server 入口文件摘要
  started_at        TEXT NOT NULL,            -- ISO-8601 UTC
  phase             TEXT NOT NULL CHECK (phase IN ('importing','active','healthy','planned-stop','failed'))
);
-- tx_log.op 的 CHECK:删 'report-crash',加 'host-code-attempt','host-code-quarantine','host-code-retry'
```

**同意的唯一语义（S11 `grants` 行）**：宿主代码同意 = 一行 `grants(pkg, 'host-code', granted_at, manifest_digest, source_key)`；作用范围就是该 `packages` 行的 `scope`/`scope_key`，不另设范围字段。

- 首次安装 / 首次启用缺该行 ⇒ `consent-required`，经 §4.3 风险页写入。
- **同来源更新**：S11 原则「新版本 digest 变 ⇒ 授权不覆盖新增能力」。`host-code` 不是新增能力，因此当新 manifest 仍 `risk.hostCode = true` **且** `grants.source_key = packages.source_key` 时，更新事务在同一 commit 内把该行 `manifest_digest` 改成新值（main 重盖章，不出现用户步骤）。
- **来源变化**（包名、Git URL/子目录、本地 realpath 任一变）或**声明式包首次出现 `opencode-plugin` 条目**：更新事务删除/不写该行 ⇒ 下次启用 `consent-required`。
- 没有到期、每次启动确认或每版本重确认 —— 那会是 spec 之外的新用户步骤（CLAUDE.md 原则 1）。

**上报通道（取代 S11 §4.5 的 `package.crash`）**：宿主代码条目不再事后上报崩溃，改为 main 持久提交的检查点。消息走 S11 已选的同一条 parentPort 窄通道，同一套「形状不对即丢」解析：

```ts
type HostCodeBeginRequest = {
  type: "host-code.begin"; requestId: string; packageId: PackageId; scopeKey: string; entryId: string; directory: string
  digest: { kind: "pinned"; runtimeDigest: Sha256 }    // copy:main 比对 components.runtime_digest 并按 package_files 重验运行树
        | { kind: "observed"; entryDigest: Sha256 }    // link:端口在 begin 前对 realpath 后的 server 入口文件求 sha256;main 只记录
}
type HostCodeBeginReply   = { type: "host-code.begin.reply"; requestId: string; result: { ok: true; attemptId: string } | { ok: false; code: HostCodeError } }
type HostCodeFailureReason = "load-failed" | "reserved-id"   // 与 trip_reason 同值;main 直接写入,不解析 detail
type HostCodeOutcome =
  | { phase: "setup-complete" }
  | { phase: "load-failed"; reason: HostCodeFailureReason; detail?: string }   // detail 只作诊断文本
type HostCodeSettle       = { type: "host-code.settle"; requestId: string; attemptId: string } & HostCodeOutcome
type HostCodeSettleReply  = { type: "host-code.settle.reply"; requestId: string; ok: boolean }
type EngineHeartbeat      = { type: "engine.heartbeat"; generation: number; seq: number }   // §5.2
```

`components.crash_count` / `tripped_at` / `trip_reason` 只经 `host-code-quarantine` 写；`report-crash` 删除。声明式条目没有 I-06 熔断，不需要 `package.crash`。

**准备（prepare）与完整性**：

- npm：固定版本 + 上面的 `integrity`；Git：固定 commit + 子目录 + 树摘要；本地托管：复制当次 capture，保留真实来源供更新。运行期不解析 floating tag。
- **运行树**（只对 copy 包的 `opencode-plugin` 条目；一个包 revision 一棵，同包多条目共用）：

  ```text
  <userData>/state/runtime/<runtimeDigest 的 hex>/   = runtimeRoot,只读,节点 = package_files(content_digest = runtimeDigest)
    package.json, package-lock.json, <包文件…>       Git/本地:复制该包树;npm:reify 根的合成 package.json 与锁文件
    node_modules/…                                   reify 产出的依赖闭包(npm 目标本体也在这里),依赖按 npm 规则提升
    .entries/<entryKey>/server.mjs                   每条 opencode-plugin 条目一个再导出 shim = 该条目的 loadTarget 目录
  ```

  shim 只有两行 `export * from "<rel>"` 与 `export { default } from "<rel>"`。`<rel>` 是 prepare 时解析出的 server 入口相对 shim 的路径 —— npm 目标用 `Host.resolve({ directory: <staging runtimeRoot>, name: package }).server`（`plugin/src/host.ts:25`，与引擎同一个函数；带 `name` 时 `exports` 与 `main` 都生效，P-21），file 目标用 `<staging runtimeRoot>/<entry>`。用相对说明符，运行树摘要与绝对位置无关；用 `.mjs`，不受 reify 根 `package.json` 的 `type` 影响。解析不出 server 入口 ⇒ `abi-incompatible`。引擎侧对 `loadTarget` 调 `Host.resolve({ directory })`（无 `package.json` ⇒ 试 `<dir>/server` 并补出 `.mjs`，P-21），入口 realpath 在 `loadTarget` 之内，通过 `source.ts:174–176`；shim 目录里没有 `tui` / `gui-experimental` / `rpc` 文件，所以托管条目只有 server 入口。
- 依赖闭包由 main 用 Code Puppy 自有 `util/src/codepuppy-npm-reify.ts`（复用 `NpmConfig.load` 与 `@npmcli/arborist`）的 reify 安装进运行树的 staging 目录，**必带 `ignoreScripts: true`**（P-19）；任何 install/postinstall/prepare 脚本都不执行，依赖它的包在 prepare 报 `abi-incompatible` 并保留错误。本稿不设构建步；将来若要在 main 跑构建，必须经 main 侧围栏（`ui-mac/src/main/plugin-command-fence.ts` 同形），Windows 无围栏时失败并披露，不引用 sidecar 的 `ExecutionLifecycleHost.spawnSubprocess`。
- **TS 合同（Electron Node 24）**：包自身（`node_modules` 外）的可执行 `.ts`/`.tsx`/`.mts`/`.cts`/`.jsx` 保持静态 AST 检查，非可擦除 `enum`/`namespace`/参数属性/JSX 与包自身 `tsconfig*.json` 的 paths 报 `abi-incompatible`；声明文件 `.d.ts`/`.d.mts`/`.d.cts` 不参与 ABI 拒绝。依赖内不因存在未被装载的 TS/JSX 源码或 tsconfig paths 拒绝 prepare；但每个插件经 `Host.resolve` 或 file target 解析出的真实入口若在 `node_modules` 内，且匹配 `/\.(?:tsx?|mts|cts|jsx)$/i`、不是声明文件，仍报 `abi-incompatible`。所有文件（含声明、休眠源码与配置）仍逐字节哈希、封存并纳入运行树摘要。依赖在运行时真正导入 `node_modules` 内 TS 时，由 Electron Node 24 的 `ERR_UNSUPPORTED_NODE_MODULES_TYPE_STRIPPING` 拒绝，沿 PluginModule.load / 护栏④的失败路径隔离；不自造转译器或构建绕过。ignoreScripts、SRI 与符号链接逃逸检查不变。
- **运行树不得含符号链接**：prepare 拒绝捕获树中的 `node_modules` 符号链接及非目录根节点；在 reify 前先完成 realpath 包含校验与树内链接实化，reify 后再重复校验与实化。指向树外的链接 ⇒ `path-escape`（S11 错误码）；`package_files` 中运行树节点不出现 `kind = 'symlink'`。
- 每次 `host-code.begin` 前 main 按 `package_files` 重验 copy 条目的运行树；不符 ⇒ `integrity-mismatch`，不重新下载掩盖差异。link 条目没有运行树，不做这一步（见下「原生来源」）。

**运行树存储与回收（S11 §4.3、§5 的加法，与上面的 DDL 一起逐字并入 S11）**：运行树是 S11 包树之外的另一棵只读内容寻址树，不放进 `packageRoot`（`content_digest` 只覆盖适配器源树，放进去会让 `pkg.tree` 校验失败，P-22）。

- §4.3 存储：增加 `state/runtime/<hex>/`（`hex` = `components.runtime_digest`），权限与只读规则同 `state/packages/<hex>/`；节点记在同一张 `package_files`，键值就是 `runtime_digest`。
- §5 第 2 步 prepare：copy 包带 `opencode-plugin` 条目时，在同一个 `state/staging/<txId>/` 下另建运行树（reify → shim → 校验 → 设权限 → fsync）；第 3 步 materialize 对 `state/runtime/<hex>/` 与包树同法「不存在则 rename，已存在则按 `package_files` 复核后丢弃」。
- §5 第 4 步 commit 与 after-commit (d) 的**活引用集合 = `packages.content_digest ∪ components.runtime_digest`**：commit 只删不在该并集里的 `package_files` 行；(d) 对 `state/packages/` 与 `state/runtime/` 都只删 `hex` 不在该并集里的目录。卸载级联删 `components` 行后，下一次 (d) 回收运行树；同内容重装复用已有目录，旧 tx 重放删不掉它（S11 R18 的现算语义不变）。

**原生来源（ADR-049 引用管理）**：用户文件不改写/复制，保留实时编辑语义；本代观察摘要不冒充永久固定。原生 JS/TS 插件同样要一行 `host-code` 授权（挂在 main 为该原生来源建的 S11 `link` 物化包行上，`source_key` = 来源文件/目录 realpath），首次发现只列为待启用（§4.4 第 2 步）。link 条目 `runtime_digest` 为 NULL、不进 `package_files` 校验；每次 `begin` 前端口对 realpath 后的 server 入口文件求 sha256，以 `digest.kind = "observed"` 上送，main 只把它记进 `host_code_attempts.runtime_digest`，并照常重验来源 realpath 仍等于 `grants.source_key`、项目信任、授权与未隔离。它们由引擎原有的发现路径装载，不经 `finish` 投影（§4.4）。**原生 npm/Git 规格**（`opencode.json` 里的 `"plugin": ["foo@1"]`、`git+https://…`）不交给引擎安装：它们在 §4.4 被拒为 `managed-install-required`，定制中心对该条目给出「托管安装」动作，走与市场安装相同的 capture → prepare → 同意；用户文件不改。

**ABI**：以真实 revision 在真实引擎中的结果为准。缺 V2 `effect/setup` ⇒ `abi-incompatible`，保留包与错误，不回退 V1 引擎、不新增兼容循环。`oh-my-opencode` 取实际发行包验收；指定发行版没有 V2 入口时向编排器交回该版本缺口。

### 4.3 护栏①：风险页与 IPC（文案为提议，待 spec/UX）

复用定制中心安装/详情/列表。下面的文案与步骤是交给 `delivery-spec` / `delivery-ux` 的**提议**，以获批 spec 与渲染稿为准；本节冻结的只是 DTO、通道与失败语义。

| 元素 | 提议 |
| --- | --- |
| 列表/详情标签 | 宿主代码 · 无沙盒 |
| 标题 | 允许「{插件名}」运行宿主代码？ |
| 正文 | 此插件会在 Code Puppy 的引擎中运行，不受沙盒保护，可以读取和修改你电脑上的文件，也可以访问网络。只安装你信任的插件。 |
| 辅助一句 | 后台自动化不会加载此类插件。 |
| 信息 | 名称、来源、固定版本/commit 或本地路径 |
| 按钮 | 「允许并安装」/「允许并启用」；「取消」 |

```ts
type HostCodeAction = "install" | "enable" | "update"
type HostCodeRef =
  | { kind: "candidate"; candidateId: string }                                  // 来源安装(npm/Git/本地)已 capture 的候选
  | { kind: "catalog"; catalogId: string }                                      // 已验签目录条目
  | { kind: "installed"; packageId: string; scopeKey: string }
  | { kind: "native"; directory: string; file: string; entry: string }          // ADR-049 原生来源(NativeFileRef 同形)
type HostCodePreviewRequest = { action: HostCodeAction; ref: HostCodeRef; scope: { kind: "global" } | { kind: "project"; directory: string } }
type HostCodePreview = {
  previewId: string
  name: string
  sourceLabel: string
  revisionLabel: string
  disclosure: "host-code-unsandboxed-v1"
  consentRequired: boolean
}
type HostCodeConfirmRequest = { previewId: string; requestId: string }        // requestId:renderer 生成的 UUID
type HostCodeRecoveryRequest = { packageId: string; scopeKey: string; action: "retry" | "disable" | "uninstall" }
type HostCodeError =
  | "unknown-preview" | "source-changed" | "project-changed" | "revision-changed"
  | "consent-required" | "managed-install-required" | "policy-denied" | "project-untrusted"
  | "integrity-mismatch" | "abi-incompatible" | "path-escape" | "reserved-id"
  | "quarantined" | "runtime-unavailable" | "transaction-failed"
type HostCodeResult<T> = { ok: true; value: T } | { ok: false; code: HostCodeError }
```

- 通道：`ext-host-code-preview`（读）→ `HostCodeResult<HostCodePreview>`；`ext-host-code-confirm`、`ext-host-code-recover` 登记在现有 gated write 表（P-06）→ `HostCodeResult<{ packageId: string; enabled: boolean }>` / `HostCodeResult<{ packageId: string }>`。
- main 以随机 `previewId` 留存 capture、目标 revision（`manifest_digest` + `runtimeDigest`）、action、scope、原安装代与 `event.sender.id`。renderer 不回传入口、路径、包声明、digest 或 `confirmed: true`。
- **一窗一份 preview**：同一 sender 开始新 preview 时释放它上一个未消费 preview 的 capture；窗口销毁释放全部。无额外 TTL。
- **幂等**：confirm 结果按 `(senderId, previewId)` 缓存到窗口销毁；同 `requestId` 或同 `(senderId, previewId)` 重放返回第一次的结果，不重复提交。
- confirm 重验 sender、项目身份、来源、旧安装代与**目标 revision**：源变 ⇒ `source-changed`，项目变 ⇒ `project-changed`，`action: "update"` 时候选的 `manifest_digest`/`runtimeDigest` 与 preview 绑定值不同 ⇒ `revision-changed`。成功时在**一个** S11 事务里写 `grants('host-code')` + 安装/开关。取消不提交、不求值。preview 不执行第三方代码，不跑包脚本。

**所有写通道统一 fail-closed**：下列入口遇到结果会让一个缺 `host-code` 授权的 `opencode-plugin` 条目变为 enabled 时，一律不写、返回 `consent-required`，renderer 据此打开风险页；只有 `ext-host-code-confirm` 能写该授权。

| 写入口 | 现有位置 | 行为 |
| --- | --- | --- |
| `installFromSource`（npm/Git/本地） | `ext-ipc.ts` 来源安装 | 候选含 `opencode-plugin` ⇒ `consent-required` + `candidateId` |
| `installCatalog` | 同上 | ⇒ `consent-required` + `catalogId` |
| `installPackage`（导入/包形安装） | 同上 | 同上 |
| `setPackageState(enabled)` | 同上 | 缺授权 ⇒ `consent-required`；`tripped` ⇒ `quarantined`（只能走 recover） |
| `setNativeSourceState(enabled)` | ADR-049 原生绑定 | 原生插件缺授权 ⇒ `consent-required`；原生 npm/Git 规格 ⇒ `managed-install-required` |
| `codepuppy.hub.install.request`（模型工具） | ext hub 工具 | 一律不代点同意：返回 `consent-required` 与定制中心入口 |

风险同意不等于项目信任、其他能力授权或 Auto 的沙盒承诺；未信任项目复用已有允许项目入口；策略拒绝返回 `policy-denied`。

### 4.4 护栏②/④：运行准入

**唯一注入通道**（P-03、P-04、P-11）：`PluginSupervisor.activate` 只认 `ConfigPluginSource.operations()`，后者每次重读 `config.entries()`；`options.content` 在启动时定型。因此：

1. sidecar 收到的运行期快照（S11/I-09）中，满足 `projectable(pkg, entry, location)` 的条目，其 `loadTarget`（每条目一个 shim 目录，§4.2）由 `CodePuppyProjectGate.finish` 追加为**一份** Code Puppy 自有 `Document { plugins: [...] }`，排在闸门 deny 文档之后。`projectable` = `hostCode.materialization === "copy"` ∧ `enabled && !tripped` ∧（包 `scope === "global"`，或 `scope.scopeKey` 等于按 S11 `scope_key` 算法（S11 :284）对本次装载 `begin` 的 realpath 目录算出的值且本次装载 `trusted`，P-25）。原生 `link` 条目一律不投影：`.opencode/plugin(s)` 与配置路径由引擎原有发现路径装载，`.codepuppy/plugins` 只经 `loadProjectPlugins` 在 `projectPluginContext` 里装载（P-24）；另一个项目的托管包也不会进入本 Location。每代配置装载都重算，交互引擎只在启动时拿到快照。
2. **任何宿主代码状态变化都换代**：安装、启用、停用、更新、卸载、隔离、重试都由 main 提交后重启交互引擎（已 import 的代码不能热卸载，§5.1）。所以不需要运行中改 `options.content`，也不需要新的热加载端口。
3. 不经 `sdk.all()` / `instance.all()`：那要求宿主先 import 第三方模块，等于绕开准入。

**准入端口**（新增 Code Puppy 自有模块 `plugin/src/codepuppy-runtime-plugins.ts`，经 `./*` 通配导出，P-15；进程级槽）：

```ts
const slot = Symbol.for("codepuppy.runtime-plugins.v1")       // globalThis[slot];engine.mjs 与 ext/server.js 两个 bundle 共享
export type EnginePurpose = "interactive" | "automation"
export type RuntimePluginRef = { target: string; directory: string }   // 原始 operation.target;directory = Location realpath
export type HostPluginAdmission =
  | { kind: "first-party" }                                             // 走上游原路径
  | { kind: "refused"; code: HostCodeError | "automation" | "disabled" }
  | { kind: "admitted"; packageId: string; scopeKey: string; entryId: string; binding: OpenCodePluginBinding }
export type RuntimePluginHost = {
  purpose: EnginePurpose
  admit(ref: RuntimePluginRef): Promise<HostPluginAdmission>                                     // 纯本地:快照 + 闸门状态,不 I/O
  begin(admitted: Extract<HostPluginAdmission, { kind: "admitted" }>, directory: string): Promise<{ ok: true; attemptId: string } | { ok: false; code: HostCodeError }>
  settle(attemptId: string, outcome: HostCodeOutcome): Promise<void>                             // §4.2
}
type SnapshotPackage = ExtensionRuntimeSnapshotV1["packages"][number]        // S11 快照 + §4.2 的条目加法
type SnapshotEntry = SnapshotPackage["entries"][number]
export function projectable(pkg: SnapshotPackage, entry: SnapshotEntry, location: { directory: string; trusted: boolean }): boolean   // finish 与 admit 共用的唯一判定
export function bindRuntimePluginHost(host: RuntimePluginHost): void   // 进程内只能绑一次;第二次抛错
export function runtimePluginHost(): RuntimePluginHost | undefined
```

- `purpose` 来自启动文档 `CodePuppyBootstrap.purpose`（`util/src/codepuppy-bootstrap.ts` 加必填字段，`CODEPUPPY_BOOTSTRAP_VERSION` 升 2，不留旧版解析）。`sidecar.ts` 在 `acceptCodePuppyBootstrap` 之后、`extPreload`（`:241`）之前调用 `bindRuntimePluginHost`；Session agent、项目配置、renderer 都改不了它。
- `begin` / `settle` 走 §4.2 的 parentPort 消息，**超时 10 000 ms**；超时、通道错误、回复形状不对一律当拒绝：不 import、条目状态 `runtime-unavailable`，不写隔离（不能定责）。
- **第一方集合**：随应用构建固定的入口（`bootstrap.paths.extPlugin` 等 main 写进启动文档的绝对路径）按 realpath 逐字相等判定；不按 `id`、`opencode.*`、包名、目录前缀或模块声明判定。

**L3 窄接管（三处，`scripts/north-star-guard.sh` 的 `UPSTREAM_EXCLUDES` 各加一条，并进 `docs/architecture/codepuppy-authority-registry.json`）**：

| 文件 | 唯一改动 |
| --- | --- |
| `core/src/plugin/supervisor.ts` | `nodeDeps` 加 `Location.node`；调用 `modules.load(operation, { install, directory: location.directory })`；去重丢弃带宿主代码标记的 generation 时 settle（下面第 9 步）。其余不动。 |
| `core/src/plugin/module.ts` | `load` 第一句调用准入（下面 1–8 步）；`options` 加 `directory`；所有拒绝/失败都 `return { blocked: true }`，不抛错 —— 让 supervisor 删掉旧 generation（P-13），而不是保留旧代。 |
| `core/src/plugin.ts` | `activate` 的 setup 失败分支：失败的 generation 带 Code Puppy 宿主代码标记时**不恢复** `fallback.plugin`，记失败并停用。 |

`PluginModule.load` 的准入顺序（`module.ts` 接管块，规则本体在 `codepuppy-runtime-plugins.ts`，上游文件只调用）：

1. **端口与用途**：`runtimePluginHost()` 未绑定 ⇒ 只放行第一方。`admit` 返回 `first-party` ⇒ 原路径继续。`purpose = "automation"` ⇒ 一切非第一方目标 `refused: automation`，早于任何解析/下载。
2. **快照与闸门**：目标必须是本代快照里对本 Location `projectable` 的条目的 `loadTarget`（与 `finish` 同一判定 —— 用户配置里手写另一个项目或已停用条目的 `loadTarget` 路径同样被拒），或 ADR-049 原生绑定里 main 状态为 enabled 且有 `host-code` 授权的原生 `link` 来源。**main 状态缺席 = 待启用**（取代 P-14 的失败即放行，见下）。原生 npm/Git 规格（非绝对路径、不在快照里）⇒ `managed-install-required`。项目原生来源还须 ADR-049 的同一项目身份/信任读取通过。
3. **政策**：对 ① 原始 `operation.target`、② `binding.policyResources` 每一项、③ `loadTarget` 的 raw 路径与 `realpath` 分别查 `ManagedPolicy("plugin.use")`，任一 deny ⇒ `policy-denied`。npm/Git 规格一律经 `npm-package-arg`（P-19，已有依赖）取规范包名再查，`@scope/name@range`、`npm:` 别名、`git+…#commit` 都归一到同一个名字；绝对路径不剥 `@`。
4. **完整性与开始**：`begin` 成功拿到 `attemptId` 之前禁止 `Host.load` / `sources.read`。main 在 `begin` 里重读 `packages.db`（enabled、授权、`tripped_at`、作用域与信任），copy 条目再比对 `digest.runtimeDigest` 并按 `package_files` 重验运行树，link 条目改为核对来源 realpath 仍等于 `grants.source_key` 并记下观察摘要（§4.2），然后写 `host_code_attempts(phase='importing')` 才回复。
5. **装载**：`install: false`（绝对路径不进 `Npm.add`）。copy 条目的 `operation.target` 就是第 2 步匹配到的 `loadTarget`（目录），原样装载；原生 link 条目保持 `operation.target` 原样 —— 单文件或目录都按 `module.ts:116–119` 的原路径装，不替换成目录。两种目标的 `source()` 都是 `local`，因此不会进入 `plugin.check` / `plugin.update`（P-19）；原生 npm/Git 规格已在第 2 步被拒，同样到不了这两个端点。
6. **只装 server 入口**：copy 条目的 shim 目录本来只有 server（§4.2）；原生目标的 `entrypoints.gui` / `tui` 置空 —— 不 watch、不算 bundle、`features` 不出现 `gui`/`tui`，`plugin.gui` 对它返回既有的 `PluginNotFoundError`（P-12）。
7. **保留 id**：`loadServer` 之后，第三方模块的 `id` 匹配 `/^(opencode|codepuppy)(\.|$)/` ⇒ `settle({ phase: "load-failed", reason: "reserved-id" })` + `blocked`，在回到 supervisor 前拒绝，不让它按 id 顶掉 `codepuppy.ext` 或 `opencode.config.policy`。此时顶层代码已执行，按 §5.2 隔离（`trip_reason = 'reserved-id'`）。
8. **检查点**：返回的 generation 打上宿主代码标记 `{ attemptId }`（`plugin.ts` 与 `supervisor.ts` 接管用），`effect` 包装为 setup 成功 ⇒ `settle({ phase: "setup-complete" })`、setup 失败 ⇒ `settle({ phase: "load-failed", reason: "load-failed" })` 后再把失败交回原生命周期。import / `loadServer` 抛错 ⇒ 同样 `reason: "load-failed"` + `blocked`。
9. **重复 id**（`supervisor.ts` 接管块）：去重（P-23）丢掉的 generation 带宿主代码标记时，在 `resolve` 返回前 `settle({ phase: "load-failed", reason: "load-failed", detail: "duplicate-id" })`。它的顶层代码已执行、`effect` 永远不会被调用；不 settle 的话尝试会一直停在 `importing`。按 §5.2 第 1 条它能唯一定责，只隔离该包。

这是独立于配置 allow 优先序的必经合取，不能用一条低于 MDM 的 deny 代替。既有 `PluginModule` 的政策判断保留。

**原生来源默认关闭**（取代 P-14）：`codepuppy-project-gate.ts`（Code Puppy 自有文件）的 `nativeView` 对 `kind: "plugin"` 来源默认 `active: false`；main 状态未取到时这些来源一律进入 `plugin.use` deny 文档（待启用），MCP/agent/command 的既有行为不变。

**进程内解析守卫**：`sidecar.ts` 已有的 `registerHooks`（P-15）加一条 resolve 规则：父模块 URL 落在某个第三方根之内时，解析结果只能是 ① 同一根之内（realpath 判定）、② `node:` 内建、③ `@opencode/plugin` 及其子路径；否则抛 `ERR_CODEPUPPY_PLUGIN_IMPORT_ESCAPE`，在模块链接期失败 ⇒ `load-failed`。每个获准目标恰好一个根，且该目标自己的入口 realpath 一定落在根内（否则守卫对它根本不生效）：

- copy 条目：根 = `runtimeRoot`（不是 `loadTarget`）—— shim、包文件、`node_modules/<pkg>` 与提升到 `node_modules/<dep>` 的依赖都在里面，同一包的多条目共用一根。
- 原生 link 条目：目标 realpath 仍在发现它的配置目录（`.opencode` 或配置文件所在目录）realpath 之内 ⇒ 根 = 该配置目录 realpath（含其 `node_modules`）；目标经符号链接或配置绝对路径落在别处 ⇒ 根 = 目标 realpath（目录目标）或其所在目录（单文件目标）。上游发现本就跟随符号链接（P-24），所以这里不拒绝 `.opencode/plugin(s)` 里的链接，只把根绑到链接指向的真实位置 —— 拒绝会给原生来源加一条上游没有的限制。`.codepuppy/plugins` 是 Code Puppy 自己的扇出目录，仍按下文拒绝符号链接。它挡的是装载链里的相对/绝对/裸说明符逃逸；宿主代码运行后自己用 `fs`/`child_process` 读写是已披露风险，不是这条守卫的承诺。

**第二注入点同链收口**（P-10）：`ext/src/plugin-fanout.ts` 的 `loadProjectPlugins` 在 `importModule` 前：① `lstat` 拒绝符号链接、`realpath` 必须在 `.codepuppy/plugins/` 之内；② 经 `runtimePluginHost()` 走同一 `admit` → `begin`，按获准的 realpath import；③ 原 setup/cleanup 不变，结果经 `settle` 回报。端口未绑定或 `purpose = "automation"` ⇒ 不 import 任何项目 JS。「ext 是第一方」不推导出「ext import 的项目 JS 是第一方」。

### 4.5 护栏③：独立自动化引擎

| 候选 | 结论与依据 |
| --- | --- |
| 同一引擎按 Session 筛 hook/tool | 否决：模块在 Location 激活时已求值；unattended 登记晚于会话创建（P-02/03/05）。 |
| 同一进程两个 Location / 两张 Layer 图 | 否决：模块缓存、`globalThis`、事件循环共享。 |
| **独立 OS 引擎进程 + 启动文档固定 `purpose = "automation"`** | **采纳**：准入在该进程任何 Location 激活前就拒绝全部第三方目标。 |

**main 的用途实例**：`spawnLocalServer` 的模块级状态收成按 `EnginePurpose` 索引的实例记录；自动化实例按需启动、复用、不按任务多建，不加 UI 模式开关。两者用同一 `startEngine` 与 OpenCode 2 SDK。`startAutomationScheduler`、`initAutomationLlm` 的 awaitServer 改接 automation 实例；定时、「立即运行」、解析临时会话、其子会话与延续都在这里。不可用时任务失败 `runtime-unavailable`，**不回落交互引擎**。

每个 P-17 单例的冻结归属（实现者用 `grep -n '^let ' ui-mac/src/main/server.ts` 复核，新出现的单例必须在实现片里归入下表之一）：

| 单例 | 归属 |
| --- | --- |
| `consumeDanglingSweepCredit`（`:647`） | 仅 `interactive` spawn 消费；automation 不碰该 latch。 |
| `clearOfficialConnectorRuntime` / `restoreCommittedOfficialConnectors` / `clearOfficialConnectorRuntimeOnExit`（`:648`、`:857`、`:869`、`:1171`） | 运行代号按用途分开；某用途退出只清它自己的代，automation 退出不得清交互的官方连接器。 |
| `explicitConfigWatch` 与显式配置文件（`:633`、`:876–878`） | 每用途一个 watch 句柄与一个显式配置文件路径（automation 用 `-automation` 后缀）。 |
| `pushCredentialTable` / `attachCredentialPublication`（`:202`、`:1112`、`:1265`） | 多播：凭据表变化推给所有在跑实例；每实例自己的 publication，退出只撤自己的。 |
| `attachPluginMcpProxyPublisher`（`:1150`）、`installConnectorLaunchState`（`:1055`） | 多播 / 每实例安装，退出只撤自己的。 |
| `serviceName`（`:886`） | `opencode server` / `opencode server (automation)`。 |
| `writeScopeRevision`、`plannedConfigFenceRoots`、`forkedSecrets`（`:128`、`:358`、`:630`） | 每实例。 |
| `egressProxySingleton`（`:213`） | 共享一个代理进程；连接按实例身份标记。 |
| `packageManagerUserEnvironments`（`:329`） | 共享只读缓存。 |
| `createUnattendedRuns`（`codepuppy-unattended.ts:5`） | 只绑定 automation 实例。 |

**会话库**：`engineDatabasePath` 加 `purpose` 参数；`interactive` 结果不变。`automation`：解析得 `:memory:` ⇒ 仍为 `:memory:`（另一进程、另一份内存）；开发态默认名 ⇒ `opencode-<channel>-automation.db`；用户导出的 `OPENCODE_DB` 或打包默认路径 ⇒ 同目录同名插入 `.automation`（`x.db` → `x.automation.db`）。`db-safety` 的启动前检查对两个路径都跑。main 的自动化 run record 保存 `{ sessionID, enginePurpose: "automation" }`；交互侧的 resume / wake / ID 重用因此碰不到自动化会话，不改 Session 执行所有权契约。

**查看自动化历史**：新增 main IPC `automation-engine-connection` → `{ serverKey: string; url: string }`，按需启动 automation 实例后返回；`windows.ts` 的 `onBeforeSendHeaders` 把 automation 连接加入 `engineConnectionFor` 的候选（双源补 Authorization，renderer 仍不持口令）；`automation-panel.tsx` 打开自动化会话时用该 `serverKey`，详情、订阅、interrupt、remove 都走它。自动化会话只能沿自动化方式重跑，不能借「查看」换执行环境。

两个进程不共享已装载模块、插件实例、effect runtime、启动文档/凭据槽、连接口令、消息路由、代号、launcher/egress 实例身份及取消链。main 的包快照两边都发；automation 侧准入拒绝全部 `hostCode`，第一方 ext 的 MCP/hook 路径继续消费声明式快照并强制沙盒。

**准确承诺**：产品装载链不会在自动化进程求值第三方 JS，也不调用其 hook/tool。独立进程不是抵御已获同意的恶意代码攻击同用户文件/进程的安全沙盒；这正是风险页要披露的边界。

## 5. 数据、生命周期与失败

### 5.1 托管生命周期

| 动作 | 原子持久化与运行效果 |
| --- | --- |
| 安装 | capture/静态识别 → 风险同意 → main 内 `ignoreScripts` 准备运行树（`state/runtime/<hex>/`，§4.2）→ 验运行树 → 一个 S11 事务写包行 + `components`（含绑定列）+ `grants('host-code')` + enabled → 重启交互引擎。失败不发布半包；不在 main/renderer 求值。 |
| 启用 | 重验准入后提交 enabled → 重启交互引擎。「已启用」以 `setup-complete` 为准，不拿账本 enabled 冒充运行。 |
| 停用/卸载 | 先提交 enabled=false / 删除包行，再以 planned-stop 重启交互引擎；完成后才报告。运行中会话按断线恢复展示，不重放 provider 请求；自动化实例不受影响。卸载不删用户原生目录或包 DATA。 |
| 更新 | 同来源重新 capture → 预览绑定目标 revision → 准备 → 一个事务切 revision 并按 §4.2 处理授权 → 重启交互引擎。新 revision 失败进入隔离，不以旧代谎报成功；不加自动降版。 |
| 原生来源变化/撤信任/新增政策 deny | watcher 触发 main 重算；涉及宿主代码时换代，不以「移除 hooks」宣称代码已停。 |

`packages.db` 是安装、授权、隔离、装载尝试的唯一持久权威，只有 main 打开（S11 R9）；sidecar 的任何崩溃都不会写坏它。并发动作按旧 revision 比较，旧 preview 不能覆盖新状态。

### 5.2 护栏④：main 持久熔断

不依赖插件自己的异常处理。**冻结阈值：一次非计划失败即隔离，无自动到期**；`crash_count` 只是诊断用的累计失败次数，`tripped_at` 是隔离起点，二者都不参与任何到期计算。

**统一失败入口** `onEngineFailed({ purpose, generation, stage, cause })`，`stage ∈ "pre-ready" | "post-ready"`，两处调用：

- `spawnLocalServer` 的就绪前失败/超时分支（首次 boot 与每次 respawn 都经过，含 `server === null` 的代 —— 这正是 `handleSidecarExit` 在 `index.ts:323` 提前返回、今天到不了自愈的那段）；
- `handleSidecarExit` 的就绪后分支。

只有 `purpose = "interactive"` 且该代有 `phase ∈ ('importing','active','healthy')` 的尝试时才进入熔断；否则走既有自愈。`healthy` 只证明启动稳定、用于第 6 项的重开恢复判定，不豁免当前代在 60 秒后发生的退出或卡死。

1. **定责**：失败能唯一归属（`host-code.settle` 带的 `reason`：`load-failed`、`reserved-id`，含第 9 步的重复 id）⇒ 隔离该包，`trip_reason` 直接取 `reason`。进程退出（含 `exit(0)`）、就绪前停滞、心跳丢失不能定责 ⇒ 隔离本代**所有** `phase ∈ ('importing','active','healthy')` 的第三方包。提示「启动失败后已暂时停用」，不指控每个都是坏包。
2. **先提交再重启**：同一事务把尝试标 failed、写 `tripped_at`/`trip_reason`、`crash_count + 1`，然后**至多一次**启动不含这些包的干净交互引擎；既有 respawn 入口消费这个结果，不与熔断器各开恢复循环。持久化失败 ⇒ 只用「全部第三方禁用」的快照启动。干净引擎本身退出／停滞／心跳丢失 ⇒ 停止自动重启，进入既有 Recovery；其仍健康时的单包可定责 load-failed 只隔离该包，不把整个引擎转 Recovery。
3. **心跳**：sidecar 主线程每 5 000 ms 发 `engine.heartbeat`；就绪后 main 30 000 ms 未收到 ⇒ 结束该代，`trip_reason = 'heartbeat-lost'`。就绪前沿用 60 秒启动停滞（P-07），`trip_reason = 'startup-stall'`。连续 60 000 ms 心跳正常 ⇒ 尝试升为 `healthy`。
4. **睡眠不误判**：main 监听 `powerMonitor` 的 `suspend` 暂停心跳与启动停滞计时；`resume` 后给 30 000 ms 宽限再重新计时（就绪前的 60 秒从 resume 起重算）。
5. **计划停止先标记**：所有 main 发起的停止 —— `killSidecar`、`catalog-liveness` 看门狗、凭据变化重启、宿主代码状态变化换代、退出应用 —— 在发送 kill **之前**把该代全部未闭合尝试（`importing` / `active` / `healthy`）标 `planned-stop`；记账成功后该代随后的退出不计失败；记账失败仍须 finally 终止子进程，并保守按非计划退出处理。重复退出消息按 `generation + attemptId` 去重；迟到的检查点不能清除隔离。
6. **应用重开**：启动交互引擎前先把上一次运行遗留的 `importing`/`active` 尝试归为 `incomplete-start` 并隔离；明确排除 `healthy`，整应用被强制终止后重开不误隔离已稳定的插件，堵住 main 与引擎一起崩溃后的重开循环。
7. **恢复**：隔离与授权、enabled 分开；时间流逝、重开、更新、改档位都不清除。恢复只经 `ext-host-code-recover`：`retry` 清该包 `tripped_at` 并允许一次尝试，失败立即重新隔离；`disable` / `uninstall` 沿列表原动作。政策 deny、未信任、缺授权仍须先满足，retry 不越权。

main 活着时能捕获引擎终止/卡死；恶意宿主代码对 OS 的主动破坏不在自动熔断的承诺内。熔断从不重放 prompt 或模型工作。

## 6. 架构落点

| 所有者 | 责任与依赖 |
| --- | --- |
| S11 Kernel / packages.db（I-08） | §4.2 的 IR、DDL、绑定列、`host_code_attempts`、授权重盖章与 `host-code-*` 事务、运行树存储与活引用并集；唯一 IR / 唯一账本。 |
| ui-mac main / shared / renderer | 来源 capture 与 `ignoreScripts` 准备、写通道 fail-closed、风险页 IPC、用途实例与单例归属、心跳/睡眠/就绪前熔断；shared 放 DTO；renderer 只画状态。 |
| `plugin/src/codepuppy-runtime-plugins.ts`（新，Code Puppy 自有，ADR-043 名称谓词） | 进程级端口、准入规则本体、`projectable` 判定、第一方判定、政策资源归一化。 |
| Core 三处 L3 接管（§4.4 表） | 只调用端口；不复制上游加载器、不新增执行循环。 |
| `codepuppy-project-gate.ts`（Code Puppy 自有） | `finish` 只追加对本 Location `projectable` 的托管 copy 条目 `loadTarget`；原生插件默认关闭。 |
| `util/src/codepuppy-bootstrap.ts`、`ui-mac/src/main/sidecar.ts`（Code Puppy 自有） | `purpose` 必填与版本 2；`extPreload` 前绑定端口；解析守卫；心跳。 |
| `ext/src/plugin-fanout.ts`（Code Puppy 自有） | 符号链接拒绝 + 同一准入。 |
| I-71 / I-09 ExecutionLifecycleHost | 第三方声明式 hook/monitor/LSP/本地 MCP/启动器全部走唯一 `spawnSubprocess`，所有档位强制沙盒，不因同包有宿主代码而豁免。 |

**Option B 的 JS/TS 本体（含同进程依赖）是唯一显式 opt-in 的宿主代码例外**，不向 MCP/LSP/命令 hook 扩散；普通 hook 不能包成 JS 壳自动获得例外。宿主 JS 自行调用 `child_process` 无法被普通 wrapper 约束，属已披露风险。GUI/TUI 入口不随 server 插件激活（§4.4 第 6 步）。

依赖方向遵守[模块图](../../architecture/modules.md#依赖方向)；Client 不导入 Core/Server 运行时代码；不增加外部依赖，不改 Protocol/HttpApi，不触发引擎代际切换。`constraints.md`：**K1 不变**（Auto 权威属 I-71，purpose 不是档位），**K2 收敛**（一个准入、一个账本、一个派生器）。按 [ADR-048](../../../.claude/rules/adrs/ADR-048-upstream-updates-never-regress-codepuppy-authority.md)，三处接管与准入端口在实现片登记进权威登记册并带反向臂测试。生产新增模块在其实现片同步更新模块图；本次无生产变更。

## 8. 分工边界与验证判据

以下为同仓实现的责任交汇与验收输入，不是已派发 Task 或 `plan.md`。

| 责任面 | 消费契约 | 集成前依赖 |
| --- | --- | --- |
| S11 账本（lane D） | §4.2 DDL/IR/上报与运行树存储/活引用并集的加法须并入 S11 下一版，**同一份 DDL 与同一套 commit/GC** | S11 设计吸收本增量后再冻结；不先建第二本账再迁移 |
| 来源与准备 | §4.2 准备/完整性/TS 合同 | S11 事务入口；ADR 签署 |
| Core 准入 | §4.4 三处接管 + 端口 + 闸门 + 解析守卫 | ADR 签署；S11 快照形状 |
| main 用途实例/自动化 | §4.5 单例表、库路径、查看路由 | bootstrap v2；I-71 Auto；I-09 派生器 |
| 定制中心 IPC/UX | §4.3 DTO 与写通道表 | 获批 spec.md + 渲染稿 |
| 集成验证 | 真实来源 → 确认 → 导入 → 自动化 → 崩溃 → 重开全链 | 上述交汇完成；oh-my 实际包 revision + integrity |

| 判据 | Red（已知坏必须可失败）→ Green（实际入口证据） |
| --- | --- |
| D1 禁令边界 | 任意安装向磁盘 `plugin/plugins` 新增仍红；获准运行树经闸门文档装载绿；删掉 `module.ts` 准入调用后无授权顶层哨兵执行，使负向断言红；npm（只有 `main`、依赖被提升）、Git/本地 file 入口、同包两条目各自经 shim 装载绿；把 `loadTarget` 换成入口文件（P-11 丢弃）、换成 `runtimeRoot`（P-21 静默丢弃）、换成 `node_modules/<pkg>`（`main`-only 丢弃 / 提升依赖被守卫拒）三种变异都须被测试发现。 |
| D2 生命周期/完整性 | SRI 错、Git commit 换、capture 后本地变化、依赖/入口篡改、运行树含树外符号链接、依赖带 postinstall、`node_modules` 内 `.ts`、旧 preview 覆盖新代均在求值前失败；npm/Git/本地各一包装/停/更/卸绿；停用后旧 timer 不再执行。安装提交后 `state/runtime/<hex>/` 与其 `package_files` 行仍在（把活引用集合改回只含 `content_digest` 的变异须红）；卸载后下一次 (d) 回收它；同内容重装再在 GC 前退出，重启后运行树仍在可用。 |
| D3① 同意 | 未确认/取消/伪造 previewId/另一 sender/换来源/换项目/`update` 时目标 revision 变化/六个写入口直写 enabled/模型工具 install 均不 import；同 `requestId` 重放只提交一次；同来源更新不再弹页，换来源必弹。 |
| D3② 项目信任与原生 | ADR-049 真实样本：未信任哨兵零次；main 状态缺席的首次 load 哨兵零次（P-14 变异须红）；`.codepuppy/plugins` 符号链接指向项目外零次；原生 npm/Git 规格零次 `Npm.add`，`plugin.update` 对它返回清单外错误。项目 A 的托管包在项目 B 的 Location 零次（去掉 `projectable` 作用域判定的变异须红）；`.codepuppy/plugins/*.js` 的 link 行不出现在 `finish` 文档里，只经扇出在 `projectPluginContext` 中装载；原生单文件 `.opencode/plugin/x.js` 与指向项目外的符号链接目标都按授权装载，后者 import 逃出链接真实位置的根即 `load-failed`；原生插件改文件后 `begin` 记下新的观察摘要且不报 `integrity-mismatch`。 |
| D3③ 顶层隔离 | 同项目先交互加载，再定时/立即运行/解析临时会话/子会话/恢复：自动化 PID ≠ 交互 PID，顶层/hook/tool 哨兵零次；`ext.loadProjectPlugins` 同测；交互实例崩溃不回落；automation 退出后交互的官方连接器与凭据发布仍在；打开自动化历史走 automation 连接且交互 resume 不可执行该 ID。 |
| D3④ 政策 | 对原 npm 名、`@scope/name@range`、`npm:` 别名、Git 规格、原生路径、`loadTarget` raw 与 realpath 各设 deny，各入口含 recover 均零求值；删去原名检查以固定路径洗来源的变异须红。 |
| D3④ 保留 id | 第三方 `id: "codepuppy.ext"` / `"opencode.config.policy"` 被拒并隔离（`trip_reason = 'reserved-id'` 来自 `reason` 字段，改 `detail` 文本不影响结果），第一方 generation 仍在；两个第三方包同一非保留 id ⇒ 后者 `settle(load-failed)` 并隔离、尝试不停在 `importing`（删掉第 9 步的变异须红）。 |
| D3④ 熔断 | 真实子进程：import throw、setup throw、`exit(0)`、非零退出、就绪前退出（首 boot 与 respawn 各一）、事件循环卡死、遗留尝试、重复/迟到消息 ⇒ 首次失败即持久隔离，重开仍隔离，只起一次干净引擎；干净引擎再失败停止恢复；`killSidecar`/看门狗/凭据重启不误计；模拟 `suspend` 120 秒后 `resume` 不误隔离；retry 只给一次尝试。 |
| D4 边界 | 同包 JS 在交互按授权运行，其声明式 MCP/hook/LSP/monitor 仍走沙盒派生器；带 `./gui-experimental` 的第三方包 `plugin.gui` 返回不存在；实际发行的 oh-my 固定包在 V2 引擎 setup + 一个真实 hook/tool 成功，未支持 ABI 明确报错。 |

纯算法放最低层；Module/IPC/双进程属于 integration，使用现有模块测试入口和真实子进程；自动化调度/打包沙盒/发行包验收属于 scenario 或一次性证据，不扩大为每 PR 全量门。fixture 取 `engine-plugin-policy.engine.cases.ts`、真实 capture、实际发行包并记版本/来源；不手造 npm tarball 冒充真格式。

## 9. 回滚

本设计提交无数据变更。实现依附 S11 的首版 DDL（`user_version = 1`，未发布），无旧记录迁移、无双读、无自动降版。用户停用/卸载与崩溃恢复按 §5 执行。

## 10. 裁决与审查结论

| 裁决 | 依据 |
| --- | --- |
| Option B 四护栏，其他扩展继续强制沙盒 | I-06 U-03、I-09、I-71；不重开 A/B。 |
| 唯一注入 = 闸门 `finish` 文档 + 每次状态变化换代 | P-03、P-04、P-11；`options.content` 定型、宿主插件值绕过准入，二者都否决。 |
| 一个 IR + 一份 DDL（S11 加法）；授权按 S11 `manifest_digest` 绑定，同来源更新重盖章 | P-20；每版本重确认是 spec 外的新用户步骤。 |
| 自动化独立进程 + 独立库 + 单例逐项归属 | P-05、P-17、P-18。 |
| 一次失败即隔离、无到期、至多一次干净重启；心跳 5 s / 30 s、睡眠宽限 30 s、检查点超时 10 s | 工程裁定（非 owner 原话）；数值供复审挑战。 |
| 只收预编译 JS 与包内可擦除 TS；`ignoreScripts: true`；不引入打包器 | P-16、P-19；不增加外部依赖。 |
| 托管条目 = 独立只读运行树 + 每条目一个再导出 shim；解析守卫的根是运行树根，不是 `loadTarget` | P-21、P-22；shim 复用引擎自己的 `Host.resolve`，不另写入口解析。 |
| 只投影 copy 条目；原生 link 条目留在引擎原发现路径，`runtime_digest` 为 NULL、每次记观察摘要 | P-24；ADR-049 实时编辑语义。 |
| 原生 `.opencode/plugin(s)` 的符号链接不拒绝，守卫根绑到其真实位置 | P-24：上游发现跟随链接，拒绝是上游没有的新限制（CLAUDE.md 原则 1）；`.codepuppy/plugins` 的拒绝是第 1 轮已定，不重开。 |

**第 1 轮审查处置**（Gemini 4 Neon，对象 `425886f397` v1，结论 REVISE）：

| 编号 | 处置 | 落点与验证 |
| --- | --- | --- |
| B1 注入通道与接管面 | 采纳 | §4.4 唯一注入、三处 L3 接管 + 守卫 exclude、`directory` 显式传入、`loadTarget` 为目录、剥 gui/tui、失败一律 `blocked`、`plugin.ts` 不恢复旧代、换代；ADR 草案「新增窄接管」同步。 |
| B2 与 S11 统一 | 采纳（调整） | §4.2：删除影子类型；IR 只加 `integrity`；`sourceKey`/`runtimeDigest`/`policyResources`（+`loadTarget`）是 main 派生绑定，落 S11 `components` 列并随快照条目下发 —— 放进 IR 会让重建改变 `manifest_digest`、让包作者预填政策资源。授权语义单一；`package.crash` 由检查点取代。S11 须逐字并入（§8）。 |
| B3 求值前绕过 | 采纳 | (a) 运行树无符号链接、fanout `lstat`/`realpath`、解析守卫；(b) 原生 npm/Git 规格 `managed-install-required`，到不了 `Npm.add`/`check`/`update`（P-19）；(c) admit/begin 超时或错误 fail-closed，`nativeView` 插件默认关闭；(d) bootstrap `purpose` + 进程级槽在 `extPreload` 前绑定。 |
| B4 双进程隔离 | 采纳 | §4.5 单例表、库路径规则与 db-safety、查看自动化历史的双源鉴权与按需启动。 |
| B5 熔断窗口 | 采纳 | §5.2 就绪前入口、心跳协议、`powerMonitor` 宽限、计划停止先标记、`host_code_attempts.directory`、sidecar 不开库。 |
| M1 README | 采纳 | 还原无关索引再生成，只留两行新条目；`old-name-scan.test.ts` 通过。 |
| M2 保留 id | 采纳 | §4.4 第 7 步。 |
| M3 准备沙盒与 TS | 采纳 | §4.2 `ignoreScripts: true`、main 侧围栏、TS 合同。 |
| M4 spec/UX 与写通道 | 采纳 | §1 冻结前置、§4.3 提议文案、`HostCodeRef` 加 catalog/native、写通道表、`revision-changed`。 |
| m1 政策归一化 | 采纳 | §4.4 第 3 步。 |
| m2 幂等与 preview 释放 | 采纳 | §4.3 `requestId`、一窗一份 preview。 |
| m3 隔离字段 | 采纳 | 用 S11 `crash_count`（仅诊断）+ `tripped_at` + `trip_reason`，不参与到期。 |
| ARCH-NOTE 动态 provider 包 | 记录 | `core/src/plugin/provider/dynamic.ts` 的 `providers.*.package` 是另一条第三方 npm 求值路径，不在本稿范围；作为审计项单独评估是否在自动化进程禁用。 |

**第 2 轮审查处置**（Gemini 4 Neon 聚焦复审，对象 `6e6dbc7d37` v2；确认 B3–B5、M1–M4、m1–m3 已关闭，新发现 2 Blocker / 1 Major / 3 Minor）：

| 编号 | 处置 | 落点与验证 |
| --- | --- | --- |
| B1 `loadTarget` 解析不出入口 | 采纳 | §4.2 分开 `runtimeRoot` 与每条目 `loadTarget`：prepare 在运行树里为每条目生成 `.entries/<entryKey>/server.mjs`（相对说明符再导出 `Host.resolve` 带 `name` 解析出的入口或 file 入口），引擎侧无 `package.json` 解析 `server.mjs`，通过 `source.ts:174–176`；§4.4 守卫根 = `runtimeRoot`，提升依赖在根内。P-21；D1 三种变异。 |
| B2 运行树与 S11 存储/GC | 采纳 | §4.2「运行树存储与回收」：`state/runtime/<hex>/` 独立只读树、节点进同一 `package_files`；S11 commit 第 4 步与 (d) 的活引用集合 = `packages.content_digest ∪ components.runtime_digest`；`runtimeRoot`/`loadTarget` 派生、删去 `load_target` 列。P-22；D2。 |
| M1 link 与项目作用域泄漏 | 采纳 | §4.2 绑定改为 `materialization` 判别联合，link 行 `runtime_digest` 可为 NULL、`begin` 记观察摘要并核对 realpath/信任/授权/未隔离；§4.4 `projectable` 只投影 copy 且作用域匹配当前已信任 Location，`finish` 与 `admit` 共用；第 5 步原生单文件目标不替换；ADR 草案「新增窄接管」同步。D3②。 |
| m1 `settle` 的类型化原因 | 采纳 | §4.2 `HostCodeOutcome` 在 `load-failed` 时必带 `reason: "load-failed" \| "reserved-id"`，main 直接写 `trip_reason`，`detail` 只作诊断。D3④。 |
| m2 重复非保留 id | 采纳 | §4.4 第 9 步：`supervisor.ts` 接管块对去重丢弃的宿主代码 generation `settle(load-failed)`（P-23）；L3 表与 ADR 草案该行同步。D3④。 |
| m3 原生符号链接 | 采纳（选守卫根方案） | §4.4 解析守卫：每个获准目标一个根，原生目标落在配置目录外时根绑到其真实位置；不拒绝链接（理由见上方裁决表）。D3②。 |

**仍属推断、未实测的断言**：① `module.registerHooks` 的 resolve 守卫在打包后的 Electron Node 24 utilityProcess 中对托管与原生根都生效；② Node 24 在 Electron 内对包内可擦除 TS 的剥离行为与 `source.node.ts` 现有路径一致；③ `util/src/npm.ts` 的 reify 与 `plugin/src/host.ts` 的 `Host.resolve`（依赖 `module.registerHooks` 做同步解析）可在 Electron main 进程直接调用（当前只在引擎侧使用）；④ 心跳/宽限数值在真实 macOS 合盖场景下不误判；⑤ oh-my 实际发行包具备 V2 入口。实现片须分别给出实测证据，任一不成立返回 `BLOCKED: design — §4.2/§4.4/§5.2`。

**交接（送审稿 v3）**：依据 §1 的 intent SHA、代码 SHA、S11 SHA；已定勿重开 §4.2–4.5 与 §5；v3 只改上表六项及其直接后果，复审范围可限于这些段落。下一步为编排器安排复审、owner 签署 ADR 草案 v3、S11 并入 §4.2 增量（含运行树存储与活引用并集）、spec/UX 补齐用户可见部分。签署前现行 ADR-040 继续有效，`status: draft` 的设计不能放行 loader 修改。

**v4 编排器裁决（2026-12-01）**：现场非计划故障与计划停止覆盖 `importing/active/healthy`；重开 `incomplete-start` 严格只覆盖 `importing/active`。依据本次编排器原文：「healthy ... proves boot stability for relaunch recovery ... NOT immunity from post-60s crashes or hangs.」保持 60 秒晋级及 AC-04 的一次非计划失败即隔离。

**v5 编排器澄清（2026-12-01）**：仅可执行 TypeScript/JSX 参与 ABI 扫描，排除声明文件；tsconfig paths 只检查包自身配置。声明文件仍计入完整性摘要，脚本禁令、可执行 TS 拒绝与链接逃逸检查保持不变。

**v6 编排器澄清（2026-12-01）**：依赖的休眠 TS/JSX 源码不作全树 ABI 拒绝；只对已解析的插件入口保留依赖内可执行 TS/JSX 拒绝。包自身检查与全树完整性保持不变，真实依赖 TS 导入交 Node 24 与既有加载失败熔断处理。
