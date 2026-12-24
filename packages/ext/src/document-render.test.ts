import { afterAll, afterEach, beforeAll, describe, expect, test, spyOn } from "bun:test"
import { createHash } from "node:crypto"
import {
  chmodSync,
  copyFileSync,
  cpSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join } from "node:path"
import { createDocumentPreviewConverter, createDocumentRenderer } from "./document-render"
import { createDocumentInspection } from "./document-check"
import { createDocumentTool } from "./document-tool"
import { documentRenderFixture as fixture, removeDocumentRoots } from "../test-fixtures/document-render"
import type { DocumentHost, DocumentCaller, DeferredDocumentCheck } from "../../util/src/codepuppy-document"
afterEach(removeDocumentRoots)

describe("document preview conversion", () => {
  test("a cancellation that lands while the converted PDF is being resolved removes the job and reports cancelled", async () => {
    const f = fixture()
    const source = join(f.root, "deck.pptx")
    copyFileSync(join(f.input.assets, "templates/chinese-presentation.pptx"), source)
    const libreoffice = join(f.input.documentRuntimeRoot, "libreoffice")
    mkdirSync(libreoffice, { recursive: true })
    writeFileSync(join(libreoffice, "soffice"), "")
    const controller = new AbortController()
    let pdf = ""
    const convert = createDocumentPreviewConverter({
      python: "/bundled/python3",
      assets: f.input.assets,
      documentRuntimeRoot: f.input.documentRuntimeRoot,
      renderScript: join(f.root, "render_document.py"),
      execute: async (job) => {
        mkdirSync(join(job.jobRoot, "pdf"))
        pdf = join(job.jobRoot, "pdf", "source.pdf")
        writeFileSync(pdf, "%PDF-1.7\n")
        return { stdout: JSON.stringify({ status: "converted", pdfPath: pdf, pdfSha256: "c".repeat(64) }), stderr: "", exitCode: 0 }
      },
    })
    const fs = await import("node:fs/promises")
    const resolve = fs.realpath
    const cancelling = spyOn(fs, "realpath").mockImplementation((async (file: unknown, ...rest: unknown[]) => {
      if (file === pdf) controller.abort()
      return (resolve as (...args: unknown[]) => Promise<unknown>)(file, ...rest)
    }) as never)
    try {
      const result = await convert(
        { sourcePath: source, sourceSha256: createHash("sha256").update(readFileSync(source)).digest("hex"), python: "/bundled/python3", soffice: join(libreoffice, "soffice") },
        controller.signal,
      )
      expect(result).toEqual({ status: "failed", code: "timeout", detail: "preview conversion cancelled" })
      expect(readdirSync(join(f.input.documentRuntimeRoot, "jobs"))).toEqual([])
    } finally {
      cancelling.mockRestore()
    }
  })
})

