// REQ-108(#244)—— 文件查看器:组件用例驱动器 + 源级 ratchet。
// 组件行为判据在 test-component/file-viewer.cases.ts(真 Solid + happy-dom);
// 这里另钉三组源级不变量:IPC 纪律(只有 io 文件说 window.api,且只经守卫化通道)、
// 路由决策复用(AC2:registry 是唯一格式权威)、wiring 的下钻组合存在性。

import { describe, expect, test } from "bun:test"
import { readFileSync } from "node:fs"
import { join, resolve } from "node:path"

const core = readFileSync(join(import.meta.dir, "file-viewer-core.ts"), "utf8")
const state = readFileSync(join(import.meta.dir, "file-viewer-state.ts"), "utf8")
const view = readFileSync(join(import.meta.dir, "file-viewer-view.tsx"), "utf8")
const io = readFileSync(join(import.meta.dir, "file-viewer-io.ts"), "utf8")
const wiring = readFileSync(join(import.meta.dir, "session-rail-files.tsx"), "utf8")
const shell = readFileSync(join(import.meta.dir, "../../session-workspace/session-workspace-shell.tsx"), "utf8")
const reviewView = readFileSync(join(import.meta.dir, "../review/review-panel-view.tsx"), "utf8")
const markdownProse = readFileSync(join(import.meta.dir, "../../../features/preview/markdown-prose.tsx"), "utf8")

describe("REQ-108 file viewer real Solid mount", () => {
  test("component cases run green in a real Solid+happy-dom mount", () => {
    const result = Bun.spawnSync({
      cmd: [process.execPath, "test", resolve(import.meta.dir, "../../../../../test-component/file-viewer.cases.ts")],
      cwd: resolve(import.meta.dir, "../../../../.."),
      env: process.env,
    })
    const output = `${result.stdout.toString()}${result.stderr.toString()}`
    if (result.exitCode !== 0) throw new Error(output)
    const fail = output.match(/(\d+) fail\b/)?.[1]
    const pass = Number(output.match(/(\d+) pass\b/)?.[1] ?? 0)
    expect({ fail, ran: pass > 0 }).toEqual({ fail: "0", ran: true })
  })
})

describe("REQ-108 IPC discipline (path security §③.3 的查看器面)", () => {
  test("state/view/core never talk to IPC or generic openers; only the io module does", () => {
    const forbidden = ["window.api", "ipcRenderer", "openPath", "node:fs", "node:path", "require(", "file.read"]
    for (const [name, source] of Object.entries({ core, state, view })) {
      const offenders = forbidden.filter((token) => source.includes(token))
      expect({ file: name, offenders }).toEqual({ file: name, offenders: [] })
    }
  })

  test("the io module uses exactly the guarded workspace channels — no generic opener, no artifact channels", () => {
    expect(io).toContain("window.api.workspaceFile.")
    expect(io).toContain("window.api.railPreview.")
    for (const token of ["window.api.openPath", "window.api.openLink", "runArtifacts", "htmlPreview.", "file://"]) {
      expect({ token, present: io.includes(token) }).toEqual({ token, present: false })
    }
    // renderer 永不拼接绝对路径:directory 只作为第一实参递给 main。
    expect(io).not.toContain("${directory}")
    expect(io).not.toContain("directory +")
  })
})

describe("REQ-108 AC2: renderer registry is the only format authority", () => {
  test("viewer core routes through routeArtifact and defines no second extension table", () => {
    expect(core).toContain("routeArtifact({ name })")
    expect(core).toContain(`from "../../artifact-workbench/renderers/registry"`)
    // 不自建格式判定:没有扩展名→MIME 的第二张表,也没有对文件名的正则格式猜测。
    expect(core).not.toContain("EXTENSION_MIME")
    expect(core).not.toMatch(/\.(endsWith|match)\(["'`]\.\w/)
  })

  test("text content reuses the workbench content bricks (同一份净化模型渲染)", () => {
    expect(view).toContain(`from "../../artifact-workbench/renderers/content-views"`)
    // 0.3.7 #file-preview-md:Markdown 预览经 MarkdownProse 渲染,仍是同一份净化模型。
    expect(view).toContain(`from "../../../features/preview/markdown-prose"`)
    expect(markdownProse).toContain("parseMarkdownModel")
    // 铁律:文本内容只经 Solid 文本节点 —— 查看器与 Markdown 正文都不得引入 innerHTML/iframe。
    for (const [file, source] of Object.entries({ view, markdownProse }))
      for (const token of ["innerHTML", "<iframe", "dangerously"]) {
        expect({ file, token, present: source.includes(token) }).toEqual({ file, token, present: false })
      }
  })
})

describe("REQ-108 drill-down composition & linkage ratchets", () => {
  test("wiring composes viewer over the resident tree and honors deactivation", () => {
    expect(wiring).toContain("createFileViewerState")
    expect(wiring).toContain("openViewer")
    // #1933:「查看整份文件」改由面板拿到的外层右栏对象进唯一预览,旧查看器不再读独立的文件查看目标。
    expect(wiring).not.toContain("fileViewerTarget")
    expect(wiring).toContain("viewer.deactivate()")
    expect(wiring).toContain("treeLayer.inert")
    expect(wiring).toContain("viewer.dispose()")
  })

  test("shell exposes openFileViewer and the active panel; no separate viewer target survives (#1933)", () => {
    expect(shell).not.toContain("SessionRailFileViewerTarget")
    expect(shell).not.toContain("fileViewerTarget")
    expect(shell).toContain("openFileViewer")
    expect(shell).toContain("activePanel: panel")
  })

  test("review card offers view-whole-file except for deletions", () => {
    expect(reviewView).toContain("onOpenFile")
    expect(reviewView).toContain(`props.change.kind !== "deleted"`)
  })
})

// #2000 样张 #shell-settings「打开文件用」:代码 / 文本交给编辑器,别的格式仍用系统默认程序。
describe("#2000 打开文件用 applies to code and text files only", () => {
  test("code, Markdown, JSON and plain text go to the editor; tables, images, PDF, Office and media keep their default apps", async () => {
    const { opensInEditor, viewerPlanFor } = await import("./file-viewer-core")
    const editor = (name: string) => opensInEditor(viewerPlanFor(name), name)
    for (const name of ["src/app.ts", "README.md", "package.json", "notes.txt", "main.py"]) expect(editor(name), name).toBe(true)
    for (const name of ["data.csv", "logo.svg", "photo.png", "spec.pdf", "deck.pptx", "report.docx", "clip.mp4", "model.bin"])
      expect(editor(name), name).toBe(false)
  })
})
