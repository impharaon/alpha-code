// Automatic impact analysis (design §6.8, module-standards.json `derivedViews`, architecture spec AC-15/20/22).
// Every view is derived on demand from the inputs that build and govern the code: the Cargo manifests (cross-checked
// with `cargo metadata --no-deps` when cargo is available), the Rust sources (definitions, imports, impls, calls),
// architecture.json, contracts.json, module-standards.json and capability-wiring.json. Nothing here is a hand-kept
// consumer list: a new consumer in source shows up immediately, and the registry targets are shown next to what
// the code actually does, with the differences listed rather than hidden.
import assert from "node:assert/strict"
import { execFileSync, spawnSync } from "node:child_process"
import { existsSync, readFileSync } from "node:fs"
import { join, posix, resolve } from "node:path"
import type capabilityWiringBaseline from "./baseline/capability-wiring.json"
import { type ModuleStandards, portConsumers, portDefiner, type PortTarget } from "./foundation"
import { rustIdent } from "./g5"
import { lexRust, type Policy, readWorkspaceSources, type RustToken, stripCfgTestTokens } from "./rules"
import {
  crateSurface,
  type Decl,
  type ModuleNode,
  type RustItem,
  fileReferences,
  isTestOnlyFile,
  lineOf,
  loadCrate,
  parseItems,
  pathResolver,
  type Reference,
  walkModules,
} from "./rust-items"
import {
  type AnswerStatus,
  analyzePortDetails,
  type ConsumerCall,
  type DelegatedProvider,
  type FinalWriteTarget,
  type ImplDelegation,
  type ImplMode,
  type SecondWriterConflict,
  type UnknownFinding,
  type UsageKind,
  type WiringSite,
} from "./port-analysis"
import { directory, planSnapshotName, verifySnapshot } from "./snapshot"
import { TaskQueryError, type PlanTablesSnapshot } from "./plan-tables"
import {
  type ActiveDispatchRecord,
  analyzeTask,
  buildTaskWorkspace,
  compactTask,
  type TaskImpact,
  type TaskInputs,
  type TaskQueryOptions,
  type TaskWorkspace,
} from "./task-impact"

export {
  analyzeTask,
  buildTaskWorkspace,
  compactTask,
  TaskQueryError,
  type ActiveDispatchRecord,
  type PlanTablesSnapshot,
  type TaskImpact,
  type TaskInputs,
  type TaskQueryOptions,
  type TaskWorkspace,
}

type DependencyKind = "normal" | "dev" | "build"
export type ImpactInputs = {
  policy: Policy
  contracts: Record<string, { writer: string; source?: string; test?: string; tasks?: string[] }>
  moduleStandards: ModuleStandards
  capabilityWiring: typeof capabilityWiringBaseline
  snapshot: string
}
export type PackageModel = {
  name: string
  ident: string
  dir: string
  layer: string | undefined
  dependencies: Array<{ name: string; kind: DependencyKind; local: boolean }>
  /** Integration test targets: `[[test]]` entries plus auto-discovered `tests/*.rs`. */
  tests: Array<{ name: string; file: string }>
  hasUnitTests: boolean
  sourceFiles: string[]
  prodRoots: ModuleNode[]
  surface: Map<string, Decl>
}
export type WorkspaceModel = {
  files: Map<string, string>
  packages: Map<string, PackageModel>
  revision: string
  inputs: ImpactInputs
  refs: (file: string) => FileRefs
  /** Files of a test target (root plus loaded modules), memoized. */
  closure: (file: string) => string[]
  /** Production tokens and top-level items of a source file, memoized. */
  prodItems: (file: string) => { tokens: RustToken[]; items: RustItem[] }
}
type FileRefs = { refs: Reference[]; prodOffsets: Set<number> | "all" | "none" }
type Location = { file: string; line: number }

const repoRoot = resolve(import.meta.dir, "../..")

export async function loadInputs(dir = directory): Promise<ImpactInputs> {
  const snapshot = verifySnapshot(dir)
  const read = (name: string) => Bun.file(join(dir, name)).json()
  return {
    policy: await read("architecture.json"),
    contracts: (await read("contracts.json")).contracts,
    moduleStandards: await read("module-standards.json"),
    capabilityWiring: await read("capability-wiring.json"),
    snapshot,
  }
}

export async function loadTaskInputs(dir = directory): Promise<TaskInputs> {
  let snapshot: string
  try {
    snapshot = verifySnapshot(dir)
  } catch (err) {
    const detail = err instanceof Error ? err.message : String(err)
    throw new TaskQueryError("stale-source", detail, join(dir, "source.lock.json"), detail)
  }
  const read = (name: string) => Bun.file(join(dir, name)).json()
  return {
    policy: await read("architecture.json"),
    contracts: (await read("contracts.json")).contracts,
    moduleStandards: await read("module-standards.json"),
    capabilityWiring: await read("capability-wiring.json"),
    rustWorkspaces: await read("rust-workspaces.json"),
    planTables: await read(planSnapshotName),
    snapshot,
  }
}

function layerOf(policy: Policy, name: string) {
  for (const [layer, names] of Object.entries(policy.layers) as Array<[string, string[]]>) if (names.includes(name)) return layer
  return undefined
}

type RawManifest = {
  package?: { name?: string; autotests?: boolean }
  workspace?: { dependencies?: Record<string, string | { package?: string; path?: string }> }
  test?: Array<{ name?: string; path?: string }>
  target?: Record<string, Record<string, Record<string, unknown>>>
} & Record<string, unknown>

const models = new WeakMap<Map<string, string>, Map<string, WorkspaceModel>>()
const inputIds = new WeakMap<ImpactInputs, number>()
let nextInputId = 0

/** Builds the package graph, test targets and public surfaces from the same files cargo reads. The model is
 *  memoized per file map, so treat a map as immutable once a model was built from it. */
export function buildWorkspaceModel(files: Map<string, string>, inputs: ImpactInputs, revision = "in-memory"): WorkspaceModel {
  if (!inputIds.has(inputs)) inputIds.set(inputs, (nextInputId += 1))
  const key = inputIds.get(inputs) + "\0" + revision
  const known = models.get(files) ?? new Map<string, WorkspaceModel>()
  models.set(files, known)
  const cached = known.get(key)
  if (cached) return cached
  const model = deriveWorkspaceModel(files, inputs, revision)
  known.set(key, model)
  return model
}

