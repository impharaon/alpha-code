#!/usr/bin/env bash
#
# north-star 守卫 —— 「Code Puppy 不改上游包」那道门(ADR-004 / 硬约束 B10)。
# 本仓是 opencode 的 fork:上游包只读,能力靠**新增** Code Puppy 文件与接缝实现。改了上游文件,
# 下一次 fork-sync 就冲突。这道门是那条铁律唯一的机械判据。
#
# ── 为什么它是一个文件,而不是 codepuppy-check.sh 里的一段内联 shell(`#889`)────────────
# 与 `#717` 把 detect 分类步抽成 scripts/detect-changed-scope.sh 是**同一个理由**:内联时
# 它没有任何判据。断言 shell 源码文本按本仓定义是假闸门 —— 守卫被整段注释掉时,那种断言
# 照样绿。抽成文件的唯一目的,是让 packages/ui-mac/src/main/north-star-guard.test.ts 能起
# 真 git 仓、造真的上游改动、跑**生产的这一份**,断言它**真的点名了那个文件**。
#
# ── 这道门**只回答一半**,另一半在第 [13/14] 步(`#1288`)────────────────────────────
# 本门回答的是「**这个 PR 自己**有没有新增偏离」(基准 = origin/alpha,理由见下一节)。它按设计
# 答不了另外两个问题,而且这两个「答不了」都是结构性的、不是实现缺陷:
#   · 「我们今天**总共**偏离了多少」—— 下面 UPSTREAM_EXCLUDES 里的每一条都是一次**有意的收编**,
#     本门放行它们;放行是判决,不是「不存在」,于是白名单背后那堆行数对本门永远不可见。
#   · 「上一次跟上游对齐是多久以前」—— 本门只拿 origin/dev 判「这条路径是不是上游的」,从不看它的日期。
# 这两个量由 scripts/north-star-drift-metrics.sh(codepuppy-check 第 [13/14] 步)每次本地闸打印,
# **只量不拦**(先量后闸,不设阈值)。它消费本文件的 `--print-jurisdiction`,不另抄一份清单。
# CLAUDE.md 的北极星那一段与本段说的是同一件事 —— 两处措辞不一致本身就是缺陷(`#1288` 退出条件 3)。
# 一句话:**这道门今天绿 ≠ 我们没有偏离。**
#
# ── 比较基准 = `origin/alpha`,不是 `origin/dev`(`#889`)──────────────────────────
# 这道门要回答的是「**这个 PR 自己**改了上游文件吗」,所以基准只能是它的目标分支 ——
# codepuppy-ci 的 `on: push/pull_request: branches: [alpha]`,分支保护也挂在 alpha 上。
# 原来两处写死 `origin/dev`(上游纯镜像分支),那是一个与目标分支无关的字面常量:
#
#   · 实测(2026-08-10):`origin/dev` 与 `origin/alpha` 的 merge-base 停在 `347510a73`
#     (2026-07-23),alpha 领先 289 个提交、dev 领先 261 个且仍在动 ⇒ `origin/dev...HEAD`
#     的窗口是 550 commits / 2467 文件,而不是这个 PR 改了什么。
#   · 它是 `origin/alpha...HEAD` 的**超集窗口** ⇒ 不漏报真违规,但会**过报**:那个窗口当天
#     点名 47 个上游文件,全靠下面那张 UPSTREAM_EXCLUDES(本意是登记**有意的收编**)恰好
#     吸收掉,才在当天给出与 alpha 基准相同的结论(两种基准当天都是 0)。
#     ⚠️ 这一句刻意**不写**白名单有多少条(`#1288`)。原文写的是「44 条」,而 2026-09-08 实测
#     `grep -c "^  ':(exclude)" scripts/north-star-guard.sh` → **48** —— 散文里的计数会随下面
#     那张表每加一条就烂一次,而没有任何东西会因此变红(这一处是 `#1290` 的实现方核出来的)。
#     那个数唯一的活来源是本文件自己的 `${#UPSTREAM_EXCLUDES[@]}`:它经下面的
#     `--print-jurisdiction` 交给 scripts/north-star-drift-metrics.sh,每次本地闸第 [13/14] 步
#     以「收编面」打印出来。要知道今天有多少条就去看那一行,**不要在散文里再养一个副本**。
#   · ⇒ 任何一次不在 exclude 表里的**合法**上游改动(fork-sync、收编前的上游变更),
#     都会让这道门在**每个 PR** 上恒红 —— 包括没碰它的 PR。本文件下面那句
#     「Drift here is worse than no gate: a permanently-red local guard trains you to ignore it」
#     说的正是这个,而 `#754`(pre-push 恒假红 ⇒ 第一道门实际关着)已经演过一遍。
#
# 判据不在这段散文里:north-star-guard.test.ts 造一个「只在 dev 窗口里、不在 alpha 窗口里」
# 的上游改动,断言守卫**不**点名它 —— 把基准还原成 origin/dev,那一条当场红。
#
# 例外(`#1664`):分支上含受审上游合并(换代整合分支的 M0)时,packages/ 以那个合并的**上游父**为基准,
# 见下文「含受审上游合并的分支」一节。
set -uo pipefail
cd "$(git rev-parse --show-toplevel)"

# ── `#1288`:只读模式 `--print-jurisdiction` —— 把辖区说出来,而不是让别人再抄一份 ────
# 漂移度量步(codepuppy-check 第 [13/14] 步,scripts/north-star-drift-metrics.sh)要回答的是
# 「我们现在**总共**偏离上游多少」。它需要的四样东西 —— 辖区、carve-out、上游镜像 ref、
# 收编白名单有多长 —— 全都住在本文件里,而本文件是它们的**唯一真源**(`#889`)。
# 让度量步自己再写一份 = `#637` 那个已经咬过我们一次的形状:两份清单各自漂移,而没有任何
# 东西会变红。所以这里开一个只读模式:打印这些值然后退出,**一个 git 命令都不跑、一个字节
# 都不判**。无参数时的行为逐字不变(CI 与 codepuppy-check 都不带参数)。
#
# `#1566`:第二个只读模式 `--print-takeover` —— 逐行打印 UPSTREAM_EXCLUDES 里的路径(去掉
# `:(exclude)` 前缀),给每日上游同步(`.github/workflows/sync-upstream.yml` 的
# `Takeover intake check`)当接管清单用。同步从**合并前的可信树**取本文件执行这个模式,
# 工作流里不另抄一份路径。与上一个模式同样不跑 git、不判字节。
#
# `--no-fetch`:守卫本体照判,只是不取远端 —— 比对本地已有的 origin/alpha 与 origin/dev(`bin/check --static`
# 用它:lane 交回前与整合器每合一路后跑,要的是离线、确定、几秒内给结论)。基准的身份与年龄照 `#913` 降级档报出来。
GUARD_MODE=guard
GUARD_FETCH=1
case "${1:-}" in
  '') ;;
  --no-fetch) GUARD_FETCH=0; shift ;;
  --print-jurisdiction) GUARD_MODE=print-jurisdiction; shift ;;
  --print-takeover) GUARD_MODE=print-takeover; shift ;;
  --print-upstream-parent) GUARD_MODE=print-upstream-parent; shift ;;
  *) echo "✗ 未知参数:$1(本脚本只接受 --no-fetch / --print-jurisdiction / --print-takeover / --print-upstream-parent)" >&2; exit 2 ;;
