---
id: DESIGN-plugin-package-v2-and-config-4layer
title: 单一插件包格式、单一包账本与桌面四层数据布局 技术设计
summary: 桌面 userData 收成四层(settings.json / config.jsonc / credentials/ / state+cache),凭据只进 credentials/ 且不再有明文登录令牌;21 套扩展存储收成主进程独占的一份 SQLite WAL 账本 state/packages.db 加按内容寻址的只读包目录,安装 / 更新 / 启停 / 卸载各是一次真事务;插件包格式收成 @codepuppy/kernel 的 PluginPackageV2 一份加五个纯适配器;alpha-web 只发一份按现有签名链签的 PluginPackageV2 目录,经 vendored 内核校验,不再钉 alpha-code 主进程源码
kind: tech-design
status: draft
spec: ""                 # 内部工作,无 spec。来源:impharaon/alpha-work INT-mcp-and-plugin-platform I-08、I-10 与 INT-unified-config I-05(owner 2026-11-30 U-02)
spec_version: ""
review:
  rounds: 0
  reviewed_sha: ""
  verdict: ""
owners: [owner]
last_reviewed: 2026-11-30
---

# DESIGN-plugin-package-v2-and-config-4layer｜单一插件包格式、单一包账本与桌面四层数据布局 技术设计

只写决定。文件清单、提交顺序与测试由各实现 lane 的 plan.md 写。§3、§7 已退役,编号不复用。

## 1. 基线

