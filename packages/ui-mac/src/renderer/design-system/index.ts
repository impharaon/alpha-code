// 设计系统唯一公开入口(ADR-056 第一层 / ADR-057)。上层只从这里导入,不深入子路径。
// 样式不随本入口导入:外壳在根部导入一次 `design-system/components.css`(它再导入唯一令牌源 tokens.css)。

export * from "./contracts"
export * from "./cross-cutting"
export * from "./icons"
export { comboFromEvent, findConflict, isMacPlatform, shortcutKeys, shortcutMainKey, type KeyEventLike } from "./shortcut"
export { initialValues, parseFormSchema, submittedValues, validateForm, type FieldSpec, type FormValue, type FormValues, type ParsedSchema, type SubmittedValue } from "./schema-form"

// Tier 1 原子
export * from "./primitives/button"
export * from "./primitives/fields"
export * from "./primitives/toggles"
export * from "./primitives/select"
export * from "./primitives/tabs"
export * from "./primitives/range"
export * from "./primitives/overlay"
export * from "./primitives/menu"
export * from "./primitives/tooltip"
export * from "./primitives/feedback"
export * from "./primitives/kbd"

// Tier 2 空间骨架
export * from "./spatial/app-shell"
export * from "./spatial/sidebar"
export * from "./spatial/layout"
export * from "./spatial/surfaces"
export * from "./spatial/startup"

// Tier 3 无领域模式
export * from "./patterns/settings"
export * from "./patterns/form"
export * from "./patterns/catalog"
export * from "./patterns/notice"
export * from "./patterns/process"
export * from "./patterns/approval"

// Tier 4 数据、代码与富媒体
export * from "./rich/data-table"
export { compareCells, csvFileContent, downloadCsvFile, nextSort, sortRows, toCsv, type Cell, type Row, type SortDir, type SortState } from "./rich/table"
export * from "./rich/chart"
export { chartColor, compactNumber, niceScale } from "./rich/chart-geometry"
export * from "./rich/code"
export * from "./rich/prose"
export { parseUnifiedDiff, tokenize, type DiffLine, type Token, type TokenClass } from "./rich/code-tokens"
export * from "./rich/frames"
export { clampZoom, ZOOM_MAX, ZOOM_MIN, ZOOM_STEP } from "./rich/zoom"
export * from "./rich/media"
export { clampTime, findTimestamps, formatTime, parseTimestamp, type TimestampHit } from "./rich/media-time"
export * from "./rich/tool-call"
export * from "./rich/composer"