esac
[ "$#" -eq 0 ] || { echo "✗ 多余参数:$*" >&2; exit 2; }

# ── 辖区 = `packages/` 全树 −(Code Puppy 自有包 carve-out)。ADR-044 / `#1247` ─────────────
#
# 缺陷(2026-09-06 实测):辖区原本是一张 8 个包的枚举
# `packages/{opencode,core,server,tui,sdk,protocol,schema,client}`,而上游镜像 `origin/dev`
# 当天有 **32** 个包(`git ls-tree --name-only origin/dev packages/ | wc -l` → 32)。
# 24 个包在辖区外;其中 `app`/`ui` 由 ADR-034 的 roundtrip 门盖住,**其余 22 个零机制**:
# 往 `packages/plugin/src/index.ts`(**Hooks 契约本体**)与 `packages/llm/src/index.ts` 各写一行,
# 这道门报 `✓ zero upstream package edits` 且 `exit 0`。它是 alpha 分支保护上的必需 context,
# 于是「北极星绿」这句话对一大半地盘什么都没说,而下一次 fork-sync 照样冲突。
#
# 根因是**数据模型**,不是某一行写错:枚举对**新成员默认放行** —— 上游每加一个包就多一个盲区,
# 而没有任何东西会变红。ADR-043(`#1079` owner CHOICE=2)在**文件**那一层已经因为同一条理由
# 否掉过逐文件清单、改用结构性谓词。这里把同一条纪律搬到**包**这一层:辖区是整棵 `packages/`,
# **例外**才是清单 —— 例外默认拒,新成员默认覆盖。
#
# 行为判据在 packages/ui-mac/src/main/north-star-guard.test.ts 的 `#1247` 那一节:每一类包各造
# 一个已知该红的输入,并各带一个控制组(辖区换回 8 包 / 抹掉 carve-out),先证明夹具测得出
# 已知的坏。防漂断言在 packages/ui-mac/src/main/local-gate-parity.test.ts。
UPSTREAM_PATHS="packages"

# carve-out:Code Puppy 自有的 workspace 包 —— `origin/dev` 里**根本没有**这些路径
# (ADR-004 后果②:新增 workspace 包必然改写根 bun.lock;ADR-016 前端接管;REQ-224 契约消费者;
# `codepuppy-kernel` 插件包内核(ADR-052);`codepuppy-engine-native` 受管引擎的 Rust AI SDK 模块(ADR-061)。`#1668` 的五个冻结前端落点 `codepuppy-{app,ui,session-ui,sdk-v1,core-util}`
# 已随 ADR-056 删除(#1911,已落 origin/alpha),自 `#1912` 起从清单拿掉 —— 包都不在了,留着豁免只是空白支票)。
# 为什么是整包豁免、而不是走 ADR-043 的逐文件谓词:那个谓词要求每个文件**自报家门**
# (`codepuppy-*` 命名或写一行 marker),而这些包里成千上万个文件全归 Code Puppy 管 —— 逐文件登记
# 只会把「改自己的代码」变成一道恒红门。
# **这张清单由下面的运行期自检逐条对着上游镜像验一遍**:把一个真上游包写进来,是绕开整道门
# 最便宜的一步(一行配置换一整个包的豁免),它不能只靠人看。
CODEPUPPY_OWNED_PACKAGES="ext ui-mac codepuppy-contracts-consumer codepuppy-kernel codepuppy-engine-native"

# `#1668`:原来的 carve-out ②(ROUNDTRIP_PACKAGES="app ui")已撤。`packages/{app,ui}` 是上游 2.x 原样、
# Code Puppy 不用(前端在 packages/ui-mac,ADR-056),是普通上游路径,本门照常判。

# carve-out 落成 pathspec。刻意**不**并进下面的 UPSTREAM_EXCLUDES:那张表的语义是
# 「ADR-033/035/038/041/042 逐文件**收编**」,与「这个包根本不归本门管」不是一回事,混在
# 一起会让「新增收编须自己的 ADR」这条纪律在阅读时失焦。
CARVEOUT_PATHSPECS=()
for pkg in $CODEPUPPY_OWNED_PACKAGES; do
  CARVEOUT_PATHSPECS+=(":(exclude)packages/$pkg")
