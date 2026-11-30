// REQ-038 — home composer slash/@ trigger detection + mention part building (pure logic).
// The interesting cases are the ones the session page already gets right: a slash token closes on
// whitespace, @ only triggers on a word boundary, edited-away mentions must not send parts.

import { describe, expect, test } from "bun:test"
import {
  applyMention,
  buildMentionParts,
  buildPromptInput,
  buildSlashList,
  commandOrigin,
  COMMAND_ORIGIN_LABEL,
  detectTrigger,
  displayDescription,
  filterBuiltinDenied,
  rankSlashMatch,
  slashSection,
  sourceTag,
  triggerSignature,
  type CommandOrigin,
  type MentionPart,
} from "./composer-autocomplete-core"

describe("detectTrigger — slash", () => {
  test("bare '/' at caret 1 opens with empty query", () => {
    expect(detectTrigger("/", 1)).toEqual({ mode: "slash", query: "", tokenStart: 0, caret: 1 })
  })
  test("'/rev' filters by 'rev'", () => {
    expect(detectTrigger("/rev", 4)?.query).toBe("rev")
  })
  test("query lowercases", () => {
    expect(detectTrigger("/Rev", 4)?.query).toBe("rev")
  })
  test("a following space closes the menu (upstream parity)", () => {
    expect(detectTrigger("/review ", 8)).toBeNull()
    expect(detectTrigger("/review pr 12", 13)).toBeNull()
  })
  test("slash not at position 0 is not a command", () => {
    expect(detectTrigger("hi /rev", 7)?.mode).not.toBe("slash")
  })
})

describe("detectTrigger — @", () => {
  test("'@' at start opens with empty query", () => {
    expect(detectTrigger("@", 1)).toEqual({ mode: "at", query: "", tokenStart: 0, caret: 1 })
  })
  test("mid-text '@ge' after whitespace triggers with query", () => {
    const v = detectTrigger("ask @ge", 7)
    expect(v).toEqual({ mode: "at", query: "ge", tokenStart: 4, caret: 7 })
  })
  test("email-like text does NOT trigger (no word boundary)", () => {
    expect(detectTrigger("mail me a@b.com", 15)).toBeNull()
  })
  test("caret inside an earlier word does not see a later @", () => {
    expect(detectTrigger("hello @x", 4)).toBeNull()
  })
  test("token ends at whitespace — caret after a completed mention does not re-trigger", () => {
    expect(detectTrigger("ask @general ", 13)).toBeNull()
  })
})

describe("triggerSignature / dismissal identity", () => {
  test("same token → same signature; typing changes it", () => {
    const t1 = "/re"
    const v1 = detectTrigger(t1, 3)!
    const t2 = "/rev"
    const v2 = detectTrigger(t2, 4)!
    expect(triggerSignature(v1, t1)).not.toBe(triggerSignature(v2, t2))
    expect(triggerSignature(v1, t1)).toBe(triggerSignature(detectTrigger(t1, 3)!, t1))
  })
})

describe("applyMention", () => {
  test("replaces the @token and appends a space, caret lands after it", () => {
    const v = detectTrigger("ask @ge to check", 7)! // token [4,7)
    const r = applyMention("ask @ge to check", v, "@general")
    expect(r.text).toBe("ask @general  to check")
    expect(r.caret).toBe(4 + "@general".length + 1)
  })
})

describe("buildMentionParts", () => {
  const ws = "/Users/me/proj"
  test("agent part carries source offsets (upstream shape)", () => {
    const mentions: MentionPart[] = [{ type: "agent", name: "general", content: "@general" }]
    const parts = buildMentionParts("do it @general now", ws, mentions) as any[]
    expect(parts).toHaveLength(1)
    expect(parts[0]).toEqual({
      type: "agent",
      name: "general",
      source: { value: "@general", start: 6, end: 14 },
    })
  })
  test("file part gets an absolute file:// url + filename", () => {
    const mentions: MentionPart[] = [{ type: "file", path: "src/a b.ts", content: "@src/a b.ts" }]
    const parts = buildMentionParts("see @src/a b.ts", ws, mentions) as any[]
    expect(parts[0].type).toBe("file")
    expect(parts[0].url).toBe("file:///Users/me/proj/src/a%20b.ts")
    expect(parts[0].filename).toBe("a b.ts")
    expect(parts[0].mime).toBe("text/plain")
  })
  test("path with # / ? is fully encoded (per-segment, not encodeURI)", () => {
    const mentions: MentionPart[] = [{ type: "file", path: "docs/a#b?c.md", content: "@docs/a#b?c.md" }]
    const parts = buildMentionParts("see @docs/a#b?c.md", ws, mentions) as any[]
    expect(parts[0].url).toBe("file:///Users/me/proj/docs/a%23b%3Fc.md")
  })
  test("mention edited out of the text sends NO part", () => {
    const mentions: MentionPart[] = [{ type: "agent", name: "general", content: "@general" }]
    expect(buildMentionParts("do it yourself", ws, mentions)).toHaveLength(0)
  })
})

