import { transformAsync } from "@babel/core"
import presetTypescript from "@babel/preset-typescript"
import { GlobalRegistrator } from "@happy-dom/global-registrator"
import { afterAll, afterEach, beforeEach, describe, expect, mock, test } from "bun:test"
import presetSolid from "babel-preset-solid"

GlobalRegistrator.register()
const solid = await import("solid-js/dist/solid.js")
mock.module("solid-js", () => solid)
const solidWeb = await import("solid-js/web/dist/web.js")
mock.module("solid-js/web", () => solidWeb)

Bun.plugin({
  name: "session-rail-review-component-test",
  setup(builder) {
    builder.onLoad({ filter: /packages\/ui-mac\/src\/.*\.tsx$/ }, async (args) => {
      const transformed = await transformAsync(await Bun.file(args.path).text(), {
        filename: args.path,
        presets: [
          [presetSolid, { generate: "dom", hydratable: false }],
          [presetTypescript, { allExtensions: true, isTSX: true, onlyRemoveTypeImports: true }],
        ],
        sourceMaps: "inline",
      })
      return { contents: transformed?.code ?? "", loader: "js" }
    })
  },
})

const runtime = await import("../src/renderer/codepuppy-ui/session-rail/review/review-test-runtime")

// Major-2: run the real data container against a controllable fake of the
// typed useServerSync channel (behavior assertions, not source strings).
const fakeSync = await import("../src/renderer/codepuppy-ui/session-rail/review/review-fake-sync")
const engineSync = await import("../src/renderer/stores/engine-sync")
mock.module("../src/renderer/stores/engine-sync", () => ({ ...engineSync, useServerSync: fakeSync.useServerSync }))
const containerRuntime = await import("../src/renderer/codepuppy-ui/session-rail/review/review-container-test-runtime")
const { reviewDiffFingerprint } = await import("../src/renderer/stores/session-review-comments")

const disposers: Array<() => void> = []

beforeEach(() => {
  runtime.resetReviewHarness()
  fakeSync.resetFakeSync()
  containerRuntime.resetContainerHarness()
  document.body.replaceChildren()
})

afterEach(() =>
  disposers
    .splice(0)
    .reverse()
    .forEach((dispose) => dispose()),
)

afterAll(() => GlobalRegistrator.unregister())

async function flush() {
  await Promise.resolve()
  await Promise.resolve()
}

function mount() {
  const host = document.createElement("div")
  document.body.append(host)
  disposers.push(solidWeb.render(() => runtime.ReviewPanelHarness(), host))
  return host
}

function mountContainer() {
  const host = document.createElement("div")
  document.body.append(host)
  disposers.push(solidWeb.render(() => containerRuntime.ReviewContainerHarness(), host))
  return host
}

function headOf(host: HTMLElement, file: string) {
  return host.querySelector<HTMLButtonElement>(`[data-review-file="${file}"] .a-rvw-fhead`)!
}

function editorOf(host: ParentNode) {
  return host.querySelector<HTMLElement>("[data-review-comment-editor]")
}

function typeNote(editor: HTMLElement, value: string) {
  const textarea = editor.querySelector("textarea")!
  textarea.value = value
  textarea.dispatchEvent(new InputEvent("input", { bubbles: true, data: value }))
  return textarea
}

function key(target: Element, key: string, init: KeyboardEventInit = {}) {
  target.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...init }))
}

async function openEditorOn(line: Element) {
  line.querySelector<HTMLButtonElement>(".a-rvw-cmt")!.click()
  await flush()
}

