// 唯一预览的历史(DESIGN §4.2):打开截掉前进段并追加、同一内容原地替换、前后只在已有条目间移动。
import { describe, expect, test } from "bun:test"
import { canGoBack, canGoForward, currentSource, EMPTY_HISTORY, goBack, goForward, openSource, sourceKey, sourceTitle, type PreviewSource } from "./preview-history"

const ws = { serverKey: "local", directory: "/p" }
const file = (relPath: string): PreviewSource => ({ kind: "WorkspaceFile", workspace: ws, relPath })
const artifact = (artifactId: string, name?: string): PreviewSource => ({
  kind: "RunArtifact",
  workspace: ws,
  runId: "run-1",
  artifactId,
  ...(name ? { cloudMeta: { id: artifactId, name } } : {}),
})

describe("PreviewHistory", () => {
  test("新历史为空,不能前后翻", () => {
    expect(EMPTY_HISTORY).toEqual({ entries: [], cursor: -1 })
    expect(currentSource(EMPTY_HISTORY)).toBeUndefined()
    expect(canGoBack(EMPTY_HISTORY) || canGoForward(EMPTY_HISTORY)).toBe(false)
  })

  test("依次打开 → 当前是最后一个;后退再打开新的,前进段被截掉", () => {
    let h = openSource(EMPTY_HISTORY, file("a.md"))
    h = openSource(h, artifact("x"))
    h = openSource(h, file("b.csv"))
    expect(currentSource(h)).toEqual(file("b.csv"))
    h = goBack(goBack(h))
    expect(currentSource(h)).toEqual(file("a.md"))
    expect(canGoBack(h)).toBe(false)
    expect(canGoForward(h)).toBe(true)
    h = goForward(h)
    expect(currentSource(h)).toEqual(artifact("x"))
    h = openSource(h, file("c.pdf"))
    expect(h.entries.map(sourceKey)).toEqual([file("a.md"), artifact("x"), file("c.pdf")].map(sourceKey))
    expect(canGoForward(h)).toBe(false)
  })

  test("再次打开当前内容不新增条目;云产物补到的元数据替换当前项", () => {
    let h = openSource(EMPTY_HISTORY, artifact("x"))
    h = openSource(h, artifact("x", "报告.docx"))
    expect(h.entries.length).toBe(1)
    expect(sourceTitle(currentSource(h)!)).toBe("报告.docx")
  })

  test("越界的前后翻原样返回", () => {
    const h = openSource(EMPTY_HISTORY, file("a.md"))
    expect(goBack(h)).toBe(h)
    expect(goForward(h)).toBe(h)
  })

  test("来源身份区分工作区:同一路径在两个项目里是两项", () => {
    const other: PreviewSource = { kind: "WorkspaceFile", workspace: { serverKey: "local", directory: "/q" }, relPath: "a.md" }
    expect(sourceKey(other)).not.toBe(sourceKey(file("a.md")))
  })

  test("富块快照的标题按围栏种类", () => {
    const snap: PreviewSource = { kind: "RichBlockSnapshot", workspace: ws, sessionID: "s", messageID: "m", blockKey: "b1", contentHash: "h", markdown: "```chart\n{}\n```\n" }
    expect(sourceTitle(snap)).toBe("图表")
  })

  test("#1503 内联图片:同名的两张按 part 区分成两项,同一张再打开不新增;标题是名字", () => {
    const png = (partID: string): PreviewSource => ({ kind: "InlineMedia", workspace: ws, sessionID: "s", partID, name: "image/png", mime: "image/png", url: "data:image/png;base64,AA==" })
    let h = openSource(EMPTY_HISTORY, png("prt_a"))
    h = openSource(h, png("prt_b"))
    h = openSource(h, png("prt_b"))
    expect(h.entries.map((entry) => (entry as { partID: string }).partID)).toEqual(["prt_a", "prt_b"])
    expect(sourceTitle(png("prt_a"))).toBe("image/png")
  })
})
