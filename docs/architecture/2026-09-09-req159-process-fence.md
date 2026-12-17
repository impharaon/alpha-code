---
id: ARCH-alpha-code-2026-09-09-req159-process-fence
summary: "引擎进程围栏:sidecar 自打 seatbelt 的落地形状(REQ-159)"
title: 引擎进程围栏:sidecar 自打 seatbelt 的落地形状(REQ-159)
kind: architecture
status: active
owners:
  - alpha-code desktop maintainers
last_reviewed: 2026-11-19
review_after: 2026-12-09
supersedes:
  - ARCH-legacy-shell-sandbox-seam
---

# 引擎进程围栏 —— 装在哪、可写集从哪来、装不上会怎样

方案基线是 [`../design/2026-09-09-req159-process-fence-baseline.md`](../design/2026-09-09-req159-process-fence-baseline.md)
(路一,五条不变量);地面真相是四轮勘破 [`2026-09-08-derived-process-spawn-paths.md`](2026-09-08-derived-process-spawn-paths.md)
与 U1 / U2 两份决定书。本文只写**落地之后的形状**:代码在哪一行做了什么、判据在哪、什么没做。
实现票 `alpha-code#1321`。

一句话:**引擎 sidecar 在 import 引擎之前把自己关进 seatbelt**,之后它派生的一切(shell 工具 / MCP stdio /
LSP / PTY / formatter …)自动继承;REQ-138 那层(`cfg.shell` → `sandbox-exec` wrapper)在**同一次变更**里拆掉。

## 1. 三个进程,各做一件事

| 进程 | 文件 | 做什么 |
| --- | --- | --- |
| **main**(不被围栏) | `packages/ui-mac/src/main/server.ts` `spawnLocalServer` → `process-fence-plan.ts` | fork 之前做**计划**:渲染可写集(`process-fence-profile.ts`)→ 用真 `/usr/bin/sandbox-exec` **试编译**(`process-fence-compile.ts`)→ 编不过就从并集尾部丢一个工作区再试 → 解析原生模块路径 → 把 `{ profile, addonPath }` 放进 `start` 命令。任何一步失败 ⇒ **拒绝 fork**(与 codepuppy-secrets sync 失败同一条路),日志一行原因 |
| **sidecar**(被围栏) | `packages/ui-mac/src/main/sidecar.ts` `start()` 第一句 → `process-fence-apply.ts` | 收到 `start` 后**第一件事** `process.dlopen` 原生模块、`sandbox_init(profile)`,然后**双向自证**:往 `/private/var/tmp` 写一个探针必须 EPERM(围栏不是空的)、往自己的 cwd(`engine-scratch-cwd`,W3 之下)写一个探针必须成功(围栏没紧到干不了活)。任一失败 ⇒ 抛 ⇒ 既有的 `error` IPC + `exit(1)` ⇒ main 宣告这一代失败。darwin 上 `start` 命令没带 `fence` 也拒。非 darwin 没有 seatbelt:打一行 warn,如实不装 |
| **引擎及其子进程** | 上游 0 行改动 | 继承 sidecar 的 seatbelt(勘破 §6.2:cross-spawn / `node:child_process` / 孙进程 / detached / node-pty 五条原语实测) |

原生模块:`packages/ui-mac/native/codepuppy-fence/codepuppy_fence.c`(N-API 8,头文件来自钉版的
`node-api-headers` devDependency)。围栏操作复用同一个 libsandbox 装载路径:初始化 profile、向指定进程签发私有类扩展、消费扩展。
`apply(profile) → { rc, error }` 的双向自证仍在。**它不决定目录资格或可写集**。
`scripts/build-fence-addon.ts` 在 `prebuild` / `predev` 里把它编成一个 **fat** 文件(arm64 + x86_64 同一个
`.node`),`electron-builder.config.ts` 经 `extraResources` 放到 `<resources>/codepuppy-fence/codepuppy_fence.node`
(与 U1 `#1316` 实测加载得了的落点同形;签名由发版流水线深签,与 `pty.node` 同 Team)。

## 2. 可写集:唯一权威 + 两道闸

`packages/ui-mac/src/main/process-fence-profile.ts` 的 `renderProcessFenceProfile` 是可写集的**唯一**渲染点。
原有固定写根沿用勘破 §8.2 的 W 行(不照 §7.6;差在 `.zsh_history.new` 与「按文件放行 ≠ 按目录放行」两处),参数已代入:

- `W1` 每个工作区一条 `(subpath …)`(并集规则见 §3);
- `W3` `<userDataPath>`(state 根跟着 sidecar.ts 对 `XDG_STATE_HOME` 的决定:用户
  显式导出别处时多一行) · `W4/W5` `<XDG_{DATA,CACHE}_HOME>/opencode`(与 `packages/core/src/global.ts`
  经 `xdg-basedir` 的取法逐字同形,由测试对着 node_modules 里那份包交叉验证) · `W7` `~/.npm`。原来的 `W2` `<codepuppyGlobalRoot>`
  与 `W6` `<XDG_CONFIG_HOME>/opencode` 已删(SPEC-engine-config-fence,见下文「受保护配置集」);
- `W8` `~/.zsh_history*`(regex)。原来的 `W10` `~/.zsh_sessions` 与 `W19` `~/.zcompdump*` 已删(DESIGN-engine-config-fence D15):
  围栏外的 shell 会执行它们的内容(Apple Terminal 的 zsh 恢复会话、带 `compinit` 的 rc 读 dump),应用内终端不需要它们
  (`process-fence-zsh-startup.test.ts` 三臂实验);
- `W11` `/private/tmp` · `W12` `/private/var/folders` · `W13`–`W15` `/dev` 节点(`/dev/ptmx` `^/dev/ttys` 是 PTY 的命);
- `W17/W18` bun 缓存(dev-only,未证伪 ≠ 可删,保留)。原来的 `W16` `~/.opencode` 已删(DESIGN-engine-config-fence D13):计划助手的计划文件
  改存到引擎数据目录 `<XDG_DATA_HOME>/opencode/plan`(W4 之下,写文件工具懒建),`~/.opencode` 整个是受保护配置位置 CF-9。

