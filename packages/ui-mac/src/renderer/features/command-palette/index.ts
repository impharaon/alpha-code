// features/command-palette 的唯一公开入口(ADR-056 决定 3)。
export { CommandPalette, REMOTE_DEBOUNCE_MS } from "./command-palette"
export { GROUP_ORDER, GROUP_LIMIT, EMPTY_QUERY_LIMIT, highlight, matchScore, moveActive, rankItems, type PaletteGroup, type PaletteItem, type PaletteSource, type RankedGroup } from "./search"
