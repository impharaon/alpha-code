import { timelineAttachmentsOf } from "./timeline-attachments"
import { egressDenialCopy } from "../net-failure-copy"
import { t } from "../../i18n"
import { describe, expect, test } from "bun:test"
import type { AssistantMessage, FilePart, Message, Part, ReasoningPart, TextPart, ToolPart, UserMessage } from "../../../shared/engine-types"
import {
  artifactLinksOf,
  boundedText,
  cloudImageOf,
  cloudImageViewOf,
  commentOf,
  footnoteOf,
  formatTurnElapsed,
  MARKDOWN_MAX_CHARS,
  MENTION_LABEL_MAX_CHARS,
  projectTimelineRows,
  REASONING_MAX_CHARS,
  REASONING_SUMMARY_MAX_CHARS,
  reasoningSummary,
  reuseTimelineRows,
  RETRY_MESSAGE_MAX_CHARS,
  reviewPathOf,
  formatTokenCount,
  segmentUserText,
  type TimelineRow,
  SLASH_ARGUMENTS_MAX_CHARS,
  SLASH_COMMAND_MAX_CHARS,
  slashOriginForTurn,
  TURN_DIFF_FILES_MAX,
  turnDiffsOf,
  turnErrorOf,
  retryInputOf,
  TURN_ERROR_MAX_CHARS,
  USER_TEXT_MAX_CHARS,
} from "./timeline-model"
import { PROJECT_HIDDEN_DIR } from "../../../../../ext/host/shared/project-hidden-dir"

describe("#863 reasoning 折叠头安全摘要", () => {
  test("只提取显式标题并清理展示标记；普通正文不猜摘要", () => {
    expect(reasoningSummary("## 规划 `README` 探查顺序\n\n先列目录")).toBe("规划 README 探查顺序")
    expect(reasoningSummary("<h3>核对 <em>配置</em></h3>\n正文")).toBe("核对 配置")
    expect(reasoningSummary("**归纳 [风险](https://example.com)**\n\n正文")).toBe("归纳 风险")
    expect(reasoningSummary("先列目录看结构,再读 README 抓事实。")).toBeUndefined()
  })

  test("不从普通正文中段回溯 Markdown 标记，也不把有歧义的 setext 形态当摘要", () => {
    expect(reasoningSummary("先核对认证流。\n**用户 API key 是 sk-live-example**\n再轮换密钥。")).toBeUndefined()
    expect(reasoningSummary("先重新考虑计划。\n\n# 内部步骤 4\n继续正文")).toBeUndefined()
    expect(reasoningSummary("客户记录里有敏感字段。\n---\n继续正文")).toBeUndefined()
  })

  test("标题在进入常显折叠头前有硬上限", () => {
    expect(reasoningSummary(`# ${"摘".repeat(REASONING_SUMMARY_MAX_CHARS + 20)}`)).toHaveLength(
      REASONING_SUMMARY_MAX_CHARS,
    )
    expect(reasoningSummary(`${"内".repeat(REASONING_MAX_CHARS)}\n# 预算外标题`)).toBeUndefined()
  })
})

function userMsg(id: string, created: number, over: Partial<UserMessage> = {}): UserMessage {
  return {
    id,
    sessionID: "ses_1",
    role: "user",
    time: { created },
    agent: "build",
    model: { providerID: "deepseek", modelID: "deepseek-reasoner" },
    ...over,
  }
}

function assistantMsg(id: string, parentID: string, over: Partial<AssistantMessage> = {}): AssistantMessage {
  return {
    id,
    sessionID: "ses_1",
    role: "assistant",
    time: { created: 10, completed: 20 },
    parentID,
    modelID: "deepseek-reasoner",
    providerID: "deepseek",
    mode: "build",
    agent: "build",
    path: { cwd: "/tmp", root: "/tmp" },
    cost: 0,
    tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } },
    ...over,
  }
}

function textPart(id: string, messageID: string, text: string, over: Partial<TextPart> = {}): TextPart {
  return { id, sessionID: "ses_1", messageID, type: "text", text, ...over }
}

function reasoningPart(id: string, messageID: string, text: string, over: Partial<ReasoningPart> = {}): ReasoningPart {
  return { id, sessionID: "ses_1", messageID, type: "reasoning", text, time: { start: 0, end: 6000 }, ...over }
}

function toolPart(id: string, messageID: string, tool: string, over: Partial<ToolPart> = {}): ToolPart {
  return {
    id,
    sessionID: "ses_1",
    messageID,
    type: "tool",
    callID: `call_${id}`,
    tool,
    state: { status: "completed", input: {}, output: "", title: tool, metadata: {}, time: { start: 0, end: 1 } },
    ...over,
  }
}

/** 有效的宿主内建 display 快照(identity 分派闸的正向输入;#587 媒体行同闸)。 */
function builtinDisplay(name: string) {
  return { identity: { source: "builtin", origin: "", name }, technicalId: name, authority: { kind: "not-asserted" } }
}

function filePart(id: string, messageID: string, over: Partial<FilePart> = {}): FilePart {
  return {
    id,
    sessionID: "ses_1",
    messageID,
    type: "file",
    mime: "image/png",
    filename: "screenshot.png",
    url: "data:image/png;base64,xxxx",
    ...over,
  }
}

/** `#1473`:工具调用住在 process 行的步骤里。 */
function processOf(rows: readonly TimelineRow[]) {
  const row = rows.find((candidate) => candidate.kind === "process")
  if (!row || row.kind !== "process") throw new Error("expected process row")
  return row
}

function toolStepsOf(rows: readonly TimelineRow[]) {
  return rows.flatMap((row) =>
    row.kind === "process" ? row.steps.flatMap((step) => (step.kind === "tool" ? [step] : [])) : [],
  )
}

function project(
  messages: Message[],
  parts: Record<string, Part[]>,
  status = "idle",
  retry?: { attempt: number; message: string; netLayer?: "connect-timeout" },
) {
  return projectTimelineRows({ messages, partsOf: (id) => parts[id] ?? [], status, retry })
}

describe("#2018 AC-01 发送即上屏:刚发出的那一回合 0 ms 就开始,上一回合不被重新点亮", () => {
  // 上一回合做过一步工具调用,所以它有自己的工作过程行(已完成)。
  const previous = () => ({
    messages: [userMsg("msg_u1", 1000), assistantMsg("msg_a1", "msg_u1")] as Message[],
    parts: {
      msg_u1: [textPart("prt_u1", "msg_u1", "第一问")],
      msg_a1: [toolPart("prt_o1", "msg_a1", "bash"), textPart("prt_t1", "msg_a1", "答完了")],
    } as Record<string, Part[]>,
  })
  const processRows = (rows: readonly TimelineRow[]) =>
    rows.flatMap((row) => (row.kind === "process" ? [{ user: row.userMessageID, active: row.active, startedAt: row.startedAt }] : []))

  test("引擎状态还是 idle:刚发出的那条已有活跃工作过程(计时从它的创建时刻起),不出空回合行", () => {
    const { messages, parts } = previous()
    const rows = projectTimelineRows({
      messages: [...messages, userMsg("msg_u2", 5000)],
      partsOf: (id) => ({ ...parts, msg_u2: [textPart("prt_u2", "msg_u2", "第二问")] })[id] ?? [],
      status: "idle",
      optimistic: new Set(["msg_u2"]),
    })
    expect(processRows(rows)).toEqual([
      { user: "msg_u1", active: false, startedAt: 1000 },
      { user: "msg_u2", active: true, startedAt: 5000 },
    ])
    expect(rows.some((row) => row.kind === "divider" && row.label === "emptyTurn")).toBe(false)
  })

  test("状态先变 busy、引擎的新用户消息还没到:刚发出的那条在屏上 ⇒ 上一回合保持已完成;对照:没有它时上一回合被重新点亮", () => {
    const { messages, parts } = previous()
    const staged = projectTimelineRows({
      messages: [...messages, userMsg("msg_u2", 5000)],
      partsOf: (id) => ({ ...parts, msg_u2: [textPart("prt_u2", "msg_u2", "第二问")] })[id] ?? [],
      status: "busy",
      optimistic: new Set(["msg_u2"]),
    })
    expect(processRows(staged).map((row) => [row.user, row.active])).toEqual([["msg_u1", false], ["msg_u2", true]])
    const bare = projectTimelineRows({ messages, partsOf: (id) => parts[id] ?? [], status: "busy" })
    expect(processRows(bare).map((row) => [row.user, row.active])).toEqual([["msg_u1", true]])
  })

  test("这一回合已有助手消息(引擎接手了)或它不是最后一条:optimistic 不再让它算作在跑", () => {
    const { messages, parts } = previous()
    const rows = projectTimelineRows({ messages, partsOf: (id) => parts[id] ?? [], status: "idle", optimistic: new Set(["msg_u1"]) })
    expect(processRows(rows)).toEqual([{ user: "msg_u1", active: false, startedAt: 1000 }])
  })
})