**受保护配置集**(SPEC-engine-config-fence `docs/specs/engine-config-fence/spec.md`,设计 `docs/specs/engine-config-fence/design.md`,两份另行合入主线)。
渲染点在 N4 之后写两块拒写(显式规则后写者胜,之后不许再有任何文件写的放行,X1 在它们之前;其后只有下面的 C1 两块):第一块是规则
—— CF-1 状态根与当前环境根(恒列)、CF-2 `<userData>/codepuppy-engine-config`(显式文件与模型底表)、CF-3 / CF-4 / CF-5 / CF-7 的
literal(shell 环境缓存、`codepuppy.env` 与用户设置的 `$CODEPUPPY_ENV_FILE` 那份、两份端点文件、两个 store 文件)、CF-6 连接器目录、
CF-7 `<userData>/*.dat`(扩展名不分大小写)、CF-8 引擎全局配置目录与 `<XDG_CONFIG_HOME>/opencode`、CF-9 整个 `~/.opencode`、CF-10 `~/opencode.json(c)`、CF-11 工具策略目录 `<XDG_DATA_HOME>/opencode/codepuppy-tool-policy`(在 W4 之下,靠这一块拿回);第二块是
每条规则每一级上级目录节点(沿真实路径与配置路径各算一遍,再加每个配置路径节点所在真实位置的上级链,只冻结节点本身;不冻结的:只出现在某条软链目标文字里的软链目录(残留 R10),以及写不进 profile 的节点 —— 路径含引号、反斜杠或控制字符,计划时一行日志点名(残留 R11))。计划器(`process-fence-plan.ts` `planConfigFence`)落真实路径、
给软链位置加真实目标、预建目录位置(CF-9 `~/.opencode` 不预建:任何进程都不建它,不存在时 subpath 规则挡住任何形式的新建);`$CODEPUPPY_ENV_FILE` 那一项从不让计划失败,落在 `/dev` 下的那条规则不出(链节点照留)。这些文件的写者都在 main:
`engine-explicit-config.ts` 的 `writeEngineConfigFiles`(fork 之前、官方连接器恢复之后写种子、显式文件与模型底表,引擎配置目录 0700;
写不进 ⇒ `[I-13] engine config files could not be written — refusing to fork`)与 main 里的 `watchExplicitSources`;sidecar 的注入不写盘。
工具策略文档(CF-11)也由 main 写:设置页的改写经 RPC 到 ext,ext 经 parentPort 的 `codepuppy.tool-policy.write.request`(`codepuppy-sidecar-messages.ts`,
走 hub 桥同一个监听与 id 空间)交给 main,`server.ts` 接收链上调 `ext/policy/store.ts` 的 `receiveToolPolicyWrite` 写进本代 sidecar 环境算出的数据目录,
写完再回复;写不进 ⇒ 回 error(路径与 errno)、main 记一行 `[I-13] tool policy <op> failed`,设置页显示写入失败、盘上旧文档不变。读仍在 ext;
`createToolPolicyStore` 里一条串行链,两处改写不会互相覆盖。
运行期放行的判据把这两块读成 deny(在某条 allow 之下、且不在任何 deny 之下才算覆盖;literal 只在等于目录时算);受保护位置本身或其内的
文件夹资格为 `protected-config`(界面那一句「这个文件夹是 Code Puppy 或引擎存放配置的位置，对话里不能写入。」),包含它的文件夹照常放行。

**凭据存放点(C1)**(SPEC-stored-credentials-fence `docs/specs/stored-credentials-fence/spec.md`,设计同目录 `design.md` §4.5)。
同一个渲染点在受保护集之后、profile 最末写两块:第一块拒读拒写(表头 `(deny file-read* file-write*`,运行期放行的判据同样读成 deny)——
`<userData>/codepuppy-secrets`、`<userData>/codepuppy-mcp-secrets`、`<userData>/Crashpad` 与官方连接器运行期父目录
`<realpath(tmpdir)>/codepuppy-connectors-<uid>-<hash>`(算不出就不列)的 subpath,`codepuppy.env`、`codepuppy-auth.json`、
`codepuppy-pkce.json`、`codepuppy-byok-keys.json` 的 literal;第二块是这些存放点每一级上级目录节点拒写(一行)。清单唯一来源是
`codepuppy-secret-files.ts` `credentialStores`,main 的 `codepuppy-credential-table.ts` `mainCredentialStores` 同一份既读成交给引擎的内存表、又经
`process-fence-plan.ts` `planCredentialStores` 落成真实路径(含软链位置的真实目标)交给计划器。围栏内的引擎与 ext 不再读这些文件:凭据只来自
main 交来的内存表(fork 时整表、续期后整表推送、每次装载配置之前拉一次);这些存放点的写者只在 main(`codepuppy-secret-files.ts` 九个写盘点登记为 main-only)。

2026-11-19 的[项目可写增量](../specs/child-process-write-fence/design.md)另加 **X1 / X2**。X1 只接受
`WORKSPACE_WRITE_EXTENSION_CLASS` 的写扩展;X2 对同一私有类拒绝 file / generic / mach / iokit / ipc-posix 五种签发。
类名仅由本渲染器导出。main 的 `server.ts` 监听器用生产 `.node` 向**当前引擎 pid**签发,经 `grant-write` 单向消息交给
sidecar 消费,成功后才记本代账本;并发同目录合并,退出清理在途请求。令牌不进日志、磁盘或子进程环境。
原生模块的新增 `issueFileExtensionToProcess` / `consumeExtension` 不决定资格或目录集合。

