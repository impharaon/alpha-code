// Task dispatch & integration impact query (`impact.ts --task <T..>`, design §4.12 I-42/I-43).
// Derives everything on demand from the locked `plan-tables.json` snapshot, `architecture.json`, `contracts.json`,
// `module-standards.json`, `capability-wiring.json`, `rust-workspaces.json`, Cargo manifests, Rust sources and
// local `docs/verification/` receipts — with zero hand-maintained duplicate graphs and no sibling docs checkout required.
import { existsSync, readdirSync, readFileSync } from "node:fs"
import { join, posix } from "node:path"
import type capabilityWiringBaseline from "./baseline/capability-wiring.json"
import type rustWorkspacesBaseline from "./baseline/rust-workspaces.json"
import { type ModuleStandards, portConsumers, portDefiner, type PortTarget } from "./foundation"
import { rustIdent } from "./g5"
import { fieldOf, isNative, isReplaced, RECORDS } from "./records"
import { lexRust, type Policy, stripCfgTestTokens } from "./rules"
import { lineOf } from "./rust-items"
import {
  type ConvergenceRole,
  PLAN_SOURCE_REL,
  type PlanTaskRow,
  type PlanTablesSnapshot,
  TaskQueryError,
  validatePlanTables,
} from "./plan-tables"

export type TaskInputs = {
  policy: Policy
  contracts: Record<string, { writer: string; source?: string; test?: string; tasks?: string[] }>
  moduleStandards: ModuleStandards
  capabilityWiring: typeof capabilityWiringBaseline
  rustWorkspaces: typeof rustWorkspacesBaseline
  planTables: PlanTablesSnapshot
  snapshot: string
}

export type TaskPackageInfo = {
  name: string
  ident: string
  dir: string
  layer: string | undefined
  dependencies: Array<{ name: string; kind: "normal" | "dev" | "build"; local: boolean }>
  tests: Array<{ name: string; file: string }>
  hasUnitTests: boolean
  sourceFiles: string[]
}

export type TaskWorkspace = {
  files: Map<string, string>
  packages: Map<string, TaskPackageInfo>
  revision: string
  inputs: TaskInputs
  repoRoot?: string
  /** Optional override for verification record scanning in tests (path -> markdown). */
  verificationPages?: Map<string, string>
  /** Optional override for repo file existence checks in tests. */
  repoFileExists?: (relPath: string) => boolean
  /** Optional override for active ADR keys in tests. */
  activeAdrs?: Set<string>
}

export type ActiveWriterEntry = {
  task: string
  writer?: string
  branch?: string
  revision?: string
  paths?: string[]
  where?: string
}

export type ActiveHandoffRecord = {
  path: string
  from: string
  to: string
  revision: string
  where?: string
}

export type ActiveDispatchRecord = {
  source?: string
  revision?: string
  active: ActiveWriterEntry[]
  handoffs?: ActiveHandoffRecord[]
}

export type TaskQueryOptions = {
  planTables?: PlanTablesSnapshot
  expectedSnapshotCommit?: string
  activeTasks?: string[]
  activeDispatch?: ActiveDispatchRecord
}

export type ActiveConflictRecord = {
  task: string
  writer?: string
  branch?: string
  revision?: string
  against_writer?: string
  against_branch?: string
  against_revision?: string
  paths: string[]
  path_source?: "dispatch-record" | "derived-fallback"
  where: string
}

export type ActiveWritersCheck = {
  status: "not-checked" | "static-only" | "conflict" | "disjoint"
  checked: string[]
  conflicts: ActiveConflictRecord[]
  handoffs_applied?: Array<{ path: string; from: string; to: string; revision: string; where: string }>
  derived_fallbacks?: string[]
  missing?: string
  where: string
}

export type PortConsumerCheck = {
  symbol: string
  domain: string
  provider: string
  defined: boolean
  definedAt?: string
  consumerFound: boolean
  consumerAt: string[]
  providerFound: boolean
  providerAt: string[]
  where: string
}

export type VerificationRecordSummary = {
  path: string
  id: string
  title: string
  scope: string
  status: string
  commitMentioned?: string
  matchesHead?: boolean
}

export type TaskGap = {
  kind:
    | "active-writers-not-checked"
    | "write-conflict"
    | "consumer-not-found"
    | "provider-not-found"
    | "port-definition-missing"
    | "crate-missing"
    | "contract-test-missing"
    | "evidence-missing"
    | "evidence-stale"
    | "joint-test-pending"
    | "candidate-pending"
  missing: string
  where: string
  detail: string
}

export type TaskImpact = {
  query: string
  revision: {
    snapshot: string
    planSource: string
    planSha256: string
    workspace: string
    where: string
  }
  task: {
    id: string
    title: string
    ac: string[]
    ep: string[]
    convergence: Array<{ id: string; role: ConvergenceRole; where: string }>
    where: string
  }
  phase: {
    batches: Array<{ id: string; prerequisites: string[]; where: string }>
    stages: Array<{ phase: string; where: string }>
    where: string
  }
  prerequisites: {
    start: string[]
    joint_test: string[]
    batch_prerequisites: string[]
    ep_order: string[]
    where: string
  }
  owner: {
    primary: string[]
    convergence_owners: Array<{ id: string; role: ConvergenceRole; owners: string[]; where: string }>
    crates: string[]
    where: string
  }
  write_paths: {
    paths: Array<{ path: string; kind: "crate" | "binding" | "application" | "shared-subscope" | "tool-or-tests"; where: string }>
    where: string
  }
  shared_files: {
    handoffs: Array<{ path: string; writer_now: string; writer_next: string; writer: string; consumer: string; role: "giver" | "taker" | "consumer"; revision?: string; note: string; where: string }>
    cross_bindings: Array<{ path: string; imports: string[]; where: string }>
    host_shared: string[]
    static_overlaps: Array<{ task: string; paths: string[]; where: string }>
    active_writers: ActiveWritersCheck
    where: string
  }
  integrator: {
    shared_host: string
    manifest_and_gates: string
    downstream_integration: string[]
    where: string
  }
  applicable_gates: {
    sample_gates: Array<{ gate: string; role: "direct" | "inherited-via-T05"; where: string }>
    now_checks: {
      gates: Array<{ gate: string; batches: string[]; summary: string; where: string }>
      commands: string[]
    }
    later_joint_tests: {
      wait_on: string[]
      awaited_by: string[]
      ac_layers: string[]
      where: string
    }
    waits_for_candidate: {
      gates: Array<{ gate: string; batches: string[]; summary: string; where: string }>
      tasks: string[]
      where: string
    }
    always_hold: {
      gates: string[]
      command: string
      where: string
    }
    where: string
  }
  evidence: {
    contracts: Array<{ name: string; writer: string; ownerCrate: string; test: string; testExists: boolean; source?: string }>
    ports: PortConsumerCheck[]
    capabilities: Array<{ id: string; actions: string[]; criteria: string[] }>
    verification_records: VerificationRecordSummary[]
    effective_adrs: string[]
    tests: string[]
    where: string
  }
  gaps: TaskGap[]
}

type RawManifest = {
  package?: { name?: string; autotests?: boolean }
  workspace?: { dependencies?: Record<string, string | { package?: string; path?: string }> }
  test?: Array<{ name?: string; path?: string }>
  target?: Record<string, Record<string, Record<string, unknown>>>
} & Record<string, unknown>

function layerOf(policy: Policy, name: string) {
  for (const [layer, names] of Object.entries(policy.layers) as Array<[string, string[]]>) {
    if (names.includes(name)) return layer
  }
  return undefined
}

