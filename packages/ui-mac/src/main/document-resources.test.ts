import { afterEach, describe, expect, spyOn, test } from "bun:test"
import * as fs from "node:fs"
import { chmodSync, cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join } from "node:path"
import { DOCUMENT_ASSET_BUILD_DIR, OFFICE_RUNTIME_BUILD_DIR, documentBootstrap, documentResources, documentRuntimeResources, officePythonPath, readDocumentAssets } from "./document-resources"
import { readPinnedFiles } from "./pinned-files"
import { checkOfficeRuntime } from "../../../ext/scripts/program-artifacts"

const temporary: string[] = []
afterEach(() => {
  for (const path of temporary.splice(0)) rmSync(path, { recursive: true, force: true })
})

describe("document resources", () => {
  test("fixed runtime scripts survive the production extraResources copy", async () => {
    const { getConfig } = await import("../../electron-builder.config")
    const entries = getConfig("prod").extraResources
    if (!Array.isArray(entries)) throw Error("missing resources")
    const entry = entries.find((item) => typeof item !== "string" && item.to === "document-runtime/")
    if (!entry || typeof entry === "string") throw Error("runtime scripts not packaged")
    const root = mkdtempSync(join(tmpdir(), "document-fixed-scripts-")); temporary.push(root)
    cpSync(join(import.meta.dir, "../..", entry.from), join(root, entry.to), { recursive: true })
    const result = documentRuntimeResources(root)
    expect(readFileSync(result.verify, "utf8")).toContain("pypdfium2.PdfDocument")
    expect(readFileSync(result.render, "utf8")).toEqual(readFileSync(join(import.meta.dir, "../../../ext/resources/document-runtime/render_document.py"), "utf8"))
    expect(readFileSync(result.updateFields, "utf8")).toContain("getDocumentIndexes()")
    rmSync(result.verify)
    expect(() => documentRuntimeResources(root)).toThrow()
  })
  test.each([false, true])("verified resource projection, packaged=%s, preserves the supplied launcher Node", (packaged) => {
    const input = fixture(packaged)
    const result = documentResources(input)
    expect(result.node).toBe(process.execPath)
    expect(result.python).toBe(officePythonPath(join(input.packaged ? input.resourcesRoot : join(input.resourcesRoot, ".."), input.packaged ? "office-runtime" : `${OFFICE_RUNTIME_BUILD_DIR}/arm64`), "darwin"))
    expect(result.manifest.fonts).toHaveLength(4)
    expect(Object.keys(result.manifest.templates).sort()).toEqual(["docx", "pptx", "xlsx"])
    expect(result.nodeModules).toBe(join(input.packaged ? join(input.resourcesRoot, "document-assets") : join(input.resourcesRoot, "..", DOCUMENT_ASSET_BUILD_DIR), "node_modules"))
  })

  test.each(["interpreter", "font", "template", "digest", "font-licence", "npm-licence"])("rejects a missing or changed %s through the real projection", (fault) => {
    const input = fixture(true)
    const assets = join(input.resourcesRoot, "document-assets")
    const manifest = readDocumentAssets(assets)
    if (fault === "interpreter") rmSync(officePythonPath(join(input.resourcesRoot, "office-runtime"), "darwin"))
    if (fault === "font") rmSync(join(assets, manifest.fonts[0]!.path))
    if (fault === "template") rmSync(join(assets, manifest.templates.pptx.path))
    if (fault === "digest") writeFileSync(join(assets, manifest.templates.docx.path), "changed")
    if (fault.endsWith("licence")) {
      const removed = fault === "font-licence" ? "licenses/OFL-NotoSansSC.txt" : "node_modules/docx/LICENSE"
      rmSync(join(assets, removed))
      writeFileSync(join(assets, "assets.json"), JSON.stringify({ ...manifest, files: manifest.files.filter((file) => file.path !== removed) }))
    }
    expect(() => documentResources(input)).toThrow()
  })

  // #2000 F7: red on 08c18a2c30 — every projection (each Python projection, each verify) read and hashed all asset
  // files again (593 files, 82 MB in the shipped app). An edited file, even one of the same size, is still refused.
  test("a second projection hashes no unchanged asset again; a same-size edit is still refused", () => {
    const input = fixture(true)
    const assets = join(input.resourcesRoot, "document-assets")
    const template = join(assets, readDocumentAssets(assets).templates.docx.path)
    const real = fs.readFileSync
    const reads: string[] = []
    const spy = spyOn(fs, "readFileSync").mockImplementation(((file: fs.PathOrFileDescriptor, options?: never) => {
      reads.push(String(file))
      return real(file, options)
    }) as typeof fs.readFileSync)
    try {
      readDocumentAssets(assets)
      readDocumentAssets(assets)
      expect(reads.filter((file) => file === template)).toHaveLength(1)
      const bytes = real(template)
      bytes[bytes.length - 1] ^= 0xff
      writeFileSync(template, bytes)
      expect(() => readDocumentAssets(assets)).toThrow("document asset digest mismatch")
      expect(reads.filter((file) => file === template)).toHaveLength(2)
    } finally {
      spy.mockRestore()
    }
  })

  test("production asset FileSets survive the real electron-builder copier including root node_modules", async () => {
    const { getConfig } = await import("../../electron-builder.config")
    const builder = Bun.resolveSync("electron-builder", join(import.meta.dir, "../.."))
    const copier = await import(Bun.resolveSync("app-builder-lib/out/fileMatcher.js", dirname(builder)))
    const root = realpathSync(mkdtempSync(join(tmpdir(), "document-real-copier-"))); temporary.push(root)
    const entries = getConfig("prod").extraResources
    if (!Array.isArray(entries)) throw Error("missing resources")
    const source = join(import.meta.dir, "../../../ext/test-fixtures/document-assets")
    const matchers = entries.flatMap((entry) => typeof entry !== "string" && entry.from.startsWith(`../ext/${DOCUMENT_ASSET_BUILD_DIR}/`) ? [new copier.FileMatcher(join(source, entry.from.slice(`../ext/${DOCUMENT_ASSET_BUILD_DIR}`.length)), join(root, entry.to), (value: string) => value, entry.filter)] : [])
    await copier.copyFiles(matchers)
    expect(readDocumentAssets(join(root, "document-assets")).files.length).toBeGreaterThan(0)
    expect(readFileSync(join(root, "document-assets/node_modules/docx/LICENSE"))).toEqual(readFileSync(join(source, "node_modules/docx/LICENSE")))
  })
  test("afterPack rejects a packaged document asset tree without its npm closure", async () => {
    const { getConfig } = await import("../../electron-builder.config")
    const input = fixture(true)
    rmSync(join(input.resourcesRoot, "document-assets/node_modules"), { recursive: true })
    const afterPack = getConfig("prod").afterPack
    if (typeof afterPack !== "function") throw Error("missing afterPack")
    await expect(afterPack({ electronPlatformName: "win32", appOutDir: join(input.resourcesRoot, "..") } as never)).rejects.toThrow()
  })

  test("production packaging includes the one Office runtime and document asset roots", async () => {
    const { getConfig } = await import("../../electron-builder.config")
    const entries = getConfig("prod").extraResources
    if (!Array.isArray(entries)) throw new Error("missing resources")
    expect(entries.filter((entry) => typeof entry !== "string" && entry.to === "document-assets/")).toEqual([{ from: `../ext/${DOCUMENT_ASSET_BUILD_DIR}/`, to: "document-assets/" }])
    const mac = getConfig("prod").mac?.extraResources
    expect([...entries, ...(Array.isArray(mac) ? mac : [])].filter((entry) => typeof entry !== "string" && entry.to === "office-runtime/")).toHaveLength(1)
  })

  test("Windows interpreter layout and PE target use real pinned archive headers", () => {
    const root = mkdtempSync(join(tmpdir(), "office-pe-")); temporary.push(root)
    cpSync(join(import.meta.dir, "fixtures/office-python-win32-x64.header.bin"), join(root, "python.exe"))
    expect(officePythonPath(root, "win32")).toBe(join(root, "python.exe"))
    expect(checkOfficeRuntime(root, "x64", "win32")).toEqual([])
    const bytes = readFileSync(join(root, "python.exe"))
    bytes.writeUInt16LE(0x014c, bytes.readUInt32LE(60) + 4)
    writeFileSync(join(root, "python.exe"), bytes)
    expect(checkOfficeRuntime(root, "x64", "win32")[0]).toContain("expected win32-x64 PE")
    expect(() => officePythonPath(root, "linux")).toThrow("unsupported")
  })


})

