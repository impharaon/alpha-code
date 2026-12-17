// DESIGN-local-session-artifacts §4.1/§4.2 —— 本机产物推导的纯函数判据。part 形状取自真引擎经生产适配器读回的消息页
// (local-artifacts.engine.cases.ts 实跑:write 的入参 path/filePath 与 codepuppyDisplay → display、patch 的
// metadata.files[] {relativePath, type:"add"}、subagent 的 metadata.sessionId、execute 的 metadata.toolCalls[])。
import { describe, expect, test } from "bun:test"
import type { Part } from "../../../../shared/engine-types"
import { SCOPE_ANCESTRY_MAX_DEPTH } from "./artifacts-core"
import { localArtifactsRevision, readLocalArtifacts, scanLocalArtifacts, type SessionMessageWithParts } from "./local-artifacts"

const DIR = "/Users/me/proj"
const builtin = (name: string) => ({ identity: { source: "builtin", origin: "", name }, technicalId: name, authority: { kind: "not-asserted" }, location: { kind: "local" } })
let seq = 0
const tool = (name: string, state: Record<string, unknown>, extra: Record<string, unknown> = {}) =>
  ({ id: `prt_${++seq}`, sessionID: "s", messageID: "m", type: "tool", tool: name, callID: `c${seq}`, state, ...extra }) as unknown as Part
const write = (path: string, end: number, status = "completed") =>
  tool("write", { status, input: { path, filePath: path, content: "x" }, metadata: {}, time: { start: end - 1, end } }, { display: builtin("write") })
const patchAdd = (files: Array<{ relativePath: string; type: string }>, end: number) =>
  tool("patch", { status: "completed", input: { patchText: "" }, metadata: { files }, time: { start: end - 1, end } }, { display: builtin("patch") })
const documentPart = (sourcePath: string, end: number, status = "completed", artifactPath = sourcePath, outcome?: string) =>
  tool("codepuppy_document", { status, input: { action: "render" }, metadata: { codepuppyDocument: { schemaVersion: 1, artifact: { checkId: "check", kind: artifactPath === sourcePath ? "xlsx" : "design", sourcePath, sourceSha256: "a".repeat(64), artifactPath, artifactSha256: "b".repeat(64) }, ...(outcome ? { outcome } : {}) } }, time: { start: end - 1, end } }, { display: { identity: { source: "plugin", origin: "/bundle/ext/server.js", name: "codepuppy_document" }, technicalId: "codepuppy_document", authority: { kind: "codepuppy-bundled", bindingId: "document-tool", evidenceDigest: "a".repeat(64) }, readable: "codepuppy:document", location: { kind: "local" } } })
const subagent = (child: string, end: number) =>
  tool("subagent", { status: "completed", input: { agent: "general", subagent_type: "general" }, metadata: { sessionID: child, sessionId: child }, time: { start: end - 1, end } }, { display: builtin("subagent") })
const page = (...parts: Part[]): SessionMessageWithParts[] => [{ info: { id: "msg", sessionID: "s", role: "assistant" } as never, parts }]

