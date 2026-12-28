#!/usr/bin/env bun
// AC-22: what the development cost, recomputed from one record of runs (section "开发效率" of the plan).
// The record holds parts only. Every sum, quotient and duration is made here, and a record that breaks the
// method, or a statement that does not follow from it, is refused by name.
//   bun scripts/native-architecture/delivery-cost.ts [record.json]
import { readFileSync } from "node:fs"
import { join } from "node:path"

const KINDS = ["build", "architecture", "coordination", "check", "review", "joining", "rework"] as const
// `passed` is a run that handed back what it was started for. It is not the acceptance of a function.
const RESULTS = ["passed", "failed", "cut", "refused", "running"] as const
export type Kind = (typeof KINDS)[number]

// New input is what was not read from the cache. Reasoning is inside `output` for every runtime counted here.
export type Tokens = { newInput: number; cachedInput: number; output: number }
export type Run = {
  name: string
  batch: string
  kind: Kind
  /** Work of other kinds in the same run that its count cannot be split into. */
  holds?: Kind[]
  runtime: string
  model: string
  /** `null` is "not measured". It is never written as zero. */
  tokens: Tokens | null
  began: string
  ended: string
  result: (typeof RESULTS)[number]
}
/** `revision` is `null` where only the result was noted. */
export type Check = { check: string; revision: string | null; reds: number; cause?: string }
export type Batch = {
  name: string
  changed: { from: string; to: string; areas: string[] }
  /** Checks run again for this change, and those whose evidence was kept. `null` is "not recorded". */
  repeated: Check[] | null
  reused: string[] | null
  /** Every run that was started for the batch, whatever became of it. */
  attempts: string[]
}
export type Work = { name: string; parts: string[]; proof: string | null }
export type Statement = { total?: number; perFunction?: number; savingPercent?: number; minutes?: number }
export type CostRecord = {
  asOf: string
  functions: Work[]
  baseline: { perFunction: number; proof: string } | null
  batches: Batch[]
  runs: Run[]
  /** Investment that is known to exist and has no count. */
  missing: string[]
  /** What somebody wants to say from this record. */
  says?: Statement
}

const all = (tokens: Tokens) => tokens.newInput + tokens.cachedInput + tokens.output
const sum = (runs: Run[]) =>
  runs.reduce<Tokens>(
    (into, { tokens }) => ({
      newInput: into.newInput + (tokens?.newInput ?? 0),
      cachedInput: into.cachedInput + (tokens?.cachedInput ?? 0),
      output: into.output + (tokens?.output ?? 0),
    }),
    { newInput: 0, cachedInput: 0, output: 0 },
  )
const span = (run: Run) => (Date.parse(run.ended) - Date.parse(run.began)) / 60_000
// Runs beside each other pass in the same time: from the first start to the last end, waiting included.
const elapsed = (runs: Run[]) =>
  runs.length
    ? Math.round(
        (Math.max(...runs.map((run) => Date.parse(run.ended))) -
          Math.min(...runs.map((run) => Date.parse(run.began)))) /
          60_000,
      )
    : 0
const twice = (names: string[]) => [...new Set(names.filter((name, at) => names.indexOf(name) !== at))]

