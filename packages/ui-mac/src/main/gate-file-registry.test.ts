// #647 —— 闸门文件登记簿的**完备性**闸。
//
// 背景(这一轮的教训,写下来免得再犯):#647 修完 `readBoundedBody` 之后,我们发现
// 「整套 suite 的地板抓不到删掉一个 N 条用例的文件」,于是给 ui-mac 的类级闸加了点名下界。
// 然后**只加了那一个** —— ext 的 REQ-062 drift lock(`prompt-rebrand.test.ts`,26 条)照旧
// 只被整包地板 100 罩着,而 ext 排除它还剩 106 条,删掉它 CI 静默全绿。
// 同一条规律,只应用了一次。这就是本文件存在的理由:**让「又冒出一个闸门文件却没登记」变成红灯**,
// 而不是靠下一个人记得。
//
// 本文件有**五层**检查,一层比一层不依赖措辞:
//
// ① 命名习惯(启发式)。仓库对闸门文件有稳定的命名词(ratchet / lock / anchors / contract /
//    copies / snapshot / drift / hygiene / rebrand / seam / coexistence / census)。命中即必须
//    要么登记在 `scripts/gate-files.tsv`,要么在 NOT_GATES 里写明为什么不是。
//
// ② 委派声明(权威,默认拒)。源码棘轮常把主判据交给别的测试文件 —— `route-authority-ratchet`
//    的抬头就白纸黑字写着「THE PRIMARY JUDGEMENT IS NOT IN THIS FILE」。删掉受托方,保证就没了,
//    而棘轮只守住「源码里有那段文字」——按本仓定义那是**假闸门**。因此登记簿有 `delegates_to`
//    一列:**每行都必须显式填**(没有委派写 `-`,留空即红),且**每个受托方必须也在登记簿里**。
//
// ③ 引用绊线(发现用,不是权威)。闸门文件正文里出现的**任何**其它测试文件,都必须已被分类
//    (已登记 / NOT_GATES / REFERENCED_BUT_UNREGISTERED 三选一)。这一层不去理解语义 ——
//    自然语言的委派说法太多(「真实判据见」「行为层闸门在」「移至」「由 X 断言」…),
//    按措辞枚举与按文件名枚举是**同一种缺陷**:说法不合的就隐形。所以它只做机械的事:
//    提到了就必须表态。这一层实际找出了 7 处一层和二层都没发现的委派关系。
//
// ④ 子进程宿主(`#893`,**结构性**,与文件名和措辞都无关)。仓里有一类测试文件:它自己只声明
//    一两条 `test()`,真正的判据是它 `Bun.spawn` 出来的一个**嵌套 `bun test`** 子进程 —— 被跑的
//    那个文件(仓内惯例叫 `*.cases.ts`)**不在任何整包计数里**(`bun test src` 收 `*.test.ts`,
//    收不到 `*.cases.ts`,而 `test-component/` 整个目录还在 `src` 之外)。
//    后果:删掉一个宿主,ui-mac 计数只掉 1~2 条(3800 → 3799,地板 3000 照样过),而子进程里
//    十几到几十条断言**一次全没**。整包地板对这一类的丢失是**结构性失明**的。
//    因此这一层的规则是:**凡起嵌套 `bun test` 的宿主,必须登记进 `scripts/gate-files.tsv`**。
//    这里**没有 NOT_GATES 出口** —— 「它算不算闸门」在这一层不是问题,「删掉它会不会红」才是,
//    而只有登记能回答后者(登记 = 单独点名 + 精确条数,文件消失当场红)。
//    反向那一半同样存在:每个 `*.cases.ts` 必须**至少被一个已登记的宿主**跑到。删掉宿主、
//    留下 cases 文件 ⇒ 孤儿 ⇒ 红。
//    判据本身有正/反向自检(合成正例必须命中、只提名字不 spawn 与 spawn 别的程序必须不命中),
//    否则一个退化成恒假的谓词会让这一整层空对空全绿。
//
// ⑤ 源码文本读取方(`#968`,**结构性**,与文件名和措辞都无关)。仓里另有一类测试:它读仓内某个
//    `.ts`/`.tsx` 的**源码文本**,再 `indexOf` 比下标 / `toContain` 比字符串。这一类里有真闸门
//    (负全称、唯一性、跨包逐字一致、声明式配置),也有**减速带** —— 主语是运行期行为而算子是文本,
//    把接线掏空、把返回值丢掉、把分支包进恒假条件,被比较的文本一个字符都不变,断言照绿。
//    最贵的一批锚的是 `src/main/index.ts`,而 bun 1.3.14 **结构上**链接不起它(实测三条路径全败,
//    见 `./source-text-anchors.ts` 抬头)⇒ 那批不是「还没写真判据」,是写不了。
//    规则:辖区内命中的文件,必须**显式**落进 `DOWNGRADED_ANCHORS` 或 `KEPT_SOURCE_TEXT_READS`
//    其一(默认拒);两张表互斥、不许有死条目、每条都要写清守不住什么 + 一个能解析的证据指针 +
//    **精确命中行数**(同一文件里新增一处同形态断言即红,而不是只拦新文件)。
//    落进前者的文件必须真的把测试标题改成 `ANCHOR (not a gate): …` —— 只写在注释里不算,
//    CI 输出里读不到的降级等于没降级。落进**后者**的测试文件则必须进 `scripts/gate-files.tsv`:
//    这张表说它是真闸门,而真闸门不许「删掉不红」(把文件连同表里那一行一起删掉,⑤ 的其余几条
//    全绿、第 ① 层对这些名字失明、整包地板吸收得掉)。
//    两张表**刻意住在非测试模块** `./source-text-anchors.ts`:它们以测试文件路径为键,而第 ③ 层
//    读的是本文件未剥注释的原始 body ⇒ 写在这里会让那 23 条路径全部要求分类,而三条出口没有一条
//    诚实(详见该模块抬头)。
//
// ⚠️ 诚实边界:
//   · ①命名不含那些词、且②③④都没命中的闸门文件,本文件**检测不到**。登记簿因此仍是**显式**
//     清单,不是自动推导的结果 —— 新写闸门时该登记还是要登记。
//   · ④的宿主判据认的是 `process.execPath` + `"test"` 这个 argv 形状。换个别的方式拼出
//     同一个子进程(比如自己算 bun 可执行文件路径)就绕得过去;此时只剩反向那一半兜着
//     —— 而反向那半认 `*.cases.ts` 这个命名。两半同时绕开才彻底隐形。
//   · 它不判断登记的下界取得对不对,只判断「有没有被分类」。
//
// 保证本身(删掉本文件会失去什么):新增的闸门文件不再被强制分类,委派关系不再被强制闭合,
// 新写的子进程宿主重新默认在册外(而整包地板看不见它们),同一个路径可以同时躺在「是闸门」
// 和「不是闸门」两张表里而无人吭声 —— 登记簿会随时间腐烂,且腐烂时没有任何别的东西会红。
// 本文件自身也登记在 `gate-files.tsv` 里,所以它不能被静默删掉。

import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join, resolve } from "node:path"
import { describe, expect, test } from "bun:test"
import {
  ANCHOR_TEST_LABEL,
  DOWNGRADED_ANCHORS,
  KEPT_SOURCE_TEXT_READS,
  SOURCE_TEXT_SCOPE_PREFIXES,
  sourceTextReadLines,
  type SourceTextEntry,
} from "./source-text-anchors"