describe("scanLocalArtifacts", () => {
  test("三条来源各认一份;失败的、未完成的、第三方冒名的、编辑已有文件的不认", () => {
    const scan = scanLocalArtifacts(
      DIR,
      "ses",
      page(
        documentPart(`${DIR}/out/q3.xlsx`, 10),
        documentPart(`${DIR}/out/failed.xlsx`, 11, "error"),
        write("page.html", 20),
        write("draft.md", 21, "error"),
        tool("write", { status: "completed", input: { path: "fake.md" }, metadata: {}, time: { start: 1, end: 22 } }, { display: { ...builtin("write"), identity: { source: "mcp", origin: "x", name: "write" } } }),
        tool("edit", { status: "completed", input: { filePath: "README.md" }, metadata: {}, time: { start: 1, end: 23 } }, { display: builtin("edit") }),
        patchAdd([{ relativePath: "notes/plan.md", type: "add" }, { relativePath: "old.md", type: "update" }], 30),
      ),
    )
    expect(scan.items.map((item) => [item.path, item.name, item.writtenAt])).toEqual([
      ["out/q3.xlsx", "q3.xlsx", 10],
      ["page.html", "page.html", 20],
      ["notes/plan.md", "plan.md", 30],
    ])
  })

  test("pending and failed inspections retain actual source/design artifacts, while intermediates and malformed receipts stay hidden", () => {
    const good = documentPart(`${DIR}/poster.html`, 1, "completed", `${DIR}/poster.png`)
    const malformed = documentPart(`${DIR}/fake.xlsx`, 2)
    if (malformed.type !== "tool" || malformed.state.status !== "completed") throw Error("invalid fixture")
    const metadata = (malformed.state.metadata as { codepuppyDocument: { artifact: { artifactSha256: string } } }).codepuppyDocument
    metadata.artifact.artifactSha256 = "not-a-hash"
    const untrusted = documentPart(`${DIR}/spoof.xlsx`, 2)
    if (untrusted.type !== "tool") throw Error("invalid fixture")
    untrusted.display = { ...builtin("codepuppy_document"), identity: { source: "mcp", origin: "external", name: "codepuppy_document" } } as never
    const scan = scanLocalArtifacts(DIR, "ses", page(good, malformed, untrusted, documentPart(`${DIR}/.document-output/check/1/preview.png`, 3), write(".document-output/work.md", 4), documentPart(`${DIR}/sub/.document-output/check/1/preview.png`, 4), tool("shell", { status: "completed", input: { command: "make other.xlsx" }, metadata: {}, time: { start: 1, end: 5 } })))
    expect(scan.items.map((item) => item.path)).toEqual(["poster.html", "poster.png"])
  })

  test("会话目录外与 .. 逃逸不收;代码 / JSON 不收,图片 / CSV / 纯文本 / PDF 收", () => {
    const scan = scanLocalArtifacts(
      DIR,
      "ses",
      page(
        write("/Users/me/other/notes.md", 1),
        write("../proj-sibling/notes.md", 2),
        write(`${DIR}/../proj2/x.md`, 3),
        write("src/app.ts", 4),
        write("config.json", 5),
        write("chart.png", 6),
        write("data.csv", 7),
        write("notes.txt", 8),
        write(`${DIR}/./docs//guide.pdf`, 9),
      ),
    )
    expect(scan.items.map((item) => item.path)).toEqual(["chart.png", "data.csv", "notes.txt", "docs/guide.pdf"])
  })

  test("Windows 目录:反斜杠先换成 /", () => {
    const scan = scanLocalArtifacts("C:\\Users\\me\\proj", "ses", page(write("C:\\Users\\me\\proj\\out\\r.md", 1)))
    expect(scan.items.map((item) => item.path)).toEqual(["out/r.md"])
  })

  test("形状不对的 part 跳过、不抛;子代理调用给出子会话 id(去重)", () => {
    const broken = [{ type: "tool", id: "x" }, { type: "tool", id: "y", state: null }, null, { type: "text", text: "hi" }] as unknown as Part[]
    const scan = scanLocalArtifacts(DIR, "ses", [{ info: {} as never, parts: [...broken, subagent("ses_c", 1), subagent("ses_c", 2), write("a.md", 3)] }])
    expect(scan.childSessionIDs).toEqual(["ses_c"])
    expect(scan.items.map((item) => item.path)).toEqual(["a.md"])
  })
})