done
# 被接管/生成文件的例外,与 codepuppy-ci.yml 的 `excludes=()` 逐条对齐。新增收编须自己的 ADR,
# 不得静默加 exclude(ADR-029 §3)。两处逐条相同由 local-gate-parity.test.ts 判(`#637`)。
#
# `#1664`(换代 #1662 的 L2,裁决书 F10):下面是**过渡清单** —— 换代前 49 条里在 OpenCode 2 合并目标
# `33f94fce96` 仍然存在的 15 条。另 34 条所在的文件随 v1 引擎整包删除(`packages/opencode`、`packages/sdk/js`
# 等),随之出清单(能力清点表 §9)。M0 把这 15 个文件也取成了上游原样;L4 逐条重判「退回 L0 / 重新接管」,
# 定出最终清单并在 ADR-047「精确接管面」写理由。
UPSTREAM_EXCLUDES=(
  # S17, signed ADR-040 amendment v3: pre-evaluation admission, duplicate settlement, and no host-code fallback.
  ':(exclude)packages/core/src/plugin/supervisor.ts'
  ':(exclude)packages/core/src/plugin/module.ts'
  # alpha-work#366: plugin.ts also says whether the approval rules of Code Puppy stand in a folder; permission.ts, tool.ts and
  # mcp/index.ts below ask it at their `codepuppy(#366)` blocks. Why, guards, upgrade checks and retirement: ADR-047, its row.
  ':(exclude)packages/core/src/plugin.ts'
  # S14 / ADR-053: hosted discovery/config isolation and pre-generation Console exclusion.
  ':(exclude)packages/core/src/config/discovery.ts'
  ':(exclude)packages/core/src/plugin/internal.ts'

  # ADR-051: call-scoped execution host dispatch in the local Environment driver. OpenCode 2.6.7 moved the driver from
  # environment/environment.ts to environment/index.ts; the takeover follows it, with the same scope.
  ':(exclude)packages/core/src/environment/index.ts'
  # #1776 S-01 / r22: native Effect cancellation reaches the approved promise command/hook callback context.
  ':(exclude)packages/plugin/src/promise/adapter.ts'
  ':(exclude)packages/plugin/src/promise/command.ts'
  ':(exclude)packages/plugin/src/promise/registration.ts'
  # ADR-050 / SC-01 (U-38/U-39): capture lifecycle, matching hook surfaces and their proofs.
  ':(exclude)packages/core/src/shell.ts'
  ':(exclude)packages/plugin/src/effect/shell.ts'
  ':(exclude)packages/plugin/src/promise/shell.ts'
  ':(exclude)packages/core/test/tool-shell.test.ts'
  ':(exclude)packages/core/test/shell-cleanup.test.ts'

  # ADR-050 / SC-02 (U-40): root progress and the matching Effect/Promise hook surface
  # (packages/plugin/src/promise/adapter.ts is also SC-02; its single entry is the #1776 S-01 row above).
  # #1804 / U-45 (owner 2026-11-27「允许改这一处（推荐）」): the same file's `codepuppy(#1804, U-45)` blocks let a started
  # execute.after chain finish before a stopping engine interrupts the turn and record its result as the last snapshot;
  # judge packages/core/test/tool-registry.test.ts and the #1647 AC1 row of packages/ui-mac/src/main/engine-cases.test.ts.
  ':(exclude)packages/core/src/tool.ts'
  ':(exclude)packages/plugin/src/effect/tool.ts'
  ':(exclude)packages/plugin/src/promise/tool.ts'
  ':(exclude)packages/core/test/tool-registry.test.ts'
  ':(exclude)packages/core/test/plugin/promise-tool.test.ts'
  ':(exclude)packages/core/test/plugin/tool-input-repair.test.ts'

  # #1662 L4(ADR-047「精确接管面」):换代后的最终清单。旧清单 49 条不继承 —— 34 条随文件消失删除,
  # 仍存在的 15 条逐条重判,每条的去留、它握的决定与 2.x 上的握法登记在
  # docs/architecture/codepuppy-authority-registry.json(判官 packages/ext/src/policy/authority-registry.test.ts)。
  # ADR-042(#1047):OAuth 回环成功/失败页是产品外观;ADR-007 的 Vite 品牌变换到不了引擎直出的回调页,
  # 插件也没有改写它的挂点 —— 2.x 上原样重新接管,改动面只有产品名与字标。
  ':(exclude)packages/core/src/oauth/page.ts'
  ':(exclude)packages/core/test/oauth-page.test.ts'
  # ADR-038(#668;#1662 裁决第 2 项):审批请求的应答期限。2.x 的 `Permission.assert` 对回复无限期等待,
  # 插件只能改判定(`permission.hook.evaluate`)改不了等多久;插件侧看门狗回 reject 会级联整个会话 ——
  # ADR-038 否决过的形状。接管面只有 `Deferred.await` 那一处的有界等待与具名失败(`codepuppy(ADR-038)` 标注块)。
  # INT-safety I-13(SPEC-engine-config-fence BR-02,owner 2026-11-20「两份都批准」):引擎库被围栏的进程写得进,判定不再并入项目级
  # 已存批准(`codepuppy(I-13 L1)`)、会话行只取 deny(`codepuppy(I-13 L2)`);判据 packages/core/test/codepuppy-engine-db-records.test.ts
  # 与真引擎 packages/ui-mac/src/main/engine-db-records.engine.test.ts。
  ':(exclude)packages/core/src/permission.ts'
  # #1563 / #1565 / #1572 / ADR-041(#1662 裁决第 5 项):MCP 运行时没有插件挂点 —— 启动、重连、并发、连接前的随包声明、
  # 失败归因都在 core 内部。v1 接管的是 packages/opencode/src/mcp/index.ts,这是同一权威换接法。规则本体在 Code Puppy
  # 自有的 codepuppy-startup.ts / codepuppy-first-party-mcp.ts;三个上游文件只在 `codepuppy(...)` 标注处调用它们。
  # 判据 packages/core/test/codepuppy-mcp-runtime.test.ts。
  # INT-safety I-20(SPEC-stored-credentials-fence,owner 2026-11-20「两份都批准」):client.ts 的 codepuppy(#1562, I-20) 块里,治理云连接器每个
  # 请求的凭据改读进程内凭据表(readCodePuppyCredential),不读文件;判据 packages/ui-mac/src/main/engine-cases.test.ts。
  # #2000 F9(owner 2026-12-08:「这个使用到才启动。大部分的使用时不会使用 office 浏览器等工具吧。」):本地连接器在第一次用到时才起进程,
  # 不随目录打开而起。mcp/index.ts 已在本表(ADR-041),新决定只在它的 `codepuppy(#2000 F9)` 标注处调用 Code Puppy 自有的
  # mcp/codepuppy-first-use.ts;登记 docs/architecture/codepuppy-authority-registry.json `mcp-local-first-use-start`,
  # 判据 packages/core/test/codepuppy-mcp-first-use.test.ts。
  # #1776 S-12 / ADR-047: one optional RemoteConfig transport field; SDK selection stays in the existing client.
  ':(exclude)packages/schema/src/mcp.ts'
  # #1776 S-12 companion schema regression and generated public API projection; same approved transport field.
  ':(exclude)packages/schema/test/mcp.test.ts'
  ':(exclude)packages/client/src/promise/generated/types.ts'
  ':(exclude)packages/core/src/mcp/client.ts'
  ':(exclude)packages/core/src/mcp/connection.ts'
  ':(exclude)packages/core/src/mcp/index.ts'
  # INT-mcp-and-plugin-platform I-01: DCR consent uses Code Puppy; RFC 7009 revokes tokens on disconnect/re-auth.
  # OpenCode 2.6.7 deleted test/mcp-oauth.test.ts and test/mcp.test.ts; Code Puppy's cases live in its own
  # packages/core/test/codepuppy-mcp-{oauth,client}.test.ts, so neither test is a takeover any more.
  ':(exclude)packages/core/src/mcp/oauth.ts'
  # #1572 settle(#1666 裁决 6737930969、6756103246 第 2 项 (b)):模型请求的网络失败在 toSessionError 结算,插件到不了 ——
  # `session.hook.retry` 的 `error` 是只读的。接管面只有 Transport 分支(`codepuppy(#1572)` 标注块):调 Code Puppy 自有的
  # 分类器,把层作为登记码前缀写进 message(packages/schema/src/codepuppy-net-failure.ts)。上游
  # session-runner-retry.test.ts 那条 toSessionError 断言写的正是被替换的旧文本,随源文件成对接管(先例:oauth 的 page.ts 与它的测试)。
  # 判据 packages/core/test/codepuppy-net-failure-settle.test.ts。
  ':(exclude)packages/core/src/session/to-session-error.ts'
  ':(exclude)packages/core/test/session-runner-retry.test.ts'
  # ADR-041 决策 2(#1666 裁决 6756103246 第 4 项):MCP 工具与内置工具撞有效名时拒掉 MCP 那一个,不许后写覆盖。McpTool 的注册
  # 走上游工具注册表的后写覆盖,没有插件挂点;接管面只有注册循环的 `codepuppy(ADR-041)` 标注块。
  # 判据 packages/core/test/codepuppy-mcp-tool-collision.test.ts。
  ':(exclude)packages/core/src/tool/mcp.ts'
  # #1560(#1666 裁决 6737930969):用户为会话选定的模型优先于命令和命令 agent 推荐的模型。命令在执行体里自己 switchModel、
  # 自己给子任务子会话定模型,没有插件挂点;接管面是两处 `codepuppy(#1560)` 标注,外加 #1129 E6(#1666 Unit E):子任务命令
  # 建子会话前走 subagent 工具的权限路径(`codepuppy(#1129 E6)` 标注),由扩展策略追加的 deny 规则决定。
  # 判据 packages/core/test/codepuppy-command-model-priority.test.ts。
  ':(exclude)packages/core/src/config/plugin/command.ts'
  # 界面与当前正式版一致(#1666 Unit F;owner 2026-11-12 经编排器转达:「同意，多接管两个上游文件，需要再唯一权威中记录多接管的内容。」):审阅面板要显示引擎以 synthetic
  # 消息开启的回合(后台子任务空闲后完成)的改动;SessionDiff.turn 只认 user 锚点,插件改不了。接管面三处 `codepuppy(UI parity)` 标注。
  # 判据 packages/core/test/codepuppy-session-diff-synthetic.test.ts。
  ':(exclude)packages/core/src/session/diff.ts'
  # 大文件的改动不把引擎停住(alpha-work#366;编排器 2026-12-25 裁定接管,没有 owner 原话):`edit`、`write`、`patch` 与 Code Mode 写文件前先把
  # 新旧两份文本逐行比较,上游没给上限,引擎唯一的线程在比完之前什么都不做 —— 打包引擎实测 1 MB 全行改写停 54 秒,5 MB 150 秒仍未结束。
  # 比较在工具内部,没有插件挂点。接管面只有 `codepuppy(alpha-work#366)` 标注处(传上限、越限时改给整份改动);上限与整份改动的写法在自有的
  # tool/plugin/codepuppy-whole-change.ts。判据 packages/core/test/codepuppy-file-diff-limit.test.ts。
  ':(exclude)packages/core/src/tool/plugin/file-diff.ts'
  # 界面与当前正式版一致(#1666 Unit F;owner 2026-11-12 经编排器转达:「同意，多接管两个上游文件，需要再唯一权威中记录多接管的内容。」):文件面板要收到整个项目的文件
  # 变化(0.1.26 在主进程打开 OPENCODE_EXPERIMENTAL_FILEWATCHER 时监视整个项目);2.x 的 LocationWatcher 只监视分支文件,没有插件挂点。
  # 接管面只在 `codepuppy(UI parity)` 标注块,开关与忽略表在自有的 codepuppy-project-watch.ts。判据 packages/core/test/codepuppy-project-watch.test.ts。
  ':(exclude)packages/core/src/filesystem/location-watcher.ts'
  # I-08(INT-upstream-upgrade-readiness;owner 2026-11-12 经编排器转达:「工具服务提示选 A，核心包测试配置同意接管」):每个测试都与
  # 用户真实数据目录隔离。bun 只读当前目录的 bunfig,core 的测试预载只能写在这里;接管面只有预载列表前插共享预载
  # scripts/test-isolation/preload.ts 那一行,上游自己的 test/preload.ts 照旧跟在后面。判据 packages/core/test/codepuppy-test-isolation.test.ts。
  ':(exclude)packages/core/bunfig.toml'
  # #1713 / ADR-049(owner 2026-11-13 经编排器转达:「要做。」):项目自带的 OpenCode 配置按 #1709 的项目信任放行。config.ts 是每个消费方
  # 拿项目配置的唯一汇合点,上游只有全局开关 project、插件接口没有配置编辑器、托管策略忽略不了单个键;接管面只在 load() 一条链上的
  # `codepuppy(ADR-049)` 标注(读一次信任、项目文档校验前过滤与解码后再拿一次、托管策略之后插闸门文档),规则本体在 Code Puppy 自有的
  # config/codepuppy-project-gate.ts。范围与逐文件复核见 ADR-049;判据 packages/core/test/codepuppy-project-gate{,-upgrade}.test.ts 与真引擎两臂。
  # INT-safety I-13 L3(SPEC-engine-config-fence BR-02):load() 不再装载 wellknown 文档(`codepuppy(I-13 L3)`;只为它服务的
  # loadWellknownEntry / loadWellknown 一并删掉,上游同步时这一段要人工移植);判据同上一条 I-13。
  # INT-safety I-20(SPEC-stored-credentials-fence BR-02 / BR-03):显式文件与内联内容在 substitute 之前先向主进程拉凭据表、只在封闭清单位置代入
  # (`codepuppy(I-20)` 标注块与 loadFile 的文档种类参数);其它文档不动。判据 packages/core/test/codepuppy-stored-credentials.test.ts 与真引擎
  # packages/ui-mac/src/main/engine-cases.test.ts。
  ':(exclude)packages/core/src/config.ts'
  # #1713 / ADR-049:md 读取点只调用同一闸门;判据与复核清单同上。
  ':(exclude)packages/core/src/config/plugin/skill.ts'
  # S-05 r16: optional provenance in the native value/codec, with its existing module proof.
  ':(exclude)packages/core/src/instruction-discovery.ts'
  ':(exclude)packages/core/test/instruction-discovery.test.ts'
  ':(exclude)packages/core/src/config/plugin/instruction.ts'
  ':(exclude)packages/core/src/session/instruction-state.ts'
  ':(exclude)packages/core/src/session/instructions.ts'
  ':(exclude)packages/core/test/instruction-state.test.ts'
  ':(exclude)packages/core/test/session-instructions.test.ts'
  ':(exclude)packages/core/src/config/plugin/agent.ts'
  # INT-safety I-13 L2 / DESIGN-engine-config-fence D16(owner 2026-11-20 经编排器转达:「两件都同意」):会话行上的规则只有 deny 参与。
  # 会话上下文在 select 内部把会话行并进决定本次请求有哪些工具、技能与连接器说明的规则,插件钩子在那之后才拿到工具表,改不了这次合并;
  # 接管面只有 :136 那一行的 `codepuppy(I-13 L2)` 行尾标注。判据 packages/ext/src/policy/session-row-rules.test.ts 的会话上下文三条
  # (上游原文件 ⇒ E4 第二臂红)。
  ':(exclude)packages/core/src/session/context.ts'
  # #1776 S-06, DESIGN-local-plugin-install v3.1 §10: awaited before-commit / after-publication hooks only.
  ':(exclude)packages/core/src/session/compaction.ts'
  # #1776 S-10, DESIGN-local-plugin-install v3.4 §6: only the default-coding mark on the engine fallback system part.
  ':(exclude)packages/core/src/session/model-request.ts'
  # Paired existing-module S-04/S-06 regression tests (same approved lifecycle authority).
  ':(exclude)packages/core/test/config/reload.test.ts'
  ':(exclude)packages/core/test/session-compaction.test.ts'
  ':(exclude)packages/core/test/session-native-compaction.test.ts'
  # INT-safety I-13 D13 / SPEC-engine-config-fence BR-07(owner 2026-11-20 在编排器给的三个选项里选 A,原话:「我建议 A：改存到引擎数据目录」):
  # 计划助手的计划文件放在引擎数据目录(global.data/plan),~/.opencode 整个受保护、谁都不建。目录在插件内部算出,同一个值写进存档的提醒、编辑放行
  # 与拒绝文案;插件能另加一条放行,改不了告诉模型往哪写的那句提醒。接管面只有 plan.ts:31 那一个值(`codepuppy(I-13 D13)` 行尾标注);上游
  # plan.test.ts 钉的正是这个目录,随源文件成对接管,只改 :27 的期望目录。判据:该测试的提醒 / 编辑放行 / 拒绝文案三条与真引擎
  # packages/ui-mac/src/main/engine-config-fence.engine.scenario.test.ts 的 fresh 臂(上游原文件 ⇒ 都红)。
  ':(exclude)packages/core/src/plugin/plan.ts'
  ':(exclude)packages/core/test/plugin/plan.test.ts'
  # ADR-054 / #1885(owner 2026-12-02 U-07:「1. 终稿批准与发车：确认，批准；」批准 DESIGN-mcp-2026-extensions v1 §2.2 R-S/R-B/§6):
  # Skills over MCP 的描述符、按需读取与回合稳定技能索引。技能注册表只认带完整正文的条目、索引按差分渲染并会写删除墓碑、
  # skill:// 虚拟读取只认内存正文,三处都没有插件挂点。改动只在 `codepuppy(#1885)` 标注;规则本体在自有文件 mcp/skills.ts 与
  # util/codepuppy-skill-consent.ts。两份上游测试随源成对接管(旧断言写的正是被替换的差分文本 / 模拟服务补齐新方法)。
  # MCP Tasks 只改既有接管的 mcp/{client,index}.ts 与 tool/mcp.ts,终态走既有 durable session.synthetic,不新增接管。
  ':(exclude)packages/core/src/skill.ts'
  ':(exclude)packages/core/src/skill/instructions.ts'
  ':(exclude)packages/core/src/tool/plugin/skill.ts'
  ':(exclude)packages/core/src/tool/plugin/read.ts'
  ':(exclude)packages/core/test/skill/instructions.test.ts'
  ':(exclude)packages/core/test/tool-skill.test.ts'
  # #2000 D2(owner 2026-12-08 裁决,经编排器派发书转达:打开着视图的目录从不因空闲被回收 —— 看着就算活动;没打开的目录照旧可回收):
  # 空闲清理只认对话活动、终端与后台任务,没有插件挂点。接管面只有清理判定那一行的 `codepuppy(#2000 D2)` 标注,读 Code Puppy 自有的
  # util/codepuppy-location-view.ts 里桌面续的租约;租约由 ext 的 RPC(ext/src/location-view.ts)续。登记
  # docs/architecture/codepuppy-authority-registry.json `location-viewed-not-idle`,判据 packages/core/test/codepuppy-location-view.test.ts。
  ':(exclude)packages/core/src/location-activity.ts'
)

