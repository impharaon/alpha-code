// 一次本机运行的同次结果(SPEC-desktop-execution-feedback AC-03 / BR-03,DESIGN §4.2):原回合 = 原输入到下一条人工输入之前;
// 合成的后继输入仍归原回合;人工追问后写的文件归后续回合;暂存未唤起 / 还要撤回的运行不给会话入口。
import { expect, test } from "bun:test"
import type { Part } from "../../../shared/engine-types"
import type { SessionMessageWithParts } from "../../codepuppy-ui/session-rail/artifacts/local-artifacts"
import { openableRunSession, originalReply, originalTurn, readRunResult } from "./run-result"

const DIR = "/Users/me/proj"
const builtin = (name: string) => ({ identity: { source: "builtin", origin: "", name }, technicalId: name, authority: { kind: "not-asserted" }, location: { kind: "local" } })
const text = (value: string, synthetic = false) => ({ id: `t-${value}`, type: "text", text: value, ...(synthetic ? { synthetic: true } : {}) }) as unknown as Part
const write = (path: string, end: number) =>
  ({ id: `w-${path}`, type: "tool", tool: "write", callID: path, state: { status: "completed", input: { path, filePath: path, content: "x" }, metadata: {}, time: { start: end - 1, end } }, display: builtin("write") }) as unknown as Part
const user = (id: string, ...parts: Part[]): SessionMessageWithParts => ({ info: { id, role: "user" } as never, parts })
const assistant = (id: string, ...parts: Part[]): SessionMessageWithParts => ({ info: { id, role: "assistant" } as never, parts })

const session = [
  user("msg_prompt", text("这是无人值守的定时任务…")),
  assistant("msg_a1", write("report.md", 10), text("中间说明")),
  user("msg_callback", text("云任务回流", true)),
  assistant("msg_a2", write("summary.md", 20), text("站会摘要已写好")),
  user("msg_human", text("再改一下标题")),
  assistant("msg_a3", write("later.md", 30), text("改好了")),
]

test("原回合止于下一条人工输入;合成的回流仍归原回合", () => {
  expect(originalTurn(session, "msg_prompt").map((message) => message.info.id)).toEqual(["msg_prompt", "msg_a1", "msg_callback", "msg_a2"])
  expect(originalReply(originalTurn(session, "msg_prompt"))).toBe("站会摘要已写好")
})

test("找不到原输入 ⇒ 空,不推测;旧记录没有 promptId ⇒ 这次运行新建的会话里第一条人工输入起", () => {
  expect(originalTurn(session, "msg_missing")).toEqual([])
  expect(originalTurn(session, undefined).map((message) => message.info.id)).toEqual(["msg_prompt", "msg_a1", "msg_callback", "msg_a2"])
})

test("AC-03 人工追问后产生的文件归后续回合,不进这次运行的同次文件", async () => {
  const result = await readRunResult({ directory: DIR, sessionID: "ses", promptId: "msg_prompt" }, async () => session)
  expect(result.found && result.reply).toBe("站会摘要已写好")
  expect(result.found && result.files.map((file) => file.path)).toEqual(["summary.md", "report.md"])
})

test("暂存未唤起、停止后原输入还要撤回的运行不给会话入口;已唤起的与旧记录照常", () => {
  const target = { kind: "local-session" as const, engine: "interactive" as const, sessionID: "ses" }
  expect(openableRunSession({ target, association: { directory: DIR, activation: "not-requested" } })).toBeUndefined()
  expect(openableRunSession({ target, association: { directory: DIR, activation: "requested", endRequest: "user-stop" }, stage: "stop" })).toBeUndefined()
  expect(openableRunSession({ target, association: { directory: DIR, activation: "requested" }, stage: "result" })).toBe("ses")
  expect(openableRunSession({ target })).toBe("ses")
  expect(openableRunSession({ target: { kind: "cloud-job", jobId: "j" } })).toBeUndefined()
})

test("会话里跑的 shell 命令(用户消息 + `${id}:assistant` bash 回执)不切原回合;之后的回复与文件仍归这次运行", async () => {
  const shell: SessionMessageWithParts[] = [
    user("msg_prompt", text("这是无人值守的定时任务…")),
    user("msg_sh", text("printf shell-interjection")),
    assistant("msg_sh:assistant"),
    assistant("msg_a1", write("report.md", 10), text("已写好")),
  ]
  expect(originalTurn(shell, "msg_prompt").map((message) => message.info.id)).toEqual(["msg_prompt", "msg_sh", "msg_sh:assistant", "msg_a1"])
  const result = await readRunResult({ directory: DIR, sessionID: "ses", promptId: "msg_prompt" }, async () => shell)
  expect(result.found && result.reply).toBe("已写好")
  expect(result.found && result.files.map((file) => file.path)).toEqual(["report.md"])
})

test("原输入已不在原会话里(编辑重发移走)⇒ found:false,不拿会话里后来的回复与文件冒充这次运行", async () => {
  const edited = [user("msg_edit", text("改过的输入")), assistant("msg_b1", write("later.md", 30), text("人工回合的回复"))]
  expect(await readRunResult({ directory: DIR, sessionID: "ses", promptId: "msg_prompt" }, async () => edited)).toEqual({ found: false })
})
