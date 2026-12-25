---
id: RUNBOOK-alpha-code-uninstall
title: 卸载 Code Puppy 与数据残留清单(C16)
kind: runbook
status: active
summary: "卸载 Code Puppy 与数据残留清单(C16)"
---
# 卸载 Code Puppy 与数据残留清单(C16)

> 单一真源声明:本清单与 app 内「数据 ▸ 清除数据…」的清除引擎同源
> (`packages/ui-mac/src/main/data-clear.ts` 的 manifest/planClear)。改引擎清单必须同步本文档。
> 最后更新:2026-12-24（原生客户端一节）。

拖 app 进废纸篓**只删除应用本体**,不清除任何数据(macOS 无标准卸载 hook)。完整卸载 = 两步:

1. **先在 app 内清除数据**:菜单 **数据 ▸ 清除数据… ▸ 全部数据(为卸载做准备)**。
   会依次:提示先导出会话数据库 → 列出将删内容与体积、红色终确认（包含本应用独立引擎目录）→
   停止内嵌引擎 → 等待 `closePackagesStore()` 排空提交后动作并 checkpoint → 删除 → 退出应用。`index.ts` 在引擎启动前打开并恢复 `state/packages.db`，并向 `createDataClearAction` 注入同一实例的关闭函数。删除只读包树、运行树和连接器资源前会恢复节点写权限，软链目标保持不动。逐项结果留痕 main.log(`[c16-data-clear]`,日志目录最后删)。
2. **再把 Code Puppy.app 拖进废纸篓**。

