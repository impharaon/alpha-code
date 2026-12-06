#!/usr/bin/env bun
/**
 * alpha-code#1229 —— 打包 Office 版式预览宿主页。
 *
 * 为什么单独一步、不进 electron-vite 的 renderer 配置:那份配置服务的是**主渲染世界**
 * (带 preload 桥、带上游 app、带 i18n)。Office 宿主页恰恰要跑在一个什么都没有的隔离房间里,
 * 把它挂进同一份配置,迟早会有人顺手 import 一个主世界的模块进来 —— 房间就不空了。
 * 分开打包让「这个包里能有什么」由这份文件单独说了算。
 *
 * 产物(out/office-preview/,electron-builder 的 `out/**` 已覆盖):
 *   host.html · app.js · pptx.worker.js · sheet.worker.js
 * 这四个名字与 shared/office-preview.ts 的 OFFICE_PREVIEW_ASSETS 一一对应 —— main 侧只服务
 * 这张表,多一个文件不会被服务,少一个文件会在装载时 404。故本脚本产完自检一遍。
 *
 * #1964 / #1977(design §4.12):
 *   · 图表能力 `@file-viewer/capability-pptx-charts` 与 `@file-viewer/pptx` 必须同版(前者精确依赖后者),
 *     不等即构建失败 —— 两者只能一起升级。
 *   · billboard.js 只画 SVG,线条的 `fill:none` 等基础样式在它自己的样式表里;不带它,折线图会被
 *     填成黑色多边形(实测)。样式表取自**能力包自己解析到的那份** billboard.js(与打进 app.js 的脚本
 *     同一份安装,版本必然一致),构建时写进 host.html 副本的 `<style>`(CSP 已允许内联样式)。
 *   · `pptx.worker.js` 的副本做一次 L1 构建期改写(ADR-029 L1):项目符号函数默认分支先把属性值里的
 *     XML 字符引用解码,再取码点。只改 out/ 里的副本,磁盘上的依赖一字节不动;锚点必须恰好命中一次。
 */
import { $ } from "bun"
import * as fs from "node:fs/promises"
import * as path from "node:path"
import { OFFICE_PREVIEW_ASSETS, OFFICE_PREVIEW_OUT_DIR } from "../src/shared/office-preview"

const PACKAGE_ROOT = path.resolve(import.meta.dir, "..")

/**
 * 项目符号函数的默认分支:`return"&#"+<参数>.charCodeAt(0)+";"`。属性值里的 `&#x2022;` 没被解码,
 * 于是取到的是 `&` 的码点(#1977)。3.0.0 与 3.3.7 的 worker 在这里逐字相同。
 */
const BULLET_DEFAULT_BRANCH = /return"&#"\+([A-Za-z_$][\w$]*)\.charCodeAt\(0\)\+";"/g

/**
 * 注入的解码器:XML 数字字符引用(十六进制 / 十进制)与五个预定义实体。
 * 非法码点(0、代理区、超出 Unicode)原样保留 —— 与 XML 解析器对坏引用的处置一致,不编造字符。
 */
const DECODE_XML_REFERENCES =
  '(function(s){return String(s).replace(/&(?:#[xX]([0-9a-fA-F]+)|#([0-9]+)|(amp|lt|gt|quot|apos));/g,function(m,h,d,n){' +
  'if(n)return{amp:"&",lt:"<",gt:">",quot:\'"\',apos:"\'"}[n];' +
  "var c=h?parseInt(h,16):parseInt(d,10);" +
  "return c>0&&c<=1114111&&!(c>=55296&&c<=57343)?String.fromCodePoint(c):m})})"

/** L1 改写:只改项目符号默认分支,恰好一处;零处或多处都说明依赖变了,构建失败。 */
export function patchPptxWorker(source: string): string {
  const matches = [...source.matchAll(BULLET_DEFAULT_BRANCH)]
  if (matches.length !== 1)
    throw new Error(`office-preview: pptx.worker.js 项目符号锚点命中 ${matches.length} 处(必须恰好 1 处;依赖升级了?)`)
  const [match] = matches
  const id = match![1]
  const replacement = `return"&#"+${DECODE_XML_REFERENCES}(${id}).codePointAt(0)+";"`
  return source.slice(0, match!.index) + replacement + source.slice(match!.index! + match![0].length)
}