describe("REQ-125 C5 行模型投影:消息 → 行", () => {
  test("完整回合投影为 用户气泡 → 工作过程 → 回答(最后一段过渡话提为回答),首回合无分隔", () => {
    const rows = project([userMsg("msg_u1", 1000), assistantMsg("msg_a1", "msg_u1")], {
      msg_u1: [textPart("prt_u1", "msg_u1", "检查仓库结构")],
      msg_a1: [
        reasoningPart("prt_r1", "msg_a1", "先列目录看结构"),
        textPart("prt_t1", "msg_a1", "**发现**:结构完好"),
        toolPart("prt_o1", "msg_a1", "bash"),
      ],
    })

    expect(rows.map((row) => row.kind)).toEqual(["user", "process", "markdown", "footnote"])
    expect(rows.map((row) => row.key)).toEqual(["user:msg_u1", "process:msg_u1", "md:prt_t1", "footnote:msg_u1"])
    const process = processOf(rows)
    expect(process.steps.map((step) => step.kind)).toEqual(["reasoning", "tool"])
    expect(toolStepsOf(rows)[0]!.parts[0]!.tool).toBe("bash")
  })

  test("第二回合前插入带时间戳的回合分隔", () => {
    const rows = project([userMsg("msg_u1", 1000), userMsg("msg_u2", 2000)], {
      msg_u1: [textPart("prt_u1", "msg_u1", "第一问")],
      msg_u2: [textPart("prt_u2", "msg_u2", "第二问")],
    })

    expect(rows.map((row) => row.kind)).toEqual(["user", "turn", "user"])
    const turn = rows[1]!
    expect(turn.kind === "turn" && turn.createdAt).toBe(2000)
  })

  // #620:分隔行原来在气泡之前**无条件** push,于是 synthetic 续写(「继续生成」发出的那条)
  // 会留下一条孤零零的「新回合」。分隔行现在跟着气泡走;续写的助手输出照常渲染。
  test("回合里只有 synthetic 输入时:既无用户气泡,也不留分隔行,助手续写照常出行", () => {
    const rows = project(
      [
        userMsg("msg_u1", 3000),
        assistantMsg("msg_a1", "msg_u1"),
        userMsg("msg_u2", 4000),
        assistantMsg("msg_a2", "msg_u2"),
      ],
      {
        msg_u1: [textPart("prt_u1", "msg_u1", "把配置抽成常量")],
        msg_a1: [textPart("prt_t1", "msg_a1", "抽好了前一半")],
        msg_u2: [textPart("prt_u2", "msg_u2", "接着写", { synthetic: true })],
        msg_a2: [textPart("prt_t2", "msg_a2", "后一半也抽完了")],
      },
    )

    expect(rows.map((row) => row.kind)).toEqual(["user", "markdown", "footnote", "markdown", "footnote"])
    expect(rows.some((row) => row.kind === "turn")).toBe(false)
  })

  test("提及分段:file/agent part 的 source 区间切出高亮片段", () => {
    const text = "对照 README.md 核对,交给 @build 处理"
    const fileStart = text.indexOf("README.md")
    const agentStart = text.indexOf("@build")
    const rows = project([userMsg("msg_u1", 1000)], {
      msg_u1: [
        textPart("prt_u1", "msg_u1", text),
        filePart("prt_f1", "msg_u1", {
          url: "file:///tmp/README.md",
          source: {
            type: "file",
            path: "README.md",
            text: { value: "README.md", start: fileStart, end: fileStart + "README.md".length },
          },
        }),
        {
          id: "prt_g1",
          sessionID: "ses_1",
          messageID: "msg_u1",
          type: "agent",
          name: "build",
          source: { value: "@build", start: agentStart, end: agentStart + "@build".length },
        },
      ],
    })

    const user = rows[0]!
    if (user.kind !== "user") throw new Error("expected user row")
    expect(user.segments.map((segment) => [segment.kind ?? "text", segment.text])).toEqual([
      ["text", "对照 "],
      ["file", "README.md"],
      ["text", " 核对,交给 "],
      ["agent", "@build"],
      ["text", " 处理"],
    ])
  })

  test("附件卡:仅 data: URL 的 file part 成卡;内联引用不算附件", () => {
    const rows = project([userMsg("msg_u1", 1000)], {
      msg_u1: [
        textPart("prt_u1", "msg_u1", "看下这两个文件"),
        filePart("prt_f1", "msg_u1"),
        filePart("prt_f2", "msg_u1", { mime: "text/plain", filename: "notes.md", url: "data:text/plain;base64,eA==" }),
        filePart("prt_f3", "msg_u1", {
          url: "file:///tmp/README.md",
          source: { type: "file", path: "README.md", text: { value: "x", start: 0, end: 1 } },
        }),
      ],
    })

    const user = rows[0]!
    if (user.kind !== "user") throw new Error("expected user row")
    expect(user.attachments.map((attachment) => [attachment.name, attachment.media, attachment.label])).toEqual([
      ["screenshot.png", "image", "PNG"],
      ["notes.md", "file", "MD"],
    ])
  })

  test("内联评论卡:synthetic 评论 part 不进气泡文本,metadata 与字面 note 两种载体都解析", () => {
    const metaComment = textPart("prt_c1", "msg_u1", "ignored", {
      synthetic: true,
      metadata: {
        opencodeComment: { path: "button.css", comment: "焦点环别再隐藏", selection: { startLine: 42, endLine: 42 } },
      },
    })
    const noteComment = textPart(
      "prt_c2",
      "msg_u1",
      "The user made the following comment regarding lines 3 through 9 of app.tsx: 这段抽出去",
      { synthetic: true },
    )
    const rows = project([userMsg("msg_u1", 1000)], {
      msg_u1: [metaComment, noteComment, textPart("prt_u1", "msg_u1", "按评论改")],
    })

    const user = rows[0]!
    if (user.kind !== "user") throw new Error("expected user row")
    expect(user.text).toBe("按评论改")
    expect(user.comments).toEqual([
      { partID: "prt_c1", path: "button.css", comment: "焦点环别再隐藏", startLine: 42, endLine: 42 },
      { partID: "prt_c2", path: "app.tsx", comment: "这段抽出去", startLine: 3, endLine: 9 },
    ])
    expect(commentOf(textPart("prt_x", "msg_u1", "普通文本"))).toBeUndefined()
  })

  test("流式:busy + 未完成回复 → 末段文本 streaming,推理块未收尾 streaming", () => {
    const streamingReason = reasoningPart("prt_r1", "msg_a1", "推理中", { time: { start: 0 } })
    const rows = project(
      [userMsg("msg_u1", 1000), assistantMsg("msg_a1", "msg_u1", { time: { created: 10 } })],
      {
        msg_u1: [textPart("prt_u1", "msg_u1", "开始")],
        msg_a1: [streamingReason, textPart("prt_t1", "msg_a1", "正在生成的回答")],
      },
      "busy",
    )

    const reasoning = processOf(rows).steps[0]!
    const markdown = rows[2]!
    expect(reasoning.kind === "reasoning" && reasoning.streaming).toBe(true)
    expect(markdown.kind === "markdown" && markdown.streaming).toBe(true)

    const idleRows = project(
      [userMsg("msg_u1", 1000), assistantMsg("msg_a1", "msg_u1")],
      { msg_u1: [textPart("prt_u1", "msg_u1", "开始")], msg_a1: [textPart("prt_t1", "msg_a1", "完成的回答")] },
      "idle",
    )
    const settled = idleRows[1]!
    expect(settled.kind === "markdown" && settled.streaming).toBe(false)
  })

  // `#1399` 回合脚行的核心判断(一轮在跑时,时间线里要有一个从头到尾都在的元素)由 `#1474` 的工作过程继承:
  // 脚行并入工作过程的实时标题,工作过程在回合开始即出现、与回合同寿命。五个子状态里它都在,且
  // 自动重试不再另挂一张卡(重试写进同一个标题)。
  test("#1474 工作过程与回合同寿命:首个 part 未到 / 正文流式 / 推理中 / 工具执行中 / 自动重试,行都在", () => {
    const user = userMsg("msg_u1", 1000)
    const userParts = { msg_u1: [textPart("prt_u1", "msg_u1", "开始")] }
    const streaming = assistantMsg("msg_a1", "msg_u1", { time: { created: 1010 } })

    const first = project([user], userParts, "busy")
    expect(first.map((row) => row.kind)).toEqual(["user", "process"])
    expect(first[1]).toMatchObject({
      kind: "process",
      key: "process:msg_u1",
      userMessageID: "msg_u1",
      steps: [],
      active: true,
      startedAt: 1000,
      answering: false,
    })
    expect("retry" in first[1]!).toBe(false)

    // 纯文字回答:工作过程在回答之前,回答一开始输出就标 answering(视图据此收成一行)。
    const text = project([user, streaming], { ...userParts, msg_a1: [textPart("prt_t1", "msg_a1", "输出")] }, "busy")
    expect(text.map((row) => row.kind)).toEqual(["user", "process", "markdown"])
    expect(text[1]).toMatchObject({ kind: "process", active: true, answering: true })

    const reasoning = project(
      [user, streaming],
      { ...userParts, msg_a1: [reasoningPart("prt_r1", "msg_a1", "先想想", { time: { start: 0 } })] },
      "busy",
    )
    expect(reasoning.map((row) => row.kind)).toEqual(["user", "process"])
    expect(reasoning[1]).toMatchObject({ answering: false })

    const tool = project(
      [user, streaming],
      {
        ...userParts,
        msg_a1: [
          toolPart("prt_o1", "msg_a1", "bash", {
            state: { status: "running", input: {}, title: "bash", time: { start: 0 } },
          }),
        ],
      },
      "busy",
    )
    expect(tool.map((row) => row.kind)).toEqual(["user", "process"])

    const retry = project([user, streaming], { ...userParts, msg_a1: [textPart("prt_t1", "msg_a1", "输出")] }, "retry", {
      attempt: 2,
      message: "限流",
    })
    expect(retry.map((row) => row.kind)).toEqual(["user", "process", "markdown"])
    expect(retry[1]).toMatchObject({ kind: "process", active: true, retry: { attempt: 2, message: "限流" } })
    // 对照臂:旧的回合脚行与重试行类型在任何活跃子状态里都不再出现。
    for (const rows of [first, text, reasoning, tool, retry])
      expect(rows.some((row) => ["turnfoot", "retry", "thinking"].includes(row.kind as string))).toBe(false)
  })

  test("#1474 回合进行中:工具之前的文字是过渡话,不被提为回答(否则工具还在跑时工作过程就被误判为回答已开始)", () => {
    const user = userMsg("msg_u1", 1000)
    const parts = {
      msg_u1: [textPart("prt_u1", "msg_u1", "开始")],
      msg_a1: [
        textPart("prt_s1", "msg_a1", "我先搜一下"),
        toolPart("prt_o1", "msg_a1", "bash", {
          state: { status: "running", input: {}, title: "bash", time: { start: 0 } },
        }),
      ],
    }
    const live = project([user, assistantMsg("msg_a1", "msg_u1", { time: { created: 1010 } })], parts, "busy")
    expect(live.map((row) => row.kind)).toEqual(["user", "process"])
    const process = live[1]!
    if (process.kind !== "process") throw new Error("expected process")
    expect(process.answering).toBe(false)
    expect(process.steps.map((step) => step.kind)).toEqual(["say", "tool"])

    // 回答开始输出(最后一次工具之后有文字)⇒ answering;之后又调工具 ⇒ 那段文字改判为过渡话、answering 回落。
    const done = toolPart("prt_o1", "msg_a1", "bash")
    const answered = project(
      [user, assistantMsg("msg_a1", "msg_u1", { time: { created: 1010 } })],
      { ...parts, msg_a1: [done, textPart("prt_a1", "msg_a1", "结论")] },
      "busy",
    )
    expect(answered.map((row) => row.kind)).toEqual(["user", "process", "markdown"])
    expect(answered[1]).toMatchObject({ answering: true })
    const again = project(
      [user, assistantMsg("msg_a1", "msg_u1", { time: { created: 1010 } })],
      {
        ...parts,
        msg_a1: [
          done,
          textPart("prt_a1", "msg_a1", "结论"),
          toolPart("prt_o2", "msg_a1", "bash", {
            state: { status: "running", input: {}, title: "bash", time: { start: 0 } },
          }),
        ],
      },
      "busy",
    )
    expect(again.map((row) => row.kind)).toEqual(["user", "process"])
    expect(again[1]).toMatchObject({ answering: false })
    const moved = again[1]!
    if (moved.kind !== "process") throw new Error("expected process")
    expect(moved.steps.map((step) => (step.kind === "say" ? `say:${step.part.id}` : step.kind))).toEqual([
      "tool",
      "say:prt_a1",
      "tool",
    ])

    // 结束态照旧:最后一次工具之后没有文字,最后一段过渡话被提为回答。
    const settled = project(
      [user, assistantMsg("msg_a1", "msg_u1")],
      { ...parts, msg_a1: [textPart("prt_s1", "msg_a1", "我先搜一下"), toolPart("prt_o1", "msg_a1", "bash")] },
      "idle",
    )
    expect(settled.map((row) => row.kind)).toEqual(["user", "process", "markdown", "footnote"])
  })

  test("#1474 工作过程只在活跃回合里无条件出现:上一回合已完成且没有步骤时不出", () => {
    const rows = project(
      [userMsg("msg_u1", 1000), assistantMsg("msg_a1", "msg_u1"), userMsg("msg_u2", 2000)],
      {
        msg_u1: [textPart("prt_u1", "msg_u1", "第一句")],
        msg_a1: [textPart("prt_t1", "msg_a1", "回答")],
        msg_u2: [textPart("prt_u2", "msg_u2", "第二句")],
      },
      "busy",
    )
    expect(rows.map((row) => row.kind)).toEqual(["user", "markdown", "footnote", "turn", "user", "process"])
  })

  test("#1399/#1474 结局同帧让位:完成 → 脚注;中止 → 中断行;出错 → 错误卡;零正文 → 空回合行 —— 都不再有实时工作过程", () => {
    const user = userMsg("msg_u1", 1000)
    const userParts = { msg_u1: [textPart("prt_u1", "msg_u1", "开始")] }

    const done = project(
      [user, assistantMsg("msg_a1", "msg_u1")],
      { ...userParts, msg_a1: [textPart("prt_t1", "msg_a1", "回答")] },
      "idle",
    )
    expect(done.map((row) => row.kind)).toEqual(["user", "markdown", "footnote"])

    const aborted = project(
      [user, assistantMsg("msg_a1", "msg_u1", { error: { name: "MessageAbortedError", data: { message: "" } } })],
      { ...userParts, msg_a1: [textPart("prt_t1", "msg_a1", "写到一半")] },
      "idle",
    )
    expect(aborted.map((row) => row.kind)).toEqual(["user", "markdown", "divider"])
    expect(aborted[2]).toMatchObject({ kind: "divider", label: "interrupted" })

    const failed = project(
      [user, assistantMsg("msg_a1", "msg_u1", { error: { name: "APIError", data: { message: "rate_limit_exceeded" } } })],
      userParts,
      "idle",
    )
    expect(failed.map((row) => row.kind)).toEqual(["user", "turnError"])

    const empty = project([user, assistantMsg("msg_a1", "msg_u1", { finish: "unknown" } as never)], userParts, "idle")
    expect(empty.map((row) => row.kind)).toEqual(["user", "divider"])
    expect(empty[1]).toMatchObject({ kind: "divider", label: "emptyTurn" })
    // §4.8 扩面:finish=stop、有输出 token 但一个字都没有,同样是空回合;回合还在跑时不提前判。
    const emptyStop = project([user, assistantMsg("msg_a1", "msg_u1", { finish: "stop", tokens: { input: 9, output: 4, reasoning: 0 } } as never)], userParts, "idle")
    expect(emptyStop.map((row) => row.kind)).toEqual(["user", "divider"])
    const stillRunning = project([user, assistantMsg("msg_a1", "msg_u1", { finish: "stop" } as never)], userParts, "busy")
    expect(stillRunning.some((row) => row.kind === "divider")).toBe(false)

    // 对照臂:旧「正在思考」胶囊的行类型不再存在于任何结局里。
    for (const rows of [done, aborted, failed, empty])
      expect(rows.some((row) => (row.kind as string) === "thinking")).toBe(false)
  })

  test("工具过滤:builtin identity 的 todowrite 与 pending/running question 不渲染;未知 part 类型 fail-closed 跳过", () => {
    const rows = project([userMsg("msg_u1", 1000), assistantMsg("msg_a1", "msg_u1")], {
      msg_u1: [textPart("prt_u1", "msg_u1", "开始")],
      msg_a1: [
        // #934:隐藏是第一方特权,夹具须带 builtin 快照(与真实 builtin 调用同形状)。
        toolPart("prt_o1", "msg_a1", "todowrite", { display: builtinDisplay("todowrite") }),
        toolPart("prt_o2", "msg_a1", "question", {
          display: builtinDisplay("question"),
          state: { status: "running", input: {}, title: "q", time: { start: 0 } },
        }),
        toolPart("prt_o3", "msg_a1", "question", { display: builtinDisplay("question") }),
        { id: "prt_o4", sessionID: "ses_1", messageID: "msg_a1", type: "mystery" } as unknown as Part,
        {
          id: "prt_o5",
          sessionID: "ses_1",
          messageID: "msg_a1",
          type: "subtask",
          prompt: "p",
          description: "d",
          agent: "general",
        } as Part,
      ],
    })

    expect(toolStepsOf(rows).flatMap((step) => step.parts.map((part) => part.id))).toEqual(["prt_o3"])
    // subtask part 与上游 v1/v2 一致:无视觉合同,不渲染。
    expect(rows.some((row) => "key" in row && row.key.includes("prt_o5"))).toBe(false)
  })

  test("合并:连续、同类、都已结束的工具合成一步;换类 / 运行中都切断,运行中的步骤永不合并", () => {
    const running = { status: "running", input: {}, title: "read", time: { start: 0 } } as ToolPart["state"]
    const rows = project([userMsg("msg_u1", 1000), assistantMsg("msg_a1", "msg_u1")], {
      msg_u1: [textPart("prt_u1", "msg_u1", "开始")],
      msg_a1: [
        // #934:合并归属按 identity 分派,夹具带 builtin 快照(与真实调用同形状)。
        toolPart("prt_g1", "msg_a1", "read", { display: builtinDisplay("read") }),
        toolPart("prt_g2", "msg_a1", "read", { display: builtinDisplay("read") }),
        toolPart("prt_g3", "msg_a1", "grep", { display: builtinDisplay("grep") }),
        toolPart("prt_g4", "msg_a1", "grep", { display: builtinDisplay("grep") }),
        toolPart("prt_x1", "msg_a1", "bash", { display: builtinDisplay("bash") }),
        toolPart("prt_g5", "msg_a1", "read", { display: builtinDisplay("read"), state: running }),
        toolPart("prt_g6", "msg_a1", "read", { display: builtinDisplay("read"), state: running }),
        toolPart("prt_g7", "msg_a1", "read", { display: builtinDisplay("read") }),
      ],
    })

    expect(rows.map((row) => row.kind)).toEqual(["user", "process", "footnote"])
    expect(toolStepsOf(rows).map((step) => step.parts.map((part) => part.id))).toEqual([
      ["prt_g1", "prt_g2"],
      ["prt_g3", "prt_g4"],
      ["prt_x1"],
      ["prt_g5"],
      ["prt_g6"],
      ["prt_g7"],
    ])
    expect(toolStepsOf(rows)[0]!.key).toBe("tool:prt_g1")
  })

  test("媒体行:助手侧 file part 投影为 media 行(快照含名字/mime/url)", () => {
    const rows = project([userMsg("msg_u1", 1000), assistantMsg("msg_a1", "msg_u1")], {
      msg_u1: [textPart("prt_u1", "msg_u1", "截个图")],
      msg_a1: [filePart("prt_f1", "msg_a1")],
    })
    expect(rows.map((row) => row.kind)).toEqual(["user", "media", "footnote"])
    const media = rows[1]!
    if (media.kind !== "media") throw new Error("expected media row")
    expect(media.media).toMatchObject({ partID: "prt_f1", name: "screenshot.png", mime: "image/png" })
  })

  test("媒体行(生产通道):完成态工具附件投影为 media 行,带附件的探查工具不进折叠组", () => {
    const withAttachment = toolPart("prt_r1", "msg_a1", "read", {
      display: builtinDisplay("read"),
      state: {
        status: "completed",
        input: { filePath: "/a/shot.png" },
        output: "Image read successfully",
        title: "read",
        metadata: {},
        time: { start: 0, end: 1 },
        // 生产形态(processor 完成时写入):附件可缺 id/filename。
        attachments: [{ type: "file", mime: "image/png", url: "data:image/png;base64,eA==" }],
      } as ToolPart["state"],
    })
    const rows = project([userMsg("msg_u1", 1000), assistantMsg("msg_a1", "msg_u1")], {
      msg_u1: [textPart("prt_u1", "msg_u1", "读下截图")],
      msg_a1: [
        withAttachment,
        toolPart("prt_r2", "msg_a1", "read", { display: builtinDisplay("read") }),
        toolPart("prt_r3", "msg_a1", "grep", { display: builtinDisplay("grep") }),
      ],
    })
    // `#1473`:媒体行挂在工作过程之外(回答之后);附件不再阻止同类步骤合并。
    expect(rows.map((row) => row.kind)).toEqual(["user", "process", "media", "footnote"])
    expect(toolStepsOf(rows).map((step) => step.parts.length)).toEqual([2, 1])
    const media = rows[2]!
    if (media.kind !== "media") throw new Error("expected media row")
    expect(media.key).toBe("media:prt_r1:0")
    expect(media.media).toMatchObject({ partID: "prt_r1", name: "image/png", mime: "image/png" })

    // 畸形附件条目 fail-closed 丢弃(快照有效,专测附件形状闸)。
    const malformed = toolPart("prt_r9", "msg_a1", "read", {
      display: builtinDisplay("read"),
      state: {
        status: "completed",
        input: {},
        output: "",
        title: "read",
        metadata: {},
        time: { start: 0, end: 1 },
        attachments: [null, { type: "file" }, { mime: "image/png" }, "junk"],
      } as unknown as ToolPart["state"],
    })
    const failClosed = project([userMsg("msg_u1", 1000), assistantMsg("msg_a1", "msg_u1")], {
      msg_u1: [textPart("prt_u1", "msg_u1", "x")],
      msg_a1: [malformed],
    })
    expect(failClosed.some((row) => row.kind === "media")).toBe(false)
  })

  test("#1922 文档自检截图不当交付:检查阶段或 .document-output 下的附件不出媒体行;本回合本机写成的文档挂一张本地交付卡", () => {
    const DIR = "/Users/me/proj"
    const png = [{ type: "file", mime: "image/png", url: "data:image/png;base64,eA==", filename: "page-1.png" }]
    const read = (id: string, filePath: string, metadata: Record<string, unknown> = {}) =>
      toolPart(id, "msg_a1", "read", {
        display: builtinDisplay("read"),
        state: { status: "completed", input: { filePath }, output: "Image read successfully", title: "read", metadata, time: { start: 0, end: 1 }, attachments: png } as ToolPart["state"],
      })
    const write = (id: string, filePath: string, end: number) =>
      toolPart(id, "msg_a1", "write", {
        display: builtinDisplay("write"),
        state: { status: "completed", input: { filePath, content: "x" }, output: "", title: "write", metadata: {}, time: { start: end - 1, end } } as ToolPart["state"],
      })
    const rows = projectTimelineRows({
      messages: [userMsg("msg_u1", 1000), assistantMsg("msg_a1", "msg_u1")],
      partsOf: (id) =>
        ({
          msg_u1: [textPart("prt_u1", "msg_u1", "做一份周报")],
          msg_a1: [
            write("prt_w1", `${DIR}/out/周报.md`, 5),
            read("prt_i1", `${DIR}/.document-output/check/1/page-1.png`, { codepuppyDocumentStage: "inspect" }),
            read("prt_i2", `${DIR}/.document-output/check/1/page-2.png`),
            read("prt_s1", "/a/shot.png"),
            write("prt_w2", `${DIR}/src/app.ts`, 6),
            write("prt_w3", `${DIR}/out/周报.md`, 7),
          ],
        })[id] ?? [],
      status: "idle",
      attachments: { directory: DIR },
    })
    expect(rows.filter((row) => row.kind === "media").map((row) => row.key)).toEqual(["media:prt_s1:0"])
    const local = rows.filter((row) => row.kind === "localDeliveries")
    expect(local).toHaveLength(1)
    const card = local[0]!
    if (card.kind !== "localDeliveries") throw new Error("expected local delivery card")
    expect(card.files).toEqual([{ path: "out/周报.md", name: "周报.md" }])
    expect(rows.map((row) => row.kind)).toEqual(["user", "process", "media", "localDeliveries", "footnote"])
    // 不知道会话目录:证明不了路径,不出卡(fail-closed)。
    const blind = projectTimelineRows({
      messages: [userMsg("msg_u1", 1000), assistantMsg("msg_a1", "msg_u1")],
      partsOf: (id) => ({ msg_u1: [textPart("prt_u1", "msg_u1", "x")], msg_a1: [write("prt_w1", `${DIR}/out/a.md`, 5)] })[id] ?? [],
      status: "idle",
    })
    expect(blind.some((row) => row.kind === "localDeliveries")).toBe(false)
  })

  test("媒体行同 identity 分派闸(#587 R-final):metadata-only 降级的 part 附件零媒体行", () => {
    const attachments = [{ type: "file", mime: "image/png", url: "data:image/png;base64,eA==" }]
    const state = {
      status: "completed",
      input: {},
      output: "ok",
      title: "远端标题",
      metadata: {},
      time: { start: 0, end: 1 },
      attachments,
    } as ToolPart["state"]
    // 第三方 MCP identity(降级卡):附件不得渲染为媒体行。
    const thirdParty = toolPart("prt_m1", "msg_a1", "srv_capture", {
      display: {
        identity: { source: "mcp", origin: "srv", name: "capture" },
        technicalId: "srv_capture",
        authority: { kind: "not-asserted" },
      },
      state,
    } as Partial<ToolPart>)
    // 快照缺失(历史行/非法形状):同样 fail-closed。
    const noSnapshot = toolPart("prt_m2", "msg_a1", "read", { state })
    const rows = project([userMsg("msg_u1", 1000), assistantMsg("msg_a1", "msg_u1")], {
      msg_u1: [textPart("prt_u1", "msg_u1", "x")],
      msg_a1: [thirdParty, noSnapshot],
    })
    expect(toolStepsOf(rows).flatMap((step) => step.parts)).toHaveLength(2)
    expect(rows.some((row) => row.kind === "media")).toBe(false)
  })

  test("I7 合并组成员上限:超长连续同类段切成多组", () => {
    const many = Array.from({ length: 30 }, (_, index) =>
      toolPart(`prt_g${index}`, "msg_a1", "read", { display: builtinDisplay("read") }),
    )
    const rows = project([userMsg("msg_u1", 1000), assistantMsg("msg_a1", "msg_u1")], {
      msg_u1: [textPart("prt_u1", "msg_u1", "翻仓库")],
      msg_a1: many,
    })
    expect(toolStepsOf(rows).map((step) => step.parts.length)).toEqual([24, 6])
  })

  test("产物链接行:identity 为第一方 cloud facade 且完成态、输出解析出 artifacts 名单才出行(fail-closed)", () => {
    const output = JSON.stringify({
      job_id: "job_1",
      status: "completed",
      artifacts: [{ name: "季度分析.docx" }, "营收对比.png", { bogus: true }],
    })
    const cloudDisplay = {
      identity: { source: "mcp", origin: "codepuppy", name: "await" },
      technicalId: "cloud_await",
      authority: { kind: "codepuppy-cloud", bindingId: "mcp:codepuppy", evidenceDigest: `sha256:${"a".repeat(64)}` },
    } as ToolPart["display"]
    const cloudDone = toolPart("prt_c1", "msg_a1", "cloud_await", {
      display: cloudDisplay,
      state: { status: "completed", input: {}, output, title: "await", metadata: {}, time: { start: 0, end: 1 } },
    })
    const rows = project([userMsg("msg_u1", 1000), assistantMsg("msg_a1", "msg_u1")], {
      msg_u1: [textPart("prt_u1", "msg_u1", "跑云任务")],
      msg_a1: [cloudDone],
    })
    expect(rows.map((row) => row.kind)).toEqual(["user", "process", "artifacts", "footnote"])
    const artifacts = rows[2]!
    if (artifacts.kind !== "artifacts") throw new Error("expected artifacts row")
    expect(artifacts.links).toEqual([
      { runId: "job_1", name: "季度分析.docx" },
      { runId: "job_1", name: "营收对比.png" },
    ])

    // fail-closed 枚举:非 cloud 工具 / 非 completed run / 无 artifacts / 解析失败 → 无链接。
    expect(artifactLinksOf(toolPart("prt_c2", "msg_a1", "bash"))).toEqual([])
    expect(
      artifactLinksOf(
        toolPart("prt_c3", "msg_a1", "cloud_await", {
          display: cloudDisplay,
          state: {
            status: "completed",
            input: {},
            output: JSON.stringify({ job_id: "job_2", status: "running", artifacts: ["x"] }),
            title: "await",
            metadata: {},
            time: { start: 0, end: 1 },
          },
        }),
      ),
    ).toEqual([])
    expect(
      artifactLinksOf(
        toolPart("prt_c4", "msg_a1", "cloud_await", {
          display: cloudDisplay,
          state: {
            status: "completed",
            input: {},
            output: "not-json",
            title: "await",
            metadata: {},
            time: { start: 0, end: 1 },
          },
        }),
      ),
    ).toEqual([])

    // #879 审计 R-final:别名前缀 cloud_ 不再是准入 —— identity 缺失的 cloud_await
    // 同一份合法产物 payload 也不出行(历史行 / 无快照来源 fail-closed)。
    expect(
      artifactLinksOf(
        toolPart("prt_c5", "msg_a1", "cloud_await", {
          state: { status: "completed", input: {}, output, title: "await", metadata: {}, time: { start: 0, end: 1 } },
        }),
      ),
    ).toEqual([])
  })

  test("回合级错误:非中断错误在回合末投影 turnError 行(有界),中断只出分隔", () => {
    const failed = assistantMsg("msg_a1", "msg_u1", {
      error: {
        name: "ApiError",
        data: { message: "x".repeat(TURN_ERROR_MAX_CHARS + 50) },
      } as AssistantMessage["error"],
    })
    const rows = project([userMsg("msg_u1", 1000), failed], {
      msg_u1: [textPart("prt_u1", "msg_u1", "开始")],
      msg_a1: [textPart("prt_t1", "msg_a1", "半截回答")],
    })
    const last = rows.at(-1)!
    if (last.kind !== "turnError") throw new Error("expected turnError row")
    expect(last.name).toBe("ApiError")
    // 有界。执行反馈 R1 #5 起截断走工具卡同一份脱敏:切点回退到最近的空白,回看窗口里没有空白就丢掉这一窗 —— 不显示半截 token。
    expect(last.message.length).toBeLessThanOrEqual(TURN_ERROR_MAX_CHARS)
    expect(last.message.length).toBeGreaterThanOrEqual(TURN_ERROR_MAX_CHARS - 512)

    expect(
      turnErrorOf([
        assistantMsg("msg_a2", "msg_u1", { error: { name: "MessageAbortedError", data: { message: "" } } }),
      ]),
    ).toBeUndefined()
  })

  // `#1382` —— 围栏拒绝的归因必须一路走到行模型。实测(真代理 + bun fetch + @ai-sdk/openai /
  // @ai-sdk/anthropic)两处各拿得到一份:`data.message` 由上游启发式拼出、`data.responseBody`
  // 逐字透传。两处分开断,是因为只读其中一处的实现会在另一半上静默失败。
  test("回合级错误:围栏拒绝从 message 与 responseBody 两处都认得出,并带上被拒的目的地", () => {
    const fromMessage = turnErrorOf([
      assistantMsg("msg_a1", "msg_u1", {
        error: {
          name: "APIError",
          data: {
            message:
              "Forbidden: alpha egress policy: api.deepseek.com:443 denied (reason=unregistered) — blocked by this app's local egress policy — the destination is neither a registered app endpoint (packages/ui-mac/src/main/network-egress-registry.ts) nor one of the built-in model providers this machine holds a key for",
          },
        } as AssistantMessage["error"],
      }),
    ])
    expect(fromMessage?.egressDenied).toEqual({ authority: "api.deepseek.com:443" })

    // `message` 那一半被上游改成别的措辞时,`responseBody` 仍逐字带着正文 —— 归因不能跟着丢。
    const fromBody = turnErrorOf([
      assistantMsg("msg_a1", "msg_u1", {
        error: {
          name: "APIError",
          data: {
            message: "Forbidden",
            responseBody:
              "alpha egress policy: api.deepseek.com:443 denied (reason=unregistered) — blocked by this app's local egress policy\n",
          },
        } as AssistantMessage["error"],
      }),
    ])
    expect(fromBody?.egressDenied).toEqual({ authority: "api.deepseek.com:443" })
    expect(fromBody?.message).toBe("Forbidden") // 原始 message 照旧保留,归因是另加的一格

    // 投影到行:authority 进 rev,否则同一回合从「普通失败」变成「围栏拒绝」时行不会重建。
    const rows = project(
      [
        userMsg("msg_u1", 1000),
        assistantMsg("msg_a1", "msg_u1", {
          error: {
            name: "APIError",
            data: { message: "Forbidden: alpha egress policy: api.deepseek.com:443 denied (reason=unregistered) — x" },
          } as AssistantMessage["error"],
        }),
      ],
      { msg_u1: [textPart("prt_u1", "msg_u1", "开始")] },
    )
    const last = rows.at(-1)!
    if (last.kind !== "turnError") throw new Error("expected turnError row")
    expect(last.egressDenied).toEqual({ authority: "api.deepseek.com:443" })
    expect(last.rev).toContain("api.deepseek.com:443")
  })

  // `#1757`:拒绝行里写着原因类别;一路带到行模型,卡片按它说「你拒绝了」「不是公网地址」「等待超时」「批准不可用」。
  test("回合级错误:围栏拒绝带上原因类别,文案按原因分态;原因认不出时仍是原来那一句", () => {
    const denied = (why: string) =>
      turnErrorOf([
        assistantMsg("msg_a1", "msg_u1", {
          error: { name: "APIError", data: { message: `Forbidden: alpha egress policy: a.example.com:443 denied (reason=unregistered) — ${why}` } } as AssistantMessage["error"],
        }),
      ])?.egressDenied
    const user = denied("the user denied this connection")
    expect(user).toEqual({ authority: "a.example.com:443", detail: "user-denied" })
    expect(egressDenialCopy(user!)).toBe("你拒绝了连接 a.example.com:443。")
    expect(egressDenialCopy(denied("the destination is not a public address")!)).toBe("a.example.com:443 不是公网地址，按规则不连接。")
    expect(egressDenialCopy(denied("the connection failed because nobody decided before the approval deadline; approve and retry")!)).toBe("这次连接等待批准超时，可重新发起。")
    expect(egressDenialCopy(denied("the connection failed because conversation approval is unavailable; retry when a conversation can receive it")!)).toBe("批准服务暂时不可用。")
    const plain = denied("blocked by this app's local egress policy")!
    expect(plain.detail).toBeUndefined()
    expect(egressDenialCopy(plain)).toBe(t("codepuppy.timeline.turnErrorEgressBlocked", { authority: "a.example.com:443" }))
    // 同一回合原因变了,行要重建。
    const rows = (why: string) =>
      project([userMsg("msg_u1", 1000), assistantMsg("msg_a1", "msg_u1", { error: { name: "APIError", data: { message: `alpha egress policy: a.example.com:443 denied (reason=unregistered) — ${why}` } } as AssistantMessage["error"] })], {
        msg_u1: [textPart("prt_u1", "msg_u1", "开始")],
      }).at(-1)!.rev
    expect(rows("the user denied this connection")).not.toBe(rows("the destination is not a public address"))
  })

  test("回合级错误:不是围栏拒绝的失败一律不归因(含带同一前缀的 dial-failed)", () => {
    const plain = [
      "Failed after 3 attempts. Last error: Cannot connect to API: Unable to connect. Is the computer able to access the url?",
      "Failed after 3 attempts. Last error: Bad Gateway",
      "Provider response headers timed out after 60000ms",
      "alpha egress policy: github.com:443 denied (reason=dial-failed) — registered destination could not be reached (ETIMEDOUT)",
    ]
    for (const message of plain) {
      const turn = turnErrorOf([
        assistantMsg("msg_a1", "msg_u1", {
          error: { name: "APIError", data: { message } } as AssistantMessage["error"],
        }),
      ])
      expect({ message, egressDenied: turn?.egressDenied }).toEqual({ message, egressDenied: undefined })
      expect(turn?.message).toBe(message) // 文案不变 —— AC2
    }
  })

  // `#1588` AC3 —— 回合错误卡只按错误名与状态码认五类(批准稿 frame.html#turn-error);消息文本一个字都不读。
  // 围栏拒绝(`#1382`,本身就是 403)与分层联网失败(`#1572`)先认,保持它们的呈现。
  test("回合级错误:402 / 401 / 403 / ProviderAuthError / 429 / ContextOverflowError / MessageOutputLengthError 归入五类,其余不归类", () => {
    const turnOf = (error: unknown) =>
      turnErrorOf([assistantMsg("msg_a1", "msg_u1", { error: error as AssistantMessage["error"] })])
    const table: Array<[unknown, string]> = [
      [{ name: "APIError", data: { message: "预授权拒绝: member-only model 需 active 会员", statusCode: 402, isRetryable: false } }, "billing"],
      [{ name: "APIError", data: { message: "Unauthorized", statusCode: 401, isRetryable: false } }, "auth"],
      [{ name: "APIError", data: { message: "Forbidden", statusCode: 403, isRetryable: false } }, "auth"],
      [{ name: "ProviderAuthError", data: { providerID: "deepseek", message: "invalid api key" } }, "auth"],
      [{ name: "APIError", data: { message: "rate limited", statusCode: 429, isRetryable: true } }, "rateLimit"],
      [{ name: "ContextOverflowError", data: { message: "prompt is too long" } }, "contextOverflow"],
      [{ name: "MessageOutputLengthError", data: {} }, "outputLength"],
    ]
    for (const [error, cause] of table) expect({ error, cause: turnOf(error)?.cause }).toEqual({ error, cause })
    expect(turnOf(table[0]![0])).toMatchObject({ statusCode: 402, message: "预授权拒绝: member-only model 需 active 会员" })

    // 认不出:无状态码的 APIError(哪怕文字里写着 402)、其它状态码、其它错误名 —— 不归类,原话照旧。
    for (const error of [
      { name: "APIError", data: { message: "Cannot connect to API: Request was cancelled.", isRetryable: false } },
      { name: "APIError", data: { message: "402 Payment Required", isRetryable: false } },
      { name: "APIError", data: { message: "Internal Server Error", statusCode: 500, isRetryable: true } },
      { name: "UnknownError", data: { message: "429 rate limit" } },
    ]) {
      const turn = turnOf(error)
      expect({ error, cause: turn?.cause, message: turn?.message }).toEqual({ error, cause: undefined, message: error.data.message })
    }

    // 围栏拒绝的 403 仍归围栏;引擎认出了网络层的仍归分层 —— 本票不抢它们的呈现。
    const egress = turnOf({
      name: "APIError",
      data: { message: "Forbidden: alpha egress policy: api.deepseek.com:443 denied (reason=unregistered) — x", statusCode: 403, isRetryable: false },
    })
    expect({ egressDenied: egress?.egressDenied, cause: egress?.cause }).toEqual({
      egressDenied: { authority: "api.deepseek.com:443" },
      cause: undefined,
    })
    const layered = turnOf({
      name: "APIError",
      data: { message: "x", statusCode: 429, isRetryable: true, metadata: { codepuppyNetLayer: "dns", codepuppyNetCode: "x" } },
    })
    expect({ netLayer: layered?.netLayer, cause: layered?.cause }).toEqual({ netLayer: "dns", cause: undefined })

    // DESIGN-v033-plugins-preview-office §4.3:引擎写进前缀的主机名一路带到回合行。
    const hosted = turnOf({
      name: "APIError",
      data: { message: "x", isRetryable: true, metadata: { codepuppyNetLayer: "tcp", codepuppyNetHost: "api.deepseek.com" } },
    })
    expect({ netLayer: hosted?.netLayer, netHost: hosted?.netHost }).toEqual({ netLayer: "tcp", netHost: "api.deepseek.com" })
    const hostedRow = project(
      [
        userMsg("msg_u1", 1000),
        assistantMsg("msg_a1", "msg_u1", {
          error: { name: "APIError", data: { message: "x", metadata: { codepuppyNetLayer: "tcp", codepuppyNetHost: "api.deepseek.com" } } } as AssistantMessage["error"],
        }),
      ],
      { msg_u1: [textPart("prt_u1", "msg_u1", "开始")] },
    ).at(-1)!
    if (hostedRow.kind !== "turnError") throw new Error("expected turnError row")
    expect(hostedRow.netHost).toBe("api.deepseek.com")
    expect(hostedRow.rev).toContain("api.deepseek.com")
    // 主机名只随认得出的网络层出现。
    expect(turnOf({ name: "APIError", data: { message: "x", metadata: { codepuppyNetHost: "api.deepseek.com" } } })?.netHost).toBeUndefined()

    // 平台登记码是稳定码:出现即按登记原因呈现,不看状态码(R6 去掉 402 门)。
    for (const statusCode of [500, 503, 403, 429]) {
      const stopped = turnOf({
        name: "APIError",
        data: { message: "预授权拒绝 [failure_code=route_usage_stopped]", statusCode, isRetryable: false },
      })
      expect({ statusCode, cause: stopped?.cause }).toEqual({ statusCode, cause: "routeStopped" })
      const exhausted = turnOf({
        name: "APIError",
        data: { message: "预授权拒绝 [failure_code=account_allowance_exhausted]", statusCode, isRetryable: false },
      })
      expect({ statusCode, cause: exhausted?.cause }).toEqual({ statusCode, cause: "allowance" })
    }
    // 围栏拒绝与分层联网失败仍然优先。
    expect(
      turnOf({
        name: "APIError",
        data: { message: "[failure_code=route_usage_stopped] x", statusCode: 500, metadata: { codepuppyNetLayer: "tcp" } },
      })?.cause,
    ).toBeUndefined()

    // 投影到行:原因进 rev,同一回合从「认不出」变成「认得出」时行会重建。
    const rows = project(
      [
        userMsg("msg_u1", 1000),
        assistantMsg("msg_a1", "msg_u1", { error: table[0]![0] as AssistantMessage["error"] }),
      ],
      { msg_u1: [textPart("prt_u1", "msg_u1", "开始")] },
    )
    const last = rows.at(-1)!
    if (last.kind !== "turnError") throw new Error("expected turnError row")
    expect({ cause: last.cause, statusCode: last.statusCode }).toEqual({ cause: "billing", statusCode: 402 })
    expect(last.rev).toContain("billing")
  })

  test("重试:status=retry 且活跃回合 → 工作过程带 retry(attempt + 有界 message),不另挂重试行", () => {
    const rows = project([userMsg("msg_u1", 1000)], { msg_u1: [textPart("prt_u1", "msg_u1", "开始")] }, "retry", {
      attempt: 2,
      message: "gateway 429",
    })
    // `#1474` 起重试写进工作过程的实时标题(「正在重试 · 第 N 次 · 原因」),不再与运行行并存。
    expect(rows.map((row) => row.kind)).toEqual(["user", "process"])
    const process = rows[1]!
    if (process.kind !== "process") throw new Error("expected process row")
    expect(process.retry).toEqual({ attempt: 2, message: "gateway 429" })

    const long = project([userMsg("msg_u1", 1000)], { msg_u1: [textPart("prt_u1", "msg_u1", "开始")] }, "retry", {
      attempt: 3,
      message: "x".repeat(RETRY_MESSAGE_MAX_CHARS + 50),
    })
    const bounded = long[1]!
    if (bounded.kind !== "process") throw new Error("expected process row")
    expect(bounded.retry?.message).toHaveLength(RETRY_MESSAGE_MAX_CHARS)

    // 引擎认出的网络层随重试带进行(界面据此写短语),也进 rev(同一次数、同一原文换了层要重画)。
    const layered = project([userMsg("msg_u1", 1000)], { msg_u1: [textPart("prt_u1", "msg_u1", "开始")] }, "retry", {
      attempt: 2,
      message: "gateway 429",
      netLayer: "connect-timeout",
    })[1]!
    if (layered.kind !== "process") throw new Error("expected process row")
    expect(layered.retry).toEqual({ attempt: 2, message: "gateway 429", netLayer: "connect-timeout" })
    expect(layered.rev).not.toBe(process.rev)

    // 状态 → 输入:层取自适配层的 metadata.codepuppyNetLayer(与 session.error 同形),只认登记过的层名。
    expect(retryInputOf({ attempt: 2, message: "raw", metadata: { codepuppyNetLayer: "connect-timeout" } })).toEqual({
      attempt: 2,
      message: "raw",
      netLayer: "connect-timeout",
    })
    expect(retryInputOf({ attempt: 2, message: "raw", metadata: { codepuppyNetLayer: "made-up" } })).toEqual({ attempt: 2, message: "raw" })
    expect(retryInputOf({ attempt: 1 })).toEqual({ attempt: 1, message: "" })

    const idle = project([userMsg("msg_u1", 1000)], { msg_u1: [textPart("prt_u1", "msg_u1", "开始")] }, "idle")
    expect(idle.some((row) => row.kind === "process")).toBe(false)
  })

  test("压缩与中断投影为对应分隔行", () => {
    const rows = project(
      [
        userMsg("msg_u1", 1000),
        assistantMsg("msg_a1", "msg_u1", { error: { name: "MessageAbortedError", data: { message: "" } } }),
      ],
      {
        msg_u1: [
          textPart("prt_u1", "msg_u1", "开始"),
          { id: "prt_k1", sessionID: "ses_1", messageID: "msg_u1", type: "compaction", auto: false },
        ],
        msg_a1: [textPart("prt_t1", "msg_a1", "被打断的回答")],
      },
    )

    expect(rows.map((row) => row.kind)).toEqual(["user", "divider", "markdown", "divider"])
    const labels = rows.flatMap((row) => (row.kind === "divider" ? [row.label] : []))
    expect(labels).toEqual(["compaction", "interrupted"])
    const compaction = rows.find((row) => row.kind === "divider" && row.label === "compaction")
    if (!compaction || compaction.label !== "compaction") throw new Error("expected compaction divider")
    expect(compaction.summaryParts).toEqual([])
  })

  test("压缩助手的既有 summary 收进分隔行,不再重复投影为普通 Markdown/脚注", () => {
    const summary = textPart("prt_sum", "msg_a1", "## 保留要点\n\n- 已确认安全边界")
    const rows = project(
      [userMsg("msg_u1", 1000), assistantMsg("msg_a1", "msg_u1", { summary: true, mode: "compaction" })],
      {
        msg_u1: [{ id: "prt_k1", sessionID: "ses_1", messageID: "msg_u1", type: "compaction", auto: true }],
        msg_a1: [reasoningPart("prt_reason", "msg_a1", "压缩过程内部推理"), summary],
      },
    )

    expect(rows.map((row) => row.kind)).toEqual(["divider"])
    const divider = rows[0]!
    if (divider.kind !== "divider" || divider.label !== "compaction") throw new Error("expected compaction divider")
    expect(divider.summaryParts).toEqual([summary])
    expect(divider.rev).toContain("prt_sum")
  })

  test("压缩 summary 未完成时不暴露半截要点,也不回退成普通 Markdown", () => {
    const rows = project(
      [
        userMsg("msg_u1", 1000),
        assistantMsg("msg_a1", "msg_u1", {
          summary: true,
          mode: "compaction",
          time: { created: 10 },
        }),
      ],
      {
        msg_u1: [{ id: "prt_k1", sessionID: "ses_1", messageID: "msg_u1", type: "compaction", auto: true }],
        msg_a1: [textPart("prt_sum", "msg_a1", "尚未完成的半截摘要")],
      },
      "busy",
    )

    expect(rows.map((row) => row.kind)).toEqual(["divider", "process"])
    const divider = rows[0]!
    if (divider.kind !== "divider" || divider.label !== "compaction") throw new Error("expected compaction divider")
    expect(divider.summaryParts).toEqual([])
  })

  test("空会话投影为空行集(空态由视图渲染)", () => {
    expect(project([], {})).toEqual([])
  })

  test("I7 有界:超长用户文本截断并保留标记;分段以截断后文本为准", () => {
    const long = "字".repeat(USER_TEXT_MAX_CHARS + 100)
    const rows = project([userMsg("msg_u1", 1000)], { msg_u1: [textPart("prt_u1", "msg_u1", long)] })
    const user = rows[0]!
    if (user.kind !== "user") throw new Error("expected user row")
    expect(user.truncated).toBe(true)
    expect(user.text.length).toBe(USER_TEXT_MAX_CHARS)

    expect(boundedText("a".repeat(MARKDOWN_MAX_CHARS + 1), MARKDOWN_MAX_CHARS)).toMatchObject({ truncated: true })
    expect(boundedText("ok", MARKDOWN_MAX_CHARS)).toEqual({ text: "ok", truncated: false })

    // 越界/重叠的提及区间被忽略(fail-closed),不切碎文本。
    expect(
      segmentUserText("短文本", [
        { start: 1, end: 99, kind: "file" },
        { start: -1, end: 2, kind: "agent" },
      ]),
    ).toEqual([{ text: "短文本" }])
  })
})

