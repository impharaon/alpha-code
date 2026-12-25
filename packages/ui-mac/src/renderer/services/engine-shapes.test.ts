import { expect, test } from "bun:test"
import { ATTACHMENT_METADATA_KEY } from "../../../../ext/host/shared/attachment-path"
import { stagedAttachmentPart } from "../../../../ext/src/staged-attachment-part"
import { toMessages } from "./engine-shapes"

// 引擎把 `data:` 附件存成什么样由 packages/ext/src/upstream-probes/turn.test.ts 的 P7 对真引擎判;这里判由它还原出附件卡。
test("a stored staged attachment comes back as its card, and a file of another name does not", () => {
  const meta = { v: 1, name: "q3.pdf", mime: "application/pdf", size: 3, path: "attachments/00000000-0000-4000-8000-000000000001/q3.pdf", reader: "pdf" }
  const { uri, name } = stagedAttachmentPart(meta)
  const stored = (called: string) => [
    { id: "msg_1", type: "user", text: "reply plainly", time: { created: 1 }, files: [{ mime: "text/plain", name: called, data: uri.split(",")[1], source: { type: "inline" } }] },
  ]
  const metas = (called: string) =>
    toMessages("ses_1", stored(called) as never)
      .flatMap((message) => message.parts)
      .flatMap((part) => ("metadata" in part && part.metadata?.[ATTACHMENT_METADATA_KEY] ? [part.metadata[ATTACHMENT_METADATA_KEY]] : []))
  expect(metas(name)).toEqual([meta])
  expect(metas("notes.json")).toEqual([])
})