/** Lightweight workspace index for `--task` (< 100ms): parses Cargo manifests and file lists only. */
export function buildTaskWorkspace(
  files: Map<string, string>,
  inputs: TaskInputs,
  revision = "in-memory",
  extras?: Pick<TaskWorkspace, "repoRoot" | "verificationPages" | "repoFileExists" | "activeAdrs">,
): TaskWorkspace {
  const manifests = new Map<string, RawManifest>()
  const ordered = [...files.keys()].sort()
  for (const file of ordered) {
    if (file === "Cargo.toml" || file.endsWith("/Cargo.toml")) {
      manifests.set(file, Bun.TOML.parse(files.get(file)!) as RawManifest)
    }
  }
  const rootDeps = manifests.get("Cargo.toml")?.workspace?.dependencies ?? {}
  const memberNames = new Set([...manifests.values()].map(m => m.package?.name).filter(Boolean) as string[])
  const packages = new Map<string, TaskPackageInfo>()
  for (const [file, manifest] of manifests) {
    const name = manifest.package?.name
    if (!name || file === "Cargo.toml") continue
    const dir = posix.dirname(file)
    const dependencies: TaskPackageInfo["dependencies"] = []
    const groups = [manifest, ...Object.values(manifest.target ?? {})] as Array<Record<string, unknown>>
    for (const group of groups) {
      for (const [table, kind] of [
        ["dependencies", "normal"],
        ["dev-dependencies", "dev"],
        ["build-dependencies", "build"],
      ] as const) {
        for (const [alias, spec] of Object.entries((group[table] ?? {}) as Record<string, unknown>)) {
          const inherited = typeof spec === "object" && spec !== null && (spec as { workspace?: boolean }).workspace
          const declared = inherited ? rootDeps[alias] : spec
          const target =
            typeof declared === "object" && declared !== null ? (declared as { package?: string }).package ?? alias : alias
          dependencies.push({ name: target, kind, local: memberNames.has(target) })
        }
      }
    }
    const tests = (manifest.test ?? [])
      .filter(entry => entry.name && entry.path)
      .map(entry => ({ name: entry.name!, file: posix.normalize(posix.join(dir, entry.path!)) }))
    if (manifest.package?.autotests !== false) {
      for (const source of ordered) {
        const match = source.startsWith(dir + "/tests/") && /^[^/]+\.rs$/.exec(source.slice(dir.length + 7))
        if (match && !tests.some(t => t.file === source)) tests.push({ name: match[0]!.replace(/\.rs$/, ""), file: source })
      }
    }
    const sourceFiles = ordered.filter(source => source.endsWith(".rs") && source.startsWith(dir + "/src/"))
    const hasUnitTests = sourceFiles.some(source => /#\[\s*(?:[a-z_]+::)*test\s*\]/.test(files.get(source) ?? ""))
    packages.set(name, { name, ident: rustIdent(name), dir, layer: layerOf(inputs.policy, name), dependencies, tests, hasUnitTests, sourceFiles })
  }
  return { files, packages, revision, inputs, ...extras }
}

function normalizePath(p: string): string {
  return p.replace(/^\.\//, "").replace(/\/+$/, "")
}

export function pathsOverlap(a: string, b: string): boolean {
  const na = normalizePath(a)
  const nb = normalizePath(b)
  if (!na || !nb) return false
  return na === nb || na.startsWith(nb + "/") || nb.startsWith(na + "/")
}

function crateShortMap(policy: Policy) {
  const allCrates = new Set<string>(Object.values(policy.layers).flat())
  const map = new Map<string, string>()
  for (const c of allCrates) {
    map.set(c, c)
    map.set("crates/" + c, c)
    if (c.startsWith("codepuppy-")) map.set(c.slice("codepuppy-".length), c)
  }
  return map
}

function deriveTaskWriteScope(
  workspace: TaskWorkspace,
  plan: PlanTablesSnapshot,
  taskRow: PlanTaskRow,
): {
  crates: string[]
  paths: Array<{ path: string; kind: "crate" | "binding" | "application" | "shared-subscope" | "tool-or-tests"; where: string }>
} {
  const { policy, capabilityWiring, rustWorkspaces } = workspace.inputs
  const wsPrefix = policy.workspace.replace(/\/+$/, "")
  const shortMap = crateShortMap(policy)
  const paths: Array<{ path: string; kind: "crate" | "binding" | "application" | "shared-subscope" | "tool-or-tests"; where: string }> = []
  const seenPath = new Set<string>()
  const addPath = (path: string, kind: "crate" | "binding" | "application" | "shared-subscope" | "tool-or-tests", where: string) => {
    const norm = normalizePath(path)
    if (!seenPath.has(norm)) {
      seenPath.add(norm)
      paths.push({ path: norm, kind, where })
    }
  }

  const ownedCrates = new Set<string>()
  const sharedSubscopeCrates = new Set<string>()
  const taskWhere = `plan.md:${taskRow.line}`

  // 1. Crates explicitly named in `plan.md` task row scope tokens (excluding negated tokens).
  for (const tok of taskRow.scopeTokens) {
    const crate = shortMap.get(tok)
    if (!crate) continue
    // T15 mentions `ui` timeline components and T10 mentions `workspace` memory submodule: keep as shared-subscope.
    if ((taskRow.id === "T15" && crate === "codepuppy-ui") || (taskRow.id === "T10" && crate === "codepuppy-workspace")) {
      sharedSubscopeCrates.add(crate)
    } else {
      ownedCrates.add(crate)
    }
  }

  // 2. Pair feature <-> domain via capability-wiring.json (e.g. T14 names `feature-models` -> pairs with `codepuppy-models`)
  //    without pulling unrelated domains that share the same feature (e.g. T15 owns `codepuppy-session`, not `codepuppy-permissions`).
  const hasExplicitDomain = [...ownedCrates].some(c => policy.layers.domain.includes(c))
  const coverageCrates = new Set(plan.tables.moduleCoverage.filter(r => r.tasks.includes(taskRow.id)).flatMap(r => r.packages))
  for (const cap of capabilityWiring.capabilities) {
    if (!hasExplicitDomain && ownedCrates.has(cap.feature) && !ownedCrates.has(cap.domain) && coverageCrates.has(cap.domain)) {
      ownedCrates.add(cap.domain)
    }
    if (ownedCrates.has(cap.domain) && !ownedCrates.has(cap.feature) && ["T10", "T13", "T14", "T15", "T17", "T19", "T20"].includes(taskRow.id)) {
      ownedCrates.add(cap.feature)
    }
  }
  // T10 extends T05 settings (`feature-settings` + `codepuppy-settings`) per `moduleCoverage`.
  if (taskRow.id === "T10") {
    ownedCrates.add("feature-settings")
    ownedCrates.add("codepuppy-settings")
  }

  // 3. Emit crate directories, matching feature bindings and application use-case modules from WorkspaceModel.
  for (const crate of [...ownedCrates].sort()) {
    const pkg = workspace.packages.get(crate)
    const dir = pkg ? `${wsPrefix}/${pkg.dir}` : `${wsPrefix}/${crate.startsWith("feature-") ? "features/" + crate.slice("feature-".length) : "crates/" + crate}`
    addPath(dir, "crate", `${taskWhere}, Cargo.toml`)
    if (crate.startsWith("feature-")) {
      const slug = crate.slice("feature-".length)
      const bindingRel = `apps/desktop/src/bindings/${slug}.rs`
      if (workspace.files.has(bindingRel)) addPath(`${wsPrefix}/${bindingRel}`, "binding", `${taskWhere}, module-index`)
      const appFileRel = `apps/desktop/src/application/${slug}.rs`
      if (workspace.files.has(appFileRel)) addPath(`${wsPrefix}/${appFileRel}`, "application", `${taskWhere}, module-index`)
      const appDirPrefix = `apps/desktop/src/application/${slug}/`
      if ([...workspace.files.keys()].some(f => f.startsWith(appDirPrefix))) {
        addPath(`${wsPrefix}/${appDirPrefix.slice(0, -1)}`, "application", `${taskWhere}, module-index`)
      }
    }
  }
  for (const crate of [...sharedSubscopeCrates].sort()) {
    const pkg = workspace.packages.get(crate)
    if (pkg) addPath(`${wsPrefix}/${pkg.dir}`, "shared-subscope", `${taskWhere}, plan.md:${plan.notes.conflictLine}`)
  }

  // 4. Non-crate or verification/packaging tasks derived from `plan.md` parallelLines & rust-workspaces.json.
  const parallel = plan.tables.parallelLines.find(p => p.tasks.includes(taskRow.id))
  const parallelWhere = parallel ? `${taskWhere}, plan.md:${parallel.line}` : taskWhere
  if (taskRow.id === "T04") addPath("scripts/native-architecture", "tool-or-tests", parallelWhere)
  if (taskRow.id === "T06") {
    addPath("packages/core", "tool-or-tests", parallelWhere)
    addPath("packages/ext", "tool-or-tests", parallelWhere)
  }
  if (taskRow.id === "T07") addPath("scripts/native-sdk-probe", "tool-or-tests", parallelWhere)
  if (taskRow.id === "T08") {
    addPath("packages/codepuppy-kernel", "tool-or-tests", parallelWhere)
    addPath("scripts/native-architecture/t08-consumers.ts", "tool-or-tests", parallelWhere)
  }
  if (taskRow.id === "T09") {
    addPath(`${wsPrefix}/tests/integration/data_root_ownership.rs`, "tool-or-tests", parallelWhere)
    addPath("docs/verification", "tool-or-tests", parallelWhere)
  }
  if (taskRow.id === "T12") {
    const nativeManifest = rustWorkspaces.classes.engineNative.candidateManifest
    addPath(posix.dirname(nativeManifest), "tool-or-tests", `${taskWhere}, rust-workspaces.json`)
    addPath("scripts/native-sdk-probe", "tool-or-tests", taskWhere)
  }
  if (taskRow.id === "T22") addPath(`${wsPrefix}/tests/scenarios`, "tool-or-tests", taskWhere)
  if (taskRow.id === "T23" || taskRow.id === "T25") addPath("scripts/native-package", "tool-or-tests", parallelWhere)
  if (taskRow.id === "T24") {
    addPath("scripts/native-architecture/t24-parity-manifest.json", "tool-or-tests", parallelWhere)
    addPath("scripts/native-architecture/verify-t24-parity.ts", "tool-or-tests", parallelWhere)
    addPath("scripts/native-architecture/t24-bindings.ts", "tool-or-tests", parallelWhere)
  }
  if (taskRow.id === "T00" || taskRow.id === "T26") addPath("docs/verification", "tool-or-tests", taskWhere)

  return { crates: [...ownedCrates].sort(), paths }
}

function scanBindingImports(workspace: TaskWorkspace, targetCrates: string[]): Array<{ path: string; imports: string[]; where: string }> {
  if (!targetCrates.length) return []
  const wsPrefix = workspace.inputs.policy.workspace.replace(/\/+$/, "")
  const identToCrate = new Map(targetCrates.map(c => [rustIdent(c), c]))
  const results: Array<{ path: string; imports: string[]; where: string }> = []
  const bindingFiles = [...workspace.files.keys()]
    .filter(f => /^apps\/desktop\/src\/bindings\/[^/]+\.rs$/.test(f))
    .sort()
  for (const file of bindingFiles) {
    const raw = workspace.files.get(file) ?? ""
    const found: string[] = []
    for (const [ident, crate] of identToCrate) {
      if (new RegExp(`\\b${ident}\\b`).test(raw)) found.push(crate)
    }
    if (found.length) {
      results.push({ path: `${wsPrefix}/${file}`, imports: found.sort(), where: `${wsPrefix}/${file}` })
    }
  }
  return results
}

function checkPortConsumersFast(workspace: TaskWorkspace, domainCrates: string[]): PortConsumerCheck[] {
  const domainSet = new Set(domainCrates)
  const targets = (workspace.inputs.moduleStandards.portTargets as PortTarget[]).filter(t => domainSet.has(portDefiner(t)))
  const checks: PortConsumerCheck[] = []
  for (const target of targets) {
    const [traitName, methodName] = target.symbol.split("::")
    const defName = portDefiner(target)
    const defPkg = workspace.packages.get(defName)
    const provPkg = workspace.packages.get(target.implementedBy ?? target.provider)
    let defined = false
    let definedAt: string | undefined
    const consumerAt: string[] = []
    const providerAt: string[] = []
    const traitRe = new RegExp(`\\btrait\\s+${traitName}\\b`)
    const implRe = new RegExp(`\\bimpl(?:<[^>]*>)?\\s+(?:[A-Za-z0-9_:]+::)?${traitName}\\b`)
    const callRe = methodName ? new RegExp(`\\.${methodName}\\s*\\(`) : new RegExp(`\\b${traitName}\\b`)

    const scanConsumerFiles = (files: string[]) => {
      for (const file of files) {
        const raw = workspace.files.get(file) ?? ""
        if (!raw.includes(methodName ?? traitName!)) continue
        const prodTokens = stripCfgTestTokens(lexRust(raw, file), file)
        for (let i = 0; i < prodTokens.length; i += 1) {
          const tok = prodTokens[i]!
          if (methodName) {
            if (tok.value === "." && prodTokens[i + 1]?.value === methodName && prodTokens[i + 2]?.value === "(") {
              consumerAt.push(`${file}:${lineOf(raw, tok.offset ?? 0)}`)
            }
          } else if (tok.value === traitName && prodTokens[i - 1]?.value !== "trait" && prodTokens[i - 1]?.value !== "for") {
            const prev = prodTokens[i - 1]?.value
            if (prev === "dyn" || prev === "impl" || prev === ":" || prev === "<") {
              consumerAt.push(`${file}:${lineOf(raw, tok.offset ?? 0)}`)
            }
          }
        }
      }
    }

    if (defPkg) {
      for (const file of defPkg.sourceFiles) {
        const raw = workspace.files.get(file) ?? ""
        if (!raw.includes(traitName!)) continue
        const prodTokens = stripCfgTestTokens(lexRust(raw, file), file)
        const prodText = prodTokens.map(t => t.value).join(" ")
        if (!defined && traitRe.test(prodText)) {
          defined = true
          const idx = prodTokens.findIndex((t, i) => t.value === "trait" && prodTokens[i + 1]?.value === traitName)
          const line = idx >= 0 ? lineOf(raw, prodTokens[idx]!.offset ?? 0) : 1
          definedAt = `${file}:${line}`
        }
      }
      scanConsumerFiles(defPkg.sourceFiles)
    }
    if (!consumerAt.length) {
      const desktop = workspace.packages.get("codepuppy-desktop")
      if (desktop) scanConsumerFiles(desktop.sourceFiles.filter(f => f.startsWith("apps/desktop/src/application/")))
      for (const extraName of [...new Set([...portConsumers(target), "codepuppy-storage", "codepuppy-platform"])]) {
        if (extraName === defName) continue
        const extraPkg = workspace.packages.get(extraName)
        if (extraPkg) scanConsumerFiles(extraPkg.sourceFiles)
      }
    }
    // Also check dependents (e.g. storage / platform / desktop) if consumer wasn't in defPkg or for cross-crate ports.
    if (provPkg) {
      for (const file of provPkg.sourceFiles) {
        const raw = workspace.files.get(file) ?? ""
        const prodTokens = stripCfgTestTokens(lexRust(raw, file), file)
        const prodText = prodTokens.map(t => t.value).join(" ")
        if (implRe.test(prodText)) {
          const idx = prodTokens.findIndex((t, i) => t.value === traitName && prodTokens[i + 1]?.value === "for")
          const line = idx >= 0 ? lineOf(raw, prodTokens[idx]!.offset ?? 0) : 1
          providerAt.push(`${file}:${line}`)
        }
      }
    }
    // Check desktop application/composition delegation impls if provider doesn't directly `impl Trait`.
    if (!providerAt.length) {
      const desktop = workspace.packages.get("codepuppy-desktop")
      if (desktop) {
        for (const file of desktop.sourceFiles) {
          const raw = workspace.files.get(file) ?? ""
          const prodTokens = stripCfgTestTokens(lexRust(raw, file), file)
          const prodText = prodTokens.map(t => t.value).join(" ")
          if (implRe.test(prodText)) {
            const idx = prodTokens.findIndex((t, i) => t.value === traitName && prodTokens[i + 1]?.value === "for")
            const line = idx >= 0 ? lineOf(raw, prodTokens[idx]!.offset ?? 0) : 1
            providerAt.push(`${file}:${line}`)
          }
        }
      }
    }
    void callRe
    checks.push({
      symbol: `${defName}::${target.symbol}`,
      domain: defName,
      provider: target.provider,
      defined,
      definedAt,
      consumerFound: consumerAt.length > 0,
      consumerAt: [...new Set(consumerAt)].slice(0, 6),
      providerFound: providerAt.length > 0,
      providerAt: [...new Set(providerAt)].slice(0, 4),
      where: `module-standards.json (${target.symbol})`,
    })
  }
  return checks
}

function collectVerificationRecords(
  workspace: TaskWorkspace,
  taskId: string,
  batches: string[],
): VerificationRecordSummary[] {
  const pages = new Map<string, string>()
  if (workspace.verificationPages) {
    for (const [k, v] of workspace.verificationPages) pages.set(k, v)
  } else if (workspace.repoRoot) {
    const dir = join(workspace.repoRoot, RECORDS)
    if (existsSync(dir)) {
      for (const entry of readdirSync(dir, { withFileTypes: true })) {
        if (!entry.name.startsWith("2026-12-")) continue
        const rel = entry.isDirectory() ? `${RECORDS}/${entry.name}/README.md` : `${RECORDS}/${entry.name}`
        const abs = join(workspace.repoRoot, rel)
        if (existsSync(abs)) pages.set(rel, readFileSync(abs, "utf8"))
      }
    }
  }
  const headShort = workspace.revision.replace(/\+worktree$/, "").slice(0, 10)
  const taskLower = taskId.toLowerCase()
  const batchLowers = batches.map(b => b.toLowerCase())
  const matched: VerificationRecordSummary[] = []
  for (const [path, text] of [...pages].sort(([a], [b]) => a.localeCompare(b))) {
    if (!isNative(text) || isReplaced(text)) continue
    const id = fieldOf(text, "id")
    const status = fieldOf(text, "status") || "active"
    const scope = fieldOf(text, "scope")
    const titleMatch = /^title:\s*"?([^"\n]+)"?/m.exec(text)
    const title = titleMatch ? titleMatch[1]!.trim() : path
    const hay = `${path} ${id} ${title}`.toLowerCase()
    const hitsTask = new RegExp(`\\b${taskLower}\\b`).test(hay)
    const hitsBatch = batchLowers.some(b => new RegExp(`\\b${b}\\b`).test(hay))
    if (!hitsTask && !hitsBatch) continue
    const commitMatch = /\b[a-z-]+@([0-9a-f]{7,40})\b/.exec(text)
    const commitMentioned = commitMatch?.[1]
    matched.push({
      path,
      id,
      title,
      scope,
      status,
      commitMentioned,
      matchesHead: commitMentioned ? headShort.startsWith(commitMentioned.slice(0, 7)) || commitMentioned.startsWith(headShort.slice(0, 7)) : undefined,
    })
  }
  return matched
}

