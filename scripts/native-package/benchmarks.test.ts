import { expect, test } from "bun:test"
import { POPULATIONS, cell, contract, percentile, reportProblems, summary, type Measured, type Report, type Start } from "./benchmarks"

const measured = (population: Measured["population"], value: number): Measured => ({
  population,
  milestones: { ProcessEntry: 0, FirstFrame: value },
  durationsMs: Object.fromEntries(["frame", ...Object.keys(contract.durationsMs).filter((name) => !name.endsWith("Frame"))].map((name) => [name, value])),
  resources: { settled: { processCount: 1 } },
  counters: { releases: 1 },
  zeroPerRun: Object.fromEntries(contract.zeroPerRun.map((name) => [name, 0])),
  zeroPerRunParts: {},
})

function report(): Report {
  const starts = contract.startup as Start[]
  const raw = POPULATIONS.flatMap((population) => starts.flatMap((start) => [30, 10, 20].map((value, run) => ({ population, start, run, measured: measured(population, value) }))))
  const cells = POPULATIONS.flatMap((population) => starts.map((start) => cell(population, start, raw.filter((one) => one.population === population && one.start === start))))
  return { timingGate: "Uncalibrated", minimumRuns: 3, candidate: { sourceCommit: "" }, cells, raw }
}

test("a percentile is a value that was measured, and needs its samples", () => {
  expect(percentile([30, 10, 20], 50)).toBe(20)
  expect(percentile([40, 10, 20, 30], 50)).toBe(20)
  expect(summary([30, 10, 20])).toEqual({ samples: [30, 10, 20], n: 3, p50: 20, p95: "insufficientSamples (<20)" })
  expect(summary([1, 2]).p50).toBe("insufficientSamples (<3)")
  expect(summary(Array.from({ length: 20 }, (_, index) => index + 1)).p95).toBe(19)
})

test("a frame belongs to the start it was drawn in, and what did not happen is no zero", () => {
  const [cold, warm] = report().cells as [Report["cells"][number], Report["cells"][number]]
  expect([cold.durationsMs.warmFrame, warm.durationsMs.coldFrame]).toEqual(["notApplicable", "notApplicable"])
  expect(cold.durationsMs.coldFrame).toMatchObject({ n: 3, p50: 20 })
  expect(cell(POPULATIONS[0]!, "cold", [{ run: 0, failure: "ended with 1" }]).durationsMs.interactive).toBe("notApplicable")
})

test("a complete report holds, and each way to spoil it is named", () => {
  expect(reportProblems(report())).toEqual([])
  const spoiled = (change: (of: Report) => void) => {
    const one = structuredClone(report())
    change(one)
    return reportProblems(one).join("\n")
  }
  expect(spoiled((one) => void one.cells.pop())).toContain("100+30+20 warm: 0 cells")
  expect(spoiled((one) => void ((one.cells[0]!.durationsMs.interactive as { p50: number }).p50 = 1))).toContain("not what its raw runs come to")
  expect(spoiled((one) => void (one.timingGate = "Calibrated"))).toContain("nothing calibrated it")
  const rebuilt = (change: (raw: Report["raw"]) => void) =>
    spoiled((one) => {
      change(one.raw)
      one.cells[0] = cell(POPULATIONS[0]!, "cold", one.raw.filter((run) => run.population.plugins === 0 && run.start === "cold"))
    })
  expect(rebuilt((raw) => void raw.splice(0, 1))).toContain("0 cold: 2 runs")
  expect(rebuilt((raw) => void (raw[0]!.measured!.zeroPerRun.uiSyncNetwork = 1))).toContain("uiSyncNetwork is [1,0,0]")
  expect(rebuilt((raw) => void (raw[0]!.measured!.zeroPerRun.uiSyncNetwork = null))).toContain("uiSyncNetwork is [null,0,0]")
  expect(rebuilt((raw) => void Object.assign(raw[0]!, { measured: undefined, failure: "ended with 1" }))).toContain("1 failures")
})
