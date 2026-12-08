// 活动条目的人话:进度、用时、单位、来源。数字一律 tabular-nums 呈现。
import type { ActivityItem } from "../../services/activity"
import type { BrandName } from "../../design-system"
import { projectLabel } from "../../sidebar/route"

const MB = 1024 * 1024

export function formatBytes(bytes: number) {
  if (bytes >= 1024 * MB) return `${(bytes / (1024 * MB)).toFixed(1)} GB`
  if (bytes >= MB) return `${Math.round(bytes / MB)} MB`
  if (bytes >= 1024) return `${Math.round(bytes / 1024)} KB`
  return `${bytes} B`
}

export function progressText(item: ActivityItem) {
  const progress = item.progress
  if (!progress) return undefined
  const fmt = progress.unit === "bytes" ? formatBytes : (value: number) => value.toLocaleString("zh-CN")
  return progress.total ? `${fmt(progress.done)} / ${fmt(progress.total)}` : fmt(progress.done)
}

export function progressRatio(item: ActivityItem) {
  const progress = item.progress
  return progress?.total ? Math.min(progress.done / progress.total, 1) : undefined
}

/** 来源项目名:同名任务据它区分(§4.17,`#1908` 补-活动来源);没有来源目录 ⇒ undefined。 */
export function originText(item: ActivityItem) {
  return item.origin?.directory ? projectLabel(item.origin.directory) : undefined
}

export function elapsedText(from: number, to: number) {
  const seconds = Math.max(0, Math.round((to - from) / 1000))
  if (seconds < 60) return `${seconds} 秒`
  const minutes = Math.floor(seconds / 60)
  return minutes < 60 ? `${minutes} 分 ${seconds % 60} 秒` : `${Math.floor(minutes / 60)} 小时 ${minutes % 60} 分`
}

export const KIND_LABEL: Record<ActivityItem["kind"], string> = {
  "cloud-run": "云端任务",
  "artifact-download": "下载产物",
  "runtime-download": "下载组件",
  "mcp-task": "连接器任务",
}

/**
 * 还要多久:按到目前为止的速度推算剩下的部分(「约 3 分钟」「不到 1 分钟」)。没有总量、还没进展、或刚开始不到 5 秒
 * (速度还不稳)时不估,返回 undefined。
 */
export function remainingText(item: ActivityItem, now: number) {
  const progress = item.progress
  const elapsed = now - item.startedAt
  if (!progress?.total || progress.done <= 0 || progress.done >= progress.total || elapsed < 5000) return undefined
  const left = ((progress.total - progress.done) * elapsed) / progress.done
  if (left < 60_000) return "不到 1 分钟"
  const minutes = Math.round(left / 60_000)
  return minutes < 60 ? `约 ${minutes} 分钟` : `约 ${Math.floor(minutes / 60)} 小时 ${minutes % 60} 分`
}

/** 下载的文件按类型用设计系统现成的品牌标记(同「本轮产出」文件卡);认不出的类型仍用通用的下载图标。 */
const FILE_BRAND: Record<string, BrandName> = { doc: "word", docx: "word", xls: "excel", xlsx: "excel", ppt: "ppt", pptx: "ppt", pdf: "pdf" }

/**
 * 连接器 / 本机组件的名字里认得出的品牌(按词认:「Google Drive」「server-github」认得出,「wordpress」不是 Word)。
 * 只用设计系统里已有的品牌标记。
 */
const SOURCE_BRAND: Record<string, BrandName> = {
  github: "github",
  slack: "slack",
  notion: "notion",
  linear: "linear",
  figma: "figma",
  gmail: "gmail",
  drive: "drive",
  googledrive: "drive",
  sqlite: "sqlite",
  chrome: "chrome",
  vscode: "vscode",
  libreoffice: "libreoffice",
  excel: "excel",
  word: "word",
  powerpoint: "ppt",
  pdf: "pdf",
}

/** 这一行用哪个品牌标记;没有对得上的就是 undefined(用种类图标)。 */
export function brandOf(item: ActivityItem): BrandName | undefined {
  if (item.kind === "artifact-download") {
    const extension = /\.([a-z0-9]+)$/i.exec(item.title)?.[1]?.toLowerCase()
    return extension ? FILE_BRAND[extension] : undefined
  }
  const words = item.source?.toLowerCase().split(/[^a-z0-9]+/) ?? []
  return words.map((word) => SOURCE_BRAND[word]).find(Boolean)
}

/** 行首的种类图标(#topbar-activity):云端任务一朵云,下载是下载,本机组件是包,连接器任务是插头。 */
export const KIND_ICON = {
  "cloud-run": "cloud",
  "artifact-download": "download",
  "runtime-download": "package",
  "mcp-task": "plug",
} as const satisfies Record<ActivityItem["kind"], string>