describe("#1922 文档工具回执随条目带上(DESIGN-v033-plugins-preview-office §4.10)", () => {
  test("结局与该路径的摘要随条目带上;同一路径之后被 write / patch 写过的,回执作废", async () => {
    const pages: Record<string, SessionMessageWithParts[]> = {
      ses: page(
        documentPart(`${DIR}/deck.pptx`, 10, "completed", `${DIR}/deck.pptx`, "rendered"),
        documentPart(`${DIR}/poster.html`, 11, "completed", `${DIR}/poster.png`, "failed"),
        documentPart(`${DIR}/old.xlsx`, 12),
        documentPart(`${DIR}/memo.xlsx`, 13, "completed", `${DIR}/memo.xlsx`, "rendered"),
        patchAdd([{ relativePath: "memo.xlsx", type: "update" }], 14),
        documentPart(`${DIR}/plan.xlsx`, 15, "completed", `${DIR}/plan.xlsx`, "rendered"),
        subagent("ses_c", 16),
      ),
      ses_c: page(write("plan.xlsx", 20)),
    }
    const items = await readLocalArtifacts(DIR, "ses", async (id) => pages[id]!)
    const receipts = Object.fromEntries(items.map((item) => [item.path, item.receipt]))
    expect(receipts["deck.pptx"]).toEqual({ outcome: "rendered", sha256: "b".repeat(64) })
    expect(receipts["poster.html"]).toEqual({ outcome: "failed", sha256: "a".repeat(64) })
    expect(receipts["poster.png"]).toEqual({ outcome: "failed", sha256: "b".repeat(64) })
    expect(receipts["old.xlsx"]).toEqual({ sha256: "b".repeat(64) })
    expect(receipts["memo.xlsx"]).toBeUndefined()
    expect(receipts["plan.xlsx"]).toBeUndefined()
    expect(items.find((item) => item.path === "plan.xlsx")?.sessionID).toBe("ses_c")
  })
})

describe("readLocalArtifacts", () => {
  test("跨会话合并:同一路径只留最近一次;最近在前;子会话的条目记它自己的会话", async () => {
    const pages: Record<string, SessionMessageWithParts[]> = {
      ses: page(write("a.md", 10), subagent("ses_c", 15), write("b.md", 30)),
      ses_c: page(write("a.md", 20), write("c.md", 12)),
    }
    const items = await readLocalArtifacts(DIR, "ses", async (id) => pages[id]!)
    expect(items.map((item) => [item.path, item.writtenAt, item.sessionID])).toEqual([
      ["b.md", 30, "ses"],
      ["a.md", 20, "ses_c"],
      ["c.md", 12, "ses_c"],
    ])
  })

  test("任一会话读失败 ⇒ 整份失败(不出半份清单)", async () => {
    const pages: Record<string, SessionMessageWithParts[]> = { ses: page(write("a.md", 1), subagent("ses_c", 2)) }
    await expect(
      readLocalArtifacts(DIR, "ses", async (id) => {
        if (!pages[id]) throw new Error("session lookup failed")
        return pages[id]!
      }),
    ).rejects.toThrow("session lookup failed")
  })

  test("环与深度:已访问的不再读;最多往下 SCOPE_ANCESTRY_MAX_DEPTH 层", async () => {
    const reads: string[] = []
    const items = await readLocalArtifacts(DIR, "s0", async (id) => {
      reads.push(id)
      const n = Number(id.slice(1))
      return page(write(`d${n}.md`, n), subagent(`s${n + 1}`, n), subagent("s0", n))
    })
    expect(reads).toHaveLength(SCOPE_ANCESTRY_MAX_DEPTH + 1)
    expect(new Set(reads).size).toBe(reads.length)
    expect(items).toHaveLength(SCOPE_ANCESTRY_MAX_DEPTH + 1)
  })
})