const REPO_ROOT = resolve(import.meta.dir, "..", "..", "..", "..")

/** 仓库给闸门文件用的命名词。命中即必须分类。 */
const GATE_NAME_TOKENS =
  /(ratchet|lock|anchors?|contract|copies|snapshot|drift|hygiene|rebrand|seam|coexistence|census)/i

/** 本 CI 五步真正会跑到的测试范围 —— 范围外的文件(如上游 opencode 测试)不归本闸管。 */
const IN_SCOPE = [
  "packages/codepuppy-contracts-consumer/src/",
  "packages/ext/src/",
  "packages/ui-mac/src/",
  "packages/opencode/test/tool/alpha-",
]

/**
 * 命中命名词、但**不是**闸门文件 —— 每条必须写明理由。
 * 判据:删掉它损失的是覆盖率(某个函数/组件少测了),而不是某条仓库级保证。
 *
 * 这张表与 `scripts/gate-files.tsv` **互斥**(`#893`):同一个路径同时躺在两边,等于登记簿对
 * 自己的一致性不设防 —— 下一个人据本表把它从 tsv 里删掉时,不会有任何东西变红。互斥由下面
 * 具名的一条测试执行。
 */
const NOT_GATES: Record<string, string> = {
  "packages/ui-mac/src/main/ext-bundle-lock.test.ts":
    "REQ-100 bundle 锁的**功能**单测(互斥/争用/死 pid/心跳超时)。删掉是 bundle-lock 这个功能少测了,不是某条仓库级保证消失。",
  "packages/ui-mac/src/main/codepuppy-auth-clock.test.ts":
    "只是文件名里的 'clock' 撞上了 'lock'。内容是刷新时机的纯逻辑单测,与闸门无关。",
  // `#893` 移除 `renderer/codepuppy-ui/model-contract.test.ts`:它同时登记在 gate-files.tsv 里(两处
  // 自相矛盾)。裁决 = **它是闸门**,本表的条目已过期。理由:那条注释写于它还只是
  // `createModelContract` 输入→输出单测的年代;`#857`/`#882`/`#881` 之后它断言的是**自己模块
  // 之外**的东西 —— 引擎侧的目录就绪协议(`catalog.updated` 唤醒、兜底轮询闩死在 250ms、
  // 失败经 loadEngineModelsWithRetry 接成 1/2/4/8s、就绪标的发标时刻与条数)。按本仓的操作性
  // 判据(断言自己模块之外的东西 ⇒ 没有别的测试会因为它消失而变红),它是闸门:删掉它,
  // 「把取数改回固定计时器轮询」「把 250ms 改成 60s」「拿发起时刻冒充就绪时刻」全都不会有
  // 东西变红,而 ui-mac 计数 3800→3786 仍远高于地板 3000。
}

function gitListedTests(): string[] {
  const result = Bun.spawnSync(["git", "ls-files", "--cached", "--others", "--exclude-standard", "--", "*.ts", "*.tsx"], {
    cwd: REPO_ROOT,
  })
  if (result.exitCode !== 0) throw new Error(`git ls-files 失败:${result.stderr.toString()}`)
  return result.stdout
    .toString()
    .split("\n")
    .filter((path) => /\.(test|spec)\.tsx?$/.test(path))
    // `--cached` 会把**已从盘上删掉但还在 index 里**的文件也列出来 —— 而「删掉一个闸门文件」
    // 正是本闸存在的理由,也就是说这个状态一定会出现。不过滤的话:下面按清单 readFileSync
    // 会以 ENOENT 抛在模块加载期,整个文件 `0 pass / 1 fail`,报的是文件系统错误而不是
    // 「谁被删了」。过滤之后,同一状态由具名的那条(登记簿指向不存在的测试文件)报出来。
    .filter((path) => existsSync(join(REPO_ROOT, path)))
}

type Row = { path: string; delegates: string[]; rawDelegates: string; fields: number }

/** 解析登记簿。五列:floor / workdir / path / delegates_to / guarantee。 */
function manifestRows(): Row[] {
  const body = readFileSync(join(REPO_ROOT, "scripts/gate-files.tsv"), "utf8")
  const rows: Row[] = []
  for (const line of body.split("\n")) {
    if (!line.trim() || line.trimStart().startsWith("#")) continue
    const parts = line.split("\t")
    const [, workdir, path, delegates] = parts
    if (!workdir || !path) continue
    rows.push({
      path: `${workdir}/${path}`,
      rawDelegates: delegates ?? "",
      delegates: (delegates ?? "").trim() === "-" ? [] : (delegates ?? "").split(",").map((s) => s.trim()).filter(Boolean),
      fields: parts.length,
    })
  }
  return rows
}

/**
 * 在闸门文件正文里出现、但**刻意不登记**的测试文件。每条必须写明理由。
 * 这是「发现绊线」的出口 —— 不是豁免后门:写在这里等于公开声明「这条保证今天没有 CI 在跑」。
 */
// 2026-11-12 I-09 移除五条:它们指向的文件随 OpenCode 2 换代删除(`44b6938b2a` removed packages/opencode),
// 「本条引用的文件真的存在」那条因此红。去向:
//   · opencode/test/tool/codepuppy-mcp-websearch-gate.test.ts(v1 通用 Remote MCP 钳制点,#649 未纳入 CI)——
//     2.x 由 packages/ext/src/cloud-websearch-kill.test.ts「放行覆盖不了 kill-switch(2.x 真宿主)」在真宿主上握住;
//   · opencode/test/mcp/codepuppy-cloud-mcp-multisource.test.ts、codepuppy-cloud-mcp-revival.test.ts(v1 云 MCP
//     lifecycle,#649 未纳入 CI)—— 2.x 云工具接入由 packages/ext/src/plugin-host.test.ts「权威 · 云工具接入(M3)」承接;
//   · opencode/test/tool/websearch.test.ts、opencode/test/plugin/trigger.test.ts —— 上游 v1 测试,从来不是本仓的闸门。
const REFERENCED_BUT_UNREGISTERED: Record<string, string> = {
  "packages/ui-mac/src/main/codepuppy-byok-keys.test.ts":
    "钥匙串密钥库自己的功能单测,照常随 ui-mac 测试运行。server.test.ts(#1859 登记为子进程宿主)的注释只是说明它把库的 Electron 接缝换成假钥匙串、库本身不是它的被测对象,不是把判据委派给这个文件。",
  "packages/ui-mac/src/main/codepuppy-secret-files.test.ts":
    "密钥文件模块自己的功能单测,照常随 ui-mac 测试运行。server.test.ts(#1859 登记为子进程宿主)的注释只是解释它为何不 mock ./codepuppy-secret-files(全局 mock 曾撞坏这个文件的 import),不是把判据委派给它。",
  "packages/ui-mac/src/main/plugin-mcp-proxy.test.ts":
    "#1776 S-12:plugin-mcp-proxy 模块自己的功能单测(能力绑定的保留、换代与撤销),照常随 ui-mac 测试运行。codepuppy-mcp-runtime.test.ts 的注释只是说明自己的 SSE 用例与它用同一个真实 legacy SDK 对端(同源),不是把判据委派给它;删掉它是这个模块少测了,不是某条仓库级保证消失。",
  "packages/core/test/tool-websearch.test.ts":
    "上游测试文件。codepuppy-websearch-sovereignty 的抬头只是说明自己的 harness 与它**同源**,不是把判据委派给它;packages/core 是上游包,该文件由 north-star 守卫保护。",
  "packages/core/test/tool-shell.test.ts":
    "上游测试文件,不在全量门里。session-grant-upstream-reds 点名它,是因为「本次会话内允许」做进权限内核后(I-05 契约 A),它里面断言「always 写项目级保存的批准」的用例按设计变红;那份钉住测试自己跑这些用例并断言红的条数,判据在它那里,不委派给这个文件。",
  "packages/server/test/permission-saved.test.ts":
    "上游测试文件,不在全量门里。session-grant-upstream-reds 点名它,是因为「本次会话内允许」做进权限内核后(I-05 契约 A),它里面断言「always 写项目级保存的批准」的用例按设计变红;那份钉住测试自己跑这些用例并断言红的条数,判据在它那里,不委派给这个文件。",
  "packages/core/test/permission.test.ts":
    "上游测试文件,不在全量门里。session-grant-upstream-reds 点名它,是因为「本次会话内允许」做进权限内核后(I-05 契约 A),它里面断言「always 写项目级保存的批准」的用例按设计变红;那份钉住测试自己跑这些用例并断言红的条数,判据在它那里,不委派给这个文件。",
}

