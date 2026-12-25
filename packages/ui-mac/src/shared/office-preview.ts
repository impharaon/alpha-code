/**
 * REQ / alpha-code#1229 —— Office 版式预览的跨运行时契约。
 *
 * 与 `html-preview.ts` 同纪律:纯常量与纯函数,零 electron、零 node —— main(rail-preview-host)
 * 与 Office 宿主页(`packages/ext/office-page`,跑在隔离 WebContentsView 里)两边都要用;页面自己要的那几样在它的 `wire.ts`。
 *
 * 为什么 Office 需要**自己的一份 CSP**,而不是复用 HTML_PREVIEW_CSP:
 * HTML 产物那份的守卫核心是 `script-src 'none'` + 裸 `sandbox` —— 文档一行脚本都不许跑。
 * Office 这条路恰恰要跑**我们自己打包进去的那段渲染代码**,`sandbox` 会连它一起禁掉
 * (实测:带 `sandbox` 时控制台只有 `Blocked script execution … frame is sandboxed`)。
 * 所以这里换一种守法:**允许的脚本只有 `'self'` 这一个来源,而 `'self'` 下我们只服务
 * 一张固定文件表**(见 OFFICE_PREVIEW_ASSETS)——文档字节永远只作为**数据**被 fetch,
 * 永远不会成为可执行来源。文档本身仍然到不了 `script-src`。
 *
 * 隔离面的其余部分与 html/pdf 载体逐条相同(persist 分区、权限三面全拒、零 preload、
 * webRequest 只放行本协议、导航面全拒),一条没放宽 —— 见 rail-preview-host 文件头。
 */

import { HTML_PREVIEW_SCHEME } from "./html-preview"
import { officePreviewCsp } from "../../../ext/office-page/wire"

export {
  OFFICE_PREVIEW_ASSETS,
  OFFICE_PREVIEW_DOCUMENT_PATH,
  OFFICE_PREVIEW_HOST_PATH,
  OFFICE_PREVIEW_PREFIX,
  OFFICE_PREVIEW_SUBTYPES,
  isOfficePreviewSubtype,
  officeSubtypeFromSearch,
  type OfficePreviewSubtype,
} from "../../../ext/office-page/wire"

/** 打包产物目录名(out/ 下,与 main/renderer 平级;electron-builder 的 `out/**` 已覆盖)。 */
export const OFFICE_PREVIEW_OUT_DIR = "office-preview"

export const OFFICE_PREVIEW_CSP = officePreviewCsp(HTML_PREVIEW_SCHEME)

// ---- #1964 design §4.12:PPTX 双引擎 —— 原生先显示,LibreOffice 就绪时转 PDF 并按内容哈希缓存 ----

/** 预览的源:工作区文件,或按三元身份复核过的运行产物。 */
export type OfficePreviewTarget =
  | { kind: "workspace"; directory: string; relPath: string }
  | { kind: "artifact"; directory: string; runId: string; artifactId: string }

/**
 * main 的零成本计划:LibreOffice 未就绪(含「已下载未解压」)或超大演示文稿走原生;其余走 PDF,`cached` 取自缓存查询。
 * `invalid`:目标读不到或不是 PPTX —— 计划只对过了结构闸的 PPTX 调用,这一支只防坏输入。
 */
export type PptxPreviewPlan =
  | { engine: "native"; reason: "runtime-not-ready" | "huge-deck" | "invalid" }
  | { engine: "pdf"; cached: boolean; slides: number }

export type HighFidelityOpenResult =
  /** kind "pdf" 的暂存视图:已就绪、隐藏,等 renderer 认领(认领即在 main 一步换下原来的原生预览)。 */
  | { ok: true; previewId: string }
  | { ok: false; code: "conversion-failed" | "source-changed" | "runtime-not-ready" | "invalid"; detail?: string }

/** owner 2026-12-06 原话所给的界线:「huge decks (e.g. 200+ pages)」。 */
export const HUGE_DECK_SLIDES = 200

export function isOfficePreviewTarget(value: unknown): value is OfficePreviewTarget {
  if (!value || typeof value !== "object") return false
  const target = value as Record<string, unknown>
  const text = (field: unknown) => typeof field === "string" && field.length > 0
  if (target.kind === "workspace") return text(target.directory) && text(target.relPath)
  return target.kind === "artifact" && text(target.directory) && text(target.runId) && text(target.artifactId)
}