describe("localArtifactsRevision", () => {
  test("store 里子会话写成的新文档也改变修订串(子代理写出的文档即时出现)", () => {
    const pages: Record<string, SessionMessageWithParts[]> = { ses: page(write("a.md", 1), subagent("ses_c", 2)), ses_c: [] }
    const before = localArtifactsRevision(DIR, "ses", (id) => pages[id] ?? [])
    expect(before).toBe("a.md@1")
    pages.ses_c = page(write("sub.md", 5))
    expect(localArtifactsRevision(DIR, "ses", (id) => pages[id] ?? [])).toBe("sub.md@5\na.md@1")
  })

  test("#1922 R1 回执作废与回执内容都改变修订串:检查过的文件之后被 patch 改了,或结局 / 摘要不同,面板都要重读", () => {
    const checked = documentPart(`${DIR}/memo.xlsx`, 13, "completed", `${DIR}/memo.xlsx`, "rendered")
    const pages: Record<string, SessionMessageWithParts[]> = { ses: page(checked) }
    const before = localArtifactsRevision(DIR, "ses", (id) => pages[id] ?? [])
    pages.ses = page(checked, patchAdd([{ relativePath: "memo.xlsx", type: "update" }], 14))
    expect(localArtifactsRevision(DIR, "ses", (id) => pages[id] ?? [])).not.toBe(before)
    const pending = localArtifactsRevision(DIR, "ses", () => page(documentPart(`${DIR}/memo.xlsx`, 13, "completed", `${DIR}/memo.xlsx`, "pending")))
    expect(pending).not.toBe(before)
    // 与回执无关的条目照旧(写成的纯文本没有回执)。
    expect(localArtifactsRevision(DIR, "ses", () => page(write("a.md", 1)))).toBe("a.md@1")
  })
})