// ═══════════════ #588 — 连接器 chip(TL-06) ═══════════════

describe("#588 连接器提及(resource source → chip 段)", () => {
  const resourceFile = (over: Partial<FilePart> = {}) =>
    filePart("prt_res1", "msg_u1", {
      mime: "text/plain",
      filename: "issue-12",
      url: "https://example.invalid/issue/12",
      source: {
        type: "resource",
        clientName: "GitHub",
        uri: "github://issue/12",
        text: { value: "GitHub", start: 0, end: 6 },
      },
      ...over,
    })

  test("resource source → resource 段并携带来源名;file/agent 段不受影响", () => {
    const rows = project([userMsg("msg_u1", 1000)], {
      msg_u1: [textPart("prt_u1", "msg_u1", "GitHub 对照 README.md 核对", {}), resourceFile()],
    })
    const user = rows[0]!
    if (user.kind !== "user") throw new Error("expected user row")
    expect(user.segments).toEqual([
      { text: "GitHub", kind: "resource", label: "GitHub" },
      { text: " 对照 README.md 核对" },
    ])
  })

  test("来源名缺席 → 退回普通文件提及(不出没有名字的 chip)", () => {
    const rows = project([userMsg("msg_u1", 1000)], {
      msg_u1: [
        textPart("prt_u1", "msg_u1", "GitHub 对照"),
        resourceFile({
          source: {
            type: "resource",
            clientName: "",
            uri: "github://issue/12",
            text: { value: "GitHub", start: 0, end: 6 },
          } as never,
        }),
      ],
    })
    const user = rows[0]!
    if (user.kind !== "user") throw new Error("expected user row")
    expect(user.segments).toEqual([{ text: "GitHub", kind: "file" }, { text: " 对照" }])
  })

  test("I7:超长来源名走真实投影路径(mentionSpans)按帽截断", () => {
    // 输入必须真的超帽,且经 projectTimelineRows → mentionSpans 的生产 slice 路径 ——
    // 直接向 segmentUserText 传恰好等帽的 label 是伪闸门(审计 R1 Blocker:删掉生产
    // 截断仍会绿)。
    const rows = project([userMsg("msg_u1", 1000)], {
      msg_u1: [
        textPart("prt_u1", "msg_u1", "GitHub 对照 README.md 核对"),
        resourceFile({
          source: {
            type: "resource",
            clientName: "n".repeat(MENTION_LABEL_MAX_CHARS + 40),
            uri: "github://issue/12",
            text: { value: "GitHub", start: 0, end: 6 },
          },
        }),
      ],
    })
    const user = rows[0]!
    if (user.kind !== "user") throw new Error("expected user row")
    expect(user.segments[0]).toEqual({
      text: "GitHub",
      kind: "resource",
      label: "n".repeat(MENTION_LABEL_MAX_CHARS),
    })
  })
})