const ALL_TESTS = gitListedTests()
const ROWS = manifestRows()
const REGISTERED = ROWS.map((row) => row.path)
const IN_SCOPE_TESTS = ALL_TESTS.filter((path) => IN_SCOPE.some((prefix) => path.startsWith(prefix)))

/**
 * `#893` ④ 子进程宿主的**结构性**判据:这个文件起了一个**嵌套的 `bun test`**。
 * 认的是 argv 形状 `[process.execPath, "test", …]`,不认文件名、不认注释措辞 ——
 * 起子进程本身不算(`git` / `bash scripts/*.sh` 的宿主到处都是,它们跑的东西**在**整包计数里)。
 */
function spawnsNestedTestRun(source: string): boolean {
  return /Bun\.spawn(?:Sync)?\s*\(/.test(source) && /process\.execPath\s*,\s*["']test["']/.test(source)
}

/**
 * 剥掉整行注释:静态判据约束的是**代码**,注释里允许指名别的文件(仓内 terminal-rail.test.ts
 * 的 `codeLines` 同款理由)。少了这一步,一句解释性的抬头就能把闸门关掉 —— 见下面 SELF。
 */
function codeLines(source: string): string {
  return source
    .split("\n")
    .filter((line) => !/^\s*(\/\/|\/?\*)/.test(line))
    .join("\n")
}

/**
 * 本文件必须把**自己**排除在被扫描的宿主之外。这不是洁癖,是实测:
 *   · 上面那条谓词的**正例合成夹具**是代码(剥注释剥不掉),于是本文件把自己判成宿主;
 *   · 而 `hostsOf` 按文件名找宿主 —— 本文件抬头里为了解释边界写了一句
 *     `new-session-workspace.cases.ts`,于是那个 cases 文件「有宿主了」,
 *     **孤儿闸对它永久失效**:把真宿主连同登记行一起删掉,本闸 14 pass / 0 fail。
 * 拿被测对象自己的源码去喂它自己的谓词 = 自指等价链,一起改错就一起自洽。
 * 排除本文件不留洞:它自己登记在 gate-files.tsv 里(删掉即红),而真有 cases 文件只被本文件
 * 跑到时,`hostsOf` 会算它没有已登记宿主 —— 那是**判红**方向,fail-closed。
 */
const SELF = "packages/ui-mac/src/main/gate-file-registry.test.ts"

const SOURCE_OF = new Map(
  IN_SCOPE_TESTS.map((path) => [path, codeLines(readFileSync(join(REPO_ROOT, path), "utf8"))] as const),
)
const SUBPROCESS_HOSTS = IN_SCOPE_TESTS.filter(
  (path) => path !== SELF && spawnsNestedTestRun(SOURCE_OF.get(path)!),
)

/**
 * 反向那一半:仓内承载断言、但**整包计数收不到**的文件。
 * `bun test` 只收 `*.test.ts` / `*.spec.ts`,收不到 `*.cases.ts`;`test-component/` 还整个在
 * `src` 之外。所以这些文件能不能跑,完全取决于有没有宿主替它们起子进程。
 */
const CASES_IN_SCOPE = ["packages/ui-mac/src/", "packages/ui-mac/test-component/"]
function gitListedCases(): string[] {
  const result = Bun.spawnSync(["git", "ls-files", "--cached", "--others", "--exclude-standard", "--", "*.cases.ts"], {
    cwd: REPO_ROOT,
  })
  if (result.exitCode !== 0) throw new Error(`git ls-files 失败:${result.stderr.toString()}`)
  return result.stdout
    .toString()
    .split("\n")
    .filter((path) => path.endsWith(".cases.ts") && CASES_IN_SCOPE.some((prefix) => path.startsWith(prefix)))
}
const CASES_FILES = gitListedCases()

// ── `#968` ⑤ 源码文本读取方的辖区与实测命中 ───────────────────────────────────────────
// 枚举面刻意是 `gitListedTests() ∪ gitListedCases()`:前者结构上返回不了 `.cases.ts`
// (它自己 filter 掉了),而 `src/main/` 下今天就有 8 个 `.cases.ts`,`test-component/`
// 更是新测试的默认落点 —— 少任何一半,新成员就从那个口子默认放行。
const SOURCE_TEXT_IN_SCOPE = [...new Set([...ALL_TESTS, ...CASES_FILES])]
  .filter((path) => SOURCE_TEXT_SCOPE_PREFIXES.some((prefix) => path.startsWith(prefix)))
  .filter((path) => path !== SELF)
  .filter((path) => existsSync(join(REPO_ROOT, path)))
  .sort()

/** 命中方 → 它今天命中的代码行。行数是登记的一部分(只拦新文件 = 同一文件里加第 8 处仍默认放行)。 */
const SOURCE_TEXT_HITS = new Map<string, string[]>(
  SOURCE_TEXT_IN_SCOPE.map((path) => [path, sourceTextReadLines(readFileSync(join(REPO_ROOT, path), "utf8"))] as const)
    .filter(([, lines]) => lines.length > 0),
)

const SOURCE_TEXT_ENTRIES: [string, SourceTextEntry][] = [
  ...Object.entries(DOWNGRADED_ANCHORS),
  ...Object.entries(KEPT_SOURCE_TEXT_READS),
]

/**
 * 哪些宿主跑得到这个 cases 文件。按文件名匹配,但**要求前面是路径分隔符或引号** ——
 * 少了这个边界,`session-workspace.cases.ts` 会被 `new-session-workspace.cases.ts` 的引用
 * 一起认领,于是真正的宿主被删掉时它仍然「有人跑」。
 */
function hostsOf(casesPath: string): string[] {
  const base = casesPath.split("/").pop()!
  const ref = new RegExp(`(?:^|[/"'\`])${base.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}`)
  return SUBPROCESS_HOSTS.filter((host) => ref.test(SOURCE_OF.get(host)!))
}

/** 正文里出现的其它测试文件(发现用绊线)。解析成仓库相对路径。 */
const TEST_REF = /[\w./-]*[\w-]+\.test\.tsx?/g

function referencesOf(row: Row): string[] {
  // 同上:登记了一个已被删掉的文件时,报这件事的应该是具名的那条断言,而不是这里抛 ENOENT。
  if (!existsSync(join(REPO_ROOT, row.path))) return []
  const body = readFileSync(join(REPO_ROOT, row.path), "utf8")
  const own = row.path.split("/").pop()
  const found = new Set<string>()
  for (const raw of body.match(TEST_REF) ?? []) {
    const base = raw.split("/").pop()
    if (!base || base === own) continue
    // 先当仓库相对路径;不成立就按 basename 在全量测试清单里唯一解析。
    if (ALL_TESTS.includes(raw)) {
      found.add(raw)
      continue
    }
    const matches = ALL_TESTS.filter((path) => path.endsWith(`/${base}`))
    if (matches.length === 1) found.add(matches[0]!)
  }
  return [...found]
}

describe("闸门文件登记簿完备性 (#647)", () => {
  // ── 前提自检:枚举/解析坏掉时必须红,不能静默通过 ────────────────────────
  test("测试文件枚举与登记簿解析都不是空的", () => {
    expect(ALL_TESTS.length).toBeGreaterThan(150)
    expect(IN_SCOPE_TESTS.length).toBeGreaterThan(150)
    expect(REGISTERED.length).toBeGreaterThanOrEqual(15)
  })

  test("签名围栏发布条件:普通门要求宿主自报零条,显式启用才要求登记条数", () => {
    const base = join(REPO_ROOT, "node_modules/.cache/project-writable")
    mkdirSync(base, { recursive: true })
    const fixture = mkdtempSync(join(base, "gate-release-"))
    try {
      mkdirSync(join(fixture, "scripts"))
      for (const script of ["assert-gate-files.sh"]) cpSync(join(REPO_ROOT, "scripts", script), join(fixture, "scripts", script))
      const rows = readFileSync(join(REPO_ROOT, "scripts/gate-files.tsv"), "utf8").split("\n").filter((line) => line && !line.startsWith("#"))
      const release = rows.find((line) => line.includes("\tsrc/main/process-fence-extension-packaged.test.ts\t"))!
      // Real registry rows; only the platform is removed to test the environment rule on every host OS.
      writeFileSync(join(fixture, "scripts/gate-files.tsv"), [...rows.slice(0, 24), release.replace("[平台:darwin]", "")].join("\n") + "\n")
      writeFileSync(join(fixture, "scripts/bun-test-floor.sh"), '#!/bin/bash\nprintf "%s\\t%s\\n" "$1" "$3" >> "$CALLS"\nif [ "$1" = "=0" ] && [ "${BAD_SELF_SKIP:-}" = "1" ]; then exit 1; fi\n')
      for (const [enabled, bad, exit, expected] of [["", "", 2, "=0"], ["1", "", 0, "=1"], ["", "1", 1, "=0"]] as const) {
        const calls = join(fixture, "calls")
        writeFileSync(calls, "")
        const result = Bun.spawnSync(["bash", join(fixture, "scripts/assert-gate-files.sh")], { env: { ...process.env, CODEPUPPY_TEST_FILES: undefined, CALLS: calls, CODEPUPPY_TEST_SIGNED_FENCE: enabled, BAD_SELF_SKIP: bad } })
        expect(result.exitCode, result.stderr.toString() + result.stdout.toString()).toBe(exit)
        expect(readFileSync(calls, "utf8").trim().split("\n").at(-1)).toBe(`${expected}\tsrc/main/process-fence-extension-packaged.test.ts`)
      }
    } finally {
      rmSync(fixture, { recursive: true, force: true })
    }
  })

  test("登记簿里的每个文件都真的存在(登记了一个已删的文件 = 登记簿在骗人)", () => {
    const missing = REGISTERED.filter((path) => !ALL_TESTS.includes(path))
    expect(missing, `登记簿指向不存在的测试文件:${missing.join(", ")}`).toEqual([])
  })

  test("登记簿里的 (workdir,path) 必须唯一(--update 不得同时改写重复行)", () => {
    const seen = new Set<string>()
    const duplicates = REGISTERED.filter((path) => {
      if (seen.has(path)) return true
      seen.add(path)
      return false
    })
    expect(duplicates, `登记簿存在重复路径:${duplicates.join(", ")}`).toEqual([])
  })

  test("NOT_GATES 里的每个文件都真的存在且真的命中命名词", () => {
    for (const path of Object.keys(NOT_GATES)) {
      expect(ALL_TESTS, `NOT_GATES 登记了不存在的文件:${path}`).toContain(path)
      expect(GATE_NAME_TOKENS.test(path), `${path} 并不命中命名词,不需要放进 NOT_GATES`).toBe(true)
    }
  })

  // ── 本体:命名像闸门的文件,必须被分类 ────────────────────────────────────
  test("命名命中闸门词的测试文件,要么已登记、要么已写明不是闸门", () => {
    const unclassified = IN_SCOPE_TESTS.filter(
      (path) => GATE_NAME_TOKENS.test(path) && !REGISTERED.includes(path) && !(path in NOT_GATES),
    )
    expect(
      unclassified,
      [
        "下列测试文件按仓库惯例命名得像闸门文件,却既没登记进 scripts/gate-files.tsv,",
        "也没在 gate-file-registry.test.ts 的 NOT_GATES 里写明为什么不是。",
        "",
        "闸门文件 = 删掉它就移除某条**具体保证**(而不只是减少覆盖率)。",
        "  · 是闸门 → 登记到 scripts/gate-files.tsv,给一个点名下界(整包地板抓不到单文件消失)。",
        "  · 不是闸门 → 加进 NOT_GATES,并写清删掉它损失的只是覆盖率。",
        "不要为了让 CI 变绿而随手塞进 NOT_GATES —— 本仓已经因为漏掉一个 drift lock 吃过亏。",
      ].join("\n"),
    ).toEqual([])
  })

  test("本文件自身也在登记簿里(否则它可以被静默删掉)", () => {
    expect(REGISTERED).toContain("packages/ui-mac/src/main/gate-file-registry.test.ts")
  })

  // ── `#893` 洞一:两张表必须互斥 ──────────────────────────────────────────────
  // 登记簿说「是闸门」,NOT_GATES 说「不是闸门」,而这两张表在代码里从不相遇 ——
  // 于是同一个路径可以同时躺在两边,谁都不红。后果不是当下漏拦了什么,是**这张表对自己
  // 的一致性不设防**:下一个人据 NOT_GATES 把它从 tsv 里删掉时,不会有任何东西变红。
  test("同一路径不得同时出现在 gate-files.tsv 和 NOT_GATES 里(两张表互斥)", () => {
    const both = REGISTERED.filter((path) => path in NOT_GATES)
    expect(
      both,
      [
        "下列路径同时被登记为闸门、又被写明「不是闸门」。两张表自相矛盾:",
        "  · 是闸门 → 保留 gate-files.tsv 的登记,删掉 NOT_GATES 的条目;",
        "  · 不是闸门 → 删掉 gate-files.tsv 的行,保留 NOT_GATES 的理由。",
        "两边都留着 = 谁都不是权威,而删掉其中任何一边都不会有东西变红。",
      ].join("\n"),
    ).toEqual([])
  })

  // ── `#893` 洞二:子进程宿主默认拒 ────────────────────────────────────────────
  // 这里刻意**不是**「当前这几个宿主都在册」式的枚举 —— 那种写法对新成员默认放行,
  // 下一个同形文件仍然默认在册外。判据从**形状**出发:凡起嵌套 `bun test` 的都得在册。
  test("起嵌套 bun test 的子进程宿主,必须登记在 scripts/gate-files.tsv 里(默认拒,没有 NOT_GATES 出口)", () => {
    const unregistered = SUBPROCESS_HOSTS.filter((path) => !REGISTERED.includes(path))
    expect(
      unregistered,
      [
        "下列测试文件起了一个**嵌套的 `bun test`** 子进程,却没有登记进 scripts/gate-files.tsv。",
        "",
        "为什么这一类必须登记(而不是像 ① 那样可以写进 NOT_GATES 说「我不是闸门」):",
        "被跑的那个文件不在任何整包计数里 —— `bun test src` 收 `*.test.ts`,收不到 `*.cases.ts`,",
        "`test-component/` 还整个在 `src` 之外。删掉宿主,ui-mac 计数只掉 1~2 条(地板 3000 照样过),",
        "而子进程里十几到几十条断言一次全没。整包地板对这一类的丢失是**结构性失明**的,",
        "「它算不算闸门」在这里不是问题,「删掉它会不会红」才是 —— 只有登记能回答后者。",
        "",
        "怎么做:往 scripts/gate-files.tsv 加一行(delegates_to 通常是 '-',因为判据由本文件直接执行),",
        "然后跑 `bash scripts/assert-gate-files.sh --update` 把精确条数写回,让评审读 TSV 的 diff。",
      ].join("\n"),
    ).toEqual([])
  })

  test("每个 *.cases.ts 都必须被至少一个**已登记**的宿主跑到(删掉宿主 = 孤儿 = 红)", () => {
    const orphans = CASES_FILES.filter((path) => !hostsOf(path).some((host) => REGISTERED.includes(host)))
    expect(
      orphans,
      [
        "下列文件承载断言,却没有任何**已登记**的宿主替它起子进程 —— 也就是说它今天根本没在 CI 跑,",
        "或者跑它的那个宿主可以被静默删掉。这是上一条闸的反向那一半:",
        "上一条抓「新写了宿主却没登记」,这一条抓「宿主被删掉、cases 文件留在树上」。",
        "",
        "怎么做:补上宿主并登记它;确实不再需要的 cases 文件请连同宿主一起删掉。",
      ].join("\n"),
    ).toEqual([])
  })

  test("子进程宿主判据自检:合成正例必须命中、合成反例必须不命中,且真实枚举非空", () => {
    // 正例两种写法(单行 argv / 多行 argv),仓内两种都真实存在。
    expect(spawnsNestedTestRun('Bun.spawnSync({ cmd: [process.execPath, "test", p], cwd: d })')).toBe(true)
    expect(spawnsNestedTestRun('Bun.spawnSync({\n  cmd: [\n    process.execPath,\n    "test",\n    p,\n  ],\n})')).toBe(true)
    // 反例①:只在注释里提到 cases 文件名 —— 提到 ≠ 宿主。
    expect(spawnsNestedTestRun("// 判据本体在 test-component/foo.cases.ts")).toBe(false)
    // 反例②③:起了子进程,但跑的不是嵌套 bun test(它们跑的东西**在**整包计数里,或根本不是测试)。
    expect(spawnsNestedTestRun('Bun.spawnSync(["git", "ls-files", "--cached", "--", "*.ts"])')).toBe(false)
    expect(spawnsNestedTestRun('Bun.spawnSync({ cmd: ["bash", "scripts/bun-test-floor.sh", "3000", "."] })')).toBe(false)
    // 真实枚举非空:谓词或 git 枚举退化成空集时,上面两条闸会空对空全绿而不是变红。
    expect(SUBPROCESS_HOSTS.length).toBeGreaterThanOrEqual(25)
    expect(CASES_FILES.length).toBeGreaterThanOrEqual(25)
    // 宿主匹配按文件名做,重名会让匹配张冠李戴(A 的宿主替 B 顶了名)。
    const bases = CASES_FILES.map((path) => path.split("/").pop()!)
    expect(new Set(bases).size, `*.cases.ts 文件名重复:${bases.join(", ")}`).toBe(bases.length)
  })

  // 这条是上面那两条闸的**自指防线**,由本票的绕过实验找出来(不做实验就发不出来):
  // 本文件的正文里必然出现谓词的正例夹具与被讨论的 cases 文件名。若不排除自己,
  // 「本文件」就成了那些 cases 文件的宿主,孤儿闸对它们**永久失效** —— 实测:
  // 把 new-session-workspace 的宿主连同登记行一起删掉,修这条之前本闸 14 pass / 0 fail。
  test("扫描不得把本文件算成宿主(自指:正例夹具与被讨论的文件名都写在这里)", () => {
    expect(SUBPROCESS_HOSTS).not.toContain(SELF)
    for (const path of CASES_FILES) expect(hostsOf(path)).not.toContain(SELF)
    // 排除自己不留洞的前提:本文件自己在册,删掉它照样红。
    expect(REGISTERED).toContain(SELF)
    // 注释里指名一个 cases 文件不算宿主(否则一句解释性的抬头就能替真宿主顶名)。
    expect(codeLines('// 判据在 test-component/foo.cases.ts\nconst x = 1')).not.toContain("foo.cases.ts")
    expect(codeLines(' * 见 test-component/foo.cases.ts\nconst x = 1')).not.toContain("foo.cases.ts")
    expect(codeLines('const p = "test-component/foo.cases.ts"')).toContain("foo.cases.ts")
  })

  // ── 委派规则:主判据被委派出去时,受托方也必须在册 ──────────────────────────
  // 源码棘轮常把主判据交给别的测试(「THE PRIMARY JUDGEMENT IS NOT IN THIS FILE」)。
  // 删掉受托方,保证就没了,而棘轮只守住「源码里有那段文字」—— 按本仓定义那是**假闸门**。

  test("每行都显式填了 delegates_to（默认拒:没有委派也要写 '-'）", () => {
    const empty = ROWS.filter((row) => row.fields < 5 || row.rawDelegates.trim() === "")
    expect(
      empty.map((row) => row.path),
      "这些行没有填 delegates_to。没有委派请显式写 '-' —— 留空默认拒,不默认放行。",
    ).toEqual([])
  })

  test("被委派的受托方必须也在登记簿里", () => {
    const dangling = ROWS.flatMap((row) =>
      row.delegates.filter((target) => !REGISTERED.includes(target)).map((target) => `${row.path} → ${target}`),
    )
    expect(
      dangling,
      [
        "下列闸门文件把主判据委派给了一个**没有登记**的测试文件。",
        "受托方没有点名下界 = 它可以被静默删掉,而委派方只守住源码文本 —— 那是假闸门。",
        "把受托方也登记进 scripts/gate-files.tsv。",
      ].join("\n"),
    ).toEqual([])
  })

  // 发现用绊线(**不是**权威判据 —— 权威是上面那两条显式声明)。
  // 自然语言的委派说法太多,按措辞枚举与按文件名枚举是同一种缺陷。所以这里不去理解语义,
  // 只做一件机械的事:闸门文件正文里出现的**任何**其它测试文件,都必须已被分类。
  test("闸门文件正文提到的其它测试文件,都必须已被分类(已登记 / NOT_GATES / 写明未登记理由)", () => {
    const unclassified = ROWS.flatMap((row) =>
      referencesOf(row)
        .filter(
          (target) =>
            !REGISTERED.includes(target) && !(target in NOT_GATES) && !(target in REFERENCED_BUT_UNREGISTERED),
        )
        .map((target) => `${row.path} → ${target}`),
    )
    expect(
      unclassified,
      [
        "下列测试文件在某个闸门文件的正文里被提到,却没有被分类。",
        "这条绊线的存在理由:route-authority-ratchet 的抬头白纸黑字写着主判据在",
        "route-deep-link-consumer.test.ts,而按文件名发现闸门时它完全隐形 —— 与当初只扫一级目录的",
        "walker 是同一种缺陷。",
        "",
        "三选一,不许沉默:",
        "  · 它是受托方/闸门 → 登记进 scripts/gate-files.tsv(并在委派方的 delegates_to 里列出)",
        "  · 它不是闸门     → 加进 NOT_GATES 并写清删掉它损失的只是覆盖率",
        "  · 真委派但今天不纳入 CI → 加进 REFERENCED_BUT_UNREGISTERED 并写明理由与跟踪票号",
      ].join("\n"),
    ).toEqual([])
  })

  test("REFERENCED_BUT_UNREGISTERED 里的文件都真的存在(免得理由挂在一个已删的路径上)", () => {
    for (const path of Object.keys(REFERENCED_BUT_UNREGISTERED)) expect(ALL_TESTS).toContain(path)
  })

  // ── `#968` ⑤ 源码文本读取方:命中即必须显式分类 ─────────────────────────────────────
  // 这里同样刻意**不是**「当前这几个文件都分类了」式的枚举。判据从**形状**出发:凡在辖区内
  // 读了仓内 `.ts`/`.tsx` 源码文本的测试/用例文件,都得表态。第 ① 层按文件名正则发现闸门,
  // 而这一类里七成的文件名一个都不命中 `GATE_NAME_TOKENS` —— 往正则里再加两个词是原地打转,
  // 因为下一个同形文件的名字照样不在里面。
  test("⑤ 读仓内源码文本的测试文件必须显式分类(默认拒;两张表都要写明理由)", () => {
    const unclassified = [...SOURCE_TEXT_HITS.keys()].filter(
      (path) => !(path in DOWNGRADED_ANCHORS) && !(path in KEPT_SOURCE_TEXT_READS),
    )
    expect(
      unclassified,
      [
        "下列测试/用例文件读了仓内源码文件的**文本**做断言,却没有在 source-text-anchors.ts 里表态。",
        "",
        "这一类里有真闸门也有减速带,差别在**断言的主语**:",
        "  · 主语是运行期行为(顺序/接线/生命周期/呈现)而算子是文本 → 它是**减速带**。",
        "    把接线掏空、把返回值丢掉、把分支包进恒假条件,被比较的文本一个字符都不变,断言照绿。",
        "    → 落进 DOWNGRADED_ANCHORS,把测试标题改成 `ANCHOR (not a gate): …`,",
        "      并在 why 里点名 ≥2 个不会让它变红的具体变异。",
        "  · 主语就是文本本身(负全称「全仓没有第二处」、唯一性计数、跨包逐字一致、声明式配置)",
        "    → 落进 KEPT_SOURCE_TEXT_READS,写清为什么文本就是正确粒度。",
        "",
        "两张表**都不是免费的出口**:两边都要写 why(> 40 字)、都要给一个能解析的证据指针、",
        "都要登记精确命中行数。选 KEPT 而理由写不出来,通常说明它其实是减速带。",
      ].join("\n"),
    ).toEqual([])
  })

  test("⑤ 两张表互斥,且不得有死条目(登记一个今天并不命中的文件 = 登记簿在骗人)", () => {
    const both = Object.keys(DOWNGRADED_ANCHORS).filter((path) => path in KEPT_SOURCE_TEXT_READS)
    expect(
      both,
      "下列路径同时被登记为「减速带」和「文本就是产物」。两边都留着 = 谁都不是权威,删掉任何一边都不会红。",
    ).toEqual([])

    const dead = SOURCE_TEXT_ENTRIES.map(([path]) => path).filter((path) => !SOURCE_TEXT_HITS.has(path))
    expect(
      dead,
      [
        "下列路径登记在 source-text-anchors.ts 里,但今天**根本不命中**这一类(文件被删了,",
        "或者那几处源码文本断言已经被换成真判据)。死条目让登记簿越读越假:",
        "  · 断言换成真判据了 → 删掉这条登记(这是好事,顺手把它从表里去掉)。",
        "  · 文件被删了       → 同上,并确认那条保证是有意去掉的。",
      ].join("\n"),
    ).toEqual([])
  })

  test("⑤ 每条登记的命中行数必须与实测精确相等(同一文件里新增一处同形态断言即红)", () => {
    const drift = SOURCE_TEXT_ENTRIES.filter(([path, entry]) => (SOURCE_TEXT_HITS.get(path)?.length ?? 0) !== entry.lines)
      .map(([path, entry]) => `${path}: 登记 ${entry.lines} 行,实测 ${SOURCE_TEXT_HITS.get(path)?.length ?? 0} 行`)
    expect(
      drift,
      [
        "下列文件的源码文本断言条数与登记对不上。这一条存在的理由:只按文件分类的话,",
        "一个**已经在册**的文件里再加第 8 处同形态锚是默认放行的 —— 而本闸要治的正是「默认放行」。",
        "改法:去读那几行,判断新增的是减速带还是文本闸,更新 why,再把 lines 改成实测值。",
      ].join("\n"),
    ).toEqual([])
  })

  test("⑤ 每条登记都写清了守不住什么,且证据指针可解析", () => {
    const bad: string[] = []
    for (const [path, entry] of SOURCE_TEXT_ENTRIES) {
      if (entry.why.trim().length <= 40) bad.push(`${path}: why 为空或过短(装饰性表格对读者零信息)`)
      const resolvable =
        /^#\d+$/.test(entry.evidence) ||
        (entry.evidence.startsWith("docs/") && existsSync(join(REPO_ROOT, entry.evidence)))
      if (!resolvable) bad.push(`${path}: evidence 不解析 —— ${entry.evidence}`)
    }
    expect(
      bad,
      [
        "登记要么写清了守不住什么、要么就是一张橡皮图章表。evidence 只接受两种形态:",
        "  · `#<数字>`(票号)",
        "  · 一个**在盘上真实存在**的 docs/… 路径",
        "注意期望值刻意不是从被测对象抄回来的常量,而是「这个路径在文件系统上存在吗」这个外部事实。",
      ].join("\n"),
    ).toEqual([])
  })

  test("⑤ 被登记为减速带的文件必须真的带上 ANCHOR (not a gate) 标签", () => {
    const unlabelled = Object.keys(DOWNGRADED_ANCHORS).filter(
      (path) => !readFileSync(join(REPO_ROOT, path), "utf8").includes(ANCHOR_TEST_LABEL),
    )
    expect(
      unlabelled,
      [
        "下列文件登记为减速带,却没有任何一条测试的**标题**带上 `ANCHOR (not a gate): ` 前缀。",
        "判据刻意连 `test(\"` 一起比:只写在注释里不算 —— 注释拆得掉,而 CI 输出里下一个人只读得到标题。",
        "⚠️ 诚实标注:这一条本身也是源码文本断言。它断的对象**就是一段文本(标签)**,",
        "粒度与缺陷相等,不是拿文本冒充行为 —— 它是减速带不是闸门,别把它当成「降级真的发生了」的证明。",
      ].join("\n"),
    ).toEqual([])
  })

  test("⑤ 被判为「文本就是产物」的测试文件必须登记进 gate-files.tsv(本表亲手认证的真闸门不许删掉不红)", () => {
    // 这一条治的是本层自己的一个洞:`KEPT_SOURCE_TEXT_READS` 的公开含义是「文本就是被守的产物,
    // 不降级」——也就是**这张表亲自认证它是真闸门**。而第 ① 层按文件名正则发现闸门,对这些名字
    // 多数失明;第 ⑤ 层其余五条只要求「表里的路径今天仍命中」,把文件连同表里那一行**一起**删掉
    // 全部保持绿,整包地板也吸收得掉(几条到几十条,余量 1000+)。
    // ⇒ 认证成真闸门,就得拿真闸门的保护:进登记簿,吃精确条数。
    // `.cases.ts` 键豁免 —— 它们本来就不进整包计数,由第 ④ 层反向那半(每个 cases 文件必须被一个
    // **已登记**宿主跑到)兜住,再进本表会与那一层重复登记同一件事。
    const unprotected = Object.keys(KEPT_SOURCE_TEXT_READS).filter(
      (path) => /\.(test|spec)\.tsx?$/.test(path) && !REGISTERED.includes(path),
    )
    expect(
      unprotected,
      [
        "下列文件被登记为「文本就是被守的产物(不降级)」,却没有登记进 scripts/gate-files.tsv。",
        "两件事只能选一件,不许都要:",
        "  · 它真是闸门 → 加一行进 scripts/gate-files.tsv(delegates_to 通常是 '-'),再跑",
        "    `bash scripts/assert-gate-files.sh --update` 把精确条数写回。",
        "  · 它其实是减速带 → 挪进 DOWNGRADED_ANCHORS 并把测试标题改成 `ANCHOR (not a gate): …`。",
        "留在本表而不进登记簿 = 这张表说它是真闸门,而删掉它(连同表里那一行)不会有任何东西变红。",
      ].join("\n"),
    ).toEqual([])
  })

  test("⑤ 谓词自检:合成正例必须命中、反例必须不命中、真实枚举达到下界,且不含本文件", () => {
    // 正例四种写法,全部抄自今天树上的真实代码行。
    expect(sourceTextReadLines('const source = readFileSync(join(import.meta.dir, "index.ts"), "utf8")')).toHaveLength(1)
    expect(
      sourceTextReadLines('const source = fs.readFileSync(path.join(import.meta.dir, "index.ts"), "utf8")'),
    ).toHaveLength(1)
    expect(sourceTextReadLines('const index = read("index.ts")')).toHaveLength(1)
    expect(
      sourceTextReadLines('const banner = await Bun.file(resolve(import.meta.dir, "../codepuppy-ui/Banner.tsx")).text()'),
    ).toHaveLength(1)
    // 反例①:整行注释 —— 注释里举例说明不算(少了这一步,一句解释性抬头就能把自己算进来)。
    expect(sourceTextReadLines('  // const source = readFileSync(join(import.meta.dir, "index.ts"), "utf8")')).toEqual([])
    // 反例②:读了东西,但读的不是仓内源码路径。
    expect(sourceTextReadLines('const fixture = readFileSync(join(dir, "manifest.json"), "utf8")')).toEqual([])
    // 反例③:确实是一次读,但读的路径本身是**测试文件** —— 那是第 ③ 层的辖区,不是生产源码。
    expect(sourceTextReadLines('const s = readFileSync(join(dir, "nonexistent-fixture.test.ts"), "utf8")')).toEqual([])
    // 谓词刻意**不**区分读/写:没有任何 `writeFileSync` 特判(特判换个写法就失效,而且没人说得清边界)。
    // 过度命中由 KEPT 表吸收 —— 谓词保持愚蠢 + 默认拒,判断留在人读的表里。
    //
    // 真实枚举达到下界:谓词或 git 枚举退化成空集时,上面四条闸会**空对空全绿**(`0 fail` 恒成立)。
    // 14 就是今天的实测值(ADR-0014 删掉 41 条 ANCHOR 锚之后),不留余量 —— 删掉任何一个命中方都当场红。
    expect(SOURCE_TEXT_HITS.size).toBeGreaterThanOrEqual(14)
    expect(SOURCE_TEXT_IN_SCOPE.length).toBeGreaterThanOrEqual(200)
    // 自指:本文件正文里必然写着谓词的正例夹具,不排除自己就把自己算成命中方。
    expect([...SOURCE_TEXT_HITS.keys()]).not.toContain(SELF)
  })
})

// I-09:`assert-gate-files.sh --update` 遇到已删的测试文件 —— 有退役注释才删行,没有就整体中止;检查模式照样红。
// 在临时目录里跑**真脚本**(两个脚本原样复制,ROOT 由脚本自己的位置推出),登记簿 26 行(脚本要求至少 25 行)。
describe("--update 处理已删的闸门文件 (I-09)", () => {
  const ROWS_N = 26
  const name = (i: number) => `gate-retire-probe-${String(i).padStart(2, "0")}.test.ts`
  const gone = `pkg/${name(3)}`
  const testBody = (n: number) =>
    `import { test } from "bun:test"\n${Array.from({ length: n }, (_, i) => `test("t${i}", () => {})`).join("\n")}\n`

  function sandbox(): { root: string; manifest: string; run: (...args: string[]) => { code: number; out: string } } {
    const root = mkdtempSync(join(tmpdir(), "i09-gate-update-"))
    mkdirSync(join(root, "scripts"))
    mkdirSync(join(root, "pkg"))
    for (const script of ["assert-gate-files.sh", "bun-test-floor.sh", "junit-file-counts.py"])
      cpSync(join(REPO_ROOT, "scripts", script), join(root, "scripts", script))
    const rows: string[] = []
    for (let i = 1; i <= ROWS_N; i++) {
      writeFileSync(join(root, "pkg", name(i)), testBody(1))
      rows.push(["1", "pkg", name(i), "-", `probe ${i}`].join("\t"))
    }
    const manifest = join(root, "scripts", "gate-files.tsv")
    writeFileSync(manifest, `# probe registry\n${rows.join("\n")}\n`)
    const run = (...args: string[]) => {
      const env = { ...process.env }
      for (const key of Object.keys(env)) if (key.startsWith("CODEPUPPY_")) delete env[key]
      const r = Bun.spawnSync(["bash", join(root, "scripts", "assert-gate-files.sh"), ...args], { cwd: root, env })
      return { code: r.exitCode, out: `${r.stdout.toString()}${r.stderr.toString()}` }
    }
    return { root, manifest, run }
  }

  test("没写退役注释 ⇒ --update 退出 1、点名该行、登记簿一个字节不改;写了注释 ⇒ 删掉那一行并打印 diff;检查模式照样红", () => {
    const { root, manifest, run } = sandbox()
    try {
      rmSync(join(root, gone))
      writeFileSync(join(root, "pkg", name(5)), testBody(2)) // 同一次写回里顺带一条条数增加
      const before = readFileSync(manifest, "utf8")

      const refused = run("--update")
      expect(refused.code, refused.out).toBe(1)
      expect(refused.out).toContain(gone)
      expect(readFileSync(manifest, "utf8")).toBe(before)

      writeFileSync(manifest, `# 2026-11-12 退役(#0):${gone}(1)。替代:pkg/${name(4)}「t0」\n${before}`)
      const written = run("--update")
      expect(written.code, written.out).toBe(0)
      const after = readFileSync(manifest, "utf8")
      expect(after).not.toContain(`\t${name(3)}\t`)
      expect(after).toContain(`退役(#0):${gone}`)
      expect(after).toContain(["2", "pkg", name(5)].join("\t"))
      expect(written.out).toContain(`-${["1", "pkg", name(3)].join("\t")}`)
      expect(written.out).toContain(`+${["2", "pkg", name(5)].join("\t")}`)

      // G1:写回前的同一状态(行还在、文件已删、注释在册)下,检查模式必须红 —— 注释不是免检牌。
      writeFileSync(manifest, `# 2026-11-12 退役(#0):${gone}(1)。替代:pkg/${name(4)}「t0」\n${before}`)
      const checked = run()
      expect(checked.code, checked.out).toBe(1)
      expect(checked.out).toContain(name(3))
    } finally {
      rmSync(root, { recursive: true, force: true })
    }
  }, 120_000)
})

// ADR-0014:门的 [6/14] 不再逐个重跑,而是从 [5/14] 的 junit 报告读条数(`--from-reports`)。判定必须与逐个重跑同样
// 拒得住:条数偏离、文件没跑到、文件有失败都红并点名;PR 门的层范围之外(scenario)不判但写明。
describe("--from-reports:从测试报告判条数 (ADR-0014)", () => {
  const ROWS_N = 26
  const name = (i: number) => (i === ROWS_N ? "gate-report-probe-nightly.scenario.test.ts" : `gate-report-probe-${String(i).padStart(2, "0")}.test.ts`)
  const testBody = (n: number, failing = false) =>
    `import { expect, test } from "bun:test"\n${Array.from({ length: n }, (_, i) => `test("t${i}", () => { expect(${failing && i === 0 ? 1 : 0}).toBe(0) })`).join("\n")}\n`

  test("条数一致 ⇒ 0;少一条 / 不在报告里 / 有失败 ⇒ 1 并点名;范围外的层写明不判", () => {
    const root = mkdtempSync(join(tmpdir(), "gate-from-reports-"))
    try {
      mkdirSync(join(root, "scripts"))
      mkdirSync(join(root, "packages", "pkg"), { recursive: true })
      for (const script of ["assert-gate-files.sh", "bun-test-floor.sh", "junit-file-counts.py"])
        cpSync(join(REPO_ROOT, "scripts", script), join(root, "scripts", script))
      const rows: string[] = []
      for (let i = 1; i <= ROWS_N; i++) {
        writeFileSync(join(root, "packages", "pkg", name(i)), testBody(1))
        rows.push(["1", "packages/pkg", name(i), "-", `probe ${i}`].join("\t"))
      }
      writeFileSync(join(root, "scripts", "gate-files.tsv"), `# probe registry\n${rows.join("\n")}\n`)
      const env = { ...process.env }
      for (const key of Object.keys(env)) if (key.startsWith("CODEPUPPY_") || key === "GATE_REPORT_DIR") delete env[key]
      const report = (files: string[]) => {
        const dir = mkdtempSync(join(root, "reports-"))
        Bun.spawnSync([process.execPath, "test", "--reporter=junit", `--reporter-outfile=${join(dir, "pkg.integration.xml")}`, ...files.map((f) => `./${f}`)], {
          cwd: join(root, "packages", "pkg"),
          env,
        })
        return dir
      }
      const run = (dir: string) => {
        const r = Bun.spawnSync(["bash", join(root, "scripts", "assert-gate-files.sh"), "--from-reports", dir], {
          cwd: root,
          env: { ...env, CODEPUPPY_TEST_FILES: join(root, "selected-tests") },
        })
        return { code: r.exitCode, out: `${r.stdout.toString()}${r.stderr.toString()}` }
      }
      const inScope = Array.from({ length: ROWS_N - 1 }, (_, i) => name(i + 1))
      writeFileSync(join(root, "selected-tests"), inScope.map((file) => `packages/pkg/${file}`).join("\n") + "\n")

      for (const args of [
        ["init", "-q"],
        ["add", "scripts", "packages"],
        ["-c", "user.name=Gate", "-c", "user.email=gate@example.invalid", "-c", "core.hooksPath=/dev/null", "commit", "-qm", "fixture registry"],
        ["update-ref", "refs/remotes/origin/alpha", "HEAD"],
      ]) expect(Bun.spawnSync(["git", ...args], { cwd: root, env }).exitCode).toBe(0)
      const green = run(report(inScope))
      expect(green.code, green.out).toBe(0)
      expect(green.out).toContain(`本次范围外:packages/pkg/${name(ROWS_N)}(未被 affected-tests 选中)`)

      writeFileSync(join(root, "packages", "pkg", name(2)), testBody(2))
      const more = run(report(inScope))
      expect(more.code, more.out).toBe(1)
      expect(more.out).toContain(`packages/pkg/${name(2)} 实际 2 条 ≠ 登记 1 条`)
      writeFileSync(join(root, "packages", "pkg", name(2)), testBody(1))

      const missing = run(report(inScope.filter((f) => f !== name(3))))
      expect(missing.code, missing.out).toBe(1)
      expect(missing.out).toContain(`packages/pkg/${name(3)} 不在本次测试报告里`)

      writeFileSync(join(root, "packages", "pkg", name(4)), testBody(1, true))
      const red = run(report(inScope))
      expect(red.code, red.out).toBe(1)
      expect(red.out).toContain(`packages/pkg/${name(4)} 有 1 条失败`)

      // A registry-only count edit must be checked even when its scenario file is outside PR selection.
      writeFileSync(join(root, "packages", "pkg", name(4)), testBody(1))
      const cleanReports = report(inScope)
      const manifest = join(root, "scripts", "gate-files.tsv")
      writeFileSync(manifest, `# probe registry\n${rows.map((row, i) => i === ROWS_N - 1 ? row.replace(/^1\t/, "2\t") : row).join("\n")}\n`)
      const changed = run(cleanReports)
      expect(changed.code, changed.out).toBe(1)
      expect(changed.out).toContain(name(ROWS_N))
      expect(changed.out).toContain("实际通过 1 条")
      writeFileSync(manifest, `# probe registry\n${rows.join("\n")}\n`)
      const restored = run(cleanReports)
      expect(restored.code, restored.out).toBe(0)
    } finally {
      rmSync(root, { recursive: true, force: true })
    }
  }, 120_000)
})
