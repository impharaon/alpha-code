// REQ-125 C5 — 组件挂载 spawn + I1/I3/I5/I6 静态棘轮。
import { describe, expect, test } from "bun:test"
import { readdirSync, readFileSync } from "node:fs"
import { join, resolve } from "node:path"

const dir = import.meta.dir
const sourceFiles = readdirSync(dir)
  .filter((name) => /\.(ts|tsx|css)$/.test(name) && !/\.test\./.test(name))
  .sort()
const sources = new Map(sourceFiles.map((name) => [name, readFileSync(join(dir, name), "utf8")] as const))
const allSource = [...sources.entries()]
  .filter(([name]) => !name.endsWith(".css"))
  .map(([, source]) => source)
  .join("\n")
const css = sources.get("session-timeline.css")!
const workspace = readFileSync(join(dir, "../session-workspace/codepuppy-session-workspace.tsx"), "utf8")
const shell = readFileSync(join(dir, "../session-workspace/session-workspace-shell.tsx"), "utf8")

describe("REQ-125 C5/C6 时间线真实 Solid 挂载(happy-dom 子进程)", () => {
  test("空态/文本类行/历史驻点/连续锚定/引擎窗口化/截断冻结/C6 卡片全集全部通过", () => {
    const result = Bun.spawnSync({
      cmd: [process.execPath, "test", resolve(dir, "../../../../test-component/session-timeline.cases.ts")],
      cwd: resolve(dir, "../../../.."),
      env: process.env,
    })
    const output = `${result.stdout.toString()}${result.stderr.toString()}`
    if (result.exitCode !== 0) throw new Error(output)
    // #879:metadata-only 降级卡与 matched 错误卡拆成两条用例(41 → 42)。
    // #620:续写不留用户气泡/孤立分隔行 + 其反向控制(42 → 44)。
    // #587:Alpha Cloud 专用卡(T8 DOM 半场)+ 全来源徽标/安全通用卡(44 → 46)。
    // #934 Minor-2:AC5「详情已隐藏」六处标记的渲染接线判据(46 → 47)。
    // #583:list 目录网格 + 分类图标 + 「共 N 项」计数(47 → 48)。
    // #584:grep 展开体分色/高亮 + redactor 失败整字段隐藏(48 → 49)。
    // #586:websearch 富链接(字母徽/标题/域名 + 头部结果数)(49 → 50)。
    // R1 Minor-A #583:截断集下 footer 计数与头部同规则缺席(50 → 51)。
    // R1 Minor-B #586:结构化结果缺 url 键被丢弃时出缺席提示(51 → 52)。
    // #582:E3/E4 斜杠 chip 来源分型(skill 橙/mcp 紫/command 通用 + source 缺席负向)(52 → 56)。
    // #949:read 目录分支的生产铸形落目录网格 + 文件 read 不改派的 fail-closed 负向(56 → 58)。
    // `#906`:产物链接行把 descriptor id 一路带进 intent(点第 3 行递第 3 个的 id)(58 → 59)。
    // #1214 AC2:审批超时呈现 —— mcp 降级卡出「审批已超时，未获批准」,普通错误不冒充(59 → 60)。
    // `#1382`:围栏拒绝在回合级错误卡上的归因 + 其控制臂(非围栏失败文案不变)(60 → 62)。
    // `#1399`:回合脚行 —— 运行面 / 等你面两种触发 / 播报预算 / 四种结局同帧让位(62 → 66)。
    // `#1475`:每类步骤行 / 防冒充来源标记 / 答完的提问 / 我方审批超时人话(68 → 72)。
    // `#1474`:回合脚行并入工作过程实时标题 —— 原 4 条按新位置改写,新增 8 条状态迁移(72 → 80)。
    // #1503: two same-name media sources and cross-run image/document previews (80 → 83).
    // `#1576`:来源 × 位置(行尾 / 详情底部 / 开发者详情)+ 旧记录内置步骤底部一句(83 → 85)。
    // REQ-236 #1552: image card — snapshot+subscribe on mount, local-first after reload, broadcast → image, refusal + save receipt (85 → 89).
    // `#1572`:回合错误卡与工具卡的分层联网失败文案 + 认不出时逐字不变(89 → 91)。
    // `#1588`:对话读取四态(生产绑定层)/ 更早消息失败 / 回合错误五类三条 / 脚注档名 / 发送后回到最新两臂(91 → 102)。
    // 0.2.4 owner 报告:实时重试行的连接超时写短语、原文只进悬停提示(123 → 124)。
    // #1775: processing progress in the existing tool card.
    // I-02: a third-party server's standard MCP progress on its running step (125 → 126).
    // S9: the fourth permission tier also projects its user and assistant footnotes (126 → 127).
    // #1844: protocol-agnostic allowance cards and 5-hour window (127 → 129).
    // #1886: MCP tool card background task + interactive view open/reopen (129 → 131).
    // #1886 r6: a view opened while the call runs receives the card's later result (131 → 132).
    // #1886 r6: an open reply mounts the view, a session switch closes it, a validated tool icon shows (132 → 134).
    // `#1897` AC-10 T3:同步 cloud_image_generate 完成出图(右栏打开、同一守卫保存)/ 失败出拒绝说明(134 → 136)。
    // ADR-058 决定 1:连接器应用改在右栏唯一预览页签打开,视图生命周期用例移到 session-workspace.cases.ts(136 → 135)。
    // `#1922`:本回合本机写成的文档挂一张本地交付卡,点开进右栏预览(135 → 136)。
    // `#1921`:正文相对链接进右栏预览、越界只提示不导航(136 → 137)。
    // `#1970`:离开对话时冻结时间线 —— 隐藏不卸载引擎、隐藏时不做 settling、读到中段与贴底两种离开(137 → 141)。
    // `#1970` R1:隐藏期间加载完成 / 时限到了,回来后第一次回调(高度变化或滚动)按原锚补偿(141 → 143)。
    // `#2000`:本轮产出卡写文件大小,文件已不在时退回增删行数(143 → 144)。
    // #2000:出网策略拒绝的工具卡只说给用户的一句,写给模型的话不进卡片(144 → 145)。
    // #2000(owner 2026-12-09):连接器要登录时,用到它的那一步失败结果上带「登录」(145 → 146)。
    // #2018:pending 步骤不闪「等待运行」、缺位置不写「位置未知」;意图驱动贴底与「回到底部」两条(142 → 145)。
    expect(output).toContain("145 pass")
    expect(output).toContain("0 fail")
  }, 120_000)
})