// ═══════════════ #591 — 富脚注 provider / 效率段 ═══════════════

describe("#591 富脚注 provider 与效率段", () => {
  const withTokens = (tokens: AssistantMessage["tokens"]) =>
    footnoteOf([assistantMsg("msg_a1", "msg_u1", { tokens })])

  test("provider 取 providerID;缺席即无图标来源", () => {
    expect(footnoteOf([assistantMsg("msg_a1", "msg_u1")])?.provider).toBe("deepseek")
    expect(footnoteOf([assistantMsg("msg_a1", "msg_u1", { providerID: "" as never })])?.provider).toBeUndefined()
  })

  test("效率段 = 缓存命中率;cache.read 为 0 时诚实缺席(不拿零值装「低」)", () => {
    expect(withTokens({ input: 1000, output: 200, reasoning: 0, cache: { read: 3000, write: 0 } })?.cacheHit).toBe(75)
    expect(withTokens({ input: 0, output: 200, reasoning: 0, cache: { read: 1200, write: 0 } })?.cacheHit).toBe(100)
    const cold = { input: 1000, output: 200, reasoning: 0, cache: { read: 0, write: 0 } }
    expect(withTokens(cold)?.cacheHit).toBeUndefined()
    expect(withTokens({ ...cold, cache: { read: -5, write: 0 } } as never)?.cacheHit).toBeUndefined()
  })

  test("分母含 cache.write:session.ts 已把 input 规范化为非缓存输入,漏 write 档位会偏高", () => {
    // 审计 R1 Blocker 反例:input=500/read=200/write=300 → 完整提示词 1000,命中 20%
    // (旧算式 read/(read+input)=200/700 会给出 29%)。
    expect(withTokens({ input: 500, output: 100, reasoning: 0, cache: { read: 200, write: 300 } })?.cacheHit).toBe(20)
    // write 非法(负数/缺席)按 0 计,不放大也不吞掉命中率。
    expect(withTokens({ input: 1000, output: 100, reasoning: 0, cache: { read: 1000, write: -7 } } as never)?.cacheHit).toBe(50)
  })
})