describe("buildPromptInput — v2 durable 队列的 PromptInput 载荷(REQ-125 C7,端到端语义)", () => {
  test("附件走 data: uri;文件 mention 不上送 file://(路径留正文);agent mention = 元数据 + v1 同文引导语", () => {
    const original = "看 @src/a b.ts 交给 @general"
    const payload = buildPromptInput({
      text: original,
      mentions: [
        { type: "file", path: "src/a b.ts", content: "@src/a b.ts" },
        { type: "agent", name: "general", content: "@general" },
      ],
      attachments: [{ url: "data:image/png;base64,AAAA", name: "shot.png" }],
    })
    // 文件 mention 不产生 files 条目:v2 媒体管线只接受 data: 载荷,file:// 会在 admission
    // 后被 provider 整回合拒绝;路径引用保留在正文由引擎工具读取。
    expect(payload.files).toEqual([{ uri: "data:image/png;base64,AAAA", name: "shot.png" }])
    // agent mention:元数据(source 偏移指向原文)+ v1 materialization 同文引导语接续正文,
    // task/subagent 调用语义不静默丢失。
    expect(payload.agents).toEqual([
      { name: "general", source: { start: original.indexOf("@general"), end: original.length, text: "@general" } },
    ])
    expect(payload.text).toBe(
      `${original}\n\nUse the above message and context to generate a prompt and call the task tool with subagent: general`,
    )
  })
  test("被编辑掉的 mention 不入载荷;空集合字段整体省略,正文不追加引导语", () => {
    const payload = buildPromptInput({
      text: "plain send",
      mentions: [{ type: "agent", name: "general", content: "@general" }],
      attachments: [],
    })
    expect(payload).toEqual({ text: "plain send" })
  })
})

// ── REQ-066 斜杠菜单卫生:治理过滤(T1)+ 来源归类(T2)────────────────────────────
describe("filterBuiltinDenied — 治理禁用项不进菜单(REQ-066 T1)", () => {
  const cmds = [
    { name: "customize-opencode", source: "command", description: "(已禁用)该技能已在 alpha 治理中禁用" }, // 占位覆盖形态
    { name: "graphify", source: "skill" },
    { name: "deploy", source: "command" },
  ]
  test("deny 的名字两种形态都隐藏:占位 command 源 + skill 源", () => {
    const denied = new Set(["customize-opencode", "graphify"])
    expect(filterBuiltinDenied(cmds, denied).map((c) => c.name)).toEqual(["deploy"])
  })
  test("解禁(空 deny 集)→ 全部可见 —— 判定依据是治理真源,不是文案前缀", () => {
    expect(filterBuiltinDenied(cmds, new Set()).map((c) => c.name)).toEqual([
      "customize-opencode",
      "graphify",
      "deploy",
    ])
  })
})

