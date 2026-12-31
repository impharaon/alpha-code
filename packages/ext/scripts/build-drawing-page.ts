#!/usr/bin/env bun
/**
 * 备好原生客户端画公式与流程图要用的两个库:KaTeX 与 Mermaid,与旧端同名同版。
 *
 *   bun scripts/build-drawing-page.ts --out <空目录或上一次的产物目录>
 *
 * 画图的那一页(`codepuppy-platform/src/web_surface/drawing_page/`)随程序走,这里只产它要的库文件。那一页没有网络,
 * 也只认下面这几个文件名,所以 KaTeX 的字体直接写进样式表,不再是单独的文件。
 * 库自己打进去的别人的代码也一并列名,在 `components.json` 里:随包的物料清单和许可证全文都照它来。
 */
import * as fs from "node:fs/promises"
import * as path from "node:path"
import { parseArgs } from "node:util"
import { COMPONENTS_FILE, asPackedIn, closureOf, packedBySources, writeComponents, type PackedPackage } from "./packed"

const PACKAGE_ROOT = path.resolve(import.meta.dir, "..")

/** mermaid.js 自己写着版本的库。 */
export const MERMAID_SAYS = { dompurify: /DOMPurify (?<version>\d+\.\d+\.\d+) \| \(c\) Cure53/ }
/** 只有发布者自己打包时才装、依赖里没有写的库。 */
const MERMAID_ALSO_HAS: Readonly<Record<string, string>> = {
  "@chevrotain/gast": "Apache-2.0",
  "@chevrotain/regexp-to-ast": "Apache-2.0",
  "@chevrotain/utils": "Apache-2.0",
  chevrotain: "Apache-2.0",
  "chevrotain-allstar": "MIT",
  "js-yaml": "MIT",
  langium: "MIT",
  "vscode-jsonrpc": "MIT",
  "vscode-languageserver-protocol": "MIT",
  "vscode-languageserver-textdocument": "MIT",
  "vscode-languageserver-types": "MIT",
}
const library = (name: string, file: string) => path.join(PACKAGE_ROOT, "node_modules", name, "dist", file)

/**
 * mermaid.js 里有哪些库、各是哪一版。装着的可能更新,所以照发布者放在它旁边的源码对照表来。有三样是先打好再放进去的:它的解析器接着看解析器那几份的
 * 对照表;roughjs 没有对照表,它要的几个都算在里面;`webpack://LIB/` 下的 vscode-uri 和 path-browserify 哪里都没有写版本,由
 * `scripts/native-package/notices.ts` 列名。
 */
export async function packedInMermaid(): Promise<PackedPackage[]> {
  const asked = closureOf(["mermaid"], PACKAGE_ROOT)
  const mermaid = await fs.realpath(path.join(PACKAGE_ROOT, "node_modules/mermaid"))
  const parser = path.dirname(Bun.resolveSync("@mermaid-js/parser", mermaid))
  const sourcesOf = async (file: string): Promise<string[]> => {
    const { sources } = (await Bun.file(`${file}.map`).json()) as { sources: string[] }
    return (await Promise.all(sources.map((source) => {
      const packed = source.match(/\/parser\/dist\/(.+)$/)?.[1]
      return packed ? sourcesOf(path.join(parser, packed)) : [source]
    }))).flat()
  }
  const sources = (await sourcesOf(library("mermaid", "mermaid.min.js"))).filter((source) => !source.startsWith("webpack://LIB/"))
  return [...asked.filter(({ name }) => name === "mermaid" || name === "@mermaid-js/parser"), ...closureOf(["roughjs"], mermaid), ...packedBySources(sources, asked, MERMAID_ALSO_HAS)]
}

/** 产物里的文件,一个不多一个不少。 */
const DRAWING_PAGE_FILES = [COMPONENTS_FILE, "katex.css", "katex.js", "mermaid.js"] as const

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

export async function buildDrawingPage(outDir: string): Promise<string> {
  await fs.mkdir(outDir, { recursive: true })
  await Promise.all(DRAWING_PAGE_FILES.map((name) => fs.rm(path.join(outDir, name), { force: true })))

  const css = await withFonts(await Bun.file(library("katex", "katex.min.css")).text(), (font) => Bun.file(library("katex", font)).bytes())
  await Promise.all([
    Bun.write(path.join(outDir, "katex.css"), css),
    fs.copyFile(library("katex", "katex.min.js"), path.join(outDir, "katex.js")),
    fs.copyFile(library("mermaid", "mermaid.min.js"), path.join(outDir, "mermaid.js")),
  ])
  writeComponents(outDir, [...closureOf(["katex"], PACKAGE_ROOT), ...asPackedIn(path.join(outDir, "mermaid.js"), await packedInMermaid(), MERMAID_SAYS)])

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
