/**
 * 汇总用的中位数(§4.18,`#1939`)。失败轮不进汇总,成功轮数可能是偶数:偶数个样本取中间两个的平均。
 * 无依赖,单测在 src/renderer/codepuppy-ui/session-timeline/timeline-benchmark-median.fast.test.ts。
 */
export function median(values: number[]) {
  const sorted = [...values].sort((a, b) => a - b)
  const middle = Math.floor(sorted.length / 2)
  return sorted.length % 2 === 0 ? (sorted[middle - 1]! + sorted[middle]!) / 2 : sorted[middle]!
}
