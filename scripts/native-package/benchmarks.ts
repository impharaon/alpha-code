// What the runs of the T25 matrix come to, and what is wrong with a report of them. The matrix itself, its invariants and how many
// samples a percentile needs are the frozen contract's (`scripts/native-architecture/baseline/runtime-benchmarks.json`).
import contract from "../native-architecture/baseline/runtime-benchmarks.json"

export { contract }

export type Start = "cold" | "warm"
export interface Population {
  plugins: number
  connectors: number
  providers: number
}
/** One process: what the test program measured, or why there is nothing. */
export interface Run {
  run: number
  failure?: string
  timedOut?: boolean
  measured?: Measured
}
export interface Measured {
  population: Population
  milestones: Record<string, number>
  durationsMs: Record<string, number>
  resources: Record<string, Record<string, number>>
  counters: Record<string, number>
  zeroPerRun: Record<string, number | null>
  zeroPerRunParts: Record<string, Record<string, number>>
  [other: string]: unknown
}

/** The cells of the matrix, the combined one included. */
export const POPULATIONS: Population[] = [
  ...contract.pluginCounts.map((plugins) => ({ plugins, connectors: 0, providers: 0 })),
  { plugins: contract.combined.plugins, connectors: contract.combined.connectors, providers: contract.combined.providers },
]
export const cellName = ({ plugins, connectors, providers }: Population) =>
  connectors + providers === 0 ? `${plugins}` : `${plugins}+${connectors}+${providers}`

/** The nearest rank: a value that was measured, never one in between. */
export function percentile(samples: readonly number[], percent: number) {
  const sorted = samples.toSorted((a, b) => a - b)
  return sorted[Math.max(0, Math.ceil((percent / 100) * sorted.length) - 1)]!
}

export function summary(samples: readonly number[]) {
  const { p50, p95 } = contract.percentileMinSamples
  return {
    samples,
    n: samples.length,
    p50: samples.length >= p50 ? percentile(samples, 50) : `insufficientSamples (<${p50})`,
    p95: samples.length >= p95 ? percentile(samples, 95) : `insufficientSamples (<${p95})`,
  }
}
type Summary = ReturnType<typeof summary>

const NOT_APPLICABLE = "notApplicable"
const over = (runs: readonly Measured[], value: (run: Measured) => number | undefined) => {
  const samples = runs.map(value).filter((sample): sample is number => typeof sample === "number")
  return samples.length === 0 ? NOT_APPLICABLE : summary(samples)
}
const keysOf = (runs: readonly Measured[], part: (run: Measured) => object) => [...new Set(runs.flatMap((run) => Object.keys(part(run))))]

/** One cell: every run of `population` that began `start`. */
export function cell(population: Population, start: Start, runs: readonly Run[]) {
  const measured = runs.flatMap((run) => run.measured ?? [])
  const frame = (wanted: Start) => (start === wanted ? over(measured, (run) => run.durationsMs.frame) : NOT_APPLICABLE)
  const durations = Object.keys(contract.durationsMs).map((name) => {
    if (name === "coldFrame") return [name, frame("cold")]
    if (name === "warmFrame") return [name, frame("warm")]
    return [name, over(measured, (run) => run.durationsMs[name])]
  })
  const others = keysOf(measured, (run) => run.durationsMs).filter((name) => name !== "frame" && !(name in contract.durationsMs))
  const phases = keysOf(measured, (run) => run.resources)
  return {
    population,
    start,
    runs: runs.length,
    failures: runs.filter((run) => run.failure && !run.timedOut).length,
    timeouts: runs.filter((run) => run.timedOut).length,
    durationsMs: Object.fromEntries(durations) as Record<string, Summary | string>,
    /** Measured beside the contract's durations. */
    otherDurationsMs: Object.fromEntries(others.map((name) => [name, over(measured, (run) => run.durationsMs[name])])),
    milestonesMs: Object.fromEntries(keysOf(measured, (run) => run.milestones).map((name) => [name, over(measured, (run) => run.milestones[name])])),
    resources: Object.fromEntries(
      phases.map((phase) => [phase, Object.fromEntries(keysOf(measured, (run) => run.resources[phase]!).map((name) => [name, over(measured, (run) => run.resources[phase]![name])]))]),
    ),
    counters: Object.fromEntries(keysOf(measured, (run) => run.counters).map((name) => [name, over(measured, (run) => run.counters[name])])),
    /** Every run by itself: a sum would hide which one broke it. */
    zeroPerRun: Object.fromEntries(contract.zeroPerRun.map((name) => [name, measured.map((run) => run.zeroPerRun[name] ?? null)])),
  }
}
export type Cell = ReturnType<typeof cell>

export interface Report {
  timingGate: string
  minimumRuns: number
  candidate: { sourceCommit: string }
  cells: Cell[]
  raw: Array<Run & { population: Population; start: Start }>
}

/** Why `report` is no complete, honest record of the matrix. How long something took is no reason. */
export function reportProblems(report: Report) {
  const problems: string[] = []
  const expect = (holds: unknown, problem: string) => void (holds || problems.push(problem))
  expect(report.timingGate === contract.timingGate, `the timing gate is ${report.timingGate}, and nothing calibrated it`)
  for (const population of POPULATIONS)
    for (const start of contract.startup as Start[]) {
      const name = `${cellName(population)} ${start}`
      const found = report.cells.filter((one) => cellName(one.population) === cellName(population) && one.start === start)
      const raw = report.raw.filter((one) => cellName(one.population) === cellName(population) && one.start === start)
      if (found.length !== 1) {
        problems.push(`${name}: ${found.length} cells`)
        continue
      }
      const [one] = found as [Cell]
      expect(one.runs >= contract.minimumRuns, `${name}: ${one.runs} runs, and it takes ${contract.minimumRuns}`)
      expect(one.failures === 0 && one.timeouts === 0, `${name}: ${one.failures} failures and ${one.timeouts} timeouts`)
      expect(Bun.deepEquals(JSON.parse(JSON.stringify(cell(population, start, raw))), JSON.parse(JSON.stringify(one))), `${name}: the cell is not what its raw runs come to`)
      for (const [invariant, counts] of Object.entries(one.zeroPerRun)) {
        const broken = counts.filter((count) => count !== 0)
        expect(counts.length === one.runs && broken.length === 0, `${name}: ${invariant} is ${JSON.stringify(counts)}`)
      }
      for (const [duration, value] of Object.entries(one.durationsMs)) {
        const other = { coldFrame: "warm", warmFrame: "cold" }[duration]
        expect(other === start ? value === NOT_APPLICABLE : typeof value === "object" && value.n === one.runs, `${name}: ${duration} is ${JSON.stringify(value)}`)
      }
    }
  return problems
}
