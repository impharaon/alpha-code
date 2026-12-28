// AC-22: the example of the plan, and each trick that makes the development look cheaper than it was.
import { expect, test } from "bun:test"
import { readFileSync } from "node:fs"
import { join } from "node:path"
import { recompute, sentence, type CostRecord, type Run, type Statement } from "./delivery-cost"

const run = (name: string, newInput: number, cachedInput: number, output: number, more: Partial<Run> = {}): Run => ({
  name,
  batch: "one",
  kind: "build",
  runtime: "codex",
  model: "sample",
  tokens: { newInput, cachedInput, output },
  began: "2026-12-01T10:00:00Z",
  ended: "2026-12-01T10:30:00Z",
  result: "passed",
  ...more,
})
// Two lanes beside each other 8,000 and 5,000, the shared check 1,000, the failed attempt 2,000.
const example = (passed: number, more: Partial<CostRecord> = {}): CostRecord => ({
  asOf: "2026-12-01T12:00:00Z",
  functions: ["left", "right"].map((name, at) => ({
    name,
    parts: [name + ".1", name + ".2"],
    proof: at < passed ? "receipt-" + name : null,
  })),
  baseline: null,
  batches: [
    {
      name: "one",
      changed: { from: "a", to: "b", areas: ["left", "right"] },
      repeated: [{ check: "whole", revision: "b", reds: 0 }],
      reused: ["wire"],
      attempts: ["left", "right", "check", "failed"],
    },
  ],
  runs: [
    run("left", 1_500, 6_000, 500),
    run("right", 1_000, 3_600, 400, { ended: "2026-12-01T10:50:00Z" }),
    run("check", 200, 700, 100, { kind: "check", began: "2026-12-01T11:10:00Z", ended: "2026-12-01T11:20:00Z" }),
    run("failed", 500, 1_300, 200, { kind: "rework", result: "failed" }),
  ],
  missing: [],
  ...more,
})
const says = (statement: Statement, passed = 1, more: Partial<CostRecord> = {}) =>
  recompute(example(passed, { says: statement, ...more })).refused

test("the plan's example: 16,000 for one passed function, 8,000 each for two", () => {
  const one = recompute(example(1))
  expect(one.refused).toEqual([])
  expect(one.total).toEqual({ newInput: 3_200, cachedInput: 11_600, output: 1_200, all: 16_000 })
  expect([one.perFunction, recompute(example(2)).perFunction]).toEqual([16_000, 8_000])
  expect(one.kinds.map(({ name, all }) => [name, all])).toEqual([
    ["build", 13_000],
    ["check", 1_000],
    ["rework", 2_000],
  ])
  expect(says({ total: 16_000, perFunction: 16_000, minutes: 80 })).toEqual([])
})

test("runs beside each other are summed in tokens and not in time", () => {
  expect(recompute(example(1)).minutes).toBe(80)
  expect(says({ minutes: 120 })).toEqual(["time: runs beside each other are added up"])
})

test("a failed run cannot be left out", () => {
  const { runs } = example(1)
  expect(recompute(example(1, { runs: runs.filter(({ name }) => name !== "failed") })).refused).toEqual([
    "one: the run failed is left out",
  ])
  expect(says({ total: 14_000 })).toEqual(["total: the runs that did not pass are left out"])
  expect(recompute(example(1, { runs: [...runs, runs[3]!] })).refused).toEqual(["run counted twice: one: failed"])
})

test("cached input is not added a second time", () => {
  expect(says({ total: 27_600 })).toEqual(["total: cached input is added twice"])
})

test("the investment is not divided by the parts of the functions", () => {
  expect(says({ perFunction: 4_000 })).toEqual(["per function: divided by 4 parts, not by 1 passed functions"])
  const { functions } = example(1)
  expect(
    recompute(example(1, { functions: [...functions, { name: "left.1", parts: [], proof: "x" }] })).refused,
  ).toEqual(["left.1 is a part of a function, not a function"])
})

test("a missing count is a gap, never zero, and ends every figure per function", () => {
  const { runs } = example(1)
  const failed = (tokens: Run["tokens"]) => [...runs.slice(0, 3), { ...runs[3]!, tokens }]
  expect(recompute(example(1, { runs: failed({ newInput: 0, cachedInput: 0, output: 0 }) })).refused).toEqual([
    "failed: a missing count is written as zero, write null",
  ])
  const open = recompute(example(1, { runs: failed(null) }))
  expect([open.refused, open.total.all, open.perFunction]).toEqual([[], 14_000, null])
  expect(open.gaps).toContain("one: failed not measured (failed)")
  expect(says({ perFunction: 14_000 }, 1, { runs: failed(null) })).toEqual([
    "per function: the investment is not complete",
  ])
})

test("no saving without a comparable baseline", () => {
  expect(says({ savingPercent: 20 })).toEqual(["saving: there is no comparable baseline"])
  const baseline = { perFunction: 20_000, proof: "receipt-before" }
  expect(recompute(example(1, { baseline })).saving).toBeCloseTo(20)
  expect(recompute(example(0, { baseline })).saving).toBeNull()
})

test("nothing passed: the investment and the gaps, no figure per function", () => {
  const none = recompute(example(0))
  expect([none.total.all, none.perFunction, none.saving]).toEqual([16_000, null, null])
  expect(none.gaps).toEqual(["no function has passed the whole acceptance", "no comparable baseline"])
  expect(says({ perFunction: 16_000 }, 0)).toEqual(["per function: no function has passed the whole acceptance"])
})

test("a batch says what changed and which checks it repeated or kept", () => {
  const [batch] = example(1).batches
  const refused = (change: object) => recompute(example(1, { batches: [{ ...batch!, ...change }] })).refused
  expect(refused({ changed: { from: "a", to: "b", areas: [] } })).toEqual(["one: does not say what changed"])
  expect(refused({ reused: ["whole"] })).toEqual(["one: whole is both repeated and kept"])
  expect(refused({ repeated: undefined })).toEqual(["one: does not say which checks were repeated or kept"])
})

test("the record of the native client follows the method and its report quotes the result", () => {
  const folder = join(import.meta.dir, "../../docs/verification/2026-12-28-native-delivery-cost")
  const cost = recompute(JSON.parse(readFileSync(join(folder, "record.json"), "utf8")))
  expect(cost.refused).toEqual([])
  expect(readFileSync(join(folder, "README.md"), "utf8")).toContain(sentence(cost))
})