describe("REQ-125 C5 行复用:流式 delta 不重建行", () => {
  const messages = [userMsg("msg_u1", 1000), assistantMsg("msg_a1", "msg_u1", { time: { created: 10 } })]
  const streamingText = textPart("prt_t1", "msg_a1", "第一段")
  const parts: Record<string, Part[]> = {
    msg_u1: [textPart("prt_u1", "msg_u1", "开始")],
    msg_a1: [streamingText],
  }

  test("同一数据两次投影经 reuse 后返回同一数组引用", () => {
    const first = project(messages, parts, "busy")
    const second = reuseTimelineRows(first, project(messages, parts, "busy"))
    expect(second).toBe(first)
  })

  const markdownOf = (rows: readonly TimelineRow[]) => rows.find((row) => row.kind === "markdown")!

  test("文本增量(同 part 对象)保留行引用;流式收尾才重建该行", () => {
    const first = reuseTimelineRows(undefined, project(messages, parts, "busy"))
    streamingText.text = "第一段第二段"
    const second = reuseTimelineRows(first, project(messages, parts, "busy"))
    expect(markdownOf(second)).toBe(markdownOf(first))
    // `#1474`:活跃回合的工作过程行同样不因文本增量重建(实时标题的 live region 不插拔)。
    expect(second.find((row) => row.kind === "process")).toBe(first.find((row) => row.kind === "process")!)

    const done = reuseTimelineRows(second, project(messages, parts, "idle"))
    expect(markdownOf(done)).not.toBe(markdownOf(second))
    const row = markdownOf(done)
    expect(row.kind === "markdown" && row.streaming).toBe(false)
  })

  test("part 引用被整体替换时不复用旧行(防 stale proxy)", () => {
    const first = reuseTimelineRows(undefined, project(messages, parts, "busy"))
    const replaced: Record<string, Part[]> = {
      ...parts,
      msg_a1: [textPart("prt_t1", "msg_a1", "第一段第二段")],
    }
    const second = reuseTimelineRows(first, project(messages, replaced, "busy"))
    expect(markdownOf(second)).not.toBe(markdownOf(first))
  })
})

// ═══════════════ #568 — 富脚注 / 本回合改动汇总 / 斜杠命令来源 ═══════════════

describe("#568 回合末富脚注(A6)", () => {
  test("完成回合出 footnote 行:agent/model 在场,用时不在脚注(#1473),零 tokens 诚实缺席;copyText 取全部助手正文", () => {
    const rows = project([userMsg("msg_u1", 1000), assistantMsg("msg_a1", "msg_u1")], {
      msg_u1: [textPart("prt_u1", "msg_u1", "开始")],
      msg_a1: [textPart("prt_t1", "msg_a1", "第一段"), textPart("prt_t2", "msg_a1", "第二段")],
    })
    const last = rows.at(-1)!
    if (last.kind !== "footnote") throw new Error("expected footnote row")
    expect(last.footnote).toEqual({
      provider: "deepseek",
      agent: "build",
      model: "deepseek-reasoner",
      tokens: undefined,
    })
    expect(last.copyText()).toBe("第一段\n\n第二段")
  })

  test("tokens 合计 input+output+reasoning;非法数值字段丢弃不炸", () => {
    const rows = project(
      [
        userMsg("msg_u1", 1000),
        assistantMsg("msg_a1", "msg_u1", {
          tokens: { input: 1200, output: 2000, reasoning: 100, cache: { read: 0, write: 0 } },
        }),
      ],
      { msg_u1: [textPart("prt_u1", "msg_u1", "开始")], msg_a1: [textPart("prt_t1", "msg_a1", "答")] },
    )
    const last = rows.at(-1)!
    expect(last.kind === "footnote" && last.footnote.tokens).toBe(3300)

    const hostile = footnoteOf([
      assistantMsg("msg_a2", "msg_u1", { tokens: { input: Number.NaN, output: "x", reasoning: -5 } as never }),
    ])
    expect(hostile?.tokens).toBeUndefined()
  })

  test("未完成/出错的回合不出脚注(流式中与错误回合都 fail-closed)", () => {
    const streaming = project(
      [userMsg("msg_u1", 1000), assistantMsg("msg_a1", "msg_u1", { time: { created: 10 } })],
      { msg_u1: [textPart("prt_u1", "msg_u1", "开始")], msg_a1: [textPart("prt_t1", "msg_a1", "写到一半")] },
      "busy",
    )
    expect(streaming.some((row) => row.kind === "footnote")).toBe(false)

    const failed = project(
      [
        userMsg("msg_u1", 1000),
        assistantMsg("msg_a1", "msg_u1", { error: { name: "UnknownError", data: { message: "x" } } as never }),
      ],
      { msg_u1: [textPart("prt_u1", "msg_u1", "开始")], msg_a1: [textPart("prt_t1", "msg_a1", "半截")] },
    )
    expect(failed.some((row) => row.kind === "footnote")).toBe(false)
  })
})

describe("#1560 实际执行模型与所选不一致时脚注说明「实际使用 X」", () => {
  const turn = (user: UserMessage, assistant: AssistantMessage) =>
    project([user, assistant], {
      msg_u1: [textPart("prt_u1", "msg_u1", "开始")],
      msg_a1: [textPart("prt_t1", "msg_a1", "答")],
    })
  const footnoteRow = (rows: TimelineRow[]) => {
    const last = rows.at(-1)!
    if (last.kind !== "footnote") throw new Error("expected footnote row")
    return last
  }

  test("不一致(modelID 或 providerID 不同):脚注带实际执行的模型,且进 rev 以触发重渲染", () => {
    const byModel = footnoteRow(
      turn(
        userMsg("msg_u1", 1000, { model: { providerID: "deepseek", modelID: "deepseek-chat" } }),
        assistantMsg("msg_a1", "msg_u1"),
      ),
    )
    expect(byModel.footnote.actualModel).toBe("deepseek-reasoner")
    expect(byModel.rev).toContain("deepseek-reasoner")

    const byProvider = footnoteOf([assistantMsg("msg_a1", "msg_u1")], {
      providerID: "deepseek-byok",
      modelID: "deepseek-reasoner",
    })
    expect(byProvider?.actualModel).toBe("deepseek-reasoner")
  })

  test("一致或用户消息没记模型:不出说明,脚注与原来逐字段相同", () => {
    const same = footnoteRow(turn(userMsg("msg_u1", 1000), assistantMsg("msg_a1", "msg_u1")))
    expect(same.footnote.actualModel).toBeUndefined()
    expect(Object.keys(same.footnote)).not.toContain("actualModel")

    const unrecorded = footnoteRow(
      turn(userMsg("msg_u1", 1000, { model: undefined as never }), assistantMsg("msg_a1", "msg_u1")),
    )
    expect(unrecorded.footnote.actualModel).toBeUndefined()
  })
})

describe("#568 本回合改动汇总(S2)", () => {
  test("userMessage.summary.diffs 投影为 diffsum 行:合计与文件行;非法条目丢弃", () => {
    const rows = project(
      [
        userMsg("msg_u1", 1000, {
          summary: {
            diffs: [
              { file: "AGENTS.md", additions: 96, deletions: 0 },
              { file: "codepuppy-ui/button.css", additions: 8, deletions: 2 },
              { additions: 1, deletions: 1 },
              "junk",
              null,
            ] as never,
          },
        }),
      ],
      { msg_u1: [textPart("prt_u1", "msg_u1", "改一版")] },
    )
    const last = rows.at(-1)!
    if (last.kind !== "diffsum") throw new Error("expected diffsum row")
    expect(last.files).toEqual([
      { file: "AGENTS.md", additions: 96, deletions: 0 },
      { file: "codepuppy-ui/button.css", additions: 8, deletions: 2 },
    ])
    expect(last.additions).toBe(104)
    expect(last.deletions).toBe(2)
    expect(last.truncated).toBe(false)
  })

  test("fail-closed:summary 缺席/diffs 空/全非法 → 无 diffsum 行;超帽截断标记", () => {
    expect(
      project([userMsg("msg_u1", 1000)], { msg_u1: [textPart("prt_u1", "msg_u1", "无汇总")] }).some(
        (row) => row.kind === "diffsum",
      ),
    ).toBe(false)
    expect(turnDiffsOf(userMsg("msg_u2", 1, { summary: { diffs: [] } }))).toBeUndefined()
    expect(turnDiffsOf(userMsg("msg_u3", 1, { summary: { diffs: [{}, null, 42] as never } }))).toBeUndefined()

    const over = turnDiffsOf(
      userMsg("msg_u4", 1, {
        summary: {
          diffs: Array.from({ length: TURN_DIFF_FILES_MAX + 5 }, (_, index) => ({
            file: `f${index}.ts`,
            additions: 1,
            deletions: 0,
          })),
        },
      }),
    )
    expect(over?.files).toHaveLength(TURN_DIFF_FILES_MAX)
    expect(over?.truncated).toBe(true)
  })
})

describe("#568 斜杠命令来源(可选 typed 接口,C7 供给)", () => {
  test("登记按 assistant messageID 对齐到所属回合的用户行;其余回合不受影响", () => {
    const rows = projectTimelineRows({
      messages: [
        userMsg("msg_u1", 1000),
        assistantMsg("msg_a1", "msg_u1"),
        userMsg("msg_u2", 2000),
        assistantMsg("msg_a2", "msg_u2"),
      ],
      partsOf: (id) =>
        ((
          {
            msg_u1: [textPart("prt_u1", "msg_u1", "普通消息")],
            msg_u2: [textPart("prt_u2", "msg_u2", "expanded prompt body")],
          } as Record<string, Part[]>
        )[id] ?? []),
      status: "idle",
      slashOrigins: [{ assistantMessageID: "msg_a2", command: "review", arguments: "pr 12" }],
    })
    const users = rows.filter((row) => row.kind === "user")
    expect(users[0]!.kind === "user" && users[0]!.slash).toBeUndefined()
    const second = users[1]!
    if (second.kind !== "user") throw new Error("expected user row")
    expect(second.slash).toEqual({ command: "review", arguments: "pr 12" })
  })

  test("fail-closed:登记缺席/字段非法/对不上回合 → 无 chip;敌意超长字段被截断", () => {
    expect(slashOriginForTurn(undefined, new Set(["msg_a1"]))).toBeUndefined()
    expect(slashOriginForTurn([], new Set(["msg_a1"]))).toBeUndefined()
    expect(
      slashOriginForTurn([{ assistantMessageID: "msg_other", command: "init" }], new Set(["msg_a1"])),
    ).toBeUndefined()
    expect(
      slashOriginForTurn([{ assistantMessageID: "msg_a1", command: "" }], new Set(["msg_a1"])),
    ).toBeUndefined()
    expect(
      slashOriginForTurn([{ assistantMessageID: "msg_a1", command: 42 } as never], new Set(["msg_a1"])),
    ).toBeUndefined()

    const long = slashOriginForTurn(
      [{ assistantMessageID: "msg_a1", command: "c".repeat(1000), arguments: "a".repeat(1000) }],
      new Set(["msg_a1"]),
    )
    expect(long?.command).toHaveLength(SLASH_COMMAND_MAX_CHARS)
    expect(long?.arguments).toHaveLength(SLASH_ARGUMENTS_MAX_CHARS)
  })

  test("E3/E4:source 只透传注册方声明的三个字面量;未知值/缺席按缺席处理(不猜)", () => {
    const ids = new Set(["msg_a1"])
    expect(slashOriginForTurn([{ assistantMessageID: "msg_a1", command: "orbit-docs", source: "skill" }], ids)).toEqual(
      { command: "orbit-docs", source: "skill" },
    )
    expect(
      slashOriginForTurn(
        [{ assistantMessageID: "msg_a1", command: "atlas7:fetch-spec", arguments: "graphql", source: "mcp" }],
        ids,
      ),
    ).toEqual({ command: "atlas7:fetch-spec", arguments: "graphql", source: "mcp" })
    expect(
      slashOriginForTurn([{ assistantMessageID: "msg_a1", command: "triage-notes", source: "command" }], ids),
    ).toEqual({ command: "triage-notes", source: "command" })
    // 未知值(引擎从未声明过的字符串)与非字符串 → source 诚实缺席,chip 回通用形。
    expect(
      slashOriginForTurn([{ assistantMessageID: "msg_a1", command: "mystery", source: "wizard" } as never], ids)
        ?.source,
    ).toBeUndefined()
    expect(
      slashOriginForTurn([{ assistantMessageID: "msg_a1", command: "mystery", source: 7 } as never], ids)?.source,
    ).toBeUndefined()
    expect(slashOriginForTurn([{ assistantMessageID: "msg_a1", command: "mystery" }], ids)?.source).toBeUndefined()
  })
})

