// 对话页各种样子的数据:正在做、正在回答、步骤摊开、出错、排队、提问、很长的一段。
// 与原生端截图(codepuppy-desktop/tests/support/chats.rs)同一套问题、步骤与回答。
/** 比出厂窗口窄的那一页:左栏还在,输入框里放不下所有键。 */
export const NARROW = 760

const ASKED = "把周报里的错字改掉，再看看还缺什么"
const FIRST = "我先看看文件夹里有什么。"
const DONE = "改好了，**notes.txt** 里的错字只有一处：\n\n- 「原声窗口」改成了「原生窗口」\n\n周报还缺两样：下周的安排，和每件事是谁做的。要我补上吗？"
/** 每一步:工具、给它的东西、它说的话;`error` 是没有做成的那一步。 */
const STEPS = [
  { name: "shell", input: { command: "ls", description: "列出文件夹里的文件" }, said: "notes.txt\nweekly.md\n" },
  { name: "read", input: { path: "notes.txt" }, said: "1: 原声窗口已经画出来\n2: 输入法可以组字\n" },
  { name: "grep", input: { pattern: "原声" }, said: "notes.txt:1: 原声窗口已经画出来" },
  { name: "edit", input: { path: "notes.txt", oldString: "原声窗口", newString: "原生窗口" }, said: "Edited file successfully." },
  { name: "read", input: { path: "todo.txt" }, error: "File not found: todo.txt" },
]
const RUNNING = { name: "shell", input: { command: "sleep 60", description: "数一数周报有几个字" } }
const WAITING = ["顺便把标题改成「第四周周报」", "改完给我看看全文"]
const QUESTION = { header: "周报给谁看", question: "这份周报给谁看？我按他关心的来写。", options: [{ label: "部门负责人", description: "先说结果，再说下周" }, { label: "项目组", description: "写清楚每件事是谁做的" }] }
const LONG = 12

const display = (name: string) => ({ identity: { source: "builtin", origin: "", name }, technicalId: name, authority: { kind: "not-asserted" }, location: { kind: "local" } })

export function chatOf(page: string, given: { now: number; session: string; agent: string; model: object }) {
  const { now, session, agent, model } = given
  const isRunning = ["chat-working", "chat-answering", "chat-queue", "chat-question"].includes(page)
  const user = (at: number, text: string) => ({ id: `msg_${String(at * 2).padStart(3, "0")}`, type: "user", text, time: { created: now - 60_000 + at * 1000 } })
  const answer = (at: number, content: unknown[], more: object = {}, completed = true) => ({ id: `msg_${String(at * 2 + 1).padStart(3, "0")}`, type: "assistant", agent, model, content, ...more, time: { created: now - 59_500 + at * 1000, ...(completed ? { completed: now - 5000 } : {}) } })
  const text = (words: string) => ({ type: "text", text: words })
  const step = (one: { name: string; input: object; said?: string; error?: string }, at: number) => ({
    type: "tool",
    id: `call_${at}`,
    name: one.name,
    state: one.error
      ? { status: "error", input: one.input, error: { type: "tool.failed", message: one.error }, metadata: { codepuppyDisplay: display(one.name) } }
      : one.said
        ? { status: "completed", input: one.input, content: [text(one.said)], metadata: { ...(one.name === "shell" ? { exit: 0 } : {}), codepuppyDisplay: display(one.name) } }
        : { status: "running", input: one.input, metadata: { codepuppyDisplay: display(one.name) } },
    time: { created: now - 50_000 + at * 1000, ran: now - 50_000 + at * 1000, ...(one.said || one.error ? { completed: now - 49_500 + at * 1000 } : {}) },
  })
  const work = [text(FIRST), ...STEPS.map(step)]
  const asks = { name: "question", input: { questions: [QUESTION] } }
  const messages: Record<string, unknown[]> = {
    "chat-working": [user(0, ASKED), answer(0, [...work, step(RUNNING, STEPS.length)], {}, false)],
    "chat-queue": [user(0, ASKED), answer(0, [...work, step(RUNNING, STEPS.length)], {}, false)],
    "chat-answering": [user(0, ASKED), answer(0, [...work, text(DONE.slice(0, 48))], {}, false)],
    "chat-steps": [user(0, ASKED), answer(0, [...work, text(DONE)])],
    "chat-narrow": [user(0, ASKED), answer(0, [...work, text(DONE)])],
    "chat-error": [user(0, ASKED), answer(0, work, { error: { type: "provider.invalid-request", message: "nobody scripted an answer", status: 400 } })],
    "chat-question": [user(0, ASKED), answer(0, [step(asks, 0)], {}, false)],
    "chat-long": Array.from({ length: LONG }, (_, at) => [user(at, `第 ${at + 1} 件事怎么写？`), answer(at, [text(`第 ${at + 1} 件事先写结果，再写怎么做到的。\n\n- 结果用一句话\n- 过程不超过三行\n\n需要的话，我把它接到周报的后面。`)])]).flat(),
  }
  return {
    isRunning,
    messages: messages[page],
    inbox: page === "chat-queue" ? WAITING.map((words, at) => ({ id: `msg_9${at}`, type: "user", payload: { text: words }, delivery: "queue", time: { created: now - 1000 + at } })) : [],
    forms:
      page === "chat-question"
        ? [{ id: "frm_1", sessionID: session, title: "Questions", metadata: { kind: "question", tool: { messageID: "msg_001", id: "call_0" } }, fields: [{ key: "q0", title: QUESTION.header, description: QUESTION.question, type: "string", options: QUESTION.options.map((option) => ({ value: option.label, ...option })), custom: true }] }]
        : [],
    agents: page === "composer-files" ? ["general", "explore", "docs"].map((id) => ({ id, mode: "subagent", description: "写文档:报告、规范、设计说明、README、分析。产出物是文字,不跑那份为终端抠字数的基座提示词。" })) : [],
    // 引擎 2.6.7 自带的三条命令;前两条的说明由界面自己写。
    commands: page === "composer-commands" ? [{ name: "init", description: "guided AGENTS.md setup" }, { name: "review", description: "review changes" }, { name: "goal", description: "keep working until an objective is met [pause|resume|clear]" }] : [],
  }
}