# ── UPSTREAM_PATHS 里住着的 Code Puppy 自有文件:结构性谓词,不是逐文件清单(`#1085` / ADR-043)──
#
# 缺陷(`#971` 实测):我们有一批**自己写的**文件住在上游包目录里(闸门测试、`tool-identity.ts`
# 本体、ADR-033 的两条迁移…)。落地那一次是 `A`,`--diff-filter=DMR` 不点名 —— ADR-041 第 72 行
# 据此写下「新增文件因 guard 的 DMR 策略不需要排除」。**那个豁免只在落地那一刻成立**:文件进了
# `origin/alpha` 之后,任何一次修改都是 `M`,守卫当场红。于是「给自己写的判据补一条用例」要先走
# 一轮 owner 级 ADR 修订,而门红时最省事的反应是 `--no-verify` —— 那会把**所有**门一起关掉。
#
# owner 裁决(`#1079` CHOICE=2):走**结构性谓词**,不走逐文件 exclude 清单。清单对新成员默认
# 放行(每来一个新人都要再走一轮收编),谓词对新成员默认覆盖。
#
# 谓词 = 两个因子的**合取**,缺一不豁免:
#   ① 出身:这条路径在上游镜像 `origin/dev` 里**不存在**。dev 是上游纯镜像(ADR-005),
#      真上游文件按定义在它里面 ⇒ 这一条单独就挡住了「把真上游改动放行」的绝大部分。
#   ② 自报家门:basename 以 `codepuppy-` 开头,**或**文件里写着 `north-star:codepuppy-owned`。
#
# 为什么必须是合取,而不是任一条单独成立:
#   · 只有①:`origin/dev` 是个会陈旧的 ref。fetch 失败(实测 3 次 1 次)+ 上游在这段窗口里
#     新增一个文件并被 sync 合进 alpha ⇒ 那个**真上游**文件在本地 dev 里查不到 ⇒ 被放行。
#   · 只有②:上游哪天新增一个 `codepuppy-*.ts`(或正文里恰好出现那个 token),就自动获得豁免。
#   合取之后,要骗过它得同时满足「dev 陈旧到看不见它」和「它叫 codepuppy-* / 带着我们的 token」——
#   把 token 抄进一个真上游文件不管用,因为①会否掉它(dev 里有这条路径)。
#
# ② 的内容取**改动后**的版本(工作树 → HEAD → 基准,取第一个取得到的)。这不是漏洞:伪造
# marker 只在①也成立时才有效,而①对真上游文件不成立。
#
# 边界(诚实登记,不谎称穷尽):
#   · `origin/dev` 整个 ref 取不到 ⇒ 豁免**整体停用**(fail-closed),回到本谓词之前的行为:
#     UPSTREAM_PATHS 下的每一处改动都算上游改动。方向安全(过报,不漏报)。
#   · 上游**删掉**、而 alpha 留着的文件,①成立 ⇒ 它要拿到豁免仍需②(得有人显式标记)。
#   · 谓词判的是**路径**,不是内容:它回答「这条路径是不是上游的」,不回答「这次改动对不对」。
UPSTREAM_MIRROR="origin/dev"
CODEPUPPY_OWNED_MARKER="north-star:codepuppy-owned"