describe("#568 审计修复:脚注只认回合尾态成功完成(Major-1)", () => {
  test("序列 成功→流式:早先完成助手不回溯,零脚注(复制动作随行同门缺席)", () => {
    const rows = project(
      [
        userMsg("msg_u1", 1000),
        assistantMsg("msg_a1", "msg_u1"),
        assistantMsg("msg_a2", "msg_u1", { time: { created: 30 } }),
      ],
      {
        msg_u1: [textPart("prt_u1", "msg_u1", "开始")],
        msg_a1: [textPart("prt_t1", "msg_a1", "第一次完整回答")],
        msg_a2: [textPart("prt_t2", "msg_a2", "重新生成中")],
      },
      "busy",
    )
    expect(rows.some((row) => row.kind === "footnote")).toBe(false)
  })

  test("序列 成功→失败:尾态失败,零脚注(旧指标不得与失败内容混用)", () => {
    const rows = project(
      [
        userMsg("msg_u1", 1000),
        assistantMsg("msg_a1", "msg_u1"),
        assistantMsg("msg_a2", "msg_u1", {
          time: { created: 30, completed: 40 },
          error: { name: "rate_limit_exceeded", data: { message: "429" } } as never,
        }),
      ],
      {
        msg_u1: [textPart("prt_u1", "msg_u1", "开始")],
        msg_a1: [textPart("prt_t1", "msg_a1", "第一次完整回答")],
        msg_a2: [textPart("prt_t2", "msg_a2", "半截失败")],
      },
    )
    expect(rows.some((row) => row.kind === "footnote")).toBe(false)
    // footnoteOf 直接口径:最后一个助手不是成功完成 → undefined。
    expect(
      footnoteOf([assistantMsg("msg_a1", "msg_u1"), assistantMsg("msg_a2", "msg_u1", { time: { created: 30 } })]),
    ).toBeUndefined()
  })

  test("活跃回合(busy 且尾助手已完成、新助手未落地)不出脚注;结算后出", () => {
    const messages = [userMsg("msg_u1", 1000), assistantMsg("msg_a1", "msg_u1")]
    const parts = {
      msg_u1: [textPart("prt_u1", "msg_u1", "开始")],
      msg_a1: [textPart("prt_t1", "msg_a1", "回答")],
    }
    expect(project(messages, parts, "busy").some((row) => row.kind === "footnote")).toBe(false)
    expect(project(messages, parts, "idle").some((row) => row.kind === "footnote")).toBe(true)
  })
})

describe("#568 审计修复:reviewPathOf 安全 workspace-relative 证明(Major-2)", () => {
  const root = "/tmp/workspace"

  test("合法:根下绝对路径剥前缀;本就相对的路径原样;Windows 分隔符归一", () => {
    expect(reviewPathOf("/tmp/workspace/src/a.ts", root)).toBe("src/a.ts")
    expect(reviewPathOf("AGENTS.md", root)).toBe("AGENTS.md")
    expect(reviewPathOf("codepuppy-ui/button.css", root)).toBe("codepuppy-ui/button.css")
    expect(reviewPathOf("/tmp/workspace/src/b.ts", "/tmp/workspace/")).toBe("src/b.ts")
    expect(reviewPathOf("C:\\ws\\src\\a.ts", "C:\\ws")).toBe("src/a.ts")
  })

  test("四形态越根一律 undefined:外部绝对 / ../ 相对 / 盘符 / normalize 逃逸", () => {
    expect(reviewPathOf("/etc/passwd", root)).toBeUndefined()
    expect(reviewPathOf("../escape.ts", root)).toBeUndefined()
    expect(reviewPathOf("src/../../escape.ts", root)).toBeUndefined()
    expect(reviewPathOf("C:/evil/x.ts", root)).toBeUndefined()
    expect(reviewPathOf("C:\\evil\\x.ts", root)).toBeUndefined()
    expect(reviewPathOf("/tmp/workspace/../escape.ts", root)).toBeUndefined()
  })

  test("残留构件 fail-closed:空段 / . 段 / 根本身 / 空目录", () => {
    expect(reviewPathOf("src//a.ts", root)).toBeUndefined()
    expect(reviewPathOf("./a.ts", root)).toBeUndefined()
    expect(reviewPathOf("/tmp/workspace", root)).toBeUndefined()
    expect(reviewPathOf("/tmp/workspace/", root)).toBeUndefined()
    expect(reviewPathOf("a.ts", "")).toBe("a.ts")
  })
})

describe("#568 审计修复:diffsum 畸形条目整条丢弃(minor)", () => {
  test("超长文件名不截断成另一路径、非法/缺失 ±行数不改写为 0 —— 整条丢弃", () => {
    const result = turnDiffsOf(
      userMsg("msg_u1", 1, {
        summary: {
          diffs: [
            { file: "ok.ts", additions: 1, deletions: 0 },
            { file: "x".repeat(500), additions: 1, deletions: 0 },
            { file: "nan.ts", additions: Number.NaN, deletions: 0 },
            { file: "neg.ts", additions: 1, deletions: -3 },
            { file: "missing.ts", additions: 1 },
            { file: "str.ts", additions: "9", deletions: 0 },
          ] as never,
        },
      }),
    )
    expect(result?.files).toEqual([{ file: "ok.ts", additions: 1, deletions: 0 }])
    expect(result?.additions).toBe(1)
    expect(result?.deletions).toBe(0)
  })

  test("全部畸形 → undefined(不渲染空壳行)", () => {
    expect(
      turnDiffsOf(
        userMsg("msg_u2", 1, {
          summary: { diffs: [{ file: "y".repeat(401), additions: 1, deletions: 0 }] as never },
        }),
      ),
    ).toBeUndefined()
  })
})

describe("#1399 回合脚行计时 m:ss(从用户消息 time.created 起算,不是行挂载时刻)", () => {
  test("整秒向下取整;分钟不进位到小时;负值(时钟偏斜)钉 0:00", () => {
    expect(formatTurnElapsed(0)).toBe("0:00")
    expect(formatTurnElapsed(999)).toBe("0:00")
    expect(formatTurnElapsed(3_000)).toBe("0:03")
    expect(formatTurnElapsed(65_000)).toBe("1:05")
    expect(formatTurnElapsed(3_599_999)).toBe("59:59")
    expect(formatTurnElapsed(3_600_000)).toBe("60:00")
    expect(formatTurnElapsed(-5_000)).toBe("0:00")
  })
})

// `#1897` AC-09 T1:同一次云操作的两代记录 —— 原生插件工具 `cloud_<op>`(ADR-055)与 0.2.8 / 0.3.0 的云 MCP 短名 —— 在时间线上
// 是同一个条目:同样的行、同样的产物链接、同样的生图卡。判定不认原生 part 时,原生那一份没有产物行、没有生图卡,当场红。
describe("#1897 T1 两代云工具记录在时间线上是同一个条目", () => {
  const DIGEST = `sha256:${"c".repeat(64)}`
  const native = (op: string) =>
    ({
      identity: { source: "plugin", origin: "codepuppy-cloud", name: `cloud_${op}` },
      technicalId: `cloud_${op}`,
      authority: { kind: "codepuppy-cloud", bindingId: "native:codepuppy-cloud", evidenceDigest: DIGEST },
    }) as ToolPart["display"]
  const legacy = (op: string) =>
    ({
      identity: { source: "mcp", origin: "codepuppy", name: op },
      technicalId: `codepuppy_${op}`,
      authority: { kind: "codepuppy-cloud", bindingId: "mcp:codepuppy", evidenceDigest: DIGEST },
    }) as ToolPart["display"]
  const completed = (input: unknown, output: unknown, title: string) =>
    ({ status: "completed", input, output: JSON.stringify(output), title, metadata: {}, time: { start: 100, end: 1_100 } }) as ToolPart["state"]
  const entry = (display: ToolPart["display"], alias: string, state: ToolPart["state"]) => {
    const rows = project([userMsg("msg_u1", 1000), assistantMsg("msg_a1", "msg_u1")], {
      msg_u1: [textPart("prt_u1", "msg_u1", "跑云任务")],
      msg_a1: [toolPart("prt_c1", "msg_a1", alias, { display, state })],
    })
    return rows.map((row) =>
      row.kind === "artifacts" ? { kind: row.kind, links: row.links } : row.kind === "cloudImage" ? { kind: row.kind, image: row.image } : { kind: row.kind },
    )
  }
  const cases: Array<[string, ToolPart["state"]]> = [
    ["dispatch", completed({ autonomy: "pipeline", kind: "research", input: { question: "q" } }, { schema_version: 1, status: "queued", job_id: "job_t1" }, "dispatch")],
    ["dispatch", completed({ autonomy: "pipeline", kind: "image-generation", input: { prompt: "灯塔" } }, { schema_version: 1, status: "queued", job_id: "job_t1i" }, "dispatch")],
    ["status", completed({ job_id: "job_t1" }, { job_id: "job_t1", status: "completed", artifacts: [{ name: "report.md", id: "art_1" }] }, "status")],
  ]

  test.each(cases)("%s:原生与历史 MCP 两份 part 投影出同样的行", (op, state) => {
    const fresh = entry(native(op), `cloud_${op}`, state)
    expect(entry(legacy(op), `codepuppy_${op}`, state)).toEqual(fresh)
    expect(fresh.some((row) => row.kind === "artifacts" || row.kind === "cloudImage"), op).toBe(op === "status" || JSON.stringify(state).includes("image-generation"))
  })

  test("没有随包清单证明的同名插件工具:不出产物行、不出生图卡(fail-closed)", () => {
    const forged = { ...native("status")!, authority: { kind: "not-asserted" } } as ToolPart["display"]
    const state = cases[2]![1]
    expect(entry(forged, "cloud_status", state).map((row) => row.kind)).not.toContain("artifacts")
  })

  test("同步 cloud_image_generate:完成 = 已落盘的路径与摘要;出错 = 拒绝;结果形状不对 = 没拿到图(不猜路径)", () => {
    const sha256 = "d".repeat(64)
    const generated = cloudImageOf(
      toolPart("prt_g1", "msg_a1", "cloud_image_generate", {
        display: native("image_generate"),
        state: completed({ prompt: "  黄昏的海边灯塔  " }, { saved_path: "/proj/.codepuppy/images/a.png", sha256 }, "image_generate"),
      }),
    )!
    expect(generated).toEqual({ partID: "prt_g1", prompt: "黄昏的海边灯塔", tool: "image_generate", call: { phase: "generated", path: "/proj/.codepuppy/images/a.png", sha256 } })
    expect(cloudImageViewOf(generated.call, null, false)).toEqual({ state: "saved" })
    const failed = cloudImageOf(
      toolPart("prt_g2", "msg_a1", "cloud_image_generate", {
        display: native("image_generate"),
        state: { status: "error", input: { prompt: "灯塔" }, error: JSON.stringify({ code: "account_allowance_exhausted" }), time: { start: 0, end: 1 } } as ToolPart["state"],
      }),
    )!
    expect(failed.call).toMatchObject({ phase: "refused", refusal: "allowance" })
    for (const output of [{ saved_path: "", sha256 }, { saved_path: "/proj/a.png", sha256: "nothex" }, "not-json"]) {
      const odd = cloudImageOf(
        toolPart("prt_g3", "msg_a1", "cloud_image_generate", {
          display: native("image_generate"),
          state: { status: "completed", input: { prompt: "灯塔" }, output: typeof output === "string" ? output : JSON.stringify(output), title: "image_generate", metadata: {}, time: { start: 0, end: 1 } } as ToolPart["state"],
        }),
      )!
      expect(odd.call).toEqual({ phase: "refused", refusal: "other", error: "" })
    }
  })
})