describe("REQ-125 C5 I1 白名单静态棘轮", () => {
  test("零上游 session 组件/DOM 依赖,零命令式 DOM 查询", () => {
    const forbidden = [
      "app/src/pages/session",
      "MessageTimeline",
      "MessagePart",
      "message-part",
      "basic-tool",
      "tool-error-card",
      "querySelector",
      "MutationObserver",
      "data-component=",
      "data-slot=",
    ]
    forbidden.forEach((token) => expect(allSource).not.toContain(token))
  })

  test("内容引擎白名单:Markdown 只经 features/timeline 的 RichMarkdown,且只在 timeline-markdown 引用", () => {
    for (const [name, source] of sources) {
      if (name === "timeline-markdown.tsx" || name.endsWith(".css")) continue
      expect({ name, importsEngine: source.includes("RichMarkdown") }).toEqual({ name, importsEngine: false })
    }
  })

  test("数据面只经自有 stores/engine-sync 的 useServerSync 进入", () => {
    const binding = sources.get("session-timeline.tsx")!
    expect(binding).toContain(`import { useServerSync } from "../../stores/engine-sync"`)
  })
})

describe("REQ-125 C5 I3/I6 安全渲染静态棘轮", () => {
  test("alpha 侧不存在绕过 sanitizer 管线的 HTML 注入路径", () => {
    // 下列 token 是「禁用清单」字面量(断言源码中不存在),不是调用。
    const forbidden = [
      "innerHTML",
      "outerHTML",
      "insertAdjacentHTML",
      "document.write",
      "eval(",
      "new Function",
      "srcdoc",
    ]
    forbidden.forEach((token) => expect(allSource).not.toContain(token))
  })

  test("Markdown 只经 timeline-markdown 的引擎通道渲染,且进引擎前有界", () => {
    const markdown = sources.get("timeline-markdown.tsx")!
    expect(markdown).toContain(`from "../../features/timeline"`)
    expect(markdown).toContain("boundedText(props.text, MARKDOWN_MAX_CHARS)")
    const view = sources.get("session-timeline-view.tsx")!
    expect(view).toContain("<TimelineMarkdown")
    expect(view).not.toContain(`from "../../features/timeline"`)
  })
})

