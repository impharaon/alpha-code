// Mechanical extractor and integrity validator for the dispatch/dependency tables in
// `docs/specs/codepuppy-native-upgrade/plan.md` from the locked coordination-docs snapshot.
// Consumed by `snapshot.ts` (to lock `baseline/plan-tables.json`) and `task-impact.ts` (I-42/I-43).
// Never hand-edit `baseline/plan-tables.json`; refresh via `snapshot.ts` from a merged docs commit.

export const PLAN_SOURCE_REL = "docs/specs/codepuppy-native-upgrade/plan.md"

export type PlanTaskRow = {
  id: string
  owners: string[]
  title: string
  start: string[]
  join: string[]
  scopeTokens: string[]
  ac: string[]
  line: number
}

export type PlanBatchRow = {
  id: string
  prerequisites: string[]
  tasks: string[]
  ownerHint: string
  line: number
}

export type PlanGateBatchRow = {
  gate: string
  batches: string[]
  summary: string
  line: number
}

export type PlanSampleGateRow = {
  gate: string
  tasks: string[]
  line: number
}

export type PlanAcProofRow = {
  ac: string
  tasks: string[]
  layers: string[]
  tests: string[]
  line: number
}

export type PlanModuleCoverageRow = {
  packages: string[]
  tasks: string[]
  line: number
}

export type PlanParallelLineRow = {
  lineGroup: string
  tasks: string[]
  writeScope: string
  line: number
}

export type PlanCohesionRow = {
  phase: string
  tasks: string[]
  backticks: string[]
  handoff: string
  line: number
}

export type PlanConvergenceRow = {
  id: string
  priority: string
  owners: string[]
  tasks: string[]
  backticks: string[]
  handoff: string
  line: number
}

export type PlanEpRow = {
  eps: string[]
  tasks: string[]
  order: string
  line: number
}

export type PlanSharedFilesNote = {
  disciplineLine: number
  sharedPaths: string[]
  conflictLine: number
  conflictSummary: string
  continuousGatesLine: number
}

export type PlanTablesSnapshot = {
  version: 1
  source: string
  commit: string
  sourceSha256: string
  tables: {
    tasks: PlanTaskRow[]
    batches: PlanBatchRow[]
    gateBatches: PlanGateBatchRow[]
    sampleGates: PlanSampleGateRow[]
    acProof: PlanAcProofRow[]
    moduleCoverage: PlanModuleCoverageRow[]
    parallelLines: PlanParallelLineRow[]
    cohesionPhases: PlanCohesionRow[]
    convergence: PlanConvergenceRow[]
    epMapping: PlanEpRow[]
  }
  notes: PlanSharedFilesNote
}

export class TaskQueryError extends Error {
  readonly code: "unknown-task" | "stale-source" | "incomplete-plan-source"
  readonly missing: string
  readonly where: string

  constructor(
    code: "unknown-task" | "stale-source" | "incomplete-plan-source",
    missing: string,
    where: string,
    detail?: string,
  ) {
    super(detail ?? `${code}: ${missing} (${where})`)
    this.name = "TaskQueryError"
    this.code = code
    this.missing = missing
    this.where = where
  }
}

export function expandTaskIds(text: string): string[] {
  const found = new Set<string>()
  for (const m of text.matchAll(/\bT(\d{2})\s*[～~–—-]\s*T?(\d{2})\b/g)) {
    const from = Number(m[1])
    const to = Number(m[2])
    if (to >= from && to - from <= 30) {
      for (let n = from; n <= to; n += 1) found.add("T" + String(n).padStart(2, "0"))
    }
  }
  for (const m of text.matchAll(/\bT(\d{2})\b/g)) found.add("T" + m[1]!)
  return [...found].sort()
}

export function expandBraceGlob(pattern: string): string[] {
  const match = /^([^{}]*)\{([^{}]+)\}([^{}]*)$/.exec(pattern)
  if (!match) return [pattern]
  const [, head, inner, tail] = match
  return inner!.split(",").map(part => head! + part.trim() + tail!)
}