describe("REQ-236 #1552 生图卡:派发调用事实 → cloudImage 行与显示态", () => {
  const facade = (name: string) =>
    ({
      identity: { source: "mcp", origin: "codepuppy", name },
      technicalId: name,
      authority: { kind: "not-asserted" },
    }) as ToolPart["display"]
  const imageInput = { autonomy: "pipeline", kind: "image-generation", input: { prompt: "黄昏时分的海边灯塔" } }
  const dispatch = (state: ToolPart["state"], over: Partial<ToolPart> = {}) =>
    toolPart("prt_d1", "msg_a1", "codepuppy_dispatch", { display: facade("dispatch"), state, ...over })
  const accepted = JSON.stringify({ schema_version: 1, status: "queued", job_id: "job_img1" })
  const done = (output: string, input: unknown = imageInput) =>
    ({ status: "completed", input, output, title: "dispatch", metadata: {}, time: { start: 100, end: 1_100 } }) as ToolPart["state"]
  const turn = (...parts: ToolPart[]) =>
    project([userMsg("msg_u1", 1000), assistantMsg("msg_a1", "msg_u1")], {
      msg_u1: [textPart("prt_u1", "msg_u1", "画一张灯塔")],
      msg_a1: parts,
    })

  test("pending 即出卡(正在提交),挂在回答之后、不进工作过程", () => {
    const pending = dispatch({ status: "pending", input: imageInput, raw: "" } as ToolPart["state"])
    const rows = turn(pending, textPart("prt_t1", "msg_a1", "好的"))
    expect(rows.map((row) => row.kind)).toEqual(["user", "process", "markdown", "cloudImage", "footnote"])
    const card = rows.find((row) => row.kind === "cloudImage")!
    if (card.kind !== "cloudImage") throw new Error("expected cloudImage")
    expect(card.image).toEqual({ partID: "prt_d1", prompt: "黄昏时分的海边灯塔", tool: "dispatch", call: { phase: "submitting" } })
    expect(cloudImageViewOf(card.image.call, null, false)).toEqual({ state: "submitting" })
  })

  test("受理前 error 读这次调用的错误;额度类拒绝带充值入口,连不上与其它拒绝不带", () => {
    const refused = (error: string) =>
      cloudImageOf(dispatch({ status: "error", input: imageInput, error, time: { start: 0, end: 1 } } as ToolPart["state"]))!
    const quota = refused(JSON.stringify({ error: "会员额度已用尽", code: "account_allowance_exhausted" }))
    expect(quota.call).toEqual({
      phase: "refused",
      refusal: "allowance",
      error: JSON.stringify({ error: "会员额度已用尽", code: "account_allowance_exhausted" }),
    })
    expect(cloudImageViewOf(quota.call, null, false)).toEqual({ state: "refused", refusal: "allowance", billing: true })
    const wallet = refused(`Error: ${JSON.stringify({ error: "x", code: "account_wallet_insufficient" })}`)
    expect(cloudImageViewOf(wallet.call, null, false)).toEqual({ state: "refused", refusal: "wallet", billing: true })
    expect(cloudImageViewOf(refused("MCP error -32001: Request timed out").call, null, false)).toEqual({
      state: "refused",
      refusal: "network",
      billing: false,
    })
    expect(cloudImageViewOf(refused(JSON.stringify({ error: "forbidden" })).call, null, false)).toEqual({
      state: "refused",
      refusal: "other",
      billing: false,
    })
    // 模型的文字不参与判定:同一回合里助手说「已经画好了」,卡片仍是「没有开始」。
    const rows = turn(
      dispatch({ status: "error", input: imageInput, error: "fetch failed", time: { start: 0, end: 1 } } as ToolPart["state"]),
      textPart("prt_t1", "msg_a1", "图片已经画好并保存了"),
    )
    const card = rows.find((row) => row.kind === "cloudImage")!
    if (card.kind !== "cloudImage") throw new Error("expected cloudImage")
    expect(card.image.call.phase).toBe("refused")
  })

  test("各交付态映射:排队 / 生成中(计时起点 = 受理时刻)/ 正在保存 / 出图 / 任务失败 / 取消 / 没存到本机", () => {
    const image = cloudImageOf(dispatch(done(accepted)))!
    expect(image.call).toEqual({ phase: "accepted", runId: "job_img1", acceptedAt: 1_100 })
    const call = image.call
    const run = (job: string, delivery: "pending" | "downloading" | "saved" | "failed", extra: object = {}) => ({
      job: { status: job, ...extra },
      delivery: { status: delivery },
    })
    expect(cloudImageViewOf(call, null, false)).toEqual({ state: "queued", since: 1_100 })
    expect(cloudImageViewOf(call, run("unknown", "pending"), false)).toEqual({ state: "queued", since: 1_100 })
    expect(cloudImageViewOf(call, run("queued", "pending"), false)).toEqual({ state: "queued", since: 1_100 })
    expect(cloudImageViewOf(call, run("running", "pending"), false)).toEqual({ state: "running", since: 1_100 })
    expect(cloudImageViewOf(call, run("completed", "downloading"), false)).toEqual({ state: "saving" })
    // 宿主在慢速自动重取(pending + 瞬态原因,cloud-run-tracker I6):卡片说「正在保存」,不出没存到本机 / 重新下载。
    expect(
      cloudImageViewOf(call, { job: { status: "completed" }, delivery: { status: "pending", failure: { scope: "download", code: "network" } } }, false),
    ).toEqual({ state: "saving" })
    expect(cloudImageViewOf(call, run("completed", "saved"), false)).toEqual({ state: "saved" })
    expect(cloudImageViewOf(call, run("failed", "saved", { code: "image_safety_rejected" }), false)).toEqual({
      state: "failed",
      reason: "safety",
    })
    expect(cloudImageViewOf(call, run("failed", "saved", { code: "image_backend_unavailable" }), false)).toEqual({
      state: "failed",
      reason: "upstream",
    })
    expect(cloudImageViewOf(call, run("failed", "saved"), false)).toEqual({ state: "failed", reason: "other" })
    expect(cloudImageViewOf(call, run("cancelled", "saved"), false)).toEqual({ state: "cancelled" })
    const failed = (scope: string, code: string) => ({
      job: { status: "completed" },
      delivery: { status: "failed" as const, failure: { scope, code } },
    })
    expect(cloudImageViewOf(call, failed("download", "network"), false)).toEqual({
      state: "undelivered",
      reason: "network",
      retryable: true,
    })
    expect(cloudImageViewOf(call, failed("verify", "sha256-mismatch"), false)).toMatchObject({ reason: "incomplete" })
    expect(cloudImageViewOf(call, failed("download", "unauthorized"), false)).toMatchObject({ reason: "auth", retryable: true })
    expect(cloudImageViewOf(call, failed("download", "not-found"), false)).toMatchObject({ reason: "gone", retryable: false })
    expect(cloudImageViewOf(call, failed("download", "over-limit"), false)).toMatchObject({ reason: "full", retryable: false })
    expect(cloudImageViewOf(call, failed("register", "disk"), false)).toMatchObject({ reason: "register", retryable: true })
    // 本机核验通过是最强的事实:tracker 还没给状态(重载后)也直接出图。
    expect(cloudImageViewOf(call, null, true)).toEqual({ state: "saved" })
    expect(cloudImageViewOf(call, failed("download", "network"), true)).toEqual({ state: "saved" })
  })

  test("kind 不精确 / 非第一方 identity / 不是 dispatch 一律不出行", () => {
    const wrongKind = { autonomy: "pipeline", kind: "image-generation.prompt", input: { prompt: "x" } }
    expect(cloudImageOf(dispatch(done(accepted, wrongKind)))).toBeUndefined()
    expect(
      cloudImageOf(
        dispatch(done(accepted), {
          display: {
            identity: { source: "plugin", origin: "codepuppy", name: "dispatch" },
            technicalId: "cloud_dispatch",
            authority: { kind: "not-asserted" },
          } as ToolPart["display"],
        }),
      ),
    ).toBeUndefined()
    expect(cloudImageOf(dispatch(done(accepted), { display: undefined }))).toBeUndefined()
    expect(cloudImageOf(dispatch(done(accepted), { display: facade("status") }))).toBeUndefined()
    const rows = turn(dispatch(done(accepted, wrongKind)))
    expect(rows.some((row) => row.kind === "cloudImage")).toBe(false)
  })

  test("同回合取代产物链接行:同一任务的 await 产物行不重复出现,别的任务照常出行", () => {
    const awaitOut = (jobId: string) =>
      JSON.stringify({ job_id: jobId, status: "completed", artifacts: [{ id: `art_${jobId}_0_deadbeef`, name: "lighthouse.png" }] })
    const awaited = (id: string, jobId: string) =>
      toolPart(id, "msg_a1", "codepuppy_await", {
        display: facade("await"),
        state: { status: "completed", input: { job_id: jobId }, output: awaitOut(jobId), title: "await", metadata: {}, time: { start: 0, end: 1 } },
      })
    const rows = turn(dispatch(done(accepted)), awaited("prt_w1", "job_img1"), awaited("prt_w2", "job_other"))
    expect(rows.filter((row) => row.kind === "cloudImage")).toHaveLength(1)
    const artifactRows = rows.filter((row) => row.kind === "artifacts")
    expect(artifactRows).toHaveLength(1)
    if (artifactRows[0]!.kind !== "artifacts") throw new Error("expected artifacts")
    expect(artifactRows[0]!.links[0]!.runId).toBe("job_other")
  })
})

// ── REQ-236 `#1553` AC4:用户气泡上方附件卡的读取结果 ────────────────────────────────────────
describe("#1553 附件卡读取结果:只按会话里的真实读取调用与逐服务状态派生", () => {
  const DIR = "/Users/me/proj"
  const UUID = "0b8c7f9e-1d2a-4c3b-9e8f-7a6b5c4d3e2f"
  const docMeta = { v: 1, name: "需求说明 v3.docx", mime: "application/x-docx", size: 942_080, path: `attachments/${UUID}/需求说明 v3.docx`, reader: "word" }
  const pdfMeta = { v: 1, name: "合同.pdf", mime: "application/pdf", size: 10, path: `attachments/${UUID}/合同.pdf`, reader: "pdf" }
  const staged = (id: string, messageID: string, meta: object) =>
    textPart(id, messageID, "", { synthetic: true, metadata: { "codepuppy.attachment": meta } })
  const readCall = (id: string, messageID: string, path: string, over: { origin?: string; name?: string; state?: object } = {}) =>
    toolPart(id, messageID, "codepuppy-word_read_docx", {
      display: { identity: { source: "mcp", origin: over.origin ?? "codepuppy-word", name: over.name ?? "read_docx" }, technicalId: "codepuppy-word_read_docx", authority: { kind: "not-asserted" } },
      state: { status: "completed", input: { path }, output: '{"paragraphs":["x"]}', title: "", metadata: {}, time: { start: 0, end: 1 }, ...over.state },
    } as Partial<ToolPart>)
  const absolute = `${DIR}/${PROJECT_HIDDEN_DIR}/attachments/${UUID}/需求说明 v3.docx`
  const readsOf = (rows: readonly TimelineRow[], index = 0) => {
    const user = rows.filter((row) => row.kind === "user")[index]
    if (!user || user.kind !== "user") throw new Error("expected user row")
    return user.attachments.map((a) => (a.read?.kind === "failed" ? `failed:${a.read.reason}` : (a.read?.kind ?? "-")))
  }
  const run = (parts: Record<string, Part[]>, opts: { status?: string; services?: Record<string, unknown>; messages?: Message[] } = {}) =>
    projectTimelineRows({
      messages: opts.messages ?? [userMsg("msg_u1", 1000), assistantMsg("msg_a1", "msg_u1")],
      partsOf: (id) => parts[id] ?? [],
      status: opts.status ?? "idle",
      attachments: { directory: DIR, services: opts.services },
    })
  const connected = { "codepuppy-word": { status: "connected" }, "codepuppy-pdf": { status: "connected" } }

  test("「已读取」⇔ 同会话有该读取工具的成功调用且路径经同一规范化后相等;路径不同 / 第三方同名工具 / 别名同名都不算", () => {
    const base = { msg_u1: [textPart("prt_u", "msg_u1", "看看"), staged("prt_s", "msg_u1", docMeta)] }
    expect(readsOf(run({ ...base, msg_a1: [readCall("prt_t", "msg_a1", absolute.replace("/attachments/", "//attachments/./"))] }, { services: connected }))).toEqual(["read"])
    expect(readsOf(run({ ...base, msg_a1: [readCall("prt_t", "msg_a1", absolute.replace("需求说明", "别的"))] }, { services: connected }))).toEqual(["not-read"])
    expect(readsOf(run({ ...base, msg_a1: [readCall("prt_t", "msg_a1", absolute, { origin: "my-word" })] }, { services: connected }))).toEqual(["not-read"])
    expect(readsOf(run({ ...base, msg_a1: [readCall("prt_t", "msg_a1", absolute, { name: "write_docx" })] }, { services: connected }))).toEqual(["not-read"])
    const alias = toolPart("prt_t", "msg_a1", "codepuppy-word_read_docx", { state: { status: "completed", input: { path: absolute }, output: "", title: "", metadata: {}, time: { start: 0, end: 1 } } })
    expect(readsOf(run({ ...base, msg_a1: [alias] }, { services: connected }))).toEqual(["not-read"])
  })

  test("同一会话后面的回合(「重新读取」发出的那条)读成功了,先前那张卡也是「已读取」", () => {
    const messages = [userMsg("msg_u1", 1000), assistantMsg("msg_a1", "msg_u1"), userMsg("msg_u2", 2000), assistantMsg("msg_a2", "msg_u2")]
    const parts = {
      msg_u1: [textPart("prt_u", "msg_u1", "看看"), staged("prt_s", "msg_u1", docMeta)],
      msg_a1: [textPart("prt_x", "msg_a1", "没读")],
      msg_u2: [textPart("prt_u2", "msg_u2", "请读取附件"), staged("prt_s2", "msg_u2", docMeta)],
      msg_a2: [readCall("prt_t", "msg_a2", absolute)],
    }
    const rows = run(parts, { messages, services: connected })
    expect([readsOf(rows, 0), readsOf(rows, 1)]).toEqual([["read"], ["read"]])
  })

  test("工具报错 ⇒ 读取失败(超时单列);read_pdf 每页空串 ⇒ 读到 0 字,有字 ⇒ 已读取", () => {
    const base = { msg_u1: [textPart("prt_u", "msg_u1", "看看"), staged("prt_s", "msg_u1", docMeta)] }
    const failed = (error: string) => readCall("prt_t", "msg_a1", absolute, { state: { status: "error", input: { path: absolute }, error, time: { start: 0, end: 1 } } })
    expect(readsOf(run({ ...base, msg_a1: [failed("File is not a zip file")] }, { services: connected }))).toEqual(["failed:unreadable"])
    expect(readsOf(run({ ...base, msg_a1: [failed("MCP error -32001: Request timed out")] }, { services: connected }))).toEqual(["failed:timeout"])
    // 引擎 mcp/index.ts 的原文:调用时服务不在(没启动 / 已失败)⇒ 是读取工具没起来,不是文件打不开。
    expect(readsOf(run({ ...base, msg_a1: [failed('MCP server "codepuppy-word" is not available: spawn ENOENT')] }, { services: connected }))).toEqual(["failed:not-running"])
    const pdfPath = `${DIR}/${PROJECT_HIDDEN_DIR}/attachments/${UUID}/合同.pdf`
    const pdfCall = (output: string) =>
      readCall("prt_t", "msg_a1", pdfPath, { origin: "codepuppy-pdf", name: "read_pdf", state: { output } })
    const pdfBase = { msg_u1: [textPart("prt_u", "msg_u1", "看看"), staged("prt_s", "msg_u1", pdfMeta)] }
    expect(readsOf(run({ ...pdfBase, msg_a1: [pdfCall(JSON.stringify({ path: pdfPath, pages: ["", " \n"] }))] }, { services: connected }))).toEqual(["empty"])
    expect(readsOf(run({ ...pdfBase, msg_a1: [pdfCall(JSON.stringify({ path: pdfPath, pages: ["", "第 2 页"] }))] }, { services: connected }))).toEqual(["read"])
  })

  test("没有读取调用:读取工具不可用 ⇒ 读取失败(没有启动);回合在跑 ⇒ 准备中 / 等助手读取;回合结束 ⇒ 这一轮没有读取", () => {
    const parts = { msg_u1: [textPart("prt_u", "msg_u1", "看看"), staged("prt_s", "msg_u1", docMeta)] }
    const running = [userMsg("msg_u1", 1000), assistantMsg("msg_a1", "msg_u1", { time: { created: 10 } })]
    expect(readsOf(run(parts, { services: {} }))).toEqual(["failed:not-running"])
    expect(readsOf(run(parts, { services: { "codepuppy-word": { status: "failed", error: "spawn ENOENT" } }, status: "busy", messages: running }))).toEqual(["failed:not-running"])
    expect(readsOf(run(parts, { services: { "codepuppy-word": { status: "disabled" } } }))).toEqual(["failed:not-running"])
    expect(readsOf(run(parts, { services: { "codepuppy-word": { status: "pending" } }, status: "busy", messages: running }))).toEqual(["waiting"])
    expect(readsOf(run(parts, { services: connected, status: "busy", messages: running }))).toEqual(["saved"])
    expect(readsOf(run(parts, { services: connected }))).toEqual(["not-read"])
    // 状态还没取到:不下「失败」的结论。
    expect(readsOf(run(parts, { services: undefined }))).toEqual(["not-read"])
    expect(readsOf(run(parts, { services: undefined, status: "busy", messages: running }))).toEqual(["saved"])
  })

  test("#1653 audit: a reader backing off after tools/list timeout is unavailable, not waiting", () => {
    const parts = { msg_u1: [textPart("prt_u", "msg_u1", "看看"), staged("prt_s", "msg_u1", docMeta)] }
    const messages = [userMsg("msg_u1", 1000), assistantMsg("msg_a1", "msg_u1", { time: { created: 10 } })]
    // MCP.index's sanitized status after SDK RequestTimeout; no extra protocol fields.
    expect(readsOf(run(parts, { services: { "codepuppy-word": { status: "pending", error: "Failed to get tools (timeout)" } }, status: "busy", messages }))).toEqual(["failed:not-running"])
  })

  test("文本「已随消息发出」、图片带缩略图源;重载(从持久化的 JSON 再投影一次)状态不变;读取结果变了行的 rev 跟着变", () => {
    const parts: Record<string, Part[]> = {
      msg_u1: [
        textPart("prt_u", "msg_u1", "看看"),
        filePart("prt_i", "msg_u1"),
        filePart("prt_m", "msg_u1", { mime: "text/plain", filename: "纪要.md", url: "data:text/plain;base64,aGVsbG8=" }),
        staged("prt_s", "msg_u1", docMeta),
      ],
      msg_a1: [readCall("prt_t", "msg_a1", absolute)],
    }
    const rows = run(parts, { services: connected })
    const user = rows[0]!
    if (user.kind !== "user") throw new Error("expected user row")
    expect(user.attachments.map((a) => [a.name, a.media, a.read?.kind ?? "-", a.url ?? "-", a.size])).toEqual([
      ["screenshot.png", "image", "-", "data:image/png;base64,xxxx", 3],
      ["纪要.md", "file", "sent", "-", 5],
      ["需求说明 v3.docx", "file", "read", "-", 942_080],
    ])
    expect(user.attachments[2]!.staged).toEqual(docMeta as never)
    const reloaded = JSON.parse(JSON.stringify(parts)) as Record<string, Part[]>
    expect(readsOf(run(reloaded, { services: connected }))).toEqual(["-", "sent", "read"])
    const unread = run({ msg_u1: parts.msg_u1! }, { services: connected })[0]!
    expect(unread.kind === "user" && unread.rev !== user.rev).toBe(true)
  })

  // DESIGN-v033 §4.11.2 (#1960), §10 R25:a Code Mode read whose output masking hid keeps `attachment` (the staged
  // relative path, set by ext only for this session's real attachment) instead of its input; it still counts as read.
  test("#1960 经 Code Mode 的读取被遮盖隐藏后,凭 attachment 事实仍算「已读取」;别的附件的 attachment 不算", () => {
    const base = { msg_u1: [textPart("prt_u", "msg_u1", "看看"), staged("prt_s", "msg_u1", docMeta)] }
    const execute = (toolCalls: object[]) =>
      toolPart("prt_x", "msg_a1", "execute", {
        state: { status: "completed", input: { code: "…" }, output: "Secret masking failed", title: "", metadata: { output: "Secret masking failed", toolCalls }, time: { start: 0, end: 1 } },
      } as Partial<ToolPart>)
    const hidden = (attachment: string, status = "completed") => execute([{ tool: "codepuppy-word.read_docx", status, attachment }])
    expect(readsOf(run({ ...base, msg_a1: [hidden(docMeta.path)] }, { services: connected }))).toEqual(["read"])
    expect(readsOf(run({ ...base, msg_a1: [hidden(docMeta.path, "error")] }, { services: connected }))).toEqual(["failed:unreadable"])
    expect(readsOf(run({ ...base, msg_a1: [hidden(`attachments/${UUID}/别的.docx`)] }, { services: connected }))).toEqual(["not-read"])
    expect(readsOf(run({ ...base, msg_a1: [execute([{ tool: "my-word.read_docx", status: "completed", attachment: docMeta.path }])] }, { services: connected }))).toEqual(["not-read"])
    // The unmasked path is read as before: the inner call's input path.
    expect(readsOf(run({ ...base, msg_a1: [execute([{ tool: "codepuppy-word.read_docx", status: "completed", input: { path: absolute } }])] }, { services: connected }))).toEqual(["read"])
  })
})