- Spec:无。三项都是内部架构工作(用户可见行为只有 §4.7 的一处,见 R8),按派发书不建 spec;授权来源
  [INT-mcp-and-plugin-platform @9fdabe4](https://github.com/impharaon/alpha-work/blob/9fdabe47be64653985081d9946738babeac25492/docs/intents/INT-mcp-and-plugin-platform.md)
  I-08、I-10 与 [INT-unified-config @9fdabe4](https://github.com/impharaon/alpha-work/blob/9fdabe47be64653985081d9946738babeac25492/docs/intents/INT-unified-config.md)
  I-05(owner 2026-11-30 U-02「批准」;I-05 原文「仅确认意图方向,待后续立规格/工单」)。规模 L。
- 覆盖:I-05 四层布局、原子写 + `0600`、凭据与普通配置物理隔离、不再明文落 `refreshToken`;I-08 单一 IR、五个薄适配器、单一账本取代
  21 套存储与 `ext-transaction.ts` / `tx.lock` / CAS GC、卸载走事务;I-10 alpha-web 目录契约四合一、消费同一校验器、废除 8 读方钉死。
- 不覆盖(相邻、各自另有设计):I-09 主进程直推 `ExtensionRuntimeSnapshot` 与统一沙盒派生器;I-06 OpenCode JS/TS 运行时插件的装载与四道护栏
  的执行(本设计只给它们在 IR 与账本里的表示,§4.2 / §4.3);I-05(MCP 平台意图)三生态转换规则本身;INT-unified-config I-02 端点注册表。
- 背景:审计 [Scope 16 §3](https://github.com/impharaon/alpha-work/blob/7ecd2f3af66eb188620352328d0967dba66b1eb3/governance/audits/2026-11-30-full-portfolio/scope-16-mcp-plugin-ecosystem-audit.md)、
  [Scope 13 H-7/H-8/H-9/M-3](https://github.com/impharaon/alpha-work/blob/7ecd2f3af66eb188620352328d0967dba66b1eb3/governance/audits/2026-11-30-full-portfolio/scope-13-unified-configuration.md);
  ADR-019、ADR-028、ADR-040、ADR-044、ADR-048;已批设计 DESIGN-stored-credentials-fence、DESIGN-engine-config-fence、
  DESIGN-upgrade-extension-manifest、DESIGN-upgrade-bootstrap-config(本设计与它们的交界与改动逐条在 §10)。

## 2. 地面真相

源码基线 `alpha` @ `a628288895`;alpha-web @ `29b2937`(只读)。

- **P-01 userData 已按渠道隔离。** `index.ts:506-507` 以 `APP_NAMES[CHANNEL]` 设应用名,三渠道为 `Code Puppy Dev` / `Code Puppy Beta` /
  `Code Puppy`(`brand-guard.test.ts:31` 钉住);Electron 的 `<userData>` = `<appData>/<应用名>`,因此三环境的 `<userData>` 互为兄弟、天然隔离。
  单实例锁在 `index.ts:597`。
- **P-02 今天有两套根。** ① `<userData>`:名字唯一来源 `user-data-layout.ts:4-27`(23 项)+ electron-store 文件 `opencode.settings` /
  `opencode.updater` / `default.dat`(`store-keys.ts`)+ 前端通用 store(`opencode.global.dat`、`opencode.workspace.*.dat`、`opencode.draft.*.dat`,
  经 `store.ts:12-23` 的 `getStore(name)`,`cwd = userData`)+ `remote-catalog.json`(`remote-catalog.ts:150`)+ 目录通道状态文件
  (`catalog-channels.ts:731` `writeState(userDataPath)`)。② `<appData>/codepuppy-state`(`codepuppy-environment.ts:72-77`):`env/{prod,beta,dev}/`
  (`codepuppy.jsonc`、`installs.json`、`skills-enabled.json`、`ext-store/<key>/{current.json,grants.json,plugin-settings.json}`、`ext-tx/{journal,tx.lock}`、
  `governance.json`)+ 兄弟 `cas/v1/`、`mcp-servers/<env>.json`、`custom-providers/<env>.json`、`project-trust/<env>.json`、`connector-secrets/`。
  第二套根存在的理由之一是「引擎写不到」(`custom-provider-truth.ts:6`),因为 `<userData>` 属围栏可写集 W3(DESIGN-stored-credentials-fence P-06),
  靠两张拒绝清单开洞:CF(`process-fence-profile.ts:124` `configFenceLocations`,拒写)与 C1(`codepuppy-secret-files.ts:216` `credentialStores`,拒读写)。
- **P-03 凭据明文面。** `codepuppy-auth.ts:205-210`:safeStorage 不可用时以 `{ v:1, plain }` 明文写登录凭据(含 30 天 `refreshToken`),且用裸
  `writeFileSync`。`shell-env-cache.ts:88` 以裸 `writeFileSync`、默认 umask 写整份 shell 环境。审计 H-9 另列 7 处裸写(`codepuppy-byok-keys.ts:69`、
  `codepuppy-endpoints.ts:124`、`remote-catalog.ts:391`、`codepuppy-migrate.ts:146`、`engine-explicit-config.ts:108,357`、`catalog-channels.ts:733`;审计引用,未逐行复测)。
- **P-04 原子写原语已存在。** `ext-atomic-fs.ts:93` `writeFileAtomicSync(file, data, { mode })`:同目录 tmp → fsync → rename → fsync 父目录,
  `mode` 施加在 tmp 创建时,rename 保留权限位。
- **P-05 卸载走不了事务的根因是两把非重入锁。** `ext-package-uninstall.ts:29-36`:事务引擎持 bundle 锁(`ext-bundle-lock.ts:59-60`,`ext-tx/tx.lock`)
  跑 `removeArtifacts`,agent 与 MCP 的配置删除内部再取 `withConfigWriteLock` ⇒「config busy」;于是卸载绕开 journal,先删盘再去账。
  两把锁都源于「安装器往 JSONC 配置里写条目」。
- **P-06 引擎看到已装扩展的唯一通道是主进程合成的显式文件。** `engine-explicit-config.ts:1-25`:OpenCode 2 只有一个显式槽,主进程把用户
  `codepuppy.jsonc` 与出厂层合成一份写进 `<userData>/codepuppy-engine-config/`(CF 拒写),引擎自己的显式文件监听(`packages/core/src/config/watch.ts`)
  重载;技能允许集变化靠 `engine-explicit-config.ts:201` 的 100ms `fs.watchFile` 轮询。安装器把装上的 agent / command / mcp 条目直接写进用户
  `codepuppy.jsonc`(如 `ext-package-tx-builders.ts:114-127`、`ext-install-planner.ts:1341`)。
- **P-07 主进程能直接用 SQLite,无新依赖。** 引擎在同一个 Electron 42(Node 24)运行时里用 `node:sqlite`:`packages/core/src/database/sqlite.node.ts:1`
  → `@effect/sql-sqlite-node@4.1.0`(`dist/SqliteClient.js:34` `import { DatabaseSync } from "node:sqlite"`)。`node:sqlite` 是 Node 内置,
  macOS / Windows 同一份(区别于 DB 安全带依赖的 `/usr/bin/sqlite3` CLI,`db-safety-boot.ts:21-22`)。
- **P-08 WAL 读者需要写 `-shm`。** SQLite WAL 模式下读连接要能写 `-shm` 共享内存文件;围栏内进程对 `state/` 拒写(本设计 §4.6)时,sidecar
  无法以 WAL 方式打开同一个库。这是 §4.5「sidecar 永不打开 packages.db」的直接原因(SQLite 文档 `wal.html` §「Read-Only Databases」;推断,未在围栏内实测)。
- **P-09 签名链已是 TUF 简化版。** alpha-web `contracts/catalog-channels/CONTRACT.md`:trust / snapshot / channel 指针 / advisories 四类文档,
  ed25519 签精确字节,`sequence` 防回滚、`expires` 防冻结,R1–R14 拒绝矩阵两端执行,snapshot 钉集合一致性(§1、§4、§5)。§7 写有兼容红线
  「`GET /catalog/v1/catalog.json` + 现行验签不变」。
- **P-10 8 读方钉死仪式的来源。** alpha-web `contracts/extension-package/CONTRACT.md` §Host contract pin:编译器、生成物与每次构建钉
  alpha-code 的 `packages/ui-mac/src/shared/host-extension-package-contract` 聚合 SHA-256 与 producer commit,需要两个 alpha-code checkout
  验字节;`scripts/lib/host-asset-parsers.mjs` 引用 alpha-code 主进程模块(审计 §3.1:`agent-md-entry.ts` / `ext-skill-generations.ts`)。
  依赖方向是「alpha-code 宿主文法 → alpha-web 编译 → alpha-code 再 vendor 回去」的环。
- **P-11 `@codepuppy/kernel` 不存在。** `ls packages` 无此包;`git ls-tree origin/dev packages/` 无 `kernel`。north-star 守卫的自有包清单在
  `scripts/north-star-guard.sh:105` `CODEPUPPY_OWNED_PACKAGES`(ADR-044:声明的包若在上游镜像存在则守卫自红)。
- **P-12 已批「登记集合」尚未实现。** DESIGN-upgrade-extension-manifest §4.1 的 `CodePuppyExtensionSet` 落点 `packages/ext/src/codepuppy-extensions/`
  不存在。本设计因此不依赖它(§4.5)。

## 4. 接口契约

### 4.1 `<userData>` 四层布局与旧文件去向

`<userData>` 即每渠道一份的 Electron userData(P-01)。`<appData>/codepuppy-state` 整棵退役,内容并入下表(R2)。

```
<userData>/
  settings.json          L1 用户偏好与应用级设置   UserSettingsV1(§4.4)      主进程写;CF 拒写
  config.jsonc           L2 能力配置(用户手写)    CodePuppyConfigV2(§4.4)   用户 / 主进程写;CF 拒写
  credentials/           L3 凭据(0700,文件 0600)  §4.7                       仅主进程;C1 拒读拒写
  state/                 L4 应用自写状态(不手改;丢了等于丢「装过的东西 / 界面记忆」,不丢配置与凭据)   CF 拒写
    packages.db(-wal,-shm)  单一包账本(§4.3)
    packages/<digest>/      按内容寻址、只读的已装包目录
    staging/<txId>/         事务暂存(§5)
    engine/                 主进程合成给引擎的文件(显式配置、模型底表、behavior / identity 提示)
    runtimes/<name>/        随需下载的运行环境(pinned files、连接器启动器与运行时、首方缓存、文档运行时)
    ui/<storeName>          前端通用 store(IPC 名不变)
    app.json                AppStateV1:一次性标记与待取回的云任务(§4.4)
    backups/                DB 安全带备份
  cache/                 L4 缓存:任何时刻可删,下次自动重建   CF 拒写
    catalog/  models/  endpoints-discovered.json  shell-env.json
```

旧 → 新(「删」= 新版本首次启动由 §5 的一次性清理删除;**不迁移、不回读**,R1):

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
| `remote-catalog.json`、目录通道缓存 | `cache/catalog/`(载荷字节);序号与 LKG 摘要进 `packages.db` `channel_state`;旧文件删 |
| `codepuppy-shell-env.json` | `cache/shell-env.json`(0600);旧文件删 |
| `codepuppy-engine-config/`、`codepuppy-behavior.md`、`codepuppy-identity.md` | `state/engine/`;旧位置删 |
| `pinned-files/`、`connector-launchers/`、`connector-runtime/`、`first-party-cache/`、`document-runtime/` | `state/runtimes/<同名>`;旧位置删 |
| `codepuppy-db-backups/` | `state/backups/`;旧位置删 |
| `codepuppy-surfaces.json` | `settings.json` `.surfaces`;旧文件删 |
| `codepuppy-auth.json`、`codepuppy-pkce.json`、`codepuppy-byok-keys.json` | `credentials/auth.json`、`credentials/pkce.json`、`credentials/byok-keys.json`;旧文件删 |
| `codepuppy-secrets/`、`codepuppy-mcp-secrets/`、`codepuppy.env` | `credentials/secrets/`、`credentials/mcp/`、`credentials/codepuppy.env`;旧位置删 |
| `codepuppy-connections/records.json` | `packages.db` `connections`;旧位置删 |
| `codepuppy-state/env/<env>/codepuppy.jsonc` 中用户手写部分 | `config.jsonc`;安装器写进去的 agent / command / mcp 条目不再存在于任何配置文件(§4.5);旧根删 |
| `codepuppy-state/env/<env>/{installs.json, skills-enabled.json, ext-store/, ext-tx/, governance.json}`、`codepuppy-state/{cas/, mcp-servers/, project-trust/}` | `packages.db` + `state/packages/`;CAS GC 调度与 worker 退役;旧根删 |
| `codepuppy-state/custom-providers/<env>.json` | `config.jsonc` `provider`(非密钥字段;密钥在 `credentials/byok-keys.json`);旧根删 |
| `codepuppy-state/connector-secrets/` | `credentials/connectors/`;旧根删 |
| `<project>/.codepuppy/installs.json` | `packages.db`(项目作用域行,§4.3);旧文件删(该项目首次被打开时) |
| `<project>/.codepuppy/codepuppy.jsonc` | 不动(用户 / 仓库所有);安装器只在其中维护本账本投影出的条目(§4.5) |
| 引擎数据目录(会话库、`auth.json` 处置等) | 不动(OpenCode 权威,ADR-047 第 2 层) |
| `Crashpad/` | 不动(Electron 所有;C1 照旧拒读写) |

路径的唯一来源:`user-data-layout.ts` 改为导出四层路径函数(`layoutPaths(userDataPath): LayoutPaths`,字段与上树一一对应),
仍保持零依赖(其 AC8 不变)。任何模块不得自行拼上述路径。

### 4.2 `PluginPackageV2`(`@codepuppy/kernel`,新包 `packages/codepuppy-kernel/`)

内核是纯 TS:零运行时依赖,不 import `node:*`、Electron、`@opencode/*`;ui-mac、ext、alpha-web 三方共用同一份字节。

```ts
export const KERNEL_REVISION = 1            // 每次给 PluginPackageV2 / 目录加字段或枚举值 +1;只增不减

export type Sha256 = `sha256:${string}`     // 小写 64 hex
export type PackageId = string              // `<PackageSource.kind>:<名>`;名同组件名规则(下),catalog / marketplace 允许以 "/" 分段

export type PackageSource =
  | { kind: "catalog"; channel: "stable" | "preview" | "dev"; catalogSequence: number }
  | { kind: "git"; url: string; ref: string; commit: string; subdir?: string }
  | { kind: "local-folder"; path: string }
  | { kind: "npm" | "pip"; name: string; version: string }
  | { kind: "marketplace"; ecosystem: "claude-code" | "codex" | "opencode"; marketplace: string; entry: string }
  | { kind: "manual" }                                   // 用户在定制中心手填的单个 MCP 服务器
  | { kind: "bundled"; resource: string }                // 随 app 的 appResources 相对路径

export type PackageFile = { path: string; sha256: Sha256; size: number; executable: boolean }   // path:相对、正斜杠、无 ".."

export type McpServerSpec =
  | { transport: "stdio"; command: string; args: string[]; env: Record<string, string>; cwd?: string }
  | { transport: "http" | "sse"; url: string; headers: Record<string, string> }
// env / headers 里的值是字面量或 `{secret:<VAR>}`(安装时填,§4.7),永不内联密钥

export type Component =
  | { kind: "skill"; name: string; dir: string }
  | { kind: "agent"; name: string; file: string }
  | { kind: "command"; name: string; file: string }
  | { kind: "mcp"; name: string; server: McpServerSpec }
  | { kind: "hook"; name: string; event: string; handler: { type: "command"; command: string } | { type: "http"; url: string } | { type: "agent"; agent: string } }
  | { kind: "lsp"; name: string; command: string; args: string[]; extensions: string[] }
  | { kind: "monitor"; name: string; command: string; args: string[] }
  | { kind: "opencode-plugin"; name: string; entry: string }   // 宿主内运行的 JS/TS(I-06 选 B),见 risk.hostCode
// name:沿用 shared/extension-name.ts:1 的 isExtensionName(/^[a-zA-Z0-9][a-zA-Z0-9._-]{0,63}$/);dir/file/entry 必须是 files[] 里的路径或其前缀目录

export type UserConfigField = {
  key: string; label: string; secret: boolean; required: boolean
  default?: string | number | boolean; type: "string" | "number" | "boolean"
}

export type PluginPackageV2 = {
  schema: "codepuppy.plugin-package.v2"
  id: PackageId
  version: string                       // semver;local-folder 为 "0.0.0+<content digest 前 12 位>"
  displayName: string                   // 作者声明,只管显示(ADR 级既有裁决:不从它读来源)
  description?: string
  source: PackageSource
  ownership: { authored: string; curated: boolean; distributed: "codepuppy" | "third-party"; supportTier: "first-party" | "curated" | "community" }
  requires: { kernelRevision: number; platforms?: ("darwin" | "win32")[] }
  components: Component[]               // 1..32(沿用现行信封 schema 的上限,codepuppy-package-envelope-v1.schema.json:68-70)
  files: PackageFile[]                  // 包目录的完整文件表;contentDigest 由它算(下)
  userConfig: UserConfigField[]         // Secrets 与 userConfig 合一(I-07)
  risk: { hostCode: boolean }           // 有 opencode-plugin 组件 ⇔ true,解码时强制一致
}

export type KernelError = { code: KernelErrorCode; path: string; detail: string }
export type KernelErrorCode =
  | "schema" | "unknown-field" | "bad-id" | "bad-name" | "duplicate-component" | "path-escape"
  | "missing-file" | "risk-mismatch" | "kernel-too-old" | "too-many-components"
export function decodePluginPackageV2(input: unknown): { ok: true; value: PluginPackageV2 } | { ok: false; errors: KernelError[] }
export function canonicalJson(value: unknown): string        // 键排序、无空白;manifestDigest = sha256(canonicalJson(pkg))
export function contentDigest(files: readonly PackageFile[]): Sha256   // sha256(canonicalJson(files 按 path 排序))
```

- 解码严格:未知键 ⇒ `unknown-field`(ADR-028 §3 照旧);`requires.kernelRevision > KERNEL_REVISION` ⇒ `kernel-too-old`,不再往下解。
- `hook` 的 `event` 是来源生态的事件名原文,本内核不解释(事件映射归 I-05 / I-09);`handler.type` 三选一覆盖 I-05 的 `http` / `agent` 钩子。
- I-06 四道护栏在 IR 里只有 `risk.hostCode`;护栏的状态在账本(§4.3 `grants` 的 `host-code` 授权、`components.tripped_at`),执行归 I-06 / I-09。

**五个适配器**(同包,纯函数,输入是已读入内存的规范化文件表,不碰盘、不联网 —— ADR-040 方案 B 的纯度要求):

```ts
export type SourceTree = { files: ReadonlyMap<string, Uint8Array>; executable: ReadonlySet<string> }
export type AdapterResult = { ok: true; value: PluginPackageV2; report: CompatibilityNote[] } | { ok: false; errors: KernelError[] }
export type CompatibilityNote = { component?: string; level: "info" | "dropped"; message: string }   // 映射不到的一律 "dropped",不静默丢
export type AdapterInput = { tree: SourceTree; source: PackageSource; id: PackageId }

export const adapters: {
  "claude-code": (i: AdapterInput) => AdapterResult    // .claude-plugin/plugin.json、.mcp.json、hooks/hooks.json、skills/、agents/、commands/
  "codex": (i: AdapterInput) => AdapterResult          // .codex-plugin/plugin.json、.agents/skills/
  "opencode": (i: AdapterInput) => AdapterResult       // opencode.json(c) 的 agent/command/mcp(含 2.x mcp.servers)、plugins/*.{js,ts}
  "mcp-server": (i: AdapterInput & { name: string; server: McpServerSpec }) => AdapterResult   // manual 与单 server .mcp.json
  "bundled": (i: AdapterInput) => AdapterResult        // 读 appResources 下 codepuppy-package.json(声明式,取代 Office/Video/Official 重锚定胶水)
}
export function detectFormat(tree: SourceTree): keyof typeof adapters | undefined
```

`bundled` 的声明文件 `codepuppy-package.json` 就是一份 `PluginPackageV2` 的 JSON,路径在 `files[]` 中写相对路径;主进程运行期把它们
解析到 `realpath(resourcesRoot())/<resource>/`,不再在启动时改写任何已存配置(取代 `codepuppy-office-instance.ts` 等的重锚定)。

### 4.3 `state/packages.db`(主进程独占)

打开方式:`node:sqlite` `DatabaseSync`(P-07),主进程启动时打开一次,整个进程生命周期复用;`PRAGMA journal_mode=WAL; synchronous=FULL;
foreign_keys=ON; busy_timeout=5000;` 文件模式 `0600`。版本 = `PRAGMA user_version`;不等于本二进制认识的版本 ⇒ 拒绝打开、loud(不降级、不重建)。

```sql
-- user_version = 1
CREATE TABLE packages (
  pkg            INTEGER PRIMARY KEY,                        -- 行身份,只在库内使用
  package_id     TEXT NOT NULL,
  scope          TEXT NOT NULL CHECK (scope IN ('global','project')),
  scope_key      TEXT NOT NULL,                              -- global:'';project:sha256(realpath(project))
  project_path   TEXT,                                       -- project 时必填:安装时的 realpath(显示 + 移动后 fail-closed)
  manifest_json  TEXT NOT NULL,                              -- canonicalJson(PluginPackageV2)
  manifest_digest TEXT NOT NULL,
  content_digest TEXT NOT NULL,                              -- = state/packages/<content_digest 的 hex>/
  generation     INTEGER NOT NULL CHECK (generation >= 1),
  previous_digest TEXT,                                      -- 上一代 manifest_digest
  desired_state  TEXT NOT NULL CHECK (desired_state IN ('enabled','disabled')),
  installed_at   TEXT NOT NULL, updated_at TEXT NOT NULL,    -- ISO-8601 UTC
  UNIQUE (package_id, scope, scope_key),
  CHECK ((scope = 'global' AND scope_key = '' AND project_path IS NULL) OR (scope = 'project' AND scope_key <> '' AND project_path IS NOT NULL))
);
CREATE TABLE package_files (                                 -- 「package_assets」:内容目录的文件表,供落盘校验与 GC
  content_digest TEXT NOT NULL, path TEXT NOT NULL, sha256 TEXT NOT NULL, size INTEGER NOT NULL, executable INTEGER NOT NULL,
  PRIMARY KEY (content_digest, path)
);
CREATE TABLE components (                                    -- 组件归属 = owner 集合(沿用 V3 claims 语义,每行一个 owner)
  pkg        INTEGER NOT NULL REFERENCES packages(pkg) ON DELETE CASCADE,
  scope      TEXT NOT NULL, scope_key TEXT NOT NULL,
  kind       TEXT NOT NULL CHECK (kind IN ('skill','agent','command','mcp','hook','lsp','monitor','opencode-plugin')),
  name       TEXT NOT NULL,
  component_digest TEXT NOT NULL,                            -- sha256(canonicalJson(component + 其文件表))
  enabled    INTEGER NOT NULL DEFAULT 1,                     -- 取代 skills-enabled.json 与逐组件停用
  crash_count INTEGER NOT NULL DEFAULT 0, tripped_at TEXT,   -- I-06 护栏④ 熔断状态
  PRIMARY KEY (scope, scope_key, kind, name, pkg)
);
CREATE TABLE package_options (                               -- 取代 ext-store/*/plugin-settings.json 的非密钥值
  pkg INTEGER NOT NULL REFERENCES packages(pkg) ON DELETE CASCADE, key TEXT NOT NULL, value_json TEXT NOT NULL,
  PRIMARY KEY (pkg, key)
);
CREATE TABLE package_secrets (                               -- 只存名字与引用,永不存值
  pkg INTEGER NOT NULL REFERENCES packages(pkg) ON DELETE CASCADE, key TEXT NOT NULL,
  credential_path TEXT NOT NULL,                             -- credentials/mcp/<pkg>/<generation>/<key> 的绝对路径
  PRIMARY KEY (pkg, key)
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
CREATE TABLE channel_state (                                 -- 目录签名链的防回滚状态(缓存可删,序号不可丢)
  document TEXT PRIMARY KEY,                                 -- 'trust' | 'snapshot' | 'channel:stable' | 'channel:preview' | 'channel:dev' | 'advisories'
  sequence INTEGER NOT NULL, sha256 TEXT NOT NULL, expires TEXT NOT NULL, verified_at TEXT NOT NULL
);
CREATE TABLE tx_log (                                        -- 取代 ext-tx/ journal 与 tx.lock
  tx_id TEXT PRIMARY KEY, op TEXT NOT NULL CHECK (op IN ('install','update','uninstall','set-state','save-config')),
  state TEXT NOT NULL CHECK (state IN ('prepared','committed','done','aborted')),
  staging_dir TEXT, after_commit_json TEXT NOT NULL DEFAULT '[]', created_at TEXT NOT NULL, finished_at TEXT
);
```

- 「用户自添 MCP 服务器」不设 `mcp_servers` 表:它是 `source.kind = "manual"` 的单组件包(ADR-040「单组件包是组件数为 1 的 Bundle」,R7)。
- 同一作用域同名组件:`component_digest` 相同 ⇒ 多个 owner 共存(V3 语义);不同 ⇒ 安装被拒,`code: "component-conflict"`,点名占用方。
- 包目录 `state/packages/<hex>/` 一经落盘只读(文件 `0444` / 目录 `0555`,Windows 设只读属性),内容 = `package_files` 的文件表。
  不再有跨环境共享 CAS(三环境各自一份 userData,P-01);GC 不是后台进程,而是事务内的一条查询(§5)。

**唯一写口**(`packages/ui-mac/src/main/packages-store/`,主进程):

```ts
export type PackagesStore = {
  /** 全部写操作串行进同一队列;fn 在一个 BEGIN IMMEDIATE 事务里跑,返回值进 after-commit 动作 */
  mutate<T>(op: TxOp, prepare: (tx: Staging) => Promise<Prepared>, commit: (db: Writer, prepared: Prepared) => CommitResult<T>): Promise<T>
  read<T>(fn: (db: Reader) => T): T
  recover(): RecoveryReport          // 启动时一次,见 §5
}
export type AfterCommit =
  | { kind: "delete-dir"; path: string }                         // 不再被引用的包目录 / 旧凭据代 / staging
  | { kind: "project-projection"; scopeKey: string }             // 重写该项目文档里由本账本投影的条目
  | { kind: "engine-projection" }                                // 重写 state/engine/ 的显式文件
  | { kind: "engine-reload"; scope: "global" | { project: string } }
```

`TxOp` = `tx_log.op`。错误统一为 `PackagesStoreError { code: "busy" | "component-conflict" | "scope-moved" | "integrity" | "db-version" | "io", detail }`;
`scope-moved` = 项目行的 `project_path` 与当前 realpath 不符(ADR-028 §5 fail-closed 语义照旧,绝不退化为 global)。

### 4.4 L1 / L2 的形状

```ts
// settings.json —— 主进程经 writeLayerFile(§4.6)整份原子写;读失败 ⇒ 用默认值启动并把坏文件改名 settings.json.corrupt-<ts>,记一行
export type UserSettingsV1 = {
  v: 1
  ui: CodePuppySettings                                    // shared/settings-adapters.ts:2,形状与 typed Settings adapter 权威不变
  desktop: { defaultServerUrl?: string; wslServers?: unknown[]; pinchZoomEnabled?: boolean }
  updater: Record<string, unknown>                         // 原 opencode.updater 的键值,读写方不变
  endpoints: { gateway?: string; account?: string; web?: string }   // 原端点钉选;解析顺序仍为 env > 本字段 > 登录发现 > 内置
  surfaces: Record<string, "alpha" | "legacy" | "auto-fallback">
}
// state/app.json
export type AppStateV1 = { v: 1; cloudScheduleLastPull?: string; newLayoutSeeded?: boolean; customAgentsSeeded?: boolean; cloudPendingRuns: unknown[] }
```

- `config.jsonc` = `CodePuppyConfigV2`:**就是引擎 OpenCode 2 的配置文档 schema**(V2 键),用户手写;全局与项目(`<project>/.codepuppy/codepuppy.jsonc`)同一份 schema、
  同一个读取器。V1 单数键(`agent` / `command` / `mcp` 的 v1 写法)不再被 Code Puppy 读取或改写(H-7);出现时定制中心与启动日志报
  「config.jsonc 第 n 行使用了旧写法 `<键>`,请改为 `<V2 键>`」,引擎照常启动、该键不生效。
- 前端 store IPC 不变:`window.api.store` 接受的名字与 `store-keys.ts` 的校验原样;`SETTINGS_STORE` / `UPDATER_STORE` / `RENDERER_SETTINGS_STORE` 三个名字
  在主进程被路由到 `settings.json` 的对应段(typed Settings adapter 的保护 `isRendererSettingsAuthorityTarget` 照旧);其余名字 ⇒ `state/ui/<名>`。

### 4.5 引擎看到已装包的方式(I-09 落地前)

账本是唯一真源;引擎读的都是主进程从账本**投影**出来的文件,每次提交后由 after-commit 动作重写,不再轮询:

- **全局作用域** ⇒ `state/engine/` 的显式文件(P-06 的既有通道,`engine-explicit-config.ts` 的 `writeExplicitConfig`)。以用户 `config.jsonc` 原文
  为底,合入已装包条目(enabled 的 agent / command / mcp、技能目录并入 `skills`)与出厂层;合并规则沿用 `composeExplicitDocument`
  (`engine-explicit-config.ts:80`):同名以用户条目为准、`skills` 取并集(与今天「条目在用户文档里」的优先级一致)。100ms `watchFile` 删除;用户手改 `config.jsonc` 仍由 `watchExplicitSources` 的文件监听触发重写。
- **项目作用域** ⇒ 只在 `<project>/.codepuppy/codepuppy.jsonc` 中维护本账本投影的条目(ADR-030 MCP-only 例外照旧),由 after-commit
  `project-projection` 一次性写入;不在启动时补写、不覆盖用户手删(用户手删后定制中心显示该包「配置条目缺失」,用户点移除即收敛)。
- **sidecar 永不打开 `packages.db`**(P-08)。今天在 sidecar 里直接读盘的真源(`project-trust-truth.ts`、`mcp-server-records.ts` 的读侧)改读
  主进程每次提交后写出的只读投影 `state/engine/runtime-snapshot.json`(`ExtensionRuntimeSnapshotV1`,下),路径经启动文档下发。
  I-09 落地后同一结构改为经 SPI 推送,文件随之删除;字段在此冻结供 I-09 复用。

```ts
export type ExtensionRuntimeSnapshotV1 = {
  v: 1
  revision: number                                           // 每次提交 +1
  projectTrust: Array<{ scopeKey: string; projectPath: string; decision: "trusted" | "denied" }>
  enabledSkillDirs: Array<{ scope: "global" | { scopeKey: string }; dir: string }>
  packages: Array<{
    packageId: string; scope: "global" | { scopeKey: string }; hostCode: boolean
    components: Array<{ kind: Component["kind"]; name: string; enabled: boolean; tripped: boolean }>
    grants: string[]
  }>
}
```

### 4.6 写入与权限边界

- 四层内每一次写都经 `writeLayerFile(path, data)`(`user-data-layout.ts` 旁的新函数,内部即 `writeFileAtomicSync(path, data, { mode: 0o600 })` + 写后 `chmod 0o600`
  兜既有文件);目录以 `0o700` 建。`packages.db` 例外:由 SQLite 自己保证原子性,打开前 `umask`-无关地 `chmod 0o600` 三个文件。
  审计 H-9 列出的 9 处裸写全部改走它;`core/src/config.ts:450` 的跨进程锁不在本设计(引擎侧,另议)。
- Windows:`mode` 在 NTFS 上无效。`credentials/` 的保护靠 safeStorage(DPAPI)密文 + 目录只在用户 profile 下(ADR-026 §5 诚实降级口径);
  其它层在 Windows 上不额外加 ACL。
- 围栏两张清单改为按层给出,数量从逐文件变为四条:
  - C1(`credentialStores`):`credentials/` 整个目录(拒读写,`table` 规则不变:`credentials/secrets/` ⇒ inline、`credentials/mcp/<server>/` ⇒ connector)
    + `Crashpad/` + 官方连接器运行期临时目录(三项保持 DESIGN-stored-credentials-fence §4.5 的规则与「最后的文件规则」位置)。
  - CF(`configFenceLocations`):`settings.json`、`config.jsonc`、`state/`、`cache/` 四项替换今天 userData 下的逐项(其余 CF 项 —— 引擎全局配置目录、
    `~/.opencode`、主目录级 `opencode.json`、工具策略文档 —— 不变)。`<appData>/codepuppy-state` 一项随根退役删去。
- `{file:}` 引用:安装器投影出的条目只引用 `credentials/` 下的绝对路径;凭据表的读取规则、三个交接点(T1 / T2 / P / T2a)与代入位置清单
  全部照 DESIGN-stored-credentials-fence §4.1–§4.4,只换存放点路径。

### 4.7 凭据层

| 文件 | 内容 | 形式 |
| --- | --- | --- |
| `credentials/auth.json` | 登录凭据(含 `refreshToken`) | 仅 safeStorage 密文 `{ v: 2, enc }`。safeStorage 不可用 ⇒ **不落盘**,本次运行内存保有,下次启动需重新登录(R8) |
| `credentials/pkce.json` | 登录握手临时值 | 0600 明文,握手结束即删(今天语义) |
| `credentials/byok-keys.json` | BYOK 与自定义节点密钥 | safeStorage 密文(今天语义);不可用时不落盘,同上 |
| `credentials/connectors/` | 官方连接器密文 | 今天 `connector-secrets/` 的语义 |
| `credentials/secrets/`、`credentials/mcp/<pkg>/<generation>/` | 引擎凭据表的来源(明文,0600) | 今天 `codepuppy-secrets/` / `codepuppy-mcp-secrets/` 的语义;包密钥按代目录,随 tx 提交与 GC |
| `credentials/codepuppy.env` | 用户手写的 BYOK 密钥文件 | 只接受 INT-unified-config I-01 的 BYOK 前缀白名单键,其余键忽略并记名字 |

钥匙串名(`keychain-name-migration.ts`)与 safeStorage 的使用方不变;本设计不引入新的钥匙串条目。

### 4.8 alpha-web 目录 V2

载荷(alpha-web 生成,桌面消费):

```ts
export type PluginCatalogV2 = {
  schema: "codepuppy.plugin-catalog.v2"
  generatedAt: string
  kernelRevision: number                 // 生成时所用内核的 KERNEL_REVISION
  packages: Array<{ id: PackageId; minKernelRevision: number; manifest: unknown; payloadUrl?: string; payloadSha256?: Sha256 }>
  // manifest 在 minKernelRevision <= 本机 KERNEL_REVISION 时以 decodePluginPackageV2 严格解码;否则不解、只保留 id 与 minKernelRevision
}
export function decodePluginCatalogV2(input: unknown, kernelRevision?: number): { ok: true; usable: PluginPackageV2[]; needsNewerApp: PackageId[] } | { ok: false; errors: KernelError[] }
```

- **签名与发布链不变**:trust / snapshot / channel 指针 / advisories 四类文档、ed25519 签精确字节、R1–R14 两端执行,全部照 alpha-web
  `contracts/catalog-channels/CONTRACT.md` 现行条款;channel 指针所指的载荷换成 `PluginCatalogV2` 字节。命名空间改为 `/catalog/v2/`(与 v1 序号互不干扰)。
- **一个载荷取代四套契约**:`catalog.json` 的 `CatalogEntry`、`extension-package` 的 `HostExtensionPackageV1` 编译产物、`extension-seed` 的 seed lock、
  `catalog-intake` 的策展 / 来源记录 —— 前三者合入 `packages[].manifest` + `payloadUrl/payloadSha256`(包文件归档,ZIP,按 `files[]` 逐项校验);
  策展 / 来源记录是 alpha-web 内部的发布输入,不再是跨仓契约。
- **alpha-web 消费内核**:alpha-code 每次 `KERNEL_REVISION` 变更构建 `@codepuppy/kernel` 的自包含 ESM 包(tarball);alpha-web 把它放进自己仓库的
  `vendor/` 并以 `file:` 依赖引用,**锁文件里的完整性哈希是唯一的钉**。alpha-web 不 import、不执行 alpha-code 的任何其它文件;不需要第二个 checkout。
- **不再有双 PR 窗口**:alpha-web 用新语法发的包标 `minKernelRevision = 新值`;老版本桌面把它们列为「需要更新 Code Puppy」,其余包照常可装;
  新版本桌面装得上。发布方不必等桌面先行。
- **随包离线快照**:桌面打包时按 ADR-023 修订的既有做法,把已发布的 v2 集合(trust + snapshot + channel + 载荷,原字节)拷进资源目录,
  启动无网时按同一套验签读取;`extension-seed` 契约与 seed lock 退役,随包首方包由 `bundled` 适配器从 appResources 声明解析。

## 5. 数据与失败

**事务协议**(全部经 `PackagesStore.mutate`,单队列串行,主进程独占):

1. prepare(不在 DB 事务内):取源 → 适配器 / 解码 → 下载或拷贝到 `state/staging/<txId>/` → 逐文件按 `files[]` 校验 → 需要的密钥写进
   `credentials/mcp/<pkg>/<新 generation>/`。开始前先在一个小事务里插 `tx_log(state='prepared', staging_dir)`。
2. materialize:`state/packages/<hex>/` 不存在 ⇒ 同卷 rename staging 过去(`renameAtomicSync`,`ext-atomic-fs.ts`)并设只读;已存在 ⇒ 按
   `package_files` 复核后丢弃 staging(同内容复用)。
3. commit:一个 `BEGIN IMMEDIATE` 事务内完成 packages / components / options / secrets / grants 的全部改动,计算本次不再被引用的
   `content_digest` 与旧凭据代目录,写进 `tx_log.after_commit_json` 并置 `state='committed'`。
4. after-commit(幂等):删目录、写投影、通知引擎重载;全部完成置 `done`。

**启动恢复**(`recover()`,在任何读写之前):`prepared` ⇒ 删 staging 与该 tx 新建的凭据代目录,置 `aborted`;`committed` ⇒ 重放
`after_commit_json`,置 `done`;另删 `state/staging/` 下无 tx_log 行的目录、`state/packages/` 下无 `packages` 行引用的目录。
可达的失败窗口只剩两类:提交前崩溃(用户看到的仍是旧状态,staging 垃圾被收)与提交后崩溃(新状态已生效,投影下次启动补齐)。

| 失败 | 结果 | 用户看到 |
| --- | --- | --- |
| prepare 中取源 / 校验 / 写密钥失败 | 不进 commit;staging 与新凭据代删 | 原因原文(I-07「透出真实错误」) |
| commit 违反约束(组件冲突、作用域移动) | 事务回滚,无盘面改动 | 具名错误 |
| `SQLITE_BUSY` 超过 5s | `busy`;不重试 | 「正在处理另一个扩展操作,稍后再试」 |
| after-commit 某步失败 | 状态保持 `committed`,记一行;下次启动重放 | 操作显示成功;引擎侧在重放后生效 |
| `packages.db` 损坏 / 版本不识 | 不打开、不重建;定制中心整体只读并报错,其余功能照常 | 「扩展记录无法读取」 |

卸载与安装走同一协议(P-05 的死锁随「安装器不写全局配置」与单队列一起消失);整包卸载删 `packages` 一行即级联删组件、选项、密钥引用、授权,
对应的包目录与凭据代在 after-commit 删除。

**一次性清理**(新布局首次启动,在 `recover()` 之前、`initCodePuppyEnvironment` 之前):判据 = `<userData>/state/packages.db` 不存在。删除 §4.1
表中标「删」的全部旧位置。`<appData>/codepuppy-state` 是三环境共用的 base:本环境只删自己的部分(`env/<本环境>/` 与
`mcp-servers/`、`custom-providers/`、`project-trust/` 下的 `<本环境>.json`);删完后 `env/` 为空(三环境都已升级)才删整棵 base(含共享 `cas/`、`connector-secrets/`)。
删除失败记一行、继续启动;旧文件不被任何代码读取。项目目录里的 `installs.json` 在该项目首次被打开时删除。

## 6. 架构落点

| 新增/改动的代码 | 落在哪个模块 | 依赖谁 | 复用的已有权威 |
| --- | --- | --- | --- |
| `PluginPackageV2`、解码、五个适配器、目录 V2 解码、`KERNEL_REVISION` | 新包 `packages/codepuppy-kernel/`(`@codepuppy/kernel`) | 无 | `canonicalJson` 现于 `ext-manifest-v2.ts`,迁入内核后原处删除 |
| 四层路径、`writeLayerFile`、一次性清理 | `packages/ui-mac/src/main/user-data-layout.ts`(+ 同目录清理模块) | `ext-atomic-fs.ts` | `USER_DATA_LAYOUT`(改造,仍零依赖) |
| `PackagesStore`、schema、事务、恢复、投影 | `packages/ui-mac/src/main/packages-store/`(新目录) | `@codepuppy/kernel`、`node:sqlite`、`user-data-layout.ts` | `engine-explicit-config.ts`(投影写出)、`renameAtomicSync` |
| 凭据层路径与 C1 / CF 清单 | `codepuppy-secret-files.ts`、`process-fence-profile.ts` | `user-data-layout.ts` | 两张清单的现有权威函数 |
| 目录 V2 消费 | `catalog-channels.ts`、`remote-catalog.ts` | `@codepuppy/kernel` | 现有验签与 R1–R14 实现 |
| 目录 V2 生成与发布 | alpha-web `scripts/` | vendored `@codepuppy/kernel` | alpha-web 现有 channel 发布脚本 |

- 新目录 / 新模块:`packages/codepuppy-kernel/` —— 跨仓与跨进程(main / sidecar / alpha-web)共用的唯一插件包文法;放在 ui-mac 里会让 alpha-web
  继续 vendor 主进程源码(P-10)。落地该包的切片同改 `scripts/north-star-guard.sh:105` 的 `CODEPUPPY_OWNED_PACKAGES` 与 `docs/architecture/modules.md`。
  `packages-store/` 收拢今天分散在 20 余个 `ext-*` 文件里的账本、锁、journal、CAS 与授权读写。
- 收敛(本设计授权内的删除):`ext-transaction.ts`、`ext-bundle-lock.ts`、`ext-cas.ts`、`ext-cas-gc*.ts`、`ext-receipt-v2.ts` 的账本读写、`ext-package-ledger-v3.ts`、
  `ext-capability-grants.ts`、`ext-skill-generations.ts` 的允许集、`mcp-server-records.ts`、`project-trust-truth.ts` 的写侧、`codepuppy-connection-store.ts` 的文件读写、
  `claude-plugin-intake.ts`(审计称 702 行死代码)、`packages/ui-mac/src/shared/host-extension-package-contract/`、`codepuppy-office-instance.ts` 的重锚定。
- 架构约束:K2 更好 —— 插件包文法、账本、授权、作用域身份各剩一个权威;`naming-migration*` 与 `project-hidden-dir-migration.ts` 的旧名改写随旧根退役而无事可做
  (constraints.md 中这两行偏离届时由删除它们的切片一并移除)。K1 不涉及。
- 工程标准:新契约按领域命名(`PluginPackageV2`、`PackagesStore`、`UserSettingsV1`);名字规则与组件上限(32)都沿用现行权威
  (`isExtensionName`、现行信封 schema),本设计不新定上限。
- 被否决的替代:
  - 保留 JSON 文件、只给它们加锁 —— 21 份文件之间的一致性仍要自研 journal,即 P-05 的形状。
  - 每个环境 / 每个项目各一个 `.db` —— 项目作用域行需要与全局行在同一事务里判组件冲突。
  - sidecar 以只读方式直接读 `packages.db` —— P-08;且等于给围栏内进程一个第二读者。
  - 把已装条目继续写进用户 `config.jsonc` —— 用户配置与安装账本两份真源(H-7 的根)。
  - alpha-web 以 npm 公共发布消费内核 —— 多一个对外发布面;vendored tarball + 锁文件完整性已足够。
- 安全面:不变量 ① 凭据值只在 `credentials/` 与主进程内存,账本只存引用;② 围栏内进程对四层全部拒写、对 `credentials/` 拒读;③ 包目录只读且逐文件
  校验,装后被改 ⇒ 下次启用前复核不过 ⇒ `integrity`;④ 授权绑定 `manifest_digest`,版本变更新增的能力不被旧授权覆盖;⑤ `hostCode = true` 的包
  没有 `host-code` 授权行就不出现在投影里。

## 8. 拆分决定

跨仓一处(alpha-web),仓内按文件所有权分四条并行 lane;各 lane 的文件清单与提交顺序写在各自 plan.md。

| 产出方(仓/负责) | 产出与设计小节 | 消费的契约 | 开工依赖 | 集成/验收依赖 |
| --- | --- | --- | --- | --- |
| alpha-code · lane K(内核) | `packages/codepuppy-kernel/` 全部:§4.2、§4.8 的解码与类型;tarball 构建脚本;守卫清单与模块地图 | 本设计 §4.2 / §4.8 | 无 | D、C、W 消费其导出 |
| alpha-code · lane L(布局与凭据,I-05) | `user-data-layout.ts`、一次性清理、`store.ts` / `store-keys.ts` 路由、settings 读写、`codepuppy-auth.ts`、`codepuppy-byok-keys.ts`、`codepuppy-secret-files.ts`、`codepuppy-secrets.ts`、`shell-env-cache.ts`、`codepuppy-endpoints.ts`、`process-fence-profile.ts` 两张清单、`data-clear*.ts`:§4.1、§4.4、§4.6、§4.7 | §4.1 路径函数 | 无(路径函数是它的第一个提交) | D 用其 `layoutPaths`;真引擎围栏判据随它 |
| alpha-code · lane D(账本,I-08) | `packages-store/` 新目录与全部 `ext-*` / `plugin-package-*` / `engine-explicit-config.ts` 的改接与删除:§4.3、§4.5、§5 | K 的类型;L 的 `layoutPaths` | K 的 §4.2 类型可先按本文实现,不等 K 合入 | 与 L 同版本发布(两者共用一次性清理) |
| alpha-code · lane C(目录消费) | `catalog-channels.ts`、`remote-catalog.ts`、`catalog-refresher.ts`、随包快照脚本、删除 `host-extension-package-contract/`:§4.8 桌面侧 | K 的 `decodePluginCatalogV2` | K 合入 | W 的 v2 发布可达 |
| alpha-web · lane W(I-10) | v2 载荷生成、沿用签名链发布到 `/catalog/v2/`、删除四套契约与 host pin、vendored 内核;其成员设计引用本文 §4.8 | §4.8 + vendored 内核 | K 的首个 tarball | C 的真机取数 |

仓内共享文件:`index.ts`、`server.ts`、`ext-ipc.ts` 由 L、D 各自只改一处启动 / 接线调用,冲突由后合入者解决;`ext-ipc.ts` 的 IPC 名字与载荷形状不变,只换实现。
发布顺序:K → (L、D 同一个桌面版本) → C 与 W 同一天切换(C 的桌面版发出前,W 不删 v1;W 删 v1 即 R6 的切换点)。

**验证判据**(每条都能对已知的坏变红):

| # | 判据 | 已知的坏 |
| --- | --- | --- |
| V1 | 强制 safeStorage 不可用时登录:`<userData>` 下任何文件不含 refresh token 字节;重启后需要重新登录 | 今天 `codepuppy-auth.ts:209` 写出 `plain` |
| V2 | 四层内主进程写出的每个文件在 POSIX 上为 `0600`、目录 `0700`;H-9 九处无一处仍是裸 `writeFileSync` | 今天 `shell-env-cache.ts:88` 为默认 umask |
| V3 | 真引擎 + 生产围栏:读 `credentials/` 任一文件 EPERM;写 `settings.json` / `config.jsonc` / `state/` 下任一位置 EPERM;引擎照常回答 | 从 CF 删去 `state/` 后写成功 |
| V4 | 在 prepare / materialize / commit / after-commit 四处各注入一次进程退出,重启后账本、包目录、投影要么全旧要么全新 | 今天 `ext-transaction.ts` 的 16 个崩溃点之间的组合 |
| V5 | 整包卸载(含 agent + MCP 组件)在一次事务内完成,无 `config busy` | P-05 |
| V6 | sidecar 进程树中无任何打开 `packages.db` 的句柄;引擎照常列出已装 MCP | — |
| V7 | 目录含一个 `minKernelRevision = KERNEL_REVISION + 1` 的包:其余包可装,它显示「需要更新 Code Puppy」;篡改载荷一个字节 ⇒ 整个集合被拒(R13);删掉 `cache/` 后喂旧序号 ⇒ 被拒(R5) | 序号存缓存时删缓存即可回滚 |
| V8 | alpha-web 发布脚本闭包中不含 alpha-code 除内核 tarball 以外的任何文件;钉只有锁文件完整性一处 | 今天 `host-asset-parsers.mjs` |
| V9 | 新版本首启后 §4.1 标「删」的旧位置全部不存在;应用以干净状态启动、可登录、可安装 | — |

## 9. 回滚

本设计删除旧位置的数据(§5 一次性清理),不可逆。回滚 = 装回旧版本:旧版本看到的是空的旧根,等同新装 —— 需重新登录、重新填 BYOK 密钥、
重新安装扩展;新布局的四层文件留在原处、不被旧版本读取。不设兼容期、不做双写(R1)。alpha-web 侧回滚 = 重新发布 v1 命名空间的最后一份产物。

## 10. 裁决与审查结论

| 送审前裁决 | 依据与适用版本 |
| --- | --- |
| R1 **不迁移旧数据**;新版本首启删旧位置。owner 本人升级后需重新登录一次、重填 BYOK 密钥、重装扩展。**需 owner 确认**:删除本机用户数据属 CLAUDE.md 原则 9 的破坏性数据改动;编排器派发书要求的「哪些迁移 / 哪些首读回退」按原则 6 不设 | CLAUDE.md 原则 6(owner 2026-11-13「不要考虑向后兼容」)、原则 9;先例 ADR-019 #428 修订「零读取、零迁移、零 dual-read」 |
| R2 `<appData>/codepuppy-state` 退役,四层统一在每渠道一份的 `<userData>`;需一条新 ADR 取代 ADR-019 的全局根条款与 ADR-028 §4/§5 的落盘部分(lane L 起草,受保护规则资产,owner 批) | P-01、P-02 |
| R3 凭据存放点物理迁入 `credentials/`。DESIGN-stored-credentials-fence「凭据文件留在原处」是那份工作为免迁移所做的范围选择,不是不变量;它的 C1 规则、最后文件规则位置、凭据表与交接点全部原样沿用,只换路径 | 该设计 §5「不做迁移:存放点的位置、格式、权限都不变」 |
| R4 DESIGN-upgrade-extension-manifest「磁盘上的文件不改形状」对安装器写入的条目不再成立:已装条目改由账本投影,不在用户文档里;用户文档由引擎直接读这一条不变。其 `CodePuppyExtensionSet` 未实现(P-12),本设计不依赖它;它实现时,§4.5 的两种投影即其「用户 / 项目作用域登记」的来源 | P-06、P-12 |
| R5 项目作用域安装记录从 `<project>/.codepuppy/installs.json` 移入主账本(随项目移动 ⇒ `scope-moved` fail-closed,与 ADR-028 §5 同语义) | ADR-028 §5 |
| R6 alpha-web 的 v1 兼容红线(channel 契约 §7)随切换撤销;旧桌面取 v1 得 404 ⇒ 回落随包快照(ADR-023 既有行为),自动更新走另一条 feed 不受影响。派发书「过渡期兼容 v0.2.x」不设 | CLAUDE.md 原则 6;P-09 |
| R7 不设 `mcp_servers` 表:用户自添服务器是 `manual` 来源的单组件包 | ADR-040;K2 |
| R8 safeStorage 不可用时不落盘登录与 BYOK 凭据。受影响平台只有无钥匙串的 Linux(未支持);macOS 钥匙串与 Windows DPAPI 恒可用,支持平台上用户无感 | P-03;ADR-026 §1 |
| R9 sidecar 永不打开 `packages.db` | P-08 |
| R10 alpha-web 以 vendored tarball + 锁文件完整性消费内核,不做 npm 公共发布 | P-10 |
| R11 目录按包携带 `minKernelRevision`,取代整份目录严格拒绝,消除双 PR 窗口 | P-10;ADR-028 §3 的严格性在包级保留 |
| R12 ADR-040「任何安装路径不写 `plugin[]`、不在引擎进程内跑第三方代码」与 I-06 选 B 的冲突不在本设计;本设计只在 IR / 账本里表示 `hostCode` 与授权,不新增装载路径 | INT-mcp-and-plugin-platform U-03;ADR-040 判据① |
| R13 组件上限沿用现行信封的 32,不另定;ADR-040 后果 6 实测最大 25,已在界内 | `codepuppy-package-envelope-v1.schema.json:68-70` |
| R14 「state/ 可重建」措辞订正:I-05 原文的「可重建」只适用于 `cache/`;`state/` 是应用自写、不手改的状态,丢失等于丢装过的扩展,但不丢配置与凭据 | I-05 原文 |

| 轮/审查版本与范围 | 审计方 | finding 及处置 | 改了什么/验证证据 | 没改的及去向 |
| --- | --- | --- | --- | --- |
| — | — | 尚未送审 | — | — |