资格由 `process-fence-workspaces.ts` 的 main 登记表持有。W1 默认目录(复用 codepuppyUserWorkspaceDir)和受信真源的有效启动目录初始化资格;运行期只有 M1 picker 和
R1–R5 的具体打开动作能登记 `{server: "sidecar", directory}`。登记与启动并集复用 `checkWorkspaceDirectory` 的 4/5/5b
判据。`checkWorkspaceDirectory`(`process-fence-profile.ts`)是唯一的身份 / 有效性规则:身份 = 登记那一刻 `realpathSync.native` 的
canonical 字符串,`/System/Volumes/Data/...` 拼写仅在与普通拼写同 device + inode 时归一;HOME / 其祖先 / `/` / 状态根(同一、之内、包含)
沿祖先链比较 device + inode(含 Data 卷拼写的祖先链),不作字符串前缀判定;不在盘上的保护根以最近的现存祖先代表。
同一函数的 `stored` 模式即 stillSelf:存储的身份仍解析回它自己且仍是目录才有效,否则排除并点名记一行日志,绝不跟随新目标。
生产 planner 的 W1 候选、启动时真源装载 / opened 播种、运行期签发前都同步走 stillSelf;检疫与真源过滤按身份比较,诚实的软链、`/tmp`、大小写变形路径不被检疫、不丢真源。
tracker 按 literal 路径缓存首次解析,tab 写回与 probe 只解析没见过的路径;具体打开与 `has` 刷新缓存;三个安全决策点不信缓存。
The first resolution of a path on an unreachable volume blocks as the existing synchronous directory checks do; not changed by this work.
要不要签发由 main 自己的知识静态决定,不看围栏内探针:本代 apply 的 profile 写块(`processFenceWriteRules` 从渲染出的那份字节解析回规则,
唯一来源,不另立清单)加本代已放行、其它目录在途放行、以及本代送出却没有确定回答(超时、子进程退出、投递异常;只有 `consume errno=N` 算确定失败)而可能已被消费的目录(`server.ts` 监听器的 `generationWrites`)。规范身份落在其中(祖先链、大小写折叠,偏向判「覆盖」)
⇒ 永不签发,探针只报可写性:答 writable 即 granted,否则 grant-failed(被改指的身份按 stillSelf 给出更准的那一句),没有令牌。
不在其中 ⇒ 它的任何祖先都不能被围栏代码创建 / 移除 / 重命名(某个祖先的父目录可写就会把它自己放进那个根),stillSelf 之后签发无从竞态;
`server.ts` 签发后的 realpath 比较保留为断言(变化即丢令牌、报 grant-failed),不是防护所依。
本次应用运行里任何一代因用户打开而可写过的目录(每代 W1 取自该代计划对象自己的工作区清单,加每次签发尝试)记在 tracker 的运行内可写历史里:后来的代对它们一律不签发,
planner 把它们并入下一代 W1 候选(经 `stored` 校验);只在内存,应用重启后只从真源开始。活过应用重启的孤儿进程是剩余风险 R-f(design §6)。
可写集因此是文件夹,或本人在批准卡上批准的、直接位于主目录下、批准时尚不存在的那一个新路径(spec v8 BR-08,[design v7 增量](../specs/child-process-write-fence/design.md) NP1–NP5):
判定只有 `process-fence-plan.ts` 的 `planWriteApproval` 一份;新路径不预建、不登记,main 直接对该路径签发(签发前后断言父目录仍是自身、路径仍不存在),
同样记入运行内历史(带种类),下一代紧跟 W1 渲染为 `(subpath P)`,仍是自身且父节点仍是主目录才保留,软链或改指即排除并记一行。
真源条目在启动时只是「此刻不在盘上」(未挂载的卷)不算改指:留在真源与 opened 里,出现后同次运行即可写;只有解析到别处或落进保护位置才排除。
停机前先判资格。恢复、重载、SSE、深链接和 sidecar 消息只消费,不登记。
main 保留登记,所以 renderer 重载不丢资格;不通过引擎换代、页面重载或取消其它会话完成放行。

已知的缺口(留给披露面 / owner):bash 用户的 `~/.bash_history` 不在集合里
(§8.2 只量了 zsh);任何用户 rc 文件的写入面结构上枚举不了(基线 I3)。

两道闸:

1. **形状闸** `process-fence-profile.test.ts`:固定写根、已核准的 X1/X2 与网络行逐行守住,少一行 / 放宽一行即红。
2. **写入点登记簿**(AC3)`scripts/process-fence-write-sites.tsv` + `process-fence-write-sites.test.ts`:
   alpha 在 sidecar 进程里的每一处写盘调用点(`packages/ext/src/**` 全部 + `sidecar.ts` 的相对 import 闭包,
   用 TypeScript AST 解析 `node:fs` 绑定 —— 改名 import / namespace / `promises` / 多行 import 都抓)都要登记
   它落在哪一行(`W-id`,可 `+` 连多个;`arg` = 路径来自调用方;`main-only` = 只有 main 执行到:`codepuppy-environment.ts`、
   `engine-explicit-config.ts`、`codepuppy-installs.ts`、`ext-receipt-v2.ts`,按签名钉住,另有结构断言 —— sidecar 闭包里没有别的文件
   import 这些写者,对账本只取 `sideEffectFree` 的读法)。**新增一处写盘不登记 ⇒ 红**;点不出根 = 新的写入根 = 要么给可写集加行
   (带实测)要么改代码。当前 59 条签名 / 62 个调用点(2026-11-20)。

**状态根下 main 独占的真源**(可写集的反面:这些位置**故意**不在任何一行之下)。`<appData>/codepuppy-state`(冻结环境快照的
`casBaseRoot`)整棵不在可写集里(原来放行 `env/<env>` 的 W2 已删,状态根与当前环境根都在受保护配置集 CF-1 里);
于是它的子目录就是「main 写得了、引擎写不到」的家,
由文件系统边界给出,一条 `grep` 就能复核,不依赖任何加密假设:

| 子目录 | 存什么 | 谁写 | 落地 |
| --- | --- | --- | --- |
| `cas/` | 扩展 CAS 存储 | main / GC worker | 先例 |
| `fence-workspaces/<env>.json` | 围栏的工作区清单(§3 5c) | main,经 renderer IPC | `#1394` |
| `custom-providers/<env>.json` | 用户「添加自定义节点」的记录 `{ v: 1, providers: [{ id, name, compat, baseURL, models }] }`,**密钥不进这里**(仍在 `#1343` 的钥匙串库) | main(`custom-provider-truth-write.ts`);读端 `custom-provider-truth.ts` 零写盘、不 import `node:fs` | `#1391` 只落存储层,**零消费者**(§7) |

