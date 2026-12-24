import { expect, test } from "bun:test"
import { attachmentAbsolutePath, type StagedAttachmentMeta } from "../../../../../ext/host/shared/attachment-path"
import { attachmentInstruction } from "../../../../../ext/src/attachment-reader-hooks"
import { attachmentReadOf } from "./timeline-attachments"

const DIR = "/Users/me/项目 A"
const meta: StagedAttachmentMeta = {
  v: 1,
  name: "季度复盘.docx",
  mime: "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
  size: 2048,
  path: "attachments/0b8c7f9e-1d2a-4c3b-9e8f-7a6b5c4d3e2f/季度复盘.docx",
  reader: "word",
}

test("ext 写进指令的路径与 renderer 判「已读取」用的是同一个函数:模型照抄指令里的路径(哪怕多了 // 或 ./)即判已读", () => {
  const path = attachmentAbsolutePath(DIR, meta.path)
  expect(attachmentInstruction(meta, DIR, { "codepuppy-word": { status: "connected" } })).toContain(path)
  const call = (input: string) => ({
    type: "tool",
    display: { identity: { source: "mcp", origin: "codepuppy-word", name: "read_docx" } },
    state: { status: "completed", input: { path: input }, output: "{}" },
  })
  const read = (input: string) => attachmentReadOf(meta, { directory: DIR, tools: [call(input) as never], turnActive: false }).kind
  expect(read(path)).toBe("read")
  expect(read(path.replace("/attachments/", "//attachments/./"))).toBe("read")
  expect(read(path.replace("季度复盘", "别的"))).toBe("not-read")
})