describe("REQ-125 C2 review panel real Solid mount", () => {
  test("change list renders totals, kind badges, weakened dirs, and starts collapsed", async () => {
    const host = mount()
    await flush()

    const root = host.querySelector<HTMLElement>("[data-codepuppy-session-review]")!
    expect(root.getAttribute("data-review-phase")).toBe("changes")

    const summary = root.querySelector(".a-rvw-sum")!
    expect(summary.textContent).toContain("本回合变更")
    expect(summary.querySelector(".a-rvw-stat-add")!.textContent).toBe("+104")
    expect(summary.querySelector(".a-rvw-stat-del")!.textContent).toBe("−21")

    const cards = root.querySelectorAll("[data-review-file]")
    expect(cards).toHaveLength(3)
    expect(cards[0]!.querySelector(".a-rvw-dir")!.textContent).toBe("codepuppy-ui/")
    expect(cards[0]!.querySelector(".a-rvw-kind--modified")!.textContent).toBe("修改")
    expect(cards[1]!.querySelector(".a-rvw-kind--added")!.textContent).toBe("新增")
    expect(cards[1]!.querySelector(".a-rvw-dir")).toBeNull()
    expect(cards[2]!.querySelector(".a-rvw-kind--deleted")!.textContent).toBe("删除")

    // I7: collapsed by default — no diff DOM until a card is opened.
    expect(root.querySelectorAll(".a-rvw-fbody")).toHaveLength(0)
    cards.forEach((card) => expect(card.querySelector(".a-rvw-fhead")!.getAttribute("aria-expanded")).toBe("false"))
  })

  test("expanding a card shows folds, gutters, signs, block nav, and comment entry", async () => {
    const host = mount()
    await flush()

    headOf(host, "codepuppy-ui/button.css").click()
    await flush()

    const card = host.querySelector('[data-review-file="codepuppy-ui/button.css"]')!
    expect(card.querySelector(".a-rvw-fhead")!.getAttribute("aria-expanded")).toBe("true")

    const folds = card.querySelectorAll<HTMLButtonElement>("[data-review-fold]")
    expect(folds).toHaveLength(3)
    expect(folds[0]!.textContent).toContain("展开未更改的 3 行")

    const del = card.querySelector(".a-rvw-dl--del")!
    expect(del.querySelector(".a-rvw-gut")!.textContent).toBe("4")
    expect(del.querySelector(".a-rvw-sign")!.textContent).toBe("−")
    const add = card.querySelector(".a-rvw-dl--add")!
    expect(add.querySelector(".a-rvw-gut")!.textContent).toBe("4")
    expect(add.querySelector(".a-rvw-sign")!.textContent).toBe("+")
    expect(add.querySelector<HTMLButtonElement>(".a-rvw-cmt")!.getAttribute("aria-label")).toBe("添加评论")

    const nav = card.querySelector(".a-rvw-hunknav")!
    expect(nav.textContent).toContain("改动块")
    expect(nav.querySelector(".a-rvw-hunknum")!.textContent).toBe("1 / 2")
    nav.querySelectorAll("button")[1]!.click()
    await flush()
    expect(nav.querySelector(".a-rvw-hunknum")!.textContent).toBe("2 / 2")
  })

  test("clicking a fold reveals its unchanged lines in place", async () => {
    const host = mount()
    await flush()

    headOf(host, "codepuppy-ui/button.css").click()
    await flush()
    const card = host.querySelector('[data-review-file="codepuppy-ui/button.css"]')!
    const before = card.querySelectorAll(".a-rvw-dl").length

    card.querySelector<HTMLButtonElement>("[data-review-fold]")!.click()
    await flush()

    expect(card.querySelectorAll(".a-rvw-dl").length).toBe(before + 3)
    expect(card.querySelectorAll("[data-review-fold]")).toHaveLength(2)
    expect(card.textContent).toContain("ctx1")
  })

  test("large folds reveal in bounded chunks (I7)", async () => {
    const host = mount()
    await flush()
    runtime.setReviewChanges([runtime.bigFoldReviewChange()])
    await flush()

    headOf(host, "big.txt").click()
    await flush()
    const card = host.querySelector('[data-review-file="big.txt"]')!
    const fold = () => card.querySelector<HTMLButtonElement>("[data-review-fold]")

    expect(fold()!.textContent).toContain("展开未更改的 450 行")
    fold()!.click()
    await flush()
    expect(card.querySelectorAll(".a-rvw-dl:not(.a-rvw-dl--add):not(.a-rvw-dl--del)")).toHaveLength(400)
    expect(fold()!.textContent).toContain("展开未更改的 50 行")

    fold()!.click()
    await flush()
    expect(fold()).toBeNull()
    expect(card.querySelectorAll(".a-rvw-dl:not(.a-rvw-dl--add):not(.a-rvw-dl--del)")).toHaveLength(450)
  })

  test("unified and split views toggle; split pairs deletions left, additions right", async () => {
    const host = mount()
    await flush()

    headOf(host, "codepuppy-ui/button.css").click()
    await flush()
    const root = host.querySelector<HTMLElement>("[data-codepuppy-session-review]")!
    const seg = root.querySelectorAll<HTMLButtonElement>(".a-rvw-seg button")
    expect(seg[0]!.getAttribute("aria-pressed")).toBe("true")
    expect(root.querySelector(".a-rvw-split")).toBeNull()

    seg[1]!.click()
    await flush()
    expect(seg[1]!.getAttribute("aria-pressed")).toBe("true")
    const split = root.querySelector('[data-review-file="codepuppy-ui/button.css"] .a-rvw-split')!
    // #1958: cells sit row by row in a two-column grid, each naming its side (left old, right new).
    expect(split.querySelectorAll('[data-review-side="old"]')).toHaveLength(2)
    expect(split.querySelectorAll('[data-review-side="new"]')).toHaveLength(2)
    expect(split.querySelectorAll('[data-review-side="old"].a-rvw-sl--del')).toHaveLength(1)
    expect(split.querySelectorAll('[data-review-side="old"].a-rvw-sl--blank')).toHaveLength(1)
    expect(split.querySelectorAll('[data-review-side="new"].a-rvw-sl--add')).toHaveLength(2)

    seg[0]!.click()
    await flush()
    expect(root.querySelector(".a-rvw-split")).toBeNull()
  })

  test("the two empty states use distinct copy and icons", async () => {
    const host = mount()
    await flush()

    runtime.setReviewPhase("no-vcs")
    await flush()
    const noVcs = host.querySelector('[data-review-empty="no-vcs"]')!
    expect(noVcs.textContent).toContain("这个项目还没有版本管理")
    expect(noVcs.textContent).toContain("把项目放进版本管理后")
    expect(host.querySelector(".a-rvw-sum")).toBeNull()

    runtime.setReviewPhase("clean")
    await flush()
    expect(host.querySelector('[data-review-empty="no-vcs"]')).toBeNull()
    const clean = host.querySelector('[data-review-empty="clean"]')!
    // REQ-142 AC4: the clean copy states the turn-level semantics honestly.
    expect(clean.textContent).toContain("本回合没有文件变更")
    expect(clean.textContent).toContain("助手在回合中修改文件后")
    expect(clean.querySelector("svg path")!.getAttribute("d")).not.toBe(
      noVcs.querySelector("svg path")!.getAttribute("d"),
    )
  })

  test("expand-all opens every card and flips to collapse-all", async () => {
    const host = mount()
    await flush()

    const expand = host.querySelector<HTMLButtonElement>(".a-rvw-expand")!
    expect(expand.textContent).toContain("全部展开")
    expand.click()
    await flush()

    expect(host.querySelectorAll(".a-rvw-fbody")).toHaveLength(3)
    expect(expand.textContent).toContain("全部收起")

    expand.click()
    await flush()
    expect(host.querySelectorAll(".a-rvw-fbody")).toHaveLength(0)
  })

  test("an identity switch resets panel-local view state (I8)", async () => {
    const host = mount()
    await flush()

    headOf(host, "codepuppy-ui/button.css").click()
    await flush()
    expect(host.querySelectorAll(".a-rvw-fbody")).toHaveLength(1)

    runtime.setReviewResetKey("identity-b")
    await flush()
    expect(host.querySelectorAll(".a-rvw-fbody")).toHaveLength(0)
    expect(headOf(host, "codepuppy-ui/button.css").getAttribute("aria-expanded")).toBe("false")
  })

  test("#1958 the \"+\" opens an inline editor: empty cannot confirm, ⌘Enter confirms with the note, Esc cancels", async () => {
    const host = mount()
    await flush()

    headOf(host, "codepuppy-ui/button.css").click()
    await flush()
    const add = host.querySelector(".a-rvw-dl--add")!
    await openEditorOn(add)

    const editor = editorOf(host)!
    // The editor sits right under the line it comments on, and takes focus.
    expect(add.nextElementSibling!.contains(editor)).toBe(true)
    expect(document.activeElement).toBe(editor.querySelector("textarea"))
    expect(editor.textContent).toContain("评论第 4 行")

    // Empty: neither the keyboard nor the button confirms.
    key(editor.querySelector("textarea")!, "Enter", { metaKey: true })
    await flush()
    const confirm = [...editor.querySelectorAll("button")].find((button) => button.textContent === "评论")!
    expect(confirm.getAttribute("aria-disabled")).toBe("true")
    confirm.click()
    await flush()
    expect(runtime.reviewCommentLog()).toHaveLength(0)
    expect(editorOf(host)).not.toBeNull()

    const textarea = typeNote(editor, "  这里应该用 focus-visible  ")
    await flush()
    key(textarea, "Enter", { ctrlKey: true })
    await flush()
    const log = runtime.reviewCommentLog()
    expect(log).toHaveLength(1)
    expect(log[0]).toMatchObject({ file: "codepuppy-ui/button.css", side: "new", note: "这里应该用 focus-visible" })
    expect(log[0]!.line).toMatchObject({ kind: "add", newLine: 4 })
    expect(editorOf(host)).toBeNull()

    // A deleted line answers on the old side; Esc drops the editor without a comment.
    const del = host.querySelector(".a-rvw-dl--del")!
    await openEditorOn(del)
    typeNote(editorOf(host)!, "不要了")
    key(editorOf(host)!.querySelector("textarea")!, "Escape")
    await flush()
    expect(editorOf(host)).toBeNull()
    expect(runtime.reviewCommentLog()).toHaveLength(1)
    await openEditorOn(del)
    typeNote(editorOf(host)!, "为什么删掉")
    key(editorOf(host)!.querySelector("textarea")!, "Enter", { metaKey: true })
    await flush()
    expect(runtime.reviewCommentLog()[1]).toMatchObject({ side: "old", note: "为什么删掉" })
    expect(runtime.reviewCommentLog()[1]!.line).toMatchObject({ kind: "del", oldLine: 4 })
  })

  test("#1958 pinned comments stay under their line: several per line, edit in place, delete", async () => {
    const host = mount()
    await flush()
    runtime.setReviewPinnedComments([
      { id: "c1", file: "codepuppy-ui/button.css", side: "new", line: 4, note: "第一条" },
      { id: "c2", file: "codepuppy-ui/button.css", side: "new", line: 4, note: "第二条" },
      { id: "c3", file: "codepuppy-ui/button.css", side: "old", line: 4, note: "删掉的那行" },
      { id: "c4", file: "架构说明.md", side: "new", line: 4, note: "别的文件" },
    ])
    headOf(host, "codepuppy-ui/button.css").click()
    await flush()

    const card = host.querySelector('[data-review-file="codepuppy-ui/button.css"]')!
    const add = card.querySelector(".a-rvw-dl--add")!
    const del = card.querySelector(".a-rvw-dl--del")!
    expect(card.querySelectorAll("[data-review-comment]")).toHaveLength(3)
    expect(del.nextElementSibling!.getAttribute("data-review-comment")).toBe("c3")
    expect(add.nextElementSibling!.getAttribute("data-review-comment")).toBe("c1")
    expect(add.nextElementSibling!.nextElementSibling!.getAttribute("data-review-comment")).toBe("c2")

    const c2 = card.querySelector('[data-review-comment="c2"]')!
    c2.querySelector<HTMLButtonElement>('button[aria-label="编辑评论"]')!.click()
    await flush()
    const editor = editorOf(card)!
    expect(editor.querySelector("textarea")!.value).toBe("第二条")
    typeNote(editor, "第二条,改过")
    await flush()
    ;[...editor.querySelectorAll("button")].find((button) => button.textContent === "保存")!.click()
    await flush()
    expect(runtime.reviewEditLog()).toEqual([{ id: "c2", note: "第二条,改过" }])
    expect(runtime.reviewCommentLog()).toHaveLength(0)

    card.querySelector('[data-review-comment="c1"]')!.querySelector<HTMLButtonElement>('button[aria-label="删除评论"]')!.click()
    await flush()
    expect(runtime.reviewRemoveLog()).toEqual(["c1"])
  })

  test("#1958 split view: the same entry per cell (left old, right new), none on blank cells, comments in their column", async () => {
    const host = mount()
    await flush()
    runtime.setReviewPinnedComments([{ id: "c1", file: "codepuppy-ui/button.css", side: "new", line: 5, note: "右边第二行" }])
    headOf(host, "codepuppy-ui/button.css").click()
    await flush()
    host.querySelectorAll<HTMLButtonElement>(".a-rvw-seg button")[1]!.click()
    await flush()

    const split = host.querySelector('[data-review-file="codepuppy-ui/button.css"] .a-rvw-split')!
    expect(split.querySelectorAll(".a-rvw-sl--blank .a-rvw-cmt")).toHaveLength(0)
    expect(split.querySelectorAll('[data-review-side="new"] .a-rvw-cmt')).toHaveLength(2)
    const pinned = split.querySelector('[data-review-side-comments="new"]')!
    expect(pinned.querySelector('[data-review-comment="c1"]')).not.toBeNull()
    expect(split.querySelector('[data-review-side-comments="old"]')).toBeNull()

    const leftDel = split.querySelector('[data-review-side="old"].a-rvw-sl--del')!
    await openEditorOn(leftDel)
    const editor = editorOf(split)!
    expect(editor.closest('[data-review-side-comments="old"]')).not.toBeNull()
    typeNote(editor, "左边这行为什么删")
    key(editor.querySelector("textarea")!, "Enter", { metaKey: true })
    await flush()
    expect(runtime.reviewCommentLog()[0]).toMatchObject({ side: "old", note: "左边这行为什么删" })
    expect(runtime.reviewCommentLog()[0]!.line).toMatchObject({ kind: "del", oldLine: 4 })

    // An unchanged line shown in both columns comments on the column it was opened in.
    host.querySelector<HTMLButtonElement>('[data-review-file="codepuppy-ui/button.css"] [data-review-fold]')!.click()
    await flush()
    const card = host.querySelector('[data-review-file="codepuppy-ui/button.css"]')!
    const ctxRight = [...card.querySelectorAll('[data-review-side="new"]')].find((cell) => cell.textContent?.includes("ctx2"))!
    await openEditorOn(ctxRight)
    typeNote(editorOf(card)!, "右边的上下文")
    key(editorOf(card)!.querySelector("textarea")!, "Enter", { metaKey: true })
    await flush()
    expect(runtime.reviewCommentLog()[1]).toMatchObject({ side: "new", note: "右边的上下文" })
    expect(runtime.reviewCommentLog()[1]!.line).toMatchObject({ kind: "context", oldLine: 2, newLine: 2 })
  })

  test("#1958 a jump to a line expands the folded run holding it, scrolls to it and focuses it", async () => {
    const host = mount()
    await flush()
    runtime.setReviewChanges([runtime.bigFoldReviewChange()])
    await flush()

    runtime.setReviewFocusTarget("big.txt", { side: "new", line: 420 })
    await flush()
    await flush()
    const card = host.querySelector('[data-review-file="big.txt"]')!
    expect(card.classList.contains("a-rvw-file--open")).toBe(true)
    const focused = document.activeElement as HTMLElement
    expect(focused.classList.contains("a-rvw-dl")).toBe(true)
    expect(focused.textContent).toContain("line 420")
    // Two chunked reveals were needed (400 + 50): everything up to the line is shown.
    expect(card.querySelector("[data-review-fold]")).toBeNull()

    // A file-only target (an outdated comment) just opens and focuses the card.
    runtime.setReviewFocusTarget("big.txt")
    await flush()
    expect(document.activeElement).toBe(headOf(host, "big.txt"))
  })

  test("#1958 the editor keeps the note being typed when a diff update re-creates the cards", async () => {
    const host = mount()
    await flush()
    headOf(host, "codepuppy-ui/button.css").click()
    await flush()
    await openEditorOn(host.querySelector(".a-rvw-dl--add")!)
    typeNote(editorOf(host)!, "写到一半")
    await flush()

    runtime.setReviewChanges(runtime.defaultReviewChanges())
    await flush()
    const editor = editorOf(host)!
    expect(editor.querySelector("textarea")!.value).toBe("写到一半")
    expect(host.querySelector(".a-rvw-dl--add")!.nextElementSibling!.contains(editor)).toBe(true)
  })

  test("oversized patches never parse and show the bounded placeholder with stats", async () => {
    const host = mount()
    await flush()
    runtime.setReviewChanges([runtime.oversizedReviewChange()])
    await flush()

    headOf(host, "huge.bin.txt").click()
    await flush()

    const placeholder = host.querySelector("[data-review-oversized]")!
    expect(placeholder.textContent).toContain("变更过大，已折叠")
    expect(placeholder.querySelector(".a-rvw-stat-add")!.textContent).toBe("+9000")
    expect(placeholder.querySelector(".a-rvw-stat-del")!.textContent).toBe("−4000")
    expect(host.querySelectorAll(".a-rvw-dl")).toHaveLength(0)
    expect(host.querySelectorAll("[data-review-fold]")).toHaveLength(0)
  })

  test("prototype-colliding file names keep strict boolean open state", async () => {
    const host = mount()
    await flush()
    runtime.setReviewChanges(runtime.prototypeNamedReviewChanges())
    await flush()

    // With a plain-object map, reading "__proto__"/"constructor" walks the
    // prototype chain and the cards would render pre-opened.
    const heads = host.querySelectorAll<HTMLButtonElement>(".a-rvw-fhead")
    expect(heads).toHaveLength(2)
    heads.forEach((head) => expect(head.getAttribute("aria-expanded")).toBe("false"))
    expect(host.querySelectorAll(".a-rvw-fbody")).toHaveLength(0)

    heads[0]!.click()
    await flush()
    expect(heads[0]!.getAttribute("aria-expanded")).toBe("true")
    expect(host.querySelectorAll(".a-rvw-fbody")).toHaveLength(1)

    heads[0]!.click()
    await flush()
    expect(host.querySelectorAll(".a-rvw-fbody")).toHaveLength(0)
  })

  test("a files-panel focus target opens the file card and moves focus onto it", async () => {
    const host = mount()
    await flush()

    const card = (file: string) => host.querySelector(`[data-review-file='${file}']`)!
    expect(card("架构说明.md").classList.contains("a-rvw-file--open")).toBe(false)

    runtime.setReviewFocusTarget("架构说明.md")
    await flush()
    expect(card("架构说明.md").classList.contains("a-rvw-file--open")).toBe(true)
    expect(document.activeElement).toBe(card("架构说明.md").querySelector(".a-rvw-fhead"))

    // A fresh jump to another badged file re-targets; unknown files are a no-op.
    runtime.setReviewFocusTarget("codepuppy-ui/button.css")
    await flush()
    expect(card("codepuppy-ui/button.css").classList.contains("a-rvw-file--open")).toBe(true)
    expect(document.activeElement).toBe(card("codepuppy-ui/button.css").querySelector(".a-rvw-fhead"))
    runtime.setReviewFocusTarget("not-in-change-set.ts")
    await flush()
    expect(card("codepuppy-ui/button.css").classList.contains("a-rvw-file--open")).toBe(true)
  })

  test("#1958 R1 a jump to a file absent from a settled list is dropped: a later diff adding that file does not steal focus", async () => {
    const host = mount()
    await flush()
    const textarea = document.createElement("textarea")
    document.body.append(textarea)

    // Settled list without big.txt (an outdated comment's file): nothing to open, and nothing kept for later.
    runtime.setReviewFocusTarget("big.txt", { side: "new", line: 420 })
    await flush()
    expect(host.querySelector('[data-review-file="big.txt"]')).toBeNull()

    textarea.focus()
    runtime.setReviewChanges([...runtime.defaultReviewChanges(), runtime.bigFoldReviewChange()])
    await flush()
    await flush()
    expect(host.querySelector('[data-review-file="big.txt"]')!.classList.contains("a-rvw-file--open")).toBe(false)
    expect(document.activeElement).toBe(textarea)

    // While the list is still loading, the same jump waits for its card and applies once it exists.
    runtime.setReviewPhase("loading")
    runtime.setReviewChanges([])
    await flush()
    runtime.setReviewFocusTarget("big.txt")
    await flush()
    runtime.setReviewChanges([runtime.bigFoldReviewChange()])
    runtime.setReviewPhase("changes")
    await flush()
    expect(host.querySelector('[data-review-file="big.txt"]')!.classList.contains("a-rvw-file--open")).toBe(true)
    expect(document.activeElement).toBe(headOf(host, "big.txt"))
    textarea.remove()
  })

  test("#1958 R1 closing the editor hands focus back: to the control that opened it, else to its line", async () => {
    const host = mount()
    await flush()
    runtime.setReviewPinnedComments([{ id: "c1", file: "codepuppy-ui/button.css", side: "new", line: 4, note: "第一条" }])
    headOf(host, "codepuppy-ui/button.css").click()
    await flush()
    const add = () => host.querySelector('[data-review-file="codepuppy-ui/button.css"] .a-rvw-dl--add')!
    const plus = () => add().querySelector<HTMLButtonElement>(".a-rvw-cmt")!

    // Esc: back to the "+" that opened it.
    plus().focus()
    plus().click()
    await flush()
    expect(document.activeElement).toBe(editorOf(host)!.querySelector("textarea"))
    key(editorOf(host)!.querySelector("textarea")!, "Escape")
    await flush()
    expect(editorOf(host)).toBeNull()
    expect(document.activeElement).toBe(plus())

    // ⌘Enter: confirmed, focus back on the "+".
    plus().focus()
    plus().click()
    await flush()
    typeNote(editorOf(host)!, "确认后回到加号")
    key(editorOf(host)!.querySelector("textarea")!, "Enter", { metaKey: true })
    await flush()
    expect(runtime.reviewCommentLog()).toHaveLength(1)
    expect(document.activeElement).toBe(plus())

    // Cancel button, opened without the "+" holding focus: back to the line itself.
    plus().blur()
    plus().click()
    await flush()
    ;[...editorOf(host)!.querySelectorAll("button")].find((button) => button.textContent === "取消")!.click()
    await flush()
    expect(document.activeElement).toBe(add())

    // Save on an existing comment: its pencil is gone with the row it sat in, so the line takes focus.
    const pencil = host.querySelector<HTMLButtonElement>('[data-review-comment="c1"] button[aria-label="编辑评论"]')!
    pencil.focus()
    pencil.click()
    await flush()
    typeNote(editorOf(host)!, "第一条,改过")
    await flush()
    ;[...editorOf(host)!.querySelectorAll("button")].find((button) => button.textContent === "保存")!.click()
    await flush()
    expect(runtime.reviewEditLog()).toEqual([{ id: "c1", note: "第一条,改过" }])
    expect(document.activeElement).toBe(add())
  })
})

