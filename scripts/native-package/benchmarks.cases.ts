// What makes a T25 report no record of the matrix, one change at a time. The one place that runs it is
// `packages/ui-mac/src/main/native-architecture.fast.test.ts`.
import { expect, test } from "bun:test"
import { POPULATIONS, SPANS, cell, contract, percentile, reportProblems, summary, type Measured, type Report, type Start } from "./benchmarks"

const measured = (population: Measured["population"], value: number): Measured => ({
  population,
  found: { installed: { ...population }, connectorsKnownToTheEngine: population.connectors, connectorsStarted: 0 },
  milestones: { ProcessEntry: 0, FirstFrame: value },
  durationsMs: { frame: value, interactive: value, admission: value, permissionContext: value, shutdown: value },
  loopbackObservedMs: Object.fromEntries(Object.values(SPANS).flatMap(({ as }) => as ?? []).map((name) => [name, value])),
  resources: { settled: { processCount: 1 } },
  counters: { releases: 1, manifestScans: population.plugins + population.connectors },
  connections: {
    engine: { accepted: 9, requests: 6, eventStreams: 1, bridgeChecks: 2, openWhileWorking: 1 },
    gateway: { accepted: 6, requests: 6, tunnels: 0 },
  },
  zeroPerRun: Object.fromEntries(contract.zeroPerRun.map((name) => [name, 0])),
  zeroPerRunParts: Object.fromEntries(contract.zeroPerRun.map((name) => [name, { settled: 0, working: 0 }])),
})

const starts = contract.startup as Start[]
const cellsOf = (raw: Report["raw"]) =>
  POPULATIONS.flatMap((population) => starts.map((start) => cell(population, start, raw.filter((one) => one.population.plugins === population.plugins && one.population.connectors === population.connectors && one.start === start))))

function report(): Report {
  const raw = POPULATIONS.flatMap((population) => starts.flatMap((start) => [30, 10, 20].map((value, run) => ({ population, start, run, measured: measured(population, value) }))))
  return { timingGate: "Uncalibrated", minimumRuns: 3, runsPerCell: 3, spans: structuredClone(SPANS), candidate: { sourceCommit: "" }, cells: cellsOf(raw), raw }
}

/** What is said about the report after `change`. */
function spoiled(change: (of: Report) => void) {
  const one = structuredClone(report())
  change(one)
  return reportProblems(one).join("\n")
}
/** The same for a change of the runs that the cells follow, so only the runs themselves can tell. */
const consistent = (change: (raw: Report["raw"]) => void) =>
  spoiled((one) => {
    change(one.raw)
    one.cells = cellsOf(one.raw)
  })
/** The last run is one of the combined cell. */
const last = (change: (run: Measured) => void) => consistent((raw) => change(raw.at(-1)!.measured!))

test("a percentile is a value that was measured, and is not there without its samples", () => {
  expect(percentile([30, 10, 20], 50)).toBe(20)
  expect(percentile([40, 10, 20, 30], 50)).toBe(20)
  expect(summary([30, 10, 20])).toStrictEqual({ samples: [30, 10, 20], n: 3, p50: 20 })
  expect(summary([1, 2]).p50).toBe("insufficientSamples (<3)")
  const samples = Array.from({ length: 20 }, (_, index) => index + 1)
  expect(summary(samples)).toStrictEqual({ samples, n: 20, p50: 10, p95: 19 })
  expect("p95" in summary(samples.slice(1))).toBe(false)
})

test("a frame belongs to the start it was drawn in, and what did not happen is no zero", () => {
  const [cold, warm] = report().cells as [Report["cells"][number], Report["cells"][number]]
  expect([cold.durationsMs.warmFrame, warm.durationsMs.coldFrame]).toEqual(["notApplicable", "notApplicable"])
  expect(cold.durationsMs.coldFrame).toMatchObject({ n: 3, p50: 20 })
  expect(cell(POPULATIONS[0]!, "cold", [{ run: 0, failure: "ended with 1" }]).durationsMs.interactive).toBe("notApplicable")
})