# `#1288` 只读模式的落点:上面五个值全部定义完、而**任何** git 命令都还没跑。放在这里是判据
# 的一部分 —— 度量步在拿不到 origin/dev 时要自己判「未测量」,它不能先被守卫的 fetch/降级
# 逻辑改写状态。行为判据在 packages/ui-mac/src/main/north-star-drift-metrics.test.ts:那里把
# 本脚本复制一份、只删掉三条 exclude,断言度量步打印的条数**跟着变**(杀掉「印一个写死的数」)。
# ── 受审上游合并的判定(`#1664`,说明见下文「含受审上游合并的分支」一段):写成函数,守卫与只读模式
# `--print-upstream-parent` 共用这一份。只读模式不 fetch,用本地已有的 origin/alpha(陈旧只会把窗口撑宽,
# 合并照样认得出)。守卫只看 origin/alpha..HEAD(本分支自己带进来的合并);只读模式在那里找不到时再看
# HEAD 的整段历史,理由见只读模式那一段。
tree_has_codepuppy_package() { # $1 = commit
  local pkg
  for pkg in $CODEPUPPY_OWNED_PACKAGES; do
    git cat-file -e "${1}:packages/${pkg}" 2>/dev/null && return 0
  done
  return 1
}
# 在 `git rev-list` 给出的候选合并里(离 HEAD 最近的先列)找第一个上游合并。$@ = rev-list 的范围参数;
# git 列不出候选 ⇒ 返回 1(守卫本体不看返回值,行为同改前)。
detect_upstream_merge_in() {
upstream_merge=""
upstream_parent=""
local merges
merges="$(git rev-list --topo-order --merges "$@")" || return 1
for merge in $merges; do
  for parent in $(git rev-list --no-walk --parents "$merge" | cut -d' ' -f3-); do
    if ! tree_has_codepuppy_package "$parent"; then
      upstream_merge="$merge"
      upstream_parent="$parent"
      return
    fi
  done
done
}
detect_upstream_merge() { detect_upstream_merge_in origin/alpha..HEAD; }