describe("commandOrigin — 来源归类(REQ-066 T2)", () => {
  const none: ReadonlySet<string> = new Set()
  test("引擎内置按名字判(source 恒为 command,同名覆盖不改变内置身份)", () => {
    expect(commandOrigin({ name: "init", source: "command" }, none)).toBe("builtin")
    expect(commandOrigin({ name: "review", source: "command" }, none)).toBe("builtin")
  })
  test("skill 源 = 技能;在 receipts 导入集内 = 导入", () => {
    expect(commandOrigin({ name: "graphify", source: "skill" }, none)).toBe("skill")
    expect(commandOrigin({ name: "graphify", source: "skill" }, new Set(["graphify"]))).toBe("imported")
  })
  test("mcp 源 = MCP;config/文件命令(含 source 缺省的旧引擎)= 项目", () => {
    expect(commandOrigin({ name: "context7-docs", source: "mcp" }, none)).toBe("mcp")
    expect(commandOrigin({ name: "deploy", source: "command" }, none)).toBe("project")
    expect(commandOrigin({ name: "legacy" }, none)).toBe("project")
  })
  test("导入集只对 skill 源生效(同名 config 命令不误标导入)", () => {
    expect(commandOrigin({ name: "deploy", source: "command" }, new Set(["deploy"]))).toBe("project")
  })
  test("五类都有中文标签", () => {
    for (const k of ["builtin", "skill", "project", "mcp", "imported"] as const)
      expect(COMMAND_ORIGIN_LABEL[k].length).toBeGreaterThan(0)
  })
})

// ── REQ-072:分组 / 来源四档 / 中文映射 / 搜索排序 ─────────────────────────────
const entry = (trigger: string, origin: CommandOrigin, description?: string, title?: string) => ({
  trigger,
  origin,
  description,
  title,
})

describe("slashSection / sourceTag — 类型分节 × 归属四档(拍板①②)", () => {
  const factory: ReadonlySet<string> = new Set(["codepuppy-workspace", "skill-creator"])
  test("分节:builtin/mcp/project 各归其节,skill 与 imported 同入「技能」", () => {
    expect(slashSection("builtin")).toBe("builtin")
    expect(slashSection("mcp")).toBe("mcp")
    expect(slashSection("project")).toBe("project")
    expect(slashSection("skill")).toBe("skill")
    expect(slashSection("imported")).toBe("skill")
  })
  test("归属:出厂技能在「技能」节但签「内置」;自装/导入 = 个人", () => {
    expect(sourceTag("skill", "codepuppy-workspace", factory)).toBe("内置")
    expect(sourceTag("skill", "wrangler", factory)).toBe("个人")
    expect(sourceTag("imported", "graphify", factory)).toBe("个人")
    expect(sourceTag("builtin", "init", factory)).toBe("内置")
    expect(sourceTag("mcp", "context7", factory)).toBe("MCP")
    expect(sourceTag("project", "deploy", factory)).toBe("项目")
  })
})

describe("displayDescription — 中文映射只覆盖出厂/内置,外来如实原文(拍板③)", () => {
  test("#1513: customize-codepuppy has the bundled description and matches slash search", () => {
    const item = entry("customize-codepuppy", "skill")
    expect(displayDescription(item)).toBe("配置与定制 Code Puppy（连接器 / 技能 / 治理）")
    expect(buildSlashList([item], "customize-code").flat.map((e) => e.trigger)).toEqual(["customize-codepuppy"])
  })
  test("映射命中 → 中文;未命中 → 原描述;都没有 → title 兜底", () => {
    expect(displayDescription(entry("init", "builtin", "guided AGENTS.md setup"))).toContain("初始化")
    expect(displayDescription(entry("wrangler", "skill", "Cloudflare Workers CLI"))).toBe("Cloudflare Workers CLI")
    expect(displayDescription(entry("bare", "project", undefined, "Bare Title"))).toBe("Bare Title")
  })
})

describe("rankSlashMatch — 前缀 > 名称包含 > 简介命中(根因③)", () => {
  test("等级次序与不中", () => {
    expect(rankSlashMatch(entry("wrangler", "skill"), "wr")).toBe(0)
    expect(rankSlashMatch(entry("web-wrangler", "skill"), "wr")).toBe(1)
    expect(rankSlashMatch(entry("deploy", "skill", "wrangler deploy helper"), "wr")).toBe(2)
    expect(rankSlashMatch(entry("other", "skill", "nothing"), "wr")).toBe(-1)
  })
  test("中文查询命中映射后的中文简介(搜「审查」能找到 /review)", () => {
    expect(rankSlashMatch(entry("review", "builtin", "review changes"), "审查")).toBe(2)
  })
  test("空查询全命中(等级 0)", () => {
    expect(rankSlashMatch(entry("anything", "project"), "")).toBe(0)
  })
})

