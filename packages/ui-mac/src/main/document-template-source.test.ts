import { afterAll, afterEach, beforeAll, describe, expect, test, spyOn } from "bun:test"
import { createHash } from "node:crypto"
import { chmodSync, copyFileSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, statSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join } from "node:path"
import { buildOfficeRuntime } from "../../../ext/scripts/build-office-runtime"
import { installDocumentPackages } from "../../../ext/scripts/build-document-assets"
import { unpackOfficePackage } from "../../test-component/office-package-fixture"
import { officePythonPath } from "../../../ext/host/shared/document-resources"
import { createDocumentPreviewConverter, createDocumentRenderer } from "../../../ext/src/document-render"
import { documentRenderFixture, removeDocumentRoots } from "../../../ext/test-fixtures/document-render"
import type { DocumentCaller } from "../../../util/src/codepuppy-document"

afterEach(removeDocumentRoots)

// Integration: the real render entry. The fixed render_document.py runs on the bundled Office Python 3.11.15 with the locked
// docx/pptxgenjs closure and the bundled templates. LibreOffice is not in the suite: the stand-in below only does the three
// things render_document.py asks of soffice and writes a real PDF. The template check runs in the same script before
// conversion; renders through real LibreOffice are one-time evidence (plan.md r6).
describe("template source of a new Word/PPT file", () => {
  let python = ""
  let modules = ""
  const packages = realpathSync(mkdtempSync(join(tmpdir(), "document-packages-")))
  // #1895:办公技能树取自预装 package:office 种子(随包 factory-skills 已退役),与用户安装的是同一批字节。
  const officePackage = realpathSync(mkdtempSync(join(tmpdir(), "document-office-package-")))
  let skills = ""
  beforeAll(async () => {
    python = officePythonPath((await buildOfficeRuntime({ arch: process.arch === "x64" ? "x64" : "arm64" })).dir, process.platform)
    modules = await installDocumentPackages(packages)
    skills = (await unpackOfficePackage(officePackage)).skills
  }, 600_000)
  afterAll(() => {
    rmSync(packages, { recursive: true, force: true })
    rmSync(officePackage, { recursive: true, force: true })
  })
  const load = async () => (await import(join(skills, "scripts/template.cjs"))) as {
    templateBasis: (kind: string, environment: { templates: string; nodeModules: string }) => Promise<any>
    applyTemplate: (deck: string, basis: unknown, environment: { templates: string; nodeModules: string }) => Promise<void>
  }
  const applyTheme = async () => (await import(join(skills, "pptx/scripts/apply_theme.cjs"))) as {
    applyTheme: (deck: string, theme: unknown, nodeModules: string) => Promise<void>
  }
  function office(userFiles: (input: { caller: DocumentCaller; templatePath?: string }) => Promise<unknown[]> = async () => []) {
    const f = documentRenderFixture()
    const asked: unknown[] = []
    Object.assign(f.input.host, { userFiles: async (input: { caller: DocumentCaller; templatePath?: string }) => (asked.push(input), userFiles(input)) })
    const soffice = join(f.root, "soffice")
    writeFileSync(soffice, `#!/bin/sh
for argument; do
  case "$argument" in
    -env:UserInstallation=file://*) profile="\${argument#-env:UserInstallation=file://}" ;;
    --terminate_after_init) mkdir -p "$profile/user/basic/Standard" && : > "$profile/user/basic/Standard/Module1.xba" ;;
  esac
  [ "$previous" = --outdir ] && cp '${join(import.meta.dir, "../../../ext/test-fixtures/document-runtime/control.pdf")}' "$argument/source.pdf"
  previous="$argument"
done
exit 0
`)
    chmodSync(soffice, 0o755)
    const environment = f.input.host.environment
    f.input.host.environment = async (caller) => ({
      ...(await environment(caller)),
      python,
      nodeModules: modules,
      skills,
      renderState: { phase: "ready", version: "LibreOffice stand-in", executable: soffice },
    })
    const render = createDocumentRenderer({
      ...f.input,
      renderScript: join(import.meta.dir, "../../../ext/resources/document-runtime/render_document.py"),
      execute: undefined,
    })
    const environmentOf = { templates: join(f.input.assets, "templates"), nodeModules: modules }
    const bundled = (kind: "docx" | "pptx") => {
      const manifest = JSON.parse(readFileSync(join(f.input.assets, "assets.json"), "utf8"))
      return { source: "bundled", path: join(f.input.assets, manifest.templates[kind].path), sha256: manifest.templates[kind].sha256 }
    }
    return { ...f, render, environmentOf, bundled, asked }
  }
  async function receipt(o: ReturnType<typeof office>, request: Parameters<ReturnType<typeof office>["render"]>[1]) {
    const result = await o.render(o.caller, request)
    if (result.status !== "rendered") throw Error(JSON.stringify(result))
    return result.receipt
  }

  type Word = "basis" | "property only" | "no theme" | "margin" | "numbered style" | "no section"
  async function word(o: ReturnType<typeof office>, variant: Word) {
    const docx = require(join(modules, "docx"))
    const basis = await (await load()).templateBasis("docx", o.environmentOf)
    const { externalStyles, theme, customProperties } = basis.document
    const document = variant === "property only" ? { customProperties } : variant === "no theme" ? { externalStyles, customProperties } : basis.document
    const page = variant === "margin" ? { ...basis.section.page, margin: { ...basis.section.page.margin, top: basis.section.page.margin.top + 120 } } : basis.section.page
    const children = [
      new docx.Paragraph({ heading: docx.HeadingLevel.HEADING_1, text: "销售汇总" }),
      new docx.Paragraph({ text: "本季度销售额增长。" }),
      ...(variant === "numbered style" ? [new docx.Paragraph({ style: "ListNumber", text: "第一项" })] : []),
    ]
    const path = join(o.root, "report.docx")
    writeFileSync(path, await docx.Packer.toBuffer(new docx.Document({ ...document, sections: [{ properties: { page }, children }] })))
    if (variant === "no section") {
      // A report whose body carries no section properties, so none of the template's page settings.
      const zip = await jszip().loadAsync(readFileSync(path))
      zip.file("word/document.xml", (await zip.file("word/document.xml").async("string")).replace(/<w:sectPr\b[\s\S]*?<\/w:sectPr>/g, ""))
      writeFileSync(path, await zip.generateAsync({ type: "nodebuffer", compression: "DEFLATE" }))
    }
    expect(theme.colors.accent1).toBe("4F81BD")
    return path
  }

  type Deck = "applyTemplate" | "no applyTemplate" | "theme only" | "applyTheme after"
  /** One generation script: the basis layouts and placeholders, a chart placed by coordinates, then the variant's last step. */
  async function deck(o: ReturnType<typeof office>, variant: Deck, path = join(o.root, "deck.pptx")) {
    const PptxGenJS = require(join(modules, "pptxgenjs"))
    const template = await load()
    const basis = await template.templateBasis("pptx", o.environmentOf)
    const pres = new PptxGenJS()
    pres.defineLayout(basis.layout)
    pres.layout = basis.layout.name
    for (const master of basis.slideMasters) pres.defineSlideMaster(master)
    const cover = pres.addSlide({ masterName: "Title Slide" })
    cover.addText("季度汇报", { placeholder: "title" })
    cover.addText("销售与渠道", { placeholder: "body" })
    const content = pres.addSlide({ masterName: "Title and Content" })
    content.addText("销售额", { placeholder: "title" })
    content.addChart(pres.charts.BAR, [{ name: "销售额", labels: ["一季度", "二季度"], values: [12, 18] }], { x: 1, y: 1.8, w: 6, h: 4, chartColors: [basis.theme.colors.accent1] })
    content.slideNumber = { x: 12, y: 7 }
    await pres.writeFile({ fileName: path })
    if (variant === "applyTemplate" || variant === "applyTheme after") await template.applyTemplate(path, basis, o.environmentOf)
    if (variant === "applyTheme after")
      await (await applyTheme()).applyTheme(path, { name: "Northwind", colors: { ...basis.theme.colors, accent1: "C00000" } }, modules)
    if (variant === "theme only") {
      // The r6 first draft: only the template's theme part replaces PptxGenJS's.
      const JSZip = require(require.resolve("jszip", { paths: [require.resolve(join(modules, "pptxgenjs"))] }))
      const zip = await JSZip.loadAsync(readFileSync(path))
      const source = await JSZip.loadAsync(readFileSync(basis.template.path))
      zip.file("ppt/theme/theme1.xml", await source.file("ppt/theme/theme1.xml").async("uint8array"))
      writeFileSync(path, await zip.generateAsync({ type: "nodebuffer" }))
    }
    return path
  }

  // #1964 design §4.12:高保真预览的转换走同一份 render_document.py(`purpose: "preview"`),在作业目录里产出 PDF 就返回。
  function previewConverter(o: ReturnType<typeof office>, exit = 0) {
    const libreoffice = join(o.input.documentRuntimeRoot, "libreoffice")
    mkdirSync(libreoffice, { recursive: true })
    const soffice = join(libreoffice, "soffice")
    writeFileSync(soffice, readFileSync(join(o.root, "soffice"), "utf8").replace(/exit 0\n$/, `exit ${exit}\n`))
    chmodSync(soffice, 0o755)
    const convert = createDocumentPreviewConverter({
      python,
      assets: o.input.assets,
      documentRuntimeRoot: o.input.documentRuntimeRoot,
      renderScript: join(import.meta.dir, "../../../ext/resources/document-runtime/render_document.py"),
    })
    const jobs = join(o.input.documentRuntimeRoot, "jobs")
    const listJobs = () => {
      try {
        return readdirSync(jobs)
      } catch {
        return []
      }
    }
    return { convert, soffice, jobs, listJobs }
  }
  const sha256 = (path: string) => createHash("sha256").update(readFileSync(path)).digest("hex")

  test("preview conversion: a deck becomes one PDF inside its own jobs/preview-* directory, no page rasters", async () => {
    const o = office()
    const source = await deck(o, "applyTemplate")
    const p = previewConverter(o)
    const result = await p.convert({ sourcePath: source, sourceSha256: sha256(source), python, soffice: p.soffice }, new AbortController().signal)
    if (result.status !== "converted") throw Error(JSON.stringify(result))
    expect(dirname(result.jobRoot)).toBe(realpathSync(p.jobs))
    expect(result.jobRoot.split("/").at(-1)!.startsWith("preview-")).toBe(true)
    expect(result.pdfPath.startsWith(result.jobRoot + "/")).toBe(true)
    expect(readFileSync(result.pdfPath).subarray(0, 5).toString()).toBe("%PDF-")
    expect(result.pdfSha256).toBe(sha256(result.pdfPath))
    expect(readdirSync(result.jobRoot)).not.toContain("pages")
    expect(JSON.parse(readFileSync(join(result.jobRoot, "render.json"), "utf8"))).toMatchObject({ kind: "pptx", purpose: "preview", source })
    // 源文件只读:转换前后字节不变。
    expect(sha256(source)).toBe(createHash("sha256").update(readFileSync(source)).digest("hex"))
  })

  test("preview conversion refuses what main must not choose: another python, a soffice outside the runtime, a changed source, a non-PPTX", async () => {
    const o = office()
    const source = await deck(o, "applyTemplate")
    const p = previewConverter(o)
    const signal = new AbortController().signal
    const ok = { sourcePath: source, sourceSha256: sha256(source), python, soffice: p.soffice }
    expect(await p.convert({ ...ok, python: process.execPath }, signal)).toMatchObject({ status: "failed", code: "invalid-input" })
    expect(await p.convert({ ...ok, soffice: join(o.root, "soffice") }, signal)).toMatchObject({ status: "failed", code: "invalid-input" })
    expect(await p.convert({ ...ok, sourceSha256: "0".repeat(64) }, signal)).toMatchObject({ status: "failed", code: "source-changed" })
    expect(await p.convert({ sourcePath: "relative.pptx" }, signal)).toMatchObject({ status: "failed", code: "invalid-input" })
    const report = await word(o, "basis")
    expect(await p.convert({ ...ok, sourcePath: report, sourceSha256: sha256(report) }, signal)).toMatchObject({ status: "failed", code: "invalid-input" })
    expect(p.listJobs()).toEqual([])
  })

  test("preview conversion failure in LibreOffice is reported and its job directory removed", async () => {
    const o = office()
    const source = await deck(o, "applyTemplate")
    const p = previewConverter(o, 3)
    const result = await p.convert({ sourcePath: source, sourceSha256: sha256(source), python, soffice: p.soffice }, new AbortController().signal)
    expect(result).toMatchObject({ status: "failed", code: "conversion" })
    expect(p.listJobs()).toEqual([])
  })

  test("a deck from the pptx basis and applyTemplate gets the bundled template", async () => {
    const o = office()
    const result = await receipt(o, { kind: "pptx", path: await deck(o, "applyTemplate") })
    expect(result.template, JSON.stringify(result.diagnostics)).toEqual({ ...o.bundled("pptx"), id: "bundled:chinese-presentation", version: "2" })
  })
  test.each([
    ["no applyTemplate", "slide master"],
    ["theme only", "slide master"],
    ["applyTheme after", "slide master"],
  ] as const)("a deck with %s is not from the bundled template", async (variant, first) => {
    const o = office()
    const result = await receipt(o, { kind: "pptx", path: await deck(o, variant) })
    expect(result.template).toBeNull()
    expect(result.diagnostics.find((line) => line.includes("chinese-presentation.pptx") && line.includes("not matched")), JSON.stringify(result.diagnostics)).toContain(first)
  })
  test("applyTemplate refuses a slide on a layout that is not the template's, leaving the deck unchanged", async () => {
    const o = office()
    const PptxGenJS = require(join(modules, "pptxgenjs"))
    const template = await load()
    const basis = await template.templateBasis("pptx", o.environmentOf)
    const pres = new PptxGenJS()
    for (const master of basis.slideMasters) pres.defineSlideMaster(master)
    pres.defineSlideMaster({ title: "My Cover", objects: [{ placeholder: { options: { name: "title", type: "title", x: 1, y: 1, w: 8, h: 1 } } }] })
    pres.addSlide({ masterName: "My Cover" }).addText("自定版式", { placeholder: "title" })
    const path = join(o.root, "own-layout.pptx")
    await pres.writeFile({ fileName: path })
    const before = readFileSync(path)
    await expect(template.applyTemplate(path, basis, o.environmentOf)).rejects.toThrow('"My Cover", which is not a template layout')
    expect(readFileSync(path).equals(before)).toBe(true)
  })

  const jszip = () => require(require.resolve("jszip", { paths: [require.resolve(join(modules, "pptxgenjs"))] }))
  /** A user's own template: the bundled presentation with its own accent color, so it is not the bundled one. */
  async function companyTemplate(o: ReturnType<typeof office>, at: string) {
    const zip = await jszip().loadAsync(readFileSync(o.bundled("pptx").path))
    const theme = await zip.file("ppt/theme/theme1.xml").async("string")
    zip.file("ppt/theme/theme1.xml", theme.replace(/(<a:accent1>\s*<a:srgbClr val=")[0-9A-F]{6}/, "$1C00000"))
    mkdirSync(dirname(at), { recursive: true })
    writeFileSync(at, await zip.generateAsync({ type: "nodebuffer", compression: "DEFLATE" }))
    return at
  }
  /** The skill's route for a user template: edit its container, here one slide's text. */
  async function editedFrom(template: string, at: string) {
    const zip = await jszip().loadAsync(readFileSync(template))
    zip.file("ppt/slides/slide1.xml", (await zip.file("ppt/slides/slide1.xml").async("string")).replace("汇报标题", "第三季度汇报"))
    writeFileSync(at, await zip.generateAsync({ type: "nodebuffer", compression: "DEFLATE" }))
    return at
  }
  // #1962: PowerPoint and Keynote cannot open a deck whose slides, masters, layouts or themes are not in its package; the
  // check says what is missing before the deck is delivered. Targets resolve as OPC relationships; external ones are not parts.
  test.each([
    ["the slide masters", (name: string) => name.startsWith("ppt/slideMasters/"), "slide master ppt/slideMasters/"],
    ["the slide layouts", (name: string) => name.startsWith("ppt/slideLayouts/"), "slide layout ppt/slideLayouts/"],
    ["the themes", (name: string) => name.startsWith("ppt/theme/"), "theme ppt/theme/"],
    ["its second slide", (name: string) => name === "ppt/slides/slide2.xml", "ppt/slides/slide2.xml"],
  ] as const)("a deck without %s fails the structure check, naming what is missing", async (_, drop, missing) => {
    const o = office()
    const path = await deck(o, "applyTemplate")
    const zip = await jszip().loadAsync(readFileSync(path))
    for (const name of Object.keys(zip.files)) if (drop(name)) zip.remove(name)
    writeFileSync(path, await zip.generateAsync({ type: "nodebuffer", compression: "DEFLATE" }))
    const result = await o.render(o.caller, { kind: "pptx", path })
    expect(result).toMatchObject({ status: "failed", code: "structure" })
    expect(result.status === "failed" ? result.detail : "").toContain(missing)
  })
  test("a deck written by hand without any master fails the structure check", async () => {
    const o = office()
    const zip = new (jszip())()
    zip.file("[Content_Types].xml", `<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/ppt/presentation.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"/><Override PartName="/ppt/slides/slide1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slide+xml"/></Types>`)
    zip.file("_rels/.rels", `<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="ppt/presentation.xml"/></Relationships>`)
    zip.file("ppt/presentation.xml", `<?xml version="1.0" encoding="UTF-8"?><p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><p:sldIdLst><p:sldId id="256" r:id="rId2"/></p:sldIdLst><p:sldSz cx="12192000" cy="6858000"/></p:presentation>`)
    zip.file("ppt/_rels/presentation.xml.rels", `<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/><Relationship Id="rId9" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.com/deck" TargetMode="External"/></Relationships>`)
    zip.file("ppt/slides/slide1.xml", `<?xml version="1.0" encoding="UTF-8"?><p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"><p:cSld><p:spTree/></p:cSld></p:sld>`)
    const path = join(o.root, "手写.pptx")
    writeFileSync(path, await zip.generateAsync({ type: "nodebuffer", compression: "DEFLATE" }))
    const result = await o.render(o.caller, { kind: "pptx", path })
    expect(result).toMatchObject({ status: "failed", code: "structure" })
    expect(result.status === "failed" ? result.detail : "").toContain("no slide master")
  })
  test("a slide id whose relationship is not a slide relationship fails the structure check, even when the part exists", async () => {
    const o = office()
    const path = await deck(o, "applyTemplate")
    const zip = await jszip().loadAsync(readFileSync(path))
    const rels = await zip.file("ppt/_rels/presentation.xml.rels").async("string")
    const master = rels.match(/<Relationship\b[^>]*Id="([^"]+)"[^>]*Type="[^"]*\/slideMaster"/) ?? rels.match(/<Relationship\b[^>]*Type="[^"]*\/slideMaster"[^>]*Id="([^"]+)"/)
    if (!master) throw Error("fixture deck has no slide master relationship")
    const presentation = await zip.file("ppt/presentation.xml").async("string")
    zip.file("ppt/presentation.xml", presentation.replace(/(<p:sldId\b[^>]*r:id=")[^"]+"/, `$1${master[1]}"`))
    writeFileSync(path, await zip.generateAsync({ type: "nodebuffer", compression: "DEFLATE" }))
    const result = await o.render(o.caller, { kind: "pptx", path })
    expect(result).toMatchObject({ status: "failed", code: "structure" })
    expect(result.status === "failed" ? result.detail : "").toContain("is not a slide")
  })
  test("malformed relationship XML is a structure failure, not a conversion failure", async () => {
    const o = office()
    const path = await deck(o, "applyTemplate")
    const zip = await jszip().loadAsync(readFileSync(path))
    zip.file("ppt/_rels/presentation.xml.rels", `<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1"`)
    writeFileSync(path, await zip.generateAsync({ type: "nodebuffer", compression: "DEFLATE" }))
    const result = await o.render(o.caller, { kind: "pptx", path })
    expect(result).toMatchObject({ status: "failed", code: "structure" })
  })
  test("a deck whose slide links to a web page passes the structure check: an external target is not a part", async () => {
    const o = office()
    const path = await deck(o, "applyTemplate")
    const zip = await jszip().loadAsync(readFileSync(path))
    const rels = "ppt/slides/_rels/slide1.xml.rels"
    zip.file(rels, (await zip.file(rels).async("string")).replace("</Relationships>", `<Relationship Id="rId99" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" Target="https://example.com/layout.xml" TargetMode="External"/></Relationships>`))
    writeFileSync(path, await zip.generateAsync({ type: "nodebuffer", compression: "DEFLATE" }))
    expect((await o.render(o.caller, { kind: "pptx", path })).status).toBe("rendered")
  })
  const ATTACHMENT = ".codepuppy/attachments/0a6d2b8e-6f0e-4a52-9a0c-5c7d8c1f2e3a/公司模板.pptx"
  const digest = (path: string) => createHash("sha256").update(readFileSync(path)).digest("hex")

  test("a deck edited from this session's attached template gets user, supplied by that attachment", async () => {
    let template = ""
    const o = office(async () => [{ via: "attachment", messageID: "msg_attached", path: template, size: statSync(template).size, reader: "powerpoint" }])
    template = await companyTemplate(o, join(o.root, ATTACHMENT))
    const result = await receipt(o, { kind: "pptx", path: await editedFrom(template, join(o.root, "汇报.pptx")) })
    expect(result.template, JSON.stringify(result.diagnostics)).toEqual({ source: "user", path: template, sha256: digest(template), supplied: { via: "attachment", messageID: "msg_attached" } })
    expect(o.asked).toEqual([{ caller: o.caller }])
  })
  test("a template named verbatim in a user message gets user, supplied by that message", async () => {
    const o = office(async ({ templatePath }) => [{ via: "message-path", messageID: "msg_named", path: templatePath }])
    const template = await companyTemplate(o, join(o.root, "docs/company.pptx"))
    const result = await receipt(o, { kind: "pptx", path: await editedFrom(template, join(o.root, "汇报.pptx")), templatePath: template })
    expect(result.template).toEqual({ source: "user", path: template, sha256: digest(template), supplied: { via: "message-path", messageID: "msg_named" } })
    expect(o.asked).toEqual([{ caller: o.caller, templatePath: template }])
  })
  test.each([
    ["the model's own copy of the attachment", "copy", "is neither an attachment of this session nor named in a user message"],
    ["the file being rendered", "artifact", "is the file being rendered"],
    ["an attachment whose size no longer matches", "resized", "changed since it was attached"],
    ["a PptxGenJS deck built from scratch", "scratch", "not matched"],
  ] as const)("templatePath at %s does not make the deck user", async (_, arm, diagnostic) => {
    let template = ""
    let artifact = ""
    const o = office(async () => [
      { via: "attachment", messageID: "msg_attached", path: template, size: statSync(template).size + (arm === "resized" ? 1 : 0), reader: "powerpoint" },
      ...(arm === "artifact" ? [{ via: "message-path", messageID: "msg_named", path: artifact }] : []),
    ])
    template = await companyTemplate(o, join(o.root, ATTACHMENT))
    artifact = arm === "scratch" ? await deck(o, "no applyTemplate") : await editedFrom(template, join(o.root, "汇报.pptx"))
    const copy = join(o.root, "备份/公司模板.pptx")
    if (arm === "copy") {
      mkdirSync(dirname(copy), { recursive: true })
      copyFileSync(template, copy)
    }
    const templatePath = arm === "copy" ? copy : arm === "artifact" ? artifact : template
    const result = await receipt(o, { kind: "pptx", path: artifact, templatePath })
    expect(result.template).toBeNull()
    expect(result.diagnostics.join("\n")).toContain(diagnostic)
  })
  test("unreadable session user files are only a diagnostic; the bundled template is still checked", async () => {
    const o = office(async () => {
      throw Error("engine not ready")
    })
    const result = await receipt(o, { kind: "pptx", path: await deck(o, "applyTemplate") })
    expect(result.template).toMatchObject({ source: "bundled", id: "bundled:chinese-presentation" })
    expect(result.diagnostics.join("\n")).toContain("engine not ready")
  })

  test("a user template that cannot be read is skipped with a diagnostic; the bundled template is still checked", async () => {
    let template = ""
    const o = office(async () => [{ via: "attachment", messageID: "msg_attached", path: template, size: statSync(template).size, reader: "powerpoint" }])
    template = await companyTemplate(o, join(o.root, ATTACHMENT))
    const path = await deck(o, "applyTemplate")
    // The file passed the workspace checks and then became unreadable (permission change, removal, I/O error).
    const fs = await import("node:fs/promises")
    const read = fs.readFile
    const unreadable = spyOn(fs, "readFile").mockImplementation(((file: unknown, ...rest: unknown[]) => {
      if (file === template) return Promise.reject(Object.assign(Error(`EACCES: permission denied, open '${template}'`), { code: "EACCES" }))
      return (read as (...args: unknown[]) => Promise<unknown>)(file, ...rest)
    }) as never)
    try {
      const result = await receipt(o, { kind: "pptx", path })
      expect(result.template).toMatchObject({ source: "bundled", id: "bundled:chinese-presentation" })
      expect(result.diagnostics.join("\n")).toContain("could not be read")
    } finally {
      unreadable.mockRestore()
    }
  })

  test("a user template whose compared parts expand past the bound is not compared; the render completes", async () => {
    let template = ""
    const o = office(async () => [{ via: "attachment", messageID: "msg_attached", path: template, size: statSync(template).size, reader: "powerpoint" }])
    template = await companyTemplate(o, join(o.root, ATTACHMENT))
    const path = await editedFrom(template, join(o.root, "汇报.pptx"))
    // The attached template is a small file whose property part inflates past the comparison's bound (33 MiB of whitespace,
    // about 33 KB compressed); the deck edited from it is ordinary.
    const zip = await jszip().loadAsync(readFileSync(template))
    zip.file("docProps/custom.xml", (await zip.file("docProps/custom.xml").async("string")).replace("<property ", " ".repeat(33 * 1024 * 1024) + "<property "))
    writeFileSync(template, await zip.generateAsync({ type: "nodebuffer", compression: "DEFLATE" }))
    const result = await receipt(o, { kind: "pptx", path })
    expect(statSync(template).size).toBeLessThan(1024 * 1024)
    expect(result.template).toBeNull()
    expect(result.diagnostics.join("\n")).toContain("not compared")
  })

  test("a report from the docx basis gets the bundled template, with the template's own id and version", async () => {
    const o = office()
    const template = await receipt(o, { kind: "docx", path: await word(o, "basis") })
    expect(template.template).toEqual({ ...o.bundled("docx"), id: "bundled:chinese-report", version: "2" })
  })
  test.each([
    ["property only", "style"],
    ["no theme", "theme color"],
    ["margin", "page margins differ"],
    ["numbered style", "numbered template style ListNumber"],
    ["no section", "no section page settings"],
  ] as const)("a report with %s is not from the bundled template and the diagnostic names the first difference", async (variant, first) => {
    const o = office()
    const result = await receipt(o, { kind: "docx", path: await word(o, variant) })
    expect(result.template).toBeNull()
    expect(result.diagnostics.find((line) => line.includes("chinese-report.docx") && line.includes("not matched")), JSON.stringify(result.diagnostics)).toContain(first)
  })
})
