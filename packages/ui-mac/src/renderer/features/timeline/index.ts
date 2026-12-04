// features/timeline 唯一公开入口:回答正文的富块渲染(ADR-058 决定 4)。外壳与其他 feature 只从这里导入。
export { RichMarkdown, decorateProse, keepReadingPosition, linkTimestamps, type RichMarkdownProps } from "./rich-markdown"
export {
  createRichBlockRegistry,
  islandSource,
  type RichBlockOwner,
  type RichBlockRegistry,
  type RichBlockRegistryOptions,
  type RichBlockSnapshotSource,
} from "./rich-block-registry"
export { createHeightCache, richBlockHeights, type HeightCache } from "./height-cache"
export { currentMermaidTheme, mermaidErrorText, renderMermaid, sanitizeMermaidSvg, type MermaidRenderer, type MermaidResult, type MermaidTheme } from "./mermaid"
export { findMath, renderMath, renderProseWithMath, type MathSpan } from "./math"