describe("buildSlashList — 无查询分节字母序 / 有查询跨节合并 / 全量不截断(根因②)", () => {
  const entries = [
    entry("review", "builtin"),
    entry("init", "builtin"),
    entry("wrangler", "skill"),
    entry("codepuppy-workspace", "skill"),
    entry("deploy", "project"),
    entry("context7", "mcp"),
  ]
  test("无查询:节序 内置→技能→项目→MCP,节内字母序,flat = 节序拼接", () => {
    const { flat, groups } = buildSlashList(entries, "")
    expect(groups.map((g) => g.section)).toEqual(["builtin", "skill", "project", "mcp"])
    expect(groups[0].items.map((e) => e.trigger)).toEqual(["init", "review"])
    expect(groups[1].items.map((e) => e.trigger)).toEqual(["codepuppy-workspace", "wrangler"])
    expect(flat.map((e) => e.trigger)).toEqual(["init", "review", "codepuppy-workspace", "wrangler", "deploy", "context7"])
  })
  test("有查询:groups 清空、跨节按命中等级合并(前缀在前)", () => {
    const { flat, groups } = buildSlashList([...entries, entry("workspace-tool", "skill", "wrangler helper")], "wr")
    expect(groups).toEqual([])
    expect(flat.map((e) => e.trigger)).toEqual(["wrangler", "workspace-tool"]) // 0 级 < 2 级
  })
  test("全量:超过 12 条也一条不丢(旧 slice(0,12) 根因回归锁)", () => {
    const many = Array.from({ length: 30 }, (_, i) => entry(`skill-${String(i).padStart(2, "0")}`, "skill" as const))
    expect(buildSlashList(many, "").flat).toHaveLength(30)
    expect(buildSlashList(many, "skill").flat).toHaveLength(30) // 搜索态同样不截断
    expect(buildSlashList(many, "skill-2").flat.map((e) => e.trigger)).toEqual(
      Array.from({ length: 10 }, (_, i) => `skill-2${i}`),
    )
  })
  test("空集不产节;无命中返回空 flat(空态由 UI 呈现,不闪没)", () => {
    expect(buildSlashList([], "").groups).toEqual([])
    expect(buildSlashList(entries, "zzz").flat).toEqual([])
  })
})

// ── REQ-073:统一装配弹窗分节构建 ────────────────────────────────────────────
import { buildAssembleRows, SUBAGENT_DESC_ZH } from "./composer-autocomplete-core"