function collectEffectiveAdrs(workspace: TaskWorkspace, taskId: string, crates: string[]): string[] {
  const candidates = new Set<string>(["ADR-059#runtime", "ADR-060#boundaries", "ADR-062#governance"])
  if (crates.some(c => c.startsWith("feature-") || c === "codepuppy-ui")) candidates.add("ADR-057#ui")
  if (["T04", "T06", "T07", "T12", "T23", "T25"].includes(taskId)) candidates.add("ADR-061#rust")
  if (["T07", "T12", "T25", "T26"].includes(taskId)) candidates.add("ADR-037#switch")
  if (["T00", "T04", "T06", "T11", "T16", "T24"].includes(taskId)) candidates.add("ADR-048#sovereignty")
  if (["T04", "T24"].includes(taskId)) candidates.add("ADR-063#entry")

  let valid: Set<string> | undefined = workspace.activeAdrs
  if (!valid && workspace.repoRoot) {
    const regPath = join(workspace.repoRoot, "docs/decisions/adr-registry.json")
    if (existsSync(regPath)) {
      const reg = JSON.parse(readFileSync(regPath, "utf8")) as {
        decisions: Record<string, { active_clauses: Record<string, { scope: string }> }>
      }
      valid = new Set<string>()
      for (const [id, dec] of Object.entries(reg.decisions)) {
        for (const [clause, info] of Object.entries(dec.active_clauses)) {
          if (info.scope === "native" || info.scope === "shared") valid.add(`${id}#${clause}`)
        }
      }
    }
  }
  return [...candidates].filter(k => !valid || valid.has(k)).sort()
}

