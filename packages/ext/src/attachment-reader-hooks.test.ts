// REQ-236 `#1553` AC3 —— 暂存附件的读取指令:工具 id 由 mcpEffectiveName 推导、路径是 attachmentAbsolutePath 算出的绝对路径;
// 读取工具不可用时改为如实告知;指令每个字都由登记簿解释;renderer 用同一个函数判「已读取」。
import { describe, expect, test } from "bun:test"
import {
  ATTACHMENT_METADATA_KEY,
  attachmentAbsolutePath,
  type StagedAttachmentMeta,
} from "../../ui-mac/src/shared/attachment-path"
import { attachmentReadOf } from "../../ui-mac/src/renderer/codepuppy-ui/session-timeline/timeline-attachments"
import { createAttachmentReaderHooks, createSessionStagedAttachments, mediaAttachmentOfText, mediaInstruction, attachmentInstruction } from "./attachment-reader-hooks"
import { mcpEffectiveName } from "./policy/identity"
import { explainAttachmentBlock } from "./context-injection"

const DIR = "/Users/me/项目 A"
const UUID = "0b8c7f9e-1d2a-4c3b-9e8f-7a6b5c4d3e2f"
const meta = (over: Partial<StagedAttachmentMeta> = {}): StagedAttachmentMeta => ({
  v: 1,
  name: "季度复盘.docx",
  mime: "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
  size: 2048,
  path: `attachments/${UUID}/季度复盘.docx`,
  reader: "word",
  ...over,
})
const stagedPart = (m: StagedAttachmentMeta, id = "prt_02") => ({
  id,
  sessionID: "ses_1",
  messageID: "msg_1",
  type: "text",
  text: "",
  synthetic: true,
  metadata: { [ATTACHMENT_METADATA_KEY]: m },
})
const connected = { "codepuppy-word": { status: "connected" }, "codepuppy-pdf": { status: "connected" } }

describe("attachmentInstruction", () => {
  test("读取工具就绪:工具 id = mcpEffectiveName(第一方服务名, 远端工具名),path = attachmentAbsolutePath(实例目录, 记录路径)", () => {
    const text = attachmentInstruction(meta(), DIR, connected)
    expect(text).toContain(mcpEffectiveName("codepuppy-word", "read_docx"))
    expect(text).toContain("codepuppy-word_read_docx")
    expect(text).toContain(attachmentAbsolutePath(DIR, meta().path))
    expect(explainAttachmentBlock(text)).toEqual({ ok: true, id: "attachment.read", kind: "wrapper" })
    const pdf = attachmentInstruction(meta({ reader: "pdf", path: `attachments/${UUID}/a.pdf` }), DIR, connected)
    expect(pdf).toContain("codepuppy-pdf_read_pdf")
  })
  test("准备中(pending)与状态读不到:照常叫模型去读,不替读取工具下「不可用」的结论", () => {
    expect(explainAttachmentBlock(attachmentInstruction(meta(), DIR, { "codepuppy-word": { status: "pending" } }))).toMatchObject({ id: "attachment.read" })
    expect(explainAttachmentBlock(attachmentInstruction(meta(), DIR, undefined))).toMatchObject({ id: "attachment.read" })
  })
  test("读取工具不可用:没装 / 停用 ⇒ missing,启动失败 ⇒ failed;都点名文件、不给工具 id 与路径", () => {
    for (const [services, id] of [
      [{}, "attachment.unavailable.missing"],
      [{ "codepuppy-word": { status: "disabled" } }, "attachment.unavailable.missing"],
      [{ "codepuppy-word": { status: "failed", error: "spawn ENOENT", code: "spawn_failed" } }, "attachment.unavailable.failed"],
      [{ "codepuppy-word": { status: "needs_auth" } }, "attachment.unavailable.failed"],
    ] as const) {
      const text = attachmentInstruction(meta(), DIR, services)
      expect(explainAttachmentBlock(text), JSON.stringify(services)).toEqual({ ok: true, id, kind: "template" })
      expect(text).toContain("季度复盘.docx")
      expect(text).not.toContain("read_docx")
      expect(text).toContain("如实告诉用户")
    }
  })
  test("ext 写进指令的路径与 renderer 判「已读取」用的是同一个函数:模型照抄指令里的路径(哪怕多了 // 或 ./)即判已读", () => {
    const path = attachmentAbsolutePath(DIR, meta().path)
    expect(attachmentInstruction(meta(), DIR, connected)).toContain(path)
    const call = (input: string) => ({
      type: "tool",
      display: { identity: { source: "mcp", origin: "codepuppy-word", name: "read_docx" } },
      state: { status: "completed", input: { path: input }, output: "{}" },
    })
    const read = (input: string) => attachmentReadOf(meta(), { directory: DIR, tools: [call(input) as never], turnActive: false }).kind
    expect(read(path)).toBe("read")
    expect(read(path.replace("/attachments/", "//attachments/./"))).toBe("read")
    expect(read(path.replace("季度复盘", "别的"))).toBe("not-read")
  })
})