describe("buildAssembleRows — 装配弹窗(添加/AGENT/文件/扩展)", () => {
  const base = {
    query: "",
    planOn: false,
    agentLocked: false,
    activeMode: null as string | null,
    subAgents: [
      { name: "general", description: "General-purpose agent for researching complex questions" },
      { name: "explore", description: "Fast agent specialized for exploring codebases" },
      { name: "code-reviewer", description: "Reviews code for quality issues" },
    ],
    primaries: [] as string[],
    files: [] as string[],
    scope: "at" as "plus" | "files" | "at",
  }

  test("界面优化 BR-04:「+」菜单只有 添加附件 / 计划模式 / 助手 —— 文件、扩展、终端行都不在(托盘与右栏接手)", () => {
    const plus = buildAssembleRows({ ...base, scope: "plus", terminal: true, changedFiles: ["src/a.ts"] })
    expect(plus.groups.map((g) => g.label)).toEqual(["添加", "AGENT"])
    expect(plus.groups[0].rows.map((r) => (r.kind === "action" ? r.id : ""))).toEqual(["attach", "plan"])
    expect(plus.flat.some((r) => r.kind === "file")).toBe(false)
    expect(plus.flat.some((r) => r.kind === "action" && (r.id === "terminal" || r.id === "ext-market"))).toBe(false)
  })

  test("界面优化 BR-04:托盘「文件」= 只有文件一节(零查询钉 git 变更文件,与原「+」菜单的文件节同源)", () => {
    const files = buildAssembleRows({ ...base, scope: "files", changedFiles: ["src/a.ts"] })
    expect(files.groups.map((g) => g.label)).toEqual(["文件"])
    expect(files.flat.map((r) => (r.kind === "file" ? r.path : ""))).toEqual(["src/a.ts"])
  })

  test("home 默认:添加(附件+计划,无终端死行)+ AGENT + 文件提示 + 扩展单行;flat 不含提示行", () => {
    const { groups, flat } = buildAssembleRows(base)
    expect(groups.map((g) => g.label)).toEqual(["添加", "AGENT", "文件", "扩展"])
    expect(groups[0].rows.map((r) => (r.kind === "action" ? r.id : ""))).toEqual(["attach", "plan"])
    expect(groups[2].rows).toEqual([]) // 无查询无变更文件 = 提示行,不产可选行
    expect(groups[2].hint).toContain("搜索项目文件")
    expect(flat).toHaveLength(2 + 3 + 1) // 动作2 + agent3 + 扩展1
  })

  test("REQ-078 T1 诚实化:终端行仅 terminal 表面出现,文案不再许诺「带进上下文」;附件行文案如实", () => {
    expect(buildAssembleRows(base).flat.some((r) => r.kind === "action" && r.id === "terminal")).toBe(false)
    const sess = buildAssembleRows({ ...base, terminal: true })
    expect(sess.groups[0].rows.map((r) => (r.kind === "action" ? r.id : ""))).toEqual(["attach", "terminal", "plan"])
    const term = sess.groups[0].rows.find((r) => r.kind === "action" && r.id === "terminal")
    expect(term && term.kind === "action" ? term.label : "").toBe("打开终端")
    expect(term && term.kind === "action" ? term.desc : "").toContain("输出不会自动进入上下文")
    const att = sess.groups[0].rows.find((r) => r.kind === "action" && r.id === "attach")
    expect(att && att.kind === "action" ? att.desc : "").toContain("图片 / PDF")
  })

  test("REQ-078 T3:零查询钉 git 变更文件(进 flat 可键盘选);有查询让位搜索结果", () => {
    const pinned = buildAssembleRows({ ...base, changedFiles: ["src/a.ts", "docs/b.md"] })
    const fileGroup = pinned.groups.find((g) => g.label === "文件")
    expect(fileGroup?.rows.map((r) => (r.kind === "file" ? r.path : ""))).toEqual(["src/a.ts", "docs/b.md"])
    expect(fileGroup?.hint).toContain("git 变更文件")
    expect(pinned.flat.filter((r) => r.kind === "file")).toHaveLength(2)
    const searched = buildAssembleRows({ ...base, changedFiles: ["src/a.ts"], query: "composer", files: ["src/codepuppy-composer.tsx"] })
    expect(searched.flat.filter((r) => r.kind === "file").map((r) => (r.kind === "file" ? r.path : ""))).toEqual([
      "src/codepuppy-composer.tsx",
    ])
  })

  test("计划模式行随 planOn 变文案;权限档压 agent 时(readonly / ask,#1413)禁用并退出 flat(可见不可选)", () => {
    const on = buildAssembleRows({ ...base, planOn: true })
    const planRow = on.groups[0].rows.find((r) => r.kind === "action" && r.id === "plan")
    expect(planRow && planRow.kind === "action" ? planRow.label : "").toBe("关闭计划模式")
    const ro = buildAssembleRows({ ...base, agentLocked: true })
    const roPlan = ro.groups[0].rows.find((r) => r.kind === "action" && r.id === "plan")
    expect(roPlan && roPlan.kind === "action" ? roPlan.disabled : "").toContain("权限档")
    expect(ro.flat.some((r) => r.kind === "action" && r.id === "plan")).toBe(false) // 不进键盘序
    expect(ro.groups[0].rows.some((r) => r.kind === "action" && r.id === "plan")).toBe(true) // 仍可见
  })

  test("内置子 agent 中文降噪 + 内置签;未知 agent 如实原文 + 个人签(拍板⑦)", () => {
    const { groups } = buildAssembleRows(base)
    const ag = groups[1].rows.filter((r) => r.kind === "agent")
    const general = ag.find((r) => r.kind === "agent" && r.name === "general")
    expect(general && general.kind === "agent" ? general.desc : "").toBe(SUBAGENT_DESC_ZH.general)
    expect(general && general.kind === "agent" ? general.tag : "").toBe("内置")
    const reviewer = ag.find((r) => r.kind === "agent" && r.name === "code-reviewer")
    expect(reviewer && reviewer.kind === "agent" ? reviewer.desc : "").toBe("Reviews code for quality issues")
    expect(reviewer && reviewer.kind === "agent" ? reviewer.tag : "").toBe("个人")
  })

  test("第三方主档动态成模式项(拍板⑤);无则不出现", () => {
    const none = buildAssembleRows(base)
    expect(none.flat.some((r) => r.kind === "mode")).toBe(false)
    const withMode = buildAssembleRows({ ...base, primaries: ["architect"], activeMode: "architect" })
    const mode = withMode.groups[0].rows.find((r) => r.kind === "mode")
    expect(mode && mode.kind === "mode" ? mode.id : "").toBe("architect")
    expect(mode && mode.kind === "mode" ? mode.on : false).toBe(true)
  })

  test("查询跨节过滤(名称+简介,中文可搜);文件只在有查询时成行", () => {
    const q1 = buildAssembleRows({ ...base, query: "探索" })
    expect(q1.flat.map((r) => (r.kind === "agent" ? r.name : ""))).toContain("explore")
    expect(q1.flat.some((r) => r.kind === "action" && r.id === "attach")).toBe(false)
    const q2 = buildAssembleRows({ ...base, query: "composer", files: ["src/codepuppy-composer.tsx", "docs/a.md"] })
    expect(q2.flat.filter((r) => r.kind === "file")).toHaveLength(1)
    expect(q2.groups.some((g) => g.label === "文件" && g.rows.length === 1)).toBe(true)
  })
})

