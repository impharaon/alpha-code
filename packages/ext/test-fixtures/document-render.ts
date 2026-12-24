import { createHash } from "node:crypto"
import { copyFileSync, cpSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import type { DocumentHost, DocumentCaller, DeferredDocumentCheck } from "../../util/src/codepuppy-document"

const roots: string[] = []
/** 用例结束后删掉它建的目录(afterEach 用)。 */
export function removeDocumentRoots() {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true })
}

/** 一份 PDF、固定的文档资源和一个不起 Python 的转换替身。 */
export function documentRenderFixture() {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "document-render-")))
  roots.push(root)
  const assets = join(root, "assets")
  cpSync(join(import.meta.dir, "document-assets"), assets, { recursive: true })
  const source = join(root, "report.pdf")
  copyFileSync(join(import.meta.dir, "document-runtime/control.pdf"), source)
  mkdirSync(join(root, ".document-output"))
  const caller = { location: { directory: root }, sessionID: "ses_document" } as DocumentCaller
  const deferred: DeferredDocumentCheck[] = []
  let queried = 0
  const host: DocumentHost = {
    pythonEnvironment: async () => ({ CODEPUPPY_DOCUMENT_HOST: join(root, "host.json") }),
    environment: async () => {
      queried++
      return {
        python: process.execPath,
        node: process.execPath,
        nodeModules: join(assets, "node_modules"),
        skills: assets,
        templates: join(assets, "templates"),
        fonts: join(assets, "fonts"),
        workRoot: join(root, ".document-output"), pythonEnvironment: { CODEPUPPY_DOCUMENT_HOST: join(root, "host.json") },
        renderState: { phase: "preparing", stage: "download", received: 1, total: 100 },
      }
    },
    chromiumRender: async () => {
      throw Error("not a Chromium case")
    },
    defer: async (check) => {
      deferred.push(check)
    },
    recordCheck: async () => {
      throw Error("inspection belongs to slice 6")
    },
    subscribeReady: () => () => {},
    subscribeRuntimeVerify: () => async () => {},
  }
  const execute = async (job: string) => {
    mkdirSync(join(job, "pages"))
    const png = readFileSync(join(import.meta.dir, "document-runtime/canvas-2-3.png"))
    const pages = [1, 2].map((number) => {
      const path = join(job, "pages", number + ".png")
      writeFileSync(path, png)
      return { number, path, width: 2, height: 3, sha256: createHash("sha256").update(png).digest("hex") }
    })
    return {
      stdout: JSON.stringify({
        status: "rendered",
        renderer: "pdfium",
        rendererVersion: "component fixture",
        pages,
        pageCount: pages.length,
        diagnostics: [],
      }),
      stderr: "",
      exitCode: 0,
    }
  }
  const input = {
    host,
    assets,
    documentRuntimeRoot: join(root, "runtime"),
    renderScript: join(root, "fixed-render.py"),
    recalculateScript: join(root, "fixed-recalculate.py"),
    chromium: host.chromiumRender,
    execute,
  }
  return { root, source, caller, input, deferred, queried: () => queried }
}