function extractBackticks(text: string, skipNegated = false): string[] {
  const items: string[] = []
  for (const m of text.matchAll(/`([^`]+)`/g)) {
    const val = m[1]!.trim()
    // Exclude cross-repo coordination decision citations so G11 stays clean.
    if (/^[a-z][a-z0-9-]*:ADR-/i.test(val)) continue
    if (skipNegated) {
      const prefix = text.slice(Math.max(0, (m.index ?? 0) - 6), m.index ?? 0)
      if (/(?:非|禁|禁止|零|无|除)\s*$/.test(prefix)) continue
    }
    if (val && !items.includes(val)) items.push(val)
  }
  return items
}

function extractOwnersFromTitle(title: string): string[] {
  const owners: string[] = []
  const explicitPairs = title.matchAll(/(?:^|[、，\s])([A-H])(?=\s+[\u4e00-\u9fffA-Za-z])/g)
  for (const m of explicitPairs) {
    if (!owners.includes(m[1]!)) owners.push(m[1]!)
  }
  if (owners.length) return owners
  const role = /^([\u4e00-\u9fff]+负责人)/.exec(title.trim())
  if (role) return [role[1]!]
  return [title.trim().split(/\s+/)[0] ?? title.trim()]
}

type RawRow = { line: number; cells: string[] }

function parseSectionTables(lines: string[], headingSubstring: string): RawRow[][] {
  let start = -1
  let headingLevel = 0
  for (let i = 0; i < lines.length; i += 1) {
    const m = /^(#+)\s+(.*)$/.exec(lines[i]!)
    if (m && m[2]!.includes(headingSubstring)) {
      start = i + 1
      headingLevel = m[1]!.length
      break
    }
  }
  if (start === -1) {
    throw new TaskQueryError(
      "incomplete-plan-source",
      `section "${headingSubstring}"`,
      PLAN_SOURCE_REL,
      `missing section "${headingSubstring}" in ${PLAN_SOURCE_REL}`,
    )
  }
  const tables: RawRow[][] = []
  let current: RawRow[] | null = null
  for (let i = start; i < lines.length; i += 1) {
    const line = lines[i]!
    const heading = /^(#+)\s+/.exec(line)
    if (heading && heading[1]!.length <= headingLevel) break
    if (line.startsWith("|")) {
      const cells = line.slice(1, line.endsWith("|") ? -1 : line.length).split("|").map(s => s.trim())
      if (cells.every(c => /^:?-{3,}:?$/.test(c))) continue
      if (!current) {
        current = []
        tables.push(current)
      }
      current.push({ line: i + 1, cells })
    } else if (current) {
      current = null
    }
  }
  return tables
}

function findLine(lines: string[], predicate: (line: string) => boolean): { line: number; text: string } {
  for (let i = 0; i < lines.length; i += 1) {
    if (predicate(lines[i]!)) return { line: i + 1, text: lines[i]! }
  }
  return { line: 0, text: "" }
}

function splitDeps(cell: string): string[] {
  if (!cell || cell === "—" || cell === "-") return []
  return cell.split(/[、,，]/).map(s => s.trim()).filter(Boolean)
}

function stripCrossRepoAdrs(text: string): string {
  return text.replace(/`?[a-z][a-z0-9-]*:ADR-\d+`?/gi, "").replace(/\s{2,}/g, " ").trim()
}

export function extractPlanTables(markdown: string, commit: string, sourceSha256: string): PlanTablesSnapshot {
  const lines = markdown.split(/\r?\n/)

  const taskTables = parseSectionTables(lines, "任务与依赖")
  const rawTasks = (taskTables[0] ?? []).slice(1)
  const tasks: PlanTaskRow[] = rawTasks
    .filter(r => /^T\d{2}$/.test(r.cells[0] ?? ""))
    .map(r => {
      const [id, title, startCell, joinCell, scopeCell, acCell] = r.cells
      return {
        id: id!,
        owners: extractOwnersFromTitle(title ?? ""),
        title: stripCrossRepoAdrs(title ?? ""),
        start: splitDeps(startCell ?? ""),
        join: splitDeps(joinCell ?? ""),
        scopeTokens: extractBackticks(scopeCell ?? "", true),
        ac: splitDeps(acCell ?? "").map(n => (n.startsWith("AC-") ? n : "AC-" + n.padStart(2, "0"))),
        line: r.line,
      }
    })

  const runtimeTables = parseSectionTables(lines, "运行时与宿主收敛")
  const rawBatches = (runtimeTables[0] ?? []).slice(1)
  const batches: PlanBatchRow[] = rawBatches
    .filter(r => /^C\d+$/.test(r.cells[0] ?? ""))
    .map(r => {
      const [id, prereqCell, tasksCell, scopeCell] = r.cells
      const ownerMatch = /^([^。，；]+?(?:负责人|并行))/.exec(scopeCell ?? "")
      return {
        id: id!,
        prerequisites: splitDeps(prereqCell ?? ""),
        tasks: expandTaskIds(tasksCell ?? ""),
        ownerHint: ownerMatch ? ownerMatch[1]! : (scopeCell ?? "").slice(0, 32),
        line: r.line,
      }
    })

  const rawGates = (runtimeTables[1] ?? []).slice(1)
  const gateBatches: PlanGateBatchRow[] = rawGates
    .filter(r => /^`?G\d+`?$/.test(r.cells[0] ?? ""))
    .map(r => {
      const [gateCell, batchesCell, criteriaCell] = r.cells
      return {
        gate: gateCell!.replace(/`/g, ""),
        batches: splitDeps(batchesCell ?? ""),
        summary: stripCrossRepoAdrs((criteriaCell ?? "").split("。")[0] ?? ""),
        line: r.line,
      }
    })

  const sampleTables = parseSectionTables(lines, "架构样板的退出条件")
  const sampleGates: PlanSampleGateRow[] = (sampleTables[0] ?? [])
    .slice(1)
    .filter(r => /^G[1-4]$/.test(r.cells[0] ?? ""))
    .map(r => ({
      gate: r.cells[0]!,
      tasks: expandTaskIds(r.cells[1] ?? ""),
      line: r.line,
    }))

  const proofTables = parseSectionTables(lines, "证明")
  const acProof: PlanAcProofRow[] = (proofTables[0] ?? [])
    .slice(1)
    .filter(r => /^AC-\d{2}$/.test(r.cells[0] ?? ""))
    .map(r => {
      const [ac, respCell, layersCell] = r.cells
      const tests = [...(respCell ?? "").matchAll(/([A-Za-z0-9_./-]+\.(?:test\.ts|rs))/g)].map(m => m[1]!)
      const layers = (layersCell ?? "").match(/\b[FISRD]\b/g) ?? []
      return {
        ac: ac!,
        tasks: expandTaskIds(respCell ?? ""),
        layers: [...new Set(layers)],
        tests: [...new Set(tests)],
        line: r.line,
      }
    })

  const coverageTables = parseSectionTables(lines, "模块覆盖核对")
  const moduleCoverage: PlanModuleCoverageRow[] = (coverageTables[0] ?? [])
    .slice(1)
    .map(r => ({
      packages: extractBackticks(r.cells[0] ?? ""),
      tasks: expandTaskIds(r.cells[1] ?? ""),
      line: r.line,
    }))
    .filter(r => r.packages.length > 0)

  const parallelTables = parseSectionTables(lines, "本次复审的写入范围与先后")
  const parallelLines: PlanParallelLineRow[] = (parallelTables[0] ?? [])
    .slice(1)
    .map(r => ({
      lineGroup: r.cells[0] ?? "",
      tasks: expandTaskIds((r.cells[1] ?? "") + " " + (r.cells[2] ?? "")),
      writeScope: stripCrossRepoAdrs(r.cells[1] ?? ""),
      line: r.line,
    }))

  const cohesionTables = parseSectionTables(lines, "模块内聚与接口标准化")
  const cohesionPhases: PlanCohesionRow[] = (cohesionTables[0] ?? [])
    .slice(1)
    .map(r => ({
      phase: r.cells[0] ?? "",
      tasks: expandTaskIds(r.cells[0] ?? ""),
      backticks: extractBackticks(r.cells[1] ?? ""),
      handoff: stripCrossRepoAdrs((r.cells[1] ?? "").split("。").slice(0, 2).join("。")),
      line: r.line,
    }))

  const convergenceTables = parseSectionTables(lines, "六项收敛的派发与验收")
  const convergence: PlanConvergenceRow[] = (convergenceTables[0] ?? [])
    .slice(1)
    .filter(r => /^I-\d+/.test(r.cells[0] ?? ""))
    .map(r => {
      const parts = (r.cells[0] ?? "").split("·").map(s => s.trim())
      const owners = (parts[2] ?? "").split(/[、,，与]/).map(s => s.trim()).filter(Boolean)
      return {
        id: parts[0] ?? "",
        priority: parts[1] ?? "",
        owners,
        tasks: expandTaskIds(r.cells[1] ?? ""),
        backticks: extractBackticks((r.cells[1] ?? "") + " " + (r.cells[2] ?? "")),
        handoff: stripCrossRepoAdrs((r.cells[1] ?? "").split("。").slice(0, 3).join("。")),
        line: r.line,
      }
    })

  const epTables = parseSectionTables(lines, "执行与权限的归位")
  const epMapping: PlanEpRow[] = (epTables[0] ?? [])
    .slice(1)
    .map(r => ({
      eps: [...new Set([...(r.cells[0] ?? "").matchAll(/EP-\d{2}/g)].map(m => m[0]))],
      tasks: expandTaskIds((r.cells[0] ?? "") + " " + (r.cells[1] ?? "") + " " + (r.cells[2] ?? "")),
      order: r.cells[2] ?? "无",
      line: r.line,
    }))
    .filter(r => r.eps.length > 0)

  const discipline = findLine(lines, l => l.startsWith("**合入纪律。**"))
  const conflict = findLine(lines, l => l.startsWith("**共享文件冲突处理**"))
  const continuous = findLine(lines, l => l.startsWith("**产品检查与行为验收**"))
  const sharedPaths = extractBackticks(discipline.text).flatMap(expandBraceGlob)

  const snapshot: PlanTablesSnapshot = {
    version: 1,
    source: PLAN_SOURCE_REL,
    commit,
    sourceSha256,
    tables: {
      tasks,
      batches,
      gateBatches,
      sampleGates,
      acProof,
      moduleCoverage,
      parallelLines,
      cohesionPhases,
      convergence,
      epMapping,
    },
    notes: {
      disciplineLine: discipline.line,
      sharedPaths,
      conflictLine: conflict.line,
      conflictSummary: stripCrossRepoAdrs(conflict.text.replace(/^\*\*共享文件冲突处理\*\*\s*/, "").split("。")[0] ?? ""),
      continuousGatesLine: continuous.line,
    },
  }
  validatePlanTables(snapshot, commit)
  return snapshot
}