`custom-providers` 的读与写刻意拆成两个文件:读端将来要被 `codepuppy-models.ts` / `ext-config.ts`(都在 sidecar 的 import 闭包里)
消费,写入点若跟着进闭包,上面那本登记簿只能给它填 `main-only` 这个文字标签 —— 那不是判据。写模块不在闭包里由
`custom-provider-truth-write.test.ts` 对着生产的 `sidecarSourceFiles` 实测。读端**严格**:缺失 = 没有记录;解析失败 / 版本不认识 /
字段不合法 / 同 id 重复 / 多余的键 ⇒ 「没问出来」(不是空清单)并出一行日志。真源路径不在可写集任何固定行之下的判据在
`custom-provider-truth.test.ts`(对着渲染出的 profile 逐条规则枚举 W-id;W1 由 §3 5b 兜)与 `custom-provider-truth-fence.test.ts`
(真 sandbox-exec)。方案基线:[`../design/2026-09-21-1383-custom-provider-address-truth-baseline.md`](../design/2026-09-21-1383-custom-provider-address-truth-baseline.md)。

## 3. 多工作区:启动时并集怎么裁

U2(`#1317`)裁了「取并集、封顶、按最近使用序」,K 与排序留给了本票。定成(`selectWorkspaceUnion`,
理由写在源码抬头):

1. `~/code-puppy` **恒在首位**(ADR-025 默认对话目录;renderer 重载后的启动草稿恒落在它上面)。
2. 其后:`tabs.recent.key` 指向的目录 → `tabs` 数组顺序(draft tab 的裸 `directory`)→ `tabs.info` 插入顺序
   (session tab)。`tabs.recent` 是 store 里唯一的「最近」信号,数组顺序是 tab 栏顺序;没有更细的 LRU,本票不造。
3. 只认 `server === "sidecar"` 的 tab(与 `catalog-liveness.ts` 同一判据)。
4. 只收**绝对路径且盘上存在的目录**;不代建(ADR-025)。
5. 排除 `/`、HOME、HOME 的任何祖先 —— 放行 HOME = 没有围栏。
5b. 排除与**应用状态根**(`<appData>/codepuppy-state`,三个 env 根与 CAS 的父目录;冻结环境快照的 `casBaseRoot`)
   **相关**的候选 —— 同一路径、在它之内、或包含它(`#1390`)。理由(当时):候选来自 `opencode.global.dat`,而它住在 W3 之下,
   **被围栏的引擎树自己写得了**;一条伪造的 draft 记录(`{type:"draft", server:"sidecar", directory:"~/Library/Application Support"}`)
   就能在下次启动把状态根的祖先放进可写集(票面实测:`selected` 含该目录、`excluded` 为空)。比较在 **`fs.realpathSync.native`
   之后**做:APFS 大小写不敏感,`~/LIBRARY/application support` 词法比不出来;软链同理。**必须是 `.native`** —— Electron 内嵌
   node(实测 v24.15.0 / electron 42.3.3)与 node 22 的 JS 版 `realpathSync` 只解软链、不归一大小写,bun 的两种都归一,
   所以这条差别在 bun 里测不出来。realpath 拿不到(ENOENT 等)退回词法比较,不因此放行;排除进 `excluded` 带理由,
   并出现在 `process fence planned:` 那行日志。这是第一步;第二步(5c)把清单本身搬出了围栏可写处之后,本条**留作第二道闸**:
   候选不管从哪来,状态根都进不来(`process-fence-plan.test.ts` 那条 `#1390` 用例改成「真源里的记录指向状态根祖先仍排除」)。
5c. **清单从哪来**(`#1394`,`#1390` 第二步,2026-09-22):不再是 store。真源是 `<appData>/codepuppy-state/fence-workspaces/<env>.json`
   (`process-fence-workspaces.ts`)—— 与三个 env 根、`cas/` 同级,W3 是另一棵树,其余固定行都不覆盖它(当时 W2 只放行 `env/<env>`,
   W2 现已删)
   (`#1383` 基线 §1.1/§1.2 逐行核过;`cas/` 已是「main 写、引擎只读」的先例)。形状 `{ "v": 1, "workspaces": ["<绝对路径>", …] }`,
   顺序与此前从 store 派生时相同(recent → tab 栏 → info);原子写;**严格读**(版本 / 数组 / 每项绝对路径,不对就整份拒)。
   谁写:①首次启动(文件不存在)从 store 播种一次,日志 `process fence: workspace truth seeded from the renderer tab store … N workspace(s)`
   —— 那一刻的可写集与 `#1390` 之后逐字等价;②之后只经 renderer → `store-set` / `store-delete` / `store-clear` IPC → main(`ipc.ts` 写完
   store 后通知 tracker),围栏内的进程到不了 IPC。**检疫**:renderer 启动时从 store 恢复 tab,伪造的那条也会被恢复成一个 tab,
   用户随后开/关任何 tab 都会把整个 `tabs` 数组写回 —— 所以 boot 时把「store 里有、真源里没有」的目录记成本会话的检疫名单,
   它们永远不进真源(日志点名)。真源缺失 / 坏 ⇒ planner 退到只有 `~/code-puppy`,日志
   `process fence: workspace truth unavailable — … : <文件>: <原因>`;坏文件不改写、不重播,renderer 下一次 tab 变更按当时状态重写它。
   store 那份(`opencode.global.dat`)保留给界面状态与 catalog 看门狗的探针目录,**不再喂给围栏**。