export function recompute(record: CostRecord) {
  const { runs, batches, functions } = record
  const refused: string[] = []
  const refuse = (when: unknown, why: string) => void (when && refused.push(why))

  for (const name of twice(runs.map((run) => run.batch + ": " + run.name))) refuse(true, `run counted twice: ${name}`)
  for (const name of twice(batches.map((batch) => batch.name))) refuse(true, `batch listed twice: ${name}`)
  for (const name of twice(functions.map((work) => work.name))) refuse(true, `function listed twice: ${name}`)
  for (const run of runs) {
    const { name, tokens } = run
    refuse(!batches.some((batch) => batch.name === run.batch), `${name}: no batch ${run.batch}`)
    refuse(!KINDS.includes(run.kind) || run.holds?.some((kind) => !KINDS.includes(kind)), `${name}: unknown kind`)
    refuse(!RESULTS.includes(run.result), `${name}: unknown result ${run.result}`)
    refuse(!(span(run) >= 0), `${name}: ends before it begins, or has no time`)
    if (tokens === null) continue
    const counts = tokens && [tokens.newInput, tokens.cachedInput, tokens.output]
    refuse(!counts?.every((count) => Number.isInteger(count) && count >= 0), `${name}: a count is missing, write null`)
    refuse(
      counts?.every((count) => count === 0),
      `${name}: a missing count is written as zero, write null`,
    )
  }
  for (const { name, changed, repeated, reused, attempts } of batches) {
    const counted = runs.filter((run) => run.batch === name).map((run) => run.name)
    for (const attempt of attempts) refuse(!counted.includes(attempt), `${name}: the run ${attempt} is left out`)
    for (const run of counted) refuse(!attempts.includes(run), `${name}: the run ${run} is not one the batch started`)
    refuse(!changed?.from || !changed.to || !changed.areas?.length, `${name}: does not say what changed`)
    refuse(repeated === undefined || reused === undefined, `${name}: does not say which checks were repeated or kept`)
    for (const { check } of repeated ?? [])
      refuse(reused?.includes(check), `${name}: ${check} is both repeated and kept`)
  }
  const parts = functions.flatMap((work) => work.parts)
  for (const { name } of functions) refuse(parts.includes(name), `${name} is a part of a function, not a function`)

  const total = sum(runs)
  const unmeasured = runs.filter((run) => run.tokens === null)
  const passed = functions.filter((work) => work.proof)
  const complete = !unmeasured.length && !record.missing.length && !runs.some((run) => run.result === "running")
  const perFunction = complete && passed.length ? all(total) / passed.length : null
  const saving = perFunction && record.baseline ? (1 - perFunction / record.baseline.perFunction) * 100 : null

  const says = record.says ?? {}
  if (says.total !== undefined && says.total !== all(total)) {
    const lost = all(sum(runs.filter((run) => run.result !== "passed")))
    refuse(
      true,
      says.total === all(total) + total.cachedInput
        ? "total: cached input is added twice"
        : says.total === all(total) - lost
          ? "total: the runs that did not pass are left out"
          : `total: ${says.total} is not the sum of the runs`,
    )
  }
  if (says.perFunction !== undefined && says.perFunction !== perFunction) {
    refuse(!passed.length, "per function: no function has passed the whole acceptance")
    refuse(!complete, "per function: the investment is not complete")
    refuse(
      passed.length && complete,
      says.perFunction === all(total) / parts.length
        ? `per function: divided by ${parts.length} parts, not by ${passed.length} passed functions`
        : `per function: ${says.perFunction} is not the investment over ${passed.length} passed functions`,
    )
  }
  if (says.savingPercent !== undefined) {
    refuse(!record.baseline, "saving: there is no comparable baseline")
    refuse(record.baseline && says.savingPercent !== saving, "saving: does not follow from the baseline")
  }
  if (says.minutes !== undefined && says.minutes !== elapsed(runs))
    refuse(
      true,
      says.minutes === Math.round(runs.reduce((minutes, run) => minutes + span(run), 0))
        ? "time: runs beside each other are added up"
        : "time: not from the first start to the last end",
    )

  const group = (of: (run: Run) => string) =>
    [...new Set(runs.map(of))].map((name) => {
      const own = runs.filter((run) => of(run) === name)
      return { name, runs: own.length, tokens: sum(own), all: all(sum(own)), minutes: elapsed(own) }
    })
  const mixed = runs.filter((run) => run.holds?.length)
  const gaps = [
    ...record.missing,
    ...unmeasured.map((run) => `${run.batch}: ${run.name} not measured (${run.result})`),
    ...(["repeated", "reused"] as const).flatMap((what) => {
      const silent = batches.filter((batch) => !batch[what]).map((batch) => batch.name)
      return silent.length ? [`checks ${what}: not recorded for ${silent.join(", ")}`] : []
    }),
    ...(mixed.length ? [`${mixed.length} runs hold work of a second kind that their count does not split`] : []),
    ...(runs.some((run) => run.result === "running") ? [`still running at ${record.asOf}`] : []),
    ...(passed.length ? [] : ["no function has passed the whole acceptance"]),
    ...(record.baseline ? [] : ["no comparable baseline"]),
  ]
  return {
    refused,
    total: { ...total, all: all(total) },
    minutes: elapsed(runs),
    results: RESULTS.map((name) => ({ name, runs: runs.filter((run) => run.result === name).length })),
    runtimes: group((run) => run.runtime),
    kinds: group((run) => run.kind),
    batches: group((run) => run.batch),
    checks: batches.map(({ name, changed, repeated, reused }) => ({
      name,
      change: changed.from + ".." + changed.to,
      repeated: repeated?.length ?? null,
      red: repeated?.filter((check) => check.reds).length ?? null,
      kept: reused?.length ?? null,
    })),
    functions: { passed: passed.length, of: functions.length },
    perFunction,
    saving,
    gaps,
  }
}

const millions = (count: number) => (count / 1_000_000).toFixed(2) + " M"
/** The one sentence a report may quote. */
export function sentence(cost: ReturnType<typeof recompute>) {
  const { total, runtimes, kinds, results, functions, perFunction, saving } = cost
  const of = (kind: Kind) => millions(kinds.find(({ name }) => name === kind)?.all ?? 0)
  return [
    `投入 ${millions(total.all)} Token（新输入 ${millions(total.newInput)}，缓存输入 ${millions(total.cachedInput)}，输出 ${millions(total.output)}）`,
    runtimes.map(({ name, all }) => `${name} ${millions(all)}`).join("，"),
    `单列的汇合 ${of("joining")}，单列的返工 ${of("rework")}`,
    `${results.reduce((count, result) => count + result.runs, 0)} 条运行记录，其中失败、中断或被拒 ${results.filter(({ name }) => name !== "passed" && name !== "running").reduce((count, result) => count + result.runs, 0)} 条`,
    `历时 ${(cost.minutes / 60).toFixed(1)} 小时`,
    `通过完整验收的功能 ${functions.passed} / ${functions.of}`,
    perFunction === null ? "不给单个功能的数" : `每个通过的功能 ${Math.round(perFunction)} Token`,
    saving === null ? "不谈节省" : `比基线少 ${saving.toFixed(1)}%`,
    `缺口 ${cost.gaps.length} 项`,
  ].join("；")
}

if (import.meta.main) {
  const path =
    process.argv[2] ?? join(import.meta.dir, "../../docs/verification/2026-12-28-native-delivery-cost/record.json")
  const cost = recompute(JSON.parse(readFileSync(path, "utf8")))
  if (cost.refused.length) {
    for (const why of cost.refused) console.error("refused:", why)
    process.exit(1)
  }
  const table = (rows: typeof cost.batches) =>
    console.table(
      rows.map(({ name, runs, tokens, all, minutes }) => ({
        name,
        runs,
        new: millions(tokens.newInput),
        cached: millions(tokens.cachedInput),
        output: millions(tokens.output),
        all: millions(all),
        hours: (minutes / 60).toFixed(1),
      })),
    )
  table(cost.runtimes)
  table(cost.kinds)
  table(cost.batches)
  console.table(cost.checks)
  for (const gap of cost.gaps) console.log("gap:", gap)
  console.log(sentence(cost))
}
