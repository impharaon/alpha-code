// What the pages of the records repeat of a run. The run itself builds both candidates and goes with `prove-candidates.ts`.
// `scripts/native-architecture/gates.fast.test.ts` runs this.
import { expect, test } from "bun:test"
import { candidatesTable, filled, numbersTables } from "./prove-candidates"

const candidate = (build: string) => ({ build, bundleBytes: 240_937_712, desktopBytes: 49_350_528, files: 56, zipBytes: 81_555_955, dmgBytes: 81_058_528 })
const step = (step: string, seconds: number, held = true) => ({ build: "native267", step, held, seconds })

test("a page says of every step how often it held, and a failed one is among them", () => {
  const steps = [step("build", 31), step("journey-1", 44), step("journey-2", 49, false), step("journey-10", 47)]
  const other = { ...step("build", 23), build: "native267RustAi" }
  const lines = candidatesTable({ candidates: [candidate("native267"), candidate("native267RustAi")], steps: [...steps, other] }).split("\n")
  expect(lines).toContain("| 应用 | 240.9 MB，56 个文件 | 240.9 MB，56 个文件 |")
  expect(lines).toContain("| zip / dmg | 81.6 MB / 81.1 MB | 81.6 MB / 81.1 MB |")
  expect(lines).toContain("| `build` | 1/1 通过，31 秒 | 1/1 通过，23 秒 |")
  expect(lines).toContain("| `journey` | 2/3 通过，44–49 秒 | — |")
})

test("a page has the medians of the report, and none where a start has none", () => {
  const observed = { sendToModelServerObservedMs: 75.3, firstModelRequestToToolProcessObservedMs: 65.7, firstToolProcessToNextModelObservedMs: 25.8, repeatModelRequestToToolProcessObservedMs: 60.5, repeatToolProcessToNextModelObservedMs: 20 }
  const cell = { population: { plugins: 100, connectors: 30, providers: 20 }, start: "warm", runs: 3, failures: 0, timeouts: 0, invariantsAllZero: true, loopbackObservedP50Ms: observed }
  const [milestones, seen] = numbersTables([{ ...cell, p50Ms: { coldFrame: "notApplicable", warmFrame: 15.2, interactive: 17.6, admission: 68, permissionContext: 0.1 } }])
  expect(milestones!.split("\n").at(-1)).toBe("| 100 + 30 连接器 + 20 供应商 | 热 | — | 15.2 | 17.6 | 68 | 0.1 |")
  const [now] = numbersTables([{ ...cell, p50Ms: { coldFrame: "notApplicable", warmFrame: 15.2, interactive: 17.6, admission: 68, permissionContext: "notOccurred" } }])
  expect(now!.split("\n").at(-1)).toBe("| 100 + 30 连接器 + 20 供应商 | 热 | — | 15.2 | 17.6 | 68 | — |")
  expect(seen!.split("\n").at(-1)).toBe("| 100 + 30 连接器 + 20 供应商 | 热 | 75.3 | 65.7 | 25.8 | 60.5 | 20 |")
})

test("a page is filled where it says so, and again without a trace of the first time", () => {
  const page = "before\n<!-- one: prove-candidates.ts --records -->\n<!-- /one -->\nafter\n"
  const once = filled(page, "one", "| a |")
  expect(once).toBe("before\n<!-- one: prove-candidates.ts --records -->\n\n| a |\n\n<!-- /one -->\nafter\n")
  expect(filled(filled(page, "one", "| older |"), "one", "| a |")).toBe(once)
  expect(() => filled(page, "two", "| a |")).toThrow("the page has no place for two")
})
