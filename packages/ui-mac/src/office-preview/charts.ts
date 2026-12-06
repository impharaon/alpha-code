/**
 * #1964(design §4.12「结局如实」)—— PPTX 图表占位的落定判定。
 *
 * 渲染库给每张图表留一个占位 `<div id="chartN" class="block content">`,后处理阶段要么在里面画出
 * billboard 的 SVG,要么在缺能力时给它标 `data-file-viewer-missing-capability`。不支持的图表类型
 * 两样都不会发生,只留一个空占位。
 *
 * 本函数在渲染库报告「全部后处理完成」(它在所有图表的 `Promise.allSettled` 之后回调)时读一次 DOM,
 * 遍历包括开放的 Shadow DOM。那一刻仍是空占位的,就是画不出来的 —— 记一个缺失项,而不是继续等。
 * 纯 DOM 读取,不设计时器、不依赖宿主页其余部分,便于单测。
 */

/** 渲染库缺能力时打的标记(`@file-viewer/pptx` dist/chart.js)。 */
export const MISSING_CAPABILITY_ATTRIBUTE = "data-file-viewer-missing-capability"
/** 渲染库已完成、占位仍空 —— 这张图表画不出来(例如不支持的图表类型)。 */
export const UNRENDERED_CHART = "pptx-chart-unrendered"

const CHART_PLACEHOLDER = 'div.block.content[id^="chart"]'

function* scopes(root: ParentNode): Generator<ParentNode> {
  yield root
  for (const element of root.querySelectorAll("*")) {
    const shadow = (element as Element).shadowRoot
    if (shadow) yield* scopes(shadow)
  }
}

export type ChartsOutcome = { charts: "pending" | "settled"; missing: string[] }

/**
 * `complete` = 渲染库已报告后处理全部完成。未完成时空占位算「还在画」(`pending`);
 * 完成后空占位算画不出来,计入 `missing`,结局为 `settled`。
 */
export function chartsOutcome(root: ParentNode, complete: boolean): ChartsOutcome {
  const missing = new Set<string>()
  let undrawn = 0
  for (const scope of scopes(root)) {
    for (const marked of scope.querySelectorAll(`[${MISSING_CAPABILITY_ATTRIBUTE}]`)) {
      const name = marked.getAttribute(MISSING_CAPABILITY_ATTRIBUTE)?.trim()
      if (name) missing.add(name)
    }
    for (const placeholder of scope.querySelectorAll(CHART_PLACEHOLDER)) {
      if (placeholder.hasAttribute(MISSING_CAPABILITY_ATTRIBUTE)) continue
      if (placeholder.querySelector("svg")) continue
      undrawn++
    }
  }
  if (undrawn > 0 && !complete) return { charts: "pending", missing: [...missing] }
  if (undrawn > 0) missing.add(UNRENDERED_CHART)
  return { charts: "settled", missing: [...missing] }
}