// #1895 单元三 D3:办公技能不再是随包资源 —— resources/ 下没有 factory-skills,随包清单不再声明它,
// 资源投影里也没有 skills(技能目录由 main 从已安装的 package:office 解析,见 document-office-skills.ts)。
test("factory-skills is retired: not in resources/, not declared for packaging, not in the resource projection", async () => {
  const { bundledRuntimes } = await import("../../scripts/bundled-runtimes.manifest")
  expect(existsSync(join(import.meta.dir, "../../resources/factory-skills"))).toBe(false)
  expect(bundledRuntimes.resources.some((resource) => resource.id === "factory-skills" || resource.destination.startsWith("factory-skills"))).toBe(false)
  expect(Object.keys(documentResources(fixture(true)))).not.toContain("skills")
})

// Integration layer: the bootstrap projection ext registers with is the host's own resolution, not a second path convention.
test("the document bootstrap projection carries the host's resolved paths and only the trusted LibreOffice pins", () => {
  const input = fixture(true)
  cpSync(join(import.meta.dir, "../../../ext/resources/document-runtime"), join(input.resourcesRoot, "document-runtime"), { recursive: true })
  const manifest = readPinnedFiles()
  const userData = realpathSync(mkdtempSync(join(tmpdir(), "document-bootstrap-user-"))); temporary.push(userData)
  const projection = documentBootstrap({ ...input, userData, manifest })
  const host = documentResources(input)
  expect([projection.python, projection.templates]).toEqual([host.python, host.templates])
  expect(projection.assets).toBe(join(input.resourcesRoot, "document-assets"))
  expect(projection.verify).toBe(documentRuntimeResources(input.resourcesRoot).verify)
  expect(projection.documentRuntimeRoot).toBe(join(userData, "runtimes", "document-runtime"))
  expect(projection.libreoffice.map((file) => file.id).sort()).toEqual(manifest.files.filter((file) => file.family === "libreoffice").map((file) => file.id).sort())
  expect(projection.libreoffice.length).toBeGreaterThan(0)
  expect(() => documentBootstrap({ ...input, userData, manifest, platform: "linux" })).toThrow("no document resources")
  rmSync(join(input.resourcesRoot, "document-runtime", "render_document.py"))
  expect(() => documentBootstrap({ ...input, userData, manifest })).toThrow()
})

