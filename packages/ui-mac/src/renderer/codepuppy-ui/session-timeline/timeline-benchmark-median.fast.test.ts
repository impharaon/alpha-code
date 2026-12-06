// 时间线基准(benchmarks/timeline/run.ts)汇总用的中位数(DESIGN-v033-shell-layout-a11y §4.18,`#1939`,R1 Minor)。
// 失败轮不进中位数,所以成功轮数可能是偶数:偶数个样本取中间两个的平均,不偏向较大的那个。
// run.ts 起浏览器、跑构建,不能在单测里导入;中位数放在无依赖的 benchmarks/timeline/stats.ts,run.ts 用的就是它。
import { readFileSync } from "node:fs"
import { join } from "node:path"
import { describe, expect, test } from "bun:test"
import { median } from "../../../../benchmarks/timeline/stats"

const timeline = join(import.meta.dir, "../../../../benchmarks/timeline")

describe("时间线基准的中位数", () => {
  test("偶数个样本取中间两个的平均", () => {
    expect(median([100, 300])).toBe(200)
    expect(median([300, 100])).toBe(200)
    expect(median([4, 1, 3, 2])).toBe(2.5)
  })

  test("奇数个样本取正中间那个", () => {
    expect(median([7])).toBe(7)
    expect(median([5, 1, 3])).toBe(3)
  })

  test("不改动传进来的数组", () => {
    const values = [3, 1, 2, 4]
    median(values)
    expect(values).toEqual([3, 1, 2, 4])
  })

  test("run.ts 的汇总用的就是这一份,没有另写一个", () => {
    const run = readFileSync(join(timeline, "run.ts"), "utf8")
    expect(/import \{[^}]*\bmedian\b[^}]*\} from "\.\/stats"/.test(run), "run.ts 从 ./stats 导入 median").toBe(true)
    expect(/function median\(/.test(run), "run.ts 不另写 median").toBe(false)
  })
})