function deriveWorkspaceModel(files: Map<string, string>, inputs: ImpactInputs, revision: string): WorkspaceModel {
  const manifests = new Map<string, RawManifest>()
  const ordered = [...files].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
  for (const [file, raw] of ordered) if (file === "Cargo.toml" || file.endsWith("/Cargo.toml")) manifests.set(file, Bun.TOML.parse(raw) as RawManifest)
  const rootDeps = manifests.get("Cargo.toml")?.workspace?.dependencies ?? {}
  const memberNames = new Set([...manifests.values()].map(manifest => manifest.package?.name).filter(Boolean) as string[])
  const packages = new Map<string, PackageModel>()
  for (const [file, manifest] of manifests) {
    const name = manifest.package?.name
    if (!name || file === "Cargo.toml") continue
    const dir = posix.dirname(file)
    const dependencies: PackageModel["dependencies"] = []
    const groups = [manifest, ...Object.values(manifest.target ?? {})] as Array<Record<string, unknown>>
    for (const group of groups) {
      for (const [table, kind] of [["dependencies", "normal"], ["dev-dependencies", "dev"], ["build-dependencies", "build"]] as const) {
        for (const [alias, spec] of Object.entries((group[table] ?? {}) as Record<string, unknown>)) {
          const inherited = typeof spec === "object" && spec !== null && (spec as { workspace?: boolean }).workspace
          const declared = inherited ? rootDeps[alias] : spec
          const target = typeof declared === "object" && declared !== null ? (declared as { package?: string }).package ?? alias : alias
          dependencies.push({ name: target, kind, local: memberNames.has(target) })
        }
      }
    }
    const tests = (manifest.test ?? []).filter(entry => entry.name && entry.path)
      .map(entry => ({ name: entry.name!, file: posix.normalize(posix.join(dir, entry.path!)) }))
    if (manifest.package?.autotests !== false) {
      for (const [source] of ordered) {
        const match = source.startsWith(dir + "/tests/") && /^[^/]+\.rs$/.exec(source.slice(dir.length + 7))
        if (match && !tests.some(test => test.file === source)) tests.push({ name: match[0].replace(/\.rs$/, ""), file: source })
      }
    }
    const sourceFiles = ordered.map(([source]) => source).filter(source => source.endsWith(".rs") && source.startsWith(dir + "/src/"))
    const hasUnitTests = sourceFiles.some(source => /#\[\s*(?:[a-z_]+::)*test\s*\]/.test(files.get(source) ?? ""))
    const prodRoots = [dir + "/src/lib.rs", dir + "/src/main.rs"]
      .filter(entry => files.has(entry))
      .map(entry => loadCrate(files, entry, { stripTests: true }))
    const surface = prodRoots[0] ? crateSurface(prodRoots[0]) : new Map<string, Decl>()
    packages.set(name, { name, ident: rustIdent(name), dir, layer: layerOf(inputs.policy, name), dependencies, tests, hasUnitTests, sourceFiles, prodRoots, surface })
  }
  // Test modules and test targets are kept: their imports are references too, told apart later by `prodOffsets`.
  const resolve = pathResolver([...packages.values()].flatMap(pkg => {
    const roots = (entries: string[]) => entries.filter(entry => files.has(entry)).map(entry => loadCrate(files, entry, { stripTests: false }))
    return [{ ident: pkg.ident, roots: roots([pkg.dir + "/src/lib.rs", pkg.dir + "/src/main.rs"]) }, { roots: roots(pkg.tests.map(test => test.file)) }]
  }))
  const exportsByIdent = new Map([...packages.values()].map(pkg => [pkg.ident, new Set([...pkg.surface.keys()].filter(key => !key.includes(" ")).map(key => key.split("::")[0]!))]))
  const cache = new Map<string, FileRefs>()
  const ownerOf = (file: string) => [...packages.values()].find(pkg => file.startsWith(pkg.dir + "/src/"))
  const refs = (file: string): FileRefs => {
    const cached = cache.get(file)
    if (cached) return cached
    const raw = files.get(file) ?? ""
    const tokens = lexRust(raw, file)
    const owner = ownerOf(file)
    const testOnly = !owner || isTestOnlyFile(file)
    const prodOffsets = testOnly ? "none" as const : new Set(stripCfgTestTokens(tokens, file).map(tok => tok.offset ?? -1))
    const result = {
      refs: fileReferences(file, tokens, {
        crateIdent: owner?.ident,
        ownExports: owner ? exportsByIdent.get(owner.ident) : undefined,
        exportsOf: ident => exportsByIdent.get(ident),
        resolve,
      }),
      prodOffsets,
    }
    cache.set(file, result)
    return result
  }
  const closures = new Map<string, string[]>()
  const closure = (file: string) => {
    const cached = closures.get(file)
    if (cached) return cached
    const found = files.has(file) ? [...new Set(walkModules(loadCrate(files, file, { stripTests: false })).map(node => node.file))] : []
    closures.set(file, found)
    return found
  }
  const parsed = new Map<string, { tokens: RustToken[]; items: RustItem[] }>()
  const prodItems = (file: string) => {
    const cached = parsed.get(file)
    if (cached) return cached
    const tokens = stripCfgTestTokens(lexRust(files.get(file) ?? "", file), file)
    const result = { tokens, items: parseItems(tokens, file) }
    parsed.set(file, result)
    return result
  }
  return { files, packages, revision, inputs, refs, closure, prodItems }
}

function isProd(entry: FileRefs, ref: Reference) {
  return entry.prodOffsets !== "none" && (entry.prodOffsets === "all" || entry.prodOffsets.has(ref.offset))
}

function locate(model: WorkspaceModel, file: string, offset: number): Location {
  return { file, line: lineOf(model.files.get(file) ?? "", offset) }
}

/** Compares the manifest-derived graph with `cargo metadata --no-deps`; returns "unavailable" without cargo. */
export function verifyWithCargoMetadata(
  model: { packages: Map<string, Pick<PackageModel, "dependencies" | "tests">> },
  workspaceDir: string,
) {
  const run = spawnSync("cargo", ["metadata", "--no-deps", "--format-version", "1", "--offline"], { cwd: workspaceDir, encoding: "utf8" })
  if (run.status !== 0 || !run.stdout) return "unavailable" as const
  const metadata = JSON.parse(run.stdout) as {
    packages: Array<{ name: string; dependencies: Array<{ name: string; kind: string | null; path?: string }>; targets: Array<{ name: string; kind: string[] }> }>
  }
  assert.deepEqual(metadata.packages.map(pkg => pkg.name).sort(), [...model.packages.keys()].sort(),
    "impact: manifest packages differ from cargo metadata")
  for (const pkg of metadata.packages) {
    const mine = model.packages.get(pkg.name)!
    const local = (kind: string | null) => (kind === "dev" ? "dev" : kind === "build" ? "build" : "normal")
    const expected = pkg.dependencies.filter(dep => dep.path).map(dep => local(dep.kind) + ":" + dep.name).sort()
    const actual = mine.dependencies.filter(dep => dep.local).map(dep => dep.kind + ":" + dep.name).sort()
    assert.deepEqual([...new Set(actual)], [...new Set(expected)], "impact: local dependencies of " + pkg.name + " differ from cargo metadata")
    const tests = pkg.targets.filter(target => target.kind.includes("test")).map(target => target.name).sort()
    assert.deepEqual(mine.tests.map(test => test.name).sort(), tests, "impact: test targets of " + pkg.name + " differ from cargo metadata")
  }
  return "verified" as const
}

function packageByQuery(model: WorkspaceModel, query: string) {
  const name = query.replace(/_/g, "-")
  const pkg = model.packages.get(name) ?? [...model.packages.values()].find(candidate => candidate.ident === query)
  assert(pkg, "impact: unknown workspace crate " + query)
  return pkg
}

/** Files of a test target: the target root plus every module it loads (`mod`, `#[path]`). */
function testClosure(model: WorkspaceModel, file: string) {
  return model.closure(file)
}

function reverseClosure(model: WorkspaceModel, start: string) {
  const out = new Set<string>([start])
  for (let grew = true; grew;) {
    grew = false
    for (const pkg of model.packages.values()) {
      if (out.has(pkg.name)) continue
      if (pkg.dependencies.some(dep => dep.local && out.has(dep.name))) {
        out.add(pkg.name)
        grew = true
      }
    }
  }
  return [...out]
}

function allowedEdges(policy: Policy, pkg: PackageModel) {
  const layers: Record<string, string[]> = policy.layers
  const edges: Record<string, string[]> = policy.allowed_layer_edges
  const adapterEdges: Record<string, string[]> = policy.allowed_adapter_edges
  const domains: Record<string, string[]> = policy.adapter_domains
  const may = (from: string, to: string) => {
    const src = layerOf(policy, from)
    const dst = layerOf(policy, to)
    if (!src || !dst || from === to) return false
    if (src === "adapter" && dst === "adapter") return adapterEdges[from]?.includes(to) ?? false
    if (!edges[src]?.includes(dst)) return false
    return !(src === "adapter" && dst === "domain") || (domains[from]?.includes(to.replace(/^codepuppy-/, "")) ?? false)
  }
  const all = Object.values(layers).flat()
  return {
    dependencies: all.filter(name => may(pkg.name, name)),
    dependents: all.filter(name => may(name, pkg.name)),
  }
}

function ownedContracts(inputs: ImpactInputs, crate: string, signature = "") {
  const writers: Record<string, string> = inputs.policy.writers
  const owned = Object.keys(writers).filter(key => writers[key] === crate)
  const words = new Set(signature.split(/[^A-Za-z0-9_]+/))
  return {
    writers: owned,
    contracts: Object.entries(inputs.contracts)
      .filter(([name, contract]) => owned.includes(contract.writer) || words.has(name))
      .map(([name, contract]) => ({ name, writer: contract.writer, source: contract.source, test: contract.test, tasks: contract.tasks })),
  }
}

type TestTarget = { target: string; package: string; kind: "unit" | "integration"; command: string; reasons: string[] }

type Match = (ref: Reference, file: { path: string; refs: Reference[] }) => string | undefined

/** Test targets whose sources hit `match`, plus unit tests of `extraUnits`. */
function selectTests(model: WorkspaceModel, match: Match, extraUnits: Map<string, string>): TestTarget[] {
  const out: TestTarget[] = []
  for (const pkg of model.packages.values()) {
    const reasons = new Set<string>()
    const extra = extraUnits.get(pkg.name)
    if (extra) reasons.add(extra)
    for (const file of pkg.sourceFiles) {
      const { refs } = model.refs(file)
      for (const ref of refs) {
        const reason = match(ref, { path: file, refs })
        if (reason) reasons.add(reason)
      }
    }
    if (pkg.hasUnitTests && reasons.size) {
      out.push({ target: pkg.name, package: pkg.name, kind: "unit", command: "cargo test -p " + pkg.name + " --lib", reasons: [...reasons].sort() })
    }
    for (const test of pkg.tests) {
      const hits = new Set<string>()
      for (const file of testClosure(model, test.file)) {
        const { refs } = model.refs(file)
        for (const ref of refs) {
          const reason = match(ref, { path: file, refs })
          if (reason) hits.add(reason + (file === test.file ? "" : " (via " + file + ")"))
        }
      }
      if (hits.size) {
        out.push({ target: test.name, package: pkg.name, kind: "integration", command: "cargo test -p " + pkg.name + " --test " + test.name, reasons: [...hits].sort() })
      }
    }
  }
  return out
}

function capabilitiesFor(inputs: ImpactInputs, symbol: string, consumer: string) {
  return inputs.capabilityWiring.capabilities
    .filter(item => item.domain === consumer && item.ports.includes(symbol))
    .map(item => ({ id: item.id, feature: item.feature, adapters: item.adapters, criteria: item.criteria }))
}

function dedupeLocations(locations: Location[]): Location[] {
  const seen = new Set<string>()
  const out: Location[] = []
  for (const loc of locations) {
    const key = loc.file + ":" + loc.line
    if (seen.has(key)) continue
    seen.add(key)
    out.push(loc)
  }
  return out.sort((a, b) => (a.file < b.file ? -1 : a.file > b.file ? 1 : a.line - b.line))
}

export type PortImpact = ReturnType<typeof analyzePort>

/** `Crate::Trait` or `Crate::Trait::method`: definer, allowed & real consumers, wiring, implementers,
 *  multi-hop delegation, final writers (or none), unknowns, checks, revision and differences against
 *  module-standards.json and architecture.json. */
export function analyzePort(model: WorkspaceModel, query: string) {
  const [crateQuery, trait, method, ...rest] = query.split("::")
  assert(crateQuery && trait && rest.length === 0, "impact: --port expects <crate>::<Trait>[::<method>], got " + query)
  const definer = packageByQuery(model, crateQuery)
  const symbol = method ? trait + "::" + method : trait
  const decl = definer.surface.get(trait)
  const definesMethod = !method || new RegExp("\\bfn " + method + " [(<]").test(decl?.signature ?? "")
  const portTargets = model.inputs.moduleStandards.portTargets as PortTarget[]
  const target = portTargets.find(item => item.symbol === symbol && portDefiner(item) === definer.name)
  const registeredElsewhere = !target ? portTargets.find(item => item.symbol === symbol) : undefined
  const registeredConsumers = target ? portConsumers(target) : []
  const namesTrait = (ref: Reference) =>
    ref.chain.length >= 2 && ref.chain[0] === definer.ident && ref.chain.includes(trait) &&
    (ref.chain.at(-1) === trait || (method !== undefined && ref.chain.at(-1) === method && ref.chain.at(-2) === trait))

  const reach = new Set(reverseClosure(model, definer.name))
  const details = analyzePortDetails(model, definer, trait, method, reach, namesTrait)
  const targetMethodSet = new Set(details.targetMethods)

  const composition = new Map<string, Location[]>()
  const testUses: Array<{ file: string; line: number; kind: string; package?: string }> = []
  const testOnlyByPkg = new Map<string, { at: Location[]; kinds: Set<string> }>()
  const definitionCandidates: Location[] = []
  const scanned = new Set<string>()
  const ownerOfAnyFile = (file: string) =>
    [...model.packages.values()].find(pkg => file.startsWith(pkg.dir + "/"))?.name
  const classify = (pkg: PackageModel | undefined, file: string) => {
    if (scanned.has(file)) return
    scanned.add(file)
    const entry = model.refs(file)
    const fileNamesTrait = (pkg?.name === definer.name) || entry.refs.some(namesTrait)
    for (const ref of entry.refs) {
      const isCall = ref.kind === "call" && ref.detail !== undefined && targetMethodSet.has(ref.detail) && fileNamesTrait
      const hit = ref.kind === "impl" ? namesTrait(ref) : isCall || (ref.kind !== "use" && ref.kind !== "call" && namesTrait(ref))
      if (!hit) continue
      const at = locate(model, file, ref.offset)
      if (!pkg || !isProd(entry, ref)) {
        const kind = ref.kind === "impl" ? "implements" : isCall ? "calls" : "names"
        const testPkg = pkg?.name ?? ownerOfAnyFile(file)
        testUses.push({ ...at, kind, ...(testPkg ? { package: testPkg } : {}) })
        if (testPkg) {
          const rec = testOnlyByPkg.get(testPkg) ?? { at: [], kinds: new Set<string>() }
          rec.at.push(at)
          rec.kinds.add(kind)
          testOnlyByPkg.set(testPkg, rec)
        }
        continue
      }
      if (ref.kind === "impl") continue
      const forwarding = ref.insideImplOf !== undefined && ref.insideImplOf[0] === definer.ident && ref.insideImplOf.at(-1) === trait
      if (forwarding) continue
      if (pkg.layer === "application" && namesTrait(ref)) {
        composition.set(pkg.name, [...(composition.get(pkg.name) ?? []), at])
      }
    }
  }
  for (const pkg of model.packages.values()) {
    for (const file of pkg.sourceFiles) classify(pkg, file)
    for (const test of pkg.tests) for (const file of testClosure(model, test.file)) classify(undefined, file)
    for (const file of pkg.sourceFiles) {
      const { tokens, items } = model.prodItems(file)
      for (const item of items) {
        if (item.kind !== "trait" || item.name !== trait || pkg.name === definer.name || !item.body) continue
        // Every domain owns a trait called `Ports`; for a method query only a trait declaring that method competes.
        const members = parseItems(tokens, file, item.body[0] + 1, item.body[1])
        if (method && !members.some(member => member.kind === "fn" && member.name === method)) continue
        definitionCandidates.push(locate(model, file, tokens[item.head]?.offset ?? 0))
      }
    }
  }

  const implementers: Array<{ package: string; layer?: string; type: string; role: string; mode: ImplMode; at: Location }> = details.prodImpls
  const consumersObserved = [...details.callsByPackage].map(([pkg, calls]: [string, ConsumerCall[]]) => ({
    package: pkg,
    layer: layerOf(model.inputs.policy, pkg),
    at: dedupeLocations(calls.map(c => c.at)),
  }))
  const consumerCalls = [...details.callsByPackage].flatMap(([, calls]) => calls)
  const unresolvedObserved = [...details.unresolvedByPackage].map(([pkg, at]) => ({
    package: pkg,
    layer: layerOf(model.inputs.policy, pkg),
    at: dedupeLocations(at),
  }))

  const allowed = allowedEdges(model.inputs.policy, definer)
  const observedDependents = [...model.packages.values()].filter(pkg => pkg.dependencies.some(dep => dep.name === definer.name)).map(pkg => pkg.name)
  const { writers, contracts } = ownedContracts(model.inputs, definer.name, decl?.signature)
  const contractNames = new Set(contracts.map(item => item.name))
  const implementerPackages = new Set(implementers.map(item => item.package))
  const consumerPackages = new Set(consumersObserved.map(item => item.package))
  const compositionPackages = new Set(composition.keys())
  const delegatedProviderPackages = new Set(details.delegatedProviders.map(item => item.package))
  const unresolvedFiles = new Set(unresolvedObserved.flatMap(item => item.at.map(at => at.file)))

  const testOnlyConsumers = [...testOnlyByPkg]
    .filter(([pkg]) => !consumerPackages.has(pkg))
    .map(([pkg, rec]) => ({
      package: pkg,
      layer: layerOf(model.inputs.policy, pkg),
      kinds: [...rec.kinds].sort(),
      at: dedupeLocations(rec.at),
    }))

  const wiring: WiringSite[] = [
    ...details.wiring,
    ...testUses
      .filter(use => use.kind === "implements")
      .map((use): WiringSite => ({
        mode: "test-only",
        handedOn: true,
        package: use.package ?? "tests",
        enclosing: "test",
        implType: "test-impl",
        at: { file: use.file, line: use.line },
      })),
  ]

  const match: Match = (ref, file) => {
    if (ref.kind === "impl" && namesTrait(ref)) return "implements " + symbol
    if (method && ref.kind === "call" && ref.detail === method) {
      if (file.path.startsWith(definer.dir + "/src/") || file.refs.some(namesTrait)) return "calls " + method
      return unresolvedFiles.has(file.path) ? "may call " + method : undefined
    }
    if (namesTrait(ref)) return "names " + definer.name + "::" + trait
    if (ref.chain[0] === definer.ident && ref.chain.length >= 1 && ref.kind !== "call") return "uses " + definer.name
    if (ref.kind !== "call" && contractNames.has(ref.chain.at(-1)!)) return "names contract " + ref.chain.at(-1)
    return undefined
  }
  const tests = selectTests(model, match, new Map([
    ...[...implementerPackages].map(name => [name, "implements " + symbol] as const),
    ...[...delegatedProviderPackages].map(name => [name, "provides " + symbol + " via delegation"] as const),
    ...[...consumerPackages].map(name => [name, "consumes " + symbol] as const),
    [definer.name, "defines " + symbol] as const,
  ]))
  const fallback = reverseClosure(model, definer.name).map(name => "cargo test -p " + name)

  const difference: Array<{ kind: string; detail: string }> = []
  const provenWrong: Array<{ kind: string; detail: string; at?: Location }> = []
  const addWrong = (kind: string, detail: string, at?: Location) => {
    difference.push({ kind, detail })
    provenWrong.push(at ? { kind, detail, at } : { kind, detail })
  }

  if (!decl || decl.kind !== "trait" || !definesMethod) {
    addWrong("definition-missing", definer.name + " does not export trait " + symbol)
  }
  for (const candidate of definitionCandidates) {
    addWrong("competing-definition", "trait " + trait + " also defined at " + candidate.file + ":" + candidate.line, candidate)
  }
  if (!target) {
    if (registeredElsewhere) {
      addWrong("wrong-registration", symbol + " is registered in module-standards.json under consumer " + portDefiner(registeredElsewhere) + ", not " + definer.name)
    } else {
      addWrong("unregistered-port", symbol + " with consumer " + definer.name + " is not a module-standards.json port target")
    }
  }
  const directRealProviders = implementers.filter(item => item.role === "provider" && item.mode !== "no-op")
  const hasRealProviderFor = (pkg: string) =>
    directRealProviders.some(item => item.package === pkg) || details.delegatedProviders.some(item => item.package === pkg)
  if (target && !hasRealProviderFor(target.provider) && details.delegationUnknowns.length === 0) {
    addWrong("provider-not-observed", "target provider " + target.provider + " does not implement or receive delegation for " + symbol)
  }
  if (target?.implementedBy && !implementers.some(item => item.package === target.implementedBy && item.mode !== "no-op")) {
    addWrong("implementer-not-observed", "registered implementedBy " + target.implementedBy + " has no production impl for " + symbol)
  }
  for (const item of implementers) {
    if (item.role === "layer-violation") addWrong("implementer-layer", item.package + " (" + item.layer + ") implements " + symbol, item.at)
    if (item.role === "provider" && target && item.package !== target.provider) {
      addWrong("provider-not-targeted", item.package + " implements " + symbol + " but module-standards.json names " + target.provider, item.at)
    }
  }
  for (const delegated of details.delegatedProviders) {
    if (target && delegated.package !== target.provider) {
      addWrong("provider-not-targeted", delegated.package + " (" + delegated.type + ") receives delegation for " + symbol + " but module-standards.json names " + target.provider, delegated.at)
    }
  }
  if (consumerPackages.size === 0 && details.consumerUnknowns.length === 0) {
    const testNote = testOnlyConsumers.length ? " (only test code in " + testOnlyConsumers.map(t => t.package).join(", ") + " uses it)" : ""
    addWrong("no-production-consumer", "no production consumer calls " + symbol + testNote)
  } else if (target && consumerPackages.size > 0) {
    for (const regC of registeredConsumers) {
      if (!consumerPackages.has(regC) && !details.consumerUnknowns.some(u => u.package === regC)) {
        addWrong("consumer-not-observed", "registered consumer " + regC + " does not call " + symbol + " in production (actual consumers: " + [...consumerPackages].sort().join(", ") + ")")
      }
    }
    if (target.consumerUses) {
      for (const [pkg, uses] of Object.entries(target.consumerUses)) {
        const dirPrefix = (model.packages.get(pkg)?.dir ?? "") + "/src/"
        const obsStems = new Set((consumersObserved.find(c => c.package === pkg)?.at ?? []).map(a => a.file.slice(dirPrefix.length).replace(/\/mod\.rs$|\.rs$/, "")))
        for (const use of uses) if (!obsStems.has(use)) addWrong("consumer-use-not-observed", `registered consumerUse ${pkg}::${use} does not call ${symbol}`)
        for (const stem of obsStems) if (!uses.includes(stem)) addWrong("consumer-use-not-targeted", `${pkg}::${stem} calls ${symbol} outside consumerUses`)
      }
    }
  }
  for (const name of consumerPackages) {
    if (target && !registeredConsumers.includes(name)) {
      addWrong("consumer-not-targeted", name + " consumes " + symbol + " but module-standards.json names only " + registeredConsumers.join(", ") + "; the registry cannot mask it")
    }
    if (name !== definer.name && !allowed.dependents.includes(name)) {
      addWrong("consumer-not-allowed", name + " calls " + symbol + " without an allowed architecture.json edge to " + definer.name)
    }
  }

  for (const conflict of details.finalWriters.conflicts) {
    const list = conflict.writers.map(w => `${w.package}::${w.type} (${w.at.file}:${w.at.line})`).join(", ")
    addWrong(
      "second-final-writer",
      "target " + conflict.target + " has " + conflict.writers.length + " final writers in production: " + list,
      conflict.writers[1]?.at,
    )
  }
  for (const w of details.finalWriters.targets) {
    if (w.owner && w.owner !== definer.name) {
      addWrong(
        "writer-not-owned",
        symbol + " writes to " + (w.path ?? w.layoutKey) + " owned by " + w.owner + " (" + (w.writer ?? w.type) + "), not " + definer.name,
        w.at,
      )
    }
  }

  for (const entry of unresolvedObserved) {
    difference.push({
      kind: "consumer-unresolved",
      detail: entry.package + " calls " + (method ?? details.targetMethods.join("/")) + " at " +
        entry.at.map(item => item.file + ":" + item.line).join(", ") +
        " without naming " + symbol + "; review it as a possible consumer",
    })
  }
  for (const name of observedDependents) {
    if (!allowed.dependents.includes(name)) {
      addWrong("dependent-not-allowed", name + " depends on " + definer.name + " outside architecture.json")
    }
  }

  const activeWiring = wiring.filter(w => w.handedOn && (w.mode === "real" || w.mode === "journal-only"))
  const builtOnlyWiring = wiring.filter(w => w.mode === "built-not-handed-on")
  let usage: UsageKind
  if (consumerPackages.size > 0) {
    if (activeWiring.some(w => w.mode === "real")) usage = "real"
    else if (activeWiring.some(w => w.mode === "journal-only")) usage = "journal-only"
    else if (builtOnlyWiring.length > 0) { usage = "built-not-handed-on"; addWrong("built-not-handed-on", symbol + " impl is constructed in production but not seen handed on", builtOnlyWiring[0]!.at) }
    else if (wiring.some(w => w.mode === "test-only")) { usage = "wired-in-tests-only"; addWrong("wired-in-tests-only", symbol + " has production calls but real implementation is wired in tests only") }
    else { usage = "unwired"; addWrong("not-wired-in-production", symbol + " has production calls without observed real production wiring") }
  } else usage = details.consumerUnknowns.length > 0 ? "unknown" : testUses.length > 0 ? "test-only" : "none"

  const verdictStatus: AnswerStatus = provenWrong.length > 0 ? "proven-wrong" : details.unknowns.length > 0 ? "unknown" : "known"

  const capabilities = capabilitiesFor(model.inputs, symbol, definer.name)
  const gates = [
    "G5 (scripts/native-architecture/g5.ts)",
    ...(capabilities.length ? ["G6 (scripts/native-architecture/g6.ts)"] : []),
    ...(details.finalWriters.targets.some(w => w.layoutKey) ? ["G1-G3 (scripts/native-architecture/baseline/verify_contracts.mjs)"] : []),
  ]
  const asList = (map: Map<string, Location[]>) => [...map].map(([pkg, at]) => ({ package: pkg, layer: layerOf(model.inputs.policy, pkg), at: dedupeLocations(at) }))

  const knownSummary: string[] = []
  if (decl) knownSummary.push(`defined in ${definer.name} (${decl.file}:${lineOf(model.files.get(decl.file) ?? "", decl.offset)})`)
  if (consumerPackages.size) knownSummary.push(`called in production by ${[...consumerPackages].sort().join(", ")}`)
  if (implementers.length) knownSummary.push(`implemented by ${implementers.map(i => `${i.package}::${i.type}[${i.mode}]`).join(", ")}`)
  if (details.finalWriters.kind === "writes") {
    knownSummary.push(`writes land in ${details.finalWriters.targets.map(w => `${w.package}::${w.type}(${w.path ?? w.layoutKey ?? w.storageKind})`).join(", ")}`)
  } else if (details.finalWriters.kind === "none") {
    knownSummary.push("no local persistence write")
  }

  return {
    query,
    symbol: definer.name + "::" + symbol,
    revision: { snapshot: model.inputs.snapshot, workspace: model.revision },
    verdict: {
      status: verdictStatus,
      known: knownSummary,
      unknown: details.unknowns as UnknownFinding[],
      provenWrong,
    },
    usage,
    definition: decl
      ? {
          package: definer.name,
          layer: definer.layer,
          kind: decl.kind,
          signature: decl.signature,
          at: locate(model, decl.file, decl.offset),
          definesMember: definesMethod,
          methods: details.targetMethods,
        }
      : null,
    consumer: {
      target: target ? (registeredConsumers.length === 1 ? registeredConsumers[0]! : registeredConsumers) : null,
      observed: consumersObserved,
      unresolved: unresolvedObserved,
      testOnly: testOnlyConsumers,
    },
    consumerCalls,
    wiring,
    provider: {
      target: target?.provider ?? null,
      observed: implementers.filter(item => item.role === "provider"),
      delegated: details.delegatedProviders as DelegatedProvider[],
    },
    implementers,
    delegation: details.delegations as ImplDelegation[],
    finalWriters: details.finalWriters as {
      kind: "writes" | "none" | "unknown"
      targets: FinalWriteTarget[]
      conflicts: SecondWriterConflict[]
      compared: { file: boolean; sqlite: "not-compared" }
    },
    composition: asList(composition),
    allowed: {
      dependencies: allowed.dependencies,
      dependents: allowed.dependents,
      observedDependents,
      registeredDefiner: target ? portDefiner(target) : null,
      registeredConsumer: registeredConsumers.length === 1 ? registeredConsumers[0]! : null,
      registeredConsumers,
      registeredImplementedBy: target?.implementedBy ?? null,
      registeredProvider: target?.provider ?? null,
    },
    checks: {
      gates,
      capabilities,
      tests: tests.map(t => t.command),
    },
    contracts,
    writers,
    tests,
    testUses,
    fallback,
    basis: {
      portTarget: target ?? null,
      capabilities,
      writers,
      layerRules: {
        layer: definer.layer,
        allowedLayerEdges: (model.inputs.policy.allowed_layer_edges as Record<string, string[]>)[definer.layer ?? ""] ?? [],
      },
    },
    difference,
    views: {
      "port-ownership": {
        symbol: definer.name + "::" + symbol,
        definition: decl ? decl.file + ":" + lineOf(model.files.get(decl.file) ?? "", decl.offset) : null,
        consumer: { target: target ? (registeredConsumers.length === 1 ? registeredConsumers[0]! : registeredConsumers) : null, observed: [...consumerPackages] },
        provider: {
          target: target?.provider ?? null,
          observed: [...new Set([
            ...[...implementerPackages].filter(name => layerOf(model.inputs.policy, name) === "adapter"),
            ...delegatedProviderPackages,
          ])],
        },
        composition: [...new Set([...compositionPackages, ...implementers.filter(item => item.role === "composition").map(item => item.package)])],
        difference,
      },
      "test-impact": {
        change: { kind: "public-signature", symbol: definer.name + "::" + symbol },
        producer: definer.name,
        consumers: [...new Set([...consumerPackages, ...implementerPackages, ...delegatedProviderPackages, ...compositionPackages, ...unresolvedObserved.map(u => u.package)])],
        tests: tests.map(item => item.target),
        fallback,
      },
    },
  }
}

/** module-index view for one crate. */
export function analyzeModule(model: WorkspaceModel, query: string) {
  const pkg = packageByQuery(model, query)
  const { policy, moduleStandards } = model.inputs
  const surface = moduleStandards.publicSurface as Record<string, { owns?: string[]; forbidden?: string[] }>
  const allowed = allowedEdges(policy, pkg)
  const { writers, contracts } = ownedContracts(model.inputs, pkg.name)
  const ports = moduleStandards.portTargets as PortTarget[]
  const forbidden = [
    ...(surface[pkg.layer ?? ""]?.forbidden ?? []),
    ...policy.engine_process_only.map(name => "crate:" + name),
    ...(pkg.layer === "ui" || pkg.layer === "feature" ? policy.forbidden_ui_closure.map(name => "crate:" + name) : []),
    ...(pkg.layer !== "adapter" ? policy.io_only_external_crates.map(name => "crate:" + name) : []),
  ]
  const bindings = [...model.files.keys()].filter(file => /^apps\/desktop\/src\/bindings\//.test(file) &&
    model.refs(file).refs.some(ref => ref.chain[0] === pkg.ident))
  const tests = selectTests(model, ref => (ref.chain[0] === pkg.ident && ref.kind !== "call" ? "uses " + pkg.name : undefined), new Map([[pkg.name, "owns module"]]))
  return {
    module: pkg.name,
    layer: pkg.layer ?? null,
    owns: [...(surface[pkg.layer ?? ""]?.owns ?? []), ...writers.map(writer => "writer:" + writer)],
    dependencies: {
      declared: [...new Set(pkg.dependencies.map(dep => dep.kind + ":" + dep.name))].sort(),
      allowedInternal: allowed.dependencies,
      allowedDependents: allowed.dependents,
    },
    ports: {
      defines: ports.filter(item => portDefiner(item) === pkg.name).map(item => ({ ...item, exported: pkg.surface.get(item.symbol.split("::")[0]!)?.kind === "trait" })),
      provides: ports.filter(item => item.provider === pkg.name),
      exportedTraits: [...pkg.surface.values()].filter(decl => decl.kind === "trait").map(decl => decl.key),
    },
    forbidden,
    contracts,
    bindings,
    tests,
    revision: { snapshot: model.inputs.snapshot, workspace: model.revision },
  }
}

export type ChangeClass = {
  kind: "no-change" | "test-change" | "private-reorganization" | "public-api-change" | "dependency-change"
  architectureDecisionRequired: boolean
  /** Why an architecture decision is required: package graph changes or a removed port target. */
  decisions: string[]
  registryUpdates: string[]
  review: string[]
  crates: string[]
  changedFiles: string[]
  publicChanges: Array<{ crate: string; key: string; change: "added" | "removed" | "changed"; before?: string; after?: string }>
  graphChanges: string[]
  tests: TestTarget[]
  fallback: string[]
  portImpacts: PortImpact[]
}

/** Classifies the change between two workspace snapshots by what it does to the public surface and the package
 *  graph, so a private reorganization needs only its crate's tests and no architecture registry update. */
export function classifyChange(before: Map<string, string>, after: Map<string, string>, inputs: ImpactInputs): ChangeClass {
  const old = buildWorkspaceModel(before, inputs, "before")
  const next = buildWorkspaceModel(after, inputs, "after")
  const changedFiles = [...new Set([...before.keys(), ...after.keys()])].filter(file => before.get(file) !== after.get(file)).sort()
  const graphChanges: string[] = []
  for (const name of new Set([...old.packages.keys(), ...next.packages.keys()])) {
    const a = old.packages.get(name)
    const b = next.packages.get(name)
    if (!a || !b) {
      graphChanges.push((a ? "removed" : "added") + " package " + name)
      continue
    }
    const deps = (pkg: PackageModel) => new Set(pkg.dependencies.map(dep => dep.kind + ":" + dep.name))
    for (const dep of deps(b)) if (!deps(a).has(dep)) graphChanges.push(name + " added dependency " + dep)
    for (const dep of deps(a)) if (!deps(b).has(dep)) graphChanges.push(name + " removed dependency " + dep)
  }
  const publicChanges: ChangeClass["publicChanges"] = []
  for (const [name, b] of next.packages) {
    const a = old.packages.get(name)
    if (!a) continue
    for (const [key, decl] of b.surface) {
      const prior = a.surface.get(key)
      if (!prior) publicChanges.push({ crate: name, key, change: "added", after: decl.signature })
      else if (prior.signature !== decl.signature) publicChanges.push({ crate: name, key, change: "changed", before: prior.signature, after: decl.signature })
    }
    for (const [key, decl] of a.surface) if (!b.surface.has(key)) publicChanges.push({ crate: name, key, change: "removed", before: decl.signature })
  }
  const owner = (file: string) => [...next.packages.values(), ...old.packages.values()].find(pkg => file.startsWith(pkg.dir + "/"))?.name
  const crates = [...new Set(changedFiles.map(owner).filter(Boolean) as string[])].sort()
  const onlyTests = changedFiles.length > 0 && changedFiles.every(file => file.startsWith("tests/"))

  const ports = inputs.moduleStandards.portTargets as PortTarget[]
  const portImpacts: PortImpact[] = []
  const registryUpdates = new Set<string>()
  const decisions = new Set<string>(graphChanges.map(change => "package graph: " + change))
  for (const change of publicChanges) {
    const head = change.key.split("::")[0]!
    for (const port of ports) {
      if (portDefiner(port) !== change.crate || port.symbol.split("::")[0] !== head) continue
      if (change.change === "removed") {
        registryUpdates.add("module-standards.json portTargets " + port.symbol)
        decisions.add("port target removed: " + change.crate + "::" + port.symbol)
      } else portImpacts.push(analyzePort(next, change.crate + "::" + port.symbol))
    }
  }
  const contractCrate = inputs.policy.layers.contract[0]
  if (publicChanges.some(change => change.crate === contractCrate)) registryUpdates.add("contracts.json and producer schemas")
  if (graphChanges.length) registryUpdates.add("architecture.json package graph")
  const kind: ChangeClass["kind"] = graphChanges.length ? "dependency-change"
    : publicChanges.length ? "public-api-change"
    : !changedFiles.length ? "no-change"
    : onlyTests ? "test-change" : "private-reorganization"
  const unitOnly = (names: string[]) => names.map(name => next.packages.get(name)).filter(pkg => pkg?.hasUnitTests)
    .map(pkg => ({ target: pkg!.name, package: pkg!.name, kind: "unit" as const, command: "cargo test -p " + pkg!.name + " --lib", reasons: ["changed crate"] }))
  const changedTests = [...next.packages.values()].flatMap(pkg => pkg.tests
    .filter(test => testClosure(next, test.file).some(file => changedFiles.includes(file)))
    .map(test => ({ target: test.name, package: pkg.name, kind: "integration" as const, command: "cargo test -p " + pkg.name + " --test " + test.name, reasons: ["changed test sources"] })))
  const tests = kind === "private-reorganization" ? unitOnly(crates)
    : kind === "test-change" ? changedTests
    : dedupeTests([...portImpacts.flatMap(impact => impact.tests), ...unitOnly(crates), ...changedTests])
  const fallback = kind === "private-reorganization" ? crates.map(name => "cargo test -p " + name)
    : [...new Set(crates.flatMap(name => (next.packages.has(name) ? reverseClosure(next, name) : [])))].map(name => "cargo test -p " + name)
  return {
    kind,
    architectureDecisionRequired: decisions.size > 0,
    decisions: [...decisions].sort(),
    registryUpdates: [...registryUpdates].sort(),
    // Independent of `kind`: a change can alter the package graph and a public surface at once.
    review: [
      ...(publicChanges.length ? ["consumers", "error-branches", "golden-samples"] : []),
      ...(graphChanges.length ? ["dependency-graph"] : []),
    ],
    crates,
    changedFiles,
    publicChanges,
    graphChanges,
    tests,
    fallback,
    portImpacts,
  }
}

function dedupeTests(tests: TestTarget[]) {
  const seen = new Map<string, TestTarget>()
  for (const test of tests) {
    const key = test.package + "/" + test.target + "/" + test.kind
    const prior = seen.get(key)
    seen.set(key, prior ? { ...prior, reasons: [...new Set([...prior.reasons, ...test.reasons])].sort() } : test)
  }
  return [...seen.values()]
}

function gitRevision(root: string, workspace: string) {
  try {
    const head = execFileSync("git", ["rev-parse", "HEAD"], { cwd: root, encoding: "utf8" }).trim()
    const dirty = execFileSync("git", ["status", "--porcelain", "--", workspace], { cwd: root, encoding: "utf8" }).trim()
    return head + (dirty ? "+worktree" : "")
  } catch {
    return "worktree"
  }
}

/** Sources of the workspace at a git revision, with the same file filter as readWorkspaceSources. */
export function readRevisionSources(root: string, ref: string, workspace: string) {
  const listing = execFileSync("git", ["ls-tree", "-r", "-z", "--name-only", ref, "--", workspace], { cwd: root, encoding: "utf8", maxBuffer: 64 << 20 })
  const paths = listing.split("\0").filter(Boolean).filter(path => {
    const rel = path.slice(workspace.length + 1)
    return !rel.startsWith("target/") && /(?:^|\/)(?:Cargo\.toml|Cargo\.lock)$|\.rs$/.test(rel)
  })
  const batch = execFileSync("git", ["cat-file", "--batch"], { cwd: root, input: paths.map(path => ref + ":" + path).join("\n") + "\n", maxBuffer: 256 << 20 })
  const files = new Map<string, string>()
  let pos = 0
  for (const path of paths) {
    const newline = batch.indexOf(10, pos)
    const header = batch.subarray(pos, newline).toString("utf8").split(" ")
    assert.equal(header[1], "blob", "impact: cannot read " + ref + ":" + path)
    const size = Number(header[2])
    files.set(path.slice(workspace.length + 1), batch.subarray(newline + 1, newline + 1 + size).toString("utf8"))
    pos = newline + 1 + size + 1
  }
  return files
}

function argument(args: string[], name: string) {
  const idx = args.indexOf(name)
  return idx === -1 ? undefined : args[idx + 1]
}

export function compactPort(result: PortImpact, workspace?: string) {
  const { query, symbol, revision, verdict, usage, definition, allowed, consumer, wiring, implementers, composition, delegation, finalWriters, checks, contracts, difference, fallback, tests } = result
  const base = (file: string) => file.split("/").at(-1) ?? file
  const groupLines = (items: Array<{ key: string; line: number }>) => {
    const map = new Map<string, number[]>()
    for (const { key, line } of items) map.set(key, [...(map.get(key) ?? []), line])
    return [...map].map(([k, ls]) => `${k}:${[...new Set(ls)].join(",")}`)
  }
  // Every place is told, its file once: `<path>:<line>,<line>`.
  const place = (at: { file: string; line: number }) => `${at.file}:${at.line}`
  const placed = <T extends { at: Array<{ file: string; line: number }> }>(items: T[]) =>
    items.map(item => ({ ...item, at: groupLines(item.at.map(at => ({ key: at.file, line: at.line }))) }))
  const directTests = tests.filter(t => t.kind === "unit" || t.reasons.some(r => !r.includes("(via ")))
  const byPkg = new Map<string, { lib: boolean; targets: string[] }>()
  for (const t of directTests) {
    const e = byPkg.get(t.package) ?? { lib: false, targets: [] }
    if (t.kind === "unit") e.lib = true
    else if (!e.targets.includes(t.target)) e.targets.push(t.target)
    byPkg.set(t.package, e)
  }
  const directCmds = [...byPkg].map(([pkg, e]) => `cargo test -p ${pkg}${e.lib ? " --lib" : ""}${e.targets.map(t => ` --test ${t}`).join("")}`)
  const totalUniqueTests = new Set(tests.map(t => t.command)).size
  const directUniqueTests = new Set(directTests.map(t => t.command)).size
  return {
    symbol,
    revision,
    verdict: {
      status: verdict.status,
      unknown: groupLines(verdict.unknown.map(u => ({ key: `${u.kind}@${base(u.at.file)}`, line: u.at.line }))),
      provenWrong: [...new Set(verdict.provenWrong.map(w => w.kind))],
    },
    usage,
    definition: definition && { package: definition.package, at: place(definition.at), definesMember: definition.definesMember, methods: definition.methods },
    allowed: { dependents: allowed.dependents, registeredConsumer: allowed.registeredConsumer, registeredProvider: allowed.registeredProvider },
    consumer: { ...consumer, observed: placed(consumer.observed), unresolved: placed(consumer.unresolved), testOnly: placed(consumer.testOnly) },
    wiring: groupLines(wiring.map(w => ({ key: `${w.mode}:${w.implType}@${base(w.at.file)}`, line: w.at.line }))),
    implementers: implementers.map(item => ({ ...item, at: place(item.at) })),
    composition: placed(composition),
    contracts: contracts.map(c => c.name),
    delegation: delegation.map(d => `${d.type}[${d.mode}].${d.method}:${d.forMethod}${d.hops.length ? `(${d.hops.length}h)` : ""}${d.guards.length ? `[${d.guards.map(g => `${g.outcome}@${g.at.line}`).join(",")}]` : ""}`),
    finalWriters: {
      kind: finalWriters.kind,
      compared: finalWriters.compared,
      targets: finalWriters.targets.map(w => `${w.package}::${w.type}::${w.method}[${w.binding}]@${base(w.at.file)}:${w.at.line}->${w.path ?? w.layoutKey ?? w.storageKind}${w.owner ? `(owner:${w.owner})` : ""} via [${w.via.join("; ")}]`),
      conflicts: finalWriters.conflicts,
    },
    checks: { gates: checks.gates.map(g => g.split(" ")[0]), capabilities: checks.capabilities.map(c => c.id) },
    difference,
    fallback,
    tests: { direct: directCmds, viaHelper: totalUniqueTests - directUniqueTests },
    fullQuery: ["bun", "scripts/native-architecture/impact.ts", "--port", query, ...(workspace ? ["--workspace", workspace] : [])],
  }
}

export function formatCompactJson(obj: Record<string, unknown>) {
  const entries = Object.entries(obj).map(([key, value]) => {
    if (key === "shared_files" && value && typeof value === "object" && !Array.isArray(value)) {
      const sf = value as Record<string, unknown>
      if (Array.isArray(sf.handoffs) && sf.handoffs.length > 0) {
        const inner = Object.entries(sf).map(([sk, sv]) =>
          sk === "handoffs"
            ? `    "handoffs": [\n${(sv as unknown[]).map(h => `      ${JSON.stringify(h)}`).join(",\n")}\n    ]`
            : `    ${JSON.stringify(sk)}: ${JSON.stringify(sv)}`,
        )
        return `  "shared_files": {\n${inner.join(",\n")}\n  }`
      }
    }
    return `  ${JSON.stringify(key)}: ${JSON.stringify(value)}`
  })
  return "{\n" + entries.join(",\n") + "\n}"
}

if (import.meta.main) {
  const args = Bun.argv.slice(2)
  const task = argument(args, "--task")
  const compact = args.includes("--compact")
  if (task !== undefined) {
    try {
      const baselineDir = argument(args, "--baseline") ? resolve(argument(args, "--baseline")!) : directory
      const taskInputs = await loadTaskInputs(baselineDir)
      const workspaceRel = taskInputs.policy.workspace
      const workspaceDir = resolve(argument(args, "--workspace") ?? join(repoRoot, workspaceRel))
      assert(existsSync(join(workspaceDir, "Cargo.toml")), "impact: no Cargo workspace at " + workspaceDir)
      const ws = buildTaskWorkspace(readWorkspaceSources(workspaceDir), taskInputs, gitRevision(repoRoot, workspaceRel), { repoRoot })
      const cargoMetadata = verifyWithCargoMetadata(ws, workspaceDir)
      const activeTasksArg = argument(args, "--active-tasks")
      const dispatchPath = argument(args, "--dispatch")
      let activeDispatch: ActiveDispatchRecord | undefined
      if (dispatchPath) {
        const absDispatch = resolve(dispatchPath)
        if (!existsSync(absDispatch)) {
          throw new TaskQueryError("missing-source", `dispatch file ${dispatchPath}`, absDispatch)
        }
        let raw: unknown
        try {
          raw = JSON.parse(readFileSync(absDispatch, "utf8"))
        } catch (parseErr) {
          throw new TaskQueryError("malformed-dispatch", `valid JSON in ${dispatchPath}: ${String(parseErr)}`, absDispatch)
        }
        if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
          throw new TaskQueryError("malformed-dispatch", `dispatch object in ${dispatchPath}`, absDispatch)
        }
        activeDispatch = { ...(raw as ActiveDispatchRecord), source: (raw as ActiveDispatchRecord).source ?? dispatchPath }
      }
      const result = analyzeTask(ws, task, {
        expectedSnapshotCommit: argument(args, "--expect-snapshot"),
        activeTasks: activeTasksArg ? activeTasksArg.split(",").map(s => s.trim()).filter(Boolean) : undefined,
        activeDispatch,
      })
      const output = compact ? compactTask(result, argument(args, "--workspace")) : result
      const payload = { cargoMetadata, ...output }
      console.log(compact ? formatCompactJson(payload) : JSON.stringify(payload, null, 2))
    } catch (err) {
      if (err instanceof TaskQueryError) {
        console.error(JSON.stringify({ error: err.message, code: err.code, missing: err.missing, where: err.where }, null, 2))
        process.exit(1)
      }
      throw err
    }
  } else {
    const inputs = await loadInputs()
    const workspaceRel = inputs.policy.workspace
    const workspaceDir = resolve(argument(args, "--workspace") ?? join(repoRoot, workspaceRel))
    assert(existsSync(join(workspaceDir, "Cargo.toml")), "impact: no Cargo workspace at " + workspaceDir)
    const model = buildWorkspaceModel(readWorkspaceSources(workspaceDir), inputs, gitRevision(repoRoot, workspaceRel))
    const cargoMetadata = verifyWithCargoMetadata(model, workspaceDir)
    const port = argument(args, "--port")
    const module = argument(args, "--module")
    const diff = argument(args, "--diff")
    assert(port || module || diff, "Usage: bun scripts/native-architecture/impact.ts --port <crate>::<Trait>[::<method>] | --module <crate> | --task <T..> | --diff <git-ref> [--workspace <dir>] [--compact]")
    const result = port ? analyzePort(model, port)
      : module ? analyzeModule(model, module)
      : classifyChange(readRevisionSources(repoRoot, diff!, workspaceRel), model.files, inputs)
    const output = compact && "symbol" in result ? compactPort(result, argument(args, "--workspace")) : result
    const payload = { cargoMetadata, ...output }
    console.log(compact && "symbol" in result ? formatCompactJson(payload) : JSON.stringify(payload, null, compact ? undefined : 2))
  }
}
