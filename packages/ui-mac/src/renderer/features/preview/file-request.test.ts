// DESIGN-v033-plugins-preview-office §4.9 / §4.11(`#1951`):外壳投递的一次性预览请求从「工作区文件」放宽到预览来源(工作区文件、运行产物)。
// 目录相符的右栏取走、补上自己的工作区身份后打开;取走即清,别的目录取不走。
import { afterEach, describe, expect, test } from "bun:test"
import { pendingPreview, requestPreview, takePreview } from "./file-request"

afterEach(() => void takePreview(pendingPreview()?.directory))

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