export function validatePlanTables(
  snapshot: PlanTablesSnapshot,
  expectedCommit?: string,
  sourceWhere = "scripts/native-architecture/baseline/plan-tables.json",
): void {
  if (!snapshot || snapshot.version !== 1 || !snapshot.tables) {
    throw new TaskQueryError("incomplete-plan-source", "plan-tables.json schema", sourceWhere)
  }
  if (!/^[0-9a-f]{40}$/.test(snapshot.commit ?? "")) {
    throw new TaskQueryError("stale-source", `invalid commit "${snapshot.commit}"`, sourceWhere)
  }
  if (expectedCommit && snapshot.commit !== expectedCommit) {
    throw new TaskQueryError(
      "stale-source",
      `plan-tables.json commit ${snapshot.commit} != expected snapshot ${expectedCommit}`,
      `${sourceWhere} vs scripts/native-architecture/baseline/source.lock.json`,
    )
  }
  const { tasks, batches, gateBatches, sampleGates, acProof } = snapshot.tables
  if (!tasks.length) {
    throw new TaskQueryError("incomplete-plan-source", "table 任务与依赖", `${PLAN_SOURCE_REL} (${sourceWhere})`)
  }
  if (!batches.length || !gateBatches.length) {
    throw new TaskQueryError("incomplete-plan-source", "table 运行时与宿主收敛", `${PLAN_SOURCE_REL} (${sourceWhere})`)
  }
  if (!sampleGates.length) {
    throw new TaskQueryError("incomplete-plan-source", "table 架构样板的退出条件", `${PLAN_SOURCE_REL} (${sourceWhere})`)
  }
  if (!acProof.length) {
    throw new TaskQueryError("incomplete-plan-source", "table 证明", `${PLAN_SOURCE_REL} (${sourceWhere})`)
  }
  const taskIds = new Set(tasks.map(t => t.id))
  const batchIds = new Set(batches.map(b => b.id))
  const acIds = new Set(acProof.map(a => a.ac))
  for (const row of tasks) {
    for (const dep of [...row.start, ...row.join]) {
      if (!taskIds.has(dep)) {
        throw new TaskQueryError(
          "incomplete-plan-source",
          `prerequisite ${dep} referenced by ${row.id}`,
          `${PLAN_SOURCE_REL}:${row.line} (table 任务与依赖)`,
        )
      }
    }
    for (const ac of row.ac) {
      if (!acIds.has(ac)) {
        throw new TaskQueryError(
          "incomplete-plan-source",
          `${ac} referenced by ${row.id}`,
          `${PLAN_SOURCE_REL}:${row.line} (table 证明)`,
        )
      }
    }
  }
  for (const b of batches) {
    for (const t of b.tasks) {
      if (!taskIds.has(t)) {
        throw new TaskQueryError(
          "incomplete-plan-source",
          `task ${t} referenced by batch ${b.id}`,
          `${PLAN_SOURCE_REL}:${b.line} (table 运行时与宿主收敛)`,
        )
      }
    }
  }
  for (const g of gateBatches) {
    for (const b of g.batches) {
      if (!batchIds.has(b)) {
        throw new TaskQueryError(
          "incomplete-plan-source",
          `batch ${b} referenced by gate ${g.gate}`,
          `${PLAN_SOURCE_REL}:${g.line} (table 运行时与宿主收敛)`,
        )
      }
    }
  }
}