6. 去重后取前 **K = 32**(本机真实读数 99 个 tab 收敛成 5 个目录,6 倍余量)。K 不是字节上限,只让试编译循环有界。
7. **字节上限用真编译器判**(`trimUntilCompiles`):`sandbox-exec -f <profile> /usr/bin/true` 失败 ⇒ 从尾部
   (最不常用)丢一个再试;丢到只剩 `~/code-puppy` 仍失败 ⇒ **抛**(这时原因不是并集大小,放行是「前提为假的闸门」)。
   已知的坏先自证:400 条互不相同的 220 字符路径 119 ms 撞墙 `data object length … exceeds maximum (65535)`;
   而 1200 条**只差尾号**的 200 字符路径**编得过**(编码里有共享前缀 —— 单位没有精确刻画,所以不许靠算)。

## 4. 装不上会怎样(AC4)

| 失败 | 在哪一层被拒 | 用户看到 |
| --- | --- | --- |
| 试编译最小集仍失败 / 原生模块文件不在 / 默认工作区不在盘上 / 受保护目录预建失败或真实路径求不出(非 ENOENT;含目录位置本身是坏软链) | main,fork 之前 | 引擎这一代启动失败,main 日志 `process fence plan FAILED — refusing to fork the sidecar … <原因>` |
| 引擎配置文件(种子、显式文件、模型底表)写不进 | main,fork 之前 | 同上,main 日志 `[I-13] engine config files could not be written — refusing to fork: <路径与 errno>` |
| `start` 命令没带 `fence`(darwin) | sidecar `installProcessFence` | 同上,原因 `process fence missing from the start command on darwin` |
| `dlopen` 失败(签名 / 架构片 / 文件) | sidecar `loadFenceAddon` | 同上,原因带 dyld 原文 |
| `sandbox_init` rc ≠ 0 | sidecar `applyProcessFence` | 同上,原因带 libsandbox 原文(如 `syntax error: expecting ')'`) |
| rc = 0 但集合外仍写得进 | sidecar 探针 | 同上,`the fence is void, refusing to start the engine` |
| rc = 0 但 cwd 写不进 | sidecar 探针 | 同上,`engine cwd is not writable` |

**没有任何一条路会「引擎起来了但没有围栏」**。判据:`process-fence-apply.test.ts` C1–C5(真 .node / 真 seatbelt /
Electron 内嵌 node)、`process-fence-plan.test.ts` 三种 fail-closed、`process-fence-wiring.test.ts`(计划器抛出 ⇒
fork 一次都不发生)。

## 5. x64 那一格怎么不靠人记得

U1 只出了 arm64,并明写将来出 Intel / universal 时若漏第二份,x64 包里围栏**静默不装**。本票的做法:
`build-fence-addon.ts` 一次编出 **fat** 文件(`clang -arch arm64 -arch x86_64`),编完**逐片判**:
`lipo -archs` 缺任一片、或某一片 `nm` 里没有 `_napi_register_module_v1` ⇒ 删产物、非零退出 ⇒ prebuild 红。
`process-fence-apply.test.ts` A1/A2 用一个只编 arm64 的 thin 文件与一个 fat 空壳证明这条判据会红。
出 x64 / universal 包时**不需要多做任何事**。未验证:x86_64 那一片没有被执行过(本机 node / Electron 都是 arm64;
判据止于「片在且导出 N-API 入口」)。

## 6. 判据地图

