---
id: DESIGN-data-sovereignty-migration-i45
title: 数据、存储与会话主权迁移技术设计
summary: 独立桌面目录、引擎数据与配置根，首次启动只复制并保留来源；冻结 WAL 快照、与四层布局的边界、最小 L3 接缝及降级的数据保留语义。
kind: tech-design
status: draft
version: 1
spec: "https://github.com/impharaon/alpha-work/blob/e0eebb026901837688e1a713ba29f797976ec36c/docs/intents/INT-upstream-upgrade-readiness.md"
spec_version: "U-21 + S14 派发书（2026-11-30）"
review:
  rounds: 0
  reviewed_sha: ""
  verdict: pending
owners: [owner]
last_reviewed: 2026-11-30
---

# 数据、存储与会话主权迁移

## 1. 基线与局部取代

本稿按 S14 派发书定稿技术决定，供编排器独立送审；`draft` 表示尚无独立设计审查与本稿批准，不能宣称已经获批或实现。覆盖派发项 D1–D5：旧决定取代、桌面复制、引擎迁库、G4 与 I-46 余项、并行边界和红绿判据。没有另造产品 AC。

依据：[上游升级意图 I-45/I-46/I-47](https://github.com/impharaon/alpha-work/blob/e0eebb026901837688e1a713ba29f797976ec36c/docs/intents/INT-upstream-upgrade-readiness.md)、[Scope 14 支柱 B/C](https://github.com/impharaon/alpha-work/blob/e0eebb026901837688e1a713ba29f797976ec36c/governance/audits/2026-11-30-full-portfolio/scope-14-upstream-seam-sovereignty.md)、[四层配置意图 I-05](https://github.com/impharaon/alpha-work/blob/e0eebb026901837688e1a713ba29f797976ec36c/docs/intents/INT-unified-config.md)。代码基线 `a628288895f0de870cd6cea08bedc36eede5e44f`；另消费 S10 `e772ea4d47e560bd4d4cac8c02d806fbed2dd09f` 的 I-46 增量，不重复实现。

**本稿获批后，以下局部条款以本稿为准；其他条款仍有效：**

| 旧条款 | 替代决定 |
| --- | --- |
| [启动配置设计 §4.7、R17](../specs/upgrade-bootstrap-config/design.md)：`<globalRoot>/engine-global`、只换配置根，「数据根与会话库不动」 | 本稿 §4.1–4.4：三个根均独立；G4 放入本渠道 `userData/state/engine/engine-global`；复制后旧根保留 |
| [ADR-047 后果第 289 行](../../.claude/rules/adrs/ADR-047-opencode2-engine-generation.md#后果)：共享库、数据目录，本票不搬目录 | 本稿 §4.3、§5、§9：独立根与 SQLite 一致快照；不得因独立 OpenCode 的 `auth.json` 阻断正常启动 |
| 旧 G4 §9/R24：revert 后直接回共享根即为回滚 | 本稿 §9：恢复旧读方不会覆盖新根；两边后续写入各自保留，不做双写或覆盖式回灌 |
| 旧 G4 §4.7/R23 对 Console 的间接隔离 | §4.5：在宿主内置插件装载入口排除 Console，策略插件继续受保护 |

本提交只新增本稿与必要索引，不改写受保护 ADR、旧设计或生产代码。实现 PR 须把上述**局部 supersession 链接**补到旧设计及 ADR-047 的精确增量登记；不能把整份 ADR 标为失效。派发书指定 `docs/design/`，因此本稿的位置是对通用 `docs/specs/<slug>/design.md` 规则的本次明确例外，唯一有效正文在此。

## 2. 地面真相与调查边界

只核对能改变路径、复制、配置发现和插件装载决定的事实；以下入口已闭合，不追查 I-47 的 Effect 合并或扩展账本改造。

| 编号 | 事实与证据（除另注外均为代码基线） |
| --- | --- |
| P-01 | `ui-mac/src/main/index.ts:212–216,487,517–521` 把桌面数据设为 `appData/ai.opencode.desktop[.beta/.dev]`；上游 `desktop/src/main/constants.ts:18–20` 使用相同 ID。打包身份早已是 `com.tide.codepuppy[.beta/.dev]`，见 `ui-mac/electron-builder.config.ts:83–92` |
| P-02 | `user-data-layout.ts:4–28`、`store-keys.ts:1–14`、`codepuppy-app/src/utils/persist.ts:27–30,349–363` 给出真实文件名、设置键和前端 store 文法；`store.ts:9–33` 延迟打开 store，允许在第一次读前完成切根 |
| P-03 | `codepuppy-environment.ts:71–79,144–169` 的现行宿主真源是 `appData/codepuppy-state/env/<env>`，不是 `~/.codepuppy`；`naming-migration.ts:93–147` 会改名与撤销，不能直接在共享旧桌面目录运行它 |
| P-04 | `util/src/global-roots.ts:4–19` 在模块求值时捕获 XDG，拼接末段 `opencode`；`util/src/global.ts:50–84` 已有 `Global.layerWith`，只覆盖 `data` 不会自动重算 `log/repos/bin` |
| P-05 | 实际嵌入入口是 `ui-mac/engine/engine-embed.ts:62`，派发书中的 `src/main/engine-embed.ts` 不存在。`server/src/routes.ts:134` 在内部重新创建 `Global`；仅改外层服务不足以隔离数据 |
| P-06 | `engine-paths.ts:17–42`、`db-safety.ts:36–53`、`engine-legacy-credentials.ts:29–31`、`data-clear.ts:27–29` 当前重复消费旧数据根；`sidecar.ts:323–326` 在引擎 import 前设置 state；ext 的 `policy/index.ts:87–89` 仍按环境算数据根（已登记 K2 偏离） |
| P-07 | `engine-legacy-credentials.ts:34–60` 因共享 `auth.json` 拒 fork；引擎迁移 `core/src/database/migration/20260805200742_import_legacy_credentials.ts:18–28` 从 `Global.Service.data` 读它，而非从 `database.path` 的父目录读 |
| P-08 | `db-safety-boot.ts:48–71` 自行推导目标，Windows 因无可信 sqlite CLI 跳过安全带；`db-safety.ts:58–62,210–244,291–301` 已明确 WAL 不能用 `immutable=1` 绕过，恢复不能混入旧 `-wal/-shm` |
| P-09 | `process-fence-profile.ts:65–69,127–166` 的 W3/W4、CF-8/11 与 `configFenceLocations` 是围栏权威；W2/W6 已退役，不能沿旧 G4 假定环境根可写 |
| P-10 | 实际配置加载器为 `core/src/config.ts`（不是 `core/src/config/config.ts`）；`:317–340` 仍合入 integrated，wellknown 文档已被既有 I-13 L3 移除。`config/discovery.ts:60–125` 的项目上溯需要排除旧全局根别名 |
| P-11 | `core/src/plugin/internal.ts:246–255,306–323` 提供内置插件列表并保护 Console 与 policy；S10 移除 29 个 provider 及 models.dev/wellknown/browser，但 guarded 的 Console 尚在。`engine-server-options.ts:65–69` 仍允许环境把 models fetch 打开 |
| P-12 | 本机一次性临时库探针：Electron **42.3.3 / Node 24.15.0 / SQLite 3.51.3** 有 `node:sqlite.DatabaseSync` 与 `backup`；只读源连接备份含未 checkpoint 的 WAL 尾行，目标 `integrity_check=ok`、checkpoint `busy=0`，源关闭 WAL 后仍能只读打开，退出 0。另核固定读事务：快照 1 行、源另连后写至 2 行，backup 仍为 1 行，退出 0。仅证明该运行时能力，不冒充真实会话迁移或 Windows 验收 |

外部语义依据：[Electron appData/userData](https://www.electronjs.org/docs/latest/api/app#appgetpathname)、[safeStorage 的平台密钥提供方](https://www.electronjs.org/docs/latest/api/safe-storage)、[SQLite online backup](https://www.sqlite.org/backup.html)、[checkpoint 返回值](https://www.sqlite.org/pragma.html#pragma_wal_checkpoint)。P-12 以实际 Electron 版本为准，不能拿系统 Node 的版本代替。

## 4. 接口契约

### 4.1 路径与四层布局的交界

渠道使用现有 `AppEnvironment = prod | beta | dev`；未打包仍为 dev，不跨渠道搬入。`A = app.getPath("appData")`，`U = A/<桌面数据 ID>`。复用打包身份，**不再修改 bundle ID、安装路径、应用名或钥匙串名**。

| 渠道 | 桌面数据 ID | macOS | Windows | Linux |
| --- | --- | --- | --- | --- |
| prod | `com.tide.codepuppy` | `~/Library/Application Support/com.tide.codepuppy` | `%APPDATA%\com.tide.codepuppy` | `${XDG_CONFIG_HOME:-~/.config}/com.tide.codepuppy` |
| beta | `com.tide.codepuppy.beta` | 同上目录加 `.beta` | 同上目录加 `.beta` | 同上目录加 `.beta` |
| dev | `com.tide.codepuppy.dev` | 同上目录加 `.dev` | 同上目录加 `.dev` | 同上目录加 `.dev` |

表中是默认值；生产用 Electron 返回的绝对 `A`，不手拼 Windows HOME。旧来源仅为同一 `A` 下对应的 `ai.opencode.desktop[.beta/.dev]`。`sessionData` 指向新 U 的独立 Chromium 存储（测试态继续用测试根）；旧 `Singleton*`、浏览器 profile 均不接管。

I-45 先切 **U 的身份**并保留当前文件读法；I-05 才完成字段整合，最终承载关系冻结如下，不能各建第二份可编辑真源：

| 层 | 最终位置/归属 | I-45 边界 |
| --- | --- | --- |
| 偏好 | `U/settings.json`；I-05 拥有 Settings adapter | I-45 暂存复制的 `default.dat`、`opencode.settings`、`opencode.updater`，I-05 转换这些**新 U 内副本** |
| 能力 | `U/config.jsonc`；I-05 拥有配置真源与 schema | I-05 接入前仍由启动文档 `paths.userConfig` 指向现行环境的 `codepuppy.jsonc`；接入时一次换指针，不双读。G4 出厂层/导入层是低优先级引擎输入，不是第二份用户真源 |
| 凭据 | `U/credentials/`；I-05 拥有 safeStorage 与文件重排 | I-45 先复制原有密文及现行 secret 文件；不改密钥身份、不要求重新登录、不把新明文写进 marker |
| 宿主状态/缓存 | `U/state/`、`U/cache/`；I-05 拥有文件重排 | G4 固定为 `U/state/engine/engine-global`；迁移收据为 `U/state/migrations/`。宿主 `state` 并非可随意删除的缓存 |
| 引擎运行数据 | 下文 D/C/S；引擎拥有会话、日志、repos、锁等写入 | **不放在 I-05 整棵拒写的宿主 `state/` 内**；W4/W5 仍仅放行引擎根，CF/C1 保护原样保留 |

`user-data-layout.ts` 拥有 U 内路径名；`engine-paths.ts` 拥有引擎命名空间派生，DB 文件名及覆盖优先级仍调用既有 `resolveDbPath`，传入有效 XDG，不重写另一份推导。现行 `codepuppy-state` 的 CAS/安装/授权真源不在 I-45 内搬迁或删除。I-05 接入前它照常存在；接入后的账本替换由 I-05 自己负责。

### 4.2 切片 1：userData 首启复制

**来源资格**：同渠道旧根内，至少有一项现行 `codepuppy-auth.json`、`codepuppy-byok-keys.json`、`codepuppy-connections/records.json`，或有效的 Code Puppy naming-migration 完成收据；历史 `alpha-*` 仅按现有 `LEGACY_USER_DATA` 有限表识别。判的是产品痕迹与结构，不读秘密做识别。没有产品痕迹的纯上游安装直接新建 U，不扫描/导入它的 store 或会话库。文件名不是凭据授权证明。

有资格时，**复制白名单到新 U 的同名相对位置**；不使用 `codepuppy-*`、`*.dat` 通配整搬：

| 类别 | 精确白名单 |
| --- | --- |
| 现行凭据/连接 | `codepuppy-auth.json`、`codepuppy-pkce.json`、`codepuppy-byok-keys.json`、`codepuppy-secrets/`、`codepuppy-mcp-secrets/`、`codepuppy.env`、`codepuppy-connections/` |
| 用户内容/偏好 | `codepuppy-behavior.md`、`codepuppy-identity.md`、`codepuppy-endpoints.json`、`codepuppy-surfaces.json`、`default.dat`、`opencode.settings`、`opencode.updater` |
| 前端状态 | `opencode.global.dat`；整名匹配 `^opencode\.(workspace|draft)\.[A-Za-z0-9._-]+\.[A-Za-z0-9._-]+\.dat$`、`^opencode\.window\.[A-Za-z0-9._-]+\.dat$` 的普通文件（文法来自 P-02，不猜新格式） |
| 恢复/去重证据 | `codepuppy-db-backups/`、`chat-archive-cursor.json`、`artifact-quota-machine-id`；已完成 `codepuppy-naming-migration/` 作为只读历史收据，不作为新位置的可执行 undo 日志 |
| 可重建但首启保留的缓存 | `codepuppy-live-models.json`、`codepuppy-byok-catalog.json`、`codepuppy-applied-catalog.json`、`codepuppy-discovered-endpoints.json`、`codepuppy-shell-env.json`、`remote-catalog.json`、`catalog-channel-state.json` |
| 更早的 Code Puppy 名称 | 只复制 `naming-migration-map.ts:18–38` 的 `LEGACY_USER_DATA` 精确值；若对应现名也在，现名生效、旧名字节留在迁移保留区。现有改名器只许操作目标副本及其自有状态，不许回写共享源 |

不复制 `Local State`、`Preferences`、`Cookies`、`Network`、`Local Storage`、`IndexedDB`、`Partitions`、`Cache`、`GPUCache`、`Crashpad`、`Singleton*`、锁/临时文件、未知文件。`pinned-files`、`connector-launchers`、`connector-runtime`、`first-party-cache`、`document-runtime` 和 `package-managers` 用既有固定清单在新根准备；不把旧可执行文件当新信任证据。`codepuppy-engine-config/` 是生成物，在新 U 重建，禁止把其中旧 secret 路径原样激活。

共享历史根中的通用 store 和 DB 没有可靠的逐值产品归属列。**有产品痕迹时复制的是历史共享视图的快照，可能含上游写过的偏好/会话；不伪称能自动分出每行是谁的。**来源始终保留，纯上游安装不导入。新会话/草稿自切换起各自隔离。

加密文件按字节复制，保持现行 `Code Puppy` / `Code Puppy Beta` / `Code Puppy Dev` 名字及 OS 密钥后端；使用现有 auth/BYOK 解密探针核对副本，其他密文由其既有 reader 核对。Windows 同一用户 DPAPI、Linux 同一 secret-store 后端需要打包实测，不能以 macOS 结果代签。不得为了通过探针改名、删除上游 OpenCode 的钥匙串项。旧 PKCE 只保留字节，不据此自动重放登录。

### 4.3 切片 2：引擎根、Global 与会话库

main 在改写 sidecar 环境前捕获合法的原始 XDG 基根（沿 `usableExportedPaths` 的绝对路径规则；未设使用已有默认）。记为 `Bdata/Bcache/Bstate`，缺省分别为 `~/.local/share`、`~/.cache`、`~/.local/state`；`E` 是渠道。

```ts
// engine-paths.ts 的唯一派生；都是绝对路径，不增加环境开关。
type EngineStoragePaths = {
  dataHome: string   // Bdata/codepuppy/E
  cacheHome: string  // Bcache/codepuppy/E
  stateHome: string  // Bstate/codepuppy/E
  data: string      // dataHome/opencode   = D
  cache: string     // cacheHome/opencode  = C
  state: string     // stateHome/opencode  = S
  database: string  // 默认 D/opencode.db；未打包仍 D/opencode-<channel>.db
  config: string    // U/state/engine/engine-global = G
}
```

默认正式库因此是 `~/.local/share/codepuppy/prod/opencode/opencode.db`；beta/dev 替换渠道段。末段 `opencode` 是现有上游 `roots(app)` 的内部文法，不是上游共享根。Windows/macOS 同样用上述引擎 XDG 算法，与 Electron 的 `appData` 算法分开。

**现有显式 DB 覆盖能力保留**：`OPENCODE_DB=:memory:` 不迁库；相对文件名在 D 下解释；绝对文件路径保持显式选择（用平台 `isAbsolute`，包含 Windows 盘符/UNC）。指定外部绝对库时不把它误当默认库再复制/替换；这是用户主动选择的外部库，不能宣称已经与上游库隔离。未显式覆盖的桌面启动必须完全脱离旧共享根。不新增外部覆盖开关或悄悄清除现有覆盖。

启动文档从实际 v1 **一次升为 v2**（合并旧 G4 预留的 v2，不再另占一个并行 v2）：保留原有字段，新增必填 `paths.engineStorage: EngineStoragePaths` 与绝对 `paths.standaloneConfigDirectory`。结构的所有值须为绝对路径，唯 `database` 沿现有契约还允许 `:memory:`。`paths.database`、`paths.engineConfigDirectory` 必须分别等于结构中的 `database/config`，不符沿现有 `CodePuppyBootstrapError("invalid", path)`；所有 bundle 同批更新并严格校验，不接受半新半旧。standalone 路径只用于 main 导入和配置发现排除，不能作为引擎的实际全局配置根。

注入机制固定为：

1. main 不改自己的 `process.env.XDG_*`；从原始环境算一次结构，DB 迁移、备份、清理、围栏与本代 bootstrap 都消费它。每次 respawn 从原始环境重建，不对上次已加 `codepuppy/E` 的值再嵌套一次。包管理器既有用户环境快照须在引擎 XDG 投影前捕获。
2. sidecar **在任何引擎/ext 模块 import 之前**，把进程 `XDG_DATA_HOME/CACHE_HOME/STATE_HOME` 设为结构的三个 `*Home`。不再用 `userData` 补 `XDG_STATE_HOME`。这使 `Global.Path`、Flock 及仍按 XDG 读根的 ext 消费同一值。
3. `engine/engine-embed.ts` 在 `LayerNode.compile(group, { replacements: [...] })` 中使用现有 `Global.node.replace(Global.layerWith(...))`，显式给 `data=D, log=D/log, repos=D/repos, cache=C, bin=C/bin, state=S, config=G`，其他字段沿用上游默认。`start()` 仍显式给 `database.path` 和 `config.directory`。内部 `server/routes.ts` 的 `Global.layerWith({config})` 从**已隔离**的 `Global.Path` 取其余默认值，因此两层一致，**不为此新增 server/routes.ts L3**。不改 util 的上游 `Global` 实现。
4. `engine-legacy-credentials.ts` 的 dataDir 改消费 D；旧共享 `auth.json` 既不复制也不因其在场拒 fork。导入迁移只能看到新 D；仍保留对实际 D 内异常 `auth.json` 的既有检查，不向用户新增搬文件步骤。旧共享目录告警改成首次迁移日志，不再每次扫描。
5. `db-safety-boot.ts`、菜单备份/恢复、`naming-migration-db.ts`、`data-clear.ts`、日志发现、工具策略路径均接收同一个有效目标，禁止再次用 main 的原始 XDG 推导。首次迁移先生成目标，再在目标上跑既有 naming/DB 水位预检，随后才 fork；旧源不执行命名改写。Windows 的迁库不依赖缺失的 sqlite CLI；既有 DB 安全带 Windows 限制不借本票扩大重写。

W3 只换成新 U；W4 = D，W5 = C，额外 state 可写行 = S。`process-fence-profile.ts`、planner/写盘登记表消费同一结构，移除旧共享 data/cache/state 的默认可写项。CF-11 的工具策略仍位于 D 下，并保留末尾拒写；CF-8 同时保护 G 与旧 standalone 配置根（只读保护不等于自动导入）；C1 跟随新 U 的凭据位置。不因迁移自动把旧数据根或其别名加入 W1/X1；用户原有项目目录的显式打开授权语义不变。**不能把整棵 U 或 D 加入 CF 拒写而让引擎失去日志/SQLite/WAL/锁写入能力**。

### 4.4 切片 3：G4 配置目录与层序

选 **ADR 登记的最小 L3**，不用 Vite 文本替换或构建时配置注入。目录为 G，不新建 `~/.codepuppy/`，不继续把 `~/.config/opencode/` 当运行根；这与现有环境拓扑及 I-05 的 U 内四层布局一致。

旧 G4 的归一化后允许清单、实体复制/引用重写、出厂同名项排除、用户最后可用副本规则继续有效，见[旧设计 §4.7](../specs/upgrade-bootstrap-config/design.md#47-code-puppy-自有的引擎全局配置目录g4)。将其所有目标路径改为 G；若旧 `globalRoot/engine-global` 已存在有效导入记录，复制它和记录，不重新导入 standalone。否则从 `standaloneConfigDirectory` 按旧允许清单首次复制，**不带 providers/policies/plugins/mcp、依赖或 auth**；来源缺失也发布空导入记录。兼容该 G4 输入属于本次明确迁移要求，不做双向同步。

| 层序 | 本稿有效行为 |
| --- | --- |
| managed policies | 保留系统/MDM 的现行权威，不借产品改名换组织策略身份 |
| integrated / wellknown | Code Puppy 宿主不装载；wellknown 复用现有 I-13 处置，integrated 在唯一加载点归空 |
| G 的导入层 / 出厂层 / 目录条目 | 沿旧 G4 顺序；出厂策略先于用户/项目策略，导入层不能重开上游 provider/插件 |
| 用户最后可用副本 / 项目 / 内联 / managed settings | 沿旧 G4 与现行项目信任、托管策略顺序，不新加一份解析器或合成真源 |

`config/discovery.ts` 仅扩展原有「全局来源不能经项目上溯重入」：排除 G、旧 standalone 根及其配置文件的 canonical 别名；从旧根内部打开会话也不把它当项目全局内容。身份判定复用 FSUtil；不能只比字符串。`core/src/config.ts` 只在配置文档组装点隔离 integrated，缺少 Code Puppy bootstrap 的普通宿主保持其原行为。两处业务判定复用旧 G4 规定的自有 `codepuppy-isolation.ts`；该文件尚未存在，由本片明确新增，不假称已有可调用能力。

`codepuppy-explicit.json` 的合成读方在 G4 接入时退役，新根只清掉该生成物；禁止在旧共享 userData 里删除文件。I-05 的包账本可以向 G4 提供出厂投影输入，不能恢复「把用户配置与出厂层拼成唯一用户真源」的旧做法。

### 4.5 I-46 余项：关闭 guarded Console 与 models fetch

在 `core/src/plugin/internal.ts` 的 `PluginInternal.list` 中、内置 generation 构造及 effect 激活**之前**，有合法 Code Puppy bootstrap 时从内置候选中过滤 `OpencodePlugin.id`（`opencode.provider.opencode`）。无 bootstrap 的上游宿主原样。**`guarded` 集合不改**：policy 仍不可移除，Console 在上游宿主仍受保护；不存在的 Console 在 Code Puppy 下无需靠配置 remove 例外处理。过滤只针对该 ID，不影响 `opencode.config.provider`、`opencode.provider.dynamic` 或插件系统本身。

沿 S10 保留空 `modelsSnapshot: "{}"` 和 32 项移除清单；Code Puppy 的 `engine.modelsFetch` / `start().models.fetch` 固定 `false`。`OPENCODE_DISABLE_MODELS_FETCH` 只保留上游宿主的含义，在桌面宿主设为 `false/0` 也不能恢复已获准移除的 models.dev 来源；Code Puppy 平台/BYOK/自定义节点目录刷新完全照旧。该开关不控制 Code Puppy 的目录刷新，不新增替代开关。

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
  outcome: "copied" | "empty" | "existing-target" | "explicit-database"
  files: string[]              // 已发布的相对路径；不带内容/密钥/令牌
}
```

必填、无额外键；v/片名/环境/目标与本次不符不算完成。目录 0700、文件 0600（Windows 用本用户目录权限），沿 `ext-atomic-fs.ts` 的 `writeFileAtomicSync`：同目录临时文件→fsync→rename→父目录同步，平台按该原语能力执行。marker 在内容校验与发布完成后最后写入；marker 自身及暂存树加入 CF/C1 相应保护。

拿新 U 单实例锁后，在首个 store/credential reader 与 sidecar 前做复制。新 U 的锁不要求上游退出；源以只读句柄访问，复制前后核对普通文件身份/大小/时间，变化就重取该文件，不把半次写入当完整文件。符号链接解析后只允许来源树内实体，越界/损坏保留来源并记录，绝不沿链接写源或目标；目录不保留可指回源的链接。安全相关条目无法取得稳定副本时，沿既有启动恢复错误路径结束本次迁移，不偷偷空库启动或回共享根。

暂存与 manifest/journal 都在 `U/state/migrations/`。先记录待发布清单再逐项发布；启动消费者等本片 marker 落盘后才读。新目标既有条目优先，不覆盖；来源冲突副本留在本片保留区并写收据，不能把冲突内容扔掉。崩溃后只清理/续做 journal 明确属于本次的暂存和发布项；缺 marker 不能据此覆盖已经使用过的目标。copy 完成、marker 未写时，凭 manifest 的路径+摘要核对后补 marker；marker 已在则不再读来源。旧 naming journal 不作为新位置的 undo 权威，未完成的旧 journal 只保留并沿现有恢复读方呈现，不能自动回滚到共享源路径。

### 5.2 会话 SQLite：备份 API，目标 checkpoint，绝不裸拷三文件

迁库源为旧规则实际选中的同渠道 DB（打包 prod/beta 历史上都为 `Bdata/opencode/opencode.db`；未打包为旧分支后缀库）。仅在 §4.2 证明这是存量 Code Puppy 安装、无有效本片 marker 且新默认目标尚未被使用时首拷。旧 `.db` 不存在但有 `-wal/-shm` 残件属于恢复错误，不能记 `empty`；三者都不存在才由新引擎正常建库。

1. 使用 Electron 内置 `node:sqlite` 的 `new DatabaseSync(source, {readOnly: true})`，`BEGIN` 后先读取实际表/水位/行数以固定读快照，再 `await backup(sourceConnection, stagingDb)`，核对结束才结束该读事务；不加 `immutable=1`，不对源执行迁移/UPDATE/DELETE/checkpoint，不把源 `-wal/-shm` 作为普通文件复制。SQLite 备份 API 在一致快照内包含已提交 WAL 页；上游仍可运行。读连接所需的 SQLite WAL/共享内存协调不等于接管源文件的生命周期，应用不得自行删改源日志。API 缺失/源无法读时返回真实错误，不回退裸 `copyFile`。
2. 在**目标暂存库**验证 `integrity_check=ok`、迁移水位和会话/消息/part 等真实 schema 中的行数/ID；这些值从同一固定源读事务取得，不能在活源上用两个不同时间点的 COUNT 当一致性证据。不凭模型/provider 字段猜测会话归属，不重写会话 ID。
3. 完整快照保留所有历史表，包括已有 credential/KV；复制不等于准许其激活。旧磁盘 `auth.json` 永不带入 D，Console/integrated/wellknown 读方由 §4.4–4.5 关闭。MCP 的合法 OAuth credential 继续存在，不得为移除上游登录而整表清空（`core/src/mcp/index.ts:234,346` 同样使用 Credential）。
4. 在暂存库连接上执行 `PRAGMA wal_checkpoint(TRUNCATE)`；要求 `busy=0` 且 WAL 页全部 checkpoint（非 WAL 的 `log=checkpointed=-1` 也有效）。关闭全部暂存连接并重新验证可独立打开；不发布非空的目标 WAL，不混入源 SHM。仅清理自己暂存的零长 WAL/SHM，绝不清理源的。原始一致快照另留 `U/state/backups/sovereignty-import.db`，不受普通备份轮转删掉。
5. fsync 暂存库，确认最终目标不存在，原子发布到 D；若目标已被使用，保留它与旧源，不覆盖。发布后在目标上执行现有 naming 和 DB 安全带预检（需前进时先备份），然后写 marker、启动引擎。新目标以后由引擎正常创建自己的 WAL/SHM。

复制/校验/磁盘满/目标冲突/进程崩溃均不改来源；失败留下可恢复的暂存信息，沿现有错误/Recovery 通道报告文件与阶段，不新加一次确认、导入向导或固定等待。再次启动可续做；任何失败都不能当 `empty` 成功。源在快照之后新增的提交仍在源库，这是分叉点以后上游的数据，不自动追尾同步。

**DB 外的数据**也不能因换 Global 根消失：同一 engine-data 片按 §5.1 复制旧 D 下的 `artifacts/`、`plan/`、`snapshot/`、`tool-output/`、`shell/`、`codepuppy-tool-policy/` 到新 D 同名位置，后者仍由 CF-11 拒写保护（实际读方为 `core/src/artifact.ts:216`、`plugin/plan.ts:31`、`snapshot.ts:96`、`tool-output.ts:16`、`shell.ts:35`、`ext/src/policy/resolver.ts:330`）。不复制 log、repos 缓存、可执行缓存、锁或其他 auth 文件；缓存正常重建，所有来源仍保留。若实际会话仍需 `opencode-next.db` 的既有转换，给该库也做同样的 SQLite 快照放入新 D，沿现有 V1Migration 转换，不裸拷/另写转换器。项目目录（包括历史建在旧 `worktree/` 下的 Git 工作树）是用户工作区身份，不在本票搬家或改写 project/session 的目录字段；历史消息中的绝对输出路径也不做全文替换。新产物走新 D，历史引用仍可读取未删除的源文件。

## 6. 架构落点与接缝登记

沿[模块图](../architecture/modules.md)及[约束 K1/K2](../architecture/constraints.md)：main 拥有路径和迁移 IO；util 自有 bootstrap 只校验/传递；core 只读宿主决定；ext 消费路径，不反向 import Electron main。没有新包、新依赖、影子 DB 或第二套配置解析器。

| 边界 | 唯一权威 / 实现片必须同步的消费方 |
| --- | --- |
| 桌面身份与复制白名单 | `user-data-layout.ts` 的名字、现有渠道判定、打包身份；index 在延迟 store 前切根。新增迁移逻辑留在 ui-mac main |
| 引擎存储 | `engine-paths.ts` 一次派生；bootstrap、db-safety、清理/恢复、process-fence、凭据检查消费同一结果；保留 ext XDG 镜像的既有守卫，不扩张 K2 偏离 |
| G4 | 自有 `codepuppy-isolation.ts` + 已定 `codepuppy-document-check.ts`（均需实现）；复用上游 Normalize/Info/FSUtil，禁止手写另一套 schema |
| 新增精确 L3 | `packages/core/src/config/discovery.ts`：旧全局别名排除；`packages/core/src/config.ts`：integrated 隔离（已有接管面）；`packages/core/src/plugin/internal.ts`：宿主内置 Console 过滤 |
| 不增加的 L3 | util/global、server/routes、provider/opencode、wellknown、上游 desktop 均不为本稿改写；不改变 Session 执行或 v1/v2 入口 |

实现片须在 ADR-047 的精确接管面与 north-star 登记这三个配置/插件边界，并在 authority registry 登记 `engine-data-config-sovereignty`；Console 扩充 S10 既有 `upstream-model-sources-not-loaded`。登记必须带宿主条件、上游升级探针、反向臂、归属 `ui-mac runtime/config` 和 §9 的回退边界；不只改 allowlist 让 guard 变绿。

不选：整目录 rename/软链旧根（会接管上游）；构建期替换（源码/产物分裂）；只改 `database.path` 或外层 Global（P-05/P-07 漏洞）；直接删 guarded Console（破坏上游宿主）；恢复共享根双写（两份 DB 不能无损自动合并）；新建 `~/.codepuppy`（新增第三套宿主真源）。

## 8. 并行切片交接与验收契约

以下是派发书要求的最小并行边界，具体文件内步骤由实现者的执行计划持有；不另立 live 状态表。

| 产出方 | 产出 / 消费契约 | 开工与集成依赖 |
| --- | --- | --- |
| A：桌面复制与共享路径 | §4.1–4.2、§5.1；拥有 U 身份、layout 路径、marker、bootstrap v2 共享改动 | 可先做；先交共享契约，B/C 不另改同一版形状。只在新 U 操作旧 naming 副本 |
| B：引擎数据与迁库 | §4.3、§5.2；拥有 EngineStoragePaths、Global/XDG、DB 安全带/围栏一组切换 | 可先写隔离用例；接入依赖 A 的 v2 契约；**根/Global/W4/安全带同片接线**，不发布半套 |
| C：G4 | §4.4；配置导入/最后可用副本/两处 L3 | 可与 B 并行；消费 A 路径，集成时消费 B 已独立的数据根 |
| D：I-46 余项 | §4.5；Console L3 与 models fetch 常量 | 基于 S10 `e772ea4d47` 可独立开工；与 C 共用 bootstrap 宿主条件；不能把 S10 当 Console 已完成 |
| I-05 消费方 | §4.1 U 内四层、G、迁移收据及 CF/C1；字段转换由它拥有 | 不阻塞 A/B/D；布局实现不得删除旧共享来源，或把 B 的引擎根纳入宿主 state 整棵拒写 |

### 风险矩阵

| 风险 | 后果 | 本稿的消解 / 验收 |
| --- | --- | --- |
| 上游与 Code Puppy 同时在旧根留下内容 | 串库、误删上游数据 | 产品痕迹门槛、有限白名单、源只读；允许上游继续运行；快照后各自写入 |
| 崩溃或目标已有新数据 | 重复导入覆盖新会话 | manifest→发布→marker；目标优先、冲突字节保留；每个窗口杀进程后重启验证 |
| WAL 尾部、SHM 或进程未关闭 | 丢最后一次用户消息/损坏 | SQLite backup 包含 WAL；目标 checkpoint 后独立打开；源 WAL 不移动不删除 |
| Global/XDG/Seatbelt/备份目标不一致 | 引擎越界写或空库启动 | 两层 Global 与 main 有效目标逐项对账；真实围栏写 D/WAL 成功、写旧根失败 |
| 加密文件换根后读不出 | 丢登录/BYOK 或误要求重登 | OS 密钥身份不变、存量密文探针；失败保留来源与副本，不重建覆盖 |
| G4 别名重入、Console 偷带配置/模型 | 上游配置或免费模型回来 | 三处精确 L3、host/no-host 双臂；policy 始终不可关闭 |
| I-05 删除旧根或保护范围冲突 | 数据丢失、SQLite 被 CF 拒写 | 本稿迁移保留契约优先；宿主 state 与引擎 D/C/S 分开 |

### 红/绿判据（给执行计划落成现有测试文件内用例）

| 判据 | 绿 | 必须能变红的反向臂 |
| --- | --- | --- |
| V1 身份/共存 | 三系统三渠道的 U 精确匹配；纯上游目录不导入；混装源白名单副本可用，源内容及上游钥匙串不变；未知文件/浏览器 profile 未复制 | 恢复旧 APP_IDS 或整树复制，至少一项失败 |
| V2 幂等/崩溃 | 暂存前/发布中/marker 前后中断再启；目标后写值不被覆盖、冲突副本还在、源无丢失 | 只以目录存在作完成、或重复覆盖目标即失败 |
| V3 真实会话 + WAL | 从既有真引擎用例生成实际 schema 和会话，保持写连接、关闭自动 checkpoint，另提交尾消息；复制后原 ID/尾消息可读；源继续写，新库不串入；完整性与水位正确 | 裸复制主 `.db` 或 `immutable=1` 后尾消息缺失；只测 API 返回成功不算通过 |
| V4 路径/围栏 | `engine-paths`、外/内 Global、Flock、ext、备份/恢复/清空均指向有效根；新根 DB/WAL/log/锁可写；未额外授权为工作区的旧根及别名无默认写权限；respawn 不叠路径；既有 artifact/plan/工具策略可读 | 只改外层或只改 DB 路径、W4 恢复旧值、漏复制 DB 外持久内容任一项即失败 |
| V5 凭据/配置 | 旧共享 `auth.json` 存在仍能启动且文件不变；新 D 无该文件；G4 过滤规范旧键/链接、旧全局别名不重入，坏用户配置保留最后可用副本 | 恢复旧拒启参数、恢复 integrated 或去别名排除即失败 |
| V6 I-46 | 真引擎 `/api/plugin` 无 Console 及 S10 移除项；平台/BYOK/自定义节点可用，models fetch 环境反值也不访问 models.dev；policy 仍不可移除 | 去宿主 Console 过滤，Console 回来；去 fetch 常量，反值恢复联网；无 bootstrap 宿主仍保持原内置行为 |
| V7 降级/再升级 | 新旧根各写一条会话/草稿，换回旧读方再回新读方，两份数据与备份都在，marker 不让旧快照覆盖新数据 | 回滚时把新 DB 复制覆盖旧库，或再升级重新导入即失败 |
| V8 四层交界 | I-05 把新 U 副本转换至 settings/config/credentials/state/cache；引擎 D 仍可写，G/配置/凭据仍受 CF/C1 保护 | 把宿主 state 与引擎 D 合并后整棵拒写或清理旧共享来源即失败 |

优先扩展现有 `engine-paths`、`db-safety`、`process-fence-profile`、`engine-legacy-credentials`、`codepuppy-config-injection`、`engine-server-options`、配置发现/加载与 sidecar host 用例，不建票号测试文件。新迁移模块可有同模块测试。夹具来自这些真实入口产生的 SQLite/schema、现有 store writer 与 G4 的真实 JSONC 样本，记录来源，不手写另一个系统的伪格式。

实现者按三层规则迭代改动用例、每步相关文件一次、交回前相关集合一次；规模/时序 sweep 与整项目测试不在本片。Electron `node:sqlite` 例须在实际 Electron 执行，Bun 的 sqlite 不能代签。`affected-tests --list` 报 scope，必要的磁盘读取用 literal/import 或 `.gate-tests.reads` 保持可选中。正式打包 Windows、Linux 后端与 macOS 真围栏证据由对应执行者提交，P-12 不代替这些验收。

## 9. 回退与零数据丢失的含义

**保留字节与可恢复会话，不承诺旧版本自动显示新版本所有写入。**旧二进制不认识新路径，revert 后会回到它原来的桌面根/会话库；迁移前的源和原始一致快照都保留，新版产生的会话、草稿、配置与密文继续完整留在新根。再升级只读新根，不覆盖或重新拷贝旧根。旧版期间新增的数据继续保留在旧根，不自动合并回新库。

回退前关闭 Code Puppy 自己的 sidecar 与 SQLite 连接；不关闭上游 OpenCode，不改它的文件或钥匙串。回退程序不得把快照覆盖到旧共享 `.db`、搬回新 WAL/SHM、删新目录或重置 marker。旧版也不得被当作“会继续同步新根”的承诺；若要求两边分叉后的全部会话在任意旧版本实时可见，需要另一份合并/兼容契约，本稿不声称已实现。

迁移中回退：未完成目标仅由自己的 manifest 续做/清理，源照旧；已发布目标保留。G4/S10/路径切片的代码可各自 revert，但实际发回旧根的版本必须按上一段整体数据语义验证，不能把“代码 revert 成功”当作数据已回灌。

## 10. 裁决与交接

| 冻结决定 | 依据 |
| --- | --- |
| R1 复用 `com.tide.codepuppy[.beta/.dev]` 作桌面数据 ID；不换 bundle/密钥身份 | P-01/P-02；用户要求与上游共存 |
| R2 有限复制、marker-last、源保留；共享历史无法伪造逐行产品归属 | P-02/P-03；本次明确迁移与零数据损失要求 |
| R3 XDG 投影加完整外层 Global；不新增 server/routes L3 | P-04/P-05；内部 Global 默认须与外层一致 |
| R4 SQLite backup 读 WAL，checkpoint 只作用目标 | P-08/P-12；目标独立验证，不裸拷日志 |
| R5 G4 位于 U/state/engine/engine-global，采用 discovery/config 最小 L3 | 旧 G4 的允许清单/层序保留，取代其 R17 目录及数据不动条款 |
| R6 Console 在内置候选处排除，guarded policy 不动，桌面 models fetch 固定关闭 | P-10/P-11；消费 S10 已交付部分 |
| R7 降级保留两边分叉，不反向覆盖共享库 | §9；数据迁移的明确回退范围 |

**跨 lane 已见冲突**：[I-05 相邻设计 `eb6e97c656` §4.1/§10 R1](https://github.com/impharaon/alpha-code/blob/eb6e97c6562086b87d6ab450e69a00d1a59967e1/docs/specs/plugin-package-v2-and-config-4layer/design.md) 是 `draft`，提出不迁移、删除旧用户数据且自身注明需 owner 确认；其 §4.1 又把引擎数据写为“不动”，§4.5 保留合成显式配置。这三点不作为本稿输入。本次派发已经明确授权复制迁移与源保留，编排器应把本稿 §4.1/§4.3/§4.4/§9 回填该稿相应边界，不再问一次同样的迁移许可；I-05 自己范围内未获准的破坏性清理不能顺带生效。这里只记录冲突，不修改他 lane 文档。

独立审查记录为空；作者所做的是事实核验与文档结构检查，不是自己的独立 review。编排器送审本稿与 S10 增量的边界：特别核对共享来源只读、WAL 快照、双层 Global、I-05 保护范围、guarded policy 不变及 §9 的承诺限度。通过后由编排器记录轮次/SHA/结论，再把本稿确切版本交给实现者。

作者验证收据（2026-11-30）：P-12 两次 Electron 能力探针退出 0；自动索引 `--check`、`git diff --check` 退出 0；`affected-tests --list` 退出 0，scope 原文 **`affected tests: 20 of 772 test files`**，不执行这些无生产代码变更的选择结果。按 alpha profile 对本 worktree 定点调用只读 `check-docs-contract`：退出 1，57 errors / 258 warnings，新设计文件的 finding 为 0；自动索引同步包含基线已存在元数据的变化，未改其来源正文。

**OPTIONAL（仅记录，不扩查/修复）**：契约检查的 57 项错误落在本票以外：`README.md` 缺 Project 链接；`docs/architecture/{2026-09-08-context-injection-registry,2026-09-17-memory-injection-seam,2026-09-24-cloud-vision-client-seam}.md` 的源码目标缺失；`docs/design/2026-11-12-error-message-lifetime/frame.html` 的模板变量被当链接，以及 `docs/design/create-upload-manifest-v1.plan.md` 的旧路径；`docs/evidence/2026-10-10-req229-230-visual/` 非标准角色根；`docs/specs/1662-opencode2/plan-{parity,project-config}.md`、`docs/specs/upstream-upgrade-readiness/plan-i{08,09}.md` 非标准文件名；`docs/README.md` 的两个跨仓 intent ID 未限定仓名。后两 ID 在原 HEAD 索引也已出现。本稿不把这些既有文档问题变成 I-45 的实施条件。

**交接**：依据版本见 §1；已核为 P-01–P-12（Codex，独立 review 待编排器）；已定勿重开为 R1–R7；下一步按 §8 分派，先统一 bootstrap v2 与路径，再集成数据/G4；遗留去向为 I-05 上述边界修订、实现 PR 的 ADR/registry 同步，以及真实打包验收。I-47 的单 Effect/内核抽取不构成本稿实施前提，也不在本稿设计或实施。
