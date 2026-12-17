// DESIGN-v033-plugins-preview-office §4.9 / §4.11(`#1951`):外壳投递的一次性预览请求从「工作区文件」放宽到预览来源(工作区文件、运行产物)。
// 目录相符的右栏取走、补上自己的工作区身份后打开;取走即清,别的目录取不走。
import { afterEach, describe, expect, test } from "bun:test"
import { pendingPreview, requestPreview, takePreview } from "./file-request"

afterEach(() => void takePreview(pendingPreview()?.directory, pendingPreview()?.session))

describe("#1951 一次性预览请求", () => {
  test("工作区文件:目录不符取不走、请求留着;目录相符取走后清空", () => {
    requestPreview({ directory: "/repo/a", target: { kind: "WorkspaceFile", relPath: "docs/readme.md" } })
    expect(takePreview("/repo/b")).toBeUndefined()
    expect(takePreview(undefined)).toBeUndefined()
    expect(pendingPreview()?.directory).toBe("/repo/a")
    expect(takePreview("/repo/a")).toEqual({ kind: "WorkspaceFile", relPath: "docs/readme.md" })
    expect(pendingPreview()).toBeUndefined()
    expect(takePreview("/repo/a")).toBeUndefined()
  })

  test("运行产物(云作业交付项:runId = 作业 id,云端独有的项带清单描述)原样交给取走的一方", () => {
    const cloudMeta = { id: "art_1", name: "report.pdf", mime: "application/pdf", size: 12 }
    requestPreview({ directory: "/repo/a", target: { kind: "RunArtifact", runId: "job_42", artifactId: "art_1", cloudMeta } })
    expect(takePreview("/repo/a")).toEqual({ kind: "RunArtifact", runId: "job_42", artifactId: "art_1", cloudMeta })
  })

  test("后到的请求取代没被取走的那一个", () => {
    requestPreview({ directory: "/repo/a", target: { kind: "WorkspaceFile", relPath: "a.md" } })
    requestPreview({ directory: "/repo/b", target: { kind: "WorkspaceFile", relPath: "b.md" } })
    expect(takePreview("/repo/a")).toBeUndefined()
    expect(takePreview("/repo/b")).toEqual({ kind: "WorkspaceFile", relPath: "b.md" })
  })
})

// SPEC-desktop-execution-feedback AC-03(DESIGN §4.2 第 2 条):一次自动化运行的同次文件绑定原会话,同目录的别的会话、首页右栏取不走。
describe("绑定原会话的预览请求", () => {
  test("同目录的其它会话与不带会话的右栏取不走;原会话取走", () => {
    const origin = { serverKey: "local", sessionID: "ses_run" }
    requestPreview({ directory: "/repo/a", target: { kind: "WorkspaceFile", relPath: "report.md" }, session: origin })
    expect(takePreview("/repo/a")).toBeUndefined()
    expect(takePreview("/repo/a", { serverKey: "local", sessionID: "ses_other" })).toBeUndefined()
    expect(takePreview("/repo/a", { serverKey: "other", sessionID: "ses_run" })).toBeUndefined()
    expect(pendingPreview()?.session).toEqual(origin)
    expect(takePreview("/repo/a", origin)).toEqual({ kind: "WorkspaceFile", relPath: "report.md" })
    expect(pendingPreview()).toBeUndefined()
  })
  test("不绑定会话的请求照旧给目录相同的任一右栏", () => {
    requestPreview({ directory: "/repo/a", target: { kind: "WorkspaceFile", relPath: "a.md" } })
    expect(takePreview("/repo/a", { serverKey: "local", sessionID: "ses_any" })).toEqual({ kind: "WorkspaceFile", relPath: "a.md" })
  })
})