function fixture(packaged: boolean) {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "document-resources-"))); temporary.push(root)
  const resourcesRoot = join(root, "resources")
  const assets = packaged ? join(resourcesRoot, "document-assets") : join(root, DOCUMENT_ASSET_BUILD_DIR)
  cpSync(join(import.meta.dir, "../../../ext/test-fixtures/document-assets"), assets, { recursive: true })
  mkdirSync(join(assets, "node_modules"), { recursive: true })
  const runtime = packaged ? join(resourcesRoot, "office-runtime") : join(root, OFFICE_RUNTIME_BUILD_DIR, "arm64")
  mkdirSync(join(runtime, "bin"), { recursive: true })
  cpSync(join(import.meta.dir, "fixtures/office-python-darwin-arm64.header.bin"), officePythonPath(runtime, "darwin"))
  chmodSync(officePythonPath(runtime, "darwin"), 0o755)
  return { resourcesRoot, packaged, platform: "darwin" as const, node: process.execPath }
}


test("Office runtime copy sources follow the packaging target, including Windows built on a Mac host", async () => {
  const { getConfig } = await import("../../electron-builder.config")
  const config = getConfig("prod")
  const windows = config.win?.extraResources
  expect(Array.isArray(windows) && windows.filter((entry) => typeof entry !== "string" && entry.to === "office-runtime/")).toEqual([expect.objectContaining({ from: `../ext/${OFFICE_RUNTIME_BUILD_DIR}/win32-x64/`, to: "office-runtime/" })])
  const mac = config.mac?.extraResources
  expect(Array.isArray(mac) && mac.some((entry) => typeof entry !== "string" && entry.to === "office-runtime/" && !entry.from.includes("win32"))).toBe(true)
  expect(Array.isArray(config.extraResources) && config.extraResources.some((entry) => typeof entry !== "string" && entry.to === "office-runtime/")).toBe(false)
})
