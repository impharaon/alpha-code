// ⌘K 的未恢复问题来源。单独成文件:只依赖类型,可以脱离界面单测(palette-sources 带设计系统)。
import type { PaletteItem } from "../features/command-palette/search"
import type { Problem } from "../codepuppy-ui/problems"

/** 未恢复问题(spec 能力保留表「Problems 问题入口:搜索可定位」):有处理入口的直接做,没有的回到对话顶栏的问题入口。 */
export function problemItems(problems: readonly Problem[], take: (key: string) => void, reveal: () => void): PaletteItem[] {
  return problems.map((problem) => ({
    id: `problem:${problem.key}`,
    group: "快捷操作" as const,
    label: problem.title,
    sub: problem.detail ?? "未恢复问题",
    end: problem.action?.label,
    keywords: ["问题", "未恢复"],
    icon: "circle-alert" as const,
    run: () => (problem.action ? take(problem.key) : reveal()),
  }))
}
