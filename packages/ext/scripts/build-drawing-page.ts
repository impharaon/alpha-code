#!/usr/bin/env bun
/**
 * 备好原生客户端画公式与流程图要用的两个库:KaTeX 与 Mermaid,与旧端同名同版。
 *
 *   bun scripts/build-drawing-page.ts --out <空目录或上一次的产物目录>
 *
 * 画图的那一页(`codepuppy-platform/src/web_surface/drawing_page/`)随程序走,这里只产它要的库文件。那一页没有网络,
 * 也只认下面这几个文件名,所以 KaTeX 的字体直接写进样式表,不再是单独的文件。
 * 库自己打进去的别人的代码也一并列名、附上许可证全文:`licenses.txt` 给人看,`components.json` 给物料清单用。
 */
import * as fs from "node:fs/promises"
import * as path from "node:path"
import { parseArgs } from "node:util"

const PACKAGE_ROOT = path.resolve(import.meta.dir, "..")
const LIBRARIES = ["katex", "mermaid"] as const

/** 产物里的文件,一个不多一个不少。 */
const DRAWING_PAGE_FILES = ["components.json", "katex.css", "katex.js", "licenses.txt", "mermaid.js"] as const

interface DrawingComponent {
  name: string
  version: string
  license: string
}

/** 样式表里的每个字体换成它自己的内容;只留 woff2,系统的网页视图都认它。 */
async function withFonts(css: string, read: (file: string) => Promise<Uint8Array>): Promise<string> {
  const source = /src:url\((fonts\/[\w-]+\.woff2)\) format\("woff2"\)[^;}]*/g
  const files = [...css.matchAll(source)].map((match) => match[1]!)
  const faces = css.match(/@font-face/g)?.length ?? 0
  if (files.length === 0 || files.length !== faces) throw new Error(`drawing-page: 样式表里 ${faces} 个字体只认出 ${files.length} 个(依赖升级了?)`)
  const fonts = new Map(await Promise.all(files.map(async (file) => [file, Buffer.from(await read(file)).toString("base64")] as const)))
  const inlined = css.replace(source, (_, file: string) => `src:url(data:font/woff2;base64,${fonts.get(file)}) format("woff2")`)
  if (inlined.includes("url(fonts/")) throw new Error("drawing-page: 样式表里还有没写进去的字体")
  return inlined
}

interface Installed extends DrawingComponent {
  /** 许可证全文;包里没带就没有。 */
  text?: string
}

/** `names` 与它们依赖的每一个包,按各自装在哪里找到,不看版本范围。 */
async function closure(names: readonly string[], from: string): Promise<Installed[]> {
  const found = new Map<string, Installed>()
  const visit = async (name: string, from: string): Promise<void> => {
    const manifestFile = await installed(name, from)
    // 只有类型、没有代码的包不进产物。
    if (manifestFile === undefined || name.startsWith("@types/")) return
    const folder = path.dirname(manifestFile)
    if (found.has(folder)) return
    const manifest = (await Bun.file(manifestFile).json()) as { version: string; license?: unknown; dependencies?: Record<string, string> }
    const text = await licenceIn(folder)
    // khroma 的清单里没写,全文是 MIT 的原文。
    const license = manifest.license ?? (text?.includes("Permission is hereby granted, free of charge") ? "MIT" : undefined)
    if (typeof license !== "string") throw new Error(`drawing-page: ${name} 没写许可证`)
    found.set(folder, { name, version: manifest.version, license, text })
    for (const dependency of Object.keys(manifest.dependencies ?? {}).sort()) await visit(dependency, folder)
  }
  for (const name of names) await visit(name, from)
  return [...found.values()].sort((a, b) => (`${a.name}@${a.version}` < `${b.name}@${b.version}` ? -1 : 1))
}

/** `name` 的清单文件,从 `from` 往上一层层找,与运行时找法相同。 */
async function installed(name: string, from: string): Promise<string | undefined> {
  for (let at = await fs.realpath(from); ; at = path.dirname(at)) {
    const manifest = path.join(at, "node_modules", name, "package.json")
    if (await Bun.file(manifest).exists()) return await fs.realpath(manifest)
    if (at === path.dirname(at)) return undefined
  }
}

async function licenceIn(folder: string): Promise<string | undefined> {
  const file = (await fs.readdir(folder)).filter((name) => /^(licen[cs]e|copying)/i.test(name)).sort()[0]
  return file && (await Bun.file(path.join(folder, file)).text()).trim()
}

const licenceOf = ({ name, version, license, text }: Installed) =>
  `${name} ${version} (${license})\n${"-".repeat(80)}\n${text ?? "The package carries no text of its licence."}\n`

export async function buildDrawingPage(outDir: string): Promise<string> {
  await fs.mkdir(outDir, { recursive: true })
  await Promise.all(DRAWING_PAGE_FILES.map((name) => fs.rm(path.join(outDir, name), { force: true })))

  const library = (name: string, file: string) => path.join(PACKAGE_ROOT, "node_modules", name, "dist", file)
  const css = await withFonts(await Bun.file(library("katex", "katex.min.css")).text(), (font) => Bun.file(library("katex", font)).bytes())
  const components = await closure(LIBRARIES, PACKAGE_ROOT)
  await Promise.all([
    Bun.write(path.join(outDir, "katex.css"), css),
    fs.copyFile(library("katex", "katex.min.js"), path.join(outDir, "katex.js")),
    fs.copyFile(library("mermaid", "mermaid.min.js"), path.join(outDir, "mermaid.js")),
    Bun.write(path.join(outDir, "components.json"), `${JSON.stringify(components.map(({ name, version, license }) => ({ name, version, license })), null, 2)}\n`),
    Bun.write(path.join(outDir, "licenses.txt"), components.map(licenceOf).join("\n\n")),
  ])

  const produced = (await fs.readdir(outDir)).sort()
  if (JSON.stringify(produced) !== JSON.stringify(DRAWING_PAGE_FILES)) throw new Error(`drawing-page: 目录里不只是产物:${produced}`)
  const sizes = await Promise.all(produced.map(async (name) => `${name} ${((await fs.stat(path.join(outDir, name))).size / 1024).toFixed(0)}KB`))
  console.log(`✓ drawing-page → ${outDir}`, sizes.join(" · "))
  return outDir
}

if (import.meta.main) {
  const { values } = parseArgs({ options: { out: { type: "string" } } })
  if (!values.out) throw new Error("--out names the folder to build into")
  await buildDrawingPage(path.resolve(values.out))
}