本页用 `U` 表示本渠道桌面根：macOS prod 为 `~/Library/Application Support/com.tide.codepuppy`，beta/dev 分别追加 `.beta` / `.dev`；Windows/Linux 取 Electron 的 appData，再拼同一 ID。`D` 为 `($XDG_DATA_HOME || ~/.local/share)/codepuppy/<环境>/opencode`。G4 位于 `U/state/engine/engine-global`。旧 `ai.opencode.desktop*` 桌面根与独立 OpenCode 的 data/config 根是升级来源，清空不删除它们；来源保留和降级语义见 [S14 §9](../design/data-sovereignty-migration-i45.md#9-回退与零数据丢失的含义)。

## 原生客户端（0.4.0 起）

步骤相同：先用菜单 **数据 ▸ 清除数据…**，再把 Code Puppy.app 拖进废纸篓。原生客户端的数据与旧客户端分开存放，下面各节只讲旧客户端。

`N` 为 `com.tide.codepuppy.native`，测试版追加 `.beta`，开发版追加 `.dev`。

| 路径 | 内容 | 清除数据时 |
|---|---|---|
| `~/Library/Application Support/<N>/` | 设置、对话、凭证、自动化、扩展、日志与备份 | 清空 |
| `~/Library/WebKit/com.tide.codepuppy*/` | 应用里打开过的网页留下的数据 | 清空 |
| `~/Library/Caches/<N>/updates/` | 下载好、等待安装的新版本 | 保留，可以手动删 |
| 钥匙串里的 `com.tide.codepuppy.desktop` | 打开本机凭证的钥匙 | 保留；凭证删掉后它不再打开任何东西，可以手动删 |
| `~/.local/bin/codepuppy` | 在设置里装过的命令行工具 | 保留，可以手动删 |
| `~/Library/LaunchAgents/com.tide.codepuppy*.wake.*` | 到点打开应用的自动化登记 | 撤掉 |
| 你的项目文件 | | 从不触碰 |

## 残留路径清单(app 内清除各级覆盖范围)

### 「仅凭证」级(登出并删除密钥;会话数据保留)

| 路径 | 内容 |
|---|---|
| `<U>/credentials/auth.json` | 平台登录 token(safeStorage 加密) |
| `<U>/credentials/pkce.json` | 登录握手临时凭证(短命) |
| `<U>/credentials/byok-keys.json` | BYOK 密钥库(safeStorage 加密) |
| `<U>/credentials/secrets/` | 密钥文件通道(A6 {file:},0600) |
| `<U>/credentials/mcp/` | 连接器(MCP)密钥({file:} 通道) |
| `<U>/credentials/codepuppy.env` | 手写密钥 env 文件 |
| `<U>/credentials/packages/`、`<U>/credentials/connectors/` | 插件包密钥与官方连接器密文 |
| `<D>/auth.json` | 本应用独立引擎凭证存储 |
| `<D>/mcp-auth.json` | 本应用 MCP 服务登录令牌(OAuth access/refresh token 与客户端注册)，删除后需重新授权各连接器 |

### 「全部数据」级(为卸载做准备;含上表全部)

| 路径 | 内容 | 备注 |
|---|---|---|
| `<U>/` 的数据子项 | 设置(settings.json)、日志(logs/)、状态(state/)、缓存(cache/)、运行环境(runtimes/)等 | 保留三个 cleared 收据，删除其余本应用数据、暂存与备份 |
| `<U>/state/engine/` | 当前渠道安装物与主进程派生的引擎文件 | 随本渠道 U 清除；迁移收据保留 |
| `~/.opencode/` 内文件与历史链接 | 独立 OpenCode 的配置与保留来源 | 清空不修改或删除 |
| `<D>/` | 本应用会话数据库及 -wal/-shm、项目元数据、快照、plugin-data 与引擎凭证 | 随全部数据级清除，不涉及 standalone OpenCode |

全部数据级在第一次删除前，先原子写 `U/state/migrations/sovereignty-{user-data,engine-data,engine-config}-v1.json` 为 `outcome: cleared`。收据本身保留，即使删除中断，下次启动也不会从旧来源重新复制。G4、last-good、模型底表与 identity/behavior 随 U 的 state/engine 清除；原始迁库备份 `U/state/backups/sovereignty-import.db` 也在此级删除，请先导出需要保留的会话。

### 清除**不会**触碰的内容(如需清理须手动)

| 路径 | 说明 |
|---|---|
| 旧桌面根 `ai.opencode.desktop[.beta/.dev]`、旧 `$XDG_DATA_HOME/opencode` 与 standalone 配置根 | 迁移来源保留，清空和降级均不反向覆盖或删除它们 |
| 引擎独立 cache/state 根 | 不在 data-clear 删除清单内；可重建缓存与运行锁按各自生命周期处理 |
| 你的项目文件、各项目内 `.codepuppy/` 目录 | ADR-019 §4:项目级产物属用户项目(云任务 run 记录、项目偏好);清理=进各项目手删 `.codepuppy/` |
| `~/Library/Application Support/codepuppy-state/cas/` | 旧版共享 CAS；布局首启清理只删除当前渠道条目，确认 base 只剩 cas 或已空时才回收它。其他旧渠道仍有数据时保留 |
| `~/Library/Application Support/codepuppy-state/env/<其它环境>/` | 未升级旧渠道的来源；当前渠道的布局清理和 data-clear 不删除这些条目 |
| `~/.alpha/` | 已退休旧根；当前版本零读取、零迁移、零 dual-read，也不会替用户删除其中历史内容 |
| `~/.opencode/opencode.jsonc` | 独立 OpenCode 的配置与保留来源；当前 Code Puppy 不读写或清理 |
| `~/.opencode/` 内你自建的 skill/agent/command 等 | 用户内容红线,永不代删 |
| 钥匙串 safeStorage 密钥项 | macOS 管理的加密密钥(Electron safeStorage),无 API 可代删。加密文件删除后该项已无泄密面;要彻底清可打开「钥匙串访问」搜索 `alpha-code` 手动删除 |
| `/Applications/Code Puppy.app` | 应用本体,拖废纸篓 |

## 悬空引用:什么自动、什么必须手动

S14 之后，自动清理只处理当前 Code Puppy 真源与 `G/opencode.json` 导入副本。引用目标必须确证不存在，并且属于 U、当前环境根、D 或既有退休根守卫范围；只删对应的 `{file:}` 叶值或插件数组项，保留连接器条目、注释与其它内容。启动、重启及清除凭证使用同一清理；清除全部数据先写防回灌收据，再删除本产品数据。

`~/.opencode`、standalone XDG 配置与旧桌面根均不进入清理范围，其中的悬空引用不会阻止 Code Puppy 启动。相应文件如果仍由独立 OpenCode 使用，应在该产品中自行处理。有效产品配置遇到解析/读取错误或无法确认目标缺席时，保留内容并沿现有日志/启动失败入口报告；先修正该副本，再重启。

<details>
<summary>旧版行为记录（S14 前，当前操作范围以上文为准）</summary>

> **订正(2026-08-14,REQ-053 `#966`)**:上表原来那句「历史悬空引用需手动删除对应 `mcp.*` / `plugin[]` 条目」
> 写于产品还不会自动剥离的时候,今天**过宽**。但也**不能简单改成「无需手动」** —— 产品是按**两条轴**分流的
> (`engine-config-dangling.ts:188-242`),只看其中一条会在最需要这段文字的那个状态下给出错误指引。

**自动剥离(无需手动)** —— 必须**同时**满足两条:

1. **引用目标**解析后落在四个守卫根内:`~/Library/Application Support/alpha-code/`(userData)、
   当前环境 root(`codepuppy-state/env/<环境>/`)、引擎数据目录(`~/.local/share/opencode/` 或 `$XDG_DATA_HOME/opencode/`)、
   退休根 `~/.alpha/`;**且**
2. **该引用所在的配置文件**是 alpha 拥有的:`<当前环境 root>/codepuppy.jsonc`(恒),
   或 legacy `~/.opencode/opencode.jsonc` **且**该文件的顶层键全部 ∈ `$schema` / `mcp` / `plugin` / `agent` / `permission` / `command` / `provider`。

满足这两条的悬空 `mcp.<名>.environment/headers` 的 `{file:}` 值与 `plugin[]` 绝对路径条目,会在
**清除凭证 / 清除全部数据 / 每次开机 / 每次引擎重启**四个时机自动剥掉(只删那一个叶键或那一个数组元素,
连接器条目本身、注释、npm 包名 plugin 条目一律保留)。

**产品不代改(必须手动)** —— 下面四种情形产品**一个字节都不写**。其中前三种还会让开机
**直接拒绝启动**(弹「扩展安全状态无法确保」并退出;这是有意的 fail-closed:宁可不启动,也不进死循环。
唯一的例外是「XDG 用户配置**读不出**」—— 那一种只记警告,不拒启):

| 情形 | 为什么 | 你要做什么 |
|---|---|---|
| 引用写在 XDG 用户配置(`~/.config/opencode/opencode.jsonc` 或 `$XDG_CONFIG_HOME/opencode/*`)里 | 用户外来配置恒为只读,哪怕引用目标就在守卫根里也永不代改 | 手动删掉该 `mcp.*` / `plugin[]` 条目 |
| 引用写在 `~/.opencode/opencode.jsonc`,但该文件含 `theme` / `model` / `keybinds` / `share` 等**上面白名单之外的顶层键** | 判定为用户手写混入 ⇒ 整份文件所有权 bail-out、零剥离。**单独装过 opencode CLI 的机器几乎必然落进这一格** | 手动删掉该条目(或先把非 alpha 顶层键挪走) |
| 配置文件读不出(权限/IO 错误)、或 JSONC 解析失败(半截文件、非法语法) | 以残基底重写会抹掉未解析出的内容,比留着悬空引用更危险 ⇒ 该文件本轮零写入 | 先修好该文件的权限/语法,再重启 |
| **引用目标**落在四个守卫根**之外**(例如 `~/dev/myplugin/index.js`) | 那是你自己的路径,产品无权判定它「该不该在」 | 目标确实不要了就手动删掉该条目 |

</details>

## 复核(验收③:清除后残留归零)

「全部数据」清除并删除 app 本体后，D 不再包含本应用会话；U 只保留防回灌收据（删除失败项由逐项结果点名），不能再以「U 整目录不存在」作为成功标准。不要为使残留计数归零而删除迁移收据或升级来源。

保留项：三个 cleared 收据、升级来源、其它环境根、共享 CAS、各项目 `.codepuppy/`、退休根历史内容、用户自建内容、钥匙串项及不在清单内的外部路径。只有全部 channel 均卸载后，才按自己的保留需要清理共享 base。
