// DataTable 的纯逻辑:排序循环、单元格比较与 CSV 导出。

export type Cell = string | number | boolean | null | undefined
export type Row = Record<string, Cell>
export type SortDir = "asc" | "desc"
export type SortState = { key: string; dir: SortDir }

/** 点同一列:升序 → 降序 → 取消;点别的列从升序开始。 */
export function nextSort(current: SortState | undefined, key: string): SortState | undefined {
  if (!current || current.key !== key) return { key, dir: "asc" }
  return current.dir === "asc" ? { key, dir: "desc" } : undefined
}

const collator = new Intl.Collator("zh-Hans-CN", { numeric: true, sensitivity: "base" })

/** 空值永远排在最后(不论升降序);数字按数值,其余按中文自然序。 */
export function compareCells(a: Cell, b: Cell): number {
  const aEmpty = a === null || a === undefined || a === ""
  const bEmpty = b === null || b === undefined || b === ""
  if (aEmpty || bEmpty) return aEmpty === bEmpty ? 0 : aEmpty ? 1 : -1
  if (typeof a === "number" && typeof b === "number") return a - b
  if (typeof a === "boolean" && typeof b === "boolean") return Number(a) - Number(b)
  return collator.compare(String(a), String(b))
}

/** 稳定排序;不改原数组。 */
export function sortRows<R extends Row>(rows: ReadonlyArray<R>, sort: SortState | undefined): R[] {
  if (!sort) return [...rows]
  const sign = sort.dir === "asc" ? 1 : -1
  return rows
    .map((row, index) => ({ row, index }))
    .sort((x, y) => {
      const a = x.row[sort.key]
      const b = y.row[sort.key]
      const aEmpty = a === null || a === undefined || a === ""
      const bEmpty = b === null || b === undefined || b === ""
      if (aEmpty !== bEmpty) return aEmpty ? 1 : -1
      return sign * compareCells(a, b) || x.index - y.index
    })
    .map((entry) => entry.row)
}

/**
 * RFC 4180 CSV:含逗号、引号、换行的字段加引号,引号翻倍。以 = + - @ 开头的文字前加单引号,
 * 防止表格软件把单元格当公式执行。数字原样输出。
 */
export function toCsv<R extends Row>(columns: ReadonlyArray<{ key: string; label: string; csv?: (row: R) => Cell }>, rows: ReadonlyArray<R>): string {
  const field = (value: Cell): string => {
    if (value === null || value === undefined) return ""
    if (typeof value === "number") return Number.isFinite(value) ? String(value) : ""
    let text = String(value)
    if (/^[=+\-@\t\r]/.test(text)) text = `'${text}`
    return /[",\r\n]/.test(text) ? `"${text.replace(/"/g, '""')}"` : text
  }
  const lines = [columns.map((column) => field(column.label)).join(",")]
  for (const row of rows) lines.push(columns.map((column) => field(column.csv ? column.csv(row) : row[column.key])).join(","))
  return lines.join("\r\n")
}

/** 带 BOM 的 CSV 文件内容,表格软件按 UTF-8 打开中文不乱码。 */
export function csvFileContent<R extends Row>(columns: ReadonlyArray<{ key: string; label: string; csv?: (row: R) => Cell }>, rows: ReadonlyArray<R>): string {
  return `﻿${toCsv(columns, rows)}`
}

/** 「导出 CSV」的默认去处:在本机存成文件(浏览器下载)。调用方没给自己的导出时用它。 */
export function downloadCsvFile(content: string, fileName: string): void {
  const url = URL.createObjectURL(new Blob([content], { type: "text/csv;charset=utf-8" }))
  const anchor = document.createElement("a")
  anchor.href = url
  anchor.download = fileName
  anchor.click()
  URL.revokeObjectURL(url)
}