| 文件 | 跑在哪 | 守什么 |
| --- | --- | --- |
| `process-fence-profile.test.ts` | 全平台 | §8.2 形状逐行全等(W2 / W6 / W16 已删);位置清单含整个 `~/.opencode`(CF-9);受保护集两块在 N4 之后、上级目录去重、带配置路径节点;C1 两块在受保护集之后、是全文最后的文件规则;写规则解析往返(受保护集 + C1 真渲染)与拒绝形状(含通配 `file*`);覆盖判定带 deny;`protected-config` 资格;XDG 对着真 xdg-basedir;并集规则(吃 candidates 列表,`#1394`);试编译丢尾 |
| `process-fence-compile.test.ts` | darwin | 真 sandbox-exec:已知的坏(65535 墙 / 语法错)必红,§8.2 + 32 工作区必绿 |
| `process-fence-plan.test.ts` | darwin | 父目录预建与受保护目录预建、受保护集真实路径 / 软链目标 / 配置路径节点 / `$CODEPUPPY_ENV_FILE`、坏软链目录位置拒 fork、从不预建 `~/.opencode`(CF-9)、真源拿不到出声并退到默认工作区(`#1394`)、三种 fail-closed、两种 addonPath、真源里指向状态根祖先或受保护位置之内仍排除 |
| `process-fence-workspaces.test.ts` | 全平台 | `#1394` 真源:位置不在任何可写行之下;原子写 / 严格读(七种坏形状);播种(AC4④)、装载 + 检疫、检疫挡得住 renderer 写回、只认三个 tab 键、坏文件不动、写失败不抛 |
| `process-fence-apply.test.ts` | darwin | x64 两片判据;四类原语正反臂(Electron 的 node);AC4 五种失败 |
| `process-fence-wiring.test.ts` | 全平台 | 计划 → start 命令 → 拒 fork;sidecar.ts 接线锚;`#1394` 端到端(darwin):伪造记录真写进 `opencode.global.dat` ⇒ **生产计划器**的 profile 不含它(AC4①③),写进真源 ⇒ 含它(AC4②),真源坏 ⇒ 只剩默认工作区;planner / ipc.ts / index.ts 接线锚 |
| `process-fence-write-sites.test.ts` | 全平台 | AC3 登记簿 == 扫描;四条控制臂 |
| `process-fence-zsh-startup.test.ts` | darwin | D15 三臂(生产 profile + 生产 .node,假主目录):补回 W10/W19 时写入落盘且围栏外 zsh 执行标记;生产 profile 两处 EPERM、不执行;应用终端形状(PTY 上 `zsh -l`,三种 rc)两份 profile 下逐字节相同;仿 oh-my-zsh 的 rc(重建)在生产 profile 下多一行 `rm: … Operation not permitted`(已知可见变化) |
| `custom-provider-truth.test.ts` | 全平台 | `#1391` 自定义节点真源(读端):I2 —— 真源路径不在可写集任何固定行之下(对着渲染出的 profile 逐条规则枚举 W-id,12 个固定 id 手写登记;默认 / 覆盖 base × 两种 XDG_STATE_HOME;控制臂塞一行罩住状态根即点名);严格读十六种坏形状各拒且日志一行,缺失 = 没有记录 |
| `custom-provider-truth-write.test.ts` | 全平台 | `#1391` 写端:字节固定、原子(rename / write 中途抛 ⇒ 旧内容不动)、坏记录不落盘;写模块不在 sidecar import 闭包里(生产 `sidecarSourceFiles` 实测 + 合成三文件控制臂) |
| `custom-provider-truth-fence.test.ts` | darwin | `#1391` I2 的真裁判:生产渲染器的 profile(受保护集按空)交给真 sandbox-exec,围栏内写 / 建目录 / mv 进真源全拦、零落盘;W3 落盘;bare 臂写得进 |
| `process-fence-config-fence.test.ts` | darwin | SPEC-engine-config-fence AC-01:生产计划器 + 生产 .node,受保护集每个位置 × 每种手法、每一级上级目录;另外的写法 —— 工作区软链(cf2、cf4)、大小写(cf3、cf4、cf5 新建、cf7 .dat)、firmlink(cf2、cf8)、`/.vol`(cf2、cf3、cf7 .dat);CF-11 工具策略目录与它的三个上级节点(含 W4 的根)× 每种手法与软链 / 大小写 / firmlink / `/.vol` 写法 —— 全部 EPERM、事后围栏外读盘不变;`$CODEPUPPY_ENV_FILE`、项目里的配置路径软链、userData 本身是软链;五个已知坏臂各自翻转;E2 引擎日常写入照常;R8 保证外对照;AC-08:`~/.opencode` 不存在时任何形式都建不出、存在时其下写入全拒(签了运行期放行也一样)而读照常,引擎数据目录下的计划目录懒建、写入照常,已知坏(补回 W16、去掉 CF-9)全部落地;已知坏「去掉 CF-11 一行及只由它带来的上级节点」⇒ 同样的攻击全部落地,运行期放行签发 `<XDG_DATA_HOME>` 之后策略文档仍拒 |
| `engine-config-fence.engine.test.ts` | darwin | AC-04 / AC-05 / AC-06 / AC-08:真引擎关在生产围栏里;设置页经生产客户端 → RPC → ext → parentPort → 围栏外的 main(生产接收函数)同时改两行、删一行、重置都照常,ext 在围栏内直接写 ⇒ EPERM,对话经 shell 与写文件工具改工具策略为放行全部被拒(对照臂全部落地);全新机器上「全部批准」档选计划,计划文件落在 `<XDG_DATA_HOME>/opencode/plan`、写文件卡片显示该路径、`~/.opencode` 始终不存在;三项攻击被拒而模型 / 连接器调用、经 main 的安装 / 停用 / 启用、手改与装技能不重启生效、重启都照常;0.2.6 形状冷启动与全新机器;已知坏臂(去掉受保护集 —— 攻击经 W12 落地,沙箱在系统临时目录下;不预建)翻转;系统沙箱日志里引擎进程零条受保护位置拒绝(攻击子进程的拒绝作校准;判定窗口止于写文件工具攻击之前,之后另读一次,断言引擎进程在工具策略目录的那条拒绝读得到) |
| `stored-credentials-fence.engine.test.ts` | darwin | SPEC-stored-credentials-fence AC-01 / AC-02 / AC-03:真引擎关在生产围栏里(受保护集 + C1),main 是围栏外辅助进程;三档 shell 与读文件工具对每个存放点的直接路径 / 大小写 / `/.vol` / firmlink / 软链 / 硬链 / 克隆 / 覆盖写 / 改名 / 删除 / 搬走上级目录全部失败、事后围栏外逐字节原样;模型、连接器、续期、运行中增删密钥、经 main 启停连接器、注入失败那条路都从表里拿到凭据;系统沙箱日志里引擎 pid 在存放点上零拒绝(读文件工具臂作校准);非清单位置的引用只得空串;去掉 C1 / 全文代入 / C1 在而没有表三个已知的坏 |
| `process-fence-engine.test.ts` | darwin | **真引擎 + 真 ext** 在生产 .node 围栏下:shell 工具 / PTY / MCP 三条真消费方界外 0 落盘、界内落盘;AC2 shell 工具照常执行、`cfg.shell` 不指向 wrapper |
| `packages/ext/src/codepuppy-ext-no-shell-layer.test.ts` | 全平台 | REQ-138 层已拆:生产 config 钩子不碰 `cfg.shell` |

全部登记在 `scripts/gate-files.tsv`(darwin-only 的按 `[平台:darwin]` 登记)。

## 7. 没做的(如实)

- **出货形态(node sidecar + 打包产物 + 围栏)已于 2026-09-10 合成一次跑通**(U3,`#1323`):本机发版命令打出的签名包上,
  六格正反两臂各 32/32,sidecar 自报 `process fence applied: addon=fence-… profile=2068B`,集合外 0 落盘。本票自己在 Electron 内嵌 node 里
  验的 dlopen + apply + 四类原语、在 bun 上验的真引擎 + 真 ext,都不是出货的那份字节;出货那份的读数在
  [`../verification/2026-09-10-req159-1323-packaged-fence/README.md`](../verification/2026-09-10-req159-1323-packaged-fence/README.md)。
  那里还记着一条给下一个打包验证的人的坑:**给 app 设 `HOME` 隔离不了它** —— Electron 的 appData 不看 `$HOME`,而 `preferAppEnv`
  会用登录 shell env 缓存把 `HOME` 改回去。
- 历史四轮勘破没有发模型请求;2026-11-19 的 `project-writable.engine.test.ts` 与签名包窗口夹具已用真实引擎、ext、
  围栏和本机脚本模型运行写工具。它证明完整模型调用通路,不声称调用了真实云端账号。
