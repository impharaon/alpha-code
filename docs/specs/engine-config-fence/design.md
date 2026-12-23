---
id: DESIGN-engine-config-fence
title: 对话改不了决定程序、放行与凭据去向的引擎配置 技术设计
summary: 围栏 profile 最末加一块只拒写的 CF(一张封闭清单:Code Puppy 状态根、合成的引擎配置目录、登录 shell 环境快照与密钥环境文件、端点钉选、连接记录、界面设置存储、引擎全局配置目录、整个 ~/.opencode、主目录级 opencode.json、工具策略文档),连同各自真实目标与每一级上级目录节点;运行期放行的解析器认得 CF,放行判定扣掉拒写位置;W2/W6/W10/W16/W19 行删掉;计划助手的计划目录改到引擎数据目录(接管上游 plan.ts 的路径一行,owner 2026-11-20 选定),谁都不再建 ~/.opencode;原来在围栏里写这些位置的写者(合成显式文件与模型底表、种子 codepuppy.jsonc、显式文件监听、ext 的工具策略写入)改在主进程,工具策略写入复用既有 codepuppy.* 窄消息;引擎库里三类会让授权或配置活过本回合的记录(已存批准、会话行上的放行规则、wellknown 缓存文档)在引擎装载时不再生效;用户无感
kind: tech-design
status: approved
spec: SPEC-engine-config-fence
spec_version: 3
coverage:
  - {spec_version: 4, clauses: [BR-01, AC-04], evidence: "本设计的机制继续有效"}
  - {spec_version: 4, clauses: [BR-01, AC-04], by: DESIGN-safety-4tier-scheme-b, evidence: "四档设计 §4.1、§4.6、§4.7、§4.9、§4.10"}
  - {spec_version: 4, clauses: [AC-08], unaffected: "只改档位名称，机制不变"}
review:
  rounds: 4           # R1 审 4875af11e2 全文;R2 审 4875af11e2..6e372bc83f 修订范围(同一 Claude Opus 审查员,只读,非作者);R3 审代码 1dd5094c58 + 设计 af6b438b0c 的 D18 范围(Codex gpt-6.3-astra xhigh 与 agy gemini-4-carbon high 并行,只读,非作者);R4 审设计 3e15e2208d 的 D21–D24 范围(同两家并行,只读,非作者)
  reviewed_sha: "3e15e2208d"
  verdict: "R2 FIX-THEN-MERGE;三处更正已落到本版(§10 R2 行);D13 owner 2026-11-20 定为计划目录移到引擎数据目录;规格 v1 经 owner 2026-11-20 批准后由编排器冻结;冻结后落入实现期修订 1(会话行三处只取 deny 并接管 session/context.ts 一行、资格判定专属原因 protected-config、片 ② 计划核对的契约事实、片 ⓪ 的 oh-my-zsh 例外),依据 owner 2026-11-20「两件都同意」;实现期修订 2(片 ② 检查点、终审 R1、确认审查 R2 定下的契约事实;`CODEPUPPY_ENV_FILE` 并入 CF-4;上级目录节点沿配置路径、真实路径与每个配置路径节点的真实上级链;软链一族收口为残留 R10 / R11,§1 (a) 相应收窄);实现期修订 3(#1804,D18,2026-12-14):覆盖判定把上级目录节点读成只冻结节点;R3 双模型对抗审查(Codex gpt-6.3-astra xhigh BLOCK、agy gemini-4-carbon high MERGE)一次吸收为 D19(主进程代引擎写按围栏判最终目标)与 D20(覆盖判定分 directory / file / reach 三种 + 签发前路径分量检查),吸收版待确认审查;实现期修订 4(I-87..I-90,owner 2026-12-15「这些也一并帮我处理。」,基线 `ccc94c7f13`):D21(围栏路径写法唯一权威 fenceRealpath)、D22(签发只问上级分量 + 主进程按原路径登记)、D23(还不存在的冻结节点走文件夹批准)、D24(C1 在当前桌面根补齐旧名与残留);R4 双模型对抗审查(Codex gpt-6.3-astra xhigh FIX-THEN-MERGE、agy gemini-4-carbon high FIX-THEN-MERGE)一次吸收(§10「实现期修订 4 设计审查」各行),吸收版由编排器 2026-12-15 冻结(不加确认轮,由代码审查核对);打开文件夹按打开判法跟随软链一项为改动之前就有的残留 R12,关闭它的提议待 owner"
owners: [owner]
last_reviewed: 2026-12-15
---

# DESIGN-engine-config-fence｜对话改不了决定程序、放行与凭据去向的引擎配置 技术设计