describe("REQ-125 C2 / REQ-142 data container against the typed channel", () => {
  test("syncs the session's messages once and renders the latest turn's diffs as they arrive", async () => {
    const host = mountContainer()
    await flush()

    expect(fakeSync.fakeSyncSyncCalls()).toEqual(["ses_a"])
    const root = host.querySelector<HTMLElement>("[data-codepuppy-session-review]")!
    expect(root.getAttribute("data-review-phase")).toBe("loading")
    expect(host.querySelectorAll("[data-review-file]")).toHaveLength(0)

    // REQ-142 supply shape: the turn's user message carries summary.diffs.
    fakeSync.fakeSyncSetMessages("ses_a", [
      fakeSync.fakeSyncUserMessage("msg_u1", [containerRuntime.containerDiffFixture()]),
    ])
    await flush()

    expect(root.getAttribute("data-review-phase")).toBe("changes")
    expect(host.querySelectorAll("[data-review-file]")).toHaveLength(1)
    // Data arrival must not re-trigger the loader (idempotent load).
    expect(fakeSync.fakeSyncSyncCalls()).toEqual(["ses_a"])
  })

  test("a new turn without file changes clears the previous turn's cards (REQ-142 AC4)", async () => {
    const host = mountContainer()
    await flush()
    fakeSync.fakeSyncSetMessages("ses_a", [
      fakeSync.fakeSyncUserMessage("msg_u1", [containerRuntime.containerDiffFixture()]),
    ])
    await flush()
    const root = host.querySelector<HTMLElement>("[data-codepuppy-session-review]")!
    expect(root.getAttribute("data-review-phase")).toBe("changes")

    // Next turn begins: a fresh user message lands; it changed nothing.
    fakeSync.fakeSyncSetMessages("ses_a", [
      fakeSync.fakeSyncUserMessage("msg_u1", [containerRuntime.containerDiffFixture()]),
      fakeSync.fakeSyncUserMessage("msg_u2"),
    ])
    await flush()
    expect(root.getAttribute("data-review-phase")).toBe("clean")
    expect(host.querySelector('[data-review-empty="clean"]')).not.toBeNull()
    // No residue from turn 1 (never aggregate across turns).
    expect(host.querySelectorAll("[data-review-file]")).toHaveLength(0)

    // The empty turn's summarize then lands an explicit empty diff set — still clean.
    fakeSync.fakeSyncSetMessages("ses_a", [
      fakeSync.fakeSyncUserMessage("msg_u1", [containerRuntime.containerDiffFixture()]),
      fakeSync.fakeSyncUserMessage("msg_u2", []),
    ])
    await flush()
    expect(root.getAttribute("data-review-phase")).toBe("clean")
  })

  test("malformed store payloads degrade to the clean empty state without crashing", async () => {
    const host = mountContainer()
    await flush()

    fakeSync.fakeSyncSetMessages("ses_a", [
      fakeSync.fakeSyncUserMessage("msg_u1", [null, 42, {}, { file: "" }, { file: 7 }, { file: "ok.ts", patch: 9 }]),
    ])
    await flush()
    const root = host.querySelector<HTMLElement>("[data-codepuppy-session-review]")!
    expect(root.getAttribute("data-review-phase")).toBe("clean")
    expect(host.querySelector('[data-review-empty="clean"]')).not.toBeNull()
    expect(host.querySelectorAll("[data-review-file]")).toHaveLength(0)

    // Hostile store content around the projection must not throw either:
    // non-object messages, a non-array diffs value, a summary that is not an object.
    fakeSync.fakeSyncSetMessages("ses_a", [
      null,
      42,
      { role: "user", id: "msg_u2", summary: { diffs: { corrupt: true } } },
    ])
    await flush()
    expect(root.getAttribute("data-review-phase")).toBe("clean")
    expect(host.querySelectorAll("[data-review-file]")).toHaveLength(0)
  })

  test("#1958 a confirmed comment lands in the session store anchored to the turn and patch, pinned until it goes stale", async () => {
    const host = mountContainer()
    await flush()
    const diff = containerRuntime.containerDiffFixture()
    fakeSync.fakeSyncSetMessages("ses_a", [fakeSync.fakeSyncUserMessage("msg_u1", [diff])])
    await flush()

    host.querySelector<HTMLButtonElement>(".a-rvw-fhead")!.click()
    await flush()
    await openEditorOn(host.querySelector(".a-rvw-dl--add")!)
    typeNote(editorOf(host)!, "换成 focus-visible 是对的")
    key(editorOf(host)!.querySelector("textarea")!, "Enter", { metaKey: true })
    await flush()

    const store = containerRuntime.containerCommentStore()
    const [comment] = store.list(containerRuntime.containerSessionKey())
    expect(comment).toMatchObject({
      file: "codepuppy-ui/button.css",
      side: "new",
      line: 1,
      kind: "add",
      snippet: ".a-btn:focus-visible { box-shadow: var(--a-ring-focus); }",
      hunk: ["@@ -1,1 +1,1 @@", "-.a-btn:focus { outline: none; }", "+.a-btn:focus-visible { box-shadow: var(--a-ring-focus); }"].join("\n"),
      source: { turnMessageID: "msg_u1", diffFingerprint: reviewDiffFingerprint(diff.patch) },
      note: "换成 focus-visible 是对的",
      revision: 1,
    })
    // Another session's key stays empty.
    expect(store.list(containerRuntime.containerSessionKey("ses_b"))).toHaveLength(0)
    expect(host.querySelector(`[data-review-comment="${comment!.id}"]`)!.textContent).toContain("换成 focus-visible 是对的")

    // The same turn's change moves on: kept in the store, no longer pinned to a line.
    fakeSync.fakeSyncSetMessages("ses_a", [
      fakeSync.fakeSyncUserMessage("msg_u1", [{ ...diff, patch: diff.patch.replace("focus-visible", "focus-within") }]),
    ])
    await flush()
    expect(host.querySelector(".a-rvw-fbody")).not.toBeNull()
    expect(host.querySelector("[data-review-comment]")).toBeNull()
    expect(store.list(containerRuntime.containerSessionKey())).toHaveLength(1)
  })

  test("#1958 R1 an editor left open across a diff refresh saves what it was opened on (snippet, hunk, turn, patch)", async () => {
    const host = mountContainer()
    await flush()
    const diff = containerRuntime.containerDiffFixture()
    fakeSync.fakeSyncSetMessages("ses_a", [fakeSync.fakeSyncUserMessage("msg_u1", [diff])])
    await flush()

    host.querySelector<HTMLButtonElement>(".a-rvw-fhead")!.click()
    await flush()
    await openEditorOn(host.querySelector(".a-rvw-dl--add")!)
    typeNote(editorOf(host)!, "开的时候评的是 focus-visible 这一版")

    // Same turn, the line has moved on while the note is being written.
    fakeSync.fakeSyncSetMessages("ses_a", [
      fakeSync.fakeSyncUserMessage("msg_u1", [{ ...diff, patch: diff.patch.replace("focus-visible", "focus-within") }]),
    ])
    await flush()
    key(editorOf(host)!.querySelector("textarea")!, "Enter", { metaKey: true })
    await flush()

    const [comment] = containerRuntime.containerCommentStore().list(containerRuntime.containerSessionKey())
    expect(comment).toMatchObject({
      line: 1,
      kind: "add",
      snippet: ".a-btn:focus-visible { box-shadow: var(--a-ring-focus); }",
      hunk: ["@@ -1,1 +1,1 @@", "-.a-btn:focus { outline: none; }", "+.a-btn:focus-visible { box-shadow: var(--a-ring-focus); }"].join("\n"),
      source: { turnMessageID: "msg_u1", diffFingerprint: reviewDiffFingerprint(diff.patch) },
      note: "开的时候评的是 focus-visible 这一版",
    })
    // It is about the version it was opened on, so it is not pinned under the refreshed line.
    expect(host.querySelector("[data-review-comment]")).toBeNull()
  })

  test("#1958 a chip's jump request is consumed once and takes the panel to that line", async () => {
    const host = mountContainer()
    await flush()
    fakeSync.fakeSyncSetMessages("ses_a", [fakeSync.fakeSyncUserMessage("msg_u1", [containerRuntime.containerDiffFixture()])])
    await flush()

    // A request minted for another session is ignored.
    containerRuntime.requestContainerFocus({ file: "codepuppy-ui/button.css", side: "new", line: 1 }, "ses_b")
    await flush()
    expect(containerRuntime.containerFocusRequestsDone()).toBe(0)
    expect(host.querySelector(".a-rvw-fbody")).toBeNull()

    containerRuntime.requestContainerFocus({ file: "codepuppy-ui/button.css", side: "new", line: 1 })
    await flush()
    await flush()
    expect(containerRuntime.containerFocusRequestsDone()).toBe(1)
    const focused = document.activeElement as HTMLElement
    expect(focused.classList.contains("a-rvw-dl--add")).toBe(true)
  })

  test("a stale result for the previous session is never rendered after switching (I8)", async () => {
    const host = mountContainer()
    await flush()
    expect(fakeSync.fakeSyncSyncCalls()).toEqual(["ses_a"])

    // Switch to session B while A's load is still outstanding.
    containerRuntime.setContainerSession("ses_b")
    await flush()
    expect(fakeSync.fakeSyncSyncCalls()).toEqual(["ses_a", "ses_b"])

    fakeSync.fakeSyncSetMessages("ses_b", [
      fakeSync.fakeSyncUserMessage("msg_u1", [{ file: "b-file.ts", additions: 1, deletions: 0, status: "added" }]),
    ])
    await flush()

    // A's stale result arrives late — it lands keyed under A and must not surface.
    fakeSync.fakeSyncSetMessages("ses_a", [
      fakeSync.fakeSyncUserMessage("msg_u2", [
        { file: "a-file.ts", additions: 3, deletions: 3, status: "modified" },
        { file: "a2.ts", additions: 1, deletions: 1, status: "modified" },
      ]),
    ])
    await flush()

    const files = [...host.querySelectorAll("[data-review-file]")].map((el) => el.getAttribute("data-review-file"))
    expect(files).toEqual(["b-file.ts"])
    // Switching back reads A from the keyed store without a duplicate load.
    containerRuntime.setContainerSession("ses_a")
    await flush()
    expect(fakeSync.fakeSyncSyncCalls()).toEqual(["ses_a", "ses_b"])
    expect(host.querySelectorAll("[data-review-file]")).toHaveLength(2)
  })
})