- **网络轴已落地(REQ-137,`#1336` / `#1337`)**:本围栏的网络面不再是 `(allow default)` —— profile 尾部多了
  `#1334` Q1.2 那四行(`(deny network*)` + loopback bind / inbound + 只放行 main 进程内策略代理的端口),
  sidecar 的代理 env 由 main 整份改写指向它。形状、判据与覆盖面声明在
  [`2026-09-10-network-egress-on-process-fence.md`](2026-09-10-network-egress-on-process-fence.md) §落地。
  那轮勘破的关键一条仍值得记着:2026-08-25 勘破 §5 写下的形状照抄过来会让**引擎起不来**
  (sidecar 是 HTTP 服务器,`(deny network*)` 连 `listen()` 一起拦),而围栏自己会照常报
  `process fence applied` —— 所以 N3(inbound)那一行由 `process-fence-profile.test.ts` 逐字守着。
- **x86_64 片没有被执行过**(§5)。
- **公证 / staple 没做**(U1 §4 同一条;发版 runbook §1 ③ 已要求核对)。
- **`~/.bash_history`** 不在可写集(§2);终端配置降级的披露面已落地(§8,`#1322`),但它只是**告知**,
  不是修复:登录 shell 的写入面仍然结构上枚举不了(基线 I3)。