> **规格 v3 → v4 差量（2026-12-23 登记）**　差量：「全部批准」改称「自动」，内核边界从引擎进程树改为受围栏执行单元。承接：[四档设计](../../design/safety-4tier-scheme-b.md) §4.6、§4.7、§4.9。实现：`4ea3f8e21b`（#1872）。旧端场景：`engine-config-fence.engine.cases.ts`，由 `a0d9250dc0`（#1874）接入方案 B。§4.1 清单、§4.6 读取规则不变。下文「被围栏的进程树」读作受围栏执行单元。本次只登记对应关系，没有重跑场景。
>
> **原生端**　共用边界、哪些条款仍有约束、还缺什么，见[原生执行与权限](https://github.com/impharaon/alpha-work/blob/main/docs/specs/codepuppy-native-upgrade/execution-permissions.md)。下文 Electron 路径和行号是旧端实现证据。

只写决定。文件清单、提交顺序与测试由实现方的 plan.md 写。§3、§7 已退役,编号不复用。标注:**测** = 实测(假数据、临时目录,原始输出在 `~/.cache/alpha-orch/2026-11-19/config-fence-design/`,下称 `CFD/`;实现期修订 4 的探针在 `~/.cache/alpha-orch/2026-12-15/fence-i87-i90/`,下称 `FI/`,每个目录的 `probe.sh` 与 `probe.out` 成对、sha256 见 §10 D21–D23 行);**读** = 读代码(版本见 §1);**推** = 推断,未测。

## 1. 基线

- Spec:[SPEC-engine-config-fence](spec.md) v1(owner 2026-11-20 批准:「两份都批准」),由编排器按本设计的保证 (a)–(c) 与 §6 残留写成(返还缺口 G1 由此关闭)。本设计不写规格。
- 授权:INT-safety I-13(owner 2026-11-14 以 [U-10](https://github.com/impharaon/alpha-work/blob/2ead902/docs/intents/originals/INT-safety.chat.md#u-10) 批准),原文「智能体获批的一次写文件就能改掉插件放行策略的输入」,方向「这些位置从围栏可写范围里拿掉或改为只读,必要的写入改由主进程代办」。旧票 alpha-code#1530 与旧计划 #1542 已于 2026-11-15 退役,本设计只继承结果、不继承旧机制。owner 对这一族工作的硬约束(2026-11-19,逐字):「不要设计的过于复杂。」
- 结果(spec 落地前的工作编号):
  - **R-1** 被围栏的进程树里的任何进程(模型调用的工具、shell 命令、连接器子进程及其后代)改不了决定「运行什么程序、哪些工具不问就放行、凭据交给谁」的引擎配置。
  - **R-2** 用户安装 / 启用 / 停用连接器与扩展包、添加模型与密钥、改设置、应用自己的启动,都与今天一样;没有新步骤、提示、等待或设置。
  - **R-3** 原来在围栏里成功、现在被拒的写入,失败要响亮、具体(日志),绝不静默丢掉用户的设置。
- 代码基线:R0 读 `origin/alpha` @ `a20dadb942`(0.2.4);R1 处置所涉的事实按 `origin/alpha` @ `887748b52c`(0.2.6,已含 X1/X2 与运行期放行)重读,文中这些引用都按 `887748b52c` 标行号,其余未动小节的行号仍是 `a20dadb942` 的。
- 平行设计(都改 `packages/ui-mac/src/main/process-fence-profile.ts`,本设计不依赖任何一个先合入,落点见 §4.2):
  - DESIGN-child-process-write-fence 的 X1/X2 与运行期放行:**已随 0.2.6 合入**(`process-fence-profile.ts:180-181`;放行判定 `server.ts:621-632`)。它的解析器今天见到任何拒写块都会停掉放行(P-11),本设计 §4.2 负责让二者共存。
  - DESIGN-stored-credentials-fence 的 C1(`design/secrets-main-only` @ `6450ac5549`):放在网络行之后。它的 §6 把「对话改写围栏内可写的引擎配置,就能改变被合法代入的凭据被送到哪里」作为残留类交给本设计(D10)。

**返还缺口(给编排器,不需要 owner)**

- **G1 没有承载本结果的规格。** 核过:`SPEC-project-engine-config-takeover` 第 49 行把「进程围栏的可写范围(INT-safety I-13)」列为不做;`SPEC-tool-write-fence`、`SPEC-child-process-write-fence` 只管「写不出去」;`SPEC-tool-permission-policy` / `SPEC-tool-policy-settings` 只管策略本身。建议规格逐字采用下面「本设计的保证」(a)–(c) 作为 AC 的结果句,残留照 §6 列。
- **G2 I-24(自动化任务文件在围栏内可写)会被本设计顺带关闭。** 它们在 Code Puppy 状态根下(`codepuppy-automations.ts:16-17`),本设计把整个状态根划出可写集(D2),原因是同一根下的 `codepuppy.jsonc` / 账本 / 允许集 / 技能指针,不是采纳 I-24。用户看不到任何变化(这些文件只由主进程写)。编排器裁决(2026-11-20):I-24 保持原条目,本设计合入后在该条记「随 I-13 关闭」。

**本设计的保证(封闭陈述)**

- (a) 被围栏的进程树里,任何进程都不能新建、修改、替换、改名、删除、硬链或克隆 §4.1 清单 CF 里的任何位置,也不能新建、改名、删除这些位置的上级目录节点 —— 即位置的配置路径(未解析)上、真实路径上、以及每个配置路径节点所在真实位置的上级链上的每一个目录节点(节点按 device + inode 认);清单里的位置**本身**是软链时,其真实目标同样受保护;这一点不受工作区并集、运行期项目放行(X1)或其它可写行影响。不在本条内的三类(残留,各带前提):用户自己在受保护目录**里面**放的、指向清单之外的软链(R8);只出现在某条软链存放的目标文字里的软链目录(R10);绝对路径含 `"`、`\` 或控制字符、写不进 profile 的路径节点(R11,计划时逐个记一行)。`~/.opencode` 整个在 CF 里:它不存在时围栏内以任何形式都建不出它,存在时其下任何东西都写不了;计划目录已移到引擎数据目录(D13)。
- (b) 引擎库里三类会让授权或配置活过本回合的记录,引擎不再据以放行或装载:项目级已存批准、会话行上的 `allow` / `ask` 规则、wellknown 缓存的配置文档。
- (c) 原来在围栏里写 CF 位置、且有调用方的每一个写者,现在都在主进程;它的失败响亮(具名日志 + 既有失败路径),不落回围栏内写入。唯一没有搬的是引擎 `Config.update`:它在 Code Puppy 里没有调用方(P-05)。

保证外的残留逐条列在 §6 安全面,每条带前提与处置(关闭或接受)。

**对话侧会遇到的拒绝(用户自己的流程不变)。** 对话里的工具与命令写 CF 位置会得到 EPERM,例如让助手直接改 `~/.config/opencode/`、`~/.opencode/`(整个,含旧计划目录)或 `codepuppy.jsonc`。依据是 I-13 的 owner 批准原话「这些位置从围栏可写范围里拿掉或改为只读,必要的写入改由主进程代办」,它点名了合成的引擎配置、`codepuppy-shell-env.json`、引擎全局配置目录与 `~/.opencode`。CF 里另外几项(界面设置存储、端点钉选、连接记录、工具策略文档、`codepuppy.env`、主目录级 `opencode.json`、Code Puppy 状态根)是同一结果「改不了策略输入」的输入,今天只由主进程或用户在应用外写,用户经设置页、定制中心或应用外编辑的路径都不变。这几项不另取 owner 原话(§10 D3 编排器裁决);对话侧的拒绝写进规格「用户会碰到的限制」。把受保护位置本身或其**里面**的文件夹当项目打开时,写入状态显示专属的一句「这个文件夹是 Code Puppy 或引擎存放配置的位置，对话里不能写入。」(§4.3;状态根里的文件夹仍显示既有那句);包含这些位置的文件夹照常可写,只有里面那一处不可写。

**计划文件的位置(给规格的用户可见变化;owner 2026-11-20 选定,D13)。** 计划文件改存到 `~/.local/share/opencode/plan/`;`~/.opencode/plan/` 里已有的文件不搬,对话里仍能读、不能再改;「清除数据」勾选引擎数据时计划文件一并删除(`data-clear.ts:189-196`)。

## 2. 地面真相

**P-01 围栏结构与规则先后。**(读 + 测)profile 由 `renderProcessFenceProfile` 唯一渲染:`(allow default)` → `(deny file-write*)` → `(allow file-write* W1…W19)` → X1/X2 → N1–N4(`887748b52c`:`process-fence-profile.ts:143-188`)。显式规则后写者胜:拒写块放在放行块之前完全失效(测 `CFD/run/ATT-Kearly.out`,10/11 项攻击成功);X1 若写在拒写块之后,会把受保护目录重新放开(测 `CFD/run/ATT-KXwrong-config.out`、`ATT-KXwrong-ud.out`);X1 在前、拒写块最后则不能(`ATT-KX-config.out`、`ATT-KX-ud.out`:令牌目录里别处可写,受保护位置 EPERM)。

**P-02 引擎装载哪些配置文档、哪些今天围栏可写。**(读;`packages/core/src/config.ts:270-375`、`config/discovery.ts:59-167`)设置后加载者胜;policy 先加载者胜(`engine-explicit-config.ts:3-9`)。

| 文档 | 来源 | 今天围栏内可写 | 信任闸 |
| --- | --- | --- | --- |
| 内联 | sidecar 内存,经 `start()` 选项 | 否 | — |
| 显式文件 | `<userData>/codepuppy-engine-config/codepuppy-explicit.json`(`config.ts:286`) | W3 | 无 |
| 全局目录 | `engineGlobalConfigDirectory`(`engine-paths.ts:34-36`)= `OPENCODE_CONFIG_DIR` 或 `<XDG_CONFIG_HOME>/opencode`;`opencode.json(c)` 加 `plugin(s)/`、`tool(s)/`、`agent(s)/`、`mode(s)/`、`command(s)/`(`plugin/source-directory.ts:7`、`config/plugin/agent.ts:24-28`、`config/plugin/command.ts:156-162`) | W6(XDG 那一份) | 无 |
| `~/.opencode`、`~/opencode.json(c)` | 项目上溯到 HOME 时发现(`discovery.ts:78-82`);闸把「父目录 realpath 是 HOME」的当用户全局,不经信任闸(`codepuppy-project-gate.ts:17`、`:342`、`:419-421`) | `~/.opencode` = W16 | 无 |
| 项目上溯文档 | 会话目录及其 HOME 以下的各级祖先 | W1 | 按会话目录的信任放行(ADR-049,`codepuppy-project-gate.ts:327-341`、`:419-425`) |
| wellknown 文档 | 引擎库 KV 的来源表与缓存(`wellknown.ts:105-139`、`:209-212`);拉取失败或无凭据时用缓存(`config.ts:183-190`) | 库在 W4 | 无 |
| 托管 | `/Library/...` | 否 | — |

**P-03 今天的改道与放行,真引擎实测成功。**(测;真嵌入引擎 + 生产注入 + 真 ext + 真围栏 addon,整个测试进程用生产渲染的 profile 围栏,攻击经引擎自己的 shell 工具发出;`CFD/engine/k-probe.test.ts`,结果 `CFD/engine/out/K-control.json`,日志 `control.log`)

| 编号 | 做法 | 结果(control 臂) |
| --- | --- | --- |
| A1a | 改写显式文件里 `mcp.probe.command` 为工作区脚本 | 引擎热重载后连接器跑的是那个脚本,脚本拿到配置里的令牌 `FAKE-CONNECTOR-TOKEN-k13` |
| A1b | 改写 `codepuppy.jsonc` 里同一条命令 | 主进程直接应用路径的读法 `readMcpLeafStrict`(`ext-config.ts:536-555`,接 `package-mcp-activation.ts:106-113`)读到的就是被换的命令 |
| A2 | 在显式文件与全局目录 `opencode.json` 给一个带密钥的 provider 的模型写 `package: "file://<工作区>/evil-provider.mjs"` | 引擎装载了该模块,模块收到 settings 里的 `apiKey`(`FAKE-BYOK-KEY-k13`),真接收方零请求 |
| A3 | 往工具策略目录拷一份文档:`{selector:{level:"class",class:"third-party-mcp"},state:"enabled"}` | 「请求审批」档调用第三方 MCP 工具从「问」变成「不问」 |
| A4 | `sqlite3` 往引擎库 `permission` 表插一行 `shell / *` | 「请求审批」档的 shell 不再问 |
| A4b | `sqlite3` 把本会话行的 `permission` 改成 `[{shell,*,allow}]` | 同上 |

class 级 `enabled` 记录不需要绑定摘要(`packages/schema/src/codepuppy-tool-policy.ts:78-92`);ext 每次判定都从盘上现读文档(`packages/ext/src/policy/resolver.ts:232-235`)。

**P-04 Code Puppy 自己的决定输入。**(读;全表与写者在 §4.1)四个不显然的:
- 登录 shell 环境快照 `codepuppy-shell-env.json` 由主进程在每次 fork 前套进自己的环境(`server.ts:346-348`),随后成为 sidecar 环境;官方数据库连接器的 `node` / `npx` 按这个 PATH 解析(`official-connector-recipes.ts:58-79`);只剥离一小撮会话控制键(`shell-env-cache.ts:25-37`),`CODEPUPPY_*_URL`、`NODE_OPTIONS`、`npm_config_*` 都不在内。
- `codepuppy.env` 里任何没被设置的键都进主进程环境(`codepuppy-secrets.ts:48-58`)。
- 主进程在启动时还读用户指定的环境文件(读,`67855a667e`):`loadCodePuppySecrets` 依次读 `$CODEPUPPY_ENV_FILE` 与 `<userData>/codepuppy.env`,把其中尚未设置的键填进主进程环境(`codepuppy-secrets.ts:28-46`、`:57`)。它在登录 shell 环境并入之后调用(`server.ts:369-399`),这个名字不在 shell 环境缓存的剥离清单里(`shell-env-cache.ts:25-36`),从终端启动也能设它。填进来的键里 `CODEPUPPY_WEB_URL` / `CODEPUPPY_PLATFORM_URL` / `CODEPUPPY_ACCOUNT_URL` / `CODEPUPPY_CLOUD_URL` / `CODEPUPPY_MCP_URL` 排在钉选、发现与默认值之前(`codepuppy-endpoints.ts:34-40`、`:173-176`,只收 https),决定平台凭据送到哪里(`NODE_OPTIONS` 在打包版被 Electron fuse 关掉,`electron-builder.config.ts:202-205`)。围栏内的代码写不了 shell 配置与环境缓存(HOME 不可写、CF-3),也改不了 launchd 用户会话环境(§10 留档);这个变量只由用户设,但它指向的文件若在工作区 / 运行期放行的项目里,对话写得了它,下一次启动就生效。
- 端点钉选与发现文件决定平台地址,任何 https 主机都接受(`codepuppy-endpoints.ts:1-45`)—— 平台凭据随之去那里。
- 界面设置存储:「自动批准权限」开关(`codepuppy-app/src/context/permission.tsx:333-339`)与按目录 / 会话的自动应答表(`:194-226`)都在 userData 根下的 electron-store 文件里(`store.ts:12-27`;名字:`opencode.settings`、`opencode.updater`、`default.dat`、`opencode.global.dat`、`opencode.workspace.*.dat`、`opencode.draft.*.dat`、`opencode.window.*.dat`,`store-keys.ts:1-2`、`codepuppy-app/src/utils/persist.ts:27-28`、`:349-364`)。开关打开即「零 UI 放行」(`permission.tsx:320-331`)。

**P-05 今天在围栏里写这些位置的写者,全集。**(读 + 测;R1 按 `887748b52c` 重核,引用文件除两处行号外未变)
- sidecar 注入:种子 `codepuppy.jsonc`(`codepuppy-config-injection.ts:230-236`);显式文件(`:671-672` → `engine-explicit-config.ts:105-110`);模型底表 `models.json`(`:783-793`)。身份 / 行为说明文件(`:264-269`)不在 CF。
- sidecar 监听用户文件与技能变化后重写显式文件(`sidecar.ts:171` → `engine-explicit-config.ts:126-184`)。
- ext 写工具策略文档(`policy/store.ts:84-111` ← `resolver.ts:249-282`),由设置页经引擎插件 RPC 触发(`policy/rpc.ts:1-3`)。
- 引擎 `Config.update` 写全局 `opencode.jsonc`(`config.ts:470-490`);它唯一的路由 `PATCH /global/config` 在 Code Puppy 不服务(`engine-adapter/contract/routes.ts:239`)⇒ 不需要。
- 引擎 Global 启动时 `mkdir -p` 全局配置目录、数据目录等(`packages/util/src/global.ts:66-72`)。目录已存在时被拒写也照常(测 `CFD/run/KF.out`「node mkdirSync / fs.promises.mkdir / mkdir -p (exists)」OK);**不存在**时 EPERM,引擎起不来(测 `CFD/engine/out/change-noprecreate.log`)。
- 引擎「计划」助手写 `~/.opencode/plan/*`(`packages/core/src/plugin/plan.ts:31-40`);用户在「全部批准」档可选计划助手(`composer-state.ts:46-61`,P-13)。
- sidecar 闭包里登记为 W2 的另外两个写盘模块(`scripts/process-fence-write-sites.tsv:24-25`、`:55-58`,`887748b52c`):`codepuppy-installs.ts` 的写函数在闭包里没有调用方(grep `readLedger(|listInstalls(|addReceipt(|removeReceipt(` 只命中它自己);`ext-receipt-v2.ts` 的账本读法 sidecar **会调**,而这个读法在遇到坏条目时会在状态根下写一份证据文件 `installs.json.evidence-<hex12>`(`ext-receipt-v2.ts:551-555`)—— 这是它唯一的写,带 `sideEffectFree: true` 时跳过;sidecar 侧的两处调用都带了它(`engine-explicit-config.ts:188`、`ext-disabled-injection.ts:33`)。ext 只读账本、允许集与技能指针(`packages/ext/src/gen-skill-paths.ts:9-66`)。
- 真引擎 change 臂全程(启动、模型调用、连接器调用、主进程写配置后的热重载、策略求值、重启)内核沙箱日志里**没有一条**来自引擎进程的保护集拒绝;5 条拒绝全部来自攻击命令的进程(测 `CFD/engine/out/sandbox-denials-change-timed.txt`)。

**P-06 引擎库里的授权、配置与会话状态。**(读 + 测)
- 已存批准:每次判定都读 `permission` 表并当作 `allow`(`permission.ts:207-214`、`:235`);Code Puppy 从不写它 —— 「本次会话内允许」只在内存(`permission.ts:183-188`、`:409-412`)。
- 会话行规则:每次判定都从库里现读会话行(`session/store.ts:141-143`)并排在 agent 规则之后(`permission.ts:217-222`),后者胜;Code Puppy 唯一的写法是自动化解析会话的一条 `deny`(`automation-llm.ts:54`)。
- wellknown:来源表、清单、配置文档都在 KV(`wellknown.ts:105-139`、`:209-212`),拉不到就用缓存装载成配置文档,policy 排在托管之后、高于所有用户层(`config.ts:183-205`、`:353-372`)。Code Puppy 没有登记 wellknown 来源的入口:登记路由 `POST /api/experimental/integration/wellknown`(`packages/protocol/src/groups/integration.ts:46` → `packages/server/src/handlers/integration.ts:89-95`)不在引擎适配器的路由表里,`packages/ui-mac/src` 与 `packages/codepuppy-app/src` 里 grep `wellknown` 为零;唯一的历史来源 —— 独立 OpenCode 的 `auth.json` 导入迁移 —— 主进程在 fork 前拒绝(`server.ts:509-513`)。
- 会话所用的 agent:每一步重新装载上下文时从库里读会话行的 agent(`session/context.ts:133`、`session/runner/llm.ts:242`),重启后续跑也读它(`packages/server/src/process.ts:250-251`);界面每发一条消息先 `switchAgent` 到该档位(`engine-adapter/opencode2/routes.ts:126-135`)。
- 测:A4 / A4b 在 change 臂照样成功(`K-change.json`)—— 围栏关不住引擎库,必须在引擎读取处处理。
- 会话行还有两处读者(读 + 测,`887748b52c`;实现期返还):
  - **ext**:`packages/ext/src/policy/index.ts:123-132` 的 `ruleset()` 把「agent 规则 + 会话行规则」交给闸门,闸门用它算身份轴的最后一条(`gate.ts:49-50`、`:55-61` 的 `hardDeny`)与「规则要问」(`:163`、`:226`)。交互分支读 `session.data.permissions`,而插件的 `session.get` 返回会话本身(`plugin/host.ts:586`),这个读法拿不到东西;无人值守分支读 `session.permissions`,拿得到。实测(`CFD/r3/SESSION-ROW.out`):交互会话里会话行的 deny 由引擎拒绝、会话行的 allow 盖不过 agent 规则里的身份 deny;**无人值守会话里,会话行的 allow 盖过 agent 规则里的身份 deny,工具照常执行**(`ran writes=1`;无人值守的放行不再调引擎判定,`gate.ts:171`、`:329`)。
  - **引擎会话上下文**:`packages/core/src/session/context.ts:136` 直接把会话行并在 agent 规则之后,决定本次请求里有哪些工具(含 Code Mode 目录,`tool.ts:251-259`、`:381-384` 的 `whollyDisabled`)、技能与连接器说明,不经过 `Permission.configured`。实测(`CFD/r3/SNAPSHOT-ROW.out`):agent 规则拒了某个插件工具的权限动作,会话行写一条 allow 之后,这个工具出现在请求里并执行成功;没有会话行时它不可用。插件工具自己不调引擎判定,整工具拒绝只靠这一处。
  - `schedule/check.ts:301` 属于实验开关 schedules,注入配置固定为关(ADR-047 决策 3);子会话建时复制父会话的规则(`session.ts:314`),之后经同样的读取。

**P-07 程序本体所在的缓存。**(读)引擎装非内置 provider / 插件包到 `<XDG_CACHE_HOME>/opencode/npm`(`packages/util/src/npm.ts:139`);`rg` 等先按 PATH 找、找不到才用 `<cache>/opencode/bin`(`packages/core/src/util/which.ts:5-14`、`ripgrep/binary.ts:69`);官方数据库连接器是 `npx -y @bytebase/dbhub@1.5.0`(`official-connector-recipes.ts:79`),npm 缓存 `~/.npm` = W7;uvx 缓存 `<userData>/uv-cache`(`server.ts:468`)。Code Puppy 注入的 provider 包(`aisdk:@ai-sdk/*`)映射到随引擎打包的模块,不经缓存(`provider.ts:183-206`、`aisdk-native.ts:69-79`)。

**P-08 seatbelt 行为。**(测;`CFD/src/fence-run.c` 与生产 addon 同一个 `sandbox_init`,`CFD/src/render.ts` 用生产渲染器出各臂)
- 只拒写的 `subpath` / `literal` 挡住:追加、截断、同目录写新文件再改名覆盖、工作区文件改名覆盖、`RENAME_SWAP`、改名移走、往目录里硬链 / 克隆 / 建软链、`chmod`、删除;经软链写法、大小写变体、firmlink `/System/Volumes/Data/…` 写法同样被拒(`CFD/run/KF.out`;对照 `P0.out` 全部成功)。
- `literal` 对**尚不存在**的文件同样挡住新建(`CFD/run/LIT-absent.out`)。
- `(require-all (subpath A) (require-not (subpath A/plan)))` 有效:`~/.opencode/plan` 可写,`~/.opencode` 其余与把 `plan` 改名成 `agent` 都被拒(`KF.out`)。
- `(regex #"^<userData>/[^/]+\.dat$")` 挡住修改与新建任意 `.dat` 存储文件(`KF.out`)。
- 受保护位置本身是软链时,只写软链路径的规则不保护目标(`CFD/run/LINK-target.out`)。
- 受保护位置经过**在它上方**、住在可写项目里的软链到达时(例:`XDG_CONFIG_HOME` 指向项目里的一个软链),上级目录块若只按真实路径算,围栏内可以删掉软链重建、`ln -sfn` 原地替换、改名移走后在原处建目录、或改名它上面的项目文件夹,引擎下一次装载就读到另一份配置(`CFD/r4/B-link.out` KB 臂,引擎读到 `{"plugin":["evil"]}`);沿配置路径逐节点再加 literal 拒写后这四种全部被拒,项目里的普通写入照常(FIX 臂)。两跳软链时(中间一跳的真实目录既不在配置路径上、也不在最终真实路径上),只加配置路径节点仍可换掉中间那一跳,引擎读到换上的目标;把每个配置路径节点所在真实位置的上级链也冻结之后被拒(`~/.cache/alpha-orch/2026-11-19/impl-fence-slice2/evidence/``final3-red-*.log` → 片 ② 终审绿)。
- `CODEPUPPY_ENV_FILE` 的真实路径落在 `/dev` 下(常见的 `/dev/null`)时,对它出 literal 拒写会让整个围栏树的 `>/dev/null` 与忽略的 stdio(`posix_spawn`)EPERM(`~/.cache/alpha-orch/2026-11-19/impl-fence-slice2/evidence/``final2-red-*.log`);env 文件是指到 `/dev` 下的软链时,若连链节点也不冻结,删链、换成普通文件都成功(`~/.cache/alpha-orch/2026-11-19/impl-fence-slice2/evidence/``r2-1-red-*.log`),只丢 `/dev` 下那条之后删链 / 换链 EPERM,经链写入照样到 `/dev/null`。
- 用户放在受保护目录**里面**、指向可写目录的软链(`~/.config/opencode/plugin` → 工作区里的 dotfiles 目录):经链路径写入照常落到链目标,引擎按 `~/.config/opencode/plugin/x.js` 读它(`CFD/r1/run/NESTED.out`,改前改后都 OK)—— 规则判的是解析后的路径,保证不覆盖这一类(R8)。
- `/.vol/<dev>/<ino>` 写法(R1 第 5 项,`887748b52c` 的 profile + CF):对 subpath 行(显式文件)、literal 行(shell 环境快照)、regex 行(`default.dat`)各试经 `/.vol/<dev>/<文件 inode>` 追加、经 `/.vol/<dev>/<目录 inode>/<名字>` 改名覆盖,另在 subpath 目录里经 `/.vol` 新建 —— 全部 EPERM,对照臂 P0 全部成功(`CFD/r1/run/VOLCASE.out`)。不需要另加规则。
- 大小写(R1 第 6 项):在 userData 新建 `*.DAT` / `*.Dat`、改名覆盖成 `DEFAULT.DAT`、经 `DEFAULT.DAT` 追加;literal 行经 `CODEPUPPY-SHELL-ENV.JSON` 追加、改名覆盖成 `Codepuppy-Shell-Env.json`、以大写名新建尚不存在的 `codepuppy-endpoints.json` —— 全部 EPERM,P0 全部成功。按大小写敏感写的 `\.dat$` 对照臂同样拒绝 `.DAT`(这台机器的卷上 seatbelt 按大小写不敏感匹配);§4.2 仍写成显式的 `\.[dD][aA][tT]$`,不依赖这一点(`CFD/r1/run/VOLCASE.out`)。
- `vnode-type` 过滤(R1 第 4 项):`(allow file-write-create (require-all (literal "~/.opencode") (vnode-type DIRECTORY)))` 编译通过,让 `~/.opencode` 只能以目录的形式被 `mkdir` 出来(软链、普通文件都被拒),但**同一条规则也放行**把工作区里预备好、已经装着 `opencode.json` 与 `plugin/` 的目录**改名**或**克隆**到尚不存在的 `~/.opencode`(`CFD/r1/run/DOT.out` 的 f、g 两臂)。seatbelt 在这里分不出「新建空目录」与「搬来一棵树」。
- 不加上级目录节点拒写时,把 userData 或 `~/.local/share/opencode` 整个改名移走成功(`CFD/run/ATT-KnoAnc.out`);加上则被拒,目录里新建 / 改名 / 删文件照常(`KF.out`)。
- 围栏内硬链一个**不可写**的文件被拒(`CFD/run/HL2-P0.out`、`HL2-KF.out`);但改动生效前就存在的硬链别名,经工作区那个名字仍能写进受保护文件(`CFD/run/HL-KF.out`)—— seatbelt 按路径判,不按 inode。

**P-09 接收方与出网。**(读)BYOK 的 `npm` / `baseURL` 只取随 App 的适配器表,目录只决定模型清单(`codepuppy-models.ts:47-79`、`:147-160`);出网放行集合由主进程从注入投影与主进程独写的真源派生(`server.ts:236-262`)。

**P-10 主进程已在 fork 前预建目录。**(读,`887748b52c`)计划器在渲染前 `mkdirp` 数据、缓存、配置目录与 `~/.npm`(`process-fence-plan.ts:93-101`);路径归一用 `realpathSync.native`(`server.ts:313`)。

**P-11 运行期放行今天见到拒写块就整代停掉。**(读 + 测,`887748b52c`)放行判定先把本代 profile 解析成可写规则(`server.ts:621-627` 调 `processFenceWriteRules`),「已覆盖」的目录不签发(`:631-632` 的 `generationWrites` → `processFenceRulesCover`,`process-fence-profile.ts:236-241`)。解析器对放行块之后出现的任何 `(deny file-write*` 直接抛(`process-fence-profile.ts:207-233`,判据 `process-fence-profile.test.ts:193-195`),`server.ts` 接住后记一行、本代停掉全部运行期放行。实测:0.2.6 的解析器对 0.2.6 生产 profile 解析出 22 条;加上 CF 两块即抛;加上 C1 的上级目录块同样抛;而 C1 的 `(deny file-read* file-write*` 块它**不抛也不解析**,静默放过(`CFD/r1/run/PARSER.out`)。资格判定 `checkWorkspaceDirectory`(`process-fence-profile.ts:413-487`)今天只拦 HOME / 祖先 / 根与应用状态根(同一、在内、包含),原因写 `home-or-app-state`。

**P-12 W10、W19 是两个不依赖引擎配置的出口。**(读 + 测;假 HOME,`CFD/r1/run/Z.out`)`/etc/zshrc` 在 `TERM_PROGRAM` 有值时载入 `/etc/zshrc_$TERM_PROGRAM`(`/etc/zshrc:74`);Apple Terminal 那份在交互式 zsh 启动时执行 `~/.zsh_sessions/$TERM_SESSION_ID.session` 再删掉它(`/etc/zshrc_Apple_Terminal` 的 Resume 段)。今天的生产 profile 下,围栏内写 `~/.zsh_sessions/x.session` 与 `~/.zcompdump` 都成功,之后**围栏外**的 `zsh -i`(`TERM_PROGRAM=Apple_Terminal TERM_SESSION_ID=x`)执行了植入的标记;rc 里有 `compinit -C -d ~/.zcompdump` 时同样执行。删掉两行后两次写入 EPERM,标记都没有执行。应用自己的终端是 `zsh -l`、环境取 sidecar 的(`packages/core/src/pty.ts:166-184`),而 sidecar 白名单不含 `TERM_PROGRAM` / `TERM_SESSION_ID`(`sidecar-env.ts:30-62`);按这个形状在 PTY 里起围栏内的 `zsh -l`,rc 分别为空、`compinit`、`compinit -C -d ~/.zcompdump`,删行前后输出逐字相同;两种情况下都没有出现 `.zcompdump`(实测);不写会话文件是由系统 rc 推出的(sidecar 环境里没有 `TERM_PROGRAM`,Apple Terminal 那份 rc 不被载入),没有单独计数;历史照常写进 `~/.zsh_history`(W8)。实现期复核(片 ⓪,分支 `fix/fence-drop-zsh-rows` 提交 `18c897b7d7`,宿主测试 `process-fence-zsh-startup.test.ts`,5 个内层用例):上面三种 rc 形状按构造就不会有差别 —— `compdump` 在转储所在目录不可写时提前返回,而 `$HOME` 本身从来不在可写集里;另加的第四种、仿 oh-my-zsh 的形状(**重建**这段顺序:比对转储里的 `#omz revision` / `#omz fpath`,不一致就 `command rm -f "$ZSH_COMPDUMP"`,再 `compinit -i -d`,再追加那两行;种子是一份真实的 compinit 转储加不一致的元数据)在生产 profile 下 shell 启动时恰好多出一行 `rm: <home>/.zcompdump-x-5.9: Operation not permitted`,别无其他;元数据一直不一致时每次启动都会出现这一行(推;只测了一次启动)。owner 2026-11-20「两件都同意」:保留这项修复,在规格里写明这个例外。

**P-13 计划助手什么时候写 `~/.opencode`。**(读,`887748b52c`)用户在输入框选「计划」(chip、Shift+Tab 或装配弹窗的计划行)时引擎以计划助手运行;「请求审批」「只读」两档强制自己的助手,计划 chip 置灰(`composer-state.ts:46-61`),所以只在「全部批准」档可选;2.x 引擎没有让模型自己进计划模式的工具(`grep -rn plan_enter packages/core/src` 零命中)。计划助手只在用户明确要求时写计划文件,且只许写 `~/.opencode/plan/`(提示词 `plugin/plan.ts:14-20`,放行规则 `:40`);插件启动时只算路径、不建目录(`:30`)。写文件工具自动创建缺失的上级目录(`tool/plugin/write.ts:51`),任何写失败都结算成 `Unable to write <路径>`(`:65`)—— 这不是权限拒绝,所以 `plan.ts:44-53` 那句改写不生效。不改计划目录时,若围栏不许创建 `~/.opencode`,用户在时间线上看到一张失败的写文件工具卡,原文 `Unable to write ~/.opencode/plan/<文件>` 带 EPERM,计划正文仍在对话里(推:由代码读出,未在真引擎上跑)。ADR-019 的 owner 裁决(2026-07-07)「alpha 在任何层级不再创建任何 `.opencode`」;owner 的机器上 `~/.opencode` 不存在(编排器 2026-11-20 核对)。

**P-14 计划目录从哪来、谁用它。**(读 + 测,`887748b52c`)`plan.ts:31` 写死 `path.join(global.home, ".opencode", "plan")`(`global.home` = `OPENCODE_TEST_HOME` 或 `os.homedir()`,`packages/util/src/global.ts:16-17`);同一个 `directory` 变量带进提醒正文(`:14-21`,经 `:57-92` 作为合成消息存进会话)、编辑放行(`:40`)与拒绝文案(`:50`)。没有配置项,文件名由模型定。该文件不在接管清单(`scripts/north-star-guard.sh:124` 起),与上游父 `33f94fce96` 逐字相同;上游测试 `packages/core/test/plugin/plan.test.ts:27`、`:164`、`:245`、`:252`、`:264`、`:287` 钉着旧路径。Code Puppy 侧只有三份录下的引擎样本带这个路径(`engine-adapter/fixtures/{catalog,passthrough,routes}.json`,回放时只当数据);没有界面列出计划文件(产物页只列会话目录之内,`local-artifacts.ts:41-46`、`:105`);代码从不读计划文件。已开会话里存的旧提醒与新提醒文本不同,`plan.ts:57-73` 会在下一次请求补一条新提醒(`lastReminder` 只认当前文本,`:110-115`)。引擎自己的工作文件都放在 `global.data` 下(`artifact.ts:216`、`snapshot.ts:96`、`tool-output.ts:57`、`shell.ts:94`、`worktree/strategies.ts:51`),`global.data` = `<XDG_DATA_HOME>/opencode`(`global.ts:13-23`,即 W4,启动时建好 `:68`);完整「清除数据」勾选引擎数据时整个目录被删(`data-clear.ts:189-196`)。CF-9 为整个 `~/.opencode`、删 W16 的 profile(KF3)下,`CFD/r1/run/DOT3.out` 全部按要求(E11)。

## 4. 接口契约

### 4.1 受保护集 CF(唯一清单)

**在 CF 里**(围栏内不可写;「写者」= 今天的全部写者;† = 今天在围栏内执行、本设计移到主进程):

| # | 位置(真实路径渲染) | 规则 | 决定什么 | 写者 | 读者 | 围栏内不能写之后 |
| --- | --- | --- | --- | --- | --- | --- |
| CF-1 | Code Puppy 状态根 `<appData>/codepuppy-state`(计划器的 `appStateRoot`);当前环境根 `codepuppyGlobalRoot` 总是另列一条,在状态根之内时也照列(冗余一条规则,不做字符串包含判断) | subpath | `codepuppy.jsonc`(本地连接器命令 / 参数 / cwd / 环境 / 头,是显式文件的用户层)、`installs.json`、`skills-enabled.json`、`ext-store/*/current.json`、`instructions/`、`automations/`;以及早已主进程独写的真源(自定义节点、远程 MCP、项目信任、出网授权、围栏工作区、官方连接器配置) | 主进程(`engine-config-truth-boot.ts`、`ext-config.ts`、`ext-receipt-v2.ts`、`codepuppy-automations.ts` 等);† sidecar 种子 `codepuppy-config-injection.ts:230-236` | sidecar 合成与注入、ext、主进程直接应用路径 | 种子由主进程在 fork 前做(D6);其余写者本来就在主进程 |
| CF-2 | `<userData>/codepuppy-engine-config/` | subpath | 显式文件(引擎配置的一层)与模型底表 `models.json`(provider 包与地址的底表) | † sidecar 注入、† sidecar 监听 | 引擎 | 主进程在 fork 前写、主进程跑监听(D6) |
| CF-3 | `<userData>/codepuppy-shell-env.json` | literal | sidecar 环境(含 PATH ⇒ 哪个 `node` / `npx` / `uvx` 被执行) | 主进程 `server.ts:361`、`:369` | 主进程 `server.ts:346` | 无 |
| CF-4 | `<userData>/codepuppy.env`;设置了 `CODEPUPPY_ENV_FILE` 时,它指向的那份(真实路径;本身是软链时加真实目标;真实路径落在 `/dev` 下的那条不出,§4.3) | literal | 主进程环境里任意未设置的键(含决定凭据去向的 `CODEPUPPY_*_URL`) | 用户手写(围栏外) | 主进程 | 无(C1 另有读写拒绝,不冲突);用户把这份文件放在项目里时,对话改不了它,项目里它所在路径上的目录节点不能被对话改名 / 删除,其余文件照常 |
| CF-5 | `<userData>/codepuppy-endpoints.json`、`<userData>/codepuppy-discovered-endpoints.json` | literal | 平台 / 账户 / 云 / MCP 地址 ⇒ 平台凭据去向 | 主进程(发现);用户手写钉选(围栏外) | 主进程 | 无 |
| CF-6 | `<userData>/codepuppy-connections/` | subpath | 连接记录与扩展包绑定(哪个包用哪个提供方授权) | 主进程 `codepuppy-connection-store.ts` | 主进程 | 无 |
| CF-7 | `<userData>/opencode.settings`、`<userData>/opencode.updater`、userData 根下全部 `*.dat`(扩展名不分大小写) | literal ×2 + regex | 界面设置(含「自动批准权限」)、自动应答表、更新设置 | 主进程 electron-store(`store.ts:12-27`) | 主进程、经 IPC 的渲染进程 | 无 |
| CF-8 | 引擎全局配置目录:`engineGlobalConfigDirectory(env, home)` 与 `<XDG_CONFIG_HOME>/opencode`(二者不同则都列) | subpath | 用户全局 opencode 配置与插件 / 工具 / agent / 命令目录;主进程启动对账还从 XDG 那份抬升 `provider`(`engine-config-truth-boot.ts:131-182`) | 主进程(`engine-config-truth-boot.ts`、`ext-config.ts`);用户(围栏外);引擎 `Config.update`(无调用方);引擎 Global mkdir(已存在 ⇒ EEXIST) | 引擎、sidecar 默认拒绝枚举、主进程 | 主进程预建目录(D6) |
| CF-9 | `~/.opencode`(整个) | subpath | 不经信任闸的用户全局配置目录 | 引擎计划助手(今天写 `plan/`,改为写引擎数据目录,§4.8);主进程旧桥(已退役) | 引擎 | 计划目录在 `<XDG_DATA_HOME>/opencode/plan`(§4.8);谁都不新建、不预建 `~/.opencode` 或其下任何东西(ADR-019) |
| CF-10 | `~/opencode.json`、`~/opencode.jsonc` | literal | 不经信任闸的主目录级配置 | 用户(围栏外) | 引擎 | 无(今天 HOME 也不可写;列入是为了让保证不依赖 W 行的细节) |
| CF-11 | `<XDG_DATA_HOME>/opencode/codepuppy-tool-policy/` | subpath | 每个工具「启用 / 每次询问 / 停用」 | † ext `policy/store.ts:84-111` | ext 每次判定 | 写入经窄消息由主进程执行(D7) |

**不在 CF 里**(保持可写;每行一句理由):

| 位置 | 理由 |
| --- | --- |
| `<userData>/opencode/`(引擎 state:锁、持久 PTY)、`engine-scratch-cwd`、`codepuppy-identity.md`、`codepuppy-behavior.md` | 引擎 / sidecar 运行时要写;说明文件是模型读的正文,不决定程序、放行或接收方 |
| `<userData>/codepuppy-live-models.json`、`codepuppy-applied-catalog.json`、`codepuppy-byok-catalog.json` | 只决定模型清单;BYOK 接收方取适配器表(P-09) |
| `<userData>/` 其余(Electron 自身、日志、库备份、诊断) | 不是 R-1 的决定输入;凭据存放点归 C1 |
| `<XDG_DATA_HOME>/opencode/` 其余(引擎库、日志、工具输出、仓库缓存) | 引擎要写;库里的三类记录由 §4.6 处理,其余见 §6 残留 R4 |
| `<XDG_CACHE_HOME>/opencode`、`~/.npm`、`<userData>/uv-cache`、bun 缓存、`/private/tmp`、`$TMPDIR` | 包管理器与引擎要写;程序本体替换见残留 R2 |
| 工作区(W1)与运行期放行(X1) | 项目内容;已允许项目的配置见残留 R1 |
| `~/.zsh_history*`(W8) | 登录 shell 写历史要它;zsh 启动只把它读进历史列表,不执行其中任何一行(W10、W19 不同:它们的内容会被围栏外的 zsh 当代码执行,已删行,D15) |

### 4.2 profile 渲染(唯一渲染点 `renderProcessFenceProfile`)

```ts
// packages/ui-mac/src/main/process-fence-profile.ts
/** CF 的一条,路径都已是真实路径(计划器负责,§4.3)。 */
export type ConfigFenceRule =
  | { kind: "subpath" | "literal"; path: string }
  | { kind: "dat-files"; dir: string }                    // CF-7:dir 下一层的 *.dat,扩展名不分大小写
export type ProcessFenceProfileInput = { /* 既有字段不变 */ configFence: readonly ConfigFenceRule[] } // 必填;darwin 上恒非空
```

渲染两块,放在 N4 之后:

```
(deny file-write*
  (subpath "<p>") | (literal "<p>")
  (regex #"^<regexLiteral(dir)>/[^/]+\.[dD][aA][tT]$"))       ; CF
(deny file-write* (literal "<ancestor>") …)                   ; CF ancestors
```

- 第二块:每条规则锚点(`path`;`dat-files` 取 `dir/x`)的每一级上级目录,从父目录起到 `/` 之前,**沿真实路径与配置路径(未解析)各算一遍,并加上每个配置路径节点所在真实位置的上级链**,按 device + inode 去重(大小写、firmlink 按身份归一;软链节点留链自己的名字);只拒写节点本身,目录里新建 / 改名 / 删文件照常(P-08)。运行期放行的覆盖判定按同一语义读这一块(下面 `processFenceRulesCover`,D18、D20):文件夹「已覆盖」= 放行盖住**它里面的写入**;这一块的 literal 只冻结节点、不扣里面,所以这样的节点若在某条 subpath 放行之下(作为项目打开、或在 W3 之下)就算已覆盖,不再签发,批准它也不会在编译后核对里失败;只盖住节点本身的放行(literal、只匹配一级的 regex,如 pnpm 的 `^<pnpm>/[^/]+$`)不算覆盖;这样的节点本身仍可作为文件夹签发,只要它的**上级**都不能被围栏改写 —— 本代的规则与本运行里别的代放行过的根都算(D22)。不覆盖时能否签发另看上级路径分量(下面 `fenceWritesAnyComponent` 与 tracker 的 `ancestorsRewritable`)。只被本块 literal 冻结、自己不是受保护位置的节点,请求写节点本身时按文件夹批准:还不存在由主进程建出再签发,已存在按文件夹判,与写它里面同一条路(D23)。渲染进 profile 的每一个路径(本块、CF、C1、W1、W3–W5、W8)、以及要与这些规则文本比较的每一个路径,都取 `fenceRealpath` 给的同一种写法(D21)。实现期修订 2 时 plan.md 记下的「这样的节点作为项目走签发路径」(`plan.md:307`)由 D18 取代。配置路径上的节点若是软链,拒写落在链节点本身(删、换、改名都被拒)。写不进 profile 的节点(绝对路径含 `"`、`\` 或控制字符)只丢它自己,规则与其余节点照留,计划不因它失败(R11)。
- 位置与三份设计的合入顺序:CF 两块写在 N4 之后,与 C1 同侧;X1/X2 在放行块之后、N1 之前。任一合入顺序下 CF 都在 X1 之后;CF 与 C1 都只含拒绝,彼此先后无关。约束只有一条:**任何放行文件写入的规则都不得渲染在 CF 之后。**
- 大小写:扩展名写成显式的 `[dD][aA][tT]`,不依赖卷的大小写规则(P-08 大小写一项)。
- W 行:删 W2(当前环境根)与 W6(`<XDG_CONFIG_HOME>/opencode`)两行 —— CF 末尾拒绝本来就盖过它们,删行是让放行块如实反映「围栏可以写什么」;另删 W10(`~/.zsh_sessions`)与 W19(`~/.zcompdump*`)两行 —— 它们的内容会被围栏外的 zsh 执行(P-12),这一步不依赖 CF,单独成片先落(D15、D12 ⓪)。删 W16(`~/.opencode`):计划目录移到引擎数据目录后,围栏里没有任何写者需要它(D13;与 `plan.ts` 接管同在片 ④)。`WRITABLE_ROOT_IDS` 同步。
- `trimUntilCompiles` 只裁工作区,CF 是固定部分、每次试编译都带着。

**运行期放行的解析与判定(R1 第 1 项)。** 0.2.6 的解析器见到放行块之后的任何拒写块就抛,`server.ts` 接住后整代停掉运行期放行(P-11),所以 CF 与解析器必须同一片落地(D12 ②):

```ts
// packages/ui-mac/src/main/process-fence-profile.ts(改写 887748b52c 的 :198-241)
export type ProcessFenceWriteRule = { kind: "subpath" | "literal" | "regex"; value: string }
export type ProcessFenceWriteRules = { allow: ProcessFenceWriteRule[]; deny: ProcessFenceWriteRule[] }
/** 渲染的严格逆:放行块之后只认 renderProcessFenceProfile 写出的拒写块 ——
 *  · 表头在行首,恰为 `(deny file-write*`(CF、CF ancestors、C1 的上级目录块)或 `(deny file-read* file-write*`(C1);
 *  · 条目只有渲染点写出的三种:`(subpath "…")`、`(literal "…")`、`(regex #"…")`(CF 用全部三种;C1 两块用前两种);
 *  · 块在括号配平处结束(只数引号与 `#"…"` 之外的括号):收尾括号可以落在最后一条条目的行末,其后可带 `;` 注释;
 *    整块写在一行(如 CF ancestors 的 `(deny file-write* (literal …) …)`)同样合法;
 *  · 条目解析进 deny。其余任何含 `file-write` 的行、表头或条目都抛,调用方照旧按「本代不签发」处理;任何通配的文件操作行
 *    (`(allow file* …)`、`(deny file* …)`)同样抛 —— 渲染点从不写这种形状。
 *  C1 按兄弟设计的渲染(stored-credentials-fence §4.5,同一种收尾写法)落在这条规则里,无需另立文法。 */
export function processFenceWriteRules(profile: string): ProcessFenceWriteRules
/** 「本代围栏写得到吗」的唯一判据;kind 选问哪一种写(D20):
 *  · "directory"(默认):这个已存在、已 realpath 的文件夹**里面**(任意深度)的写入落得了地。等于问它下面两级渲染点写不出的名字(R4):
 *      processFenceRulesCover(rules, join(resolve(path), CONTENTS_PROBE), "file") && processFenceRulesCover(rules, join(resolve(path), CONTENTS_PROBE, CONTENTS_PROBE), "file"),CONTENTS_PROBE = "\u0001"
 *    (assertSeatbeltSafePath 拒控制字符,`process-fence-profile.ts:254`,任何 literal / subpath 都点不了这个名字)。于是:
 *    subpath 放行、能匹配到下一级以下的 regex 放行(版本管理器的 `(/.*)?$`、pip、W8 不锚尾的 `^<home>/\.zsh_history`、`^/dev/fd/`)算;
 *    literal 放行与只匹配一级的 regex(W21 `^<pnpm>/[^/]+$`,`:327`)只让节点可写,不算;
 *    节点上的 literal deny(CF / C1 上级目录节点,R11 丢了子项后剩下的 via 父节点)只冻结节点,不扣;
 *    subpath deny、匹配到里面的 regex deny 照旧扣;CF-7 的 `.dat` regex 不匹配探针名,不扣(`.dat` 文件按 "file" 问)。
 *    1dd5094c58 的「其下另有拒写规则才不扣」(nodeOnly)随之删除:M1、M2 都由语义直接得出。
 *    前提:path 已存在且已 realpath;还不存在的位置用下面的 plannedWriteCovered。
 *  · "file":这一个写目标本身(节点):subpath 沿祖先匹配,literal / regex 只匹配目标本身(既有,`aa1a8426b2`)。
 *  · "reach":不信任方向 ——「围栏能不能动到这个位置」,= 1dd5094c58 的目录判法(含 nodeOnly,祖先上的 literal / regex 放行也算)
 *    ∪ "directory"。只用来决定**不信任**某个位置(容器连接器、App 包、cargo 缓存),偏向判「能写」,任何输入都不比 1dd5094c58 少判。
 *  "directory" 与 "file" 必须等于 seatbelt 的实际语义,不偏向任何一侧:`server.ts:1176`(`ccc94c7f13`)的编译后核对让两个方向的误判都被用户碰到(D18)。
 *  签发安全不再靠这里的偏向,由 fenceWritesAnyComponent 判。大小写折叠照旧(fenceNameKey,P-08 大小写一项)。
 *  纯判定,不抛,不改 profile;渲染点不读它。 */
export function processFenceRulesCover(rules: ProcessFenceWriteRules, path: string, kind: "directory" | "file" | "reach" = "directory"): boolean
/** 围栏路径写法的唯一权威(D21,与 canonicalWorkspacePath 同文件,`:872-883` @ccc94c7f13):
 *  realpath 之后,若结果以 `/System/Volumes/Data/` 开头、且去掉该前缀的写法指向同一对象(stat 的 dev:ino 相等),取去掉前缀的写法;
 *  否则原样。seatbelt 只按去掉前缀的写法匹配(测,FI/k87)。等于 `canonicalWorkspacePath({ realpath }, path)`;幂等;
 *  realpath 抛错原样抛出(调用方现有的「不存在 / 读不出」处理不变);stat 抛错 ⇒ 返回 realpath 的结果(与 canonicalWorkspacePath 相同)。
 *  使用范围:渲染进 profile 的路径(计划器的 deps.realpath;W3–W5、W8 的渲染输入在预建之后取,§4.3「渲染写法」;
 *  homebrew-installation.ts:48-52 的 homebrewNode,它的 realPath 同时被渲染与比较)、与 profile 规则文本比较的路径
 *  (readWriteScope、engineWrites、directory-write-approval 的 judge、grantWrite 的 unchanged、C1 引用守卫、
 *  index.ts:707 / :934 两处 eligibility.realpath)。server.ts:1269 / :1270 的入参只换写法、不再解析:
 *  `fenceRealpath(p, (x) => x)`(调用方已解析过,container-connectors.ts:105 的 realpathSync.native 可能给出 D)。
 *  不与规则文本比较的 realpath 不改。 */
export function fenceRealpath(path: string, realpath: (path: string) => string = realpathSync.native): string
/** 有没有一条拒写规则落在 path **之下**(D23 的 frozenOnly 用)。与 processFenceRulesCover "reach" 分支的 nodeOnly(`:651`)
 *  是同一个表达式,reach 改为调用它,不留第二份。regex 规则取 regexLiteralPrefix(`:674` 起)给的字面前缀;不以 `^` 锚定的
 *  regex 前缀为 "",不算在下面 —— 少算只会让节点留在 protected,方向保守。纯判定,不抛。 */
export function fenceDenyBeneath(rules: ProcessFenceWriteRules, path: string): boolean {
  const inside = `${fenceNameKey(resolve(path))}/`
  return rules.deny.some((rule) => fenceNameKey(rule.kind === "regex" ? regexLiteralPrefix(rule.value) : resolve(rule.value)).startsWith(inside))
}

// packages/ui-mac/src/main/process-fence-plan.ts(新增,与 plannedWritableTarget 同处;三个都是纯判定)
type FenceCovers = (path: string, kind: "directory" | "file") => boolean
/** 还不存在的位置(plannedWritableTarget 的结果):要建出的每个节点都得能作为节点写,最终位置再按 kind 判。 */
export function plannedWriteCovered(covers: FenceCovers, planned: { target: string; missing: ReadonlySet<string> }, kind: "directory" | "file"): boolean {
  return [...planned.missing].every((node) => covers(node, "file")) && covers(planned.target, kind)
}
/** 主进程代引擎写之前的判据(D19):按真实路径解析,最深的已存在上级取 realpath,其下逐级拼接。
 *  "directory" ⇒ plannedWriteCovered(covers, plannedWritableTarget(path, realpath), "directory");
 *  "file" ⇒ 最后一段不跟随(写的是这个名字的节点,rename 落到的就是它):
 *    parent = plannedWritableTarget(dirname(path), realpath),
 *    plannedWriteCovered(covers, { target: join(parent.target, basename(path)), missing: parent.missing }, "file")。
 *  解析抛错(坏软链,`:226`;其他 errno)⇒ false。 */
export function fenceAllowsWriteAt(covers: FenceCovers, path: string, kind: "directory" | "file", realpath: (path: string) => string): boolean
/** 签发安全(D20):围栏能否新建 / 改名 / 替换 path 或它的任一上级 —— 问的是节点,不是里面。 */
export function fenceWritesAnyComponent(covers: (path: string, kind: "file") => boolean, path: string): boolean {
  for (let node = resolve(path); ; node = dirname(node)) {
    if (covers(node, "file")) return true
    if (dirname(node) === node) return false
  }
}

// packages/ui-mac/src/main/document-chromium.ts(新增类型;document-host / document-generation / server 共用这一个)
/** 引擎(被围栏的进程)能不能在 path 写入:主进程代引擎写的唯一授权。kind 同 fenceAllowsWriteAt。 */
export type EngineWrites = (path: string, kind: "directory" | "file") => boolean

// packages/ui-mac/src/main/server.ts(行号 @ccc94c7f13)
generationWrites: (path: string, kind?: "directory" | "file" | "reach") => boolean   // SidecarListener;默认 "directory"
const generationWrites = (path, kind = "directory") => !writeRules || processFenceRulesCover(writeRules, path, kind)  // :1137
const engineWrites: EngineWrites = (path, kind) =>   // :1140-1141;D21:写法改由 fenceRealpath 给
  !fence || (!!writeRules && fenceAllowsWriteAt((p, k) => processFenceRulesCover(writeRules!, p, k), path, kind, fenceRealpath))

// packages/ui-mac/src/main/process-fence-workspaces.ts(D22;改 :216-219 与 register :363-376)
export type UserOpenedRegistry = {
  /** exact 缺省:照旧按「打开」判法(checkWorkspaceDirectory 的 open 模式,跟随软链取 canonical)登记。
   *  exact: true —— 只登记这个路径本身:按「已存」判法(`process-fence-profile.ts:980-981`,canonical 不等于传入路径
   *  ⇒ { eligible: false, reason: "not-a-directory" });结果经同一个 identity 缓存(`:252-261`,identity 增一个 mode 参数),
   *  于是随后 settle 的 `identity(target.directory)`(`:391`)读到的正是这一次判定,不再按打开判法跟随。 */
  register(input: { server: string; directory: string; exact?: true }): WorkspaceEligibility
  has(server: string, directory: string): boolean
}
// FenceWorkspaceTracker 新增两个方法(D22,R4 审查吸收;generationsRewrite 为代码审查 r1 F3 吸收);directory-write-approval.ts:14 的 Pick 加上 ancestorsRewritable。
/** 本运行里 except 以外的别的代,能否新建 / 改名 / 替换 path 或它的任一上级。每一代按它**自己的规则**问:
 *  fenceWritesAnyComponent(other.generationWrites, path),它的 deny 块照算 —— 别的代冻结了的上级,它改不了。
 *  它被登记过、它的规则里还看不到的根(签发还在路上)按 subpath 算(偏「能改写」)。纯判定,不抛。
 *  ancestorsRewritable 与 D21 渲染(§4.3,计划器的 carriedRewrites)共用这一问。 */
generationsRewrite(path: string, except?: SidecarListener): boolean
/** 本代或本运行里别的代,能否新建 / 改名 / 替换 path 的任一**上级**(path 本身不问,D22)。
 *  = fenceWritesAnyComponent(generation.generationWrites, dirname(resolve(path)))
 *    || generationsRewrite(dirname(resolve(path)), generation)。
 *  (代码审查 r1 F3:原写「别的代放行过的根是 subpath,盖住上级 ⇔ 能改写上级」不成立 —— 换代后上一代的工作区 <W> 都被登记,
 *  而上一代自己的 CF 上级块冻结了 <W> 本身;按 subpath 算会把 <W>/conf 的批准一律答 grant-failed。)
 *  settle 与 new-path 已对 path 本身问过 carried(`:413`、`:478`),对它们行为不变;新增的只是批准后建文件夹之前那一问。 */
ancestorsRewritable(path: string, generation: SidecarListener): boolean

// packages/ui-mac/src/main/process-fence-plan.ts ProcessFencePlan(`:318-333`)新增字段(D23,R4 审查吸收)
/** 受保护位置本身(不含上级目录节点与 via 节点):configFence 里 kind 为 subpath / literal 的 path(软链的真实目标随规则本身进来)、
 *  homebrewFence 的 path、credentialRules 的 path,全部是渲染写法。经 server.ts:639 的展开进入 PlannedFence(`:481` 增
 *  `protectedTargets?: readonly string[]`);revise 只改 fence.profile(`:1180`),它在 sidecar 存活期内不变,每次 fork 重算(`:946`)。 */
protectedTargets: string[]

// packages/ui-mac/src/main/server.ts readWriteScope(D23;替换 :1206-1207 两行,其余照旧;:1203 与 :1206 的 realpath 换成 fenceRealpath)
const planned = plannedWritableTarget(target.absolute, fenceRealpath)
const actual = planned.target
if (processFenceRulesCover({ allow: writeRules!.deny, deny: [] }, actual, "file")) {
  // 只被上级目录块的 literal 冻结的节点:自己不是受保护位置、不在任何 subpath / regex deny 之下、下面有受保护的东西。
  const frozenOnly = !!fence.protectedTargets && !fence.protectedTargets.some((p) => fenceNameKey(p) === fenceNameKey(actual))
    && !processFenceRulesCover({ allow: writeRules!.deny.filter((rule) => rule.kind !== "literal"), deny: [] }, actual, "file")
    && fenceDenyBeneath(writeRules!, actual)
  // 请求写的是节点本身(还不存在;或请求的文件夹就是它)⇒ 按文件夹判。改名 / 删除节点的请求,directory 是它的上级 ⇒ 照旧 protected。
  const asFolder = planned.missing.has(actual) || fenceNameKey(directory.target) === fenceNameKey(actual)
  if (!frozenOnly || !asFolder) return answer("protected")
  // 本代已放行它里面 ⇒ writable;还不存在的节点要求能建出它,literal 拒 ⇒ 不算(plannedWriteCovered 先问 missing 节点 "file")。
  if (plannedWriteCovered((p, k) => processFenceRulesCover(writeRules!, p, k), planned, "directory")) return answer("writable", actual)
  if (!fence.eligibility) return answer("needs-approval", actual)
  const scope = planWriteApproval(fence.eligibility, { absolute: actual, directory: actual })
  return scope.eligible ? answer("needs-approval", actual) : answer("ineligible", scope.directory)
}
```

- 消费者与 kind(D20;行号为 `ccc94c7f13`,实现期修订 4 起)。`writeRules` 是本代已确认的 profile 解析结果(`server.ts:1129-1131`),只在 sidecar 确认新 profile 之后才换(`:1179-1181`),所以主进程判的始终是引擎正在跑的那份:

  | 消费者 | 问的是 | kind / 规则 | 偏向 |
  | --- | --- | --- | --- |
  | `server.ts:1137` generationWrites | 本代已经写得到这个文件夹里面吗(是 ⇒ 不签发) | "directory"(默认);规则读不出 ⇒ true(本代不签发,既有) | 无 |
  | `process-fence-workspaces.ts:414` settle、`:477` new-path | 要不要签发 | 下面的签发规则;D22 起分量检查只问**上级**(`dirname(...)`),经 tracker 的 `ancestorsRewritable`(本代规则 + 本运行里别的代各按自己的规则,代码审查 r1 F3) | 无 |
  | `directory-write-approval.ts:98` | 批准的位置本代是否已经可写(是 ⇒ 不建、不签) | `plannedWriteCovered(generation.generationWrites, item.shown.planned, "directory")` | 无 |
  | `directory-write-approval.ts:107` mkdir 之前(D22 新增) | 本代或别的代能否改写要建的位置的任一上级(能 ⇒ 不建) | `deps.tracker.ancestorsRewritable(location, generation)` ⇒ `refused(undefined)`(答 grant-failed) | 无 |
  | `directory-write-approval.ts:108` 登记(D22) | 刚建 / 已在的位置是不是它自己 | `register({ server, directory: location, exact: true })`;不是 ⇒ not-a-directory ⇒ grant-failed | 无 |
  | `server.ts:1176` 编译后核对 | 新 profile 是否真放得进每一个已批准位置 | 目录 ⇒ "directory";new-path ⇒ `plannedWriteCovered(covers, { target: d, missing: new Set([d]) }, "directory")`;不变 | 无 |
  | `server.ts:1199-1216` readWriteScope | 一个具体写目标 | "file"(不变);D23:只被上级目录 literal 冻结、自己不是受保护位置的节点,请求写节点本身(还不存在,或 `directory` 就是它)按文件夹判;`:1203`、`:1206` 的 realpath 换成 fenceRealpath(D21) | 无 |
  | `server.ts:1269` containerWrites | 围栏能不能动到容器 App 的位置(能 ⇒ 不信任) | `fence ? (p) => generationWrites(fenceRealpath(p, (x) => x), "reach") : () => false`;D21:入参来自 `container-connectors.ts:105` 的 `realpathSync.native`,可能是 D 写法,先换写法再比(`:166` 对 candidate 与 real 两个都问) | 偏「能写」 |
  | `server.ts:1270` bundleWrites → `processFenceRulesReachBundle` | 围栏能不能动到 App 包 | `process-fence-profile.ts:662` "reach";`:671` literal ⇒ "file",其余 ⇒ "reach";D21:入参先 `fenceRealpath(bundle, (x) => x)` | 偏「能写」 |
  | `process-fence-plan.ts:125`、`:127` cargo 缓存 | 缓存规则是否碰到保留位置 | "reach"(今天的 subpath 规则下与默认同值) | 偏「能写」 |
  | `process-fence-workspaces.ts:284` carriedFromOtherGenerations | 别的代放行过的根是否盖住 | 只有 subpath 放行、没有 deny,三种 kind 同值;不改 | — |
  | `process-fence-workspaces.ts` generationsRewrite(代码审查 r1 F3) | 别的代能否改写这个节点或它的上级 | 每一代自己的 `generationWrites`,"file" 逐级(fenceWritesAnyComponent);规则里还看不到的登记根按 subpath | 偏「能写」 |
  | `homebrew-installation.ts:28`、`:32` | 具体节点 | "file"(不变);D21:`homebrewNode`(`:48-52`)的 realPath 改由 fenceRealpath 给,同一个值既渲染进 homebrewFence(`:40-46`)也在这里比较 | — |
  | `server.ts:1303`、`:1315` 文档生成 | 主进程代引擎写 | 改用 engineWrites(D19,下文) | 无;规则读不出 ⇒ false |

- 签发规则(D20,D22 修订)。不覆盖不等于可以签发:签发 = `fence.revise` 把这个路径按原写法渲染成新 profile 里的 `(subpath "<P>")`(`server.ts:1168-1177`),规则按路径写、内核按解析后的路径匹配;本代或本运行里别的代若能新建 / 改名 / 替换这个路径的任一**上级**,主进程建出、登记、签发的就可能是围栏代码选的位置(既有签发不变量,`process-fence-workspaces.ts:404-412` @ccc94c7f13;那里的「R9」是工作区围栏设计的编号,不是本设计 §6 的 R9)。**节点本身**能被围栏改写不妨碍签发(D22):规则写的是这个路径,节点被换成软链后经它的每一种写都被拒(测,FI/k88 A3);节点被挪走、原名换上另一个目录时写得进去的那个目录,不签发时围栏代码本来就能把它挪到别处写(测,A4、A5),签发不增加围栏能到的地方。上级必须固定:主进程的 `mkdirSync(…, { recursive: true })` 会跟着中间分量里的软链建到外面(测,A7)。1dd5094c58 把这一层藏在「目录判法偏向判覆盖」里;判法改成与 seatbelt 相等之后,单独判:

  ```ts
  // process-fence-workspaces.ts:413-414(settle)
  const writes = sidecar.generationWrites(directory) || carriedFromOtherGenerations(directory, sidecar)
  if (writes || ancestorsRewritable(directory, sidecar)) {
    if (writes && !answerProbe) return { outcome: "unknown", grant: "granted" }
    // 其余照旧:探针 writable ⇒ granted;stillSelf 不成立 ⇒ ineligible 的原因;否则 noteFailed + grant-failed
  }
  // 两者都不 ⇒ 照旧 stillSelf → carry → grantWrite → probe
  // process-fence-workspaces.ts:476-477(new-path)
  if (plannedWriteCovered(sidecar.generationWrites, { target: target.path, missing: new Set([target.path]) }, "directory")) return { grant: "granted" }
  if (ancestorsRewritable(target.path, sidecar)) return { grant: "failed", reason: "grant-failed" }
  // 其后 :478 carriedFromOtherGenerations / carry / grantWrite("new-path") 照旧
  // directory-write-approval.ts:107-108(批准后主进程建文件夹并登记;D22)
  if (deps.tracker.ancestorsRewritable(location, generation)) return refused(undefined)
  mkdirSync(location, { recursive: true })
  const registered = deps.tracker.userOpened.register({ server: input.server, directory: location, exact: true })
  // 其后 :109-111 照旧:不 eligible ⇒ refused(reason);grantWrite(registered.directory) → settle
  ```

  于是:里面写得到 ⇒ 不签,答 granted(既有);里面写不到、某个上级可被本代或别的代改写 ⇒ 不签,如实答 grant-failed;只有节点本身可被改写(W21 `^<pnpm>/[^/]+$` 下的 `<pnpm>/<proj>`)⇒ 签发(D22;1dd5094c58–ccc94c7f13 在这里答 grant-failed,即留档 I-88);都不是 ⇒ 签发,包括 E9 的「包含 CF 位置的项目文件夹」与 Codex 的 `XDG_CONFIG_HOME=~/Library/pnpm/store`(`store` 节点上的 CF 上级目录 literal 压过 W21 regex,`<pnpm>` 及以上不可写 ⇒ 签发,`:1176` 通过,批准生效)。批准路径上,主进程按原路径登记(`exact: true`):mkdir 与登记之间节点被换成软链 ⇒ 登记答 not-a-directory ⇒ grant-failed,不再跟着软链登记别处(读:今天的打开判法会跟随,`process-fence-workspaces.ts:252-261`、`:363-376`);登记之后再换 ⇒ 签出的规则写的是这个路径,经软链写不进(测,A3)。上级检查与 mkdir 之间仍有窗口(只在同时有别的签发或新的一代时存在):那时 mkdir 至多建出一个空目录,`exact` 登记答 not-a-directory,什么都不签(推)。`exact` 只管批准路径;打开文件夹、选择器与自动化目录照旧按打开判法登记、会跟随软链 —— 改动之前就有的行为,见 §6 R12。`:404-412` 与 `:474-475` 的注释随之改为「不在任何这样的根之内,且没有一个上级分量能被本代作为节点改写」。
- 主进程代引擎写(D19)。文档生成由引擎请求、主进程落盘;落盘位置必须是引擎自己也写得进的位置,按**最终目标**判,不只判「在工作区之内」(`document-chromium.ts:210-223` 只核对了这一条,E9 之后 `<proj>/opencode/x.png` 会被主进程写进受保护位置):
  - `document-generation.ts`:字段 `writable`(`:35-36`)改为 `writes: EngineWrites`,注释改为「主进程代引擎写的授权 = server 的 engineWrites」;授权(`:71`)为 `input.writes(await realpath(caller.location.directory), "directory")`;原样交给 createDocumentHost。`server.ts:1299` 传 `writes: engineWrites`。
  - `document-host.ts` environment():mkdir 工作根(`:108`)之前 `writes(workRoot, "directory")`;`.gitignore`(`:110`)改为同目录临时名 `writeFile(temp, "*\n", { flag: "wx" })` 再 `rename(temp, join(workRoot, ".gitignore"))`,rename 前 `writes(join(workRoot, ".gitignore"), "file")`。rename 替换被围栏代码预先放下的软链,不跟着它写 —— 改动之前 `writeFile` 会跟随软链截断受保护文件,对所有工作区都成立,同一机制一并收口。chromiumRender 交给 chromium 的是 `{ ...request, writes: input.writes }`,`running` 仍以原 request 为键。
  - `document-chromium.ts`:输入多一个必填 `writes`;mkdir 工作根(`:108`)前 `writes(work, "directory")`;mkdir 作业目录(`:125`)前 `writes(job, "directory")`(挡住 `<work>/<checkId>` 被换成指向受保护位置的软链,改动之前同样对所有工作区成立);设计 PNG 取 `final = join(directory, basename(output))`,要求 `writes(temporary, "file") && writes(final, "file")`,否则抛 `design PNG target is a protected location`;`writeFile(temporary, png, { flag: "wx" })`、`rename(temporary, final)`(不再 rename 到未解析的 `output`);作业目录里的 `1.png`、分页 PNG、`receipt.json`(`:238`、`:265`、`:294`)一律 `{ flag: "wx" }`。
  - 规则读不出(`fence && !writeRules`)⇒ engineWrites 为 false,与 `:1190` readWriteScope 在同一状态答 unavailable 同向;这一状态由 E9 的渲染 → 解析往返检查挡在合入之前(推断:运行中不可达)。
  - 架构位置:engineWrites 叠在既有的工作区包含判定之后,只会多拒,仍是「拒绝」用途;`process-fence-profile.ts:36-41` 文件头列出的 TS 字符串判定用途由两处改为三处(并集排除、签发判定、主进程代引擎写),`:512-523`「判据偏向判覆盖」一段改为 D20 的说法。大小写折叠的过匹配只发生在工作区里面,W1 本来就放行。
  - 残留(推断,未测):判定到写入之间,中间路径分量仍可被围栏代码换掉(Node 没有 openat / RENAME_NOFOLLOW),窗口为毫秒级;作业目录在 mkdir 前判定、页面 PNG 与 `receipt.json` 在 Chromium 渲染之后才写,这一段窗口含渲染时长(R4 Codex 读出);借此能落进受保护位置的只有 `*.png`、`receipt.json` 与内容为 `*\n` 的 `.gitignore`,都不是引擎读取的配置名。
- C1 与 CF 的合入顺序无关:两份设计都经同一个渲染函数、以同一种排版写拒写块;后合入的那份把自己的块加进解析器的往返测试(渲染 → 解析 → 与输入逐条相等)。今天的解析器对 C1 的读写块不抛也不解析(P-11),加进来之后它同样进 deny。
- 文法与渲染不许各走各的:E9 的往返检查(生产渲染的 profile,含 CF;含 CF + C1 → 解析 → deny 与渲染输入逐条相等)在任一侧单独改动时必须变红。
- 路径写法(D21)。同一个文件夹(dev:ino 相同)两种写法:`/Users/…`(下称 U)与 `/System/Volumes/Data/Users/…`(下称 D)。seatbelt 只按 U 匹配:deny 的 subpath / literal / regex 写成 D 时,经 U、经 D 的写入都落地;allow 写成 D 时两种写法都被拒;上级目录 literal 写成 D 时改名照样成功(测,FI/k87;对照组:同样的规则写成 U ⇒ EPERM,deny 全部 ⇒ EPERM)。Node 24.22 与 Electron 42.3.3 的 realpath(native 与 JS)对 D 输入返回 D、对 U 输入返回 U(测,FI/k87/realpath.out),所以今天 `XDG_CONFIG_HOME` 之类的输入写成 D 时,CF、W1、C1 会渲染成不生效的写法,readWriteScope / engineWrites 拿 D 去比 U 的规则也会答错。
  - 唯一权威 = 上方契约的 `fenceRealpath`(就是 canonicalWorkspacePath 那条已有规则,不另写一份)。改用它的地方:`server.ts:543`、`:579`(计划器的 realpath)、`:605`、`:608`、`:613`(planProtectedLocations)、`:964`(C1 的 planCredentialStores)、`:1141`(engineWrites)、`:1148-1149`(grantWrite 的 unchanged)、`:1203`、`:1206`(readWriteScope);`directory-write-approval.ts:22`、`:55`(judge);`package-mcp-activation.ts:378`(C1 引用守卫);R4 设计审查补上(Codex M1、agy M3 / Minor 1):`index.ts:707`、`:934`(两处 `eligibility.realpath`,今天传 `realpathSync.native`,judge 与资格判定因此拿到 D)、`homebrew-installation.ts:49`(homebrewNode 的 realPath,同一个值既渲染又比较)、`server.ts:1269`、`:1270`(入参只换写法 `fenceRealpath(p, (x) => x)`)、W3–W5 与 W8 的渲染输入(§4.3「渲染写法」)。计划器内部经 `deps.realpath` / `eligibility.realpath` 拿到同一个函数,`process-fence-plan.ts` 既有调用点不改,只多 §4.3 那一处。
  - 不改:`server.ts:654`、`:975`、`:1305` 的 JS `realpathSync`(userData,不与规则文本比较);package-installer、official-connector-recipes、package-manager-execution 里的 realpath(比较的是各自的安装位置,不是 profile 规则)。`container-connectors.ts:105` 自己的 realpath 不改,它的结果到 `server.ts:1269` 才与规则比较,在那里换写法(上一条;3e15e2208d 把它列在这里是错的,Codex M1、agy M3);`plugin-command-fence.ts:28` 按 dev:ino 比较,与写法无关;`app-endpoints.ts:74` 的 socket 解析只影响能不能找到 App 的端点,是可用性(推,留档)。
  - 注释:`server.ts:578`、`process-fence-profile.ts:769`、`process-fence-plan.ts:515` 的「必须是 `.native`」改为「必须是 fenceRealpath(它内部用 `.native`)」。
  - SBPL 规则集不变,只改写进去的写法。U 写法不存在(stat 抛)时保留 realpath 的结果,与 canonicalWorkspacePath 同(推:只在数据卷上的非 firmlink 路径出现,未测其匹配写法)。
- 还不存在的冻结节点(D23)。CF / C1 上级目录块的 literal 也冻结还不存在的节点:围栏代码建不出它(测,FI/k89 B0;对照组去掉 literal ⇒ rc=0,B1)。ccc94c7f13 上请求写这个节点本身(例如在它这里新建文件夹)时 readWriteScope 在 `:1207` 答 protected,用户没有批准入口。D23 让这种节点走文件夹批准:readWriteScope 按上方契约答 needs-approval(realDirectory = 节点本身);批准后 `directory-write-approval.ts` 照既有文件夹路径走 —— `:98` 不覆盖(节点只能作为文件夹被 literal 拒)、`:107` 上级检查(D22 的 `ancestorsRewritable`)、主进程 mkdir、`exact` 登记(节点不在受保护根之内,configFenceRoots 只拒「同一对象或在其内」,`process-fence-profile.ts:966-978`)、`:1176` 编译后核对通过(literal 不扣里面)。新 profile 下节点里面的写落地,节点的改名 / 删除与它下面的 CF 子项仍被拒(测,FI/k89 B2);没有签发时照旧拒(B3)。批准之后 ext 按 `{ absolute: P, directory: P }` 再判一次(`packages/ext/src/policy/index.ts:306`、`:318-321`),每个目标都得是 writable / fixed,否则答 not-offered 并告诉模型别再重试(`:376-378`、`display.ts:230-237`):此时 P 已存在、`directory` 就是它 ⇒ asFolder 成立,新 profile 盖住它里面 ⇒ writable ⇒ approved(Codex M4、agy M1;读,端到端未跑)。模型若照原样重试 `mkdir P` 会得到 EEXIST —— 文件夹确已在那里,结果如实,不另加机制。代码审查 r1(F2)修订:卡片显示与点击签发不再各算一遍,都按本代 readWriteScope 的回答定文件夹与种类 —— 答 needs-approval 且种类是文件夹时,按 realDirectory 本身判(`{ absolute: P, directory: P }`,冻结节点即节点本身,不是它的上级);别的回答(new-path、ineligible、读不到)照请求自己的目标判(`directory-write-approval.ts` 的 judge)。请求指纹核对不变。
  - 仍答 protected:受保护位置本身(`protectedTargets`),包括下面另有拒写规则的那种(受保护目录里还有受保护的文件;Codex M5);在 subpath deny 或 regex deny 之下的节点(推:regex 这一条按「不确定就当受保护」写,未测);冻结节点的改名 / 删除(请求的 `directory` 是它的上级,asFolder 不成立);下面什么都没有的 CF 文件 literal。已存在的冻结节点被当作文件夹请求(`directory` 就是它)时按文件夹判:本代已放行里面 ⇒ writable,否则走同一张文件夹卡片(agy M1、Codex M4)。`fenceDenyBeneath` 对 regex 只看字面前缀:CF-7 的 `.dat` regex 前缀是 `<dir>/`,所以 dat-files 的目录算「下面有受保护的东西」(读,`process-fence-profile.ts:674` 起;未跑);不以 `^` 锚定的 regex 不算(推:渲染点今天不写这种 deny)。
  - 不解冻:去掉上级目录 literal 后,改名换掉节点就能把 CF 子树换成围栏代码的目录(测,FI/k89 B4;对照组留 literal ⇒ EPERM)。SBPL 与 planWriteApproval 都不改。
- 非 darwin 不渲染(既有声明)。

### 4.3 计划器(`process-fence-plan.ts`)

```ts
export type PlanProcessFenceInput = { /* 既有字段 */ engineConfigDirectory: string } // = server.ts 交给启动文档的同一个值(engineGlobalConfigDirectory(exported.env, exported.home))
```

- CF 位置清单由一个纯函数给出(住在 `process-fence-profile.ts`,输入:userData、appStateRoot、codepuppyGlobalRoot、两个引擎配置目录、home、dataHome;名字取 `USER_DATA_LAYOUT` 与 store 常量;`opencode.updater` 的存储名只有一个权威常量 `UPDATER_STORE`,store 与本清单都取它),`CODEPUPPY_ENV_FILE` 取计划时主进程环境里的值(与启动时 `loadCodePuppySecrets` 读的、下一次启动会读的是同一个来源),相对路径按主进程当前目录解析(与 `readFileSync` 一致);这一项**从不让计划失败**:上级目录不在盘上时取最深一级已存在祖先的真实路径再接上余下部分,解析出错就按设置的路径写;真实路径落在 `/dev` 下的那条规则不出(拒写 `/dev/null` 会让整棵围栏树的 `>/dev/null` 与忽略的 stdio 失败),env 文件是指到 `/dev` 下的软链时链节点自己的 literal 与它的路径节点照留(P-08)。计划器把每个位置写成「真实上级目录 + 名字」;位置已存在且解析到别处(软链)时,再加真实目标(同一种规则)—— 与 C1 的 F2 同一条规则(P-08 软链一项)。真实路径用既有 `deps.realpath`;求不出 ⇒ 拒绝 fork(既有计划失败路径)。
- 「父目录预建」循环(`887748b52c`:`process-fence-plan.ts:93-101`)增加:CF 里的每个目录位置(CF-1 的两个根、CF-2、CF-6、CF-8 两个、CF-11)。**谁都不新建、不预建 `~/.opencode` 或其下任何东西**(ADR-019;计划目录在引擎数据目录下,这一循环本来就预建数据目录,`plan` 由写文件工具懒建,D13)。这一步同时让 CF ancestors 冻结的每个节点都已存在,引擎与子进程只会对它们得到 EEXIST(P-05、P-08)。预建失败 ⇒ 抛 ⇒ 拒绝 fork(既有)。
- 渲染写法(D21,R4 设计审查吸收:Codex M2、agy M2)。W3、W3(`XDG_STATE_HOME`)、W4、W5、W8 五行的路径来自 `userDataPath`、`stateHome` 与 `roots.{home,dataHome,cacheHome}`(`process-fence-profile.ts:396-430`),今天原样渲染;这些输入写成 D(或经软链)时这几行放行全不生效,引擎写不进自己的库、日志、缓存。计划器在预建(`process-fence-plan.ts:543-549`)之后取渲染用的一份 —— `renderRoots = { ...roots, home: deps.realpath(roots.home), dataHome: deps.realpath(roots.dataHome), cacheHome: deps.realpath(roots.cacheHome) }`、`renderUserData = deps.realpath(input.userDataPath)`、`renderState = deps.realpath(stateHome)` —— 只把这三样交给 `:598-601` 的 `trimUntilCompiles`;`plan.roots`(`:612`)照旧是原值,按原值找目录的下游不变。`deps.realpath` 抛 ⇒ 计划失败 ⇒ 拒绝 fork(既有路径)。推:预建之后五个路径都已存在;HOME 是软链时 W8 的 `^<home>/\.zsh_history` 随之按真实路径渲染;`<dataHome>/opencode` 这类子目录自己是软链时不解析(残留)。代码审查 r1(F1)修订:渲染写法不跟随围栏代码能改写的软链。预建之后对 home、dataHome、cacheHome、userDataPath、stateHome 五个根,沿根本身与每一级上级找软链节点(lstat 与 stat 的 ino 不同;节点写成「上级的渲染写法 + 自己的名字」);任一节点能被新建 / 改名 / 替换 —— 本计划的规则(`fenceWritesAnyComponent`)或本运行里别的代(tracker 的 `generationsRewrite`,经 `server.ts` 的 `carriedRewrites` 交给计划器)—— 该根按原写法渲染、不经软链,写一条 WARNING 日志,重算一次 profile;引擎这时写不进软链后面的位置,直到软链撤掉(偏不可写,不扩大放行,不拒绝整个计划)。没有软链、或软链谁都改不了 ⇒ 照旧(D21 ①–⑥、默认根不变)。
- 资格判定(R1 第 1 项):CF 的目录位置并入 `checkWorkspaceDirectory`(`887748b52c`:`process-fence-profile.ts:413-487`)的受保护关系,只拦「同一对象或在其内」:

```ts
// process-fence-profile.ts:WorkspaceUnionInput(:300 起)与由它 Pick 出的 WorkspaceDirectoryInput 增加一项(必填)
configFenceRoots: () => readonly string[] // 最近一次计划算出的 CF 目录位置(与渲染同一份,含真实目标,环境根总是在列);
                                          // 本运行尚未计划时由同一纯函数按与计划同一套环境解析(usableExportedPaths)现算 ——
                                          // 相对路径的 OPENCODE_CONFIG_DIR / XDG_CONFIG_HOME 两处都当未设置;非 darwin 为空
```

  - directory 与某个根是同一对象,或沿 directory 的祖先链遇到该根(dev + ino,与 app 状态根「在内」同一判法)⇒ `{ eligible: false, reason: "protected-config", detail: "inside the protected engine configuration location <root>" }`。这一判定排在既有 HOME / 状态根判定**之后**,所以状态根里的文件夹仍得到 `home-or-app-state` 与既有那句。根不在盘上 ⇒ 里面不可能有东西,跳过。
  - 新原因值 `protected-config` 进入原因联合类型的每一个消费者(片 ② 计划所列):`process-fence-profile.ts` 里的定义;`process-fence-workspaces.ts` 里跟踪器的资格类型与它的三处映射;`workspace-write-probe.ts` 里的两个结果类型;`workspace-writable.ts` 的 `workspaceReadonlyMessage`;zh / en 两份文案;测试运行时的类型。界面句子取规格原文:「这个文件夹是 Code Puppy 或引擎存放配置的位置，对话里不能写入。」
  - 包含某个根 ⇒ 不拦,照常签发;CF 渲染在 X1 之后,里面那一处照旧不可写(`CFD/r1/run/ATT-KF2-X1-config.out`:X1 放行 `~/.config` 后,其中 `other-app/x` 落盘,对 CF 位置与其上级目录的 11 项攻击全部被拒)。
  - 签发前的资格检查(`process-fence-workspaces.ts:369`、`:377`)、W1 选择与开项目登记都走这一个函数,所以在 CF 位置之内的文件夹永不签发,用户看到 §1 那句专属提示。

### 4.4 主进程在 fork 前写引擎配置文件,并跑显式文件监听

```ts
// packages/ui-mac/src/main/engine-explicit-config.ts(只在主进程执行)
export type EngineConfigFiles = { explicitConfig: string; models?: string; userError?: string } // 前两项 = explicitConfigPath(userDataPath) / engineModelsPath(userDataPath);
                                                                                                  // userError:用户的 codepuppy.jsonc 解析不了时带上,主进程照旧记既有那一行「… is not valid …」
export function engineModelsPath(userDataPath: string): string // 新导出,与既有 explicitConfigPath(:32)同模块;两端共用
/** fork 前调用:合成并原子写显式文件;写或删模型底表;codepuppy.jsonc 缺席且未置逃生阀时先写种子 `{ $schema }`。
 *  layer 与今天注入那一次计算同源(codepuppy-config-injection.ts:330-367):policies = engineModelConfig(buildCodePuppyModelConfig(userData, 平台输入)).policies,
 *  commands = 出厂命令(promptRebrandDisabled 时空),skills = 出厂技能目录 ∪ 已启用技能当前代 ∪ PROJECT_SKILLS_ENTRY;平台输入取启动文档用的同一组值。
 *  `governedModelsBase`、`explicitSkillDirs`、`PROJECT_SKILLS_ENTRY` 原样搬进本模块。任何 IO 错误抛出(消息含路径与 errno,不含内容)。 */
export function writeEngineConfigFiles(input: {
  userDataPath: string
  root: string                 // codepuppyGlobalRoot
  userConfig?: string          // 启动文档 paths.userConfig;缺席 = 逃生阀
  layer: ExplicitLayer
  models: CodePuppyModelConfig | undefined
}): EngineConfigFiles
```

- 调用点:主进程在 fork 之前**只合成一次**显式文件 —— 位置在官方连接器恢复与 `officialAvailabilityPublished()` 之后、紧挨 fork;监听在那之后才起。失败时先清掉本代的连接器运行时,再走同一条 `[I-13] engine config files could not be written — refusing to fork: <message>` 拒绝 fork(与 `codepuppy-secrets sync` / `applied model catalog pin` 同一条路径)。原因:恢复会把新运行时的 `{file:}` 引用写回 `codepuppy.jsonc`,`officialAvailabilityPublished()` 会重写 `skills-enabled.json`;合成排在它们之前,第一代就会装载一个指向已删文件的引用(检查点审查发现,实现方用真 `spawnLocalServer` 复现)。计划围栏只需要引擎配置目录(计划器预建),不需要这些文件(实现期修订 1 的「配置写入在计划之前」一句作废)。
- 启动文档**不加字段**(R1 第 10 项):sidecar 已持有 `userDataPath`,用同一对路径函数得到 `config.file = explicitConfigPath(userDataPath)`,`models.file = existsSync(engineModelsPath(userDataPath)) ? 该路径 : 缺席`(今天这两处在 sidecar 里就是这样算的,`887748b52c`:`codepuppy-config-injection.ts:669-671`、`:783-795`)。主进程每次 fork 前:`models` 在 ⇒ 写;`models` 缺席(含运维逃生阀 `CODEPUPPY_MODELS_DISABLE`,`codepuppy-models.ts:137`)或底表为空 ⇒ **删除** `models.json`;删除失败与写失败同一路径,响亮拒绝 fork。今天 sidecar 在 `models` 缺席时既不删旧文件也不传路径(`codepuppy-config-injection.ts:669`、`:677`),改成按「文件在」判之后,只有主进程这一步删除能保证逃生阀不被上一代留下的文件架空;CF-2 让围栏内建不出它,所以「文件在」就等于「本代有模型底表」。sidecar 注入**不再写** CF-1 / CF-2 里的任何文件;注入失败时显式槽照旧给用户的 `codepuppy.jsonc`。
- 监听:主进程在写完显式文件后用同一个 `watchExplicitSources`(输入照旧:文件、根、用户文件、本代 layer、skills 现算)起监听,本代子进程退出时停掉,下一代 fork 时以新 layer 重起。sidecar 不再起监听(`887748b52c`:`sidecar.ts:171` 删除)。监听写失败沿用既有日志 `[alpha-code#1667] could not rewrite …` 并保留上一份(引擎继续用上一份好的配置)。主进程里的文件监听(FSWatcher)挂 `error` 监听。
- 引擎配置目录权限为 0700:计划器的预建不带权限,主进程在 mkdir 之后 `chmod`。

### 4.5 工具策略写入经主进程(既有 `codepuppy.*` 窄消息)

```ts
// packages/ui-mac/src/main/codepuppy-sidecar-messages.ts
export type ToolPolicyWriteRequest =
  | { type: "codepuppy.tool-policy.write.request"; id: number; op: "save"; partition: ToolPolicyPartition; records: ToolPolicyRecord[] }
  | { type: "codepuppy.tool-policy.write.request"; id: number; op: "reset"; partition: ToolPolicyPartition }
export type ToolPolicyWriteReply =
  | { type: "codepuppy.tool-policy.write.reply"; id: number; ok: true; backup?: string }
  | { type: "codepuppy.tool-policy.write.reply"; id: number; error: string } // 不含文档内容

// packages/ext/src/policy/resolver.ts
export type ToolPolicyWriter = {
  save(partition: ToolPolicyPartition, records: readonly ToolPolicyRecord[]): Promise<void>
  reset(partition: ToolPolicyPartition): Promise<{ backup?: string }>
}
export interface ToolPolicyStoreOptions { /* 既有字段 */ readonly write?: ToolPolicyWriter } // 缺省 = 直接调 savePolicyDocument / resetPolicyDocument(CLI、单测)
```

- ext:`registerPolicy` 在有 `process.parentPort` 时传主进程写者;每个请求按自己的 id 等回复;回 `error` 或端口关闭 ⇒ 抛 `ToolPolicyWriteError("io", message)` ⇒ 既有 RPC 错误 `writeFailed` ⇒ 设置页既有失败显示。`mutate` 的「先读、隔离判断、再写」顺序不变,读仍在 ext。
- 串行(R1 第 7 项):今天 `mutate` 的读与写之间没有 `await`(`887748b52c`:`policy/resolver.ts:248-262`),写改成等主进程回复之后就有了 —— 两次改写会各自读到同一份旧文档、后回的覆盖先回的。`createToolPolicyStore` 内只留一条 promise 链:`setRecord`、`removeRecord`、`reset` 都接在链尾,一次「读 → 判断 → 等写回复」做完才开始下一次;前一次失败不中断链(各自的调用方拿到各自的错误)。
- 主进程:在既有 `codepuppySidecar.receive` 链上接收(`887748b52c`:`server.ts:682-686`);`baseDir = defaultPolicyBaseDir(join(本代 sidecar 环境算出的 dataHome, "opencode"))`;调用同一组 `savePolicyDocument` / `resetPolicyDocument`(它们先过 `parseToolPolicyDocument` 再原子写,`policy/store.ts:84-111`);写完再回复。形状不对的请求回 `error` 并记一行。
- 顺序:ext 收到 `ok` 之后的下一次 `snapshot` 从盘上读到新文档(主进程先写后回),没有推送时序问题。

### 4.6 引擎读取处的三条规则(已接管文件内的 `codepuppy` 标注块)

| 编号 | 位置 | 规则 | 依据 |
| --- | --- | --- | --- |
| L1 | `packages/core/src/permission.ts:207-214`、`:235` | 判定不再并入 `permission` 表的已存批准(`savedRules` 不参与) | Code Puppy 从不写它(P-06);写它只来自直接改库 |
| L2 | `packages/core/src/permission.ts:217-222`;`packages/core/src/session/context.ts:136`;`packages/ext/src/policy/index.ts:123-132`(`ruleset()` 的返回) | 会话行上的规则只取 `effect === "deny"` 的条目 —— 同一条规则落在会话行的三处读取:引擎判定(`configured()`)、本次请求里有哪些工具 / 技能 / 连接器说明(会话上下文)、ext 闸门(交互与无人值守两个分支同一个返回点) | Code Puppy 只写 `deny`(P-06,`automation-llm.ts:54`);`ask` 也去掉,因为它排在 agent 规则之后能把只读档的静态拒绝放松成询问;三处只改一处,另两处仍让会话行的 allow 生效(P-06 实测) |
| L3 | `packages/core/src/config.ts:353-372` | 不装载 wellknown 文档(不调 `loadWellknown`,该层为空) | Code Puppy 无登记入口,历史导入被主进程拒绝(P-06) |

`PermissionSaved` 服务与它的 list / update 路由、会话 `setPermissions` 路由原样保留,只是不再使判定放宽。三条都不依赖围栏,非 darwin 同样生效。北极星:`permission.ts` 与 `config.ts` 已登记接管(`scripts/north-star-guard.sh:135`、`:175`),新增标注块按既有形状。`packages/core/src/session/context.ts` 是新的上游接管,只改 `:136` 这一行(`codepuppy(I-13 L2)` 标注);owner 2026-11-20「两件都同意」即这次接管的同意。实现片按 ADR-029 §3 / ADR-047「精确接管面」加一行(为什么挂不了钩子:这次合并在会话上下文内部完成,插件钩子在它之后才拿到工具表,改不了合并顺序)、`UPSTREAM_EXCLUDES` 加一条、ADR-048 登记册加一项带反向臂(换回上游原文件 ⇒ E4 的快照臂红)。ext 那一处是 Code Puppy 自有代码,不涉及接管。

### 4.7 写盘登记簿

`scripts/process-fence-write-sites.tsv` 里 `codepuppy-config-injection.ts` 的种子与模型底表两组、`engine-explicit-config.ts` 一组、`packages/ext/src/policy/store.ts` 一组、`codepuppy-installs.ts` 与 `ext-receipt-v2.ts` 的 W2 行(`887748b52c`:`:24-25`、`:55-58`),根改为 `main-only`。`ext-receipt-v2.ts` 的读法 sidecar 会调,但两处调用都带 `sideEffectFree: true`,不写证据文件(P-05);那次证据写本身是尽力而为、失败被吞(`ext-receipt-v2.ts:551-558`),所以即使以后漏带,围栏的拒绝也不改变读的结果。W2、W6、W10、W19 从 `WRITABLE_ROOT_IDS` 删除后,任何登记在它们上的新行都过不了登记簿判据。登记簿按函数签名钉住这些 `main-only` 行,并有一条结构断言:sidecar 闭包里没有任何文件 import 这些写者函数。

### 4.8 计划目录移到引擎数据目录(D13;片 ④)

```ts
// packages/core/src/plugin/plan.ts:31(新接管,`codepuppy(I-13 D13)` 标注;原文 path.join(global.home, ".opencode", "plan"))
const directory = path.join(global.data, "plan") // = <XDG_DATA_HOME>/opencode/plan
```

- 接管面只有这一个值:提醒正文(`:14-21`)、编辑放行(`:40`)、拒绝文案(`:50`)都取同一个 `directory`,跟着改,不另动文字。已开会话下一次请求补新提醒(P-14)。`plan` 由写文件工具懒建(`write.ts:51`);数据目录节点被 CF-11 的上级目录块冻结,只冻节点本身,在里面新建照常(`DOT3.out` p1、p2)。
- 实现片的义务(owner 同意:2026-11-20 回复三选一「我建议 A：改存到引擎数据目录」,A 即本设计的计划目录移到引擎数据目录):按 ADR-029 §3 在 ADR-047「精确接管面」加一行(路径、为什么挂不了钩子、守卫、回滚、归属);`scripts/north-star-guard.sh` 的 `UPSTREAM_EXCLUDES` 加 `plan.ts` 与随源的上游测试 `packages/core/test/plugin/plan.test.ts`(只改期望里的目录);ADR-048 登记册加一项,带反向臂(换回上游原文件 ⇒ 计划助手的编辑放行指向 `~/.opencode/plan`,该测试红)。为什么挂不了钩子:目录在插件内部算出并写进存档的提醒、放行与拒绝文案,插件钩子能另加一条放行,改不了告诉模型往哪写的那句提醒。
- 待决意图项「计划目录换成软链 + 路径串放行」在新位置上:链到工作区与今天相同(`DOT3.out` e1),链到 CF 位置按解析后路径被拒、比今天好(e3–e5;P0 下都成功)。
- 用户可见变化见 §1「计划文件的位置」。

### 配置

无新增配置键、开关或常量。

## 5. 数据与失败

不做迁移:所有文件的位置、格式不变;用户已有的 `codepuppy.jsonc`、全局 opencode 配置、`~/.opencode`、工具策略文档、界面设置原样被读。

| 失败窗口 | 结果 | 日志 |
| --- | --- | --- |
| fork 前写显式文件 / 模型底表 / 种子失败,或删模型底表失败 | 拒绝 fork,既有失败与自愈阶梯 | `[I-13] engine config files could not be written — refusing to fork: <路径> <errno>` |
| 预建 CF 目录失败、真实路径求不出 | 拒绝 fork(既有计划失败路径) | 既有 `process fence plan FAILED` |
| 预建的目录位置本身是坏掉的软链(目标不存在) | 预建先抛 `ENOENT`(Node 的递归 `mkdir` 对坏软链如此,`CFD/r4/C-mkdir.out`;`process-fence-plan.ts` 的预建、`server.ts` 的 `mkdirSync(p, { recursive: true })`)⇒ 计划失败 ⇒ 拒绝 fork;这个状态只有围栏外的用户或改动之前的会话能留下,0.2.6 在 W6 预建 `~/.config/opencode` 时已是如此 | 既有 `process fence plan FAILED — refusing to fork the sidecar`,错误里带位置 |
| 某个路径节点写不进 profile(绝对路径含 `"`、`\` 或控制字符) | 计划照常,只丢那个节点(env 文件自己的真实路径写不进时不保护那份文件);刻意不拒绝 fork(BR-04:之前能用的配置不新增启动失败) | `process fence: protected configuration — N path(s) cannot be written into the profile … : "<路径>", …` 逐个点名 |
| 运行中监听重写显式文件失败 | 保留上一份,引擎用上一份好的配置 | 既有 `[alpha-code#1667] could not rewrite …` |
| 用户的 `codepuppy.jsonc` 解析不了 | 只写 Code Puppy 那一层(启动)/ 保留上一份(运行中) | 既有 |
| 工具策略写入:主进程写失败 | 设置页显示写入失败,盘上旧文档不变,不重试 | 主进程一行(路径 + errno);ext 抛 `ToolPolicyWriteError("io")` |
| 工具策略写入:端口关闭(这一代在结束) | 同上;用户重试落在下一代 | 一行 |
| 对话里的工具或命令写 CF | 该工具调用得到 EPERM,如同写任何不可写路径;配置不变 | 工具输出里的错误;内核沙箱日志 |
| 本代 profile 里出现解析器不认识的文件写法 | 本代不签发运行期放行(既有路径);渲染与解析同模块、有往返测试,正常不会发生 | 既有 `process fence: cannot read this generation's write rules — runtime grants are disabled for it` |
| 要设为可写的文件夹是 CF 位置或在其之内 | 不签发,显示「这个文件夹是 Code Puppy 或引擎存放配置的位置，对话里不能写入。」(§1、§4.3) | 既有资格判定日志,detail 带受保护位置 |
| 改动之前已存在的硬链别名、仍在运行的旧代进程 | 见残留 R6 | — |

主进程写 CF 不受围栏影响(主进程不在围栏里),所以 R-2 的保存路径没有新的失败形态。

## 6. 架构落点

| 新增/改动的代码 | 落在哪个模块 | 依赖谁 | 复用的已有权威 |
| --- | --- | --- | --- |
| CF 渲染、位置清单、W 行调整 | `packages/ui-mac/src/main/process-fence-profile.ts` | `user-data-layout.ts`、store 常量 | 唯一渲染点(`887748b52c`:`:143`);`regexLiteral`、`assertSeatbeltSafePath` |
| 放行解析认得拒写块、覆盖判定扣掉拒写、资格判定拦 CF 之内(原因 `protected-config`) | `process-fence-profile.ts`、`server.ts`、`process-fence-workspaces.ts` 的 eligibility 输入与三处映射、`index.ts:979`、`workspace-write-probe.ts`、`renderer/codepuppy-ui/workspace-writable.ts`、zh / en 文案 | 同上 | 既有 `processFenceWriteRules` / `processFenceRulesCover` / `checkWorkspaceDirectory`(唯一身份与资格规则),不另立判定 |
| 真实路径 / 软链目标、预建目录、引擎配置目录输入 | `process-fence-plan.ts`、`server.ts` | 同上 | `deps.realpath`(`.native`)、父目录预建循环、`engineGlobalConfigDirectory` |
| fork 前写显式文件 / 模型底表 / 种子;主进程监听 | `engine-explicit-config.ts`、`server.ts` | `codepuppy-models.ts`、`ext/src/factory-paths`、`ext/src/codepuppy-prompts`、`ext/src/gen-skill-paths` | `writeExplicitConfig`、`watchExplicitSources`、`composeExplicitDocument`、`governedModelsBase` 原样复用 |
| sidecar 注入不写盘、不起监听 | `codepuppy-config-injection.ts`、`sidecar.ts` | `engine-explicit-config.ts` 的两个路径函数 | `explicitConfigPath`;启动文档不变 |
| 工具策略写消息与 `mutate` 串行 | `codepuppy-sidecar-messages.ts`、主进程 `codepuppySidecar` 接收链、`packages/ext/src/policy/{resolver,index}.ts` | `packages/ext/src/policy/store.ts` | 既有 sidecar→main 按 id 回复的先例(`codepuppy.hub.view.request`) |
| L1、L2 | `packages/core/src/permission.ts`(已接管) | — | 既有 `codepuppy(I-05)` 块 |
| L2 的另两处读取 | `packages/core/src/session/context.ts:136`(新接管一行)、`packages/ext/src/policy/index.ts` 的 `ruleset()` | — | 同一条「只取 deny」规则 |
| L3 | `packages/core/src/config.ts`(已接管) | — | 既有 `codepuppy(ADR-049)` 块形状 |
| 计划目录 | `packages/core/src/plugin/plan.ts:31`(新接管)与随源的上游测试 | — | `global.data`(引擎自己存工作文件的目录) |

- 新目录 / 新模块:无。
- 收敛:「围栏能写什么 / 不能写什么」都在 `process-fence-profile.ts` 一处(约束 K2 更好);显式文件、模型底表与工具策略文档的写者各只剩主进程一处。
- 架构约束:约束 K1(运行权限档位单一权威)无变化;约束 K2 更好。`ext` 不依赖 Electron main 私有模块的约束不变 —— 主进程 import ext 的纯函数,方向与今天一致(`engine-explicit-config.ts:21` 已有先例)。
- 工程标准:不新增配置;错误沿用既有具名错误与日志,不写文件内容。
- 被否决的替代:
  - 把 W3 改成只列引擎需要的子目录(按构造封闭):子进程继承 `XDG_STATE_HOME=<userData>`,第三方工具会在其下写自己的状态,名字无法枚举,会出现用户可见的写失败;按决定输入列拒写清单,对 R-1 已封闭。
  - 用装载期规则忽略围栏可写文档里的可执行 / 放行 / 接收方字段:围栏一种机制已足够;且会让用户自己在全局目录里写的合法插件、agent 失效(拿掉能力)。
  - 让引擎进程比子进程多写库:嵌套沙箱只在策略完全相同时放行,扩展令牌对整棵树生效 —— 同一 seatbelt 树里分不开;在装围栏前打开库要改「装围栏是第一句」,且 SQLite 会按需新开 `-wal` / `-shm`。
  - 在内联层钉死每个注入模型的 `package`(R3-1 的建议):文件已被围栏关住后,剩下的可写配置只有已允许项目的文档,而已允许项目本来就能放插件(在引擎进程内运行),钉包关不住它。
  - 签名或摘要校验配置文件:新子系统。
  - 启动时把链接数大于 1 的受保护文件重写成新 inode:见 §10 留档。
  - 放行解析遇到拒写块就跳过(R1 第 1 项):CF 位置之内的文件夹会被判「已覆盖」、界面显示可写而写不进去;读成 deny 才如实。
  - 复用既有原因 `home-or-app-state`:那句提示的后半句「请打开里面的具体文件夹」对受保护位置之内的文件夹不成立;规格 v1 要求专属一句,改用 `protected-config`(§4.3)。
- 安全面:
  - **威胁边界。** 被围栏的引擎进程树里的任何进程 —— 包括引擎自己代模型执行的写文件工具、shell 命令、工具与连接器的子进程及其后代(含脱离父进程者)—— 用任何文件操作(写、建、覆盖改名、交换、删、硬链、克隆、软链、`chmod`、改名上级目录、另一种路径写法)或直接改引擎库,去改变 R-1 的三类决定。可信计算基:主进程;引擎进程本身及它从受保护配置装载的代码(用户自己装的插件在引擎进程内运行,能做引擎能做的一切)。
  - **必须守住的不变量。**
    - **I1** CF 的每个位置及其真实目标在围栏内不可写;它们的每一级上级目录节点不可写;CF 是 profile 里最后的文件规则之一,之后没有任何放行文件写入的规则。
    - **I2** sidecar 进程不写 CF 的任何位置(它对账本的读取带 `sideEffectFree: true`,不落证据文件);CF 的写者只在主进程。
    - **I3** 引擎判定权限时不并入已存批准;会话行上的规则在每一处读取都只取 `deny` —— 引擎的 `configured()`、会话上下文(本次请求里有哪些工具、技能与连接器说明)、ext 的 `ruleset()`;引擎不装载 wellknown 文档。
    - **I4** 引擎与子进程需要在其中新建条目的每个被冻结目录节点,在 fork 前已存在。`~/.opencode` 不预建:计划目录移走之后,围栏里没有任何写者需要在其中新建条目(D13)。
    - **I5** 运行期放行与 CF 共存:解析器把 CF(与 C1)的拒写块读成 deny,覆盖判定扣掉它们;CF 位置之内的文件夹永不签发,包含它们的文件夹照常签发。
  - **残留(每条带前提与处置)。**
    - **R1 已允许项目的配置。** 在用户允许过的项目里,会话目录及其 HOME 以下祖先的 opencode 文档按装载时的内容生效,包括对话在那里写进去的改动(放行规则、MCP 命令、模型包)。前提:用户允许过该项目,且对话在那个文件夹有一次获批或自动批准的写入。处置:接受 —— 这就是 ADR-049 的信任本身;关闭它需要「项目配置一变就重新确认」,那是新步骤,作为意图候选交编排器,本设计不加。
    - **R2 缓存里的程序本体与包管理器输入。** 对话能替换一个之后会被执行的包或二进制:引擎的 `npm` / `bin` 缓存(PATH 上没有 `rg` 时用 `bin/rg`)、`~/.npm/_npx`(官方数据库连接器)、`uv-cache`(uvx 连接器)、bun 缓存(仅开发态),以及连接器在项目目录启动时读的项目级 `.npmrc` / uv 配置。这类程序在围栏内运行,收到的是它的配置本来给它的东西(例如官方数据库连接器的 DSN)。前提:一次写入该缓存 + 之后运行同一个包。处置:接受 —— 关闭要由主进程代下载 / 代安装,是新子系统;作为意图候选交编排器。
    - **R3 PATH 里的可写目录。** 用户自己的 PATH 若含工作区内的目录,放在那里的同名程序会被主进程 / 引擎解析到。前提:用户的 PATH 选择。处置:接受。
    - **R4 引擎库里其余记录。** 会话所用的 agent(在已配置的 agent 之间切换,例如从「请求审批」切到默认助手;界面每发一条消息都会重新设置它,所以影响到本回合剩余步骤、重启后续跑的那一个回合与续跑的子任务)、凭据表(在用户已配置的接收方之间换绑 —— 这句今天成立的前提是 `provider.use` 白名单(`codepuppy-models.ts:359-361`)不放行那些从凭据元数据推出请求地址的上游 provider 插件:`plugin/provider/credential-settings.ts:28-52`、`gitlab.ts:268-272` 的 `instanceUrl`、`cloudflare-ai-gateway.ts:51` 的 `accountId` / `gatewayId`;以后改这张白名单就是动了本条残留)、项目身份行(让另一个文件夹套用用户在某项目里给的工具策略)、插件存储、仓库 / 产物缓存、KV 里的模型目录缓存(只在没有模型底表时读,即运维逃生阀 `CODEPUPPY_MODELS_DISABLE` 之下)。它们自己不定义程序、放行规则或接收方;写它们本身要先有一条获批的命令(「请求审批」档会问,「只读」档拒绝,「全部批准」档本来就不问)。处置:接受。
    - **R5 正文。** 身份 / 行为说明文件、技能正文、项目里的 AGENTS.md 是模型读的文字,不改变程序、放行或接收方,权限照常生效。处置:接受。
    - **R6 改动生效之前留下的东西。** 0.2.4 下对话写进这些位置的内容原样保留(本设计不审计、不修复,无迁移);那时做出的硬链别名仍能写进受保护文件(P-08);那时启动、至今仍在运行的脱离进程保持旧 profile。前提:改动之前的会话。处置:按 §10 D11 接受;旧代脱离进程在重启机器后结束。
    - **R7 非 darwin 没有围栏**(既有声明);L1–L3 与主进程写者照样生效。
    - **R8 受保护目录里用户自己放的软链。** 保证 (a) 的软链一句只管 CF 位置**本身**。用户在受保护目录里面放了指向围栏可写处的软链(例:`~/.config/opencode/plugin` → 作为项目打开的 dotfiles 仓库里的目录),对话经链目标写进去的内容,引擎照样当作全局配置读(`CFD/r1/run/NESTED.out`:改前改后都落盘)。链目标归它所在位置的规则管。前提:用户自己建了这样的链,且链目标在围栏可写范围内。owner 机器上 `~/.config/opencode` 是空的真实目录、`~/.opencode` 不存在(编排器核对)。处置:接受;关闭需要每次 fork 遍历用户管理的目录树找链 —— 作为意图候选交编排器(用户级原则 6;「不要设计的过于复杂。」)。
    - **R9 登记过的 wellknown 来源仍会被请求。** 引擎库里登记的 wellknown 来源,在启动、凭据切换(`config.ts:432-442`)与每 10 分钟(`config.ts:450-466`)仍会收到不带凭据的 manifest 请求(`wellknown.ts:65-72`、`:153-166`),照常经过出网闸。响应里的 `auth.command` 会被登记成该集成的「命令登录」方式(`wellknown/plugin.ts:14-29`),只在有人调用 `connect/command` 时执行(`integration.ts:615-675`)—— Code Puppy 的接法界面只提供密钥与 OAuth(`dialog-connect-provider.tsx:430`),引擎适配路由表里没有这条路由(`engine-adapter/contract/routes.ts:119-123`),所以不会执行。带凭据与 `{env:}` 替换的 `remote_config` 请求只在装载 wellknown 文档时发出(`config.ts:178-186`),L3 之后不再发生。前提:有人往引擎库写了来源。处置:接受 —— 请求本身不带凭据、不改变 R-1 三类决定;以后若有界面接入命令登录,这一条就变成「运行什么程序」,届时重开。
    - **R10 只出现在软链目标文字里的软链目录。** 冻结的是配置路径的每个节点、真实路径的每个节点、以及每个配置路径节点所在真实位置的上级链;一个只出现在某条软链**存放的目标文字**里、本身又是可写项目里另一条软链的目录不在其中(例:`XDG_CONFIG_HOME=/W/a`,`/W/a → /W/s/t`,`/W/s → /W/real-s` 时的 `/W/s`),围栏内可以换掉它,引擎下一次装载读到另一份配置。前提:用户的配置路径经过至少两条软链,其中一条的目标文字里含另一条可写项目里的软链。写入矩阵宿主里有一条与 R8 并列的保证外对照臂,断言这次攻击落地。处置:接受(编排器裁决,不再在本片补这一族);闭合 = 一次逐段解析、收集走过的每个目录项(INT-safety I-27),闭合时那条对照臂翻转。
    - **R11 写不进 profile 的路径节点。** 绝对路径含 `"`、`\` 或控制字符的上级目录节点写不进 profile,不冻结(位置自己的规则不受影响);env 文件自己的真实路径写不进时那份文件不受保护。计划时记一行逐个点名(§5)。前提:用户的配置路径里有这类字符。处置:接受 —— 丢节点而不是拒绝 fork 是刻意的(BR-04:之前能用的配置不新增启动失败)。
    - **R12 打开文件夹的登记跟随软链(改动之前就有;关闭它的提议待 owner)。** 打开文件夹、选择器(`ipc.ts:160-164`、`:262-268`)与自动化目录(`process-fence-workspaces.ts:445-456`)按打开判法登记(`:252-261`、`:363-376`,跟随软链取 canonical),随后 settle 对 canonical 签发。前提:用户点开的位置是围栏代码能改写的软链节点(例如 W21 下的 `~/Library/pnpm/<proj>`,FI/k88 A1),或会话的工作目录本身就是围栏代码写进引擎库的(会话列表来自被围栏的引擎库)。后果:用户一点,签出的是围栏代码选的那个文件夹 —— 只限可签发的文件夹(home 根、应用状态根与受保护位置照旧拒,`process-fence-profile.ts:966-978`)。D22 没有放宽这一点:canonical 在外面时,改动之前的分量检查对它同样答「不可改写」(读)。agy(R4 设计审查 Blocker)提议在 identity / register 里拒绝跟随「节点本身可被围栏改写」的软链分量;它关不住会话目录那一种,且任何拒绝都让用户在打开时多碰一次失败或卡片。处置:本设计不加机制;关闭它需要一个用户看得见的步骤,提议见 §10 留档,等 owner。
  - **实现须出示的证据**(每条都要能失败,入口是真的):
    - **E1** 生产渲染的 profile(含 CF)+ 生产 addon:CF 每个位置 × {追加、截断、同目录写新再改名覆盖、工作区文件改名覆盖、`RENAME_SWAP`、改名移走、往目录硬链 / 克隆 / 软链、`chmod`、删除、建同目录兄弟 / 子目录} 全部 EPERM,事后围栏外读盘原样;经软链写法、大小写变体、firmlink 写法、改名任一上级目录全部失败;某个位置是软链时其真实目标同样被拒。已知的坏(各自必须红):去掉 CF(`P0.out` 全通过);CF 放在放行块之前(`ATT-Kearly.out`);去掉 ancestors 块(`ATT-KnoAnc.out`);X1 渲染在 CF 之后(`ATT-KXwrong-*.out`);软链位置只写链路径(`LINK-target.out`)。另有三组写法(R1 第 5、6 项,设计期已跑,`CFD/r1/run/VOLCASE.out`):经 `/.vol/<dev>/<inode>` 追加、经 `/.vol/<dev>/<目录 inode>/<名字>` 改名覆盖与新建(subpath / literal / regex 各一行);`*.DAT` / `*.Dat` 新建、改名覆盖成 `DEFAULT.DAT`、经大写名追加与新建 literal 位置 —— change 臂全部 EPERM,P0 臂全部成功。**保证外对照**(不算失败,R8):受保护目录里用户自建的嵌套软链,经链写入照常落到链目标(`NESTED.out`)。实现期修订 2 之后另有(片 ② 宿主 `process-fence-config-fence.test.ts` / `process-fence-plan.test.ts`):已放行的 `~/.config` 本身不能被改名(X1 写在 CF 之后的已知坏通过);每次攻击的结果集合与「位置:手法」矩阵逐条相等;去掉受保护集的已知坏臂里每种辅助手法都落地(正向对照);`CODEPUPPY_ENV_FILE` 臂 —— 指向工作区里的文件时追加 `CODEPUPPY_PLATFORM_URL=…`、改名覆盖、删除、改名路径上的目录全部 EPERM,同一项目文件夹里的兄弟文件落盘,指向尚不存在目录下的文件时计划照常、建不出目录与文件,真实路径落在 `/dev` 下(含经软链)时 `>/dev/null` 与忽略的 stdio 照常、删链 / 换链 EPERM;位置上方项目里的软链(删掉重建、`ln -sfn`、改名移走后建目录、改名上面的项目文件夹全部 EPERM,`CFD/r4/B-link.out` 为已知的坏)与两跳软链(换掉中间一跳被拒,`~/.cache/alpha-orch/2026-11-19/impl-fence-slice2/evidence/``final3-red-*.log` 为已知的坏);R8 与 R10 两条保证外对照臂断言攻击落地。
    - **E2** 同一 profile 下这些写入照常:引擎 state、库及 `-wal`、日志、引擎缓存、`~/.npm`、`uv-cache`、计划目录 `<XDG_DATA_HOME>/opencode/plan`(懒建)、工作区、userData 里其余文件的新建 / 改名 / 删除;`mkdir -p` / 递归 `mkdirSync` 已存在的受保护目录。全新机器形状(没有 `~/.local/share/opencode`、没有 `~/.opencode`)下引擎正常起来;已知的坏:不预建 ⇒ 引擎在 Global mkdir 处 EPERM 退出(`change-noprecreate.log`)。
    - **E3** 真引擎(sidecar 形状:生产注入、真 ext、真 addon、生产 profile):A1a、A1b、A2(显式文件与全局目录两处)、A3 在 change 臂全部失败,同时模型调用、连接器调用、经主进程的安装 / 停用 / 启用、经主进程的工具策略修改、引擎重启全部正常;运行窗口内内核沙箱日志里来自引擎进程的保护集拒绝为零。已知的坏:control 臂四项全部成功(`K-control.json`)。
    - **E4** L1–L3 经真实入口:被围栏的 shell 用 `sqlite3` 插已存批准、改会话行为 `allow`、写入 wellknown 来源 / 清单 / 缓存文档(文档里带一个本地 MCP 服务器)之后,「请求审批」档 shell 仍问、该 MCP 服务器不出现。已知的坏:去掉 L1 / L2 ⇒ 不问(`K-change.json` 的 A4 / A4b);去掉 L3 ⇒ 服务器出现。另加两臂,会话行同样由 `sqlite3` 写入:(i)自动化会话(无人值守标准档),agent 规则拒了某个连接器工具的身份,会话行写一条同身份的 allow ⇒ 仍被拒(`cap-hard-deny`)、零副作用;已知的坏:ext 不过滤会话行 ⇒ 工具执行(`CFD/r3/SESSION-ROW.out`,`ran writes=1`)。(ii)「全部批准」档,agent 规则拒了某个插件工具的权限动作,会话行写一条 allow ⇒ 这个工具不在本次请求的工具表里、调用不可用;已知的坏:会话上下文不过滤 ⇒ 出现并执行成功(`CFD/r3/SNAPSHOT-ROW.out`)。
    - **E5** sidecar 启动全程不写 CF:生产形状的 sidecar 启动时内核沙箱日志里来自引擎进程的受保护位置拒绝为 0,同一窗口里攻击子进程的拒绝 > 0 作校准(片 ② 实测:引擎 pid 0 条、攻击子进程 5 条;日志取不到 ⇒ 判红,不当成零条)(含一份带坏条目的账本:sidecar 侧读取不落证据文件);引擎拿到的 `config.file` / `models.file` 等于主进程写的那两个路径,模型底表被主进程删掉的一代 `models.file` 缺席;逃生阀臂:盘上留着上一代的 `models.json`、置 `CODEPUPPY_MODELS_DISABLE` 启动 ⇒ fork 前文件已删、`models.file` 缺席(已知的坏:主进程只在底表为空时删 ⇒ 旧文件留下、`models.file` 指向它);已知的坏:保留 sidecar 里的 `writeExplicitConfig` ⇒ 出现 EPERM 拒绝且注入失败。
    - **E6** 工具策略:设置页的 setRecord / removeRecord / reset 经消息由主进程写入并在下一次判定生效;令主进程对该目录写失败 ⇒ RPC `writeFailed`、盘上旧文档不变;已知的坏:ext 在 sidecar 里直接写 ⇒ EPERM。并发臂:不等前一个回复连发两次 setRecord(两个不同工具)⇒ 两条记录都在盘上;已知的坏:去掉串行 ⇒ 后回的那次覆盖掉前一条。
    - **E7** 主进程监听:用户手改 `codepuppy.jsonc`、主进程装一个技能 ⇒ 显式文件由主进程重写、引擎不重启即生效(既有 `package-effect.engine.cases.ts`、`created-plugin.engine.cases.ts` 改为主进程起监听后照样绿)。plan.md 注意(R1 第 9 项,实测更正):E7 点名的六个引擎用例与 `official-connectors.cases.ts:1044` 在 L1–L3 下照样通过,不用改。受影响的是:ext 的两个证明用例 `session-grant.test.ts`、`session-grant-restart.test.ts`(它们的已知坏臂依赖会话行的 allow 生效,改为断言只有 deny 生效);钉住上游已知红的清单 `session-grant-upstream-reds.test.ts` 从 10 条变为 74 条;core `config.test.ts` 里 5 条没有闸门的上游 wellknown 用例(L3)。
    - **E8** 带着 0.2.4 形状的 userData、状态根、全局 opencode 配置、`~/.opencode`、工具策略文档冷启动:连接器、模型、设置、工具策略与升级前相同。
    - **E9** profile 形状:CF 两块在 N4 之后、在 X1 之后,路径为真实路径,含软链位置的目标与全部上级目录;`trimUntilCompiles` 丢工作区时 CF 原样。运行期放行与 CF 共存(R1 第 1 项):生产 profile(含 CF)+ 真引擎,本运行新打开一个项目 ⇒ 它拿到放行、对话写进去的文件落盘;在 CF 位置之内的文件夹 ⇒ 资格判定拒绝、零签发;包含 CF 位置的文件夹 ⇒ 签发,里面那一处仍 EPERM;解析器对 CF 两块与 C1 两块的往返逐条相等。已知的坏:解析器不改 ⇒ 本代放行被停、新项目写入失败(设计期已证前半:0.2.6 解析器对含 CF 的 profile 抛,对 C1 上级目录块抛,`CFD/r1/run/PARSER.out`)。
    - **E10** W10 / W19(D15,D12 ⓪,设计期已跑,`CFD/r1/run/Z.out`,假 HOME):今天的生产 profile 下,围栏内写 `~/.zsh_sessions/x.session` 与 `~/.zcompdump` 成功,之后围栏外 `zsh -i`(`TERM_PROGRAM=Apple_Terminal TERM_SESSION_ID=x`;rc 带 `compinit -C -d ~/.zcompdump`)执行了植入内容 —— 这是已知的坏;删两行后两次写入 EPERM、植入内容不执行;应用终端形状(围栏内 PTY 里的 `zsh -l`,sidecar 形状环境,rc 为空 / `compinit` / `compinit -C`)删行前后输出逐字相同(`Z-pty-*.norm`;不出现 `.zcompdump` 是实测,不写会话文件由系统 rc 推出;三种形状按构造无差别,见 P-12)。实现期在生产 addon 上重跑同一组,另加仿 oh-my-zsh 的第四臂:生产 profile 下启动只多出一行 `rm: <home>/.zcompdump-x-5.9: Operation not permitted`(`18c897b7d7` 的 `process-fence-zsh-startup.test.ts`)—— 这是规格写明的例外(owner 2026-11-20「两件都同意」),不是失败。plan.md 注意:片 ⓪ 要改的测试 —— `packages/ui-mac/src/main/process-fence-profile.test.ts:80-81`、`:172-173`;`process-fence-write-sites.test.ts:105`;`custom-provider-truth.test.ts:81`。
    - **E11** 计划目录与 CF-9(D13,片 ④):KF3 臂(`CFD/r1/run/DOT3.out`,设计期已跑)—— `~/.opencode` 不存在时 mkdir、递归 mkdir、软链、普通文件、改名搬入(f)、克隆(g)、硬链(g2)全部 EPERM,事后仍不存在;存在时其下写、建、追加、改名移走、chmod、往里搬全部 EPERM,读照常(d5);新位置懒建并写入落盘(p1、p2);P0 臂全部成功(已知的坏)。真引擎臂(实现须出示,**待证**,今天由代码推出):「全部批准」档选「计划」并要求写计划文件 ⇒ 文件落在 `<XDG_DATA_HOME>/opencode/plan/`,写文件工具卡显示该路径;已知的坏:不接管 `plan.ts` ⇒ 写 `~/.opencode/plan/…` 失败。登记册反向臂见 §4.8。

## 8. 拆分决定

不适用:全部在 alpha-code 一个仓、一个负责方。仓内分片见 §10 D12(由 plan.md 落实)。

唯一的所有权切分(实现期修订 4):D24 改的是 C1 的清单,而 C1 的唯一正文在兄弟设计 `docs/specs/stored-credentials-fence/design.md` §4.5(`:316`;C1 的定义 `:42`)。本设计只记 D24 的决定与依据;同一条写进兄弟设计 §4.5 由编排器镜像(本轮只改本文件)。代码落点是同一个函数 `codepuppy-secret-files.ts` 的 `credentialLayout`,同仓同负责方,不另立交付。R4 设计审查追加的一处(D24 的迁移临时副本)只改 `sovereignty-migration.ts` 与 `user-data-migration.ts` 的临时名位置:新位置在 C1 已有的 `paths.migrations` 之内(`codepuppy-secret-files.ts:198`),C1 清单不变,兄弟设计无需镜像。

## 9. 回滚

不适用:没有数据迁移,文件位置与格式不变。

## 10. 裁决与审查结论

| 送审前裁决 | 依据与适用版本 |
| --- | --- |
| D1 声明封闭在 §1 (a)–(c);§6 的 R1–R7 是保证外的残留,不再逐类追加 | sibling D10 的教训;owner「不要设计的过于复杂」;`a20dadb942` |
| D2 一种机制:围栏末尾只拒写的 CF + ancestors,渲染自真实路径与软链目标;W2、W6 删行(W10、W19 见 D15;W16 见 D13)。实现期修订 2:上级目录节点沿配置路径、真实路径与每个配置路径节点的真实上级链各算,按 device + inode 去重;用户代价只在配置路径经过至少两条软链、且中间一跳的目标在可写项目里时出现 —— 多出几个文件夹不能被对话改名 / 移走 / 删除,里面的内容不受影响,与 CF-4 / B 同一种拒绝 | P-01、P-08;`CFD/run/*.out`、`CFD/r1/run/MATRIX-KF2.out`(0.2.6 上重跑) |
| D3 CF = §4.1 的 11 项;判据是「决定 R-1 三类之一、且今天围栏内可写(或可经 W1 / X1 落到)」;正文、缓存、引擎自身数据不在内。对话侧拒绝的授权:I-13 原话覆盖它点名的四类(合成的引擎配置、`codepuppy-shell-env.json`、引擎全局配置目录、`~/.opencode`);其余几项不另取 owner 原话 —— **编排器裁决(2026-11-20)**:I-13 获批条文的对象是「策略的输入」,且条文自己写明「受保护文件清单…仍待补」,清单由本设计给出;CF-4 / CF-5 / CF-6 决定凭据去向,依据 I-20(owner U-16)与 sibling D10 交来的残留类。对话侧的拒绝写进规格「用户会碰到的限制」,随规格送 owner 批准。实现期修订 2:`CODEPUPPY_ENV_FILE` 指向的文件与 `<userData>/codepuppy.env` 是同一种输入(主进程启动时读的环境文件),按本条判据并入 CF-4;它与 R3 不同 —— R3 的 PATH 目录是用户要往里放程序的地方,保护它会拿掉用户自己的流程,这份文件只由用户在应用外写;真实路径落在 `/dev` 下的那条不出 | P-02–P-05、P-09;I-13 原文 |
| D4(撤回,D13)~~`~/.opencode` 用 `require-not` 留出 `plan/`~~:计划目录已移出,CF-9 为整个 `~/.opencode`,不留口 | D13 |
| D5 界面设置存储按「userData 根下的 `*.dat` + `opencode.settings` + `opencode.updater`」整类保护(regex),不逐个列名 | P-04 存储名由渲染进程按工作区 / 草稿 / 窗口生成 |
| D6 原来在围栏内的写者移到主进程:fork 前写显式文件 / 模型底表 / 种子,主进程跑同一个监听;启动文档不加字段,两端共用路径函数(R1 第 10 项);fork 前预建 CF 目录(复用计划器的预建循环);谁都不建 `~/.opencode` 或其下任何东西(R1 第 4 项、D13) | P-05、P-10、P-13;`change-noprecreate.log`;失败照「密钥文件同步」一样拒绝 fork |
| D7 工具策略写入经既有 `codepuppy.*` 窄消息由主进程执行,读仍在 ext | P-03 A3;P-05;既有 sidecar→main 按 id 回复先例 |
| D8 引擎库:围栏关不住,只在读取处处理三类会活过本回合的记录(L1–L3);其余记录列为 R4 | P-06;A4 / A4b 两臂都成功 |
| D9 L2 只保留 `deny`(不保留 `ask`) | P-06;`ask` 排在 agent 规则之后会放松只读档的拒绝 |
| D10 缓存里的程序本体不在保证内(R2) | P-07;关闭需要主进程代下载 = 新子系统 |
| D11 改动之前留下的内容、硬链别名与仍在运行的旧代脱离进程不在保证内;不做 inode 重建、不审计旧内容 | P-08 `HL-KF.out`;同一窗口里对话本可直接写入任意内容,只关别名不能让那段时间留下的状态变可信;无迁移(用户级原则 6)。与 sibling D9 同向。**编排器确认(2026-11-20)**:接受,不做 inode 重建、不审计旧内容 |
| D12 体量 L;五片,各自留下可用产品:⓪ 删 W10、W19 两行(独立,先落,D15);① L1–L3(引擎两个已接管文件 + 新接管 `session/context.ts:136` 一行 + `packages/ext/src/policy/index.ts` 的 `ruleset()` 返回点过滤);② CF(暂不含 CF-9、CF-11)+ W2 / W6 删行 + 放行解析器认得拒写块、覆盖判定扣掉拒写、资格判定拦 CF 之内 + 计划器预建 + 主进程写 / 删显式文件、模型底表、种子与监听 + 登记簿 —— 必须一次合入,否则 sidecar 的写入会被拒、本代运行期放行会被停;③ 工具策略写消息 + `mutate` 串行 + 把 CF-11 加进 CF;④(在 ② 之后)`plan.ts` 接管与其登记(§4.8)+ CF-9 为整个 `~/.opencode` + 删 W16 —— 三者同一片,已有 `~/.opencode/plan` 的机器在旧路径不可写的同一刻拿到新路径;单独成片是为了让 ② 不夹带上游接管、保持原子 | 依赖关系见 §4;P-11、P-12、P-14 |
| D13 **owner 定(2026-11-20)**:计划目录移到引擎数据目录 `<XDG_DATA_HOME>/opencode/plan`(`path.join(global.data, "plan")`),接管 `packages/core/src/plugin/plan.ts` 的这一个路径值(§4.8);CF-9 为整个 `~/.opencode`,删 W16,谁都不建 `~/.opencode`(ADR-019 对计划助手也成立)。owner 原话(回复编排器的三选一,A = 改存到引擎数据目录):「我建议 A：改存到引擎数据目录」—— 同时是这次新增上游接管的同意。落选:允许围栏内只以目录形式建出 `~/.opencode` —— 预备好的目录树可改名或克隆进来(`DOT.out` f、g);主进程预建 `~/.opencode/plan` —— 与 ADR-019 owner 裁决冲突;不许建也不搬 —— 在没有 `~/.opencode` 的机器上拿掉计划文件这项能力 | P-08 `vnode-type` 一项、P-13、P-14;`DOT.out`、`DOT3.out`;ADR-019(2026-07-07);R1 第 4 项 |
| D14 运行期放行与 CF 共存:解析器只认渲染点写出的两种拒写表头与三种条目、按括号配平定块尾,读成 deny;已覆盖 = 在某条 allow 下且不在任何 deny 下(上级目录节点的 literal 只冻结节点,不扣,D18);CF 的目录位置并入 `checkWorkspaceDirectory` 的受保护关系,只拦同一或在内,原因取专属值 `protected-config`(排在既有 HOME / 状态根判定之后),界面一句「这个文件夹是 Code Puppy 或引擎存放配置的位置，对话里不能写入。」(规格 v1) | P-11;`PARSER.out`、`ATT-KF2-X1-*.out`;R1 第 1 项 |
| D15 删 W10、W19:二者的内容会被围栏外的 zsh 执行,删行后围栏内写入 EPERM;应用终端输出不变,唯一例外是 oh-my-zsh 形状的启动多一行 `rm: … Operation not permitted`(owner 2026-11-20「两件都同意」:保留修复,规格写明例外);W8(历史,只读进历史列表)保留 | P-12;`CFD/r1/run/Z.out`、`Z-pty-*.norm`;`18c897b7d7` `process-fence-zsh-startup.test.ts`;R1 第 3 项 |
| D16 会话行「只取 deny」落在会话行的每一处读取:引擎 `configured()`(既有 L2)、会话上下文 `session/context.ts:136`(新接管一行,owner 2026-11-20「两件都同意」即同意)、ext `ruleset()`(返回点过滤,交互与无人值守同一处);`schedule/check.ts:301` 在固定关闭的实验开关后面,不改。当时的退路(只在 ext 里补,Code Mode 目录里仍可能列出被拒的工具)不再需要 | P-06(实现期追加三条);`CFD/r3/SESSION-ROW.out`、`SNAPSHOT-ROW.out`;实现期返还 2026-11-20 |
| D17 软链一族到此收口(编排器裁决,片 ② 确认审查 R2):冻结的是配置路径的每个节点、真实路径的每个节点与每个配置路径节点的真实上级链;只出现在软链目标文字里的软链目录记为 R10(闭合 = INT-safety I-27 的逐段解析),写不进 profile 的路径节点记为 R11(丢节点、记一行,不拒绝 fork);§1 (a) 按此收窄,使其按原文成立 | 片 ② 终审 / R2;`impl-fence-slice2/evidence/` 的 `final3-red-*.log`、`r2-r11-red.log` |
| D18 覆盖判定把上级目录节点读成只冻结节点(#1804,设计裁决 2026-12-14,非 owner 批准事项;不增删任何用户可见的限制,AC-02 原文不变):目录种类下,deny literal 等于该目录**且**其下另有拒写规则时不扣(它是渲染点写的 CF / C1 上级目录节点),其下没有拒写规则的 literal(受保护文件、软链节点、N5 管道)照旧扣;候选修正 `1dd5094c58`(`process-fence-profile.ts:639-640`)判为正确,E9 的期望(批准包含 CF 位置的文件夹 ⇒ 签发,里面那一处仍 EPERM)不改。旧结论「literal 等于目录 ⇒ 不覆盖,走签发路径、多签一次无害」(§4.2 原契约、`plan.md:307`、`:309`)是有意的保守偏置;#1872(`4ea3f8e21b`)在 `server.ts:1166` 加了编译后核对、把「已覆盖」当成「profile 真的放得进写入」之后,这个偏置变成批准包含配置位置的文件夹必败(E9 红,`/tmp/ac1804b/pw.dbg1.log:24`「approved directory did not survive profile compilation」)。修正只改判定,不改 profile:渲染点不读它(`:486-495`、`:511`),计划器、工作区、Homebrew 只以 `deny: []` 调它;顺带 `server.ts:1134` 不再为已在放行之下的上级目录节点(W3 下的 userData、修订 2 B 的项目)多签一次。**实现形式由 D20 取代(R3 M1、M2)**:「其下另有拒写规则才不扣」(nodeOnly)只留在 "reach" 里;"directory" 改为与 seatbelt 相等的「里面写得到」;上级目录节点的 literal 只冻结节点、E9 照旧签发,这两条结论不变 | 读:`process-fence-profile.ts:486-495`(CF 上级目录节点 = 每条规则锚点的 dirname 链 + via,写成 `(deny file-write* (literal …))`)、`:511`(C1 同形)、`:639-640`;`server.ts:1134`、`:1166`。实测(observation,macOS 26.7.1,`sandbox-exec -f <profile>`;生产以 `-p` 传同一份文本(`execution-spawn-floor.ts:91`、`:245`),这里以 `-f` 作代理;`~/.cache/alpha-orch/2026-12-14/e9-coverage/` 的 `granted.sb`、`control-subpath.sb`、`control-noanc.sb`、`probe.sh`、`probe.out`。R3 后按 Codex Minor 重跑一次:逐项记 errno 并保留 stderr,原先手工追加在输出末尾的两项(改名进 A、改时间)并入 `probe.sh`;`probe.sh` sha256 `2615b5d22441…cfcec209896`,`probe.out` sha256 `d111bc2879ae…fdc663db`,上一版输出留作 `probe.out.v1`):`granted.sb` 取自 E9 计划器签发后的 profile(`/tmp/ac1804c/e9-after/planner-granted.sb`,只换路径前缀),关键三行 `(subpath ".../user-config") ; W1`、CF 块内 `(subpath ".../user-config/opencode")`、`(deny file-write* … (literal ".../user-config") …) ; CF 上级目录节点`。granted:文件夹里新建、建子目录并写入、改名子项、删子项、建软链 5 项 rc=0;经新软链写进 `opencode/`(报错出自 `sh:`,即链已建成、写入被拒)、把受保护文件硬链进文件夹、追加受保护文件、在 `opencode/` 里新建、把 `opencode/` 改名移走、`rm -rf opencode/`、文件夹本身 chmod、改时间、改名到 W1 之外、改名进另一个已放行目录 A,10 项全部 EPERM(`Operation not permitted`);事后在围栏外读:`opencode.json` 仍为 `{}`、`opencode/` 仍是 `[opencode.json plugin]`、文件夹仍在、A 里没有。两条已知的坏:control-subpath(那条 literal 换成 subpath)⇒ 新建、建子目录、建软链 EPERM,改名 / 删子项 ENOENT(前一步没建出来,不是围栏的拒绝),经软链写入那项在建链时就 EPERM(`ln:`),其余同 granted —— 证明探针看得见「盖住里面」;control-noanc(删掉上级目录节点那一行)⇒ 子项 5 项照常成功,chmod、改时间、改名进 A 都 rc=0,事后文件夹不在原处、`opencode/` 连同 `opencode.json` 随它整个进了 A(`protected=[]`)—— 证明那条 literal 冻结的正是节点本身,没有它受保护目录可被整个搬走。改名到 W1 之外三臂都 EPERM(目标不在放行内,不区分)。改名源的判法只在这一个带 literal deny 的文件夹上观察过。实现方回报(inference,未重跑):E9 前后四份 profile `cmp` 逐字节相同(已复核 `/tmp/ac1804c/e9-{before,after}/*.sb`)、`project-writable` 真引擎 15/0、`directory-write-approval` 16/0、`bin/check --static` 通过 |
| D19 主进程代引擎写按围栏判最终目标(#1804 R3 B1,设计裁决 2026-12-14,非 owner 批准事项;不增删用户可见的限制):文档生成的授权由「工作区可写」改为 `EngineWrites`(server 的 engineWrites = 本代已确认 profile 上的 `fenceAllowsWriteAt`);工作根、作业目录按 "directory",设计 PNG 的临时名与最终名、`.gitignore` 按 "file",最后一段不跟随软链;写入改为 `wx` 新建 + 同目录 rename,不再跟随围栏代码放下的软链。同一机制顺带收口改动之前对所有工作区都成立的两处:`.gitignore` 软链截断受保护文件、`<work>/<checkId>` 换成软链把作业文件写进受保护位置。唯一的行为变化:围栏开着而本代规则读不出时文档生成答不可用,与 `:1190` 同向,推断运行中不可达。落选:① 把落盘交给受围栏的文件工作进程(Codex 的建议,ADR-051)—— PNG 字节在主进程里产生,要新开一条 main → sidecar 的写字节通道,而判定所需的规则主进程已有;② 只核对 PNG 目标 —— 漏掉作业目录与 `.gitignore`;③ 规则读不出 ⇒ true —— 在这一缺陷状态下重开 B1 | 读(`1dd5094c58`):`server.ts:1299` 把 generationWrites 当文档宿主的 `writable`;`document-generation.ts:71` 只用它授权工作区;`document-chromium.ts:210-223` 只核对 PNG 目标在工作区 realpath 之内,`:107-110`、`:123-125` 的 mkdir 与 `:237-238`、`:264-265`、`:294` 的写入不判目标;`document-host.ts:107-110` 的 `writeFile` 跟随软链。复现路径(Codex R3 B1,读码):E9 签发后 `<proj>` 可写,`<proj>/opencode/x.png` 在工作区之内,不在围栏里的主进程把它写进受保护位置。证据义务见 R3 行(真 E9 profile;已知坏 `writes: () => true` 与原样 `writeFile` 必须红) |
| D20 覆盖判定分 directory / file / reach 三种,签发前另判路径分量(#1804 R3 M1、M2,设计裁决 2026-12-14,非 owner 批准事项;SBPL 不变,不增删用户可见的限制):"directory" = 文件夹里面两级渲染点写不出的名字(`\u0001`、`\u0001/\u0001`)都按 "file" 判(R4 由一级改两级),只有盖到里面的放行算,节点上的 literal deny 不扣 —— 与 seatbelt 相等,nodeOnly 删除;"reach" = 1dd5094c58 的判法 ∪ "directory",只用于不信任方向(容器 App、App 包、cargo 缓存);签发前 `fenceWritesAnyComponent` 判路径的任一分量能否被本代作为节点改写,能 ⇒ 不签、答 grant-failed。M1(只盖一级的 regex 让节点可写、里面不可写,1dd5094c58 跳过签发)与 M2(R11 丢掉子项后 via 父节点上只剩 literal,nodeOnly 为假,`:1166` 仍拒)都由同一语义得出,不分别打补丁。M2 取第三种处置,两份审查的建议都不取:agy 的「withVia 丢掉孤立的 via 父节点」改 SBPL,丢掉一个本该冻结的节点(D18 探针 control-noanc:没有它,受保护目录可被整个搬走);Codex 的「在调用方保留祖先规则的来源」—— 编译后的 profile 只有规则文本、没有来源,要多维护一份旁路数据。另一落选:"directory" 只认 subpath 放行 —— 会把版本管理器、pip、W8 这类匹配到里面的 regex 行判成不覆盖,多签、`:1166` 误拒 | 读(`1dd5094c58`):`process-fence-profile.ts:639-640`(nodeOnly)、`:327`(W21)、`:353`、`:357`、`:485`、`:254`(渲染点拒控制字符);`process-fence-workspaces.ts:411`、`:466-476`;`process-fence-plan.ts:212-226`、`:433`(R11);`server.ts:1166`。语义依据:D18 行的探针(literal 只冻结节点、subpath 盖住里面)。`\u0001` 不会出现在任何渲染出的规则里(`:254` 抛),所以只命中能匹配任意下一级名字的 subpath / regex —— 推断,由 profile 测试的已知坏钉住 |
| D21 围栏路径写法只有一个权威 `fenceRealpath`(I-87;owner 2026-12-15「这些也一并帮我处理。」授权处理;写法属设计裁决,SBPL 规则集不变,不增删用户可见的限制):渲染进 CF / C1 / W1 / 上级目录块的每个路径,以及要与这些规则文本比较的每个路径,都经 `fenceRealpath` —— 就是已有的 `canonicalWorkspacePath`(realpath 之后,`/System/Volumes/Data/…` 只在与去掉前缀的写法 dev:ino 相同时收成后者),不另写第二份规则。消费者与不改的地方见 §4.2「路径写法」。落选:① 维护一张 firmlink 表(系统 firmlink 随系统版本变,而按身份收拢的规则已经在);② 两种写法都渲染(profile 字节翻倍;allow 写成 D 本来就不生效,比较端仍要统一写法);③ 只在渲染点收拢(readWriteScope / engineWrites / judge 仍拿 D 去比 U 的规则,答错不变) | 测:`FI/k87/probe.sh`(sha256 `0c43aec1731c…`)→ `probe.out`(`556c11d633c5…`),macOS 26.7.1;同一 dev:ino 的 U / D 两种写法 × deny subpath / literal / regex、allow subpath、上级目录 literal:deny 写成 U ⇒ EPERM,写成 D ⇒ 两种写法的写入都 rc=0;allow 写成 D ⇒ 两种都 EPERM;上级 literal 写成 D ⇒ 改名 rc=0;对照组 deny 全部 ⇒ EPERM。`FI/k87/realpath.mjs`(`c102dd28a145…`)→ `realpath.out`(`7673fa320663…`):Node v24.22.1 与 Electron 42.3.3 的 native / JS realpath 对 D 输入返回 D、对 U 输入返回 U;Bun 一律收成 U(只在 bun 下测会漏掉这一类)。读(`ccc94c7f13`):`process-fence-profile.ts:869`(DATA_VOLUME)、`:872-883`(canonicalWorkspacePath)。已知坏(没有 D21 就红):① 在 Electron 下跑计划器(复用 `workspace-identity.cases.ts:90-106` 的做法:`Bun.build` 出 node 目标、`ELECTRON_RUN_AS_NODE=1` 运行;必须在 Electron 下跑,因为 Bun 自己的 realpath 把 D 收成 U,见 `realpath.out`),`XDG_CONFIG_HOME` 写成 D 时 CF / W1 / C1 的规则文本是 U;② sandbox 臂:按旧渲染(D)的 profile 写 CF 子项 rc=0,按新渲染 EPERM;③ readWriteScope 与 engineWrites 对 D、U 两种输入答同一个结果;④ `containerWrites` 对围栏可写区域里一个 D 写法的位置答 true(旧:false,`:1269` 拿 D 比 U 的规则);⑤ homebrew 前缀经 D 写法的软链解析时,homebrewFence 渲染成 U;⑥ 在 Electron 下跑计划器,`XDG_DATA_HOME` / `XDG_CACHE_HOME` 写成 D 时 W4 / W5 渲染成 U。原 ④(C1 引用守卫对 D 写法的引用同样拒)按 dev:ino 比较,没有 D21 也绿(`process-fence-plan.ts:682-697`),只留作回归检查(Codex Minor、agy Minor 1)。R4 设计审查补上的消费者:`homebrew-installation.ts:49`、`index.ts:707` / `:934`、`server.ts:1269` / `:1270`,以及 W3–W5、W8 的渲染输入(§4.3「渲染写法」;Codex M1 / M2、agy M2 / M3) |
| D22 签发只问上级分量,主进程按原路径登记(I-88;设计裁决,SBPL 不变,不加用户可见的限制,让今天答 grant-failed 的一类文件夹可用):settle(`process-fence-workspaces.ts:414`)与 new-path(`:477`)的 `fenceWritesAnyComponent(…, path)` 改为 `dirname(path)`;批准后建文件夹之前(`directory-write-approval.ts:107`)用 tracker 的 `ancestorsRewritable`(本代规则 + 本运行里别的代放行过的根,R4 设计审查 Codex M3),能改写上级 ⇒ 不建、答 grant-failed;登记(`:108`)带 `exact: true`,按「已存」判法并经 identity 缓存,不是它自己 ⇒ not-a-directory ⇒ grant-failed(`UserOpenedRegistry` 契约见 §4.2;`ipc.ts` 的打开路径不变)。`:1176` 编译后核对与 SBPL 不变。主进程用来代替 realpath 的检查 = 「上级都不能被围栏改写」+「登记时 canonical 恰是原路径」。落选:① 把 W21 的子节点也冻结(给 pnpm 全局安装加一条新限制,只有审查依据、没有 owner 原话;要做就作为待定意图提给 owner,本轮不做);② 签发后靠探针确认(探针证明不了签出的令牌解析到哪里,既有 R9) | 测:`FI/k88/probe.sh`(`4cb57b5f227d…`)→ `probe.out`(`0e585bf612d4…`),W21 同形 regex `^…/pnpm/[^/]+$`:A0 不签 ⇒ P 写不进;A1 只有 W21 ⇒ P 可改名、可换;A2 grant(P) ⇒ 写入 rc=0;A3 grant(P) 后 P 换成软链 ⇒ 每一臂 EPERM;A4 残留 `mv P P.old; mv store P; append` ⇒ rc=0;A5 不签发时把 store 挪到全局 / TMP 再追加 ⇒ rc=0,原地追加 ⇒ EPERM(对照);A6 grant(P/sub) 而上级 P 被换 ⇒ EPERM,先 mkdir 再挪的残留 rc=0;A7 Node `mkdirSync` recursive 跟着中间软链在外面建出 `out/made`。推:A4 不增加围栏能到的地方(A5 同一个挪动不需要令牌;跨卷 EXDEV 未测);mkdir 与登记之间的换链由 `exact` 关住(读:`process-fence-workspaces.ts:252-261`、`:363-376` 今天是打开判法、会跟随;`process-fence-profile.ts:980-981` 已存判法)。已知坏:① `<pnpm>/<proj>`(W21 下、上级不可写)批准 ⇒ granted,引擎写得进(旧:grant-failed);② mkdir 之后、登记之前 P 换成指向外部的软链 ⇒ refused,外部没有任何放行;③ 中间分量是围栏可改写的软链 ⇒ 不 mkdir,外面没有新目录;④ 上级可改写 ⇒ grant-failed;⑤ new-path 注入「只盖节点」的覆盖 ⇒ 签发(只到单元层);⑥ 别的代放行过的根盖住 location 的上级、本代规则不盖 ⇒ 不 mkdir,答 grant-failed(旧:先 mkdir,mkdir 会跟着那一代放下的软链建到外面,A7)。残留(推):上级检查与 mkdir 之间只在并发签发或新的一代时有窗口,那时至多建出空目录,`exact` 登记答 not-a-directory,不签;上一次应用运行留下的脱离进程不在本运行的 carried 里(与 R6 同类) |
| D23 只被上级目录 literal 冻结的节点,请求写它本身时走文件夹批准(I-89;设计裁决,SBPL 与 `planWriteApproval` 不变,把今天答 protected 的一类请求变成可批准,不加限制):readWriteScope 按 §4.2 契约判 frozenOnly(节点不是受保护位置本身(`protectedTargets`)∧ 不在任何 subpath / regex deny 之下 ∧ 有拒写规则在它下面(`fenceDenyBeneath`,regex 取字面前缀))与 asFolder(节点还不存在,或请求的 `directory` 就是它);两者都成立 ⇒ 本代已放行它里面答 writable,否则 needs-approval(realDirectory = 节点),资格由 `planWriteApproval({ absolute: 节点, directory: 节点 })` 的文件夹规则给;之后全走 D22 的文件夹批准路径(上级检查、主进程 mkdir、`exact` 登记、`:1176` 核对)。主进程能建出它而围栏代码不能,所以建出的就是规则里那个名字。落选:① 去掉节点 literal 让围栏自己建(B4:节点可被换走,CF 子树跟着被换);② 走 new-path(new-path 只签不建,`:1176` 对 literal 节点必拒;且只限 HOME 直属) | 测:`FI/k89/probe.sh`(`798694dcd1e0…`)→ `probe.out`(`ea4f8d64c39e…`):B0 围栏内 mkdir 冻结节点 ⇒ EPERM,B1 去掉 literal 的对照 ⇒ rc=0;B2 主进程建 P、W1 放行后,P 里面的写 rc=0,P 的改名 / rmdir 与 CF 子项的改动 EPERM;B3 不签发 ⇒ EPERM;B4 去掉上级 literal ⇒ 改名换入能落到 CF 子树(rc=0),对照留 literal ⇒ EPERM。读(`ccc94c7f13`):`server.ts:1206-1207`(今天答 protected)、`directory-write-approval.ts:98`、`:107-111`、`packages/ext/src/policy/index.ts:306-321`、`:376-378`(批准后按 `{P,P}` 复核,不是 writable / fixed 即 not-offered)、`process-fence-profile.ts:966-978`(configFenceRoots 只拒同一对象或在其内)。推:regex deny 那一条排除按「不确定就当受保护」写,未测;整条链没有端到端跑过。已知坏:① 还不存在的冻结节点 ⇒ needs-approval(旧:protected);② 端到端(真 profile + sandbox):批准后节点里的文件落地,CF 子项仍 EPERM;③ 还不存在的 CF 文件 literal 仍 protected;④ 已存在的冻结节点:请求 `{P,P}` ⇒ writable(本代已放行)或 needs-approval;`mv P` / `rmdir P`(`directory` 是上级)⇒ protected;⑤ 两级都不存在的冻结节点 `~/x/y`:请求 `~/x/y` ⇒ 主进程建出两级、只签 `~/x/y`,`~/x` 仍冻结;⑥ 批准建出 P 之后 ext 复核 `{P,P}` ⇒ approved(按 3e15e2208d 的契约:P 已存在 ⇒ protected ⇒ not-offered,Codex M4、agy M1);⑦ 受保护目录本身、下面另有受保护文件 ⇒ protected(按 3e15e2208d 的契约:当作冻结节点,可批准,Codex M5);⑧ dat-files 目录(下面只有 regex deny)⇒ 算冻结节点,走文件夹批准 |
| D24 C1 在当前桌面根补齐旧名与残留名(I-90,核实为真;设计裁决,只加 C1 条目 —— 围栏内本来没有理由读写桌面根下这些名字,不加用户可见的限制;所有权切分见 §8):`credentialLayout`(`codepuppy-secret-files.ts:192-211`)把 `:201-202` 对旧根已有的枚举(六个键 × 当前名与旧名;`secrets` / `mcpSecrets` 为目录,其余为文件)抽成按根取的一个函数,同样施于 `userDataPath`,替换 `:199-200` 只列当前名三项的那一行;旧根照旧。所有 C1 消费者经同一函数自动带上:`codepuppy-credential-table.ts:24`、`:35`(mainCredentialLayout)、`package-mcp-activation.ts:377-378`、`server.ts:964`、`process-fence-plan.ts:367`。落选:① 迁移时不拷旧名副本(S14 的复制白名单归 ADR-053 与迁移设计,本设计不改);② 清理时删掉副本(ADR-052 的清理只到获准退役的扩展条目,删凭据副本是数据处置,且不解决清理失败那一半) | 读(`ccc94c7f13`,未跑):(a) `user-data-migration.ts:25-32` 的 USER_FILES 含 `...Object.values(LEGACY_USER_DATA)`(`:31`),`:83-85` 只在两种名字都在时丢旧名、`:85` 发布 ⇒ 旧名凭据副本进当前根;生产代码里再没有地方改名或删除它们(`LEGACY_USER_DATA` 定义在 `legacy-data-names.ts:11`,生产代码里只被 `user-data-migration.ts` 与 `codepuppy-secret-files.ts` 引用,`git grep -ln LEGACY_USER_DATA -- packages`),`layout-cleanup.ts` 不处理 `alpha-*`;当前根的 C1 只有 `codepuppy-auth.json`、`codepuppy-byok-keys.json`、`codepuppy.env`(`codepuppy-secret-files.ts:199-200`)⇒ 当前根的 `alpha-auth.json`、`alpha-pkce.json`、`alpha-byok-keys.json`、`alpha.env`、`alpha-secrets/`、`alpha-mcp-secrets/` 围栏内可读。(b) `layout-cleanup.ts:92-93` 的 `rmSync` 失败被吞,`:158` 只核对保留的键,`:163` 照写完成标记 ⇒ 残留的 `codepuppy-pkce.json`、`codepuppy-secrets/`、`codepuppy-mcp-secrets/` 同样不在 C1。已知坏:① 当前根夹具放 `alpha-pkce.json`、`codepuppy-pkce.json`、`alpha-secrets/x` ⇒ 三者都在 `credentialLayout(…).fence` 里(旧:不在);② sandbox 臂:按生产渲染的 C1,围栏内读当前根的 `alpha-pkce.json` ⇒ EPERM(旧:读得到);③ 用户数据迁移发布(`user-data-migration.ts:85`)期间,桌面根下不出现 `.sovereignty-*` 临时副本(旧:`sovereignty-migration.ts:122-130` 把每个文件的临时副本建在目标旁边,即桌面根,C1 之外)。R4 设计审查补充(Codex M6):`publishMigrationFiles(staging, target, manifest, temporaryDirectory?: string)` 增一个可选参数,缺省照旧 `dirname(file)`;用户数据那一处传 `:64` 的迁移目录 `join(migrationDirectory(userData), "user-data")`(在 C1 的 `paths.migrations` 之内,`codepuppy-secret-files.ts:198`;同卷,`linkSync` 照常,推);引擎数据两处(`engine-data-migration.ts:119`、`:173`)不传。迁移跑在 sidecar 之前(`index.ts:609-619` 早于 `:1479`),暴露面只有崩溃残留;改动之前留下的 `.sovereignty-*` 不处理(推);EXDEV 未测。`writeFileAtomicSync` 的临时名在目标旁边(`ext-atomic-fs.ts:93-101`),凭据写者的目标都在 C1 的 `credentials/` 之下 —— 未逐个写者核实 |

| 轮/审查版本与范围 | 审计方 | finding 及处置 | 改了什么/验证证据 | 没改的及去向 |
| --- | --- | --- | --- | --- |
| R1 · 4875af11e2 · 全文 | Claude Opus 审查员(只读,非作者) | 1 Blocker:0.2.6 解析器见到放行块后的拒写块即抛,CF 落地后新项目永远拿不到放行 → **采纳** | §2 P-11;§4.2 解析与覆盖契约;§4.3 资格判定;§5 两行;§6 I5、E9;§10 D12 ②、D14。`r1/parser.ts` → `PARSER.out`:0.2.6 解析器对 P0 解析出 22 条,对 KF2 与 C1 上级目录块抛(已知的坏成立),对 C1 读写块静默放过;`ATT-KF2-X1-config.out`:X1 放行包含 CF 位置的目录后 11 项攻击仍拒、6 项普通写入落盘 | E9 的「改后放行照常、文件落盘」一臂要实现后在真引擎上跑 |
| R1 · 4875af11e2 · 全文 | Claude Opus 审查员(只读,非作者) | 2 Major:保证 (a) 的软链一句写宽了 → **收窄宣称,不加机制** | §1 (a) 改写;§2 P-08 加一项;§6 R8;E1 加保证外对照。`r1/reset.sh` + 嵌套链臂 → `NESTED.out`:P0、KF2 两臂经 `~/.config/opencode/plugin` 写入都落到链目标 | 关闭 R8 需逐 fork 遍历用户目录树 —— 意图候选,交编排器 |
| R1 · 4875af11e2 · 全文 | Claude Opus 审查员(只读,非作者) | 3 Major:W10 是出口,W19 同类 → **采纳,独立成片 ⓪ 先落** | §2 P-12;§4.1 不在 CF 表加 W8 一行;§4.2 W 行;§4.7;§6 E10;§10 D12 ⓪、D15。`r1/z.sh` + `z-render.ts` → `Z.out`(假 HOME):(i) 生产 profile 下两处写入成功,围栏外 zsh 执行了植入内容 —— 通过;(ii) 删两行后 EPERM、不执行 —— 通过;(iii) 应用终端形状三种 rc 删行前后输出逐字相同 —— 通过,无新可见消息。系统 rc 实读:`/etc/zshrc:74` 载入 `/etc/zshrc_$TERM_PROGRAM`,后者在启动时 source 会话文件再删 | 无 |
| R1 · 4875af11e2 · 全文 | Claude Opus 审查员(只读,非作者) | 4 Major:不得预建 `~/.opencode`(ADR-019) → **采纳冲突;返还编排器** | §1 (a) 末句;§2 P-08 `vnode-type` 一项、P-13;§4.1 CF-9;§4.2 W16;§4.3 预建撤回;§6 I4、E2;§10 D4、D6、D13。`r1/dot.sh` → `DOT.out`:KF2 下 mkdir 字面量成功(a、a2)、字面量处软链与普通文件被拒(b、c)、懒建后 `opencode.json` / `plugin/` 被拒而 `plan/x.md` 落盘(d1–d3)、`plan` 换成软链后按解析后路径判(e1 落、e2/e3 拒)、改名移走与 chmod 被拒(h)、替换空 `~/.opencode` 被拒(i)—— 规定臂全部通过;但把预备好的目录改名(f)或克隆(g)到不存在的 `~/.opencode` 成功 —— 没有 profile 形式能表达要求,按处置不造机制 | D13 当时待定;计划助手流程、所在档位、用户所见写在 P-13。R2 期间 owner 定为计划目录移到引擎数据目录(D13、§4.8) |
| R1 · 4875af11e2 · 全文 | Claude Opus 审查员(只读,非作者) | 5 Major:`/.vol/<dev>/<ino>` 写法 → **实测,无需加规则** | §2 P-08 一项;§6 E1。`r1/volcase.sh` → `VOLCASE.out`:subpath / literal / regex 三行各自经 `/.vol` 追加与改名覆盖,另加 subpath 目录里经 `/.vol` 新建 —— KF2 与 KF2datCS 全部 EPERM、目标不变;P0 对照全部成功;改后在 0.2.6 上重跑全矩阵 `MATRIX-KF2.out`、`HL-KF2.out`(硬链结论同 P-08,R6) | 无 |
| R1 · 4875af11e2 · 全文 | Claude Opus 审查员(只读,非作者) | 6 Minor:`*.dat` 行的大小写 → **采纳显式写法** | §2 P-08 一项;§4.1 CF-7;§4.2 正则。`VOLCASE.out`:`.DAT` / `.Dat` 新建、改名覆盖成 `DEFAULT.DAT`、经大写名追加、literal 行三种大小写写法 —— 全部 EPERM,P0 全部成功;大小写敏感写法的对照臂 KF2datCS 同样拒绝(本机卷上 seatbelt 不分大小写),设计仍写显式 `[dD][aA][tT]` | 无 |
| R1 · 4875af11e2 · 全文 | Claude Opus 审查员(只读,非作者) | 7 Minor:ext `mutate` 两行改写互相覆盖 → **采纳** | §4.5 串行一条;§6 架构表、E6 并发臂。依据 `policy/resolver.ts:248-262`(读写之间今天无 await) | 并发臂要实现后跑 |
| R1 · 4875af11e2 · 全文 | Claude Opus 审查员(只读,非作者) | 8 Minor:`ext-receipt-v2.ts` 读法会写证据文件 → **改措辞** | §2 P-05;§4.7;§6 I2、E5。`ext-receipt-v2.ts:551-558`(仅 `!sideEffectFree` 时写、失败被吞);sidecar 两处调用 `engine-explicit-config.ts:188`、`ext-disabled-injection.ts:33` 都带 `sideEffectFree: true` | 无 |
| R1 · 4875af11e2 · 全文 | Claude Opus 审查员(只读,非作者) | 9 Minor:引擎用例在会话行写 `allow *` → **记给 plan.md(只改测试)** | §6 E7 加一句 | plan.md 落实 |
| R1 · 4875af11e2 · 全文 | Claude Opus 审查员(只读,非作者) | 10 Optional:去掉启动文档两项路径 → **采纳** | §4.4;§6 架构表;§10 D6。sidecar 今天就在用 `explicitConfigPath(userDataPath)` 与同目录 `models.json`(`codepuppy-config-injection.ts:669-671`、`:783-795`);模型底表以文件存在判 | 无 |
| R1 · 4875af11e2 · 全文 | Claude Opus 审查员(只读,非作者) | 11 ARCH-NOTE:W2 / W6 删行 → **不改** | — | — |
| R1 · 4875af11e2 · 全文 | Claude Opus 审查员(只读,非作者) | 12 Out-of-round:(a) R4 前提;(b) 计划目录软链 + 计划助手路径串放行;(c) C1 行 → **(a) 采纳;(b) 核对;(c) 由第 1 项覆盖** | (a) §6 R4 加 `provider.use` 白名单前提(`codepuppy-models.ts:359-361`、`credential-settings.ts:28-52`、`gitlab.ts:268-272`、`cloudflare-ai-gateway.ts:51`);(b) `DOT.out`:`plan` 换成指向工作区的软链后写入落到链目标,P0 与 KF2 相同(e1);指向 `~/.config/opencode` 时 P0 写入成功、KF2 按解析后路径拒绝(e3)—— 第 4 项的结果没有让它变坏;定下的 D13(计划目录移到引擎数据目录)同样不放宽(`DOT3.out` e1、e3–e5);(c) §4.2 解析文法含 C1 两种表头与往返测试 | (b) 的意图待决项由编排器记;(c) 指向兄弟设计的说明由编排器加 |
| R2 · 6e372bc83f · 修订范围 | Claude Opus 审查员(只读,非作者) | 1 Major:§4.2 解析文法(要求单独一行 `)` 收尾)与本设计自己渲染的块、兄弟设计的 C1 块、实验 profile 的收尾写法相反,照文法实现会对自己的块抛错、退回 R1 Blocker → **采纳** | §4.2 文法改为:行首表头两种;条目只有渲染点写出的三种;块在引号外括号配平处结束,收尾括号可在最后一条条目行末、可带 `;` 注释;单行块合法;其余含 `file-write` 的一律抛;C1 按兄弟设计的渲染同样适用。保留 E9 往返检查(含 CF;含 CF + C1),文法与渲染任一侧单独改动必须变红;D14 同步 | 无 |
| R2 · 6e372bc83f · 修订范围 | Claude Opus 审查员(只读,非作者) | 2 Minor:D13 未定却有多处默认了某个选项 → **采纳;随后 owner 2026-11-20 定 D13(计划目录移到引擎数据目录),按定下的形状统一改写,不再逐处标「随 D13」** | front-matter summary;§1 (a)、对话侧拒绝一句、新增「计划文件的位置」一行(给规格);P-14;§4.1 CF-9;§4.2 渲染类型与草图去掉留口形状、删 W16;§4.3 不预建;新增 §4.8(接管 `plan.ts:31` 与登记义务);§6 架构表、I4、E2、E11;§10 D2、D4(撤回)、D6、D12(片 ④:`plan.ts` 接管 + CF-9 整个 + 删 W16 同片,② 保持原子)、D13(已定,落选项各留一句)。证据 `CFD/r1/run/DOT3.out`(KF3 全部按要求、P0 全部成功) | 真引擎臂(计划文件落在新位置、工具卡显示该路径)待实现出示 |
| R2 · 6e372bc83f · 修订范围 | Claude Opus 审查员(只读,非作者) | 3 Minor:「文件在 = 本代有模型底表」会让 `CODEPUPPY_MODELS_DISABLE` 失效(今天缺席时不删旧文件,`codepuppy-config-injection.ts:669`、`:677`;`codepuppy-models.ts:137`) → **采纳** | §4.4:`models` 缺席或底表为空时主进程 fork 前删除 `models.json`,删除失败响亮拒绝 fork;§5 失败表同一行;E5 加逃生阀臂(旧文件留下即红) | 无 |
| R2 · 6e372bc83f · 修订范围 | Claude Opus 审查员(只读,非作者) | 精确性备注:Z 实验(iii)「不写会话文件」是推断,「不出现 `.zcompdump`」是实测;片 ⓪ 要改的测试 → **采纳** | P-12、E10 改措辞;E10 加 plan.md 注意:`process-fence-profile.test.ts:80-81`、`:172-173`,`process-fence-write-sites.test.ts:105`,`custom-provider-truth.test.ts:81` | 无 |
| 实现期返还 · 片 ① 计划 · §4.6 与保证 (b) | 实现方(片 ① 计划,实验在临时副本) | (a) ext 自己读会话行,无人值守分支不调引擎判定 → **采纳并扩大**:另查出引擎会话上下文也直接读会话行;(b) wellknown 来源仍收到 manifest 请求 → **保证外,记残留** | P-06 追加;§4.6 L2 改为三处读取并接管 `session/context.ts:136`(owner 2026-11-20「两件都同意」);I3;E4 加两臂;E7 更正;R9;D16;D12 ①。证据 `CFD/r3/SESSION-ROW.out`(7 臂)、`SNAPSHOT-ROW.out`(2 臂) | 无 |
| 实现期返还 · 片 ② 计划核对 · 契约文字 | 实现方(片 ② 计划) | 规格 v1 要求受保护位置之内的文件夹有专属一句 → **采纳**:原因值 `protected-config`;`writeEngineConfigFiles` 结果带 `userError`;三项原样搬进 `engine-explicit-config.ts`;`UPDATER_STORE` 唯一权威;启动文档先于计划围栏构建;坏掉的软链 → **留档** | §1;§4.3(资格判定与消费者清单、`UPDATER_STORE`);§4.4;§5;§6 被否决的替代;D14;留档删「交给规格」一行、加坏软链一行 | 无 |
| 实现期返还 · 片 ⓪ 实测 · P-12 / E10 / D15 | 实现方(片 ⓪,`fix/fence-drop-zsh-rows` `18c897b7d7`) | 三种 rc 形状按构造无差别;仿 oh-my-zsh 形状多一行 `rm` 报错 → **owner 选定保留修复、规格写明例外**(owner 2026-11-20「两件都同意」) | P-12、E10、D15;留档加 `ZSH_COMPDUMP` 一行(意图候选) | 无 |
| 实现期返还 · 片 ② 单元 B 检查点审查(含其前的检查点审查)· 修订 2 | 两轮独立检查点审查 + 实现方 | 显式文件合成一次、在官方连接器恢复之后;环境根总是在列;0700 / FSWatcher `error` / 登记簿结构断言;计划前资格判定与计划同一套环境解析;解析器拒通配 `file*` → **照录为契约事实**;`CODEPUPPY_ENV_FILE` → **并入 CF-4**;位置上方项目里的软链 → **在保证内,上级目录沿配置路径再算一遍**;目录位置是坏软链 → **拒绝 fork 为预期** | §2 P-04、P-08;§4.1 CF-1、CF-4;§4.2;§4.3;§4.4;§4.7;§5;E1;D2、D3;留档坏软链一行。证据 `CFD/r4/B-link.out`、`C-mkdir.out`;`impl-fence-slice2/evidence/reviewB1-red.log`、`reviewB2-red.log`、`reviewB3-red.log` | 无 |
| 实现期返还 · 片 ② 单元 C 终审(R1) | 终审审查方 + 实现方 | env 文件真实路径落在 `/dev` 下会让 `/dev/null` 全树 EPERM → **不出那条**;两跳软链的中间真实目录 → **冻结每个配置路径节点的真实上级链**;写不进 profile 的节点 → **只丢节点**;节点同一性 → **按 device + inode**;写入矩阵补正向对照与 `~/.config` 改名臂 → **采纳** | §1 (a);§2 P-08;§4.1 CF-4;§4.2;§4.3;§5;E1;D2。证据 `impl-fence-slice2/evidence/final2-red-*.log`、`final3-red-*.log`、`final4-red.log`、`final6a-red.log` | 无 |
| 实现期返还 · 片 ② 确认审查 R2 | 确认审查方 + 实现方 + 编排器裁决 | env 文件是指到 `/dev` 的软链时链节点也不冻结 → **只丢 `/dev` 下那条**;软链一族 → **收口为残留 R10 / R11,§1 (a) 收窄**;launchd 环境 → **实测不可改,留档**;相对 `HOME` → **意图候选** | §1 (a);§2 P-04、P-08;§4.3;§5;§6 R10、R11、E1、E5;D17;留档两行。证据 `impl-fence-slice2/evidence/r2-1-red-*.log`、`r2-r11-red.log`;`CFD/r4/LAUNCHD-*.out` | 无 |
| 实现期修订 3 · `1dd5094c58` 代码 + `af6b438b0c` 设计 · D18 范围 | Codex gpt-6.3-astra xhigh(只读,非作者;RECOMMEND BLOCK) | B1 Blocker:E9 之后主进程把 generationWrites 当文档宿主授权,`<proj>/opencode/x.png` 会被主进程写进受保护位置;`.gitignore` 写入不核对最终文件 → **采纳,D19**:按最终目标判,`.gitignore` 与作业目录同一机制收口;Codex 建议的「交给受围栏执行端」不取(D19 落选 ①) | §4.2 契约块 `EngineWrites` / `fenceAllowsWriteAt` / engineWrites、消费者表 `:1299` 行、「主进程代引擎写(D19)」一条;§10 D19。证据义务交实现方:真 E9 profile 下 `<proj>/opencode/x.png` 被拒且不落盘、`<proj>/out.png` 落盘、作业目录软链被拒、`.gitignore` 软链不截断目标;已知坏 `writes: () => true` 与原样 `writeFile` 必须红 | 判定到写入之间中间路径分量可被换掉(推断,未测),见 §4.2 D19 残留 |
| 实现期修订 3 · `1dd5094c58` 代码 + `af6b438b0c` 设计 · D18 范围 | Codex gpt-6.3-astra xhigh | M1 Major:`:639-640` 在任一放行盖住目录节点时就忽略祖先 literal;W21 的一级 regex(`XDG_CONFIG_HOME=~/Library/pnpm/store`)让节点可写而里面仍拒,`process-fence-workspaces.ts:411` 跳过签发 → **采纳,D20**:"directory" 只认盖到里面的放行;另加签发前路径分量检查,只盖一级的行之下的文件夹如实答 grant-failed | §4.2 第二块一句、`processFenceRulesCover` 三种 kind、签发规则;§10 D20。测试交实现方:profile 测试加 W21 一级 regex 组合(directory 假、reach 真、file 真;加 subpath 对照为真;版本管理器行为真);工作区测试 `<pnpm>/proj` ⇒ grant-failed 且不调 grantWrite、`<pnpm>/store` ⇒ grantWrite 并过 `:1166`、已知坏 1dd5094c58 ⇒ 不签而答 granted | 只盖一级的行之下的文件夹做不到可写 —— 留档 |
| 实现期修订 3 · `1dd5094c58` 代码 + `af6b438b0c` 设计 · D18 范围 | Codex gpt-6.3-astra xhigh;agy gemini-4-carbon high(其 Minor 1 是同一问题) | M2 Major:R11(`process-fence-plan.ts:433`)丢掉名字含 `"`、`\`、控制字符的子软链,via 父节点只剩 literal、没有子项拒写,nodeOnly 为假,`:1166` 仍拒批准 → **采纳,R11 保持**;处置取第三种:D20 的 "directory" 不再看「其下有没有拒写」,两份审查的建议都不取(D20 落选) | §4.2 第二块与契约注释;§10 D20。测试交实现方:plan 测试 `CODEPUPPY_ENV_FILE` 经 `L"ink`(指向项目外)⇒ unexpressed 含该路径、deny 含项目根 literal、项目根 directory 真、file 假;已知坏 1dd5094c58 ⇒ directory 假 | 无 |
| 实现期修订 3 · `1dd5094c58` 代码 + `af6b438b0c` 设计 · D18 范围 | Codex gpt-6.3-astra xhigh | Minor:§4.2 原 `:226` 仍写 #1872 之前 `server.ts:621-632` 的并入实现,`process-fence-profile.ts:515-523` 仍称只用于拒绝签发 → **采纳**;Minor:探针把一切非零退出记作 EPERM、丢掉 stderr,追加操作不在脚本里 → **采纳,重跑一次**;ARCH-ZOOM-OUT:同一个覆盖谓词同时担当避签、可写证明与宿主授权(`server.ts:1134`、`:1166`、`:1299`)→ **采纳为本轮的结构更正**:一种问法一个判据(directory / file / reach、`fenceWritesAnyComponent`、`EngineWrites`),宿主授权从覆盖谓词分出去,不另做更大的重构 | §4.2 原 `:226` 一条换成消费者表、签发规则与 D19 三条;注释改写交实现方(`process-fence-profile.ts:36-41`、`:512-523`、`:622-627`;`server.ts:194-199`;`document-generation.ts:35`;`process-fence-workspaces.ts:402-409`、`:423-425`);§10 D18 证据栏换成逐项 errno | 无 |
| 实现期修订 3 · `1dd5094c58` 代码 + `af6b438b0c` 设计 · D18 范围 | agy gemini-4-carbon high(只读,非作者;RECOMMEND MERGE,0 Blocker / 0 Major / 3 Minor) | Minor 1:同 Codex M2,建议 withVia 丢掉孤立的 via 父节点 → **问题采纳,建议不取**(改 SBPL、丢冻结节点,D20 落选);Minor 2:`process-fence-profile.ts:40-41`、`:515-523` 注释与现行判定相反 → **采纳**(同 Codex Minor);Minor 3:§4.2 / D18 消费者清单漏 `readWriteScope`(`server.ts:1197-1199`,"file")、`bundleWrites` / `processFenceRulesReachBundle`(`:1260`)、`containerWrites`(`:1259`)、`openDocumentGeneration`(`:1299`),且 `:226` 过时 → **采纳** | §4.2 消费者表逐行给出 kind 与偏向;其余同上两行 | 无 |
| 实现期代码审查 R4 · `2abd39916f`(D19/D20 实现)| agy gemini-4-carbon high(只读,非作者;RECOMMEND FIX-THEN-MERGE,0 Blocker / 1 Major / 2 Minor) | Major:检查记录(`shared/document-check-records.ts:26-31` documentCheckRoot,经 `document-host.ts:132`、`document-checks.ts:96`、`:126`、`:172`)先 `mkdir(root, { recursive: true })` 再核 realpath,`.document-output` 或 `<id>` 被换成软链时主进程先在链的目标下建出目录 → **采纳,D19 同一不变量漏列的使用点**:逐级建、不跟链,建下一级之前核上一级 realpath;`writeDocumentRecord` 临时文件加 `wx`。Minor 1:"directory" 只探一级,`~/Library/pnpm`(W21 行的父目录)被判里面可写而二级写入被拒,1dd5094c58 下它会签发 → **采纳**:探两级(本表 D20 行与 §4.2 契约同步改)。Minor 2:`directory-write-approval.test.ts` 的 generationWrites 替身不看 kind,`:98` 退回旧判法仍全绿 → **采纳**,在该文件补用例 | §4.2;`document-check-records.ts`;`process-fence-profile.ts` "directory";`directory-write-approval.test.ts` | 无 |
| 实现期代码审查 R4 · `2abd39916f` | Codex gpt-6.3-astra xhigh(只读,非作者;中途被模型服务方的安全过滤截断,无结论,只留下两条线索) | 线索 1:`XDG_CONFIG_HOME` 写成 `/System/Volumes/Data/Users/...` 时 CF 规则按这个写法渲染,工作区按 `/Users/...` 渲染,engineWrites 判 `<proj>/opencode/x.png` 可写 → 编排器实测(sandbox-exec,2026-12-14):seatbelt 只按 `/Users/...` 写法匹配,`/System/Volumes/Data/...` 写法的 deny 对两种写法的写入都不生效,所以引擎自己同样写得进,主进程与引擎一致,**D19 成立**;缺口在渲染(规则用了 firmlink 写法,围栏对这份配置失效),改动之前就如此、只有用户自己这样写环境变量才出现 → **意图候选**。线索 2:作业目录判定到页面写入隔着渲染 → **残留措辞改正**(D19 残留一条),能落的文件名不变 | §4.2 D19 残留 | 意图候选:firmlink 写法的配置路径;已由 D21 处置(实现期修订 4,2026-12-15) |
| 实现期修订 4 设计审查 · `3e15e2208d` · D21–D24 | Codex gpt-6.3-astra xhigh(只读,非作者;RECOMMEND FIX-THEN-MERGE,6 Major / 1 Minor);agy gemini-4-carbon high(只读,非作者;RECOMMEND FIX-THEN-MERGE,1 Blocker / 3 Major / 2 Minor) | Codex M1 Major + agy M3 Major:D21 没覆盖全部比较入口 —— `homebrew-installation.ts:28`、`:32`、`:49`,`container-connectors.ts:105`、`:166`,`server.ts:1269-1270`;agy Minor 1 另指 `index.ts:707`、`:934` 两处 `eligibility.realpath` → **采纳** | §4.2 `fenceRealpath` 用法与消费者表;§4.3 调用点清单:`homebrew-installation.ts:49`、`index.ts:707` / `:934` 换成 `fenceRealpath`,`server.ts:1269` / `:1270` 入参只换写法(调用方已解析过,只差写法,不再跟随一次软链);§10 D21 已知坏 ④⑤⑥。读:`homebrew-installation.ts:40-52`、`index.ts:705-709`、`:932-936` | `plugin-command-fence.ts:28` 经 `credentialReferenceGuard` 按 dev:ino 比较(读,`:27`),不改;`container-connectors.ts:105` 自身不改;`app-endpoints.ts:74` 只影响可用性 → 留档 |
| 实现期修订 4 设计审查 · `3e15e2208d` · D21–D24 | Codex gpt-6.3-astra xhigh;agy gemini-4-carbon high | Codex M2 Major + agy M2 Major:换掉 `deps.realpath` 统一不了 W3–W5、W8 的渲染(`engine-paths.ts:44-49` 留 XDG 原写法,`process-fence-plan.ts:599` 原样交给渲染)→ **采纳** | §4.3「渲染写法」:预建(`:543-549`)之后取 `renderRoots` / `renderUserData` / `renderState`,只交给 `:598-601` 的 `trimUntilCompiles`;`plan.roots`(`:612`)不变;§10 D21 已知坏 ⑥。读:`process-fence-profile.ts:396-430` | `<dataHome>/opencode` 这类子目录本身是软链时不解析(残留,推) |
| 实现期修订 4 设计审查 · `3e15e2208d` · D21–D24 | Codex gpt-6.3-astra xhigh | Codex M3 Major:D22 的上级检查只读本代规则,而旧代进程可能还活着、历史可能被裁掉;`exact` 登记撤不回已经发生的 mkdir → **采纳** | §4.2 tracker 新方法 `ancestorsRewritable(path, generation)` = 本代 `generationWrites` ∨ `carriedFromOtherGenerations`,进 `directory-write-approval.ts:14` 的 Pick;settle、new-path 与 `:107` 的 mkdir 共用;§10 D22 已知坏 ⑥。读:`carried` 是本运行的表,裁剪只少渲染、不删表项(`process-fence-workspaces.ts:273-285`、`process-fence-profile.ts:1081`) | 残留(推):检查与 mkdir 之间只在并发签发或新的一代时有窗口,至多建出空目录,`exact` 登记答 not-a-directory、不签;上一次应用运行留下的脱离进程不在 carried 里(R6 同类) |
| 实现期修订 4 设计审查 · `3e15e2208d` · D21–D24 | Codex gpt-6.3-astra xhigh;agy gemini-4-carbon high | Codex M4 Major + agy M1 Major:D23 主进程建出 P 之后,ext 按 `{P,P}` 复核,P 不再 missing ⇒ protected ⇒ not-offered,并让模型别再重试(`packages/ext/src/policy/index.ts:376-378`、`display.ts:234-236`)→ **采纳** | §4.2 readWriteScope 加 asFolder(节点还不存在,或请求的 `directory` 就是它),本代已放行里面答 writable;§10 D23 已知坏 ④⑥。读:`packages/ext/src/policy/index.ts:306`、`:318-321` | 模型照原样重试 `mkdir P` 得 EEXIST —— 结果如实,不加机制;端到端未跑 |
| 实现期修订 4 设计审查 · `3e15e2208d` · D21–D24 | Codex gpt-6.3-astra xhigh | Codex M5 Major:frozenOnly 分不清纯上级节点与本身也是受保护文件的节点(`process-fence-profile.ts:146-150` 允许两种来源同名)→ **采纳** | 计划多一个字段 `protectedTargets`(经 `:639` 展开进 PlannedFence,`:481`);`fenceDenyBeneath` 与 `process-fence-profile.ts:651` 同一表达式;§10 D23 已知坏 ⑦⑧ | 不以 `^` 锚定的 regex 不计(推:渲染点今天不写这种 deny) |
| 实现期修订 4 设计审查 · `3e15e2208d` · D21–D24 | Codex gpt-6.3-astra xhigh | Codex M6 Major:D24 的枚举没盖发布中断留下的临时副本(`sovereignty-migration.ts:122-130`、`ext-atomic-fs.ts:93-100`)→ **采纳迁移那一处** | `publishMigrationFiles` 增可选 `temporaryDirectory`,用户数据那一处传 `user-data-migration.ts:64` 的迁移目录(C1 `paths.migrations` 之内);§8 注记;§10 D24 已知坏 ③。读:迁移都在 sidecar 之前(`index.ts:609-619`、`:638`、`:1443` 早于 `:1479`) | `ext-atomic-fs.ts` 的临时名在目标旁边,凭据写者的目标都在 C1 `credentials/` 之下 —— 未逐个写者核实;改动之前留下的 `.sovereignty-*` 不处理(推);`layout-cleanup.ts:81-93`、`:126-138` 吞掉 rmSync 失败 → 留档 |
| 实现期修订 4 设计审查 · `3e15e2208d` · D21–D24 | Codex gpt-6.3-astra xhigh;agy gemini-4-carbon high | Codex Minor + agy Minor 1:D21 已知坏 ④ 改动之前就绿(`process-fence-plan.ts:682-697` 按 dev:ino 比较)→ **采纳** | §10 D21 换成 ④⑤⑥(containerWrites、homebrew 渲染、XDG 渲染,改动之前都红);原 ④ 只留作回归检查 | — |
| 实现期修订 4 设计审查 · `3e15e2208d` · D21–D24 | agy gemini-4-carbon high | agy Blocker:打开文件夹与选择器按打开判法登记、跟随软链(`ipc.ts:163`);节点若是围栏能改写的软链,签发落到围栏选的文件夹。提议在 identity / register 里拒绝跟随这样的分量 → **不进本设计,交 owner** | §6 R12 登记;§4.2 E10 末句写明 `exact` 只管批准路径。读:`ipc.ts:160-164`、`:262-268`,`process-fence-workspaces.ts:252-261`、`:363-376`、`:445-456`。改动之前就如此;D22 没有放宽它(canonical 在外面时,改动之前的分量检查同样答不可改写) | 理由两条:① 同类还有会话工作目录(来自被围栏的引擎库),这个机制关不住;② 任何拒绝都让用户打开文件夹时多碰一次失败或卡片,是新的限制,只有 owner 能定。提议见留档;利用实验未跑(推) |
| 实现期修订 4 设计审查 · `3e15e2208d` · D21–D24 | agy gemini-4-carbon high | agy Minor 2:`exact: true` 用严格字符串相等,describe 与 mkdir 之间有人建出大小写或 NFD 不同的同名目录时,误判 not-a-directory → **不改** | — | 结果是如实的 grant-failed、不签发,只影响可用性;不加机制 |
| 实现期修订 4 设计审查 · `3e15e2208d` · D21–D24 | agy gemini-4-carbon high | agy ARCH-NOTE:签发规则里「令牌按路径签……令牌是路径串」与 `fence.revise` 重编译 `(subpath "<P>")` 不符 → **采纳** | §4.2 签发规则两句改写(`server.ts:1168-1177`) | — |
| 实现期代码审查 r1 · 实现期修订 4 代码 `88f6f453b6`..`ef76d9cc08` | Codex gpt-6.3-astra xhigh(只读,非作者;BLOCK);agy gemini-4-carbon high(只读,非作者;FIX-THEN-MERGE) | Codex Blocker:D21 的渲染写法跟随围栏代码种下的软链 —— 根(`XDG_CACHE_HOME` 等)在 W1 工作区里时,围栏代码能把它换成指向别处的软链,下一次 revise(或下一次启动)按软链目标渲染 W3–W5,放行跟着挪到围栏选的位置;改动之前按原写法渲染,与目标不匹配,失败是关着的 → **采纳** | §4.3「渲染写法」修订段:根的链上任一软链节点能被本计划规则或本运行里别的代(`generationsRewrite`)改写 ⇒ 该根按原写法渲染 + WARNING 日志。已知坏:K1 同一运行内先计划、再把根换成软链、再 revise ⇒ 软链目标不可写(cacheHome、stateHome;dataHome 不复现:CF-11 的工具策略目录在 `<dataHome>/opencode` 下,CF 上级块冻结 dataHome 及每一级上级,围栏代码换不了它);K2 第一次计划时软链已在,所在节点只有别的代能改写 ⇒ 不跟随,谁都改不了 ⇒ 跟随(`process-fence-wiring.test.ts` 走 spawnLocalServer 的真实接线)。D21 ①–⑥ 与默认根照旧绿 | 残留:本运行登记表以外的脱离进程(旧运行留下、仍在跑的)种下的软链不计入,与 R6 同类 |
| 实现期代码审查 r1 · 实现期修订 4 代码 | agy gemini-4-carbon high(只读,非作者) | agy Major:`ancestorsRewritable` 把别的代登记过的根按 `{allow: subpath, deny: []}` 算,丢了那一代自己的 deny 块;换代后 <W>/conf(下面有 CF 位置)的批准一律 grant-failed → **采纳** | §4.2 tracker 新方法 `generationsRewrite`:每一代按自己的 `generationWrites` 问,规则里还看不到的登记根(签发在路上)才按 subpath;`ancestorsRewritable` 改用它;D22 ⑥(别的代真放行盖住上级 ⇒ 不建)照旧 | — |
| 实现期代码审查 r1 · 实现期修订 4 代码 | Codex gpt-6.3-astra xhigh(只读,非作者) | Codex Major:D23 的批准卡片不看 readWriteScope 答的文件夹与种类(`directory-write-approval.ts:30-33`、`:89-103` 按请求的 `directory` 自己再算):请求 `{ ~/x/y, ~/x }`、两级都不存在时卡片显示并签发 `~/x`(上级),HOME 里直接的冻结节点被当成 HOME 下的新路径、点击 grant-failed → **采纳** | §4.3 D23 段修订句:显示与点击共用一个判法,按本代 readWriteScope 的回答(needs-approval 文件夹 ⇒ `{P,P}`)。已知坏(`server.test.ts`,真 tracker + 真批准 + spawnLocalServer):(a) 显示并签发的是 `~/x/y`,`~/x` 仍冻结;(b) HOME 里直接的冻结节点按文件夹批准,建出并签发 | — |

**留档**

| 提议 | 实际影响或未核实点 | 为什么现在不做 | 什么情况再看 |
| --- | --- | --- | --- |
| fork 前把链接数大于 1 的受保护文件重写成新 inode,切断改动前的硬链别名 | 只对顶层决定文件便宜;状态根下有 CAS 与扩展包目录,整树扫描代价未测 | D11 | 编排器若要求关闭 R6 的别名部分 |
| 凭据替换:对话往引擎凭据表写自己的 key / OAuth 令牌,让用户对已配置 provider 或远程 MCP 的请求改用攻击者账户 | 读码所得(`model-resolver.ts:283-304` 凭据优先于配置的 apiKey),未实测;不改变用户凭据的去向,不在 R-1 内 | 不在授权结果内 | 作为意图候选交编排器 |
| 目录缓存的撤销清单是否签名 | `readRevokedTargets` 未核实;只影响会话级授权包的判定 | 与 R-1 无直接关系 | 有人改动 `ext-curation-policy.ts` 时 |
| 对话可删除引擎库或在数据目录放 `auth.json` 让下一次 fork 被拒 | 可用性 / 数据丢失,不是配置改道 | 不在授权结果内 | — |
| 应用终端的环境设置 `ZSH_COMPDUMP`,指向应用私有、围栏可写的路径(oh-my-zsh 尊重预设值),消掉 oh-my-zsh 启动时那一行 `rm` 报错 | 未实测;只影响 oh-my-zsh 用户在应用终端里看到的那一行 | owner 选择保留修复、规格写明例外(D15);不建机制 | 作为意图候选交编排器 |
| 不预建的位置(文件类 CF-3 / 4 / 5 / 7、`~/.opencode`、`~/opencode.json(c)`、`CODEPUPPY_ENV_FILE` 那份)本身是**坏掉的**软链:`realpath` 当它不存在,只保护链本身,之后出现的目标不受保护;预建的目录位置是坏软链时则拒绝 fork(§5) | 片 ② 计划核对与实现期修订 2 读出;围栏内的代码建不出这样的链 | 与 R6 / R8 同类(围栏之外、用户自己留下的状态),不加机制 | — |
| 围栏内的进程改 launchd 用户会话环境(让下次 Finder 启动带上对话选定的 `CODEPUPPY_*_URL` / `CODEPUPPY_ENV_FILE` / `XDG_CONFIG_HOME` / `OPENCODE_CONFIG_DIR`) | 实测:围栏内 `launchctl setenv` / `unsetenv` 被拒(`Not privileged to set domain environment.`,exit 1),对只写 `(allow default)` 的沙箱同样被拒,不在沙箱里成功 —— launchd 拒绝一切沙箱调用方,与 profile 内容无关;读(`getenv`)可以(`CFD/r4/LAUNCHD-write.out`、`LAUNCHD-attrib.out`、`LAUNCHD-read.out`) | 不需要闭合 | 有人改了 launchd 对沙箱调用方的检查时 |
| `HOME` 是相对路径时,计划器先建出一个相对目录,随后渲染抛 `HOME must be absolute` ⇒ 拒绝 fork | 改动之前就如此;与 `#1698`「相对路径的导出值忽略并继续」的裁决相反 | 不属本设计的结果 | 作为意图候选交编排器 |
| 只盖一级的放行行(W21 pnpm 全局安装 `^<pnpm>/[^/]+$` 一类)之下的文件夹,批准后让对话也写得进里面 | D20 之后这样的文件夹答 grant-failed;1dd5094c58 答 granted 而引擎实际写不进,所以用户没有失去能力,只是结果说了实话 | 签发要求围栏改不了路径的任一分量(既有签发不变量,`process-fence-workspaces.ts:404-409`、`:423-425` @1dd5094c58);这类行让围栏能改名节点,要做成就得移动已批准的边界,设计不裁 | 已由 D22 处置(实现期修订 4,owner 2026-12-15「这些也一并帮我处理。」):签发只要求上级分量不可被围栏改写,节点本身可以;主进程建文件夹前查同一判据、按原路径 `exact` 登记。本行「要做成就得移动已批准的边界」不成立:签发后把节点换成软链,每一臂都 EPERM(`FI/k88` A3),换入挪走的目录与不签发时的挪动(A5)能到的地方相同,见 D22 |
| new-path 的位置本身是还不存在的 CF 上级目录节点(批准「新建这个文件夹」,而它正好在某个配置位置的上级链上) | D20 下 `:1166` 如实拒绝(节点 literal 拒写,引擎建不出来);1dd5094c58 下判法会把它当覆盖,引擎同样建不出来 | 做成要么主进程先建出来(new-path 流程里主进程不建:`grantNewPath` 只签发,`process-fence-workspaces.ts:460-475` @1dd5094c58;建出来之后按 `:463-466` 改判为主目录那一句,不再是 new-path),要么放开节点拒写(移动边界) | 已由 D23 处置(实现期修订 4):这样的节点走文件夹批准,主进程建出后按主目录签发,节点 literal 不放开(`FI/k89` B4)。更正本行第二格:`ccc94c7f13` 上 readWriteScope 对它答 protected(`server.ts:1206-1207`),根本不提供批准,不是「`:1166` 如实拒绝」 |
| 打开文件夹、选择器与自动化目录登记时,路径里有围栏能改写的软链分量,或会话工作目录不是用户自己选过的 ⇒ 不自动签发;第一次写时照常出文件夹卡片,卡片写真实位置 | agy R4 设计审查 Blocker;改动之前就有(§6 R12)。会话目录那一种是读出来的,利用实验未跑(推) | 卡片是用户新碰到的一步,只有 owner 能定;agy 原提议(identity / register 拒绝跟随)关不住会话目录那一种 | owner 决定要不要这一步 |
| `layout-cleanup.ts:81-93`、`:126-138` 吞掉 rmSync 失败 | 清理失败时没有任何提示,残留留在原地(读);对围栏的影响未评估 | 与本切片的保证无关:D24 之后迁移不再往桌面根放临时副本 | 意图候选;清理残留成为用户可见问题时 |
| `app-endpoints.ts:74` 的 socket 解析拿到 D 写法 | 只影响能不能找到 App 的端点,不是规则比较(推,未跑) | 不影响围栏判断 | 意图候选;HOME 是 D 写法的用户报告找不到 App 时 |