// I-02: red if the `@` list stops offering connected MCP servers' resources and templates, or offers them in `+`.
import { isUriTemplate, MCP_RESOURCE_ROWS, mcpResourceMention } from "./composer-autocomplete-core"
describe("buildAssembleRows — MCP 资源节(I-02)", () => {
  const base = { query: "", planOn: false, agentLocked: false, activeMode: null, subAgents: [], primaries: [], files: [], scope: "at" as const }
  const resources = [
    { server: "docs", name: "guide", uri: "docs://guide" },
    { server: "docs", name: "record", uri: "docs://records/{id}" },
    { server: "crm", name: "accounts", uri: "crm://accounts" },
  ]
  test("@ 列表在文件之后、扩展之前列出资源与模板;查询按名称 / URI / 服务过滤", () => {
    const { groups, flat } = buildAssembleRows({ ...base, resources })
    expect(groups.map((g) => g.label)).toEqual(["添加", "文件", "MCP 资源", "扩展"])
    expect(flat.filter((r) => r.kind === "resource")).toEqual([
      { kind: "resource", server: "docs", name: "guide", uri: "docs://guide", template: false },
      { kind: "resource", server: "docs", name: "record", uri: "docs://records/{id}", template: true },
      { kind: "resource", server: "crm", name: "accounts", uri: "crm://accounts", template: false },
    ])
    expect(buildAssembleRows({ ...base, resources, query: "crm" }).flat.filter((r) => r.kind === "resource").map((r) => r.kind === "resource" && r.name)).toEqual(["accounts"])
    expect(buildAssembleRows({ ...base, resources, query: "records" }).flat.filter((r) => r.kind === "resource").map((r) => r.kind === "resource" && r.name)).toEqual(["record"])
  })
  test("「+」菜单与文件托盘不列资源;没有资源就没有这一节;最多列 MCP_RESOURCE_ROWS 条", () => {
    for (const scope of ["plus", "files"] as const) expect(buildAssembleRows({ ...base, resources, scope }).flat.some((r) => r.kind === "resource")).toBe(false)
    expect(buildAssembleRows(base).groups.some((g) => g.label === "MCP 资源")).toBe(false)
    const many = Array.from({ length: MCP_RESOURCE_ROWS + 5 }, (_, i) => ({ server: "docs", name: `r${i}`, uri: `docs://r${i}` }))
    expect(buildAssembleRows({ ...base, resources: many }).flat.filter((r) => r.kind === "resource")).toHaveLength(MCP_RESOURCE_ROWS)
  })
  test("插入的引用 = @服务:URI(与适配器的资源键同形);模板按 RFC 6570 的花括号认", () => {
    expect(mcpResourceMention({ server: "docs", uri: "docs://guide" })).toBe("@docs:docs://guide")
    expect(isUriTemplate("docs://records/{id}")).toBe(true)
    expect(isUriTemplate("file:///a/b.md")).toBe(false)
    expect(isUriTemplate("docs://{}")).toBe(false)
  })
})