if [ "$GUARD_MODE" = print-jurisdiction ]; then
  printf 'UPSTREAM_PATHS\t%s\n' "$UPSTREAM_PATHS"
  printf 'CODEPUPPY_OWNED_PACKAGES\t%s\n' "$CODEPUPPY_OWNED_PACKAGES"
  printf 'UPSTREAM_MIRROR\t%s\n' "$UPSTREAM_MIRROR"
  printf 'UPSTREAM_EXCLUDES_COUNT\t%s\n' "${#UPSTREAM_EXCLUDES[@]}"
  exit 0
fi
if [ "$GUARD_MODE" = print-upstream-parent ]; then
  # I-09:文档类闸(scripts/docs-gates.sh)在含受审上游合并的分支上只判 Code Puppy 的地盘 —— 与上游父逐字节
  # 相同的路径是上游的,不归我们 lint。上游父怎么认只在这里定义一次。
  # 合入 alpha 之后,M0 已在 origin/alpha 里,本分支窗口找不到它,而树里那一大片上游原样文件还在 —— 整树扫描的
  # NUL 闸每一跑都要认得出它们(2026-11-12:alpha 上 371 个上游原样的 .wasm/.webp/.avif/.woff 让全量门恒红)。所以
  # 窗口里没有时,再找 HEAD 整段历史里离 HEAD 最近的上游合并(以后的上游同步合并同理,最近的那次算数)。守卫本体
  # 不走这一步:它答「这个 PR 自己改了什么」,合入之后回到 origin/alpha 基准。
  # git 列不出候选 ⇒ 非零退出(测不到不是「没有」,调用方当场红);历史里确实没有上游合并 ⇒ 什么都不印,调用方全量扫。
  upstream_parent=""
  if git rev-parse --verify --quiet origin/alpha >/dev/null; then
    detect_upstream_merge || { echo "✗ 列不出 origin/alpha..HEAD 的合并 —— 认不出上游父(不是「没有」)" >&2; exit 1; }
  fi
  if [ -z "$upstream_parent" ]; then
    detect_upstream_merge_in HEAD || { echo "✗ 列不出 HEAD 历史里的合并 —— 认不出上游父(不是「没有」)" >&2; exit 1; }
  fi
  [ -z "$upstream_parent" ] || printf '%s\n' "$upstream_parent"
  exit 0
fi
if [ "$GUARD_MODE" = print-takeover ]; then
  # `#1662` F10:清单可以为空;macOS 的 bash 3.2 在 `set -u` 下展开空数组报 unbound,用 `${a[@]+…}` 形式。
  for spec in ${UPSTREAM_EXCLUDES[@]+"${UPSTREAM_EXCLUDES[@]}"}; do
    printf '%s\n' "${spec#:(exclude)}"
  done
  exit 0
fi

# 因子①:上游镜像里有没有这条路径。
mirror_has() { git cat-file -e "${UPSTREAM_MIRROR}:$1" 2>/dev/null; }

# 因子②:命名约定,或文件里显式写着 marker。内容按 工作树 → HEAD → 基准 取第一个取得到的版本
# (被删掉的文件在工作树里没有内容,但它仍要判得出来)。
#
# **刻意不用管道**(`… | grep -qF`)。本脚本开着 `pipefail`,而 `grep -q` 命中即退出、写端拿到
# SIGPIPE ⇒ 整条管道的退出码是 141 —— 文件一大就把「找到了 marker」读成「没找到」。实测:
#   $ bash -c 'set -uo pipefail; cat big.txt | grep -qF token; echo $?'   → 141
# 方向是 fail-closed(误判成上游 ⇒ 假红)而不是放行,但它取决于文件多大、marker 在第几行,
# 是那种「今天绿明天红」的不可复现门。命令替换没有这个问题。
declares_codepuppy_owned() {
  case "${1##*/}" in codepuppy-*) return 0 ;; esac
  local body
  body="$(cat "$1" 2>/dev/null || git show "HEAD:$1" 2>/dev/null || git show "origin/alpha:$1" 2>/dev/null)" || return 1
  case "$body" in *"$CODEPUPPY_OWNED_MARKER"*) return 0 ;; esac
  return 1
}

# `#1664`:含受审上游合并的分支上(upstream_parent 由下文判出),因子①改问**上游父**里有没有这条路径,
# 不再问 origin/dev —— 镜像会陈旧(2026-11-09 仍是 1.x 的 055d95bb),2.x 新增的上游文件在它里面查不到,
# 往里写一行 marker 就会被放行。上游父里存在的路径一律不豁免。
is_codepuppy_owned() {
  if [ -n "${upstream_parent:-}" ]; then
    git cat-file -e "${upstream_parent}:$1" 2>/dev/null && return 1
    declares_codepuppy_owned "$1"
    return
  fi
  [ "$mirror_ok" -eq 1 ] || return 1
  mirror_has "$1" && return 1
  declares_codepuppy_owned "$1"
}