describe("document render", () => {
  test("invalid business parameters do no filesystem/environment work", async () => {
    const f = fixture()
    const render = createDocumentRenderer(f.input)
    for (const request of [
      { kind: "pdf", path: f.source, dpi: Infinity },
      { kind: "design", path: f.source },
      { kind: "pdf", path: "relative" },
      { kind: "pdf", path: f.source, viewport: { width: 0, height: 3 } },
      { kind: "docx", path: f.source, templatePath: "company.docx" },
      { kind: "pdf", path: f.source, templatePath: f.source },
    ])
      expect((await render(f.caller, request as never)).status).toBe("failed")
    expect(f.queried()).toBe(0)
  })
  test("mismatched Office/PDF containers fail before the environment is queried", async () => {
    const f = fixture()
    const render = createDocumentRenderer(f.input)
    expect(await render(f.caller, { kind: "docx", path: f.source })).toMatchObject({
      status: "failed",
      code: "invalid-input",
    })
    expect(f.queried()).toBe(0)
  })
  test("validates every returned page and binds rerenders/corrections to the owning session and artifact", async () => {
    const f = fixture()
    const render = createDocumentRenderer(f.input)
    const result = await render(f.caller, { kind: "pdf", path: f.source })
    expect(result.status).toBe("rendered")
    if (result.status !== "rendered") throw Error(JSON.stringify(result))
    expect(result.receipt.pageCount).toBe(2)
    const correction = await render(f.caller, { kind: "pdf", path: f.source }, result.receipt.checkId, 1)
    expect(correction.status).toBe("rendered")
    const foreign = await render(
      { ...f.caller, sessionID: "ses_other" as DocumentCaller["sessionID"] },
      { kind: "pdf", path: f.source },
      result.receipt.checkId,
      1,
    )
    expect(foreign).toMatchObject({ status: "failed", code: "invalid-input" })
  })
  test("a first render with an invented checkId tells the model to omit it, and the next call without it renders", async () => {
    const f = fixture()
    const tool = createDocumentTool({ check: createDocumentInspection().check,
      host: () => f.input.host,
      location: f.caller.location,
      render: createDocumentRenderer(f.input),
    })
    const context = { sessionID: f.caller.sessionID, signal: new AbortController().signal, progress: async () => {} } as never
    // The model's actual first call in the 2026-11-28 X2 run (r3-paid/runs/X2.messages.json), on this fixture's file.
    const invented = JSON.parse(String((await tool.execute({ action: "render", request: { kind: "pdf", path: f.source }, checkId: "sales-layout-1", revision: 0 }, context)).content))
    expect(invented).toMatchObject({ status: "failed", code: "invalid-input" })
    expect(invented.detail).toContain("omit checkId")
    expect(invented.detail).toContain("receipt.checkId")
    const retried = JSON.parse(String((await tool.execute({ action: "render", request: { kind: "pdf", path: f.source } }, context)).content))
    expect(retried.status).toBe("rendered")
  })
  test("pending Office artifacts persist before return and are included in normal completed tool metadata", async () => {
    const f = fixture()
    const source = join(f.root, "report.docx")
    copyFileSync(join(f.input.assets, "templates/chinese-report.docx"), source)
    const tool = createDocumentTool({ check: createDocumentInspection().check,
      host: () => f.input.host,
      location: f.caller.location,
      render: createDocumentRenderer(f.input),
    })
    const result = await tool.execute({ action: "render", request: { kind: "docx", path: source } }, {
      sessionID: f.caller.sessionID,
      signal: new AbortController().signal,
      progress: async () => {},
    } as never)
    expect(JSON.parse(String(result.content))).toMatchObject({ status: "pending" })
    expect(f.deferred).toHaveLength(1)
    expect(result.metadata).toMatchObject({
      codepuppyDocument: { schemaVersion: 1, artifact: { sourcePath: source, artifactPath: source } },
    })
    expect(JSON.parse(String(result.content)).status).toBe("pending")
  })
  test("wrong page digest returns failure while preserving the actual current artifact", async () => {
    const f = fixture()
    const render = createDocumentRenderer({
      ...f.input,
      execute: async (job, python, signal) => {
        const output = await f.input.execute(job)
        const value = JSON.parse(output.stdout)
        value.pages[1].sha256 = "a".repeat(64)
        return { ...output, stdout: JSON.stringify(value) }
      },
    })
    const result = await render(f.caller, { kind: "pdf", path: f.source })
    expect(result).toMatchObject({ status: "failed", code: "raster", artifact: { artifactPath: f.source } })
  })
})


test("rendering uses a private profile without reinstalling the prepared runtime fonts", async () => {
  const f = fixture()
  const source = join(f.root, "report.docx")
  copyFileSync(join(f.input.assets, "templates/chinese-report.docx"), source)
  const environment = f.input.host.environment
  f.input.host.environment = async (caller) => ({ ...await environment(caller), renderState: { phase: "ready", version: "fixture", executable: "/runtime/LibreOffice.app/Contents/MacOS/soffice" } })
  const fonts = await import("../host/shared/document-runtime-fonts")
  const installer = spyOn(fonts, "prepareDocumentFonts")
  try {
    const render = createDocumentRenderer({ ...f.input, execute: async (job) => { const output = await f.input.execute(job); const result = JSON.parse(output.stdout); return { ...output, stdout: JSON.stringify({ ...result, renderer: "libreoffice-pdfium" }) } } })
    expect((await render(f.caller, { kind: "docx", path: source })).status).toBe("rendered")
    expect(installer.mock.calls).toHaveLength(0)
  } finally { installer.mockRestore() }
})

for (const failure of ["receipt", "malformed", "process"] as const) test(`Excel ${failure} calculation failure still produces layout pages and an incomplete-calculation diagnostic`, async () => {
  const f = fixture()
  const source = join(f.root, "sales.xlsx")
  copyFileSync(join(f.input.assets, "templates/chinese-analysis.xlsx"), source)
  const environment = f.input.host.environment
  f.input.host.environment = async (caller) => ({ ...await environment(caller), renderState: { phase: "ready", version: "fixture", executable: "/runtime/LibreOffice.app/Contents/MacOS/soffice" } })
  const process = await import("./document-process")
  const calculation = spyOn(process, "runDocumentPython").mockImplementation(async () => {
    if (failure === "process") throw Error("calculation process unavailable")
    return { stdout: failure === "receipt" ? JSON.stringify({ status: "failed", code: "calculation", detail: "unsupported formula" }) : "invalid receipt", stderr: "", exitCode: 0 }
  })
  try {
    const render = createDocumentRenderer({ ...f.input, execute: async (job) => { const output = await f.input.execute(job); const result = JSON.parse(output.stdout); return { ...output, stdout: JSON.stringify({ ...result, renderer: "libreoffice-pdfium" }) } } })
    const result = await render(f.caller, { kind: "xlsx", path: source })
    expect(result.status).toBe("rendered")
    if (result.status !== "rendered") throw Error(JSON.stringify(result))
    expect(result.receipt.pages).toHaveLength(2)
    expect(result.receipt.diagnostics.join("\n")).toContain("Excel recalculation did not complete")
    expect(result.receipt.diagnostics.join("\n")).not.toContain('"recalculationId"')
  } finally { calculation.mockRestore() }
})
