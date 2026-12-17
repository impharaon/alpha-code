// #1502: real timeline/projection/Markdown/CSS, with recorded and sanitized part shapes.
// 正文经 features/timeline 的 RichMarkdown 渲染(它自带样式),不需要额外的 Markdown 提供者。
// `?sample=a4`:执行反馈 AC-07 的脱敏历史(早先成功轮含长代码/宽表 + 两次空回答),输入框用页内 textarea 代替。
import { render } from "solid-js/web"
import { setLocale } from "../src/renderer/i18n"
import { SessionTimelineView } from "../src/renderer/codepuppy-ui/session-timeline/session-timeline-view"
import { projectTimelineRows } from "../src/renderer/codepuppy-ui/session-timeline/timeline-model"
import samples from "./session-timeline-selection.fixture.json"

setLocale("zh")

const actions = document.getElementById("actions")!

function a4Sample() {
  const session = "ses_a4"
  const assistant = (id: string, parentID: string, created: number) => ({
    parentID,
    role: "assistant",
    mode: "build",
    agent: "build",
    path: { cwd: "/tmp/a4-sample", root: "/tmp/a4-sample" },
    cost: 0,
    tokens: { total: 0, input: 0, output: 0, reasoning: 0, cache: { write: 0, read: 0 } },
    modelID: "fixture",
    providerID: "fixture",
    time: { created, completed: created + 1000 },
    finish: "stop",
    id,
    sessionID: session,
  })
  const user = (id: string, created: number) => ({
    role: "user",
    time: { created },
    agent: "build",
    model: { providerID: "fixture", modelID: "fixture" },
    summary: { diffs: [] },
    id,
    sessionID: session,
  })
  const longLine = `bun run --cwd packages/ui-mac test ${"--filter execution-feedback-wide-content ".repeat(12)}--end-of-long-command`
  const columns = ["检查项", "栏宽", "字号", "横滚范围", "状态", "备注一", "备注二", "备注三"]
  const table = [
    `| ${columns.join(" | ")} |`,
    `| ${columns.map(() => "---").join(" | ")} |`,
    `| 连续空回合 | packages/ui-mac/src/renderer/codepuppy-ui/session-timeline/session-timeline.css | 18px | 无横滚 | 通过 | packages/ui-mac/test-component/session-timeline-selection.browser.tsx | ${"列内容 ".repeat(4)} | 表格最右端 |`,
  ].join("\n")
  const answer = ["长命令与排版检查结果。", "```sh", longLine, "```", "", table, "", "后续正文：宽内容之后的普通段落。"].join("\n")
  const messages = [
    user("msg_a4_u1", 1000),
    assistant("msg_a4_a1", "msg_a4_u1", 2000),
    user("msg_a4_u2", 20_000),
    assistant("msg_a4_a2", "msg_a4_u2", 21_000),
    user("msg_a4_u3", 30_000),
    assistant("msg_a4_a3", "msg_a4_u3", 31_000),
  ]
  const text = (id: string, messageID: string, value: string) => ({ type: "text", text: value, id, messageID, sessionID: session })
  const parts = [
    text("prt_a4_u1", "msg_a4_u1", "给我长命令和检查表"),
    { type: "reasoning", text: "核对宽内容的排版", time: { start: 2050, end: 2090 }, id: "prt_a4_r1", messageID: "msg_a4_a1", sessionID: session },
    { ...text("prt_a4_a1", "msg_a4_a1", answer), time: { start: 2100, end: 2900 } },
    text("prt_a4_u2", "msg_a4_u2", "hi"),
    text("prt_a4_u3", "msg_a4_u3", "请再试一次"),
  ]
  return { messages, parts }
}

const a4 = new URLSearchParams(location.search).get("sample") === "a4"
const data = a4 ? a4Sample() : samples
let composer: HTMLTextAreaElement | undefined
if (a4) {
  composer = document.createElement("textarea")
  composer.id = "composer"
  composer.setAttribute("aria-label", "会话输入框")
  composer.value = "未发送的草稿"
  document.body.append(composer)
}

render(
  () => (
    <SessionTimelineView
      rows={projectTimelineRows({
        messages: data.messages as never,
        partsOf: (id) => data.parts.filter((part) => part.messageID === id) as never,
        status: "idle",
      })}
      ready={true}
      epoch={a4 ? "a4-sample" : "selection-sample"}
      emptyTitle="Selection sample"
      history={{ more: false, loading: false }}
      onLoadOlder={() => Promise.resolve()}
      intents={{
        openFile: (intent) => (actions.textContent = `file:${intent.path}`),
        focusArtifact: (intent) => (actions.textContent = `artifact:${intent.name}`),
        editUserMessage: (intent) => (actions.textContent = `edit:${intent.text}`),
        ...(composer
          ? {
              focusPrompt: () => {
                actions.textContent = "focus-prompt"
                composer!.focus()
              },
            }
          : {}),
      }}
    />
  ),
  document.getElementById("root")!,
)
