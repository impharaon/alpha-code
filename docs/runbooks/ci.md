---
id: RUNBOOK-alpha-code-ci
title: CI 规范（Code Puppy）
kind: runbook
status: active
summary: "CI 规范（Code Puppy）"
---
# CI 规范（Code Puppy）

> 一句话:**本地先跑,CI 兜底**。CI 不是你第一次看到失败的地方——它是 merge 前的强制关卡。
> 权威触发定义在 `.github/workflows/codepuppy-ci.yml`;北极星守卫语义见 ADR-004,fork 纪律见 ADR-005。

## 0. TL;DR — PR 门在 push 时跑一次

PR 门在 `git push` 时跑一次:pre-push 经 `gate pre-push` 调 `bin/check`(静态检查 + `affected-tests run`)并签 `check`,同一代码树不重跑;机器上没有 `gate` 时回落到直接运行 `scripts/codepuppy-check.sh`。新 checkout / worktree 先跑 [`bin/setup`](../../bin/setup)(`bun install` 带 `HUSKY=0` + Electron 二进制 + 围栏 addon,幂等,失败非零并点名哪一步;Electron 与 addon 的步骤在 [`scripts/native-prepare.sh`](../../scripts/native-prepare.sh),与 `scripts/worktree-bootstrap.sh` 共用),`wt-new` 发现它会自动调用;缺围栏 addon 时 `process-fence-wiring` / `process-fence-apply` / `network-egress-fence` 三个测试文件恒红,红法像自己改坏了。开发中只跑相关测试,什么时候跑门归用户级规则(`dev-loop`)。诊断红门时手动跑:

```bash
gate run
```

**轻量门(只改文档类文件的 push)**:一次 push 的全部改动都落在 [`.gate-light`](../../.gate-light) 圈定的文档类路径里(外加 `*.md`,扣除 `!` 行标出的 PR 测试输入)时,`gate` 跑 [`bin/check-light`](../../bin/check-light)(约 10 秒)而不是全量门,通过后照样签 `check`。它跑三件事:NUL 字节闸、改动 Markdown 的相对链接(这两个的函数体在 [`scripts/docs-gates.sh`](../../scripts/docs-gates.sh),全量门的 `[3/14]` / `[8/14]` 调的是同一份),以及五个输入在文档或旧名登记表里的测试(`old-name-scan`、`naming-migration-wiring`、`local-gate-parity`、`network-egress-disclosure`、`gate-file-registry`;清单在同一个文件里)。`.gate-light` 的收录规则:一个非 `.md` 文件只有在读它的每个测试、脚本与门步骤都在 `bin/check-light` 里时才收;只被便宜的文档锚定测试读的,文件与那几个测试一起收。控制门本身、产品行为或发版信任的文件留在全量门(闸门登记簿 `scripts/gate-files.tsv`、模块体积棘轮、注入库存快照、锁文件、`package.json`、发版清单)。所以它只收文档类,不含 `scripts/` `.github/` `packages/` `frontend/` 与根配置,唯一例外是旧名登记表 `scripts/old-name-exceptions.tsv`(它跟着文档编辑走,读它的两个测试 `old-name-scan` 与 `naming-migration-wiring` 都在上面那份清单里);`docs/` 里被门的测试在运行时按名字读取的非 `.md` 文件(`docs/architecture/codepuppy-authority-registry.json`,所以 `docs/architecture` 只收 `diagrams/`;`docs/contracts/desktop-release-manifest.trust.json`;`docs/verification/` 下被点名的 json / html / tsv / txt)故意不收,照常走全量门。被 PR 门 `plugin-search-layout.browser.test.ts` 读的 `docs/design/2026-11-15-plugin-package-install-and-card/frame.html` 用 `.gate-light` 里的 `!` 行留在全量门。改了 `.gate-light` 或 `bin/check-light` 本身的 push 永远走全量门。新增一个被测试读取的 docs 文件时,先看它该不该排除在 `.gate-light` 之外。

**测试分层与选择(ADR-0014)**:唯一声明是根 [`.gate-tests`](../../.gate-tests):`*.scenario.test.ts(x)` = scenario,`*.fast.test.ts(x)` = fast,其余 `*.test.ts(x)` = integration。共享 `affected-tests` 校验每个文件恰好一层;`bin/check` 调 `affected-tests run`,只跑相对 origin/alpha 分叉点的改动经导入、字面路径或声明的 `reads` 可达的 fast / integration 文件;`bin/check --full` 调 `affected-tests run --full`,跑三层。锁文件、依赖清单、runner / 编译配置、全局准备或门自身改动才保守跑全部 PR 层,范围行由工具写入 `$GATE_SCOPE_FILE`。缺工具时先在 agent-config-sync 执行 `./sync.sh pull`。`affected-tests check` 给出七类真实文件探针;`affected-tests --list` 只列选择结果。ui-mac 保留并行组、真引擎串行组和 `--parallel=1` 浏览器组;ext 保持串行。每次调用的 JUnit 仍拆为 `$GATE_REPORT_DIR/<step>.<layer>.xml`。`[6/14]` 从报告核对本次选中的登记文件精确条数,未选中则写明不判;`--full` 核对全部登记,缺文件、漏跑或重复跑仍红。新测试放在最低能抓住缺陷的层、模块已有文件里,读取输入使用 import、字面路径或 `.gate-tests` 的 `reads`;被 PR 测试读取的 Markdown 必须用 `.gate-light` 的 `!` 行走 PR 门。慢而必要的场景放 scenario 层。