test("what was seen on loopback never stands under a name of the contract", () => {
  const observed = Object.entries(SPANS).filter(([, span]) => span.source === "loopbackObserved")
  expect(observed.map(([name]) => name)).toEqual(["localBeforeModel", "firstToolAcquire", "firstTool", "repeatToolAcquire", "repeatTool"])
  const [one] = report().cells as [Report["cells"][number]]
  for (const [name, { as }] of observed) {
    expect(name in one.durationsMs).toBe(false)
    for (const other of as!) expect(one.loopbackObservedMs[other]).toMatchObject({ n: 3, p50: 20 })
  }
  expect(spoiled((all) => void (all.spans.localBeforeModel.source = "contractMilestones"))).toContain("does not say where its durations were measured")
  expect(spoiled((all) => void delete (all as Partial<Report>).spans)).toContain("does not say where its durations were measured")
})

test("a complete report holds, and a cell that is not its runs is named", () => {
  expect(reportProblems(report())).toEqual([])
  expect(spoiled((one) => void one.cells.pop())).toContain("100+30+20 warm: 0 cells")
  expect(spoiled((one) => void ((one.cells[0]!.durationsMs.interactive as { p50: number }).p50 = 1))).toContain("not what its raw runs come to")
  expect(spoiled((one) => void Object.assign(one.cells[0]!.durationsMs.interactive as object, { p95: 30 }))).toContain("durationsMs.interactive is not what its samples come to")
  expect(spoiled((one) => void (one.timingGate = "Calibrated"))).toContain("nothing calibrated it")
  // Beside the cells as well: a number that no sample gave.
  expect(spoiled((one) => void Object.assign(one, { programFileMs: { ...summary([1, 2, 3]), p50: 1 } }))).toContain("report.programFileMs is not what its samples come to")
})

test("one changed detail of one run is enough, whatever the cells say", () => {
  const all = [
    last((run) => void (run.zeroPerRunParts.unusedConnections!.working = 1)),
    last((run) => void (run.zeroPerRun.unusedConnections = 1)),
    last((run) => void (run.zeroPerRun.uiSyncNetwork = null)),
  ]
  for (const said of all) expect(said).toContain("100+30+20 warm, run 2: ")
  expect(all[0]).toContain('unusedConnections is 0, of {"settled":0,"working":1}')
  expect(last((run) => void delete run.zeroPerRun.uiBlockingIO)).toContain("zeroPerRun counts")
  expect(last((run) => void (run.zeroPerRunParts.uiBlockingIO = {}))).toContain("uiBlockingIO is 0, of {}")
  expect(last((run) => void delete run.zeroPerRunParts.uiBlockingIO!.working)).toContain("2 different sets of things")

  expect(last((run) => void (run.found.connectorsKnownToTheEngine = 0))).toContain("the engine knew 0 connectors of 30")
  expect(last((run) => void (run.found.connectorsStarted = 1))).toContain("1 connectors were started")
  expect(last((run) => void (run.found.installed.providers = 19))).toContain('it had {"plugins":100,"connectors":30,"providers":19}')
  expect(last((run) => void (run.found.installed.plugins = 99))).toContain('it had {"plugins":99')
  expect(last((run) => void (run.counters.manifestScans = 0))).toContain("0 manifests were read")
  expect(last((run) => void (run.population = { ...run.population, connectors: 0 }))).toContain("it was told to have")

  expect(last((run) => void (run.connections.engine.accepted = 10))).toContain("the connections to the engine are")
  expect(last((run) => void Object.assign(run.connections.engine, { accepted: 10, eventStreams: 2 }))).toContain("the event streams are")
  expect(last((run) => void (run.connections.gateway.accepted = 7))).toContain("the connections to the gateway are")
  expect(last((run) => void delete run.durationsMs.admission)).toContain("durationsMs.admission is undefined")
  expect(last((run) => void (run.loopbackObservedMs.sendToModelServerObservedMs = NaN))).toContain("sendToModelServerObservedMs is NaN")
})

test("a run that is missing, doubled, failed or of no cell is named", () => {
  expect(consistent((raw) => void raw.splice(0, 1))).toContain("0 cold: 2 runs")
  expect(consistent((raw) => void (raw[0]!.run = 1))).toContain("0 cold: 2 runs")
  expect(consistent((raw) => void Object.assign(raw[0]!, { measured: undefined, failure: "ended with 1" }))).toContain("0 cold, run 0: it failed: ended with 1")
  expect(consistent((raw) => void raw.push({ ...raw[0]!, population: { plugins: 5, connectors: 0, providers: 0 } }))).toContain("1 runs belong to no cell")
  expect(spoiled((one) => void (one.runsPerCell = 20))).toContain("the report says 20")
})
