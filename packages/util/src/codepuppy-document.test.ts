import { describe, expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import { isDocumentRuntimeState, isDocumentRuntimeVerifyTask, isDocumentRuntimeVerifyReceipt, sameDocumentVerifyRef } from "./codepuppy-document.js"
const task = { taskId: "task-1", sidecarGeneration: 1, registrationId: "registration-1", location: { directory: "/workspace" }, pinId: "libreoffice/darwin-arm64/26.8.3", pinSha256: "a".repeat(64), kind: "libreoffice", runtimeRoot: "/state/candidate", jobRoot: "/state/jobs/one" }
describe("document runtime", () => {
  test("Node can load the source contract through workspace exports", () => {
    const result = spawnSync("node", ["--input-type=module", "--eval", 'import { isDocumentRuntimeState } from "@opencode/util/codepuppy-document"; if (!isDocumentRuntimeState({ phase: "ready", version: "26.8.3", executable: "/runtime/bin/python3" })) process.exit(1)'], {
      cwd: new URL("..", import.meta.url),
      encoding: "utf8",
    })
    expect(result.stderr).not.toContain("ERR_")
    expect(result.status).toBe(0)
  })
  test("validates pure task and completion data without accepting malformed identity/results", () => {
    expect(isDocumentRuntimeVerifyTask(task)).toBe(true)
    const receipt = { ...task, status: "completed", version: "26.8.3", pdfPath: "/state/jobs/one/control.pdf", pdfSha256: "b".repeat(64), pageCount: 2 }
    expect(isDocumentRuntimeVerifyReceipt(receipt)).toBe(true)
    for (const changed of [{ sidecarGeneration: -1 }, { pinSha256: "no" }, { runtimeRoot: "relative" }, { location: { directory: "relative" } }, { pinId: "libreoffice/darwin-x64/26.8.3" }]) expect(isDocumentRuntimeVerifyTask({ ...task, ...changed })).toBe(false)
    for (const changed of [{ pageCount: 0 }, { pdfSha256: "no" }, { pdfPath: "relative" }]) expect(isDocumentRuntimeVerifyReceipt({ ...receipt, ...changed })).toBe(false)
    if (!isDocumentRuntimeVerifyTask(task)) throw Error("invalid fixture")
    expect(sameDocumentVerifyRef(task, { ...task, registrationId: "other" })).toBe(false)
  })
  test("validates genuine progress units, ready paths and shared failure shapes", () => {
    for (const state of [{ phase: "preparing", stage: "download", received: 100, total: 200 }, { phase: "ready", version: "26.8.3", executable: "C:\\runtime\\program\\soffice.com" }, { phase: "failed", failure: { kind: "unknown", detail: "integrity" } }]) expect(isDocumentRuntimeState(state)).toBe(true)
    for (const state of [{ phase: "ready", executable: "/soffice" }, { phase: "preparing", stage: "download", received: 3, total: 2 }, { phase: "failed", failure: { kind: "download" } }]) expect(isDocumentRuntimeState(state)).toBe(false)
  })
})

import { isRenderRequest, isRenderResult, documentMetadata, documentArtifactFromMetadata, documentOutcomeFromMetadata, documentHost, publishDocumentHost, type DocumentHost, type RenderResult } from "./codepuppy-document.js"
describe("document render receipts", () => {
  const artifact = { checkId: "check", kind: "pdf" as const, sourcePath: "/workspace/report.pdf", sourceSha256: "a".repeat(64), artifactPath: "/workspace/report.pdf", artifactSha256: "a".repeat(64) }
  test("all normal result arms retain one shared, validated artifact envelope", () => {
    const results: RenderResult[] = [{ status: "pending", checkId: "check", artifact, runtime: { phase: "preparing", stage: "verify" } }, { status: "failed", code: "conversion", detail: "LO failed", artifact }, { status: "rendered", receipt: { ...artifact, id: "render", revision: 0, renderer: "pdfium", rendererVersion: "test", pageCount: 1, pages: [{ number: 1, path: "/workspace/.document-output/1.png", sha256: "b".repeat(64), width: 2, height: 3 }], template: null, diagnostics: [] } }]
    for (const result of results) {
      expect(isRenderResult(result)).toBe(true)
      expect(documentArtifactFromMetadata(documentMetadata(result))).toMatchObject(artifact)
    }
    expect(documentArtifactFromMetadata({ codepuppyDocument: { schemaVersion: 2, artifact } })).toBeUndefined()
    expect(documentArtifactFromMetadata({ codepuppyDocument: { schemaVersion: 1, artifact: { ...artifact, artifactSha256: "bad" } } })).toBeUndefined()
    const rendered = results[2]
    if (rendered.status !== "rendered") throw Error("fixture")
    expect(isRenderResult({ ...rendered, receipt: { ...rendered.receipt, pageCount: 2 } })).toBe(false)
  })
  test("#1922 the metadata records the render outcome; an absent or unknown outcome reads as not checked", () => {
    const rendered: RenderResult = { status: "rendered", receipt: { ...artifact, id: "render", revision: 0, renderer: "pdfium", rendererVersion: "test", pageCount: 1, pages: [{ number: 1, path: "/workspace/.document-output/1.png", sha256: "b".repeat(64), width: 2, height: 3 }], template: null, diagnostics: [] } }
    expect(documentOutcomeFromMetadata(documentMetadata(rendered))).toBe("rendered")
    expect(documentOutcomeFromMetadata(documentMetadata({ status: "failed", code: "structure", detail: "no master", artifact }))).toBe("failed")
    expect(documentOutcomeFromMetadata(documentMetadata({ status: "pending", checkId: "check", artifact, runtime: { phase: "preparing", stage: "verify" } }))).toBe("pending")
    expect(documentOutcomeFromMetadata({ codepuppyDocument: { schemaVersion: 1, artifact } })).toBeUndefined()
    expect(documentOutcomeFromMetadata({ codepuppyDocument: { schemaVersion: 1, artifact, outcome: "ok" } })).toBeUndefined()
    expect(documentOutcomeFromMetadata({ codepuppyDocument: { schemaVersion: 2, artifact, outcome: "rendered" } })).toBeUndefined()
  })
  test("request geometry and design output obey the frozen business shape", () => {
    expect(isRenderRequest({ kind: "pdf", path: "/workspace/report.pdf", dpi: 0.25 })).toBe(true)
    expect(isRenderRequest({ kind: "html", path: "/workspace/report.html", viewport: { width: 1, height: 1 } })).toBe(true)
    for (const value of [{ kind: "design", path: "/workspace/source.html" }, { kind: "pdf", path: "/workspace/report.pdf", outputPath: "/workspace/out.png" }, { kind: "pdf", path: "/workspace/report.pdf", dpi: Infinity }]) expect(isRenderRequest(value)).toBe(false)
    // r6: templatePath is an absolute path and only for Word/PPT.
    for (const kind of ["docx", "pptx"]) expect(isRenderRequest({ kind, path: `/workspace/report.${kind}`, templatePath: `/workspace/company.${kind}` })).toBe(true)
    for (const value of [{ kind: "pptx", path: "/workspace/deck.pptx", templatePath: "company.pptx" }, { kind: "xlsx", path: "/workspace/sales.xlsx", templatePath: "/workspace/company.xlsx" }, { kind: "pdf", path: "/workspace/report.pdf", templatePath: "/workspace/company.pdf" }]) expect(isRenderRequest(value)).toBe(false)
  })
  test("a receipt's template is a bundled source with its id/version or a user source with its host record", () => {
    const result = { status: "rendered", receipt: { ...artifact, id: "render", revision: 0, renderer: "pdfium", rendererVersion: "test", pageCount: 1, pages: [{ number: 1, path: "/workspace/.document-output/1.png", sha256: "b".repeat(64), width: 2, height: 3 }], diagnostics: [] } }
    const bundled = { source: "bundled", id: "bundled:chinese-presentation", version: "2", path: "/app/document-assets/templates/chinese-presentation.pptx", sha256: "c".repeat(64) }
    const user = { source: "user", path: "/workspace/.codepuppy/attachments/0a6d2b8e-6f0e-4a52-9a0c-5c7d8c1f2e3a/company.pptx", sha256: "d".repeat(64), supplied: { via: "attachment", messageID: "msg_01" } }
    for (const template of [bundled, user, { ...user, supplied: { via: "message-path", messageID: "msg_02" } }]) expect(isRenderResult({ ...result, receipt: { ...result.receipt, template } })).toBe(true)
    for (const template of [{ ...bundled, id: undefined }, { ...bundled, version: "" }, { ...user, supplied: undefined }, { ...user, supplied: { via: "model", messageID: "msg_01" } }, { ...user, supplied: { via: "attachment", messageID: "01" } }, { ...user, source: "claimed" }])
      expect(isRenderResult({ ...result, receipt: { ...result.receipt, template } }), JSON.stringify(template)).toBe(false)
  })
  test("a process publishes exactly one real host and never fabricates an unregistered fallback", () => {
    expect(() => documentHost()).toThrow("not published")
    const host = {} as DocumentHost
    publishDocumentHost(host)
    expect(documentHost()).toBe(host)
    expect(() => publishDocumentHost(host)).toThrow("already published")
  })
})

test("Python environment lookup is Location-bound and derived environment matching is exact", async () => {
  const { documentPythonEnvironmentFor, publishDocumentPythonEnvironment, matchesDocumentPythonEnvironment } = await import("./codepuppy-document.js")
  const location = { directory: "/workspace" } as never
  const environment = { CODEPUPPY_DOCUMENT_HOST: "/private/python-host/8/registration/host.json" }
  const clear = publishDocumentPythonEnvironment(location, environment)
  try {
    expect(documentPythonEnvironmentFor(location)).toEqual(environment)
    expect(documentPythonEnvironmentFor({ directory: "/workspace", workspaceID: "other" } as never)).toBeUndefined()
    expect(matchesDocumentPythonEnvironment(environment, environment)).toBe(true)
    expect(matchesDocumentPythonEnvironment({ CODEPUPPY_DOCUMENT_HOST: "/foreign/host.json" }, environment)).toBe(false)
    expect(matchesDocumentPythonEnvironment(undefined, environment)).toBe(false)
    expect(matchesDocumentPythonEnvironment(environment)).toBe(false)
  } finally { clear() }
  expect(documentPythonEnvironmentFor(location)).toBeUndefined()
})

test("calculation receipts require actual source/result hashes and typed error locations", async () => {
  const { isExcelRecalculateResult } = await import("./codepuppy-document.js")
  const receipt = { status: "recalculated", id: "calculation", path: "/workspace/book.xlsx", sourceSha256: "a".repeat(64), resultSha256: "b".repeat(64), formulaCount: 1, errors: [{ sheet: "Data", cell: "B2", formula: "=#REF!", error: "#REF!" }], diagnostics: [] }
  expect(isExcelRecalculateResult(receipt)).toBe(true)
  expect(isExcelRecalculateResult({ ...receipt, resultSha256: "not-a-hash" })).toBe(false)
  expect(isExcelRecalculateResult({ ...receipt, errors: [{ cell: "B2" }] })).toBe(false)
  expect(isExcelRecalculateResult({ status: "pending", checkId: "calculation", runtime: { phase: "preparing", stage: "download" } })).toBe(true)
})

import type { PinnedFileId, PinnedTarget } from "./codepuppy-pinned-files.js"
// Type-level contract: bun typecheck must reject a removed OCR family or restored Intel Mac target.
const ocrPin: PinnedFileId = "ocr-model/any/contract-sample"
const noIntelMac: Extract<PinnedTarget, "darwin-x64"> extends never ? true : false = true
test("pinned file types follow the current family and target authority", () => {
  expect(ocrPin).toBe("ocr-model/any/contract-sample")
  expect(noIntelMac).toBe(true)
})