describe("REQ-125 C5 I5 令牌白名单与运动契约", () => {
  test("CSS 只消费 --a-* 令牌,无原始颜色字面量", () => {
    expect(
      [...css.matchAll(/var\((--[^,)]+)/g)].map((match) => match[1]).filter((token) => !token.startsWith("--a-")),
    ).toEqual([])
    expect(css).not.toMatch(/#[0-9a-f]{3,8}\b|rgba?\(|oklch\(/i)
  })

  test("reduced-motion:关键帧动画显式关断,过渡时长全部走 --a-dur 令牌", () => {
    expect(css).toContain("@media (prefers-reduced-motion: reduce)")
    const transitions = [...css.matchAll(/transition:\s*([^;]+);/g)].map((match) => match[1])
    transitions.forEach((value) => expect(value).toContain("var(--a-dur"))
  })

  test("#1399/#1474 工作过程实时标题:脉冲点在 reduced-motion 下显式关断(计时照走);旧胶囊、回合脚行与重试卡不再存在", () => {
    const reduced = css.match(/@media \(prefers-reduced-motion: reduce\) \{([\s\S]*?)\n\}/)?.[1] ?? ""
    expect(reduced).toMatch(/\.a-tl-pf-pulse \{\s*animation: none;/)
    expect(reduced).not.toContain("elapsed")
    expect(css).toContain("@keyframes a-tl-pf-pulse")
    expect(css).not.toContain(".a-tl-thinking")
    expect(css).not.toContain("a-tl-bob")
    expect(css).not.toContain("a-tl-turnfoot")
    const view = sources.get("session-timeline-view.tsx")!
    expect(view).not.toContain("ThinkingRow")
    expect(view).not.toContain("TurnRunningRow")
    expect(view).not.toContain("RetryCard")
  })

  test("#861 命令展开体固定为中性面板,恢复强调色用户气泡即失败", () => {
    const bodyRule = css.match(/\.a-tl-cmd-body\s*\{([^}]*)\}/)?.[1] ?? ""
    expect(bodyRule).toContain("border: 1px solid var(--a-border-faint)")
    expect(bodyRule).toContain("background: var(--a-bg-subtle)")
    expect(bodyRule).toContain("color: var(--a-text-secondary)")
    expect(bodyRule).not.toContain("--a-accent")
  })
})

describe("REQ-125 C5 shell 接线(最小增量)", () => {
  test("workspace 把时间线挂进 timeline 宿主(#568:renderer 形态携带 rail api + C7 斜杠真供给),宿主仍是唯一挂载点", () => {
    expect(workspace).toContain(`import { CodePuppySessionTimeline } from "../session-timeline/session-timeline"`)
    expect(workspace).toMatch(
      /timeline=\{\(rail\) => \([\s\S]*?<CodePuppySessionTimeline[\s\S]*?rail=\{rail\}[\s\S]*?slashOriginsFor=\{sessionSlashOriginsFor\}[\s\S]*?onEditUserMessage=/,
    )
    expect(workspace).toContain(`import { sessionSlashOriginsFor } from "./session-slash-origin"`)
    expect(shell).toContain(`typeof props.timeline === "function" ? props.timeline(rail) : props.timeline`)
    expect(shell.match(/data-codepuppy-session-timeline-host/g)).toHaveLength(1)
  })

  test("#862 用户脚注保持安静,hover/focus 才显动作；动作样式只用 --a-* token", () => {
    const meta = css.match(/\.a-tl-user-meta \{[^}]*\}/)?.[0] ?? ""
    expect(meta).toContain("opacity: 0")
    expect(css).toMatch(
      /\.a-tl-user:hover \.a-tl-user-meta,[\s\S]*?\.a-tl-user:focus-within \.a-tl-user-meta \{\s*opacity: 1;/,
    )
    const actions = css.match(/\.a-tl-user-actions button \{[^}]*\}/)?.[0] ?? ""
    // #1476:悬停动作统一 24px(与 CopyButton 同一尺寸)。
    expect(actions).toContain("width: 24px")
    expect(actions).toContain("height: 24px")
    expect(actions).toContain("background: transparent")
  })
})