/** 图表能力精确绑定 pptx 渲染库的版本;两者不等就不打包(一边升级、另一边没跟上)。 */
export function assertPptxChartsPinned(pptxVersion: string, chartsVersion: string): void {
  if (pptxVersion !== chartsVersion)
    throw new Error(
      `office-preview: @file-viewer/capability-pptx-charts@${chartsVersion} 与 @file-viewer/pptx@${pptxVersion} 版本不等(两者必须一起升级)`,
    )
}

/** 把图表样式表写进宿主页副本:锚点 `</head>` 必须恰好一处。 */
export function withChartStyles(hostHtml: string, css: string): string {
  const parts = hostHtml.split("</head>")
  if (parts.length !== 2) throw new Error(`office-preview: host.html 的 </head> 出现 ${parts.length - 1} 次(必须恰好 1 次)`)
  if (css.includes("</style")) throw new Error("office-preview: 图表样式表里不该出现 </style")
  return `${parts[0]}<style data-codepuppy-chart-styles>${css}</style>\n  </head>${parts[1]}`
}

/** 能力包解析到的 billboard.js 样式表(与它在 app.js 里的脚本同一份安装)。 */
async function chartStyles(root: string): Promise<string> {
  const capability = await fs.realpath(path.join(root, "node_modules/@file-viewer/capability-pptx-charts"))
  return await Bun.file(Bun.resolveSync("billboard.js/dist/billboard.min.css", capability)).text()
}

async function versionOf(root: string, name: string): Promise<string> {
  const manifest = (await Bun.file(path.join(root, "node_modules", name, "package.json")).json()) as { version?: unknown }
  if (typeof manifest.version !== "string") throw new Error(`office-preview: 读不到 ${name} 的版本`)
  return manifest.version
}

export async function buildOfficePreview(
  root = PACKAGE_ROOT,
  outDir = path.join(root, "out", OFFICE_PREVIEW_OUT_DIR),
): Promise<string> {
  assertPptxChartsPinned(
    await versionOf(root, "@file-viewer/pptx"),
    await versionOf(root, "@file-viewer/capability-pptx-charts"),
  )

  await fs.rm(outDir, { recursive: true, force: true })
  await fs.mkdir(outDir, { recursive: true })

  await $`bun build ${path.join(root, "src/office-preview/index.ts")} --outfile ${path.join(outDir, "app.js")} --target=browser --format=esm --minify`.quiet()
  await Bun.write(
    path.join(outDir, "host.html"),
    withChartStyles(await Bun.file(path.join(root, "src/office-preview/host.html")).text(), await chartStyles(root)),
  )

  // 两个渲染库的 worker 是**独立文件**(它们按 URL 起 worker,不是打包进主 chunk),
  // 搬过来;宿主页用 workerUrl 指到这里。pptx 的那份在副本上做 L1 改写。
  const workers: Array<[string, string, ((source: string) => string) | undefined]> = [
    ["node_modules/@file-viewer/pptx/dist/worker/pptx.worker.js", "pptx.worker.js", patchPptxWorker],
    ["node_modules/@file-viewer/renderer-spreadsheet/dist/spreadsheet/worker/sheetjs/sheet.worker.js", "sheet.worker.js", undefined],
  ]
  for (const [from, to, patch] of workers) {
    const src = path.join(root, from)
    if (!(await Bun.file(src).exists())) throw new Error(`office-preview: worker 源文件不在:${from}(依赖结构变了?)`)
    if (patch) await Bun.write(path.join(outDir, to), patch(await Bun.file(src).text()))
    else await fs.copyFile(src, path.join(outDir, to))
  }

  // 自检:产物与资产表必须**逐条相同**。少了 = 装载 404;多了 = 有个文件永远不会被服务,
  // 那是「打了但没接上」,同样是缺陷。
  const produced = (await fs.readdir(outDir)).sort()
  const declared = Object.keys(OFFICE_PREVIEW_ASSETS).sort()
  if (JSON.stringify(produced) !== JSON.stringify(declared))
    throw new Error(`office-preview: 产物与 OFFICE_PREVIEW_ASSETS 不符\n  产物: ${produced}\n  表:   ${declared}`)

  const bytes = await Promise.all(produced.map(async (n) => [n, (await Bun.file(path.join(outDir, n)).arrayBuffer()).byteLength] as const))
  console.log(`✓ office-preview → ${path.relative(root, outDir)}/`, bytes.map(([n, b]) => `${n} ${(b / 1024).toFixed(0)}KB`).join(" · "))
  return outDir
}

if (import.meta.main) await buildOfficePreview()