function collectTaskTests(workspace: TaskWorkspace, crates: string[], capabilityIds: string[]): string[] {
  const commands = new Set<string>()
  for (const crate of crates) {
    const pkg = workspace.packages.get(crate)
    if (pkg?.hasUnitTests) commands.add(`cargo test -p ${crate} --lib`)
  }
  const desktop = workspace.packages.get("codepuppy-desktop")
  if (desktop) {
    const slugHints = new Set<string>()
    for (const c of crates) {
      slugHints.add(c.replace(/^(?:codepuppy|feature)-/, ""))
    }
    for (const cap of capabilityIds) {
      for (const part of cap.split(".")) slugHints.add(part)
    }
    // Always include relevant integration tests whose name matches crate/capability slug or core C5/G6/G7/G8 tests.
    const extraBySlug: Record<string, string[]> = {
      session: ["sending", "conversation_page", "conversation_engine", "kept_chats"],
      conversation: ["answers", "sending", "conversation_page", "conversation_engine", "kept_chats"],
      models: ["model_choice", "own_providers"],
      settings: ["settings_rows", "multi_window_settings"],
      account: ["wave1_account_routing", "account_usage"],
      permissions: ["wave1_engine_security", "project_trust"],
      workspace: ["native_files", "native_review", "native_terminal"],
      preview: ["native_web_views", "native_web_view_shell"],
      extensions: ["plugin_code", "engine_connectors", "real_installs"],
      automation: ["cloud_schedules"],
      cloud: ["cloud_tasks", "wallet_window"],
      engine: ["engine_on_demand", "conversation_engine"],
    }
    const wanted = new Set<string>()
    for (const slug of slugHints) {
      for (const t of extraBySlug[slug] ?? []) wanted.add(t)
    }
    for (const test of desktop.tests) {
      if (wanted.has(test.name) || [...slugHints].some(s => s.length >= 4 && test.name.includes(s))) {
        commands.add(`cargo test -p codepuppy-desktop --test ${test.name}`)
      }
    }
  }
  return [...commands].sort()
}

