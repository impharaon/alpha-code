// A diagnostic run may finish after a failed step. Only its records describe the result.
import { createHash } from "node:crypto"
import { mkdirSync, readFileSync, writeFileSync } from "node:fs"
import { join } from "node:path"

export const id = (s: unknown): s is string => typeof s === "string" && /^[a-zA-Z0-9][a-zA-Z0-9_.-]{0,127}$/.test(s)
export function check(value: unknown, message: string): asserts value {
  if (!value) throw new Error(message)
}

export const hash = (raw: string | Uint8Array) => createHash("sha256").update(raw).digest("hex")
export function canonical(data: unknown): string {
  if (Array.isArray(data)) return "[" + data.map(canonical).join(",") + "]"
  if (typeof data === "object" && data !== null) {
    const obj = data as Record<string, unknown>
    return "{" + Object.keys(obj).sort().map(k => JSON.stringify(k) + ":" + canonical(obj[k])).join(",") + "}"
  }
  check(typeof data !== "number" || Number.isSafeInteger(data), "use integer units or decimal strings")
  return JSON.stringify(data)
}

export function put(file: string, data: unknown) {
  const raw = canonical(data) + "\n"
  writeFileSync(file, raw, { flag: "wx", mode: 0o600 })
  return hash(raw)
}

export type Target = { revision: string; platform: string; environment: string; inputs: string; candidate: string | null }
export type Requirement = { id: string; level: string; entry: string; checks: string[]; expectations: Record<string, string>; platforms: string[] }
export type Observation = {
  id: string
  state: "passed" | "failed" | "skipped" | "partial" | "environment-blocked" | "build-only" | "invalid"
  expected: string
  actual: string
  asserted: boolean
}
export type Execution = {
  runId: string; requirement: string; target: Target; level: string; entry: string
  exitCode: number | null; signal?: string | null; problems: string[]; observations: Observation[]
}

export function validateRun(row: Requirement, target: Target, run: Execution): string[] {
  check(id(run.runId) && id(row.id) && id(target.platform) && id(target.revision)
    && id(target.environment) && id(target.inputs), "invalid identity")
  check((target.candidate === null && row.level !== "candidate") ||
    (typeof target.candidate === "string" && /^[0-9a-f]{64}$/.test(target.candidate)), "invalid candidate")
  check(row.platforms.includes(target.platform) && canonical(run.target) === canonical(target), "wrong target")
  check(run.requirement === row.id && run.level === row.level && run.entry === row.entry, "wrong entry")
  check(row.checks.length && row.checks.every(id) && new Set(row.checks).size === row.checks.length, "invalid expected checks")
  const reasons: string[] = []
  if (run.exitCode !== 0 || run.signal != null || !Array.isArray(run.problems) || run.problems.length) reasons.push("RUN_INVALID")
  if (!Array.isArray(run.observations) || !run.observations.length) return [...reasons, "EMPTY_RUN"]
  const remaining = new Set(row.checks)
  for (const obs of run.observations) {
    if (!remaining.delete(obs.id)) reasons.push("DUPLICATE_OR_UNEXPECTED")
    if (obs.state !== "passed" || obs.asserted !== true || typeof obs.expected !== "string"
      || !obs.expected.trim() || row.expectations[obs.id] !== obs.expected || obs.expected !== obs.actual) reasons.push("UNPROVEN:" + obs.id)
  }
  for (const key of remaining) reasons.push("MISSING:" + key)
  return reasons
}

/** One caller owns the run id, each entry gets an immutable directory with its own bundle. */
export function record(root: string, project: string, row: Requirement, target: Target, run: Execution) {
  check(id(project), "invalid project")
  const reasons = validateRun(row, target, run)
  const folder = join(root, target.candidate ?? target.revision, target.platform, run.runId)
  mkdirSync(folder, { recursive: true })
  const suite = join(folder, row.id)
  mkdirSync(suite)
  const artifact = "observations.json"
  const artifactSha256 = put(join(suite, artifact), run)
  const observations = (Array.isArray(run.observations) ? run.observations : []).map(obs => ({ ...obs, artifact, artifactSha256 }))
  const evidence = { ...run, schemaVersion: 1, project, requirementDigest: hash(canonical(row)), observations }
  const bundle = join(suite, "receipt.json")
  const sha256 = put(bundle, { schemaVersion: 1, project, stage: "diagnostic", evidence: [evidence] })
  check(hash(readFileSync(bundle)) === sha256, "receipt changed")
  return { bundle, sha256, reasons }
}