# ── fetch 失败时的降级,以及它为什么必须自报家门(`#913`)───────────────────────────
# 这条 fetch **间歇失败**(实测:`#889` 实现方约 3 次 1 次、主 session 复验 3 次撞到 1 次,
# 手跑同一条命令 exit 0 —— 与 CLAUDE.md 记的 `api.github.com` 代理抖动同形)。失败时守卫按
# 设计降级到「本地上一次拿到的 origin/alpha」继续跑,**方向是安全的**:陈旧基准只会把比较
# 窗口撑得更宽 ⇒ 过报,不会漏报真违规。
# 真正的问题是**可见性**:那行 warn 混在一整屏门输出里极易被略过,而「落后 1 个提交」与
# 「落后 3 周」原来长得一模一样 ⇒「守卫今天绿」这句话的含义,取决于一个没人看得见的量。
# 所以降级时把基准的身份与年龄一并报出来(在基准 ref 确认存在之后的那一段)。
# CI 不走这条路:codepuppy-ci.yml 的 `Ensure origin/alpha is available` 步是裸 fetch,失败即 job
# 红。降级只属于本地档。
fetched=1
mirror_fetched=1
if [ "$GUARD_FETCH" -eq 0 ]; then
  fetched=0
  mirror_fetched=0
  echo "    · --no-fetch: comparing against the local origin/alpha and origin/dev (no remote fetch)"
elif ! git fetch --no-tags origin alpha --quiet 2>/dev/null; then
  fetched=0
  echo "    (warn: could not fetch origin/alpha — comparing against last-known origin/alpha)"
fi

# 上游镜像只用来判「这条路径是不是上游的」,**不参与比较基准**(基准仍是 origin/alpha,`#889`)。
# 取不到不致命:用本地上一次拿到的 origin/dev,并把它的身份与年龄报出来(同 `#913` 的纪律)。
[ "$GUARD_FETCH" -eq 0 ] || git fetch --no-tags origin dev --quiet 2>/dev/null || mirror_fetched=0

# 基准取不到就**当场红**,不是静默放行(`#889`)。原来的写法是
# `git diff … origin/dev…HEAD … 2>/dev/null || true`:ref 不存在时 git 报错被吞掉、
# `|| true` 把它变成空串 ⇒ 「已提交改动」那半边守卫**静默消失**而这一步报 ✓。
# 一道给出结论、而结论不再回答我们以为它在回答的那个问题的门,比没有门更贵。
if ! git rev-parse --verify --quiet origin/alpha >/dev/null; then
  echo "    ✗ 比较基准 origin/alpha 取不到 —— 本次守卫作废(不是通过)。"
  echo "      → 先 \`git fetch origin alpha\`;拿不到基准时这道门无法回答「这个分支改了哪些上游文件」。"
  exit 1
fi

# `#913`:降级时把「这一跑到底量的是什么」写进输出 —— 基准的身份(sha)、它有多旧、以及
# 比较窗口因此有多宽。窗口宽度 = 有多少条提交落进了 `origin/alpha...HEAD`,也就是过报的量。
# 注意这里报的都只能是**本地可知**的量:fetch 都失败了,真实远端领先多少条无从得知,所以
# 报的是基准提交自己的日期与 `origin/alpha..HEAD` 的条数,**不是**「落后远端 N 条」。
# 判据不在这段散文里:north-star-guard.test.ts 造「fetch 拿不到 + last-known 陈旧」的情形,
# 断言输出里读得出基准 sha 与陈旧程度,并且 fetch 正常时这一段**不出现**(否则一个「无条件
# 永远打印一句年龄」的实现也能满足前者)。
if [ "$fetched" -eq 0 ]; then
  base_sha="$(git rev-parse --short origin/alpha 2>/dev/null || echo '?')"
  base_date="$(git log -1 --format=%cd --date=short origin/alpha 2>/dev/null || echo '?')"
  base_age="$(git log -1 --format=%cr origin/alpha 2>/dev/null || echo 'unknown age')"
  base_window="$(git rev-list --count origin/alpha..HEAD 2>/dev/null || echo '?')"
  echo "      baseline: last-known origin/alpha @ ${base_sha} — dated ${base_date} (${base_age}); window origin/alpha..HEAD = ${base_window} commits"
fi

# 镜像 ref 取不到 ⇒ Code Puppy 自有豁免整体停用,而不是「反正查不到就当 Code Puppy 自有」。后者会把
# 每一次上游改动都放行,是这道门能犯的最贵的错。
mirror_ok=1
if ! git rev-parse --verify --quiet "$UPSTREAM_MIRROR" >/dev/null; then
  mirror_ok=0
  echo "    (warn: 取不到上游镜像 ${UPSTREAM_MIRROR} — Code Puppy 自有豁免本跑整体停用(fail-closed):UPSTREAM_PATHS 下每一处改动都按上游改动处理)"
fi
if [ "$mirror_ok" -eq 1 ] && [ "$mirror_fetched" -eq 0 ]; then
  echo "      mirror: last-known ${UPSTREAM_MIRROR} @ $(git rev-parse --short "$UPSTREAM_MIRROR") — dated $(git log -1 --format=%cd --date=short "$UPSTREAM_MIRROR") ($(git log -1 --format=%cr "$UPSTREAM_MIRROR"))"
fi

# ── CODEPUPPY_OWNED_PACKAGES 的运行期自检(ADR-044 / `#1247`)────────────────────────────
# 辖区变成「整棵 packages/ 减 carve-out」之后,**那张 carve-out 清单就是这道门的软肋**:往
# CODEPUPPY_OWNED_PACKAGES 里加一个词,就把一整个上游包移出辖区,而其余每一条断言照样绿。
# 所以它必须有机械判据 —— 判据现成:Code Puppy 自有包按定义在上游镜像里**查无此路径**。
# 镜像取不到时跳过(上面已经因此发过警告);那一档只是「这一跑没验」,不是放行,因为辖区
# 本身不依赖镜像。
if [ "$mirror_ok" -eq 1 ]; then
  forged=""
  for pkg in $CODEPUPPY_OWNED_PACKAGES; do
    if mirror_has "packages/$pkg"; then forged="${forged} packages/$pkg"; fi
  done
  if [ -n "$forged" ]; then
    echo "    ✗ CODEPUPPY_OWNED_PACKAGES 里有上游镜像 ${UPSTREAM_MIRROR} 里就存在的包:${forged}"
    echo "      → 上游有的包不是 Code Puppy 自有。把它写进那张清单等于给整个包发豁免,本次守卫作废(不是通过)。"
    echo "      → 真要接管上游文件,走 ADR-029 的阶梯并逐文件登记进 UPSTREAM_EXCLUDES,不要动包级 carve-out。"
    exit 1
  fi
fi