**ext 进真引擎的两条选择与静态规则(`#1804`)**:真引擎从磁盘按路径装 ext(`packages/ext/src/plugin.ts`),cases 文件又由宿主按路径串起子进程,导入图里两段都看不见。所以 `.gate-tests` 的 `reads` 声明:ext 的生产 `.ts`(不含 `*.test.ts` / `*.cases.ts`)改了,选中装真 ext 的 PR 层宿主 —— `packages/ui-mac/src/main/engine-cases.test.ts`、`packages/ui-mac/src/engine-adapter/engine-cases.test.ts` 与 `packages/ui-mac/src/main/*.engine.test.ts`;代价是改 ext 生产代码的 PR 都会跑这几个慢宿主。静态的一半在 [`packages/ext/src/ext-imports.test.ts`](../../packages/ext/src/ext-imports.test.ts):ext 生产代码不得以运行期相对路径 import 会载入 `packages/schema/src/tool.ts` 的 schema 模块(直接,或经 schema 内的相对 import,如 `session-message.ts` 的 `./tool.js`)—— 引擎里会出现第二个 `Tool.Error`,只读拒绝丢原因、无人值守运行记成 ok(#1783、#1812、#1776)。改用 `import type` 或包名 `@opencode/schema/<模块>`;它也由 `reads` 在改 ext 或 schema 源码时选中。同理,[`packages/ui-mac/src/engine-adapter/fixture-identity.test.ts`](../../packages/ui-mac/src/engine-adapter/fixture-identity.test.ts) 用 git tree id 核对采样夹具记下的引擎包身份,导入图里同样看不见:`reads` 让 `packages/` 下除 ext、ui-mac 与 `codepuppy-*` 之外的改动选中它,改了引擎包的 PR 当场看到要重采夹具。

它跑的是 `codepuppy-ci` 的**全部 21 个代码步**,并在末尾打印一张逐步对照表
(`MIRRORED` / `SUPERSET:<理由>` / `DEGRADED:<理由>`)。

> 再加**六步** CI 结构上跑不了、或按裁决不该占一个 required context 的(`[9/14]` worktree bootstrap 能力、`[10/14]` required contexts 对真源、`[11/14]` BYOK 目录 id、`[12/14]` 注入库存、`[13/14]` north-star 漂移度量、`[14/14]` 模块体积)。下面先说最早的两步。
>
> 一步是 `#916` 的第 `[9/14]` 步:`scripts/assert-worktree-bootstrap.sh` —— 真建一棵全新
> worktree、在里面跑真的 typecheck,断言它**自己**就能给出可信结论。CI 的每个 job 都是一次
> 全新 `actions/checkout` + `bun install`,**结构上不存在 worktree**,所以这条能力只能在本地判。
> 它守的是多 lane 并行:worktree 里拿不到真 typecheck ⇒ 每条 lane 都得去动**共享**主 checkout
> ⇒ 谁先跑谁量到别人的树。本机空闲实测 211s(2026-11-25;去掉嵌套自跑与第二遍围栏测试之前 241s,满载的 PR 门里 282s)。所以 PR 门只在本分支碰到它的输入时跑:
> bootstrap 与判据脚本、依赖清单(只改 `"version"` 行的发版不算)与 `bun.lock`、`tsconfig*.json` / `bunfig.toml` / `.npmrc` /
> `patches/`、husky、围栏 addon 的 C 源与构建脚本、它当探针跑的三个围栏测试与 `process-fence-apply.ts`(清单在
> `scripts/codepuppy-check.sh` 的 `WORKTREE_BOOTSTRAP_INPUTS`);`--full`(夜间)总跑,registry、bun 版本这类环境漂移归夜间抓。
> 这一步也有**三档**结局(与 `[10/14]` 同形):已验证 / **真失守**(红,拦住)/ **未验证**
> —— `bun install` 依赖网络,registry 不可达时它什么都证明不了,这时**不拦 push**但也**不报绿**。
>
> 另一步是 `#890` 的第 `[10/14]` 步:把 `.github/required-contexts.txt`
> 与 GitHub 分支保护里那份真的 required status checks 比一次。读分支保护要带令牌,而 codepuppy-ci
> 触发在 `pull_request` —— fork PR 拿不到 secrets,所以它只能落在有鉴权的开发机上。
> 这一步有**三档**结局:一致 / 漂移(红,点名差在哪条)/ **未比对**(没装 `gh`、没登录、
> 网络不通)。未比对不拦 push,但总结行会从 `✅ all local gates green` 换成一句明说
> 「本次未比对」的话 —— 把「没检查」读成「检查过了」正是这道门要消掉的东西。

> `#777` 起,「与 codepuppy-ci 1:1」不再是散文。2026-08-03 实读:此前这句话写在三处
> (本文件、`CLAUDE.md`、`scripts/codepuppy-check.sh` 抬头),而脚本实际只跑了 12 步里的 9 步 ——
> 缺 `assert-gate-files.sh`(登记闸门里 llm / core / opencode 那几个**只在这一步执行**)、
> 缺 `assert-seed-assets.sh`、缺 `check-doc-links.py`;而且三条测试用的是裸 `bun test`
> (跑 0 条照样 exit 0 —— CI 早在 `#647` 修掉的假绿形态,本地原样留着)。
> **「本地绿 ⇒ 可以合」这条铁律的全部依据就是这句 1:1**,所以它现在由
> `packages/ui-mac/src/main/local-gate-parity.test.ts` 双向核对:CI 加一步而对照表没登记即红,
> CI 改一个步骤名而对照表没跟也即红。

## 1. 为什么 local-first(优先本地跑)

- **快**:本地三关秒级;CI 往返一轮 = 排队 + 起机 + 装依赖 + 跑,分钟级。
- **省往返**:把 CI 当"第一次跑"= 每个错都要等一轮红了才知道 → 慢、烦、还堵别人的队。
- **CI 的真正职责**是①**强制门禁**(branch protection:不绿不让 merge,挡手滑)②**中立环境兜底**(抓"在我机器上是好的"那类环境差异)——不是给你当调试台用的。
- 所以顺序永远是:**push(pre-push 跑 `codepuppy-check`,绿了才推上去)→ CI 复核 → merge**。

## 2. 十四关是什么(逐步对照见 `codepuppy-check.sh` 的 `CI_STEPS`)

| 关 | 本地步骤 | CI job | 失败含义 |
|---|---|---|---|
| **bun 版本前置步**(`#1662`) | `[preflight]` PATH 上 `bun --version` 必须等于根 `package.json` 的 `packageManager`(`bun@<版本>`);不符、PATH 上没有 bun、或读不出钉的版本 ⇒ 两个版本都点名后**当场退出**,后面十四关一关不跑 | 无(本地 PATH 才有这个问题) | 用错了 bun:后面的结论不可信(实测 1.3.14 藏住过一处真红)。修法:把钉的版本的 bun 放到 PATH 最前面 |
| **北极星守卫**(零改上游) | `[1/14]` `scripts/north-star-guard.sh`;等价 `git diff --no-renames --diff-filter=DMR --name-only origin/alpha...HEAD -- <上游 8 包>` 去掉 ADR-043 判为 alpha 自有的路径之后必须空 | `north-star guard (zero upstream edits)` | 改了上游文件 → 下次 fork-sync 冲突,破北极星 |
| **前端 SOT round-trip**(`#976`) | `[2/14]` `scripts/assert-frontend-patch-roundtrip.sh`:临时 index → `read-tree <pin>` → `apply --cached --binary` SOT 补丁 → `write-tree`,判 `packages/{app,ui}` 的 **tree sha** 是否逐字等于 `HEAD` 的 | 同上 job(`Assert packages/codepuppy-app + packages/codepuppy-ui == pinned upstream + SOT patch (#976)`;落在这个 job 是因为它 `fetch-depth: 0`,test job 是浅 checkout 取不到 pin) | `packages/{app,ui}` 的改动没进 `frontend/codepuppy-patches/codepuppy-frontend.patch` ⇒ **下一次 sync-upstream 或月更 bump 会把它静默删掉**(不是报错)。ADR-034 起那两个包是「pin + 补丁」的投影,sync 的 `apply_codepuppy_frontend_delta` 会 `rm -rf` 后按补丁重建。已发生过:`f420fe2bb`…`7281627ed` 四个提交补丁缺 vendored `.tgz` 而树里有,存活两天零变红。**修法**:按 [`frontend/README.md`](../../frontend/README.md) 块 4 重生补丁,并与源码改动放进**同一个提交**(判据锚在 HEAD,未提交的改动只会被列成 dirty 清单,不参与判决)。**三档结局**:一致 / 漂移或测量作废(红,点名到具体路径)/ **未比对**(本地浅克隆取不到 pin 对象 ⇒ exit 2,不拦 push 但不报绿;CI 侧 `ROUNDTRIP_REQUIRE_PIN=1` 没有这一档) |
| **NUL 字节闸** | `[3/14]` `scripts/assert-no-nul-bytes.py` | 同上 job | 字面 NUL 让 `grep` 对整个文件静默失明(`#760`) |
| **typecheck**(三个 alpha 包) | `[4/14]` contracts-consumer + ext + ui-mac | `typecheck (alpha packages)` | 类型不过 |
| **契约锁 + 单元测试** | `[5/14]` `check:vendor` + `bun-test-floor.sh` × 3(15 / 100 / 3000)+ `bun-test-app.sh`;其中 ui-mac 全量带 **base fail-set 棘轮**(`#1086`):`CODEPUPPY_KNOWN_FAILS_FILE=scripts/known-fails.tsv` ⇒ [`scripts/known-fails.tsv`](../../scripts/known-fails.tsv) 里逐测试点名的已知红放行(逐条打出理由),**清单外的红拦住并点名**,无法逐测试归因的失败(如模块加载崩溃)一律拦住。失败名的权威是外层 junit 报告(host 回显的子进程 `(fail)` 行不算),并与 console 双轴交叉,轴打架即测量作废 —— 判官在 [`scripts/known-fails-compare.py`](../../scripts/known-fails-compare.py)。清单是**静态文件**:没有 --update、没有运行时写回,加长只能发生在人手写的 diff 里;某行的红修绿后判官提示「清单可缩短」,删行即收紧。行为闸(双向,含「清单外必须拦」)= `packages/ui-mac/src/main/known-fails-ratchet.test.ts`。注意清单只罩这一条全量;`[6/14]` 登记簿的逐文件精确点名**不**吸收已知红(`#946`:滚动 pin 的 packages/app 以 CI=1 钉上游 CI 口径 —— pin 自带的 i18n parity 红被上游自己的 skipIf 治住、新红默认拒;另把 codepuppy-frontend.patch 里的 alpha 判据文件逐个点名重跑、逐文件判**精确条数**(登记在脚本内,与 CI=1 钉在同一处)—— 删文件/删用例/skipIf 包住都当场红) | `unit tests (alpha packages)` | vendored hash、producer/consumer fixture 或运行时守卫回归;packages/app 半场 = alpha 改动打穿了随 pin 而来的上游测试(#933 形态)或 alpha 判据文件消失 |
| **闸门文件点名** | `[6/14]` `scripts/assert-gate-files.sh`(全量见 `scripts/gate-files.tsv`) | 同上 job | 某个闸门文件被删/被清空/条数偏离登记 —— 整包地板抓不到。`#844` 起逐条判**精确条数**(少=删了用例,多=新增未登记);改动闸门文件后跑 `bash scripts/assert-gate-files.sh --update` 从实测写回登记簿(all-or-nothing、幂等,写回后打印 diff),例外语法与理由要求见 TSV 抬头或脚本 `--help`。**测试文件已删的行**:先在登记簿里写一条同时含「退役」与 `<工作目录>/<路径>` 的注释(替代测试或理由),`--update` 才会在写回时删掉那一行;缺注释的行一次列全后中止。检查模式不受影响,文件消失照样红(I-09)。**平台条件闸**(`#1153`):guarantee 列逐字 `[平台:darwin]`/`[平台:linux]` = 该行只在那个平台适用 —— 适用平台照常精确条数;不适用平台**仍真跑该文件**并要求它自报 0 条(标注不是免检牌:该跑的文件被误标 ⇒ >0 条当场红,文件被删也当场红)。**三档结局**(与 `[2/14]`/`[9/14]`/`[10/14]` 同形):全部适用行已验证 / 真失守(红,拦住)/ **存在「本平台不适用」行**(exit 2 —— 门绿但那几行的保证本次未被验证;本地 `[6/14]` 与 CI 的 assert gate files 步都记「未验证」不拦,恒红只会训练人把 darwin-only 判据摘出登记簿) |
| **seed assets** | `[7/14]` `scripts/assert-seed-assets.sh` | `seed assets present` | 打包资源被静默删除(B7/B15) |
| **docs gate** | `[8/14]` `scripts/check-doc-links.py <改动的 md>` | `docs gate` | Markdown 相对链接断了 |
| **worktree bootstrap 能力**(`#916`) | `[9/14]` `scripts/assert-worktree-bootstrap.sh` | **无 —— CI 结构上没有 worktree**(每个 job 都是全新 checkout + `bun install`) | 新建的 worktree 里跑不出可信 typecheck ⇒ 每条 lane 为了下结论都得去动**共享**主 checkout ⇒ 并行时互相污染彼此的门测量(2026-08-02 把一道真闸门误诊成「1/5 间歇性 flaky」是同一形态)。判据是**能力**不是产物:真建 worktree、真跑 typecheck,并且**先证明没 bootstrap 的树确实会红**,再判 bootstrap 过的树绿。PR 门只在本分支碰到它的输入时跑(`WORKTREE_BOOTSTRAP_INPUTS`,跳过时步骤输出写明),`--full` 总跑。**三档结局**:已验证 / 真失守(红,拦住)/ **未验证**(registry 不可达 ⇒ `bun install` 装不上 ⇒ 本跑什么都没证明;不拦 push,但不报绿)|
| **Code Puppy 注入模型上下文的库存**(`#1284` / `#1296` / `#1299`) | `[12/14]` `bun packages/ext/scripts/context-injection-inventory.ts --check`:打印每段 alpha 注入(ext 四处 + ui-mac 两份 instruction 文件(identity 每种能力形状一行)+ ui-mac 三个 agent 的 prompt / description)的 id / 落点 / 实测字节 / 上限,并与 [`packages/ext/src/context-injection-inventory.snapshot.txt`](../../packages/ext/src/context-injection-inventory.snapshot.txt) 逐字节比对 | **无独立步** —— 判据在 `bun test (ext)`(登记簿咽喉 + 快照测试)与 `bun test (ui-mac)`(instructions 咽喉 + agent 咽喉,都跑真 injectCodePuppyConfig)里跑;本地这一步是 AC3「随本地闸打印」 | ① 某段注入超过声明上限(登记簿 import 即抛,ext 整个装不上);② 改了片段 / 上限没重生快照(`--write` 重生,让评审读快照 diff)。勘破与派生链见 [`../architecture/2026-09-08-context-injection-registry.md`](../architecture/2026-09-08-context-injection-registry.md) |
| **required contexts 对真源**(`#890`) | `[10/14]` `scripts/assert-required-contexts.sh` | **无 —— CI 结构上跑不了**(读分支保护要令牌,fork PR 拿不到 secrets) | 仓内 [`.github/required-contexts.txt`](../../.github/required-contexts.txt) 与 GitHub 分支保护里那份真的对不上:漏一条 ⇒ 那道检查其实不必需(红着也能合),而仓内测试全绿。三档结局:一致 / 漂移(红,点名差在哪条,含「分支保护被整个关掉」)/ **未比对**(没 `gh`、没登录、网络不通 —— 不拦 push,但总结行不再说「全绿」) |
| **north-star 漂移度量**(`#1288`) | `[13/14]` `scripts/north-star-drift-metrics.sh`:每次本地闸打印三个量 —— **收编面**(守卫 `UPSTREAM_EXCLUDES` 的条目数)/ **上游漂移**(`merge-base(origin/dev, HEAD)` → `HEAD`,辖区内被改/删的上游文件数与行数,`--diff-filter=DMR --no-renames`,**收编白名单里的文件照样计入**)/ **merge-base 年龄**(天)。辖区与白名单长度由 `north-star-guard.sh --print-jurisdiction` 给出,本步一个字都不解释(抄一份就是 `#637` 那个形状) | **无 —— 它不判任何东西**,不该占一个 required context | 第 `[1/14]` 步的守卫基准是 `origin/alpha`,只回答「**这个 PR 自己**有没有新增偏离」;白名单里的每一条它都按设计放行,`origin/dev` 的日期它连问都没问过。于是偏离一点一点长大而没有任何一次 push 提示过 —— 账在某一次 sync 时一次性付(2026-08 那次积到四周 / 375 个提交 ⇒ `#1248`)。**只量不拦**(先量后闸,`#1288` out of scope 明写不新设阈值闸)。三档:0 三个量都量到 / **2 未测量**(取不到 `origin/dev` —— 明说「未测量」并**拒绝打印 0**,给 0 会被读成「零漂移」)/ 1 脚本自己坏了。行为闸 = `packages/ui-mac/src/main/north-star-drift-metrics.test.ts` |
| **模块体积棘轮 + 阈值告警**(`#1289`) | `[14/14]` `scripts/assert-module-size.sh`:① 棘轮 —— [`scripts/module-size-ratchet.tsv`](../../scripts/module-size-ratchet.tsv) 点名的文件/目录**只许降不许升**(目录那一行是关键:只钉单文件的话,把行搬进一个新文件就能全绿);①′ **交叉判据**(`#1435`)—— **抬高** tree 行基线的那一次,树下每条被单独登记的 file 行必须跟着改:抬了 tree 行、而树下某个 file 行实测已超它自己的基线且那一行一个字没动 ⇒ **exit 1** 并点名是第几行(缺陷本体:`#1381` / PR `#1409` 抬 tree 行、理由里逐字写了 `ext-install-planner.ts` 的增量,却没改那个文件自己那一行 ⇒ 主干自身超基线三个月,每条分支都背一条不属于自己的 ⚠,而当时**没有任何东西**会发现这种漏);② 阈值告警 —— 本分支新增/修改的非测试 `.ts`/`.tsx` 超过 800 行就点名(codex harness 口径:目标 <500,超 800 必须新开模块),辖区取守卫的 `CODEPUPPY_OWNED_PACKAGES` | **无 —— 按裁决不拦**,做成 required context 只会是一格永远绿的装饰 | 2026-09-08 实测 `packages/ui-mac/src/main` 非测试 TS **53,539 行**,`ext-install-planner.ts` **3,525**、`ext-transaction.ts` **2,825**,而没有任何东西会在它们继续变大时说一句话。**不硬红**(`#1289` out of scope 明写;今天全仓 27 个非测试文件超过 800 行,硬红 = 开局恒红 ⇒ `--no-verify` ⇒ 十几道门一起关掉,`#754` 形态)。约束力不在退出码,在**登记簿是静态的**:没有 `--update`、没有运行时写回,抬高基线只能发生在人手写的 diff 里(与 `known-fails.tsv` 同一条纪律)。三档:0 都在基线内 / **2 闸响了**(不拦,但总结行不许再说「全绿」)/ 1 登记簿或度量自己坏了 —— 含 `#1435` 的**登记只做了一半**(半份登记不是「量到了、结果不好看」,是**登记簿在骗人**,与「点名的路径不存在」同一族;它结构上到不了「主干恒红」:合并之后登记簿 diff 归零,这一条自动闭嘴,能红的只有正在改登记簿的那条分支,而那正是唯一能修它的人)。行为闸 = `packages/ui-mac/src/main/module-size-ratchet.test.ts`,含反向用例(把登记文件加长到超基线,闸必须响并点名;抬 tree 行漏改树下那条 file 行,必须 exit 1 并点名第几行)|

- **写了一个起子进程跑 `bun test` 的测试(仓内惯例 `*.cases.ts`)?必须把宿主登记进
  `scripts/gate-files.tsv`。** `#893` 起这是**默认拒**:不登记,
  [`gate-file-registry.test.ts`](../../packages/ui-mac/src/main/gate-file-registry.test.ts) 当场红,
  且这一层**没有** `NOT_GATES` 出口。理由是整包地板对这一类结构性失明 —— 子进程跑的那个文件
  不进任何整包计数(`bun test src` 只收 `*.test.ts`,`test-component/` 还整个在 `src` 之外),
  删掉宿主 ui-mac 只掉 1~2 条(地板 3000 照样过),而子进程里十几到几十条断言一次全没。
  「它算不算闸门」在这一层不是问题,「删掉它会不会红」才是,而只有登记能回答后者。
  做法:加一行(`delegates_to` 通常是 `-`),再跑
  `bash scripts/assert-gate-files.sh --update` 把精确条数写回。反向那一半同样成立:
  每个 `*.cases.ts` 必须被至少一个**已登记**的宿主跑到,删掉宿主留下 cases 文件 = 孤儿 = 红。
- **在 `packages/ui-mac/src/main/` 或 `packages/ui-mac/test-component/` 下写了一个读仓内
  `.ts`/`.tsx` **源码文本**做断言的测试?必须显式分类。** `#968` 起这是**默认拒**:不分类,
  [`gate-file-registry.test.ts`](../../packages/ui-mac/src/main/gate-file-registry.test.ts) 的第 ⑤ 层
  当场红。两张表在
  [`source-text-anchors.ts`](../../packages/ui-mac/src/main/source-text-anchors.ts)(刻意是**非测试模块**
  —— 它们以测试文件路径为键,写进闸门文件正文会被第 ③ 层的引用绊线全部要求分类,而三条出口没有一条诚实)。
  按**断言的主语**二选一:
  - 主语是**运行期行为**(顺序 / 接线 / 生命周期 / 呈现)而算子是文本 → `DOWNGRADED_ANCHORS`。
    这是**减速带不是闸门**:把接线掏空、把返回值丢掉、把分支包进恒假条件,被比较的文本一个字符
    都不变,断言照绿。登记时必须点名 **≥2 个不会让它变红的具体变异**,并把测试标题改成
    `ANCHOR (not a gate): …`(只写在注释里不算 —— 注释拆得掉,CI 输出里下一个人只读得到标题)。
  - 主语**就是文本本身**(负全称「全仓不存在第二处 X」、唯一性计数、跨文件/跨包逐字一致、
    声明式配置的字面声明)→ `KEPT_SOURCE_TEXT_READS`。这类没有更细的粒度,文本正是正确的粒度。
    **选它要连带把这个测试文件登记进 `scripts/gate-files.tsv`**(`.cases.ts` 除外,它归上一条的
    反向那半):这张表说它是真闸门,而真闸门不许「删掉不红」—— 把文件连同表里那一行一起删掉,
    第 ⑤ 层其余几条全绿、第 ① 层对这些名字失明、整包地板也吸收得掉。
  **两张表都不是免费出口**:都要写 `why`(> 40 字)、都要给一个能解析的证据指针(`#<数字>` 或一个
  盘上真实存在的 `docs/…` 路径)、都要登记**精确命中行数** —— 只按文件分类的话,一个已在册的文件里
  再加第 8 处同形态锚是默认放行的,而这道闸要治的正是「默认放行」。
  为什么这一类值得单独一层:最贵的一批锚的是 `src/main/index.ts`,而它在 bun 1.3.14 下**结构上**
  链接不起来(`index.ts:8` 静态具名 import `node:tls` 的 `setDefaultCACertificates`;实测直接 import、
  `mock.module`、`Bun.plugin` 三条路径全败,最后一条被 bun 明文拒绝覆盖 builtin)⇒ 那批锚不是
  「还没写真判据」,是**写不了**。把它们变回真闸门的唯一路子登记在 `#982`;辖区往全仓推是 `#981`;
  谓词的两支已知盲区登记在 `#983` —— ①路径经变量/助手间接传入;②**目录遍历**(`readdirSync`
  递归枚举后逐个 `readFileSync(join(dir, f))`,行内没有路径字面量),今天的活实例是
  [`platform-error-code-gate.test.ts`](../../packages/ui-mac/src/main/platform-error-code-gate.test.ts)。
  两支都不靠放宽正则修(实测会把精度打崩)。
- **写了一条「断言一段真实耗时 < 上界」的判据(`expect(Date.now() - t0).toBeLessThan(100)` 及其变体)?
  默认动作是改写,不是登记。** `#1300` 起这是**默认拒**:
  [`wall-clock-assertions.test.ts`](../../packages/ui-mac/src/main/wall-clock-assertions.test.ts)
  用 TypeScript AST 扫全仓测试文件(`*.test.ts(x)` / `*.spec.ts` / `*.cases.ts`;三条互相独立的检索轴:
  被约束一侧的数据流里有 `Date.now()` / `performance.now()` / `hrtime` / 无参 `new Date()`;被约束一侧
  带 elapsed / duration / latency / took / waited / spent 命名;上界是 `…_MS` / TIMEOUT / DEADLINE / BUDGET
  的 UPPER_SNAKE 常量),每一条都必须在
  [`scripts/wall-clock-assertions.tsv`](../../scripts/wall-clock-assertions.tsv) 里有处置,否则当场红并点名
  file:line。理由:它断的不是被测对象对不对,是**机器当时有多闲** —— 单跑恒真,满载(同机 31 个
  `bun test` 并跑)时是掷骰子,2026-09-08 一条 100ms 上界收到 156ms,拦下的是一个纯文档 PR,而被拦的人
  最省事的动作是 `--no-verify`。
  改写的形状(先例都在登记簿抬头):冻住 `Date.now` 让到期由钩子触发 / 永不返回的钩子逼期限计时器收尾
  (artifact-quota)、给生产注入 `now` 把耗时钉成精确值(sidecar-location-prewarm)、看 abort reason 的来源
  而不是量时间(model-contract)、把 `performance.now` 换成只由夹具推进的时钟让归因成为精确相等
  (surface-remount)、Effect `TestClock`(codepuppy-websearch-failure)。
  实在要留,四种处置默认拒:`keep` 只给真性能/时序契约(理由 ≥ 40 字符,写清余量与失败签名)、
  `load-sensitive` 只给每 PR 套件之外的文件(如 `test-live/`,单独命令跑)、`upstream` 只给非 alpha 文件、
  `not-elapsed` 只给扫描器过报。**不许**登记进 `scripts/known-fails.tsv`(`#1094` AC3/AC4),**不许**把上界
  放宽成更大的数(形态不变,只是掷骰子的赢面大了)。
  `bun packages/ui-mac/scripts/wall-clock-assertions.ts --list` 打印全部命中与轴;`--write` 重生签名(新行 TODO)。
- **同一个路径不得同时出现在 `scripts/gate-files.tsv` 和 `NOT_GATES` 里。** 两张表互斥(`#893`)。
  此前它们在代码里从不相遇,于是一个路径可以同时被登记为闸门、又被写明「不是闸门」而无人吭声。
- **上游包** = `packages/{opencode,core,server,tui,sdk,protocol,schema,client}`(**8 个**;`app`/`ui`
  已按 ADR-020 移出守卫,`protocol`/`schema`/`client` 按 ADR-033 补入)。这份清单与 ADR-033 收编
  白名单的**唯一真源**是 [`scripts/north-star-guard.sh`](../../scripts/north-star-guard.sh) ——
  CI 与本地 `codepuppy-check.sh` 调用的是同一份字节(`#889`;此前是两份内联副本靠 `local-gate-parity.test.ts`
  逐行比对维持,`#637` 咬过一次)。workflow 里再出现第二份副本即红,同样由该文件判。
- **比较基准 = `origin/alpha`**(`#889`)。这道门要回答的是「**这个 PR 自己**改了上游文件吗」,
  基准只能是它的目标分支(codepuppy-ci 的 `on: push/pull_request: branches: [alpha]`)。此前写死
  `origin/dev`(上游纯镜像):实测 2026-08-10 两条 ref 的 merge-base 停在 2026-07-23,窗口是
  550 commits / 2467 文件,窗口内点名的 47 个上游文件全靠 44 条收编白名单恰好吸收才没红 ——
  任何一次不在白名单里的合法上游改动,都会让这道门在**每个 PR** 上恒红(`#754` 那一类)。
  行为判据(造真的上游改动、跑守卫本体、断言它真的点名)在
  `packages/ui-mac/src/main/north-star-guard.test.ts`。
- **UPSTREAM_PATHS 里住着的 alpha 自有文件,由一条结构性谓词识别**([`ADR-043`](../../.claude/rules/adrs/ADR-043-alpha-owned-files-under-upstream-paths.md),`#1085`)。
  一批**从来不是上游的**文件必须住在上游包目录里(引擎侧闸门测试要 import 被测模块、
  `packages/schema/src/tool-identity.ts` 是 `ToolAliasLedger` 本体、ADR-033 收编带进来两条迁移)。
  它们落地那一次是 `A`、不触发 `--diff-filter=DMR`;**但只有那一次** —— 进了 `origin/alpha` 之后
  任何修改都是 `M`,守卫当场红(`#971` 实测)。守卫因此不把它们当上游改动,判据是**两个因子的合取**:
  - ① **出身**:这条路径在上游镜像 `origin/dev` 里不存在(`dev` 是上游纯镜像,ADR-005);
  - ② **自报家门**:basename 以 `alpha-` 开头,**或**文件里写着 `north-star:codepuppy-owned`。

  **加一个新成员**:命名成 `alpha-*` ⇒ 零仪式;名字改不了(迁移的时间戳名、被 import 的模块名)
  ⇒ 在文件里写一行 `north-star:codepuppy-owned`。两条都不做 ⇒ 第一次修改就红,红的那一行会把这两条
  出路印出来。**豁免是会被打印的** —— 输出里 `· alpha 自有(…)—— 不算上游改动:` 后面逐条列出。

  **边界(不谎称穷尽)**:①`origin/dev` 整个 ref 取不到 ⇒ 豁免**整体停用**(fail-closed,回到谓词
  之前的行为,守卫会说出来);②该 ref 陈旧时因子①会误判**新来的**上游文件,这正是因子②必须存在
  的理由(fetch 失败时守卫会报出镜像的 sha 与年龄);③上游删掉、alpha 留着的文件仍需②才拿得到
  豁免;④谓词判的是**路径**,不回答「这次改动对不对」。
  它**不是一次收编**:`UPSTREAM_EXCLUDES`(ADR-033/035/038/041/042 那张表)一条未动,真正的接管
  仍逐条走 ADR-029 §3。行为判据在 `packages/ui-mac/src/main/north-star-guard.test.ts`(八条,
  两个因子各有反例,改名那条自带控制组)。
- **本地跑时看到 `(warn: could not fetch origin/alpha …)` 怎么读**(`#913`)。守卫开跑前那条
  `git fetch` 会间歇失败(实测约 3 次 1 次,手跑同一条命令 exit 0);失败时它降级用**本地上一次
  拿到的** `origin/alpha` 当基准继续跑。**这不是假绿** —— 陈旧基准只把比较窗口撑得更宽 ⇒ 过报,
  不漏报。紧跟着的那一行会告诉你这一跑到底量的是什么:
  `baseline: last-known origin/alpha @ <sha> — dated <日期> (<多久以前>); window origin/alpha..HEAD = <N> commits`。
  窗口越宽 = 越多与本分支无关的提交被算了进来;真要一个准的结论,`git fetch origin alpha` 成功后重跑。
  CI 不走这条路:`Ensure origin/alpha is available` 是裸 fetch,失败即 job 红。
- **bun 版本钉 `1.3.14`**(与 CI 一致,根 `package.json` 的 `packageManager`)。本机版本不同先对齐。
- 根 `bun test` 被故意禁用(`do not run tests from root`)——测试按包跑,别在根跑。
- Code Puppy platform wire pin 不使用 `bun.lock`。`check:vendor` 要求
  `alpha-platform-contract.lock.json` 的 repo/commit/file set 与每个正式
  vendored 文件 SHA-256 一致；staged 源存在时还会逐文件与 staged bytes
  对比。固定命名测试 `contract lock resolves to the exact immutable
  alpha-platform commit` 与 `contract source lock matches vendored artifact
  hashes` 是 CI 证据。
- **`check:vendor` 在 CI 上跑的是「降级」档,而且它自己会说出来(#769)。**
  CI 是裸 checkout,兄弟仓 `../alpha-web` / `.upstream-*` 都不存在,所以
  「vendored 字节确实来自那个 commit」这一条**证不了**。以前那里是硬失败 ⇒
  `verify immutable Code Puppy contract vendor lock` 这一步**恒红**,红的理由与
  漂移无关。现在改成降级,并在 stdout 打出 `PROVENANCE NOT VERIFIED this run`
  (GitHub Actions 上另发一条 workflow 注解)。判读法:
  - 有 `verified N contract artifacts from <repo>@<sha>` = 三方比对成立
    (lock ↔ vendored 字节 ↔ 上游字节),只有开发机/pre-push 会到这一档;
  - 有 `PROVENANCE NOT VERIFIED this run` = 本次只验了本仓侧,commit 归属没验。
    **这是 CI 的常态,不是故障**;要真验 provenance 就在本机 `bun run --cwd
  packages/codepuppy-contracts-consumer check:vendor`(旁边有 `../alpha-web` checkout)。
  - 降级档仍然是一道**真闸**:除 lock ↔ vendored 字节外,还把 producer manifest
    的 35 条哈希锚在 `artifactSha256` 上 —— 那是**源码里的人工评审常量**,
    `vendor` 从不回写它,所以「拿错目录跑一次 vendor 把字节和 lock 一起改写」
    这种自洽伪造照样红。
- **写盘侧不降级**:`vendor`(重写 lock)缺兄弟仓仍硬失败。没有 provenance 就
  落盘一份自洽的 lock,等于给后续每一次 `--check` 发一张伪证。

## 3. GitHub 上只跑两个 workflow(其余上游的已禁用)

本仓是 opencode 的 fork,继承了 ~26 个上游 workflow。它们要上游订阅的 **Blacksmith 自建 runner**(如 `runs-on: blacksmith-4vcpu-ubuntu-2404`),本 fork 没有这种机器 → 一触发就永久 `queued` 挂死。**这是历史上"CI 一直卡 / 连不通"的真因**(不是 API、不是限流、不是 codepuppy-ci)。

2026-07-03 已 `gh workflow disable` 全部上游 workflow,codepuppy-owned 现役 workflow 见下表
(`#899` 起 `sync-upstream` 拆成 candidate/push 两个信任域,详见下方"上游同步的信任域拆分"):

| workflow | 作用 | 触发 |
|---|---|---|
| **`codepuppy-ci`** | 本仓 CI(上面三关) | `push` / `pull_request` → `alpha`;也可 `workflow_dispatch` |
| **`sync-upstream`** | 只读 candidate:合并上游、跑 guard/tripwire/引擎冒烟,产出待推送的 bundle artifact,**全程无推送凭据** | 定时 + 手动 |
| **`sync-upstream-push`** | 特权推送:解包 candidate 的提交,独立核验(上游 dev HEAD + 重算合并)后推送,不执行任何上游代码 | `workflow_run`(仅当 `sync-upstream` 报告 `success`) |

### 上游同步的信任域拆分(`#899`,SEC)

原单一 job 的 `sync-upstream` 曾在整个 job 期间(含跑 `bun install`、启动合并后的引擎做冒烟测试)
同时持有仓库推送凭据——一次被供应链攻破的上游 commit 理论上能在这段时间内从 `.git/config` 读走
凭据。现拆成两个 workflow:`sync-upstream`(只读、`permissions: contents: read`、全文件零引用
`secrets.SYNC_TOKEN`、`actions/checkout` 一律 `persist-credentials: false`)只负责合并与验证,
合并后**在任何执行合并后树代码的步骤之前**(锚点测试、引擎冒烟、上游探针、权威判官与证明;在那之前唯一一次
`bun install` 只为重生 lockfile,带 `--ignore-scripts`)把 `dev`/`alpha` 的新提交打成不可变 git-bundle、记下
sha256 并立刻上传为 artifact;`sync-upstream-push`(`permissions: contents: write`)只在前者 `success` 时被
`workflow_run` 触发,下载 bundle、逐字比对提交 sha,推送凭据仅在最后一步临时配置到 git remote——这个 job 全程
不执行任何来自 `packages/opencode` / 上游的代码。

`#1860`(SEC):候选 job 打完包之后仍要跑上游代码,所以推送 job 不单信它交来的东西,推送前独立核验两件事
(`scripts/sync-upstream-verify-candidate.sh`,纯 git):① `git ls-remote` 直接问上游,`new_dev` 必须逐字等于上游
`dev` 的 HEAD;② 用本 job 检出的 `alpha` 与它 `git merge-tree` 重算合并,候选 `alpha` 的树必须相同(含
`.github/workflows/**` 在内的每一条路径;只有冲突分支里重生的 `bun.lock` 与取我方的 `CHANGELOG.md` 例外)。
任一条不成立 ⇒ 不推。全自动,没有人工环节。已知代价:上游 `dev` 在候选跑完、推送核验之前又前进了 ⇒ 这一次
不推,下一次同步照常。

- **分支保护 required contexts —— 幽灵 context 已消,记录落在仓内**(`#717`,2026-08-10 复核)。
  `alpha` 保护当前只要求一个 context:`check` —— 本地门(`git push` 时 `gate`)跑完全量检查后签在
  被推送提交上的 commit status,不是 codepuppy-ci 的 job 名(codepuppy-ci 已停用)。
  历史:分支保护曾要求四个 job 名(`north-star guard (zero upstream edits)` /
  `typecheck (alpha packages)` / `unit tests (alpha packages)` / `docs gate`),改成 `check` 后
  仓内记录没跟,第 `[10/14]` 步对每条分支恒红,已按真源更正。再往前,那一格曾经写着 `unit tests (ui-mac)`,而 job 早在 2026-07-22(`ebd29cda`)就改名了 ⇒
  **没有任何 PR 会产出那个 context**,code PR 也不会 ⇒ 每个 PR 在那一格永久 pending ⇒ 每次合并都得
  `--admin`。**「大家习惯性 --admin」当时不是纪律松懈,是分支保护自己造出来的。**
  owner 已于 2026-08-03 直接改分支保护修掉那一半。
  `#717` 的票面把成因写成「docs-only path 没发布该 context」,与实测不符:改名是全量的。
  现在这份列表在仓内有一份手抄快照 [`.github/required-contexts.txt`](../../.github/required-contexts.txt),
  由 `packages/ui-mac/src/main/local-gate-parity.test.ts` 断言「记录里的每个 context 都等于某个 job 的
  `name:` 或等于上文那个本地门签名 `check`」+「每个 job 要么在记录里、要么显式登记为不必需」。
- **手抄件与真源之间现在有判据了**(`#890`,2026-08-11)。上一条那两个断言只把手抄件与 workflow
  的 job 名对齐 —— 两边一起错就一起自洽,而真正决定「PR 能不能合」的那份清单在 GitHub 的分支保护
  设置里,此前没有任何东西比对它。现在 `codepuppy-check.sh` 第 `[10/14]` 步跑
  [`scripts/assert-required-contexts.sh`](../../scripts/assert-required-contexts.sh),
  把两者逐条比一次,不一致就点名差在哪条。**边界照旧诚实**:CI 里跑不了(fork PR 拿不到
  secrets),没鉴权的那次 push 也跑不了 —— 那时它报「未比对」而不是静默放行。
  两条实跑得出的事实(不是推断,也别按记忆改回去):
  ①问的是 `repos/<repo>/branches/alpha` 而**不是** `…/branches/alpha/protection` —— 后者在
  分支保护被整个**关掉**时回 HTTP 404,退出码与网络不通一样,最该变红的一刻反而报「未比对」;
  前者两种状态都回 200(保护关着时是 `enabled=false` + 零个 context ⇒ 当场红)。
  ②`--jq` 里那个 `?` 不能删:`.required_status_checks.contexts[]` 在字段为 null 时 jq 报
  `cannot iterate over: null` 并非零退出,同样把灾难态伪装成读不到。
- **必需检查不会因为 `detect` 失败而静默放行**(`#895`,2026-08-11 实测;其后分支保护改为只要求
  本地门签的 `check`,下面说的四个 job 不再是必需 context,接线断言只在它们被记回必需时才覆盖它们)。四个必需 job 都
  `needs: detect`;从前 `detect` 一红,它们被折成 `skipped`,而 **GitHub 把 `skipped` 当成
  「已满足」** ⇒ 四道闸门一道没跑,PR 照样可合(实测 `mergeStateStatus=UNSTABLE`)。现在它们带
  job 级 `if: ${{ !cancelled() }}`,并以
  [`scripts/assert-detect-classified.sh`](../../scripts/assert-detect-classified.sh) 开头 ——
  `detect` 的 `result` 不是 `success`、或它的 `outputs.code` 不是 `true`/`false`,这一格就红。
  **只加 `!cancelled()` 而不加这一步会更坏**:`code` 为空时每一步都判假,job 零工作量报
  **绿**(实测)。`seed assets present` 刻意不在此列 —— 它不是必需 context。
  测量与反例:[`docs/verification/2026-08-11-detect-failure-required-checks.md`](../verification/2026-08-11-detect-failure-required-checks.md)。
- 其它 workflow 一律**不影响 merge**(PR 上若看到别的 check = 历史残留,忽略)。
- **不要盲目 `gh workflow enable`** 上游那些——除非你真给 fork 接了对应 runner。要恢复某个:`gh workflow enable <name>.yml`(可逆,文件没删)。

## 4. 提交纪律

1. push 前 `bash scripts/codepuppy-check.sh` **必须绿**。
2. 需要新增能力 → 走 alpha 自有文件(`packages/ext`、`packages/ui-mac`)或接缝(tool/plugin/MCP/sidecar,ADR-002/005),**绝不改上游 7 包**(改了北极星守卫本地就红)。
3. 短命 `feat/*` / `fix/*` 分支 → PR → squash 合回 `alpha` → **合后即删分支**(ADR-005)。
   **唯一例外:受审上游集成**(`#1566`)。每日同步的 `Takeover intake check` 以
   「takeover upgrade review required」失败时,人工把上游改动移植进接管文件,这次集成必须落在一个
   **真合并提交**上:第二父 = 那次 run 摘要里写明的上游 `dev` SHA(形同 `9dba00807`,父
   `ee9200a6f fe3f3a41f`)。该 PR 用 `gh pr merge --merge` 合入(或直接推这个合并提交),
   **禁止 squash / rebase** —— squash 不保留上游祖先,merge-base 不前移,下一次同步会再次命中同一批
   接管路径。机制见 [`docs/architecture/upstream-integration.md`](../architecture/upstream-integration.md)。
4. 想把 local-first 变**强制** → 装 §6 的 pre-push 钩子。
5. 任何上游更新(同步、升版本、换代、前端钉版前移)都按 [`upstream-update.md`](upstream-update.md) 核对 Code Puppy 权威一项不丢(ADR-048)。

## 5. CI 卡住了怎么办(排查手册)

1. **先分清谁卡**:`gh run list` 看是哪个 workflow。`codepuppy-ci` 卡 = 真问题;别的 = 已禁用的僵尸,忽略/取消。
2. **queued(排队) vs in_progress(在跑但慢)**:
   - 一直 `queued` = 等 runner(无匹配 runner / Actions 额度耗尽 / 并发上限);
   - `in_progress` 慢 = job 本身慢(装依赖 / 测试)——那才是 REQ-009 缓存优化的场景。
3. **命令**:`gh run cancel <id>` 取消 · `gh run watch <id>` 盯 · `gh run rerun <id>` 重跑 · `gh run list --workflow=codepuppy-ci.yml` 只看本仓 CI。
4. **别被堵**:本地十步已绿 = 代码没问题。`#717` 之前这里写着「required 里有一个永远不会上报的
   context,真急可 `--admin`」—— **那条已经过时,别再照它办**。(现状:必需的只有本地门签的 `check`;
   下面「四个 required context」指 `#895` 当时的四个 job。)四个 required context 现在都会产出
   结论(§3),`--admin` 回到「例外」而不是「结构性必需」。
   ⚠️ 「产出结论」这句话在 `#895` 之前是**半真的**:`detect changes` 一失败,四格产出的结论叫
   **`skipped`**,而 GitHub 把 `skipped` 记成「已满足」—— 2026-08-11 在 PR #908 上实测:四格全
   `skipped`、`mergeable=true`、`mergeStateStatus=UNSTABLE`(**可合**),一道闸门都没真跑。
   现在四个必需 job 带 job 级 `!cancelled()`,第一步跑
   [`scripts/assert-detect-classified.sh`](../../scripts/assert-detect-classified.sh):`detect`
   没给出可用分类时,**四格各自变红**,`mergeStateStatus=BLOCKED`。所以现在在这四格看到 red 的
   第一件事是往上看 `detect changes` —— 真因常常在那里。
   全部测量(含「只加 `!cancelled()` 会让四格从灰变**绿**」那条反例):
   [`docs/verification/2026-08-11-detect-failure-required-checks.md`](../verification/2026-08-11-detect-failure-required-checks.md)。
   **PR 还是卡着不动时先问这两个**:①`gh pr view <n> --json statusCheckRollup` 里是哪一格 pending /
   failure?②那一格是不是真的红了 —— 一个**落后于 alpha 的纯文档分支**曾经会被 `detect` 误判成
   有代码改动、跑全量、继承主线的红(`#717` 修的就是这个;现在走 merge-base 三点口径,行为闸在
   `packages/ui-mac/src/main/ci-diff-scope.test.ts`)。**真红就修,不要用 `--admin` 盖过去。**

## 6. pre-push 钩子 —— local-first 强制(2026-07-05 REQ-015 起默认开启)

`.githooks/pre-push` = 跑 `scripts/codepuppy-check.sh`(覆盖 codepuppy-ci 全部 16 个代码步 + 一步 CI 跑不了的
`#890` required contexts 对真源,末尾自陈对照表)。**默认开启**:`codepuppy-check.sh` 每次运行都会检查 `core.hooksPath`,只在偏离时重挂 `.githooks`；健康值不重写共享 `.git/config`。

`#815` 起,钩子会先保存当前工作树根,再按 `git rev-parse --local-env-vars` 的**Git 自有清单**
清掉全部 repository-local `GIT_*` 变量,最后才启动 `codepuppy-check`。这是被测对象完整性边界:
linked worktree 的 `git push` 会把 `GIT_DIR` 注入钩子,而它压过测试夹具的 cwd 与 `git -C`；不清理时,
夹具本想写临时仓的空提交、`Test <test@opencode.test>` 与 `core.bare` 会落进正在推送的分支和
所有 worktree 共享的 `.git/config`。清单不手写,因为 Git 新增一个 repository-local 变量时枚举会
默认放行。`pre-push-git-env.test.ts` 在隔离的 linked worktree 里真 push 五次,并复用生产
`codepuppy-check` 的自愈块,同时钉住反向污染与 shipped hook 的 HEAD/config 文件身份零变化。

为什么不能用上游 husky 门(此前「配置过又失效」的根因,REQ-015):
- `.husky/pre-push` 跑**全量** `bun turbo typecheck`,在 ADR-020 冻结偏斜下 `session-ui` 恒红(上游叶子包,alpha 不 ship,权威门 codepuppy-ci 不含)→ 逼出 `--no-verify` 习惯;
- husky 的 `prepare` 在每次 `bun install` 后把 `core.hooksPath` 重置回 `.husky/_` → 手动 `git config` 一次性开启会被静默冲掉。codepuppy-check 的自愈重挂即对策;残余窗口(install 后、首次 codepuppy-check 前直接 push)会撞上游红门 → 跑一次 codepuppy-check 即恢复,**永不劣于旧状**。
  **在 worktree 里跑 `bun install` 更糟一格(`#916` 实测)**:`core.hooksPath` 是 repository-local 的,
  所以那次写落在**所有 worktree 共享的** `.git/config` 上 —— 受害的不是你,是下一个在别的 lane 里
  `git push` 的人。`scripts/worktree-bootstrap.sh` 在 install 前后夹住并还原这个值,把 worktree 这半边
  的窗口关掉;第 `[9/14]` 步的 `[3/5]` 条断言它真的关着(先把值设成 `.githooks` 再跑,
  否则机器上本来就漂成 `.husky/_` 时「前后相等」会恒真)。
  **被打断也关着(`#945` 实测)**:还原走 EXIT trap(TERM/INT/HUP 与失败路径都还原),且两层脚本在
  还原**之前**都先收割自己仍在飞行的子进程组 —— bash 3.2 收到未 trap 的 TERM 时 EXIT trap 立即跑、
  前台子进程被孤儿化,不收割的话孤儿(bootstrap 的 restore、husky 的 prepare)会在还原**之后**才写,
  最后写的人赢;负载下 `#928` 那道闸的间歇红就是这个时序。pid 级 INT 会被 bash 3.2 整个丢弃,
  所以两层脚本都显式 trap INT —— Ctrl-C 走「收割 → 还原 → exit 130」,不再把后续步骤跑完。

```bash
# 逃生:
git push --no-verify                                # 单次绕过
git config --unset core.hooksPath                   # 关闭(需配合 export CODEPUPPY_HOOKS_DISABLE=1,否则下次 codepuppy-check 重挂)
```

## 7. 新建 worktree —— 一条命令,建完就能跑真闸门(`#916`)

```bash
bash scripts/worktree-bootstrap.sh 916-worktree-bootstrap -b feat/916-worktree-bootstrap
# 或:--detach(不建分支)、--base <ref>(默认 origin/alpha)
```

建在主 checkout 的 `.worktrees/<name>`(治理规定的唯一位置),建完立刻 `bun install`。
退出 0 = 这棵树自己就能跑 `bash scripts/codepuppy-check.sh` 并给出**可信**结论,
**不必去碰共享主 checkout**。幂等:对已存在且已装好的 worktree 重跑只是再跑一次
`bun install`(实测 3.5s / exit 0,不破坏它)。

### 为什么不是「补齐各包 `node_modules` 软链」

这是 `#916` 票面原本设想的修法,也是外部笔记里写着的那条。**实测推翻了它**
(2026-08-11,`alpha@510f50ff5`,本机):

| 做法 | `bun run --cwd packages/ui-mac typecheck` |
|---|---|
| 全新 worktree(`node_modules` 一个都没有) | exit 2,**11627 条 `error TS`**,首条 `Cannot find module 'bun:test'` |
| 把主 checkout 的 29 个 `node_modules` 逐个软链过去 | exit 2,**8694 条** —— 降了,但**仍然不可用** |
| `bun install`(9.5s / 4694 packages) | **exit 0 / 0 条 / 3.0s** |

软链修不好的原因是 bun 的**隔离式布局**:真包在**根** `node_modules/.bun/` 里
(`ghostty-web` 实际住在 `node_modules/.bun/ghostty-web@github+…/node_modules/ghostty-web`),
各包 `node_modules` 放的只是指进 store 的链 —— **逐包软链重建不出这张图**。

而且软链**有害**:`packages/{app,desktop,ui-mac}/tsconfig.json` 的 `outDir` 是
`node_modules/.ts-dist`。把 `node_modules` 链到主 checkout ⇒ 每条 lane 的 typecheck 都往
**共享树**写构建产物 —— 本票要消灭的交叉污染换个地方发生。`bun install` 之后
`node_modules` 与 `.ts-dist` 都是 worktree 本地真目录,不与任何人共享。

### 一条会骗人的观察

`.worktrees/` 就在主 checkout **内部**,而 `bun run` 找可执行文件是逐级往上走父目录的
`node_modules/.bin`。所以**没装依赖的 worktree 照样能跑起 `tsgo`** —— 借的是**共享主 checkout**
那一份。它报出来的是成千上万条 `Cannot find module`,而不是 `command not found`:
看起来像「代码坏了」,实际是「依赖没装」,而且这一跑还悄悄用了别人的工具链。
第 `[9/14]` 步的 `[1/5]` 条正是拿这个指纹当**反向**判据 —— 先证明未 bootstrap 的树确实会红,
否则「bootstrap 过的树是绿的」这句话空对空。

### 失败时的约定

`bun install` 挂了 ⇒ **非零退出**,并且:

- worktree 是**本次**创建的 → 整棵删掉。**半装的 worktree 比没有更坏**:人会以为装好了,
  然后把几千条 `Cannot find module` 假红当成「基线既有」。
- worktree 是**之前就有**的(可能装着没提交的活)→ 不删,但明说它的依赖解析现在不可信。

### 装不上依赖的时候:三档,不是两档(`#916` R2,owner 裁决)

`bun install` **依赖网络**。实测(2026-08-11):把 registry 指向不可达地址,**连已经装好的树**
也会 `failed to resolve` / exit 1(3s)。而 `[9/14]` 在每次碰到它输入的 push 上都跑 ⇒ 若把「装不上」一律判红,
**网络一抖就拦住 push**,理由与本次改动无关 ⇒ 人会 `--no-verify` ⇒ **十道门一起关掉**。
这正是 `#890` 那条 lane 推理过并特意避开的形态,所以两处取同一个形状:

| 结局 | 退出码 | 拦 push? | 输出 |
|---|---|---|---|
| 已验证 | 0 | — | `✓ 新建 worktree 自己就能跑出可信 typecheck` |
| **真失守** | 1 | **拦** | `✗ worktree bootstrap 能力判据失守` |
| **未验证** | 2 | 不拦 | `⚠️ 未验证:registry 不可达(…)`,且总结行不再说「全绿」 |

**豁免最容易变成一道假门**:如果「`bun install` 失败」一律归成网络,那 bootstrap 真坏掉的那天
也会被归成网络 ⇒ 这道门从此**永不失守**。所以判别依据是一件**独立于失败本身的环境事实** ——
**单独探一次 registry 可达性**(`curl`),而不是去解析 bun 的报错措辞(解析别人的错误文法 =
本仓点名过的「手写一个别人文法的替身」,措辞一改就悄悄失效)。三条配套约束:

- 探测**不许用 bun**:`[5/6]` 的故障注入正是「PATH 里没有 bun」,用 bun 探会连带失败、把一个
  **非网络**失败误判成网络,恰好打穿要立的那条判据。
- **拿不准一律倒向「拦住」**:registry 解析不出来(仓内/用户级 `.npmrc`、`bunfig.toml` 声明了
  我们没算进来的 registry)、没装 `curl` —— 都判 `real`。这不是假设而是**被检查的前提**:
  将来真长出 registry 声明,这里会退回 fail-closed 并逼人来更新。
- **判别依据自己有两条判据钉着**:`[5/6]` 非网络失败(bun 缺失)必须仍判 `real`;
  `[6/6]` 判别依据必须双向可分,且网络档 **exit 2 + 说「未验证」+ 不打印那句全绿话**。
  「registry 可达却判 network」= 万能挡箭牌,当场红。

判「判别依据坏了」还是「这台机器真的离线」,用的是一条**独立**的可达性探针,不是判别依据
自己的答案 —— 拿被测对象自己当比较基准是本仓点名过的**自指等价链**。

### 为什么没加 `--frozen-lockfile`

实测它**不省任何网络往返**:全新 worktree + 不可达 registry,`bun install` 与
`bun install --frozen-lockfile` 都在 3s 左右以同样的 `failed to resolve` 失败(exit 1)。
另外两条:CI 跑的是裸 `bun install`(bootstrap 与之对齐),且实测裸 install **不会**改写
`bun.lock`(装完 `git status` 干净)。三条合起来 ⇒ 加它只多一种失败形态,不带来好处。