// ── `#1665` I11':暂存附件随消息带一个小号 `data:` 文件部件,引擎渲染出的文本部件由 ext 认出 ─────────────────────────
// 渲染用的是**上游真的** toLLMMessages(packages/core/src/session/runner/to-llm-message.ts),不是手写的替身:
// 部件形状一变(比如引擎不再写「Attached file: <文件名>」),这里当场红。
import { toLLMMessages } from "../../core/src/session/runner/to-llm-message.ts"
import { STAGED_ATTACHMENT_PART_MIME, STAGED_ATTACHMENT_PART_NAME, stagedAttachmentPart } from "./staged-attachment-part"
import { stagedAttachmentOfText } from "./attachment-reader-hooks"

/** composer 发的那个部件,经引擎存成的样子(data:base64 解开、MIME 嗅成 text/plain、inline 来源)。 */
const storedFile = (m: unknown, name = STAGED_ATTACHMENT_PART_NAME) => {
  const part = stagedAttachmentPart(m)
  return { data: part.uri.slice(part.uri.indexOf(",") + 1), mime: "text/plain", name, source: { type: "inline" } }
}
const rendered = (files: unknown[], text = "") =>
  toLLMMessages([{ id: "msg_i11", time: { created: 1 }, type: "user", text, files } as never], { providerID: "p", id: "m" } as never)

describe("I11' 暂存附件部件", () => {
  test("构造器:data: URI 只装这条 StagedAttachmentMeta 的 JSON(UTF-8 文件名原样),MIME 是 text/plain,文件名是登记的固定值", () => {
    const part = stagedAttachmentPart(meta())
    expect(part.name).toBe("codepuppy-attachment.json")
    expect(STAGED_ATTACHMENT_PART_MIME).toBe("text/plain")
    expect(part.uri.startsWith("data:text/plain;base64,")).toBe(true)
    expect(JSON.parse(Buffer.from(part.uri.slice(part.uri.indexOf(",") + 1), "base64").toString("utf8"))).toEqual(meta())
  })

  test("上游把它渲染成一段文本部件;只有附件的消息也留在请求里;ext 从这段字认回同一条 meta", () => {
    const only = rendered([storedFile(meta())])
    expect(only).toHaveLength(1)
    const content = (only[0] as unknown as { content: Array<{ type: string; text: string }> }).content
    expect(content.map((part) => part.type)).toEqual(["text"])
    expect(content[0]!.text.startsWith(`\n\nAttached file: ${STAGED_ATTACHMENT_PART_NAME}\n\n`)).toBe(true)
    expect(stagedAttachmentOfText(content[0]!.text)).toEqual(meta())
    const withText = (rendered([storedFile(meta({ reader: "pdf", name: "a.pdf", path: `attachments/${UUID}/a.pdf` }))], "读一下") [0] as unknown as {
      content: Array<{ text: string }>
    }).content
    expect(withText.map((part) => stagedAttachmentOfText(part.text)?.reader)).toEqual([undefined, "pdf"])
  })

  test("认不出就不动:别的文件名、坏 JSON、不合形的 meta(路径不在 attachments/<uuid>/ 下)、普通文字", () => {
    const textOf = (files: unknown[]) => (rendered(files)[0] as unknown as { content: Array<{ text: string }> }).content[0]!.text
    expect(stagedAttachmentOfText(textOf([storedFile(meta(), "notes.json")]))).toBeUndefined()
    expect(stagedAttachmentOfText(textOf([{ ...storedFile(meta()), data: Buffer.from("{not json").toString("base64") }]))).toBeUndefined()
    expect(stagedAttachmentOfText(textOf([storedFile(meta({ path: "../../etc/passwd" }))]))).toBeUndefined()
    expect(stagedAttachmentOfText("Attached file: codepuppy-attachment.json")).toBeUndefined()
    expect(stagedAttachmentOfText("hello")).toBeUndefined()
  })
})


