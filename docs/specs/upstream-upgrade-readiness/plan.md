---
id: PLAN-upstream-upgrade-readiness
title: 让 Code Puppy 更容易跟上 OpenCode 升级 实施计划
summary: 上游升级就绪意图先做批(I-02、I-03、I-08、I-09)的分段计划;含 I-03 上游行为探针、I-08 测试默认隔离用户真实数据目录、I-09 检查登记表自动对账两段
supersedes: [PLAN-upstream-upgrade-readiness-i08, PLAN-upstream-upgrade-readiness-i09]
kind: plan
status: active
spec: ""
design: ""
owners: [alpha-code desktop maintainers]
last_reviewed: 2026-11-12
---

# PLAN-upstream-upgrade-readiness｜让 Code Puppy 更容易跟上 OpenCode 升级 实施计划

由实施会话在计划阶段写,编排器核对后由同一会话实施。每个交付段一节;旧段留作证据。决定只链接、不重述;实施中偏离本段,在同一个提交里改本段。

## I-03 上游行为探针

- 依据:无 spec、无 design。意图 [impharaon/alpha-work:INT-upstream-upgrade-readiness](https://github.com/impharaon/alpha-work/blob/main/docs/intents/INT-upstream-upgrade-readiness.md) I-03(U-02 批准,alpha-work `3fd5eee`);派发书 `par-i03-probes`(探针 (1)–(10)、放置、接线放最后一个小提交);调查 [`2026-11-12-1662-takeover-candidates.md`](../../architecture/2026-11-12-1662-takeover-candidates.md)。基线树 `engine/1662-opencode2` @ `df748c16e7`。下表 P1–P10 对应派发书 (1)–(10),P11 是按「注释写着依赖上游措辞/顺序」补的一条。
- 核对:`9bf4ed93d9` · 编排器 · 通过(实施轮:两片各一个提交;接线提交暂缓,另两条线合并后再要;托管规则先后若能用隔离根里的托管文件探到,加为 P12,否则说明原因)。

### 做法(本段的本地选择)

- **一个地方**:全部新探针在 `packages/ext/src/upstream-probes/`。理由:ext 的测试预载(`packages/ext/test/preload.ts`)已经把每个 ext 测试进程的 HOME / XDG_* / TMPDIR / OPENCODE_DB 指到临时目录,真引擎可以直接在进程里起,不用另开子进程;ext 依赖 `@opencode/core`;ext 测试 import ui-mac 模块有先例(`context-injection.test.ts`、`project-config.test.ts`)。P9 已有合格探针 `packages/ext/src/policy/permission-reply-premises.test.ts`,不另写、不搬家。
- **跑的是上游真代码**:引擎走 Code Puppy 生产的嵌入路径(`packages/ui-mac/engine/engine-embed.ts` 的 `startEngine` + `src/main/engine-server-options.ts` + `src/main/engine-authorization.ts`),请求经同一个进程内 dispatch 打适配层调用的同一批路由;只有 P2 的结构臂在进程里装真 `SessionModelRequest.layer`。计划阶段已在临时目录实测:ext 预载下引擎约 0.1 s 起来、Location 约 1 s 激活,`Global.Path` 落在隔离目录;`/api/plugin` 按 pre → 包插件 → post 列出;全局 < 显式 < 项目 < 内联的命令层序;远端 MCP 集成 id `mcp_f121e3d3f052243c` 与公式算出的一致。
- **失败时点名依赖方**:每条用例名以 `[<依赖它的 Code Puppy 文件>]` 开头,bun 的 `(fail)` 行就带着那个路径;文件抬头写清前提、依赖方与上游源码位置。
- **已知的坏**:每个文件带控制臂 —— 同一个判定函数喂一份改坏的真实样本(多一种请求、少一个收尾事件、重复的输出页……)必须判红。实施时再对上游源码逐条做一次临时改动(见证明表末列),确认探针红且失败行点名依赖方,随即 `git restore` 该文件;命令与输出写进提交说明。

### 改动

| 文件 | 改什么 |
| --- | --- |
| `packages/ext/src/upstream-probes/engine.cases.ts`(新) | 探针共用的真引擎宿主,不是测试入口。起生产嵌入引擎:临时 git 项目、全局配置目录、显式文件、内联文档按参数写。开跑前调 `packages/ui-mac/test-component/engine-sandbox.ts` 的 `assertEngineSandboxed`,根取 ext 预载的测试根;`Global.Path` 不在里面就抛。假模型复用 `packages/ui-mac/test-fixtures/engine-adapter-sampler/mock-model.ts`,前面挡一个本机代理:按关键字回 400。每台引擎再装一个记录插件(目录形式的包插件,`codepuppy.upstream-probe.recorder`),记下插件看到的 `context` / `compaction` / `generate` / `title`(带请求消息)与 `model.request` 调用。另有 `/api/event` SSE 收集器、`get` / `send`,以及带期限的 `until` 轮询。用 `.cases.ts`:不进 bun test 入口,不进 ext typecheck,也不被 ui-mac 写盘点登记簿当生产源码扫(`process-fence-write-sites.ts:110` 只排除 `.test.ts` / `.cases.ts` / `.d.ts`,起名 `.harness.ts` 会被扫成未登记写盘点)。 |
| `packages/ext/src/upstream-probes/turn.test.ts`(新) | 一台引擎、一个项目:P1 回合收尾事件,P6 读目录正文,P7 `data:` 附件,P8 shell 输出游标。 |
| `packages/ext/src/upstream-probes/config.test.ts`(新) | 一台引擎、多个项目目录:P3 配置层序与 policy 先到先得,P5 相对 `skills` 条目,P10 远端 MCP 集成身份,P11 MCP 条目整条替换。 |
| `packages/ext/src/upstream-probes/plugins.test.ts`(新) | P4 插件激活顺序(宿主的记录插件就是那个包插件),P2 请求种类与钩子(进程内结构臂 + 引擎流程臂,用记录插件的钩子序列)。 |
| `packages/ext/src/policy/permission-reply-premises.test.ts` | P9:只在 describe 标题里补上依赖方 `packages/ui-mac/src/engine-adapter/permission-replies.ts`。不加不删用例,登记册 `codepuppy-authority-registry.json:687-703` 与 gate-files 都按路径引用它。 |
| `packages/ui-mac/test-fixtures/engine-adapter-sampler/mock-model.ts` | 只改抬头「不进任何门」那句:ext 上游探针 import 它,改剧本会让探针变红。代码不动。 |
| `scripts/gate-files.tsv`(最后一个提交) | 加三行,见「接线」。 |
| `.github/workflows/sync-upstream.yml`(最后一个提交) | 加一步,见「接线」。 |

### 接线(最后一个提交;两份文件此刻另一条线在改,动手前按当时的内容重读,格式变了就跟新格式)

`.github/workflows/sync-upstream.yml`:插在 `Engine runtime smoke (S39 — boot/probe/kill/reboot)` 一步之后(它已 `bun install`)、`Build sync bundle artifact` 之前:

```yaml
      # INT-upstream-upgrade-readiness I-03:Code Puppy 依赖的上游行为探针,跑在合并后的树上。任一条红 ⇒ 本 job 红、
      # 不出推送包(同引擎冒烟);失败行开头的 [路径] 是依赖那条行为的 Code Puppy 文件。sync-upstream-alert 照常开告警。
      - name: Upstream behaviour probes (I-03)
        run: bash scripts/bun-test-floor.sh 1 packages/ext src/upstream-probes src/policy/permission-reply-premises.test.ts
```

下界写 1,只防「一条没跑也 exit 0」;精确条数只在 gate-files 一处登记。

`scripts/gate-files.tsv`:按当时格式加三行,第 4 列 `-`:

```
<N>	packages/ext	src/upstream-probes/turn.test.ts	-	I-03 上游行为探针:回合收尾事件、读目录正文、data: 附件、shell 输出游标(依赖方 engine-adapter events.ts / v1-shapes.ts、ext attachment-reader-hooks.ts)
<N>	packages/ext	src/upstream-probes/config.test.ts	-	I-03 上游行为探针:配置层序与 policy 先到先得、相对 skills 条目、远端 MCP 集成身份、MCP 条目整条替换(依赖方 engine-explicit-config.ts / codepuppy-config-injection.ts / mcp-default-deny.ts、engine-adapter routes.ts)
<N>	packages/ext	src/upstream-probes/plugins.test.ts	-	I-03 上游行为探针:插件激活顺序 pre → 包 → post、模型请求只经 context / compaction / generate / title 四个钩子(依赖方 ext plugin.ts / policy/index.ts、sidecar-ext-ready.ts)
```

本地闸不改 `codepuppy-check.sh`:探针在 ext 包里,第 [5/14] 步的 ext 整包测试本来就跑它们,第 [6/14] 步再按这三行逐文件判精确条数。

### 顺序

1. **提交 A(第一片)**:`engine.cases.ts`、`turn.test.ts`(P1 P6 P7 P8)、mock-model 抬头,同时填本段「核对」。相关检查:`cd packages/ext && bun test src/upstream-probes/turn.test.ts` 连跑 3 轮(有时序);P1 P6 P7 P8 各做一次上游临时改动,确认变红后 `git restore`。
2. **提交 B(第二片)**:`config.test.ts`(P3 P5 P10 P11)、`plugins.test.ts`(P2 P4)、premises 标题(P9)。相关检查:两个新文件各连跑 3 轮,外加 premises 文件;P2–P5、P9–P11 各做一次上游临时改动。四个文件按名字放进同一个 bun 进程跑(两种顺序),证明探针与 `policy-host.cases.ts` 同进程共存,并量出总耗时。
3. **提交 C(接线)**:上面的 yml 一步与 gate-files 三行。相关检查:三个文件各跑一次 `bash scripts/bun-test-floor.sh =<N> packages/ext src/upstream-probes/<f>.test.ts`,条数等于登记值;解析 workflow 的四个测试 `cd packages/ui-mac && bun test src/main/sync-upstream-merge-order.test.ts src/main/sync-upstream-owned-files.test.ts src/main/sync-upstream-takeover-isolation.test.ts src/main/sync-upstream-alert.test.ts` 仍绿;那条命令在某个上游文件临时改坏时退出非零。不跑 `assert-gate-files.sh` 全量(那等于全量闸,归 ship)。

### 风险

- **同进程共存**:ext 整包在一个 bun 进程里跑,`policy-host.cases.ts` 的 `isolate()` 会改 HOME / XDG,探针也在同一进程起真引擎。两者都落在预载的临时根下;宿主开跑前用 `assertEngineSandboxed` 证明这一点。顺序第 2 步跑一次 ext 整包作证。
- **时序**:shell 每 0.4 s 出一行,技能目录靠监听,SSE 帧异步到达。所有等待都是带期限的 `until`,不拿固定 sleep 当断言;每个文件本机连跑 3 轮(慢路径间歇命中,两轮全绿不算数)。
- **Linux 未实测**:sync 跑在 ubuntu,本机只有 darwin。监听实现与 shell 行为可能不同,探针只断言引擎的响应,不断言路径形状。第一次 sync 前没有 Linux 证据;若是 Linux 特有的假红,它会挡住当天的同步并开告警(看得见,不静默)。合并后建议编排器手动触发一次 `workflow_dispatch` 看结果。
- **Code Puppy 自己的改动也能弄红探针**:引擎走 Code Puppy 的嵌入代码,嵌入层坏了会在 `beforeAll` 起引擎时报错,和 `[依赖方]` 开头的断言失败分得开。
- **并行改同两份文件**:I-09 可能改 gate-files 的格式,另一条线在改 sync workflow。所以接线单独做最后一个提交,动手前重读;探针本身不依赖接线。
- **探针红会挡住每日同步,直到有人处理**:这是有意的,意图写的是「上游一变当天就红」,与引擎冒烟、接管审查同一种处理(不合并、不推送、开告警)。
- **P6 是过渡**:I-05 已同意把读目录卡片改为插件从结构化结果生成(U-03),届时 P6 换成探 `tool.execute.after` 拿到的结构化 `ListPage`。

### 证明

| AC | 测试/证据 | 缺少行为为什么会失败(上游临时改动) |
| --- | --- | --- |
| P1 回合以 `session.execution.succeeded\|failed\|interrupted` 收尾,引擎不发 `session.status` / `session.idle` | `turn.test.ts` `[packages/ui-mac/src/engine-adapter/events.ts] …`:三个回合 —— 正常回复、代理回 400(不重试的请求错误)、慢回复途中 `POST /api/session/:id/interrupt`。逐会话收原始 `/api/event`:收尾帧类型与场景一一对应,整条流里没有 status / idle 帧。控制臂:同一判定在录到的流里插一帧 `session.idle`、或删掉收尾帧,都判红。 | 把 `schema/src/session-event.ts:248` 的类型名改掉,或让收尾时多发一帧 idle ⇒ 红。不修的后果:适配层判不出回合结束(界面一直忙),或合成重复的 idle。 |
| P2 看得到模型请求的钩子只有 `context` / `compaction` / `generate` / `title`,多一种请求必须红 | `plugins.test.ts` `[packages/ext/src/plugin.ts] …`。结构臂:装真 `SessionModelRequest.layer`(`core/src/session/model-request.ts`,依赖换成记录用替身),服务的入口恰为 primary / compaction / generate / title。流程臂:探针插件挂这四个钩子与 `model.request`,经公开路由触发回合(context)、起标题(title)与压缩(compaction);实施时若 generate 有公开路由也触发,没有就只留结构臂,写进偏离记录。每次 `model.request` 之前必须有这四个钩子之一。控制臂:多一个入口的服务,以及前面没有钩子的一次请求,都判红。 | 在 `model-request.ts` 的 `Service.of` 里加第五个入口 ⇒ 结构臂红。不修的后果:第五种请求不经 ext,带着原样的图、暂存附件 JSON、未转写的提示词照发。 |
| P3 配置文档层序;设置后到的胜出,policy 先到的胜出 | `config.test.ts` `[packages/ui-mac/src/main/engine-explicit-config.ts] …`。全局 / 显式 / 项目 / 内联各写命令 a–d,`description` = 层名 ⇒ `/api/command` 读到 a=global、b=explicit、c=project、d=content(计划阶段已实测)。policy 两个方向:provider p1 显式 deny、项目 allow ⇒ 不可用;p2 显式 allow、项目 deny ⇒ 可用,以此区分「先到先得」与「deny 优先」。控制臂:颠倒的层序喂同一判定,判红。 | 交换 `core/src/config.ts` 返回数组里 `explicit` 与 `direct`(项目根的 `opencode.json` 在 `direct` 里),或把 `content` 挪到 `direct` 前面 ⇒ 红;policy 把 `managed-policy.ts` 的 `findLast` 改成 `find` ⇒ 红。不修的后果:出厂命令盖过项目同名命令,项目 allow 盖过 provider 白名单。 |
| P4 插件激活顺序 pre → 包 → post;config agent / command / skill / provider / policy 与 browser 在 post | `plugins.test.ts` `[packages/ext/src/policy/index.ts] …`。内联文档的 `plugins` 装一个目录形式的探针包插件,`/api/plugin` 里:pre 的样本(`opencode.tool.read`、`opencode.tool.shell`、`opencode.agent`、`opencode.command`、`opencode.skill`)都在它之前,上面列的 post 都在它之后(计划阶段已实测)。控制臂:把 `opencode.config.policy` 挪到包插件前面,判红。 | 把 `core/src/plugin/internal.ts` 的 `ConfigPolicyPlugin.Plugin` 挪进 `pre` ⇒ 红。不修的后果:`seal()`、尾部规则与 `holdAsk` 的前提失效。依赖方还有 `packages/ui-mac/src/main/sidecar-ext-ready.ts`。 |
| P5 相对 `skills` 条目按 Location 目录解析,且受监听 | `config.test.ts` `[packages/ui-mac/src/main/codepuppy-config-injection.ts] …`。显式文件写 `skills: ["./.codepuppy/skills"]`:项目 A 有 `.codepuppy/skills/probe-a/SKILL.md`,`/api/skill` 列出它;项目 B 没有该目录,不列。A 首次列出后再写 `probe-a2`,期限内出现,不重启引擎。写入前先断言 `probe-a2` 不在。 | 把 `core/src/config/plugin/skill.ts` 里的 `path.join(location.directory, expanded)` 改成按进程目录解析 ⇒ 红。不修的后果:项目导入的技能不加载,或串到别的项目。 |
| P6 读目录:适配层解析的模型正文形状 | `turn.test.ts` `[packages/ui-mac/src/engine-adapter/v1-shapes.ts] …`。剧本「list the folder」读 `sub`(one.txt、two.txt、inner/)⇒ `message.list` ⇒ 适配层 `toV1Messages` ⇒ read 工具 part 的 `metadata.display.type === "directory"`,entries 与盘上一致。控制臂:同一份真实输出把首行措辞改一个词,`toV1Messages` 不再铸目录卡。 | 改 `core/src/tool/plugin/read.ts` `toModelContent` 的首行措辞 ⇒ 红。不修的后果:目录网格卡静默退回读文件卡。 |
| P7 `data:` 附件按字节嗅探存成 `text/plain`,渲染成 `Attached file: <名>` | `turn.test.ts` `[packages/ext/src/attachment-reader-hooks.ts] …`。prompt 带 ext `stagedAttachmentPart(meta)`:存下的文件 part mime 为 `text/plain`、名字不变,适配层 `toV1Messages` 还原出同一条 meta;记录插件在 `context` 钩子里看到的请求消息里,有一个文本部件经 ext `stagedAttachmentOfText` 解回同一条 meta(ext 就在这个钩子里认它)。控制臂:换个文件名,或改坏 JSON,两个识别器都不认。 | 把 `core/src/session/runner/to-llm-message.ts:42` 的 `Attached file:` 改掉 ⇒ 红。不修的后果:暂存附件 JSON 原样发给模型,附件卡丢失。依赖方还有 `v1-shapes.ts`、`staged-attachment-part.ts`。 |
| P8 `GET /api/shell/:id/output?cursor=` 的游标语义 | `turn.test.ts` `[packages/ui-mac/src/engine-adapter/events.ts] …`。剧本「slow shell」:从进度帧取 `shellID`,每 150 ms 用适配层同一个客户端调用 `api.shell.output` 读到工具结束。游标单调不减;各页 output 拼起来恰为 `line1\nline2\nline3\n`(不缺不重);工具结束前至少到过一页;用最终游标再读,得到空输出。控制臂:重复一页、游标回退,都判红。 | 让 `core/src/shell.ts` 的 output 无视游标从头返回 ⇒ 红(重复)。不修的后果:运行中 shell 卡片的输出重复或缺段。 |
| P9 `Permission.reply` 的事件顺序 `[target, cascade]` | 现有 `packages/ext/src/policy/permission-reply-premises.test.ts`:真 Permission 服务,旧假设(级联在前)判红。本段只给标题补依赖方 `permission-replies.ts`。 | 已由该文件的 (ii) 顺序用例证明。`core/src/permission.ts` 是接管文件(ADR-038):上游改它会先被 sync 的接管审查拦下,本探针兜住我方移植时把顺序改掉。 |
| P10 远端 MCP 的集成身份 `mcp_<sha1(name\0url)[0:16]>` | `config.test.ts` `[packages/ui-mac/src/engine-adapter/routes.ts] …`。全局配置两台远端 MCP,同一个 url、不同名字 ⇒ `/api/integration` 里 `metadata.source === "mcp"` 的条目每台一个:名字 = MCP 名,有 `oauth` 方法,id 等于公式值(两台 id 不同)。计划阶段已实测一台。控制臂:换 url 算出的 id 判不等。 | 改 `core/src/mcp/index.ts` 的取段长度 ⇒ 红。不修的后果:适配层按来源 + 名字找不到集成(去授权 404),或升级后已存的 MCP 登录因 id 变了而作废。适配层本身不算 id(design K2),公式只出现在探针里。 |
| P11 高层配置按名字整条替换低层的 MCP 条目 | `config.test.ts` `[packages/ui-mac/src/main/mcp-default-deny.ts] …`。全局写 `x = {type: remote, url: A, oauth: false}`,内联写 `x = {type: remote, url: B}` ⇒ 有 `mcp_<sha1(x\0B)>` 集成(只在低层的 `oauth: false` 没有留下来);内联写 `NEUTRALIZED_MCP_SERVER`(从 `mcp-default-deny.ts` import)⇒ x 为 disabled。控制臂:深合并时应有的结果喂同一判定,判红。 | 把 `core/src/config/plugin/mcp.ts` 的整条 `set` 改成深合并 ⇒ 红。不修的后果:默认拒绝的中和条目被合并进原定义,关不掉 server。 |
| W1 每日同步跑探针 | 接线 yml 一步。证据:四个解析 workflow 的 ui-mac 测试仍绿;本机跑那条命令,全绿时 exit 0,临时改坏一个上游文件时 exit 非零。 | 这一步不在,同步就不跑探针,上游行为变了要等换代才发现。 |
| W2 本地闸跑探针 | gate-files 三行。证据:`bun-test-floor.sh =<N>` 逐文件实测等于登记值。 | 某个探针文件被删或被清空,第 [6/14] 步按精确条数判红。 |

不加的:P12 托管 deny 与项目 agent 规则的先后(ext `policy/managed.ts`,调查 E1)。编排器要求能用隔离根里的托管文件探到才加,这里探不到:`start()` 的 `config` 选项只有 directory / project / claude / file / content(`packages/server/src/options.ts`),没有 `system`;引擎只读平台系统目录(`core/src/config/discovery.ts:28-32`,darwin `/Library/Application Support/opencode`、linux `/etc/opencode`),在隔离根之外,也不许写。走进程内要另搭一套带真 `Config.layer({ system })` 与 agent 插件宿主的 core 层图,等于再抄一份 `policy-host.cases.ts` 的层图;今天零租户有托管文件。

### 偏离记录

- 2026-11-12 · 第二片:P3 证明列的上游改动写错了位置 —— 项目根 `opencode.json` 在 `config.ts` 的 `direct` 里,不在 `projectSupplementary`(那是项目的 `.opencode/` 目录);照原计划交换 `projectSupplementary` 与 `content` 时探针仍绿,改为交换 `explicit` / `direct` 与把 `content` 挪到 `direct` 前,两处都红。P12 按编排器条件评估后不加,理由见证明表下。共存检查按编排器「只按名字跑探针文件」改为四个文件同进程跑,不跑 ext 整包。· 第二片提交
- 2026-11-12 · P7 的观测点从「代理录到的线上请求」改为「`context` 钩子里的请求消息」:实测 openai-compatible 把同一条用户消息的文本部件拼成一个字符串发出,线上看不到独立的 `Attached file:` 部件,而 ext 认附件正是在 `context` 钩子里按部件认的。为此宿主每台引擎装一个记录插件,P2、P4 也用它(原计划在 `plugins.test.ts` 自带一个探针插件)。P1 的失败回合用 400,不用 500:500 可能被引擎重试,拖慢回合。请求经进程内 dispatch 直接打路由,不另建客户端。· 第一片提交

## I-08 测试默认隔离用户真实数据目录(原 PLAN-upstream-upgrade-readiness-i08)

由实施会话在计划阶段写,编排器核对后由同一会话实施。决定只链接、不重述;实施中偏离本段,在同一个提交里改本段。

### I-08

- 依据:无 spec、无 design。owner 批准的意向条目 I-08([alpha-work `docs/intents/INT-upstream-upgrade-readiness.md` @ 4c1b2c6](https://github.com/impharaon/alpha-work/blob/4c1b2c6/docs/intents/INT-upstream-upgrade-readiness.md),U-02,2026-11-12),本段只做其中「测试默认隔离」一半;编排器派发书 `par-i08-isolation`(#1662 跟进)。代码基线 `engine/1662-opencode2` @ `df748c16e7`。下文 AC 编号取自派发书的 Goal / Facts,不是新增范围:
  - AC1 在 `packages/ext`、`packages/ui-mac` 里跑任何 `bun test`,以及 `packages/{core,schema,plugin,ai}` 里的 `codepuppy-*` 测试,在任何模块求值之前,HOME、XDG_*、OPENCODE_DB、TMPDIR 都已指进一个新建的临时根。
  - AC2 每个包有一条守卫测试:解析出的引擎 data / config / state / log 路径一旦落在真实 HOME 下就红;已知坏的那一臂只比较路径,不读真实目录。
  - AC3 host 起的子测试进程拿到的是隔离后的环境,不是开发者 shell 的 `process.env`。
  - AC4 `packages/core/test` 里的上游测试行为不变(10 个具名上游测试文件改前 / 改后逐条对比)。
  - AC5 删掉被取代的逐文件隔离代码。
- 核对:`ed01ebc87e` · 编排器 · 通过第 1–3 步(共享预载放 `scripts/test-isolation/`、子进程看根标记、每包一条守卫、删逐文件函数);第 4 步(core)等 owner 对接管 `packages/core/bunfig.toml` 的裁决,期间不做乙。第 4 步:owner 2026-11-12 经编排器转达「工具服务提示选 A，核心包测试配置同意接管」⇒ 走甲,登记进守卫例外表、ADR-047 接管表与登记册。

#### 现状(决定所依据的事实)

- ext 已经这样做:[`packages/ext/bunfig.toml`](../../../packages/ext/bunfig.toml) 预载 `test/preload.ts`,键表与子进程环境在 `test/isolated-env.ts`,守卫是 [`src/test-preload.test.ts`](../../../packages/ext/src/test-preload.test.ts)(含「不装预载 ⇒ 落在真 HOME」的已知坏臂,子进程里只算路径)。
- ui-mac 是逐文件函数 `test-component/isolated-engine-home.ts`(本段删除),7 处调用 + 1 个判据文件。
- core 的 3 个 `codepuppy-*` 测试各自在文件顶上手写一段「建临时根、改 HOME / XDG_*、`OPENCODE_DB=:memory:`,再 `await import`」:`codepuppy-mcp-runtime.test.ts:32-37`、`codepuppy-browser-tool-names.test.ts:15-27`、`codepuppy-mcp-tool-generation.test.ts:18-23`。其余 5 个、schema 的 2 个、ai 的 1 个没有隔离。plugin 今天没有 `codepuppy-*` 测试(`git ls-files packages/plugin | grep codepuppy-` 为空)。
- ai 的 `codepuppy-auth-fail-closed.test.ts` 建全部 provider 时,Vertex 的 ADC 查找会读 `~/.config/gcloud/application_default_credentials.json`(`packages/ai/src/providers/google-vertex-shared.ts:18-30` 与 google-auth-library 默认路径)——不隔离时结果随机器上有没有 gcloud 凭据而变。
- 本机实测(bun 1.4.4,临时目录):预载里改 `os.homedir` 只影响默认导出与 `require("os")`;`import { homedir }` 与 `import * as os` 仍返回启动时的真 HOME。子进程的 `os.homedir()` 跟启动时的 HOME 环境变量。`os.tmpdir()` 跟运行时 TMPDIR。预载里注册的 `afterAll` 在整次运行结束时跑一次(两个文件都看得到临时根,之后被删掉)。
- 上游 core 自己的入口 `bun run test`([`packages/core/script/test.ts`](../../../packages/core/script/test.ts))已经起一个 HOME / XDG / TMPDIR 全隔离、带 `OPENCODE_TEST_HOME` 的子 `bun test`;直接 `bun test`(闸门 `scripts/assert-gate-files.sh` 逐文件就是这样跑)绕过它。上游 [`test/preload.test.ts`](../../../packages/core/test/preload.test.ts) 的「isolates global home and XDG roots」先断言 `OPENCODE_TEST_HOME` 存在:直接 `bun test` 下它在基线上就是红的,只有走上游入口才绿(第 4 步实测订正,见偏离记录)。
- core 的 [`bunfig.toml`](../../../packages/core/bunfig.toml) 是上游文件(在 `origin/dev` 与 `upstream/dev` 里都有);schema / ai / plugin 在两个镜像里都没有 `bunfig.toml`。

#### 本段要定的四件事

1. **每个包用 bunfig 预载,不用逐文件函数。** `bun test` 把一个包的很多文件跑在同一进程里,上游 `util/src/global-roots.ts` 在模块求值时就把路径算死;只有在任何测试文件求值之前生效的预载,才对混跑也成立。ext 的预载升格为唯一一份共享实现,六个包的 bunfig 都指向它。
   - 位置:[`scripts/test-isolation/`](../../../scripts)(`preload.ts` 有副作用,`env.ts` 只放键表与给测试用的函数)。`scripts/` 是 Code Puppy 自有目录(上游镜像里没有)、本来就放闸门工具,而且不在 ui-mac 写盘登记簿扫描的 sidecar 生产源码里。不留在 `packages/ext/test/`:它将服务六个包,而 ext 的键名与前缀(`CODEPUPPY_EXT_TEST_*`、`codepuppy-ext-test-`)本来就要改成通用的。
   - 布局沿用 ext 现有的(HOME=`<根>/home`,四个 XDG_*_HOME 在 home 下,`XDG_RUNTIME_DIR` / `XDG_DATA_DIRS` / `XDG_CONFIG_DIRS` / TMPDIR / OPENCODE_DB 在根下,`os.homedir` 默认导出钉到 home),另加:删掉开发者 shell 里的 `OPENCODE_CONFIG_DIR` 与 `OPENCODE_CONFIG`(两者都是引擎配置路径的输入,留着就可能指回真目录);临时根在原 `os.tmpdir()` 下、名字短(macOS 套接字路径 104 字节上限);创建它的进程用预载级 `afterAll` 在整次运行结束时删掉它(替代 ui-mac 逐文件函数原有的清理)。不设 `OPENCODE_TEST_HOME`:设了会让上游 `preload.test.ts` 在直接 `bun test` 下从「红」变成按布局与凭据环境变量断言,改变上游测试的行为。
   - 预载在第一次求值时记下真 HOME 与原 XDG_*(只给守卫的已知坏臂用),已经记过就不覆盖(子进程继承父进程记下的值)。
2. **子进程:隔离由最外层进程决定一次,子进程沿用。** 预载发现自己的根标记(`CODEPUPPY_TEST_ROOT`)已在环境里 ⇒ 这个进程是被一个已隔离的进程起的,环境原样保留(包括起它的测试有意显式写的 HOME / XDG 值,ui-mac 预载「显式值恒胜」的约定)。上游 core 的 `bun run test` 子进程(环境里有 `OPENCODE_TEST_HOME`)同样视为已隔离、原样保留,并把根标记设成 `OPENCODE_TEST_HOME`——否则共享预载会盖掉上游入口的 HOME,上游 `preload.test.ts` 在那条路上转红。ui-mac 的 host 本来就以 `env: process.env` 起子 `bun test`(57 个文件),预载之后那就是隔离后的环境,不用改。ext 两个只传「PATH + 隔离键」的子进程用例继续用 `isolatedEnv()`(搬进 `env.ts`,键表加上根标记)。
3. **守卫:每个包一条 `bun test` 能跑到的守卫文件**,断言同一组事:HOME、环境里每个 XDG_* 键、TMPDIR 在根内;OPENCODE_DB 在根内或是 `:memory:`(core 上游预载排在共享预载之后,仍把它改成 `:memory:`);上游 `global-roots` 的 data / cache / config / state 与(能导入时)`Global.Path` 全部路径(含 log)在根内;已知坏臂 = 在不装预载的子进程里用记下的真 HOME / XDG_* 求值 `global-roots`(只算路径、不建目录,沿用 ext 的 `rootsInChild` 写法),断言它们等于真 HOME 推出来的路径、不在根内。各包额外断言:ui-mac 把生产的 `createSidecarEnv()` → `engineDataDirectory` / `engineDatabasePath` / `engineGlobalConfigDirectory` 与日志目录的推导放进根内,并有子进程臂(带 `--preload` 起子进程:继承环境 ⇒ 沿用同一个根;去掉根标记 ⇒ 新建另一个根,证明这一臂测得出「没沿用」)。`rootsInChild` 与「记下的真环境」的读取放进 `env.ts` 共用,守卫文件本身只写断言。
4. **删掉的逐文件隔离代码**:ui-mac 的 `test-component/isolated-engine-home.ts` 与 7 处 import + 调用,以及它的判据 `src/main/isolated-engine-home.test.ts`(由新守卫取代);core 三个文件顶上的环境改写块(`ROOT` 本身留下——它们还拿它当工作目录;后面的 `await import` 不改写,头注释改成指向预载);ext 的 `test/preload.ts` 与 `test/isolated-env.ts`(移到共享位置)。

#### 需要编排器裁决的一处:core 的 bunfig 是新接管

core 的预载只能写在上游的 `packages/core/bunfig.toml` 里(bun 只读当前目录的 bunfig;上游 `test/preload.ts` 同样是上游文件)。这一行改动会让 north-star 守卫点名它,需要在 [`scripts/north-star-guard.sh`](../../../scripts/north-star-guard.sh) 的 `UPSTREAM_EXCLUDES` 加一条、在 [`codepuppy-authority-registry.json`](../../architecture/codepuppy-authority-registry.json) 加一条登记(机制文件 `scripts/test-isolation/preload.ts`,判据 core 的守卫)。2026-11-12 的先例是:多接管上游文件要经 owner 同意(同一守卫文件里 `packages/core/src/session/diff.ts` 一条的注释引了原话)。I-08 的批准原文是「把隔离做成所有包的默认」,是否已覆盖这一条测试配置的接管,本会话不替 owner 判。

- **甲(推荐)**:接管 `packages/core/bunfig.toml` 一行(预载列表前插共享预载),登记如上。混跑也成立;上游 core 测试在直接 `bun test` 下得到的,正是上游自己 `bun run test` 给的那种隔离环境。代价:多一条测试配置接管,每日同步时这一行若被上游改动会冲突(文件 3 行)。
- **乙(未获批时)**:不碰 core 的 bunfig;core 的每个 `codepuppy-*` 测试把 `scripts/test-isolation/preload.ts` 作为第一条静态 import(预载本身幂等:同进程第二次求值什么都不做),core 守卫另加一条扫描:`packages/core/test` 下每个 `codepuppy-*.test.ts` 的第一条 import 就是它。对闸门(逐文件跑)和只跑 `codepuppy-*` 的场景成立;整包混跑时排在上游文件之后的 Code Puppy 文件拿到的是已按真 HOME 算好的路径,守卫在那种跑法下会红(如实报告「这次没隔离」)。这条路仍是逐文件纪律,只是由扫描强制。
- schema / ai / plugin 新建 `bunfig.toml` 不算接管(上游镜像里没有;文件里写 `north-star:codepuppy-owned` 自报家门,ADR-043 的两个因子都满足)。

#### 改动

| 文件 | 改什么 |
| --- | --- |
| `scripts/test-isolation/preload.ts`(由 `packages/ext/test/preload.ts` 移来) | 唯一一份测试隔离预载:新建根或沿用已隔离的父进程环境;改写 / 删除上面列的键;钉 `os.homedir` 默认导出;记下真 HOME / XDG_*(已记过不覆盖);创建者在整次运行结束时删根;键不在根内就抛错。 |
| `scripts/test-isolation/env.ts`(由 `packages/ext/test/isolated-env.ts` 移来) | 键表、根标记与真环境记录的键名(通用名)、`isolatedEnv()`、守卫共用的 `rootsInChild()` 与真环境读取。 |
| `scripts/test-isolation/guard.ts`(新,见偏离记录) | 守卫共用的两组断言:本进程的键与引擎路径在根内;子进程隔离 + 已知坏臂。 |
| `packages/ext/bunfig.toml` | 预载改指向共享文件。 |
| `packages/ext/src/test-preload.test.ts`、`plugin-process-singleton.test.ts`、`plugin-reload-wiring.test.ts` | import 改到 `scripts/test-isolation/env.ts`;守卫按第 3 条的断言集对齐(ext 原有两条用例保留)。 |
| `packages/ui-mac/bunfig.toml` | 预载列表前插共享预载(排在 `./scripts/test-preload.ts` 之前)。 |
| `packages/ui-mac/src/main/test-isolation.test.ts`(新) | ui-mac 守卫(第 3 条,含生产引擎路径推导与子进程沿用臂)。 |
| `packages/ui-mac/test-component/test-isolation-child.cases.ts`(新,见偏离记录) | 守卫子进程臂起的子 `bun test`:打印子进程预载之后的根、HOME、XDG_DATA_HOME、OPENCODE_DB 与 `os.homedir()`。 |
| `packages/ui-mac/src/main/isolated-engine-home.test.ts`、`test-component/isolated-engine-home.ts` | 删除。 |
| `packages/ui-mac/src/main/{server,sidecar-stop,process-fence-wiring,codepuppy-sidecar-wiring}.test.ts`、`test-component/{official-connectors-recovery,req053-spawn-rotation,req053-spawn-throat-latch}.cases.ts` | 删掉 `isolateEngineHome` 的 import 与调用。 |
| `packages/{schema,ai,plugin}/bunfig.toml`(新) | `[test] preload` 指向共享预载;带 `north-star:codepuppy-owned`。 |
| `packages/{schema,ai,plugin}/test/codepuppy-test-isolation.test.ts`(新) | 三个包各一条守卫(第 3 条通用断言集)。 |
| `packages/core/bunfig.toml`(上游,仅甲) | 预载列表前插共享预载。 |
| `scripts/north-star-guard.sh`(仅甲) | `UPSTREAM_EXCLUDES` 加 `packages/core/bunfig.toml` 一条,注释写明它握的决定与判据。 |
| `docs/architecture/codepuppy-authority-registry.json`(仅甲) | 加一条:决定 =「Code Puppy 的测试不碰用户真实数据目录」,接管 `packages/core/bunfig.toml`,机制 `scripts/test-isolation/preload.ts`,判据 core 守卫的用例名。 |
| `packages/core/test/codepuppy-test-isolation.test.ts`(新) | core 守卫(第 3 条,含 `Global.Path` 全部路径;乙另加 import 扫描)。 |
| `packages/core/test/codepuppy-{mcp-runtime,browser-tool-names,mcp-tool-generation}.test.ts` | 删掉环境改写块,头注释改指预载(乙:另在 8 个 `codepuppy-*` 文件首行加共享预载 import)。 |

#### 顺序

开工先在基线上跑一遍「改前」:下面各组具名测试的逐条 `(pass)/(fail)/(skip)` 行存进临时目录,改后同一命令再跑一次 `diff`。

1. **共享预载 + ext**:移文件、改通用名、加沿用分支 / 配置键删除 / 结束清理;ext bunfig 与三个 import 方改指。跑:ext 的 `src/test-preload.test.ts`、`src/plugin-process-singleton.test.ts`、`src/plugin-reload-wiring.test.ts`;`bun run --cwd packages/ext typecheck`。
2. **ui-mac**:bunfig 前插;新守卫;删逐文件函数、其判据与 7 处调用。跑:新守卫;原 7 个调用方里的 4 个 `.test.ts` 与 3 个 cases 的 host(`official-connectors-recovery.test.ts`、`req053-spawn-rotation.test.ts`、`req053-spawn-throat-latch.test.ts`),逐个跑一次、合在一个进程里再跑一次(它们以前各有独立根,现在同进程共用一个);`gate-environment.test.ts`;HOME / TMPDIR 敏感样本的改前 / 改后对比——文件里读 `homedir()` 或 `process.env.HOME` 的 20 个 `src/main/*.test.ts`(`git grep -l "process.env.HOME\|homedir()" -- 'src/**/*.test.ts'` 共 21 个,去掉将删除的 `isolated-engine-home.test.ts`)、文件里出现 commit 却没有设置 git 身份的 `ext-install-planner.test.ts`、`artifact-quota.test.ts`,以及碰钥匙串 / 机密文件的 `byok-key-migration.test.ts`、`codepuppy-secret-files.test.ts`;`bun run --cwd packages/ui-mac typecheck`。
3. **schema / ai / plugin**:新 bunfig + 守卫。跑:三条守卫;各包已有的 `codepuppy-*` 测试;上游改前 / 改后对比——schema 全部 18 个上游测试文件,plugin 全部 4 个(`gui-host`、`gui-scope`、`gui-vite`、`host`),ai 10 个(`auth`、`keyless-auth`、`promise`、`endpoint`、`http-timeout`、`provider-package`、`provider/google-vertex`、`provider/google-vertex-interactions`、`provider/bedrock-converse`、`provider/azure`)。
4. **core**(按编排器裁决走甲或乙):bunfig(甲)或首行 import(乙);守卫;删三处环境改写块;甲另改守卫例外表与登记册。跑:core 守卫与全部 8 个 `codepuppy-*` 测试;AC4 的 10 个上游测试文件改前 / 改后对比:`preload`、`database`、`file-access-path`、`location-layer`、`logging`、`npm-config`、`skill-discovery`、`tool-read`、`reference`、`credential`(`.test.ts`);上游入口 `bun run --cwd packages/core test test/preload.test.ts test/codepuppy-test-isolation.test.ts`(沿用 `OPENCODE_TEST_HOME` 那一支);甲另跑 `bash scripts/north-star-guard.sh` 与 `packages/ext/src/policy/authority-registry.test.ts`。

每一步一个提交。所有命令 PATH 以 `~/.bun-versions/1.4.4/bin` 打头;起引擎的测试都在预载之下,不碰 `~/.local/share/opencode`。

#### 风险

- **ui-mac 3000 多条测试的环境整体变了**:HOME 换成空目录后,依赖 `~/.gitconfig`(提交身份、签名)、bun 安装缓存(`~/.bun/install/cache`)、登录钥匙串搜索表的测试可能改变结果;TMPDIR 变长可能让套接字路径超限。第 2 步的样本按这几类挑,改前 / 改后逐条对比;本段不跑 ui-mac 全量(派发书只允许具名测试),全量由合并前那一次闸门的 ui-mac 步覆盖。若那一步出现样本外的新红,判据是:红在 HOME / TMPDIR 敏感处 ⇒ 本段的缺陷,回本段修。
- **同进程共用一个根**:ui-mac 那 4 个文件以前各自一个新根,现在同一次运行共用;第 2 步把它们合进一个进程跑,先发现跨文件残留。
- **进程内 `import { homedir }` 仍是真 HOME**:bun 在进程启动时定死,预载改不动(实测)。引擎路径不受影响——上游 `global-roots` / `Global` 用默认导出,ui-mac 的引擎路径推导先看 XDG_* 与 OPENCODE_DB——守卫断言的正是这些推导;子进程则完全跟着隔离后的 HOME。不在引擎路径上的进程内具名 `homedir()` 调用不在本段 AC 内,记为观察。
- **上游测试结果漂移**:TMPDIR 从 `/var/folders/...` 变成 realpath 后的路径,可能改变上游测试里的路径比较。AC4 的对比覆盖它;有任何一条结果变化就停下,按派发书走 `BLOCKED`,不改上游测试。
- **甲 / 乙未定**:第 1–3 步与 core 无关,先做;第 4 步等裁决。

#### 证明

| AC | 测试/证据 | 缺少行为为什么会失败 |
| --- | --- | --- |
| AC1 | 六条守卫(`packages/ext/src/test-preload.test.ts`、`packages/ui-mac/src/main/test-isolation.test.ts`、`packages/{core,schema,ai,plugin}/test/codepuppy-test-isolation.test.ts`)的「键与引擎路径全在新建根内」用例 | 删掉某个包 bunfig 里的共享预载那一项 ⇒ 根标记缺失、HOME 不在根内 ⇒ 该包守卫红。每个包实施时各做一次这个变异并记录结果。 |
| AC2 | 同上六条守卫的路径断言 + 已知坏臂 | 已知坏臂在子进程里用记下的真 HOME / XDG_* 求值,得出真 HOME 下的路径且不在根内;若守卫的「在根内」判据退化(比如恒真),这一臂与正向断言互相矛盾而红。只比较字符串,不建不读真实目录。 |
| AC3 | ui-mac 守卫的子进程臂;ext 守卫的 `isolatedEnv()` 子进程臂;ui-mac 的 3 个 cases host 照常通过 | 去掉预载的沿用分支 ⇒ 子进程新建另一个根 ⇒「沿用同一个根」断言红;去掉根标记的对照臂证明这条断言测得出差别。子进程用真环境 ⇒ 落到真 HOME(已知坏臂)。 |
| AC4 | 10 个具名 core 上游测试文件改前 / 改后逐条 pass/fail/skip 的 `diff` 为空;上游入口 `bun run test` 下 `preload.test.ts` 照常通过 | 预载若盖掉上游入口的 HOME、或改变了路径相关行为,`diff` 非空或 `preload.test.ts` 红。 |
| AC5 | `git grep -n "isolateEngineHome\|isolated-engine-home\|test/isolated-env\|test/preload"` 在 `packages/` 下为零(bunfig 指向共享文件的除外);core 三个文件里不再有 `process.env[key] =` 改写块 | 命令输出即证据;残留会被点名。 |

#### 偏离记录

- 2026-11-12 · 第 1 步 · 新增 `scripts/test-isolation/guard.ts`:六条守卫共用的两组断言(本进程、子进程 + 已知坏臂)放在这里,守卫文件只传各包自己的引擎路径;原计划只说「`rootsInChild` 与真环境读取放进 `env.ts`」,断言本身若写在每个守卫里就是六份副本。· `54b620bb22`
- 2026-11-12 · 第 1 步 · 「上游 core 入口(`OPENCODE_TEST_HOME`)视为已隔离」那一支挪到第 4 步再写:第 1–3 步接上预载的五个包里没有任何东西以 `OPENCODE_TEST_HOME` 起子 `bun test`,先写就是到不了的分支。· `54b620bb22`
- 2026-11-12 · 第 1 步 · ext 的 `typecheck` 脚本调用的 `tsgo` 在这棵树里没有装(另一条 lane 正在加这个依赖),改用仓根 `node_modules/.bin/tsc`(TypeScript 7.1.0-beta,同一个原生编译器)`--noEmit -p packages/ext`;没碰 `bun.lock`。· `54b620bb22`
- 2026-11-12 · 第 2 步 · 子进程臂改用子 `bun test`(新 fixture `test-component/test-isolation-child.cases.ts`),不用计划里写的 `bun --preload … -e`:预载要在测试运行器里注册整次运行结束时的清理(`afterAll`),在 `bun -e` 下实测直接报「Cannot use afterAll() outside of the test runner」。子 `bun test` 也正是 57 个 host 起子进程的真实形状。· `22fb9ba389`
- 2026-11-12 · 第 4 步 · 订正「现状」一条:上游 `preload.test.ts` 的隔离用例先 `expect(OPENCODE_TEST_HOME).toBeDefined()`,直接 `bun test` 下基线就红(不是「不断言」)。接上共享预载后仍是同一条红,结果不变;走上游入口两次都绿。· 本提交
- 2026-11-12 · 第 4 步 · 上游入口那一支记真 HOME 时不用 `os.userInfo()`:bun 的 `os.userInfo().homedir` 跟着 HOME 环境变量走(实测返回入口的临时 home,已知坏臂因此红过一次);改为在不带 HOME 的子进程里问,bun 这时回落到账户记录(实测 `/Users/tide`)。· 本提交
- 2026-11-12 · 第 4 步 · 共用断言(`guard.ts`)放宽到上游入口的布局也成立:去掉根目录名前缀 `cp-test-` 的断言;OPENCODE_DB 在根里或为 `:memory:`(core 上游预载排在后面改成内存库);XDG_* 只查环境里存在的(入口只设四个 *_HOME);两个配置路径键不存在或在根里(入口把 `OPENCODE_CONFIG_DIR` 设在自己的临时目录)。HOME、TMPDIR 与引擎路径「在根里」的断言不变,六条守卫重跑全绿。· 本提交
- 2026-11-12 · 第 4 步 · `codepuppy-browser-tool-names.test.ts` 删掉环境块后 `ROOT` 与 `fs` / `os` / `path` 不再有人用,一并删掉(否则每次运行留一个空临时目录);另两个文件的 `ROOT` 仍当工作目录用,保留。· 本提交
- 2026-11-12 · 第 4 步 · 登记除守卫例外表与登记册外,按编排器要求另加 ADR-047「精确接管面」一行与「权威保持表」一行(52 → 53 项);三个文件先取自 `engine/1662-opencode2`,再在其上编辑。登记册判官在本分支上红一条 `l1r-review-turn-supply`:它引用的 ui-mac 测试名只在集成分支的 `turn-diffs.test.ts` 里有,本分支落后,与本条无关;新条目本身判官不报。· 本提交

## I-09 检查登记表自动对账(原 PLAN-upstream-upgrade-readiness-i09)

由实施会话在计划阶段写,编排器核对后由同一会话实施。每个交付段一节;决定只链接、不重述;实施中偏离本段,在同一个提交里改本段。

两段都基于 `lane/1662-i09-registries` @ `18ea8a2b1c`(= `lane/1662-int2a`)。在这个基点上量到的现状:

- `packages/ui-mac/src/main/old-name-scan.test.ts`:5 pass / 2 fail。方向 A 有 459 处未登记,方向 B 有 88 条僵尸。
- `packages/ui-mac/src/main/gate-file-registry.test.ts`:18 pass / 4 fail。17 行登记指向已删文件;`packages/ext/src/plugin-process-singleton.test.ts` 起了嵌套 `bun test` 却没登记;引用绊线有 7 处没分类(提到的都是 `plugin-host.test.ts` 和 `plugin-process-singleton.test.ts`);`REFERENCED_BUT_UNREGISTERED` 里有一条指向已删的 `packages/opencode/test/tool/codepuppy-mcp-websearch-gate.test.ts`。
- 三组 v1 websearch 基线红:`websearch-copies.test.ts` 7 fail、`cloud-web-search.test.ts` 3 fail、`server.test.ts` 的 `#1411` 1 fail。断言对象都是已删的 v1 源文件。

### 段 1 — 旧名登记表按内容定位

- 依据:无 spec、无 design。owner 2026-11-12 批准 I-09(U-04「同意，I-09 检查登记表自动对账也做」),见 alpha-work `docs/intents/INT-upstream-upgrade-readiness.md` I-09;Issue impharaon/alpha-code#1662;派发书 AC1、AC3(旧名半)。
- 核对:`1bc9195100` · 编排器 · 通过(共享模块 `old-name-scan.ts` 与 `naming-migration-wiring.test.ts` 消费方获准;三个 websearch 测试文件按「有 2.x 替代或记录在案的理由才删,否则保留并列出」获准编辑)。

#### 本段的局部选择(派发书留给计划决定)

- **一条命中的身份 = 文件 + 这一行里的旧名词元**。词元的取法:正则每次命中后,把命中处向两侧扩展到 `[A-Za-z0-9_.\-@/:]` 的最大连续段(例如 `--v2-alpha-dark-8`、`alpha-code`、`jinjunnn/alpha-code`、`@opencode/plugin/alpha-cloud-authority`)。同一行的词元去重,按出现顺序用空格连接。文件名这一层的命中用固定标记 `文件名`;它是汉字,词元字符类里不可能出现,不会和内容命中撞键。
- **登记行**五列:`<文件> ⇥ <命中词元> ⇥ <处数> ⇥ <类别> ⇥ <理由>`。判官对每个 `(文件, 命中词元)` 把所有登记行的处数加起来,和扫描到的行数比:实测多于登记 ⇒ 方向 A 红,实测少于登记 ⇒ 方向 B 红。`(文件, 命中词元, 类别)` 不许重复。同一个键允许挂不同类别(基点上实测有 2 个这样的键)。
- 为什么不用整行文本或哈希当键:`scripts/gate-files.tsv` 自己也在扫描面里,它的行里同时有旧名和条数列。按整行定位的话,`assert-gate-files.sh --update` 写回一次条数,旧名登记就跟着失效,等于把两张表重新耦在一起。按词元定位,条数怎么变都不影响旧名登记。
- 在基点上的探针结果(临时脚本,没进仓):1121 行旧登记映射到 1000 个不同的键;没有一条命中抽不出词元;词元长于 200 字符的键只有 1 个。

#### 改动

| 文件 | 改什么 |
| --- | --- |
| `packages/ui-mac/src/main/old-name-scan.ts`(新) | 只放两样东西:旧名判据 `OLD_NAME`(连同它的抬头注释,从判官原样搬过来)和 `hitTokens(line)`。判官和换算脚本都从这里取,判据不复制第二份。这个文件自己的旧名字面量按 `retired-guard` 登记。 |
| `packages/ui-mac/src/main/old-name-scan.test.ts` | 从新模块导入判据。登记表解析改成五列。两个方向抽成一个纯函数 `compareHits(hits, rows) → { unregistered, stale }`,真树和下面的反例用的是同一个函数。逐文件扫描抽成 `fileHits(path, text)`,让「前面插 7 行」这个反例走生产扫描路径。新增三条用例:方向 A 反例(真文件内容里多插一行新旧名 ⇒ 点名)、方向 B 反例(登记了一处真树上不存在的命中 ⇒ 点名)、回归反例(给一个登记在册的真文件前面插 7 行 ⇒ 零未登记、零僵尸)。抬头里「行号随增删漂移…」那段改成新规则。 |
| `scripts/old-name-exceptions.tsv` | 换成五列格式,抬头同步。然后补登记、删僵尸(见「顺序」第 3 步)。 |
| `scripts/old-name-exceptions-convert.ts`(一次性) | 读旧表,把每一行解析成键:先看工作树里第 N 行是不是命中;不是,就用 `git blame` 找到写下这一行登记的提交 C,取 `git show C:<文件>` 的第 N 行。哪一行都解析不出来就整体失败并列出来。按 `(文件, 命中词元, 类别, 理由)` 聚合处数后写出新表,同时打印对账报告。在换算提交里入仓(证据可以复现),本段最后一次提交里删掉。 |
| `packages/ui-mac/src/main/naming-migration-wiring.test.ts` | R8 的 `keptOldValueLines` 现在按旧表第 2 列的行号去源文件取行。改成读新表非 `pending` 行的命中词元,判「这个值恰好是某个词元」。原来的对照臂(空登记 ⇒ 点名 `alpha-keychain`)不变。它是这张表格式的另一个消费方,属于同一条调用链,不改就会读错列。 |

`bin/check-light` 和 `scripts/docs-gates.sh` 不在本分支上。本地 `origin/alpha` 版本里两者都没有读这两张表,所以本段预计不需要动它们;整合时如果 alpha 上已经读了,在回执里写明需要改的地方,不在本线编辑。

#### 顺序

1. **换算(只改格式,不改覆盖)**:新模块、判官改五列、一次性换算脚本、换算后的表、`naming-migration-wiring.test.ts`,一起提交。跑 `packages/ui-mac` 的 `bun test src/main/old-name-scan.test.ts src/main/naming-migration-wiring.test.ts`。预期:A 和 B 还红,但只剩真实变化;探针给出的数字是 A 377 / B 6。提交信息里写对账报告(见「证明」AC1-等价)。
2. **反例**:三条新用例,加上下面的变异实测。跑同一条命令。
3. **补登记到全绿**:377 处新命中按命名规范 §5 的类别登记。主体是 #1668 恢复到 Code Puppy 路径下的前端包(`codepuppy-ui` / `codepuppy-app` / `codepuppy-session-ui`),约 350 处,主要是上游 OpenCode 的 `--v2-alpha-*` 颜色变量和 stories 里的 `Alpha` 示例值,归 `upstream`;其余大多是 `alpha-code#…` 这类仓库名,归 `external-anchor`。6 条僵尸都是那一行内容改过了(例如 `cloud-websearch-kill.ts` 的 import 路径从 `@opencode-ai/plugin/…` 改成了 `@opencode/plugin/…`)。逐条确认新内容后删旧行,新键按原类别和理由补上。产品代码不改。凡是我判断「这是 Code Puppy 自己的名字、本该改名」的命中(例如 `codepuppy-app` 注释里的 `Alpha typed surface seam`),只有能指到在途接手票时才登 `pending`;指不到就在回执里列出来,不硬塞进 `historical`。删换算脚本。跑同一条命令,目标 7+3 条全绿,`naming-migration-wiring` 全绿。
4. 段 2 会改 `scripts/gate-files.tsv` 里带旧名的行,所以段 2 每次提交前都重跑一次旧名判官,处数随之调整(写在段 2 的顺序里)。

#### 风险

- **一个文件里同一词元的行数变了**,比如新加一行 `--v2-alpha-dark-8`:方向 A 照样红,要把处数加一。这是有意的:新写进来的旧名必须过一次人眼。和按行号相比,插入、删除不相干的行不再触发任何东西。
- **键变粗以后会不会漏**:同一文件、同一词元的两行可以互换位置而不被发现。两行理由相同,这种互换不改变任何一处该不该留,所以接受。词元里包含完整的扩展段,`alpha-dark` 和 `alpha-docs` 是两个不同的键。
- **blame 解析依赖历史上的登记者当时是对的**。换算脚本对每一条 blame 解析都要求那一行在提交 C 上确实命中旧名,不命中就失败,不猜。探针在基点上 88/88 解析成功。
- 换算会把 1121 行改成大约 1000 行,diff 很大。用对账报告加「同一棵树上新旧判官结论之差恰好等于漂移」来证明没丢东西,不靠人逐行读。

#### 证明

| AC | 测试/证据 | 缺少行为为什么会失败 |
| --- | --- | --- |
| AC1-等价 | 换算报告(写进第 1 步的提交信息):旧表 1121 行全部解析成功,其中 1033 行在工作树上直接解析、88 行经 blame 解析,0 行失败。在同一棵树上,旧判官 A 459 / B 88,新判官 A 377 / B 6。差值逐条对上:82 处命中原来因为行号漂移被判未登记,现在被覆盖;6 条是内容改过的行,两边都判僵尸。另外断言旧判官判为已登记的每一处命中,新判官也判为已登记(旧覆盖 ⊆ 新覆盖)。 | 换算丢行或错配的话,解析会失败,或者「旧覆盖 ⊆ 新覆盖」不成立,报告会点名具体是哪一行。 |
| AC1-方向 A | `old-name-scan.test.ts` 新用例「方向 A 反例」;变异实测:往 `docs/runbooks/ci.md` 加一行 `alpha-foo`,真判官方向 A 点名这一行,然后 `git restore`。 | 判官如果按 `(文件)` 或词元前缀之类更粗的键匹配,新行会被已有登记吸收,用例变绿,也就失败不了。 |
| AC1-方向 B | 新用例「方向 B 反例」;变异实测:删掉一处登记过的命中(改真文件),真判官方向 B 点名对应的登记行,然后 `git restore`。 | 不比较处数(只看键在不在)的话,同一个键少一处不会被发现。 |
| AC1-回归 | 新用例「前面插 7 行」走 `fileHits` + `compareHits`;变异实测:真的给 `docs/runbooks/ci.md` 前面插 7 行,跑真判官仍然全绿,然后 `git restore`。同一操作在基点 `18ea8a2b1c` 的旧判官下会红(在回执里给出对照输出)。 | 键里只要还含行号,这条用例就会把 7 行之后的每一处都报成「未登记 + 僵尸」。 |
| AC3(旧名) | `bun test src/main/old-name-scan.test.ts` 0 fail,`bun test src/main/naming-migration-wiring.test.ts` 0 fail。 | — |

#### 偏离记录

- 2026-11-12 · 顺序第 1、2 步合成一次提交(换算 + 反例,`b83d1ddf80`),第 3 步与删换算脚本是第二次提交 · 编排器要求每段一次提交;换算脚本仍在第一次提交里,可复现。
- 2026-11-12 · `codepuppy-app` 里 3 处注释写着旧品牌词 `Alpha`(`src/app.tsx:80`、`src/pages/layout/deep-links.ts:1`、`src/surface/terminal.ts:1`)没有登记:它们是 Code Puppy 自己的名字,按规范该改名,但产品代码不在本线范围,也指不到在途接手票。旧名判官因此还剩这 3 处方向 A 红,在回执里交编排器处置(改注释,或给出接手票后登 `pending`)。
- 2026-11-12 · `naming-migration-wiring.test.ts` 在本分支上整文件跑不起来(`packages/ui-mac/scripts/export-codepuppy-names.ts` 导入已删的 `packages/opencode/src/mcp/catalog`,`44b6938b2a` 删除),与本线改动无关;R8 的改动只核对了登记表里确有 `alpha-keychain` 这个非 pending 词元。


### 段 2 — 闸门文件登记簿对账

- 依据:同段 1;派发书 AC2、AC3(闸门半)。
- 核对:同段 1。

#### AC2 选型:(a) 保留精确条数,扩展已有的 `--update`

`scripts/assert-gate-files.sh --update` 已经存在(`#844`)。它从实测写回条数,all-or-nothing。缺的只有两样:遇到已删文件时它在第一条就中止(文件匹配 0 个 ⇒ 测试失败);写回后不打印 diff。本段只补这两样,不新开模式。

各条保证在两个选项下的去留:

| 保证(出处) | (a) 精确条数 + `--update` | (b) 条数增加不必改表(例如下界自动抬升或按测试名登记) |
| --- | --- | --- |
| G1 闸门文件消失 ⇒ 红(`assert-gate-files.sh` 抬头、`gate-file-registry.test.ts`「登记簿里的每个文件都真的存在」) | 保留:检查模式不变;`--update` 只在门外由人跑 | 保留 |
| G2 用例被删、清空或 skip ⇒ 少于登记 ⇒ 红(`bun-test-floor.sh` 精确模式) | 保留 | 保留 |
| G3 新增用例没登记 ⇒ 多于登记 ⇒ 红(`#844`:没登记的用例以后可以被静默删掉) | 保留 | **丢**:条数只增不报,新用例重新进入「可被静默删除」的状态,也就是 `#844` 修掉的那一类 |
| G4 路径过滤恰好命中 1 个文件(`bun-test-floor.sh` `#844` R2) | 保留 | 保留 |
| G5 平台条件行在不适用平台自报 0 条(`#1153`) | 保留 | 保留 |
| G6 登记簿完备性:委派闭合、宿主必须登记、引用必须分类(`gate-file-registry.test.ts` ①–⑤) | 保留 | 保留 |

选 (a)。要不丢 G3,条数增加就必须有人确认;(a) 把确认的成本压成一条命令加读一次 diff。改表依然要改,但不用手改。

`--update` 的补充行为:

1. 先扫一遍所有行,找出测试文件已不在盘上的行。对每一行,要求登记簿里有一条注释行同时包含 `退役` 和 `<工作目录>/<路径>`。lanes 已经在用这个格式,例如第 194、204、350 行。有这样一条注释,这一行就在写回时删掉;没有,`--update` 一次性列出所有缺注释的行,给出注释格式,然后中止,一行都不写回。退役的理由由人写、评审读;工具不替人写理由。
2. 写回后,用 `diff -u` 打印新旧登记簿的差异。
3. 其余不变:测试红仍然整体中止,`>=N` 例外行不改写,平台行在不适用平台只验证。

#### 改动

| 文件 | 改什么 |
| --- | --- |
| `scripts/assert-gate-files.sh` | 上面「补充行为」第 1、2 条;`usage` 同步说明。检查模式一个字节都不动。 |
| `packages/ui-mac/src/main/gate-file-registry.test.ts` | ① `REFERENCED_BUT_UNREGISTERED` 删掉已删文件那一条,理由写进退役注释。② 新增一组 `--update` 用例:把 `assert-gate-files.sh` 和 `bun-test-floor.sh` 复制进临时目录,配一份 25 行的小登记簿(脚本要求至少 25 行),每行对应一个只有一条用例的小测试文件。三个臂:删一个文件且没写退役注释 ⇒ 退出 1,登记簿不变;写了注释 ⇒ 那一行被删、打印 diff、退出 0;同一状态下检查模式仍然退出 1(G1)。这组用例不起 `process.execPath test` 形状的子进程,第 ④ 层不会误判它为宿主。本文件自己的条数随之写回。 |
| `scripts/gate-files.tsv` | 17 行已删文件改成退役注释,每条写替代测试或记录在案的理由(见「顺序」第 2 步);受托列里指向这些文件的地方改指替代测试,没有替代的改 `-` 并写原因(`websearch-copies`、`stream-read-hygiene`、`reload-scheduler` 三行)。新登记 `packages/ext/src/plugin-process-singleton.test.ts`(嵌套宿主),`packages/ext/src/plugin-host.test.ts` 按 ①–③ 的判据登记或进 `NOT_GATES`。改过的行和 `north-star-guard.test.ts`(36 → 37)的条数用 `bun-test-floor.sh` 逐行实测后写回。抬头说明 `--update` 的退役行为。 |
| `packages/ui-mac/src/main/websearch-copies.test.ts`、`packages/ui-mac/src/main/cloud-web-search.test.ts`、`packages/ui-mac/src/main/server.test.ts`(`#1411` 那一条) | **派发书 AC3 隐含,但不在 Scope 的文件清单里,请核对时确认。** 这 11 条红的断言对象都是已删的 v1 源文件。逐条找 L3 的 2.x 替代(候选:`packages/ext/src/cloud-websearch-kill.test.ts`,`#1665`;以及 `packages/core/test` 里的 websearch 测试)。找到替代或有记录在案的理由,才删这条用例,并在 `gate-files.tsv` 写退役注释;找不到替代的真实行为,原样保留(仍然是红的)并在回执里列出,不删。 |
| `docs/runbooks/ci.md` | 「闸门文件点名」那一节补一句:`--update` 怎样处理已删文件,以及退役注释的格式。 |

#### 顺序

1. **`--update` 补充行为 + 它的用例**:`assert-gate-files.sh`、`gate-file-registry.test.ts` 里的新用例和 `REFERENCED_BUT_UNREGISTERED` 那一条、`ci.md`,一起提交。跑 `packages/ui-mac` 的 `bun test src/main/gate-file-registry.test.ts`。新用例要全绿;原来的 4 条红此时还在。反向臂:去掉「必须有退役注释」的判断,「没写注释」那一臂必须变红,然后 `git restore`。
2. **登记簿清账**:17 条退役注释。替代测试按出处在 lanes 的记录里找:L3 `#1665` 的 ext 测试;L4 `#1666`(`packages/ext/src/policy/*.test.ts`、`packages/core/test/codepuppy-*.test.ts`,已有退役注释的格式照抄);L5 `#1667`(第 100–104 行一带,例如 `naming-before-v1-conversion.test.ts`、`sidecar-env-otel.test.ts`)。另外是受托列、嵌套宿主、引用分类、`north-star-guard` 条数。跑 `bun test src/main/gate-file-registry.test.ts`,目标 0 fail;改过条数的行逐行 `bash scripts/bun-test-floor.sh =<N> <工作目录> <路径>`;再跑一次 `bun test src/main/old-name-scan.test.ts`,因为 `gate-files.tsv` 的旧名行变了,要调整处数后再提交。
3. **三组 websearch**:逐条处置(替代 + 退役 / 保留 + 列出),相关行的条数逐行实测后写回。跑三个测试文件、`gate-file-registry.test.ts` 和 `old-name-scan.test.ts`。

不跑完整的 `assert-gate-files.sh`(无论带不带 `--update`):它会逐个跑 380 多个闸门文件,等于一次门。其它行有没有条数漂移,由 ship 的整门暴露;修法是那时跑一次 `--update`。到那时已删文件都已退役,`--update` 能跑通;唯一的前提是第 3 步里保留下来的红已经由编排器处置。

#### 风险

- **找不到替代**:已删文件那 17 行,如果既找不到替代也给不出记录在案的理由,`gate-file-registry` 就到不了 0 fail。这种情况下那几行保持不动,回 `PARTIAL: AC3` 并列出缺什么。三组 websearch 里保留的红不影响 `gate-file-registry`,但会让 ship 的整门在那三行红。这一点在回执第一行写明。
- **临时目录里的用例**:跑 25 次 `bun test` 会增加本文件的运行时间,预计每个小文件 0.1–0.3 秒,合计 10 秒以内,实施时实测。如果明显更慢,把这组用例缩到最少的臂,不加任何开关。
- **段间耦合**:`gate-files.tsv` 在旧名扫描面里。第 2、3 步每次提交前都重跑旧名判官(已写进顺序)。

#### 证明

| AC | 测试/证据 | 缺少行为为什么会失败 |
| --- | --- | --- |
| AC2 | 上面的选型表(每个选项保留哪些保证);`gate-file-registry.test.ts` 新增的 `--update` 三臂。 | 去掉退役注释的判断,「没写注释」臂会看到行被删、退出 0,断言失败;检查模式如果被改成跳过已删文件,G1 臂会失败。 |
| AC3(闸门) | `bun test src/main/gate-file-registry.test.ts` 0 fail;每一行改过条数的 `bun-test-floor.sh =N` 输出;17 条退役注释和 websearch 处置清单(替代测试的路径加用例名,或理由)。 | — |

#### 偏离记录

- 2026-11-12 · 三步合成一次提交 · 编排器要求每段一次提交。
- 2026-11-12 · 多改了 `packages/ui-mac/src/main/source-text-anchors.ts` 两条(`cloud-web-search.test.ts` 不再读源码文本 ⇒ 删条目;`websearch-copies.test.ts` 10 → 9 行)· 第 ⑤ 层按精确行数比对,退役用例后机械同步。
- 2026-11-12 · 编排器补充项:`cloud-websearch-kill.test.ts` 47 → 30,23 条 v1 用例的去向逐条写进该行;`reload-scheduler.test.ts` 改受托方时实测 9 → 11,一并写回。`context-injection.test.ts` 那一行按编排器要求不动。
- 2026-11-12 · `server.test.ts` 去掉 v1 的 `beforeAll` 后,同组里此前被它连带挂掉、从不计数的 4 条 `#1443` 用例开始真跑,并且是红的:辅助函数 `injectUnderSidecarEnv` 还按 v1 的 `{ ok: true }` 与 `OPENCODE_CONFIG_CONTENT` 读注入结果,而 `#1667` 已把 `injectCodePuppyConfig` 改成返回 2.x 的 `{ config, explicit }`。它们不是 v1 用例,本线不改写,原样保留并在回执里列出。
- 2026-11-12 · 「临时目录里的用例」实测 1.8 秒,风险没有发生。