function normDispatchPath(raw: string, where: string): string {
  const cleaned = posix.normalize(raw.trim().replace(/\\/g, "/")).replace(/^\.\//, "").replace(/\/+$/, "")
  if (!cleaned || cleaned === "." || cleaned === ".." || cleaned.startsWith("../") || cleaned.startsWith("/")) {
    throw new TaskQueryError("malformed-dispatch", `invalid relative path "${raw}"`, where)
  }
  return cleaned
}

function revisionsMatch(workspaceRevision: string, recordRevision: string): boolean {
  const ws = workspaceRevision.replace(/\+worktree$/, "").trim()
  const rev = recordRevision.trim()
  if (!ws || !rev) return false
  if (ws === rev) return true
  if (rev.length >= 7 && (ws.startsWith(rev) || rev.startsWith(ws))) return true
  return false
}

function validateDispatchRecord(
  record: ActiveDispatchRecord,
  validTaskIds: Set<string>,
  workspaceRevision: string,
): void {
  const where = record?.source ?? "active-dispatch"
  if (!record || typeof record !== "object" || Array.isArray(record) || !Array.isArray(record.active)) {
    throw new TaskQueryError("malformed-dispatch", "dispatch record with active[] array", where)
  }
  if (record.revision !== undefined) {
    if (typeof record.revision !== "string" || !record.revision.trim()) {
      throw new TaskQueryError("malformed-dispatch", "non-empty dispatch revision", where)
    }
    if (!revisionsMatch(workspaceRevision, record.revision)) {
      throw new TaskQueryError(
        "stale-source",
        `dispatch revision ${record.revision} != workspace ${workspaceRevision}`,
        where,
      )
    }
  }
  for (let i = 0; i < record.active.length; i += 1) {
    const entry = record.active[i] as unknown
    if (!entry || typeof entry !== "object" || Array.isArray(entry)) {
      throw new TaskQueryError("malformed-dispatch", `active[${i}] object`, where)
    }
    const rec = entry as Record<string, unknown>
    if (typeof rec.task !== "string" || !rec.task.trim()) {
      throw new TaskQueryError("malformed-dispatch", `active[${i}].task string`, where)
    }
    const tid = rec.task.trim().toUpperCase()
    if (!validTaskIds.has(tid)) {
      throw new TaskQueryError("unknown-task", `active[${i}].task ${rec.task}`, `${where} (vs ${PLAN_SOURCE_REL})`)
    }
    for (const opt of ["writer", "branch", "revision", "where"] as const) {
      if (rec[opt] !== undefined && (typeof rec[opt] !== "string" || !(rec[opt] as string).trim())) {
        throw new TaskQueryError("malformed-dispatch", `active[${i}].${opt} non-empty string`, where)
      }
    }
    if (rec.paths !== undefined) {
      if (!Array.isArray(rec.paths) || rec.paths.some(p => typeof p !== "string" || !p.trim())) {
        throw new TaskQueryError("malformed-dispatch", `active[${i}].paths string[]`, where)
      }
    }
    if (typeof rec.revision === "string" && !revisionsMatch(workspaceRevision, rec.revision)) {
      throw new TaskQueryError(
        "stale-source",
        `active[${i}] (${tid}${rec.writer ? `/${rec.writer}` : ""}) revision ${rec.revision} != workspace ${workspaceRevision}`,
        typeof rec.where === "string" ? rec.where : where,
      )
    }
  }
  if (record.handoffs !== undefined) {
    if (!Array.isArray(record.handoffs)) {
      throw new TaskQueryError("malformed-dispatch", "handoffs[] array", where)
    }
    for (let i = 0; i < record.handoffs.length; i += 1) {
      const h = record.handoffs[i] as unknown
      if (!h || typeof h !== "object" || Array.isArray(h)) {
        throw new TaskQueryError("malformed-dispatch", `handoffs[${i}] object`, where)
      }
      const hr = h as Record<string, unknown>
      for (const req of ["path", "from", "to", "revision"] as const) {
        if (typeof hr[req] !== "string" || !(hr[req] as string).trim()) {
          throw new TaskQueryError("malformed-dispatch", `handoffs[${i}].${req} non-empty string`, where)
        }
      }
    }
  }
}

/** Main entry for `--task <T..>` dispatch query (I-42, I-43). */
export function analyzeTask(workspace: TaskWorkspace, query: string, options: TaskQueryOptions = {}): TaskImpact {
  const plan = options.planTables ?? workspace.inputs.planTables
  validatePlanTables(plan, options.expectedSnapshotCommit ?? workspace.inputs.snapshot)

  const normalized = query.trim().toUpperCase()
  const taskRow = plan.tables.tasks.find(t => t.id === normalized)
  if (!taskRow) {
    throw new TaskQueryError(
      "unknown-task",
      `task ${query}`,
      `${PLAN_SOURCE_REL} (table 任务与依赖, commit ${plan.commit.slice(0, 10)})`,
      `unknown task "${query}": not found in ${PLAN_SOURCE_REL} table 任务与依赖 (available: ${plan.tables.tasks.map(t => t.id).join(", ")})`,
    )
  }

  const wsPrefix = workspace.inputs.policy.workspace.replace(/\/+$/, "")
  const { crates, paths } = deriveTaskWriteScope(workspace, plan, taskRow)

  // Phases: C1..C6 batches + cohesion stages.
  const batches = plan.tables.batches
    .filter(b => b.tasks.includes(taskRow.id))
    .map(b => ({ id: b.id, prerequisites: b.prerequisites, where: `plan.md:${b.line}` }))
  const stages = plan.tables.cohesionPhases
    .filter(p => p.tasks.includes(taskRow.id))
    .map(p => ({ phase: p.phase, where: `plan.md:${p.line}` }))
  const batchIds = new Set(batches.map(b => b.id))
  const batchPrereqs = [...new Set(batches.flatMap(b => b.prerequisites))].sort()

  // EP & convergence rows matching this task across the 4 distinct roles (implementation, prerequisite, joint, reuse).
  const epRows = plan.tables.epMapping.filter(e => e.tasks.includes(taskRow.id))
  const epIds = [...new Set(epRows.flatMap(e => e.eps))].sort()
  const epOrder = epRows.filter(e => e.order && e.order !== "无").map(e => `${e.order} (plan.md:${e.line})`)
  const convMatches: Array<{ row: (typeof plan.tables.convergence)[number]; role: ConvergenceRole }> = []
  for (const row of plan.tables.convergence) {
    const roleLists: Array<[ConvergenceRole, string[]]> = [
      ["implementation", row.implementation ?? row.tasks],
      ["prerequisite", row.prerequisite ?? []],
      ["joint", row.joint ?? []],
      ["reuse", row.reuse ?? []],
    ]
    for (const [role, list] of roleLists) {
      if (list.includes(taskRow.id)) convMatches.push({ row, role })
    }
  }

  // Cross-bindings & handoffs (I-42 + module-index + dispatch handoffs).
  const ownPathSet = new Set(paths.map(p => p.path))
  const ownPathList = paths.map(p => p.path)
  const crossBindings = scanBindingImports(workspace, crates).filter(b => !ownPathSet.has(b.path))
  const handoffs: TaskImpact["shared_files"]["handoffs"] = []
  const seenHandoffs = new Set<string>()
  for (const { row, role: convRole } of convMatches) {
    if (convRole === "prerequisite") continue
    for (const bt of row.backticks) {
      if (!bt.endsWith(".rs") || bt.startsWith("tests/")) continue
      const fullPath = bt.startsWith("bindings/") || bt.startsWith("application/") || bt.startsWith("composition/")
        ? `${wsPrefix}/apps/desktop/src/${bt}`
        : bt
      const writerMatch = new RegExp(`([A-H])\\s*独写\\s*\`${bt.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}\``).exec(row.handoff)
      const writerNow = writerMatch ? writerMatch[1]! : row.owners[0] ?? "see-plan"
      const otherOwners = row.owners.filter(o => o !== writerNow && o !== "A")
      const writerNext = otherOwners.length ? otherOwners.join("、") : row.owners.filter(o => o !== writerNow).join("、") || taskRow.owners.join("、")
      const writesFile = ownPathList.some(p => pathsOverlap(p, fullPath))
      const isGiver = writesFile || taskRow.owners.includes(writerNow)
      const isConsumer = taskRow.owners.some(o => otherOwners.includes(o))
      if (!isGiver && !isConsumer) continue
      const key = `${fullPath}|${writerNow}|${writerNext}|plan.md:${row.line}`
      if (seenHandoffs.has(key)) continue
      seenHandoffs.add(key)
      handoffs.push({
        path: fullPath,
        writer_now: writerNow,
        writer_next: writerNext,
        writer: writerNow,
        consumer: writerNext,
        role: isGiver ? "giver" : "consumer",
        note: row.handoff,
        where: `plan.md:${row.line}`,
      })
    }
  }
  const hostShared = plan.notes.sharedPaths.map(rel => `${wsPrefix}/apps/desktop/src/${rel}`)

  // Static overlap against all other tasks in plan.md.
  const staticOverlaps: Array<{ task: string; paths: string[]; where: string }> = []
  const taskWriteCache = new Map<string, string[]>()
  taskWriteCache.set(taskRow.id, ownPathList)
  for (const other of plan.tables.tasks) {
    if (other.id === taskRow.id) continue
    const otherPaths = deriveTaskWriteScope(workspace, plan, other).paths.map(p => p.path)
    taskWriteCache.set(other.id, otherPaths)
    const overlapping = ownPathList.filter(mine => otherPaths.some(theirs => pathsOverlap(mine, theirs)))
    if (overlapping.length) {
      staticOverlaps.push({ task: other.id, paths: [...new Set(overlapping)].sort(), where: `plan.md:${other.line}` })
    }
  }

  // Active writers / dispatch conflict check — NEVER report "disjoint" without a real dispatch record!
  let activeWriters: ActiveWritersCheck
  if (options.activeDispatch) {
    const dispatch = options.activeDispatch
    const validTaskIds = new Set(plan.tables.tasks.map(t => t.id))
    validateDispatchRecord(dispatch, validTaskIds, workspace.revision)
    const dispatchWhere = dispatch.source ?? "active-dispatch"
    const derivedFallbacks: string[] = []
    type NormRec = {
      index: number
      task: string
      writer?: string
      branch?: string
      revision?: string
      paths: string[]
      pathSource: "dispatch-record" | "derived-fallback"
      where: string
    }
    const seenRecs = new Set<string>()
    const records: NormRec[] = []
    for (const [idx, entry] of dispatch.active.entries()) {
      const tid = entry.task.trim().toUpperCase()
      const hasPaths = Array.isArray(entry.paths) && entry.paths.length > 0
      const recPaths = hasPaths
        ? [...new Set(entry.paths!.map(p => normDispatchPath(p, entry.where ?? dispatchWhere)))].sort()
        : (taskWriteCache.get(tid) ?? []).map(p => normDispatchPath(p, dispatchWhere))
      const rev = entry.revision ?? dispatch.revision
      const sig = `${tid}|${entry.writer?.trim() ?? ""}|${entry.branch?.trim() ?? ""}|${rev?.trim() ?? ""}|${recPaths.join(",")}`
      if (seenRecs.has(sig)) continue
      seenRecs.add(sig)
      if (!hasPaths) derivedFallbacks.push(`${tid}${entry.writer ? `(${entry.writer})` : ""}: paths absent in dispatch record; filled from plan-derived scope`)
      records.push({ index: idx, task: tid, writer: entry.writer?.trim(), branch: entry.branch?.trim(), revision: rev?.trim(), paths: recPaths, pathSource: hasPaths ? "dispatch-record" : "derived-fallback", where: entry.where ?? dispatchWhere })
    }
    const normHandoffs = (dispatch.handoffs ?? []).map(h => ({
      ...h,
      path: normDispatchPath(h.path, h.where ?? dispatchWhere),
      from: h.from.trim(),
      to: h.to.trim(),
      revision: h.revision.trim(),
    }))
    const mineRecords = records.filter(r => r.task === taskRow.id)
    const resolveParty = (party: string): NormRec | undefined => {
      const byWriter = records.filter(r => r.writer === party)
      if (byWriter.length === 1) return byWriter[0]
      if (byWriter.length > 1) return undefined
      const byTask = records.filter(r => r.task === party.toUpperCase())
      return byTask.length === 1 ? byTask[0] : undefined
    }
    const handoffCovers = (h: ActiveHandoffRecord, ov: string, a: NormRec, b: NormRec) => {
      if (ov !== h.path && !ov.startsWith(h.path + "/")) return false
      if (!revisionsMatch(workspace.revision, h.revision)) return false
      if (a.revision && !revisionsMatch(a.revision, h.revision)) return false
      if (b.revision && !revisionsMatch(b.revision, h.revision)) return false
      const fromRec = resolveParty(h.from)
      const toRec = resolveParty(h.to)
      return !!fromRec && !!toRec && ((fromRec === a && toRec === b) || (fromRec === b && toRec === a))
    }

    for (const h of normHandoffs) {
      const fromRec = resolveParty(h.from)
      const toRec = resolveParty(h.to)
      const isGiver = !!fromRec && mineRecords.includes(fromRec)
      const isTaker = !!toRec && mineRecords.includes(toRec)
      const touchesPath = mineRecords.some(m => m.paths.some(p => pathsOverlap(p, h.path)))
      if (!isGiver && !isTaker && !touchesPath) continue
      const key = `${h.path}|${h.from}|${h.to}|${h.revision}`
      if (seenHandoffs.has(key)) continue
      seenHandoffs.add(key)
      handoffs.push({ path: h.path, writer_now: h.from, writer_next: h.to, writer: h.from, consumer: h.to, role: isGiver ? "giver" : isTaker ? "taker" : "consumer", revision: h.revision, note: `dispatch handoff ${h.from} -> ${h.to} @ ${h.revision}`, where: h.where ?? dispatchWhere })
    }

    if (mineRecords.length === 0) {
      activeWriters = {
        status: "not-checked",
        checked: [],
        conflicts: [],
        missing: `task ${taskRow.id} has no record in ${dispatchWhere}; active writers not checked`,
        where: dispatchWhere,
      }
    } else {
      const conflicts: ActiveConflictRecord[] = []
      const handoffsApplied: NonNullable<ActiveWritersCheck["handoffs_applied"]> = []
      const appliedKeys = new Set<string>()
      const checkedSet = new Set<string>()
      const seenPairs = new Set<string>()
      for (const mine of mineRecords) {
        for (const peer of records) {
          if (peer.index === mine.index) continue
          const pairKey = peer.task === taskRow.id
            ? `${Math.min(mine.index, peer.index)}:${Math.max(mine.index, peer.index)}`
            : `${mine.index}:${peer.index}`
          if (seenPairs.has(pairKey)) continue
          seenPairs.add(pairKey)
          checkedSet.add(peer.writer ? `${peer.task}(${peer.writer})` : peer.task)
          const unhandedHits = new Set<string>()
          for (const mp of mine.paths) {
            for (const pp of peer.paths) {
              if (!pathsOverlap(mp, pp)) continue
              const hit = mp.length >= pp.length ? mp : pp
              const matchedHandoff = normHandoffs.find(h => handoffCovers(h, hit, mine, peer))
              if (matchedHandoff) {
                const hk = `${matchedHandoff.path}|${matchedHandoff.from}|${matchedHandoff.to}|${matchedHandoff.revision}`
                if (!appliedKeys.has(hk)) {
                  appliedKeys.add(hk)
                  handoffsApplied.push({ path: matchedHandoff.path, from: matchedHandoff.from, to: matchedHandoff.to, revision: matchedHandoff.revision, where: matchedHandoff.where ?? dispatchWhere })
                }
              } else {
                unhandedHits.add(hit)
              }
            }
          }
          if (unhandedHits.size) {
            conflicts.push({
              task: peer.task,
              ...(peer.writer ? { writer: peer.writer } : {}),
              ...(peer.branch ? { branch: peer.branch } : {}),
              ...(peer.revision ? { revision: peer.revision } : {}),
              ...(mine.writer ? { against_writer: mine.writer } : {}),
              ...(mine.branch ? { against_branch: mine.branch } : {}),
              ...(mine.revision ? { against_revision: mine.revision } : {}),
              paths: [...unhandedHits].sort(),
              path_source: mine.pathSource === "derived-fallback" || peer.pathSource === "derived-fallback" ? "derived-fallback" : "dispatch-record",
              where: peer.where,
            })
          }
        }
      }
      activeWriters = {
        status: conflicts.length ? "conflict" : "disjoint",
        checked: [...checkedSet].sort(),
        conflicts,
        ...(handoffsApplied.length ? { handoffs_applied: handoffsApplied } : {}),
        ...(derivedFallbacks.length ? { derived_fallbacks: derivedFallbacks } : {}),
        where: dispatchWhere,
      }
    }
  } else if (options.activeTasks && options.activeTasks.length > 0) {
    const conflicts: ActiveConflictRecord[] = []
    const checked: string[] = []
    for (const rawId of options.activeTasks) {
      const peerId = rawId.trim().toUpperCase()
      if (!peerId || peerId === taskRow.id) continue
      const peerRow = plan.tables.tasks.find(t => t.id === peerId)
      if (!peerRow) {
        throw new TaskQueryError(
          "unknown-task",
          `active peer task ${rawId}`,
          `${PLAN_SOURCE_REL} (table 任务与依赖)`,
        )
      }
      checked.push(peerId)
      const peerPaths = taskWriteCache.get(peerId) ?? deriveTaskWriteScope(workspace, plan, peerRow).paths.map(p => p.path)
      const hits = new Set<string>()
      for (const mine of ownPathList) {
        for (const theirs of peerPaths) {
          if (pathsOverlap(mine, theirs)) hits.add(mine.length >= theirs.length ? mine : theirs)
        }
      }
      if (hits.size) {
        conflicts.push({
          task: peerId,
          writer: peerRow.owners.join("、"),
          paths: [...hits].sort(),
          path_source: "derived-fallback",
          where: `plan.md:${peerRow.line}`,
        })
      }
    }
    // Without a live dispatch record, active writers were NOT checked: report `static-only`, never `disjoint`.
    activeWriters = {
      status: "static-only",
      checked: checked.sort(),
      conflicts,
      missing: "in-flight dispatch record (--dispatch <json>); --active-tasks only compares plan-derived static scopes",
      where: `plan.md:${plan.notes.disciplineLine} (static-only via --active-tasks)`,
    }
  } else {
    activeWriters = {
      status: "not-checked",
      checked: [],
      conflicts: [],
      missing: "in-flight dispatch/writers record (pass --dispatch <json>)",
      where: `plan.md:${plan.notes.disciplineLine}, design.md §4.12`,
    }
  }

  // Downstream tasks waiting on this task.
  const awaitedBy = plan.tables.tasks
    .filter(t => t.start.includes(taskRow.id) || t.join.includes(taskRow.id))
    .map(t => `${t.id}(${t.start.includes(taskRow.id) ? "start" : "join"})`)

  // Applicable gates separated into the 5 buckets required by design §4.12 & AC2.
  const directSampleGates = plan.tables.sampleGates
    .filter(g => g.tasks.includes(taskRow.id))
    .map(g => ({ gate: g.gate, role: "direct" as const, where: `plan.md:${g.line}` }))
  const sampleGates = directSampleGates.length
    ? directSampleGates
    : taskRow.start.includes("T05")
      ? plan.tables.sampleGates.map(g => ({ gate: g.gate, role: "inherited-via-T05" as const, where: `plan.md:${g.line}` }))
      : []

  const nowBatchIds = new Set([...batchIds].filter(b => b !== "C6"))
  const nowGates = plan.tables.gateBatches
    .filter(g => g.batches.some(b => nowBatchIds.has(b)))
    .map(g => ({ gate: g.gate, batches: g.batches, summary: g.summary, where: `plan.md:${g.line}` }))
  const candidateGates = plan.tables.gateBatches
    .filter(g => g.batches.includes("C6") && (batchIds.has("C6") || g.gate === "G10" || (g.gate === "G9" && ["T06", "T07", "T11", "T12", "T23", "T24", "T25"].includes(taskRow.id))))
    .map(g => ({ gate: g.gate, batches: g.batches, summary: g.summary, where: `plan.md:${g.line}` }))

  // Evidence: contracts, capabilities, ports, verification records, ADRs, tests.
  const writersMap = workspace.inputs.policy.writers as Record<string, string>
  const fileExists = (relPath: string) =>
    workspace.repoFileExists ? workspace.repoFileExists(relPath) : workspace.repoRoot ? existsSync(join(workspace.repoRoot, relPath)) : true

  const contracts = Object.entries(workspace.inputs.contracts)
    .filter(([, row]) => row.tasks?.includes(taskRow.id))
    .map(([name, row]) => ({
      name,
      writer: row.writer,
      ownerCrate: writersMap[row.writer] ?? "unknown",
      test: row.test ?? "",
      testExists: row.test ? fileExists(row.test) : false,
      source: row.source,
    }))

  const domainCrates = crates.filter(c => workspace.inputs.policy.layers.domain.includes(c))
  const capabilities = workspace.inputs.capabilityWiring.capabilities
    .filter(cap => crates.includes(cap.domain) || (domainCrates.length === 0 && crates.includes(cap.feature)))
    .map(cap => ({ id: cap.id, actions: cap.actions, criteria: cap.criteria }))

  const portChecks = checkPortConsumersFast(workspace, domainCrates)
  const verificationRecords = collectVerificationRecords(workspace, taskRow.id, [...batchIds])
  const effectiveAdrs = collectEffectiveAdrs(workspace, taskRow.id, crates)
  const tests = collectTaskTests(workspace, crates, capabilities.map(c => c.id))
  const acProofRows = plan.tables.acProof.filter(a => taskRow.ac.includes(a.ac))
  const acLayers = [...new Set(acProofRows.flatMap(a => a.layers))].sort()

  const nowCommands = [
    ...tests,
    ...(taskRow.id === "T04" ? ["bun scripts/native-architecture/check.ts", "bun test --cwd scripts/native-architecture gates.fast.test.ts --timeout 60000"] : []),
    ...(taskRow.id === "T24" ? ["bun scripts/native-architecture/check.ts"] : []),
  ]

  // Gaps — missing evidence is ALWAYS a gap, NEVER a pass!
  const gaps: TaskGap[] = []
  if (activeWriters.status === "not-checked" || activeWriters.status === "static-only") {
    gaps.push({
      kind: "active-writers-not-checked",
      missing: activeWriters.missing!,
      where: activeWriters.where,
      detail: activeWriters.status === "static-only"
        ? "active writers were NOT checked (--active-tasks only compares static plan scopes; pass --dispatch <json>)"
        : "in-flight write conflicts were not checked because no active dispatch record was provided",
    })
  }
  if (activeWriters.conflicts.length > 0) {
    for (const c of activeWriters.conflicts) {
      gaps.push({
        kind: "write-conflict",
        missing: `exclusive writer for ${c.paths.join(", ")}`,
        where: c.where,
        detail: `${taskRow.id}${c.against_writer ? ` (${c.against_writer})` : ""} overlaps ${activeWriters.status === "static-only" ? "static " : "active "}${c.task}${c.writer ? ` (${c.writer})` : ""} on ${c.paths.join(", ")}`,
      })
    }
  }
  for (const crate of crates) {
    if (!workspace.packages.has(crate)) {
      gaps.push({
        kind: "crate-missing",
        missing: `crate ${crate}`,
        where: `${wsPrefix}/Cargo.toml`,
        detail: `${taskRow.id} references ${crate} in plan.md:${taskRow.line}, but it is absent from workspace Cargo manifests`,
      })
    }
  }
  for (const port of portChecks) {
    if (!port.defined) {
      gaps.push({
        kind: "port-definition-missing",
        missing: `trait definition ${port.symbol}`,
        where: port.where,
        detail: `cannot locate production trait definition for ${port.symbol} in ${port.domain}`,
      })
    } else if (!port.consumerFound) {
      gaps.push({
        kind: "consumer-not-found",
        missing: `production consumer of ${port.symbol}`,
        where: `${port.where} (${port.definedAt ?? port.domain})`,
        detail: `cannot locate a production consumer calling/using ${port.symbol} in ${port.domain}`,
      })
    }
    if (!port.providerFound) {
      gaps.push({
        kind: "provider-not-found",
        missing: `production provider/impl of ${port.symbol}`,
        where: `${port.where} (expected ${port.provider})`,
        detail: `cannot locate production impl for ${port.symbol} in ${port.provider} or apps/desktop`,
      })
    }
  }
  for (const c of contracts) {
    if (c.test && !c.testExists) {
      gaps.push({
        kind: "contract-test-missing",
        missing: c.test,
        where: `contracts.json (${c.name})`,
        detail: `declared contract test ${c.test} for ${c.name} is missing on disk`,
      })
    }
  }
  const hasDedicatedReceipt = verificationRecords.some(r => new RegExp(`\\b${taskRow.id.toLowerCase()}\\b`).test(`${r.path} ${r.id} ${r.title}`.toLowerCase()))
  if (!hasDedicatedReceipt) {
    gaps.push({
      kind: "evidence-missing",
      missing: `active native verification receipt for ${taskRow.id}`,
      where: `${RECORDS}/ (plan.md:${taskRow.line})`,
      detail: verificationRecords.length
        ? `only batch-level receipts exist (${verificationRecords.map(r => r.path).join(", ")}); no standalone ${taskRow.id} receipt for current HEAD`
        : `no active native verification receipt found for ${taskRow.id} in ${RECORDS}/`,
    })
  }
  for (const rec of verificationRecords) {
    if (rec.commitMentioned && rec.matchesHead === false) {
      gaps.push({
        kind: "evidence-stale",
        missing: `receipt re-verified on ${workspace.revision}`,
        where: rec.path,
        detail: `${rec.path} cites @${rec.commitMentioned}, older than workspace ${workspace.revision}`,
      })
    }
  }
  if (taskRow.join.length) {
    gaps.push({
      kind: "joint-test-pending",
      missing: `joint-test evidence with ${taskRow.join.join(", ")}`,
      where: `plan.md:${taskRow.line}`,
      detail: `${taskRow.id} requires joint verification with ${taskRow.join.join(", ")} before closing`,
    })
  }
  if (candidateGates.length || acLayers.includes("R")) {
    gaps.push({
      kind: "candidate-pending",
      missing: `candidate-bound proof (${candidateGates.map(g => g.gate).join(", ") || "R"} / T25 / Windows-x64)`,
      where: `plan.md:${plan.notes.continuousGatesLine}`,
      detail: `candidate package acceptance (G10 / T25, macOS-arm64 & Windows-x64) remains required before release readiness`,
    })
  }

  return {
    query,
    revision: {
      snapshot: plan.commit,
      planSource: plan.source,
      planSha256: plan.sourceSha256,
      workspace: workspace.revision,
      where: "scripts/native-architecture/baseline/source.lock.json, scripts/native-architecture/baseline/plan-tables.json",
    },
    task: {
      id: taskRow.id,
      title: taskRow.title,
      ac: taskRow.ac,
      ep: epIds,
      convergence: convMatches.map(({ row, role }) => ({ id: row.id, role, where: `plan.md:${row.line}` })),
      where: `plan.md:${taskRow.line}`,
    },
    phase: {
      batches,
      stages,
      where: [...batches.map(b => b.where), ...stages.map(s => s.where)].join(", ") || `plan.md:${taskRow.line}`,
    },
    prerequisites: {
      start: taskRow.start,
      joint_test: taskRow.join,
      batch_prerequisites: batchPrereqs,
      ep_order: epOrder,
      where: `plan.md:${taskRow.line}` + (batches.length ? `, ${batches.map(b => b.where).join(", ")}` : ""),
    },
    owner: {
      primary: taskRow.owners,
      convergence_owners: convMatches.map(({ row, role }) => ({ id: row.id, role, owners: row.owners, where: `plan.md:${row.line}` })),
      crates,
      where: `plan.md:${taskRow.line}` + (convMatches.length ? `, ${[...new Set(convMatches.map(m => `plan.md:${m.row.line}`))].join(", ")}` : ""),
    },
    write_paths: {
      paths,
      where: `plan.md:${taskRow.line}, ${wsPrefix}/Cargo.toml, module-index`,
    },
    shared_files: {
      handoffs,
      cross_bindings: crossBindings,
      host_shared: hostShared,
      static_overlaps: staticOverlaps,
      active_writers: activeWriters,
      where: `plan.md:${plan.notes.disciplineLine}, plan.md:${plan.notes.conflictLine}, module-index`,
    },
    integrator: {
      shared_host: "A (共享宿主、装配根与运行时入口)",
      manifest_and_gates: "架构负责人 (根清单、锁文件、模块图与门禁入口)",
      downstream_integration: awaitedBy,
      where: `plan.md:${plan.notes.disciplineLine}, plan.md:${plan.notes.conflictLine}`,
    },
    applicable_gates: {
      sample_gates: sampleGates,
      now_checks: { gates: nowGates, commands: nowCommands },
      later_joint_tests: {
        wait_on: taskRow.join,
        awaited_by: awaitedBy,
        ac_layers: acLayers,
        where: `plan.md:${taskRow.line}`,
      },
      waits_for_candidate: {
        gates: candidateGates,
        tasks: ["T25", "T26"].filter(t => t !== taskRow.id),
        where: candidateGates.map(g => g.where).join(", ") || `plan.md:${plan.notes.continuousGatesLine}`,
      },
      always_hold: {
        gates: ["G1", "G2", "G3", "G4", "G5", "G11", "G12"],
        command: "bin/check --static",
        where: `plan.md:${plan.notes.continuousGatesLine}`,
      },
      where: `plan.md:${plan.notes.continuousGatesLine}`,
    },
    evidence: {
      contracts,
      ports: portChecks,
      capabilities,
      verification_records: verificationRecords,
      effective_adrs: effectiveAdrs,
      tests,
      where: "contracts.json, module-standards.json, capability-wiring.json, docs/verification/, docs/decisions/adr-registry.json",
    },
    gaps,
  }
}

export function compactTask(result: TaskImpact, workspace?: string) {
  const fullQuery = ["bun", "scripts/native-architecture/impact.ts", "--task", result.task.id, ...(workspace ? ["--workspace", workspace] : [])]
  const writePaths = result.write_paths.paths.map(p => p.path)
  const touchesOwn = (p: string) => writePaths.some(w => pathsOverlap(w, p))
  const ownCrossBindings = result.shared_files.cross_bindings.filter(b => touchesOwn(b.path))
  const ownHostShared = result.shared_files.host_shared.filter(touchesOwn)
  const ownGapKinds = new Set<TaskGap["kind"]>(["active-writers-not-checked", "write-conflict", "consumer-not-found", "provider-not-found", "port-definition-missing", "crate-missing", "contract-test-missing", "evidence-missing"])
  const ownGaps = result.gaps.filter(g => ownGapKinds.has(g.kind))
  const { handoffs_applied: applied, ...awRest } = result.shared_files.active_writers
  const out = {
    revision: { snapshot: result.revision.snapshot.slice(0, 12), plan: `${PLAN_SOURCE_REL}@${result.revision.planSha256.slice(0, 10)}`, workspace: result.revision.workspace, where: result.revision.where },
    task: { id: result.task.id, title: result.task.title, ac: result.task.ac, ep: result.task.ep, convergence: result.task.convergence.map(c => `${c.id}[${c.role}]@${c.where}`), where: result.task.where },
    phase: { batches: result.phase.batches.map(b => `${b.id}@${b.where}`), stages: result.phase.stages.map(s => `${s.phase}@${s.where}`) },
    prerequisites: { start: result.prerequisites.start, joint_test: result.prerequisites.joint_test, batch: result.prerequisites.batch_prerequisites, where: result.prerequisites.where },
    owner: { primary: result.owner.primary, crates: result.owner.crates, convergence: result.owner.convergence_owners.map(c => `${c.id}[${c.role}]:${c.owners.join(",")}`), where: result.owner.where },
    write_paths: { paths: result.write_paths.paths.map(p => `${p.path}[${p.kind}]`), where: result.write_paths.where },
    shared_files: {
      handoffs: result.shared_files.handoffs.map(h => ({ path: h.path, writer_now: h.writer_now, writer_next: h.writer_next, ...(h.revision ? { revision: h.revision } : {}), where: h.where })),
      cross_bindings: { in_scope: ownCrossBindings.map(b => b.path), outside_scope: result.shared_files.cross_bindings.length - ownCrossBindings.length },
      host_shared: { in_scope: ownHostShared, outside_scope: result.shared_files.host_shared.length - ownHostShared.length },
      static_overlaps: result.shared_files.static_overlaps.map(o => `${o.task}:${o.paths.join(",")}`),
      active_writers: { ...awRest, ...(applied?.length ? { handoffs_applied_count: applied.length } : {}) },
      where: result.shared_files.where,
    },
    integrator: result.integrator,
    applicable_gates: {
      sample: result.applicable_gates.sample_gates.map(g => `${g.gate}[${g.role}]@${g.where}`),
      now: { gates: result.applicable_gates.now_checks.gates.map(g => `${g.gate}(${g.batches.join(",")})@${g.where}`), commands: result.applicable_gates.now_checks.commands },
      later_joint: { wait_on: result.applicable_gates.later_joint_tests.wait_on, awaited_by: result.applicable_gates.later_joint_tests.awaited_by, layers: result.applicable_gates.later_joint_tests.ac_layers },
      waits_candidate: { gates: result.applicable_gates.waits_for_candidate.gates.map(g => `${g.gate}@${g.where}`), tasks: result.applicable_gates.waits_for_candidate.tasks },
      always_hold: result.applicable_gates.always_hold,
    },
    evidence: {
      contracts: result.evidence.contracts.map(c => `${c.name}(${c.ownerCrate},test:${c.testExists ? "ok" : "MISSING"})`) as string[] | number,
      ports: result.evidence.ports.map(p => `${p.symbol}[def:${p.defined},cons:${p.consumerFound ? p.consumerAt.length : 0},prov:${p.providerFound ? p.providerAt.length : 0}]`) as string[] | number,
      capabilities: result.evidence.capabilities.map(c => c.id),
      receipts: result.evidence.verification_records.map(r => `${r.path}(${r.commitMentioned ?? "no-sha"})`) as string[] | number,
      adrs: result.evidence.effective_adrs as string[] | number,
      where: result.evidence.where,
    },
    gaps: { in_scope: ownGaps.map(g => `${g.kind}: ${g.missing} @ ${g.where}`) as string[] | number, other: result.gaps.length - ownGaps.length },
    fullQuery,
  }
  const realLen = () => {
    const sf = out.shared_files
    const inner = Object.entries(sf).map(([k, v]) => k === "handoffs" && sf.handoffs.length ? `    "handoffs": [\n${sf.handoffs.map(h => `      ${JSON.stringify(h)}`).join(",\n")}\n    ]` : `    ${JSON.stringify(k)}: ${JSON.stringify(v)}`)
    return ("{\n" + Object.entries(out).map(([k, v]) => k === "shared_files" && sf.handoffs.length ? `  "shared_files": {\n${inner.join(",\n")}\n  }` : `  ${JSON.stringify(k)}: ${JSON.stringify(v)}`).join(",\n") + "\n}").length
  }
  const trims: Array<() => void> = [
    () => { out.evidence.adrs = result.evidence.effective_adrs.length },
    () => { out.evidence.receipts = result.evidence.verification_records.length },
    () => { out.evidence.contracts = result.evidence.contracts.length },
    () => { out.evidence.ports = result.evidence.ports.length },
    () => { out.applicable_gates.now.commands = [`(${result.applicable_gates.now_checks.commands.length} commands; see fullQuery)`] },
    () => { out.shared_files.static_overlaps = [`(${result.shared_files.static_overlaps.length} overlaps; see fullQuery)`] },
    () => { out.gaps.in_scope = ownGaps.length },
  ]
  for (const trim of trims) { if (realLen() <= 5900) break; trim() }
  return out
}
