import { describe, expect, test } from "bun:test"
import { sha256Hex } from "@codepuppy/kernel"
import {
  createSessionReviewComments,
  reviewCommentChipLabel,
  reviewCommentOutdated,
  reviewDiffFingerprint,
  serializeReviewComments,
  type ReviewLineComment,
} from "./session-review-comments"

const PATCH = ["--- a.ts", "+++ a.ts", "@@ -1,1 +1,1 @@", "-old", "+new", ""].join("\n")

function input(note: string, overrides: Partial<ReviewLineComment> = {}): Omit<ReviewLineComment, "id" | "revision" | "createdAt"> {
  return {
    file: "src/a.ts",
    side: "new",
    line: 1,
    kind: "add",
    snippet: "new",
    source: { turnMessageID: "msg_u1", diffFingerprint: reviewDiffFingerprint(PATCH) },
    note,
    ...overrides,
  }
}

describe("#1958 session review comment store", () => {
  test("add / update / remove per session key; update bumps the revision only when the note changes", () => {
    const store = createSessionReviewComments()
    const a = store.add("s1", input("first"))
    store.add("s2", input("other session"))
    expect(a.revision).toBe(1)
    expect(store.list("s1").map((c) => c.note)).toEqual(["first"])
    expect(store.list("s2").map((c) => c.note)).toEqual(["other session"])

    store.update("s1", a.id, "first, edited")
    expect(store.list("s1")[0]).toMatchObject({ id: a.id, note: "first, edited", revision: 2 })
    store.update("s1", a.id, "first, edited")
    expect(store.list("s1")[0]!.revision).toBe(2)

    store.remove("s1", a.id)
    expect(store.list("s1")).toEqual([])
    expect(store.list("s2")).toHaveLength(1)
  })

  test("several comments on one line, and no count limit (unlike the draft stash LRU)", () => {
    const store = createSessionReviewComments()
    for (let i = 0; i < 600; i += 1) store.add("s1", input(`note ${i}`))
    expect(store.list("s1")).toHaveLength(600)
    expect(new Set(store.list("s1").map((c) => c.id)).size).toBe(600)
  })

  test("consume clears only the claimed (id, revision) pairs: edits and additions made in flight survive", () => {
    const store = createSessionReviewComments()
    const kept = store.add("s1", input("will be edited while sending"))
    const sent = store.add("s1", input("sent as claimed"))
    const claim = store.claim("s1")
    expect(claim).toEqual([
      { id: kept.id, revision: 1 },
      { id: sent.id, revision: 1 },
    ])

    store.update("s1", kept.id, "edited after the claim")
    const added = store.add("s1", input("written while sending"))
    store.consume("s1", claim)

    expect(store.list("s1").map((c) => c.id)).toEqual([kept.id, added.id])
    expect(store.list("s1")[0]!.note).toBe("edited after the claim")
  })
})

describe("#1958 anchors, outdated and the chip label", () => {
  test("fingerprint is the sha256 of the patch text", () => {
    expect(reviewDiffFingerprint(PATCH)).toBe(sha256Hex(new TextEncoder().encode(PATCH)))
    expect(reviewDiffFingerprint(PATCH)).toBe(reviewDiffFingerprint(`${PATCH}`))
  })

  test("current only while the turn and that file's patch both match", () => {
    const store = createSessionReviewComments()
    const comment = store.add("s1", input("n"))
    const diff = (patch: string) => ({ file: "src/a.ts", patch, additions: 1, deletions: 1, status: "modified" })
    expect(reviewCommentOutdated(comment, { messageID: "msg_u1", diffs: [diff(PATCH)] })).toBe(false)
    // A later turn.
    expect(reviewCommentOutdated(comment, { messageID: "msg_u2", diffs: [diff(PATCH)] })).toBe(true)
    // Same turn, the file's change moved on.
    expect(reviewCommentOutdated(comment, { messageID: "msg_u1", diffs: [diff(PATCH.replace("+new", "+newer"))] })).toBe(true)
    // The file is gone from the turn; no turn at all.
    expect(reviewCommentOutdated(comment, { messageID: "msg_u1", diffs: [] })).toBe(true)
    expect(reviewCommentOutdated(comment, undefined)).toBe(true)
  })

  test("chip label: base name, line and the first 24 characters of the note", () => {
    expect(reviewCommentChipLabel({ file: "src/deep/file.ts", line: 42, note: "短评" })).toBe('file.ts:42 · "短评"')
    const long = "这一段逻辑在空数组时会越界读取,需要先判空再取第一个元素"
    expect(reviewCommentChipLabel({ file: "a.ts", line: 3, note: long })).toBe(`a.ts:3 · "${[...long].slice(0, 24).join("")}…"`)
  })
})

describe("#1958 serialized <review-comments> block (fixed format)", () => {
  const comment = (overrides: Partial<ReviewLineComment>): ReviewLineComment => ({
    id: "c1",
    revision: 1,
    createdAt: 0,
    ...input("把这个超时改成可配置"),
    ...overrides,
  })

  test("current and outdated entries, hunk fenced as diff, hunk omitted when absent", () => {
    const hunk = ["@@ -40,3 +40,4 @@", " a", "+b", " c"].join("\n")
    const block = serializeReviewComments([
      { comment: comment({ file: "path/to/file.ts", line: 42, snippet: "  const timeout = 30", hunk }), outdated: true },
      { comment: comment({ file: "b.ts", line: 7, side: "old", kind: "del", snippet: "gone()", note: "为什么删掉" }), outdated: false },
    ])
    expect(block).toBe(
      [
        "<review-comments>",
        "- path/to/file.ts:42 (new, add, outdated)",
        "  >   const timeout = 30",
        "  hunk:",
        "  ```diff",
        "  @@ -40,3 +40,4 @@",
        "   a",
        "  +b",
        "   c",
        "  ```",
        "  note: 把这个超时改成可配置",
        "- b.ts:7 (old, del)",
        "  > gone()",
        "  note: 为什么删掉",
        "</review-comments>",
      ].join("\n"),
    )
  })

  test("a backtick fence inside the hunk lengthens the outer fence; content is not escaped", () => {
    const hunk = ["@@ -1,1 +1,1 @@", "-```js", "+````ts"].join("\n")
    const block = serializeReviewComments([{ comment: comment({ hunk, snippet: "````ts" }), outdated: false }])!
    expect(block).toContain("  `````diff\n  @@ -1,1 +1,1 @@\n  -```js\n  +````ts\n  `````\n")
    expect(block).toContain("  > ````ts")
  })

  test("multi-line notes keep their lines; no comments = no block", () => {
    const block = serializeReviewComments([{ comment: comment({ note: "第一行\n第二行" }), outdated: false }])!
    expect(block).toContain("  note: 第一行\n    第二行\n</review-comments>")
    expect(serializeReviewComments([])).toBeUndefined()
  })
})
