// 活动条目的人话:进度、用时、单位、来源。数字一律 tabular-nums 呈现。
import type { ActivityItem } from "../../services/activity"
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
