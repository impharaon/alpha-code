// 认得出的品牌用品牌图标(设计系统里有的那几家);其余由调用方用这一类的线条图标。纯函数,时间线卡片也直接用它。
import type { BrandName } from "../design-system"

const BRANDS: ReadonlyArray<readonly [RegExp, BrandName]> = [
  [/github/i, "github"],
  [/excel|xlsx/i, "excel"],
  [/\bword\b|docx/i, "word"],
  [/powerpoint|pptx|\bppt\b/i, "ppt"],
  [/\bpdf\b/i, "pdf"],
  [/sqlite/i, "sqlite"],
  [/figma/i, "figma"],
  [/slack/i, "slack"],
  [/notion/i, "notion"],
  [/linear/i, "linear"],
  [/google drive|\bdrive\b/i, "drive"],
  [/gmail/i, "gmail"],
  [/chrome|浏览器/i, "chrome"],
  [/vs ?code/i, "vscode"],
  [/libreoffice/i, "libreoffice"],
]
export function brandOf(...names: readonly (string | undefined)[]): BrandName | undefined {
  for (const name of names) {
    if (!name) continue
    const hit = BRANDS.find(([pattern]) => pattern.test(name))
    if (hit) return hit[1]
  }
  return undefined
}