test("media metadata becomes a registered local instruction with the original path and no installation step", async () => {
  const media = { kind: "audio" as const, name: "会议.mp3", path: "/outside/project/会议.mp3", bytes: 2_000_000_000, durationMs: null }
  const text = `\n\nAttached file: codepuppy-media.json\n\n${JSON.stringify(media)}`
  expect(mediaAttachmentOfText(text)).toEqual(media)
  expect(mediaAttachmentOfText(text.replace("codepuppy-media.json", "other.json"))).toBeUndefined()
  const instruction = mediaInstruction(media, { "codepuppy-video": { status: "connected" } })
  expect(explainAttachmentBlock(instruction)).toEqual({ ok: true, id: "media.read", kind: "wrapper" })
  // 直接调转写:拖入的附件不先查 info(多一步模型往返),info/画面/OCR 只在问题需要时用。
  expect(instruction).toContain(`call codepuppy-video_transcript with source ${JSON.stringify({ kind: "path", path: media.path })} directly; no info call is needed first`)
  expect(instruction).not.toContain("codepuppy-video_info")
  expect(instruction).toContain(JSON.stringify({ kind: "path", path: media.path }))
  expect(instruction).not.toContain(".code-puppy")
  expect(explainAttachmentBlock(mediaInstruction(media, {}))).toMatchObject({ id: "media.unavailable" })
  expect(mediaInstruction(media, {})).toContain("do not invent content or ask them to install")
  class UserMessage {
    role = "user"
    content: unknown[]
    constructor(fields: Record<string, unknown>) { this.content = fields.content as unknown[] }
  }
  const original = new UserMessage({ content: [{ type: "text", text }] })
  const event = { messages: [original] }
  await createAttachmentReaderHooks({ directory: "/different/project", mcpStatus: async () => ({ "codepuppy-video": { status: "connected" } }) }).context(event)
  expect(event.messages[0]!.content).toEqual([{ type: "text", text: instruction }])
  expect(original.content).toEqual([{ type: "text", text }])
})

// DESIGN-v033 §4.11.2 (#1960): the hook that recognises a staged attachment registers it for that session, so masking can
// keep the read's `attachment` fact. Red if nothing is registered, if another session sees it, or if a path that only fits
// the attachments/<uuid>/ grammar counts without having been staged (grammar is no exemption, S3).
test("#1960 a staged attachment the context hook recognises is registered for its own session, by its real path", async () => {
  class UserMessage {
    role = "user"
    content: unknown[]
    constructor(fields: Record<string, unknown>) { this.content = fields.content as unknown[] }
  }
  const staged = createSessionStagedAttachments(DIR)
  const text = `\n\nAttached file: ${STAGED_ATTACHMENT_PART_NAME}\n\n${JSON.stringify(meta())}`
  const event = { sessionID: "ses_1", messages: [new UserMessage({ content: [{ type: "text", text }] })] }
  await createAttachmentReaderHooks({ directory: DIR, mcpStatus: async () => connected, stage: staged.stage }).context(event)
  const absolute = attachmentAbsolutePath(DIR, meta().path)
  expect(staged.attachmentOf("ses_1", absolute)).toBe(meta().path)
  expect(staged.attachmentOf("ses_1", absolute.replace("/attachments/", "//attachments/./"))).toBe(meta().path)
  expect(staged.attachmentOf("ses_2", absolute)).toBeUndefined()
  expect(staged.attachmentOf("ses_1", attachmentAbsolutePath(DIR, `attachments/${UUID}/别的.docx`))).toBeUndefined()
  expect(staged.attachmentOf("ses_1", 42)).toBeUndefined()
})