# ── 含受审上游合并的分支:packages/ 以那个合并的上游父为基准(`#1664`,#1662 裁决书 F3)────────────
# 换代整合分支上有一个真合并提交 M0,第二父是 OpenCode 2 的上游提交(`33f94fce96`),树按规则构造:上游路径
# 取上游原样。拿 origin/alpha 当基准,M0 带来的上千个上游 D/M 全部被点名 —— 这道门在整合分支上恒红,
# 并行的 lane 只剩 `--no-verify` 一条路(`#754` 形态)。所以在这种分支上,问题换成「packages/ 相对**上游父**
# 有没有未登记的偏离」(基线 §2.3 第 4 步的树判据):M0 原样带来的上游改动不点名,M0 之后再改一个上游文件
# 照样点名。这一档**不带** `--diff-filter`:新增文件也必须被下面 ADR-043 的谓词认作 Code Puppy 自有,
# 否则就是「多出来的一行」(§2.3 第 4 步:多出任何一行 = 未登记的偏离)。
# 怎么认「上游合并」:origin/alpha 还没有的某个合并,它的某个非第一父的树里**一个 Code Puppy 自有包都没有**
# (自有包按定义只在 alpha 一侧,上面的自检就是拿这条验 carve-out 的)。lane 合进整合分支的合并、整合分支
# 吸收 alpha 的合并,另一个父都带着这些包,不会被认错。不用 UPSTREAM_MIRROR 判:它会陈旧 —— 2026-11-09 的
# origin/dev 仍停在 1.x 的 `055d95bb`,不含 `33f94fce96`。离 HEAD 最近的那个算数(`--topo-order` 先列子提交)。
# 合入 alpha 之后 M0 已在 origin/alpha 里,这里找不到候选,行为回到上面的 origin/alpha 基准,逐字不变。
detect_upstream_merge
if [ -n "$upstream_parent" ]; then
  echo "    · 本分支含受审上游合并 $(git rev-parse --short "$upstream_merge")(上游父 $(git rev-parse --short "$upstream_parent"))—— packages/ 以上游父为基准判,新增文件也算(基线 §2.3 第 4 步,\`#1664\`)"
fi

# committed delta (mirrors CI) ∪ working-tree edits (earlier local feedback)
# 同一条理由:diff 本身失败也是「测不到」,不是「没有改动」。宁可当场红。
# `--no-renames` 是**判据的一部分**,不是风格(`#1085`)。默认开着的改名检测会把一次改名压成
# 一条 `R`,而 `--name-only` 对 `R` 只印**目的路径** —— 于是「把上游文件改名成 codepuppy-foo.ts」
# 在下面的谓词里两个因子全中,被当成 Code Puppy 自有放行,而上游那条路径其实已经消失(fork-sync
# 照样冲突)。关掉改名检测后,同一次改名回到 `D`(旧路径)+ `A`(新路径):`D` 落进 DMR 被点名,
# 点的还正好是真正受害的那条路径。north-star-guard.test.ts 里有一条专钉这个形状。
if [ -n "$upstream_parent" ]; then
  if ! committed="$(git diff --no-renames --name-only "$upstream_parent" HEAD -- $UPSTREAM_PATHS ${UPSTREAM_EXCLUDES[@]+"${UPSTREAM_EXCLUDES[@]}"} "${CARVEOUT_PATHSPECS[@]}")"; then
    echo "    ✗ 算不出与上游父 ${upstream_parent} 的树差 —— 本次守卫作废(不是通过)。"; exit 1
  fi
elif ! committed="$(git diff --no-renames --diff-filter=DMR --name-only origin/alpha...HEAD -- $UPSTREAM_PATHS ${UPSTREAM_EXCLUDES[@]+"${UPSTREAM_EXCLUDES[@]}"} "${CARVEOUT_PATHSPECS[@]}")"; then
  echo "    ✗ 算不出与 origin/alpha 的提交差 —— 本次守卫作废(不是通过)。"; exit 1
fi
if ! worktree="$(git diff --no-renames --diff-filter=DMR --name-only HEAD -- $UPSTREAM_PATHS ${UPSTREAM_EXCLUDES[@]+"${UPSTREAM_EXCLUDES[@]}"} "${CARVEOUT_PATHSPECS[@]}")"; then
  echo "    ✗ 算不出工作树差 —— 本次守卫作废(不是通过)。"; exit 1
fi
changed="$(printf '%s\n%s\n' "$committed" "$worktree" | sed '/^$/d' | sort -u)"

# 分类:被点名的每一条路径,按上面那个两因子谓词判「上游」还是「Code Puppy 自有」。
flagged=""
exempt=""
while IFS= read -r path; do
  [ -n "$path" ] || continue
  if is_codepuppy_owned "$path"; then
    exempt="${exempt}${path}
"
  else
    flagged="${flagged}${path}
"
  fi
done <<CHANGED
$changed
CHANGED

# 豁免必须**说出来**。一次静默的放行与一次没跑的门在输出上长得一模一样,而这道门的整个价值
# 就在于「它今天绿」这句话有确定含义(`#913` 同一条纪律)。
if [ -n "$exempt" ]; then
  origin_ref="$UPSTREAM_MIRROR"
  [ -z "$upstream_parent" ] || origin_ref="上游父 $(git rev-parse --short "$upstream_parent")"
  echo "    · Code Puppy 自有(住在上游包里,但 ${origin_ref} 从来没有过这条路径)—— 不算上游改动:"
  printf '%s' "$exempt" | sed 's/^/      /'
fi
if [ -n "$flagged" ]; then
  if [ -n "$upstream_parent" ]; then
    echo "    ✗ packages/ 相对上游父 $(git rev-parse --short "$upstream_parent") 有未登记的偏离(改 / 删 / 新增;基线 §2.3 第 4 步):"
  else
    echo "    ✗ upstream files modified/deleted/renamed (fork-sync would conflict):"
  fi
  printf '%s' "$flagged" | sed 's/^/      /'
  echo "      → revert; extend via Code Puppy files (packages/ext, packages/ui-mac) or seams (ADR-002/005)."
  echo "      → 它其实是 Code Puppy 自有文件?命名成 codepuppy-*,或在文件里写一行 '${CODEPUPPY_OWNED_MARKER}'(ADR-043)。"
  exit 1
fi
# 绿也要说清「这一跑量的是什么」(`#913` 同一条纪律):辖区不再是读者背得出来的 8 个包,
# 而是「整棵 packages/ 减 carve-out」—— 不把 carve-out 打出来,「今天绿」就又变成隐含知识。
baseline="origin/alpha"
[ -z "$upstream_parent" ] || baseline="上游父 $(git rev-parse --short "$upstream_parent")"
echo "✓ zero upstream package edits (辖区 = packages/ 全树 − Code Puppy 自有包 [${CODEPUPPY_OWNED_PACKAGES}];baseline ${baseline};ADR-033 收编白名单 + ADR-043 Code Puppy 自有谓词除外)"