// SPEC-desktop-execution-feedback AC-03 / BR-03(DESIGN §4.2 第 1 条):一次自动化运行的同次交付还认它修改过的已有文件
// (完成的 edit、patch 的 update);删除不算;只扫根会话里原回合那一段,后来人工追问那一轮写的不归它。文件页签缺省不变。
describe("同次结果:created-or-updated + 原回合那一段", () => {
  const edit = (filePath: string, end: number, status = "completed") =>
    tool("edit", { status, input: { filePath }, metadata: {}, time: { start: end - 1, end } }, { display: builtin("edit") })
  test("created-or-updated 认 edit 与 patch update,不认删除与未完成的;缺省(文件页签)仍只认写成的", () => {
    const parts = page(edit("README.md", 5), edit("draft.md", 6, "error"), patchAdd([{ relativePath: "old.md", type: "update" }, { relativePath: "gone.md", type: "delete" }, { relativePath: "new.md", type: "add" }], 7))
    expect(scanLocalArtifacts(DIR, "ses", parts, "created-or-updated").items.map((item) => item.path)).toEqual(["README.md", "old.md", "new.md"])
    expect(scanLocalArtifacts(DIR, "ses", parts).items.map((item) => item.path)).toEqual(["new.md"])
  })
  test("root 只扫根会话里那一段;子会话只沿那一段里的子代理调用读", async () => {
    const original = page(write("report.md", 10), subagent("ses_c", 11))
    const followUp = page(write("later.md", 30), subagent("ses_late", 31))
    // 子会话的写入在子代理调用的时段里完成(调用 10→11)。
    const pages: Record<string, SessionMessageWithParts[]> = { ses: [...original, ...followUp], ses_c: page(edit("child.md", 11)), ses_late: page(write("late-child.md", 32)) }
    const reads: string[] = []
    const items = await readLocalArtifacts(DIR, "ses", async (id) => (reads.push(id), pages[id]!), { writes: "created-or-updated", root: () => original })
    expect(items.map((item) => item.path)).toEqual(["child.md", "report.md"])
    expect(reads).not.toContain("ses_late")
  })
  // 子会话里每次子代理调用都先落一条提示(真引擎 sessions.prompt 在调用返回前受理)。
  const prompt = (id: string, created: number, text = "You are a subagent spawned by another session."): SessionMessageWithParts => ({
    info: { id, sessionID: "ses_c", role: "user", time: { created } } as never,
    parts: [{ id: `${id}-t`, sessionID: "ses_c", messageID: id, type: "text", text } as Part],
  })
  const reply = (id: string, ...parts: Part[]): SessionMessageWithParts => ({ info: { id, sessionID: "ses_c", role: "assistant" } as never, parts })
  test("人工追问续用同一个子会话:只认原回合那次子代理调用时段里子会话写的,后来续用写的不归这次运行", async () => {
    const original = page(write("report.md", 10), subagent("ses_c", 12))
    const followUp = page(subagent("ses_c", 32))
    // 同一个子会话:11 写在原回合那次调用(11→12)里;31 写在人工追问续用它的那次调用(31→32)里。
    const child = [prompt("c_p1", 11), reply("c_a1", edit("child.md", 11)), prompt("c_p2", 31, "再改一版"), reply("c_a2", write("later-child.md", 31))]
    const pages: Record<string, SessionMessageWithParts[]> = { ses: [...original, ...followUp], ses_c: child }
    const items = await readLocalArtifacts(DIR, "ses", async (id) => pages[id]!, { writes: "created-or-updated", root: () => original })
    expect(items.map((item) => item.path)).toEqual(["child.md", "report.md"])
  })
  test("后台子代理:调用一受理就返回(11→12),子会话之后才写完的文件仍归这次;后来续用它的那一轮写的不归", async () => {
    const original = page(write("report.md", 10), subagent("ses_c", 12))
    const followUp = page(subagent("ses_c", 41))
    // 后台子代理的提示可能晚于调用返回才送达(13);它在调用返回之后写了 bg.md(20)。之后人工追问续用它写了 later.md(41)。
    const child = [prompt("c_p1", 13), reply("c_a1", write("bg.md", 20)), prompt("c_p2", 40, "再加一节"), reply("c_a2", write("later.md", 41))]
    const pages: Record<string, SessionMessageWithParts[]> = { ses: [...original, ...followUp], ses_c: child }
    const items = await readLocalArtifacts(DIR, "ses", async (id) => pages[id]!, { writes: "created-or-updated", root: () => original })
    expect(items.map((item) => item.path)).toEqual(["bg.md", "report.md"])
  })
  test("子代理调用没有完整时段(还在跑)⇒ 证明不了归属,不读它的子会话", async () => {
    const running = tool("subagent", { status: "running", input: { agent: "general" }, metadata: { sessionID: "ses_c", sessionId: "ses_c" }, time: { start: 11 } }, { display: builtin("subagent") })
    const original = page(write("report.md", 10), running)
    const reads: string[] = []
    const items = await readLocalArtifacts(DIR, "ses", async (id) => (reads.push(id), id === "ses" ? original : page(write("child.md", 12))), { writes: "created-or-updated", root: () => original })
    expect(items.map((item) => item.path)).toEqual(["report.md"])
    expect(reads).toEqual(["ses"])
  })
  test("单次运行:某个子会话读失败 ⇒ 报告它、根会话与别的子会话照常;根会话读失败仍整体失败", async () => {
    const original = page(write("report.md", 10), subagent("ses_bad", 12), subagent("ses_ok", 14))
    const pages: Record<string, SessionMessageWithParts[]> = { ses: original, ses_ok: page(write("ok.md", 13)) }
    const unread: string[] = []
    const messagesOf = async (id: string) => {
      if (!pages[id]) throw new Error(`read ${id} failed`)
      return pages[id]!
    }
    const items = await readLocalArtifacts(DIR, "ses", messagesOf, { writes: "created-or-updated", root: () => original, onUnreadChild: (id) => void unread.push(id) })
    expect(items.map((item) => item.path)).toEqual(["ok.md", "report.md"])
    expect(unread).toEqual(["ses_bad"])
    await expect(readLocalArtifacts(DIR, "ses_missing", messagesOf, { root: (messages) => messages, onUnreadChild: () => {} })).rejects.toThrow("read ses_missing failed")
  })
})