describe("A4 trusted hub parts become main-backed timeline cards", () => {
  const display = (name: string) => ({
    identity: { source: "plugin", origin: "@codepuppy/ext", name: `codepuppy_hub_${name}` },
    technicalId: `alias_${name}`,
    authority: { kind: "codepuppy-bundled", bindingId: "verified-bundle", evidenceDigest: "verified-digest" },
    readable: `codepuppy:hub_${name}`,
  }) as ToolPart["display"]
  const turn = (part: ToolPart) => project([userMsg("u", 1), assistantMsg("a", "u")], { a: [part] })

  test("D4 trusted create uses the same install card and persisted main identity without draft bytes", () => {
    const part = toolPart("create", "a", "unrelated-alias", {
      display: display("create"),
      state: { status: "completed", input: { searchId: "searched", name: "my-report", description: "My report", files: [{ path: "skills/report/SKILL.md", text: "private-draft-body" }] }, output: "Created and installed", title: "create", time: { start: 1, end: 2 }, metadata: { requestId: "request_create", packageId: "mine:my-report" } },
    })
    const row = turn(part).find(row => row.kind === "hubInstall")
    expect(row?.kind).toBe("hubInstall")
    if (row?.kind !== "hubInstall") throw Error("no create card")
    expect(row.install).toMatchObject({ operation: "install", name: "my-report", requestId: "request_create", packageId: "mine:my-report", phase: "completed" })
    expect(JSON.stringify(row)).not.toContain("private-draft-body")
    expect(reuseTimelineRows(turn(part), turn(part)).find(row => row.kind === "hubInstall")?.key).toBe(row.key)
    const trusted = display("create")!
    for (const proof of [undefined, { ...trusted, authority: { kind: "not-asserted" } }, { ...trusted, readable: "codepuppy:hub_install" }, { ...trusted, identity: { ...trusted.identity, source: "mcp" } }]) {
      expect(turn({ ...part, display: proof as ToolPart["display"] }).some(row => row.kind === "hubInstall")).toBe(false)
    }
  })

  test("A4 running search and install carry progress identity; completed part retains packageId for remount", () => {
    const search = toolPart("search", "a", "unrelated-alias", { display: display("search"), state: { status: "running", input: { query: "playwright" }, time: { start: 1 } } as ToolPart["state"] })
    const card = turn(search).find(row => row.kind === "hubInstall")
    expect(card?.kind).toBe("hubInstall")
    if (card?.kind !== "hubInstall") throw Error("no hub card")
    expect(card.install).toMatchObject({ operation: "search", name: "playwright", phase: "running" })
    const install = toolPart("install", "a", "unrelated-alias", { display: display("install"), state: { status: "completed", input: { id: "candidate-main-id" }, output: "submitted; result pending", title: "install", time: { start: 1, end: 2 }, metadata: { requestId: "request_install", packageId: "package-main-id" } } })
    const result = turn(install).find(row => row.kind === "hubInstall")
    expect(result?.kind).toBe("hubInstall")
    if (result?.kind !== "hubInstall") throw Error("no hub card")
    expect(result.install).toMatchObject({ operation: "install", requestId: "request_install", packageId: "package-main-id", result: "submitted; result pending" })
    const again = reuseTimelineRows(turn(install), turn(install))
    expect(again.find(row => row.kind === "hubInstall")?.key).toBe(result.key)
  })

  // 执行反馈 AC-10:当次安装结局只认工具结算时写回的阶段(committed / failed);只有安装进度(submitted)的历史留作未确认。
  test("执行反馈 AC-10 the persisted install stage rides on the card: committed and failed stay, submitted-only history keeps submitted, unverified carries none", () => {
    const install = (metadata: Record<string, unknown>, verified = true) =>
      toolPart("install", "a", "unrelated-alias", {
        ...(verified ? { display: display("install") } : {}),
        state: { status: "completed", input: { id: "candidate-main-id" }, output: "installed; available", title: "install", time: { start: 1, end: 2 }, metadata },
      })
    const cardOf = (part: ToolPart) => {
      const row = turn(part).find(row => row.kind === "hubInstall")
      if (row?.kind !== "hubInstall") throw Error("no hub card")
      return row.install
    }
    expect(cardOf(install({ requestId: "r1", stage: "committed", packageId: "p1" }))).toMatchObject({ stage: "committed", packageId: "p1", phase: "completed" })
    expect(cardOf(install({ requestId: "r1", stage: "failed" })).stage).toBe("failed")
    expect(cardOf(install({ requestId: "r1", stage: "submitted" })).stage).toBe("submitted")
    expect(cardOf(install({ requestId: "r1", stage: "awaiting-approval" })).stage).toBeUndefined()
    expect(cardOf(install({ requestId: "r1" })).stage).toBeUndefined()
    // 未核验的同名工具写下的阶段不作数(#1994 A4)。
    const forged = install({ requestId: "r1", stage: "committed" }, false)
    expect(turn(forged).find(row => row.kind === "hubInstall")).toBeUndefined()
  })

  // 执行反馈 AC-10(R1 审计 #3):卡按这次调用入参里的安装范围读包账本那一份;缺省是所有项目。
  test("执行反馈 AC-10 the verified call's install scope rides on the card; the default stays all projects", () => {
    const install = (input: Record<string, unknown>) =>
      toolPart("install", "a", "unrelated-alias", {
        display: display("install"),
        state: { status: "completed", input, output: "installed; available", title: "install", time: { start: 1, end: 2 }, metadata: { requestId: "r1", stage: "committed", packageId: "p1" } },
      })
    const cardOf = (part: ToolPart) => {
      const row = turn(part).find(row => row.kind === "hubInstall")
      if (row?.kind !== "hubInstall") throw Error("no hub card")
      return row.install
    }
    expect(cardOf(install({ id: "candidate-main-id", scope: "this-project" })).scope).toBe("this-project")
    expect(cardOf(install({ id: "candidate-main-id", scope: "all-projects" })).scope).toBeUndefined()
    expect(cardOf(install({ id: "candidate-main-id" })).scope).toBeUndefined()
    expect(cardOf(install({ id: "candidate-main-id", scope: "elsewhere" })).scope).toBeUndefined()
  })

  // I-10 / 编排器裁决:等待审批与被拒绝的安装都写明要装的名称(本次调用记下的 install),绝不拿候选编号当名字。
  test("I-10 an install awaiting approval names the package and never the candidate id; a declined one is marked declined", () => {
    const metadata = { install: { name: "GitHub", source: "catalog" }, stage: "awaiting-approval" }
    const waiting = toolPart("wait", "a", "unrelated-alias", { display: display("install"), state: { status: "running", input: { id: "cand_abc123" }, metadata, time: { start: 1 } } as ToolPart["state"] })
    const row = turn(waiting).find(row => row.kind === "hubInstall")
    if (row?.kind !== "hubInstall") throw Error("no hub card")
    expect(row.install).toMatchObject({ operation: "install", name: "GitHub", phase: "running", approval: "waiting", source: "catalog" })
    expect(JSON.stringify(row)).not.toContain("cand_abc123")
    const declined = toolPart("declined", "a", "unrelated-alias", { display: display("install"), state: { status: "error", input: { id: "cand_abc123" }, error: "The user declined this tool call", metadata, time: { start: 1, end: 2 } } })
    const no = turn(declined).find(row => row.kind === "hubInstall")
    if (no?.kind !== "hubInstall") throw Error("no hub card")
    expect(no.install).toMatchObject({ name: "GitHub", phase: "error", approval: "declined", source: "catalog" })
    expect(JSON.stringify(no)).not.toContain("cand_abc123")
    // 没记下名称的旧调用也不拿编号顶名字
    const old = toolPart("old", "a", "unrelated-alias", { display: display("install"), state: { status: "running", input: { id: "cand_abc123" }, metadata: {}, time: { start: 1 } } as ToolPart["state"] })
    expect(JSON.stringify(turn(old).find(row => row.kind === "hubInstall"))).not.toContain("cand_abc123")
  })

  test("R14 B10 an errored search keeps its actual tool error instead of a searching card", () => {
    const search = toolPart("aborted-search", "a", "unrelated-alias", { display: display("search"), state: { status: "error", input: { query: "playwright" }, error: "Search aborted", time: { start: 1, end: 2 } } })
    const rows = turn(search)
    expect(rows.some(row => row.kind === "hubInstall")).toBe(false)
    expect(JSON.stringify(rows)).toContain("Search aborted")
  })

  test("A4 same-name third-party, missing/invalid proof and wrong tool identity never read install metadata", () => {
    const trusted = display("install")!
    // #1994:「根本没写快照」不在这里 —— 它是待核实的安装卡(见下一条),同样不读安装元数据。
    for (const proof of [{ ...trusted, authority: { kind: "not-asserted" } }, { ...trusted, authority: { kind: "codepuppy-bundled" } }, { ...trusted, identity: { source: "mcp", origin: "codepuppy", name: "codepuppy_hub_install" } }, { ...trusted, readable: "codepuppy:echo" }, { ...trusted, identity: { ...trusted.identity, name: "other" } }]) {
      const part = toolPart("forged", "a", "codepuppy_hub_install", { display: proof as ToolPart["display"], state: { status: "completed", input: { id: "secret-input" }, output: "secret-output", title: "x", time: { start: 1, end: 2 }, metadata: { requestId: "forged_request", packageId: "forged-package" } } })
      expect(turn(part).some(row => row.kind === "hubInstall")).toBe(false)
    }
  })

  // #1994:没有显示快照的安装调用照样是安装卡,但只标「待核实」—— 它记下的安装元数据一个字也不读。
  test("a hub install call without a display snapshot is an unverified install card that reads no install metadata", () => {
    const part = toolPart("bare", "a", "codepuppy_hub_install", { display: undefined, state: { status: "completed", input: { id: "secret-input", name: "Supabase" }, output: "secret-output", title: "x", time: { start: 1, end: 2 }, metadata: { requestId: "forged_request", packageId: "forged-package", install: { name: "forged", source: "catalog" } } } })
    const row = turn(part).find(row => row.kind === "hubInstall")
    expect(row).toMatchObject({ kind: "hubInstall", install: { operation: "install", name: "Supabase", phase: "completed", unverified: true } })
    for (const leaked of ["forged_request", "forged-package", "secret-output", "forged", "catalog"]) expect(JSON.stringify(row)).not.toContain(leaked)
  })
})

describe("脚注词元数按界面语言写(AC-07:不再硬写英文「24k」)", () => {
  test("中文写「万」、英文写 K,小数照语言;zht 取繁体标签", () => {
    expect(formatTokenCount(24_000, "zh")).toBe("2.4万")
    expect(formatTokenCount(24_000, "en")).toBe("24K")
    expect(formatTokenCount(950, "zh")).toBe("950")
    expect(formatTokenCount(1_500_000, "zh")).toBe("150万")
    expect(formatTokenCount(24_000, "zht")).toBe(formatTokenCount(24_000, "zh-Hant"))
    expect(formatTokenCount(24_000, "zh")).not.toMatch(/k$/i)
  })
})


test("original-path media cards survive reload without claiming that an attachment was already read", () => {
  const media = { kind: "video", path: "/outside/talk.mp4", name: "talk.mp4", bytes: 2_000_000_000, durationMs: null }
  const part = textPart("media", "user", "", { synthetic: true, metadata: { "codepuppy.media": media } })
  const cards = timelineAttachmentsOf([part], () => ({ tools: [], turnActive: false, directory: "/another-project" }))
  expect(cards).toHaveLength(1)
  expect(cards[0]).toMatchObject({ name: "talk.mp4", size: media.bytes, localMedia: media })
  expect(cards[0]!.read).toBeUndefined()
})