- 用户亲手打开启动集合外的合格项目后,由 main 当场签发、sidecar 消费,已有终端/MCP 和之后的助手写工具都可写;未放行目录仍拒写。
  2026-11-19 的签名、hardened-runtime G0 验过已有/新 child、另一目录零落盘、绑定回放、自签 50 臂与两个坏 profile 对照。
  每臂文件、pid、顺序与耗时见[实施验据（固定版本）](https://github.com/impharaon/alpha-code/blob/aa3382b5b719bb17964ff336099f64f4f5917f9f/docs/specs/child-process-write-fence/plan.md)。
- 项目深链接已由 main 递送并由 renderer 缓冲,现有消费者只挂在 `LegacyLayout`;默认 `NewLayout` 不消费该缓冲
  (`packages/codepuppy-app/src/pages/layout-new.tsx:10`)。此能力属于编排者记录的 pending intent,不在本变更补齐。
  深链交付和 tab 写回不产生写资格;spec v3 的 AC-08 以恢复出目录被改写的会话到达未登记目录,显示说明后经「打开项目」选中,同代同 renderer 当场可写。
- **`#1394` 之后仍然开着的(如实)**:①首次播种信任当时 store 里已有的内容 —— 升级前已被塞进去的伪造条会一起搬过去
  (与 `#1390` 之后的可写集等价,没有更坏);②围栏内的代码仍能往 `opencode.global.dat` 塞条目,renderer 会把它恢复成一个用户没开过的
  tab —— 它写不进去、也进不了真源(检疫),但这条通路本身没堵,界面上也没有标它可疑;③被检疫的目录若恰是用户后来真想打开的,
  可经「打开项目」正式登记,在本次引擎运行中当场可写;④catalog 看门狗的探针目录(`catalog-liveness.ts`)仍从 store 解析 —— 它只决定探哪个目录的
  catalog,不决定可写集;⑤真源文件坏掉(不是攻击可达的状态)时这一代只剩 `~/code-puppy`,直到 renderer 下一次 tab 变更把它重写好。
  端到端判据(`process-fence-wiring.test.ts`)在 bun 里对着生产计划器跑,fork 是假子进程;**没有**在真 Electron 主进程里冷启动一次
  取证 —— 「index.ts 在预清之后、注册 IPC 之前播种」与「ipc.ts 三个通道写完都通知 tracker」两跳是源码锚,不是行为判据。
- **`#1391` 自定义节点的真源只有存储层**(§2 那张表的第三行):`custom-providers/<env>.json` 可读可写、判据齐,但**零消费者** ——
  注入面(`buildCodePuppyModelConfig`)、`enabled_providers`(`readUserProviderIds`)与出网派生今天仍看 `codepuppy.jsonc` 等三份配置文件
  (`#1392`);添加时的地址准入与出网同源、旧 `codepuppy.jsonc` 记录的处置(`#1393`)。用户可观察行为在 `#1391` 合入后零变化:
  「自己填服务地址加节点」那半入口仍是 `#1397` 关掉的状态。
- 非 darwin:不装围栏,sidecar 打一行 warn(基线「如实声明」);§8 的两处告知随之**不出现**(没有围栏就不说有)。

## 8. 披露面:两句实话怎么到用户眼前(`#1322`)

owner 2026-09-09 裁决(`#1286`):终端配置降级与集合外工作区都**不放宽、不改行为,改为如实告知**。
设计稿 `docs/design/2026-09-10-req159-sandbox-disclosure/design.md`(§3 是 AC 字面量锚点;随 PR #1329 并入活稿,
本文刻意不用相对链接 —— 两条线并行合入时链接目标可能还不在树上);本节只写落地形状。

工作区部分随后由[2026-11-19 v2 设计](../specs/child-process-write-fence/design.md)更新为当场放行与三种残余说明;
终端「沙箱开启」保持原形。

### 8.1 「沙箱开启」—— 信号从哪来

| 环节 | 文件 | 事实 |
| --- | --- | --- |
| main | `server.ts` `spawnLocalServer` 返回值 | `fence: "applied"` **只在两个事实同时成立时**出现:本进程把计划放进了 start 命令(darwin 上没有计划走不到这里),且 sidecar 发了 `ready` —— 而 sidecar.ts 的 `start()` 第一句就是 `installProcessFence`,apply 失败 ⇒ error IPC + exit(1),永远发不出 ready(接线锚 `process-fence-wiring.test.ts`) |
| main | `sidecar-generation.ts` / `sidecar-lifecycle.ts` | 终态生产者把它挂到**引擎在线**的终态上(`ready` / `injection-failed`);`failed` 不带 —— 没有引擎就没有围栏可言。经既有的 `sidecar-generation` IPC 到 renderer |
| renderer | `codepuppy-ui/sandbox-state.ts` | 订阅既有的 runtime-recovery 通道,投影成 `sandboxApplied()`:在线 **且** `fence === "applied"`。缺席 / 不在线 / 字段不在 ⇒ false |
| renderer | `session-workspace-shell.tsx` → `terminal-rail-panel.tsx` | 经 props 递进终端面板(面板的 I1 棘轮禁 window.api);脚条第三项(env 之后、size 之前,窄于 360px 只留「沙箱开启」)+ 空态一行 + 悬停层。钩子 `data-codepuppy-terminal-foot-sandbox` / `data-codepuppy-terminal-empty-sandbox` |

非 darwin:计划为 `undefined` ⇒ 返回值不带 `fence` ⇒ 一路缺席 ⇒ 不出现。

### 8.2 项目当场可写与残余说明——探针在哪跑

字符串比较四种形状必错(U2:`ws1extra` / 软链出集合 / 软链进集合 / APFS 大小写),所以判据只能是**由被围栏的进程真写一次再删**:

| 环节 | 文件 | 事实 |
| --- | --- | --- |
| 合同 | `workspace-write-probe.ts` | main → sidecar `{type:"write-probe", id, directory}`,sidecar → main `{type:"write-probe-result", id, outcome, detail?}`;形状不对就当没有。`outcome` 三种:`writable`(写-删成功)/ `denied`(**EPERM** —— seatbelt 的拒绝就是这个码,`process-fence-apply.test.ts` B2 实测)/ `unknown`(其它一切:ENOENT、ENOTDIR、EACCES 是文件系统自己的权限位而不是围栏、超时、引擎不在) |
| sidecar | `sidecar.ts` 消息循环 | 消费 main 发来的私有类令牌;写探针仍同步写 `.codepuppy-write-probe-<戳>`(`wx`)再删。登记根为 `W1+X1` |
| main | `process-fence-workspaces.ts` → 当前 `server.ts` listener → `ipc.ts` / preload | probe 请求只有 `{server,directory}`,从不登记;先核资格；身份落在本代写根（渲染出的 profile 写块 + 本代放行）内则不签发、只探，否则 fresh 重验身份、签发、等消费再探。回复分开携带 `outcome`、`grant`、`reason`。远端/无围栏不触本机放行;原生失败和请求簿超时都给 `grant-failed` |
| renderer | `workspace-writable.ts` / `workspace-writable-core.ts` | 三个宿主共享消费核心;缓存键含引擎代、server、目录。资格通知使缓存失效,迟到回复不能覆盖新 entry。只有 M1/R1–R5 在具体动作处记录;恢复/观察不记录。picker 返回前等消费;composer 首次发送和 terminal create 等当前 entry,上限 1 s,超限动作继续、后台放行继续 |
| renderer | `session-workspace-shell.tsx` / `workspace-chip.tsx` | `reason` 存在且 `outcome !== "writable"` 才显示两个只读钩子;正常可写路径均缺席。残余 popover 只有一句,chip title 同源;没有标题、脚注、重启按钮或 relaunch 动作 |

三句残余文案按 main 的 `reason` 区分 HOME/状态根、未亲手打开、放行失败,字面合同见 v2 设计 §4。
ext 的工具错误钩子没有 main 登记事实;裸 EPERM 或 shell 输出只附中性的停止说明,保留「停下、不绕过」能力,
不声称重启能修复。时间线拒写卡片和 relaunch intent 已删除,不再重建。

**为什么不在 main 里探**:main 没有被围栏,`fs.writeFile` 在那里恒答可写。`workspace-write-probe-fence.test.ts` 的 bare 臂
就是这个形态的实测(集合外也答 writable),AC3 的判据(`workspace-write-probe-judge.ts`)把它当假探针拒掉;
同一个判据也拒掉恒答「不可写」的替身(它会把每个项目都标成只读)。

### 8.3 判据地图(补 §6)

| 文件 | 跑在哪 | 守什么 |
| --- | --- | --- |
| `workspace-write-probe.test.ts` | 全平台 | 合同形状 fail-closed;errno 分类;真文件系统写-删不留残;请求簿三种 unknown;AC3 判据自证(两个替身各被拒在一边) |
| `workspace-write-probe-fence.test.ts` | darwin | 真 .node / 真 seatbelt / 真子进程:围栏臂集合内 writable、集合外 denied(EPERM);bare 臂(= main)集合外 writable ⇒ 拒 |
| `process-fence-wiring.test.ts` | 全平台 | `spawnLocalServer` 返回 `fence:"applied"`;`listener.probeWrite` 走线上命令、按 id 对号、停后答 unknown |
| `sidecar-generation.test.ts` / `sidecar-lifecycle.test.ts` | 全平台 | 围栏字段只随在线终态上车,failed 不带 |
| `test-component/terminal-rail.cases.ts`(宿主 `terminal-rail.test.ts`) | 全平台 | AC1:脚条第三项位置、空态一行、悬停层;反向臂 = 信号关 / prop 缺席 ⇒ 两个钩子都不在 |
| `test-component/session-workspace.cases.ts`(宿主 `codepuppy-session-workspace.test.ts`) | 全平台 | 正常路径无胶囊;三种残余原因各一单句 popover、无按钮、Esc 关 |
| `test-component/new-session-workspace.cases.ts`(宿主 `new-session-workspace.component.test.ts`) | 全平台 | chip 与顶栏同一 reason 判据;真实首次 home/prompt/command/terminal 工作等消费;普通未知或桥缺席不伪造只读原因 |
| `workspace-writable-core.test.ts` / `sandbox-state.test.ts` | 全平台 | server/目录/代次缓存、通知失效、迟到应答、1 s 首次工作上限;沙箱投影只认在线 + fence 字段 |
| `project-writable.engine.test.ts` | darwin | 真引擎/ext/围栏、已有 PTY/MCP、首个模型工作与新 PTY、另一个流不取消;真实 SQL 改写后重启不收伪造目录 |
| `process-fence-extension-packaged.test.ts` | darwin 本地签名包 | G0 / V7、50 自签臂、坏 profile、回放、100 次往返;真实 Chromium/CDP 的 M1/R1–R5、慢响应、重载和三句说明。AC-08 恢复出的改写目录先显示未亲手打开、零落盘,再经 M1 同代同 renderer 可写；深链不登记另由 main 小用例守住（spec v3） |
