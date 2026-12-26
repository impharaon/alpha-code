import { readFileSync, statSync, watch, type BigIntStats, type FSWatcher } from "node:fs"
import { basename, dirname, join, resolve } from "node:path"
import { tryCodePuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"
import { pluginExecutableName, pluginRelativePath, sha256Hex, validatePluginStructure } from "@codepuppy/kernel"
import type { ExtensionRuntimeSnapshotV1 } from "./extension-runtime-snapshot"
import { validMcpVersions } from "./package-install-metadata"
import { packageKey } from "./package-key"

type RuntimeSnapshot = ExtensionRuntimeSnapshotV1
type RuntimePackage = RuntimeSnapshot["packages"][number]
type SkillEntry = Extract<RuntimePackage["entries"][number]["entry"], { kind: "skill" }>

/** Runtime membership derived from the main-owned package snapshot (ext `package-scope.ts` judges with it). */
export type PackageAllowSetV3 = {
  v: 3
  keys: string[]
  scoped: { kind: "skill" | "mcp" | "command" | "agent" | "bundle"; name: string; projectPath: string }[]
  /** 每条 global 范围 MCP 账本记录恰一项;按 name 升序,不重名(重名 = 读不到)。 */
  mcp: { name: string; enabled: boolean }[]
}
export type SnapshotDiagnostic = {
  code: "snapshot_invalid" | "package_invalid" | "duplicate_identity" | "io"
  /** Only an ID that passed the format check; never a bad entry's body. */
  packageId?: string
}
export const FOREIGN_TOOL_FILTER_OPTION = "_codepuppy_foreign_tool_filter"

export type IndexedMcpToolFilter = {
  name: string
  projectPath?: string
  enabledTools?: ReadonlySet<string>
  disabledTools: ReadonlySet<string>
}

export type IndexedSkill = { packageKey: string; path: string; directory: string; entry: SkillEntry }
/** DESIGN-desktop-sole-authority-and-ux §4.2.2: one revision, built once per file identity; lookups are O(1). */
export type SnapshotIndex = {
  revision: number
  packageByKey: ReadonlyMap<string, RuntimePackage>
  packagesList: readonly RuntimePackage[]
  skillByPath: ReadonlyMap<string, IndexedSkill>
  allSkills: readonly IndexedSkill[]
  allowSet: PackageAllowSetV3
  liveSkillDirs: readonly string[]
  diagnostics: readonly SnapshotDiagnostic[]
  /**
   * #1994 R1: MCP host names claimed by a package the snapshot lists but this reader isolated (malformed, or a contested
   * identity). Main still projects those servers; a consumer stops them instead of treating them as unmanaged.
   */
  withheldMcp: ReadonlySet<string>
  /** An isolated package whose entries cannot be read: which MCP names it claims is unknown. */
  withheldUnnamed: boolean
  /** Package-declared MCP tool limits (`enabled_tools` / `disabled_tools`) for accepted live connectors. */
  mcpToolFilters: readonly IndexedMcpToolFilter[]
}
export interface RuntimeSnapshotCache {
  get(root: string): SnapshotIndex | undefined
  /**
   * `changed` hears each newer accepted revision, and `undefined` once when the accepted snapshot is withdrawn (unreadable,
   * malformed, a conflicting publication of its revision, or gone); the next accepted revision is heard again.
   */
  subscribe(root: string, changed: (index: SnapshotIndex | undefined) => void, log?: (line: string) => void): () => void
  notify(root: string, revision: number): void
}

export function runtimeSnapshotPath(root: string) {
  const bootstrap = tryCodePuppyBootstrap()
  return bootstrap?.paths.globalRoot === root && bootstrap.paths.runtimeSnapshot ? bootstrap.paths.runtimeSnapshot : join(root, "runtime-snapshot.json")
}

/** `<engine skills>/<packageKey>/<entry digest>`: main writes the projection under it; readers derive live directories from it. */
export function skillProjectionLeaf(pkg: Pick<RuntimePackage, "scope" | "packageId">, entryId: string) {
  return join(scopedPackageKey(pkg), sha256Hex(new TextEncoder().encode(entryId)).slice(0, 32))
}

/** The sidecar's only installation/trust input, as validated: invalid packages and trust rows are already removed. */
export function readRuntimeSnapshot(root: string): ExtensionRuntimeSnapshotV1 | undefined {
  const index = runtimeSnapshotCache().get(root)
  return index && shared.views.get(index)
}

/** One shared directory watcher per snapshot file; each consumer hears only revisions newer than it has seen. */
export function watchRuntimeSnapshot(root: string, changed: () => void, log: (line: string) => void = console.warn) {
  return runtimeSnapshotCache().subscribe(root, () => changed(), log)
}

/** Whether the snapshot file at `root` exists on disk and failed validation on the last read. */
export function runtimeSnapshotFailed(root: string): boolean {
  return shared.entries.get(runtimeSnapshotPath(root))?.outcome === "failed"
}

/** Sidecar side of `codepuppy.runtime-snapshot.changed`: the message never carries a path, only this process's own root. */
export function notifyRuntimeSnapshot(revision: number) {
  const root = tryCodePuppyBootstrap()?.paths.globalRoot
  if (root) runtimeSnapshotCache().notify(root, revision)
}

type Subscriber = {
  changed: (index: SnapshotIndex | undefined) => void
  revision: number
  /** This subscriber last heard that nothing is accepted (or subscribed while nothing was). */
  withdrawn: boolean
}
type Entry = {
  /** File identity the current outcome was decided for; undefined forces one read. */
  seen?: string
  outcome?: "accepted" | "failed"
  index?: SnapshotIndex
  digest?: string
  /** Highest revision main announced and this cache has not read yet. */
  wanted: number
  reported: Set<string>
  subscribers: Set<Subscriber>
  watcher?: FSWatcher
  log: (line: string) => void
}

// The ext bundle is evaluated once per Location; a module-level map would be one cache per Location, not per process.
const CACHE_KEY = Symbol.for("codepuppy.runtime-snapshot.cache")
const shared = ((globalThis as { [CACHE_KEY]?: { entries: Map<string, Entry>; views: WeakMap<SnapshotIndex, RuntimeSnapshot> } })[CACHE_KEY] ??= { entries: new Map(), views: new WeakMap() })

export function runtimeSnapshotCache(): RuntimeSnapshotCache {
  return cache
}

const cache: RuntimeSnapshotCache = {
  get(root) {
    const file = runtimeSnapshotPath(root)
    const entry = entryFor(file)
    let identity: string
    try {
      identity = identityOf(statSync(file, { bigint: true }))
    } catch {
      // No published snapshot grants nothing; the next publication is read in full.
      entry.seen = undefined
      entry.outcome = undefined
      entry.index = undefined
      entry.digest = undefined
      return
    }
    if (identity !== entry.seen) read(file, entry)
    return entry.outcome === "accepted" ? entry.index : undefined
  },
  subscribe(root, changed, log = console.warn) {
    const file = runtimeSnapshotPath(root)
    const entry = entryFor(file)
    entry.log = log
    const current = cache.get(root)
    const subscriber: Subscriber = { changed, revision: current?.revision ?? -1, withdrawn: current === undefined }
    entry.subscribers.add(subscriber)
    if (!entry.watcher) {
      try {
        // Atomic replacements may be coalesced under the temporary filename; the revision filters them.
        entry.watcher = watch(dirname(file), { persistent: false }, () => deliver(root))
        entry.watcher.on("error", (cause: Error) => entry.log(`Package snapshot watcher stopped: ${cause.message}`))
      } catch (cause) {
        log(`Cannot watch package snapshot: ${cause instanceof Error ? cause.message : String(cause)}`)
      }
    }
    // Catch a commit between the first read and the native subscription becoming active.
    const catchup = setImmediate(() => deliver(root))
    return () => {
      clearImmediate(catchup)
      entry.subscribers.delete(subscriber)
      if (entry.subscribers.size || !entry.watcher) return
      entry.watcher.close()
      entry.watcher = undefined
    }
  },
  notify(root, revision) {
    if (!Number.isSafeInteger(revision) || revision < 0) return
    const entry = entryFor(runtimeSnapshotPath(root))
    if (revision <= (entry.index?.revision ?? -1) || revision <= entry.wanted) return
    entry.wanted = revision
    // Same stat, newer announced revision: read once; an older read keeps the notice pending for the next change.
    entry.seen = undefined
    deliver(root)
  },
}

function entryFor(file: string) {
  let entry = shared.entries.get(file)
  if (!entry) {
    entry = { wanted: -1, reported: new Set(), subscribers: new Set(), log: console.warn }
    shared.entries.set(file, entry)
  }
  return entry
}

function deliver(root: string) {
  const entry = entryFor(runtimeSnapshotPath(root))
  const index = cache.get(root)
  for (const subscriber of [...entry.subscribers]) {
    if (!index) {
      // Withdrawn: the authority it held is gone; told once, and the next accepted revision is told again.
      if (subscriber.withdrawn) continue
      subscriber.withdrawn = true
      subscriber.changed(undefined)
      continue
    }
    if (!subscriber.withdrawn && index.revision <= subscriber.revision) continue
    subscriber.withdrawn = false
    subscriber.revision = index.revision
    subscriber.changed(index)
  }
}

function identityOf(stat: Pick<BigIntStats, "dev" | "ino" | "size" | "mtimeNs">) {
  return `${stat.dev}:${stat.ino}:${stat.size}:${stat.mtimeNs}`
}

class StillChanging extends Error {}

/**
 * Reads one file version: the identity before and after the read must match, else it is read again. Main is the only writer and
 * publishes every version as a new file renamed into place, so a path that names the same identity on both sides held those bytes.
 * (A read-only descriptor would do the same, but the sidecar write-site gate counts every `openSync` as a write.)
 */
function readStable(file: string) {
  for (let attempt = 0; attempt < 3; attempt++) {
    const before = identityOf(statSync(file, { bigint: true }))
    const bytes = readFileSync(file)
    if (identityOf(statSync(file, { bigint: true })) === before) return { identity: before, bytes }
  }
  throw new StillChanging("Package snapshot kept changing while it was read")
}

function read(file: string, entry: Entry) {
  let identity: string | undefined
  try {
    const stable = readStable(file)
    identity = stable.identity
    const digest = sha256Hex(stable.bytes)
    const value: unknown = JSON.parse(stable.bytes.toString("utf8"))
    if (!validEnvelope(value)) return fail(entry, identity, { code: "snapshot_invalid" })
    entry.seen = identity
    const current = entry.index
    // The same revision with other content is a publication violation: neither version is trusted until a readable one
    // (the accepted bytes again, or a newer revision) appears.
    if (current && value.revision === current.revision && digest !== entry.digest) return fail(entry, identity, { code: "snapshot_invalid" })
    // A lower revision never replaces the accepted one.
    if (current && value.revision < current.revision) {
      entry.outcome = "accepted"
      return
    }
    if (!(current && value.revision === current.revision)) {
      const index = buildIndex(value)
      for (const diagnostic of index.diagnostics) report(entry, identity, diagnostic)
      entry.index = index
      entry.digest = digest
    }
    entry.outcome = "accepted"
    if (entry.index!.revision >= entry.wanted) entry.wanted = -1
  } catch (cause) {
    // Still being replaced: decide nothing for any identity; the next read (or the next notice) tries again.
    if (cause instanceof StillChanging) return void (entry.seen = undefined)
    if (identity === undefined) {
      try { identity = identityOf(statSync(file, { bigint: true })) } catch { identity = "missing" }
    }
    fail(entry, identity, { code: cause instanceof SyntaxError ? "snapshot_invalid" : "io" })
  }
}

/** Unreadable or malformed: the snapshot's execution authority is withdrawn until a readable version appears. */
function fail(entry: Entry, identity: string, diagnostic: SnapshotDiagnostic) {
  entry.seen = identity
  entry.outcome = "failed"
  report(entry, identity, diagnostic)
}

function report(entry: Entry, identity: string, diagnostic: SnapshotDiagnostic) {
  const key = identity + "\0" + diagnostic.code + "\0" + (diagnostic.packageId ?? "")
  if (entry.reported.has(key)) return
  entry.reported.add(key)
  entry.log(`[runtime-snapshot] ${JSON.stringify(diagnostic)}`)
}

function scopedPackageKey(pkg: Pick<RuntimePackage, "scope" | "packageId">) {
  return packageKey(pkg.scope === "global" ? "global" : "project", pkg.scope === "global" ? "" : pkg.scope.scopeKey, pkg.packageId)
}

function buildIndex(value: Envelope): SnapshotIndex {
  const diagnostics: SnapshotDiagnostic[] = []
  const named = (pkg: unknown) => {
    const id = record(pkg) ? pkg.packageId : undefined
    return typeof id === "string" && /^[A-Za-z0-9@._:/+-]{1,200}$/.test(id) ? { packageId: id } : {}
  }
  const withheldMcp = new Set<string>()
  let withheldUnnamed = false
  const withhold = (pkg: unknown) => {
    const entries = record(pkg) && Array.isArray(pkg.entries) ? pkg.entries : undefined
    if (!entries) return void (withheldUnnamed = true)
    for (const item of entries) {
      const entry = record(item) && record(item.entry) ? item.entry : undefined
      if (typeof entry?.kind !== "string") withheldUnnamed = true
      else if (entry.kind === "mcp" && typeof item.hostName === "string" && item.hostName) withheldMcp.add(item.hostName)
    }
  }
  const valid = value.packages.flatMap((pkg): RuntimePackage[] => {
    if (validPackage(pkg)) return [pkg]
    diagnostics.push({ code: "package_invalid", ...named(pkg) })
    withhold(pkg)
    return []
  })
  const live = (item: RuntimePackage["entries"][number]) => item.enabled && !item.tripped
  const keyed = valid.map(pkg => ({ pkg, key: scopedPackageKey(pkg) }))
  // Every claimant of a repeated package key, and any package naming one skill file twice, is isolated (never last-wins).
  // One linked source installed in two scopes legitimately shares its files across packages; that is not a conflict.
  const isolated = new Set<string>()
  const keys = new Map<string, number>()
  for (const { key } of keyed) keys.set(key, (keys.get(key) ?? 0) + 1)
  for (const { pkg, key } of keyed) {
    if (keys.get(key)! > 1) isolated.add(key)
    const own = new Set<string>()
    for (const item of pkg.entries) {
      if (item.entry.kind !== "skill" || !live(item)) continue
      const path = resolve(pkg.packageRoot, item.entry.sourcePath)
      if (own.has(path)) isolated.add(key)
      own.add(path)
    }
  }
  for (const { pkg, key } of keyed) if (isolated.has(key)) {
    diagnostics.push({ code: "duplicate_identity", ...named(pkg) })
    withhold(pkg)
  }
  const kept = keyed.filter(({ key }) => !isolated.has(key))

  const packageByKey = new Map(kept.map(({ pkg, key }) => [key, pkg] as const))
  const skillByPath = new Map<string, IndexedSkill>()
  const allSkills: IndexedSkill[] = []
  const leaves = new Set<string>()
  for (const { pkg, key } of kept) for (const item of pkg.entries) {
    if (item.entry.kind !== "skill" || !live(item)) continue
    const skill: IndexedSkill = { packageKey: key, path: resolve(pkg.packageRoot, item.entry.sourcePath), directory: join(pkg.packageRoot, item.entry.directory), entry: item.entry }
    // A file shared across packages resolves to the first package in snapshot order, as the former linear lookup did.
    if (!skillByPath.has(skill.path)) skillByPath.set(skill.path, skill)
    allSkills.push(skill)
    leaves.add(skillProjectionLeaf(pkg, item.entry.id))
  }
  const installed = kept.filter(({ pkg }) => pkg.entries.length === 0 || pkg.entries.some(live))
  const enabledSkillDirs = value.enabledSkillDirs.filter(validSkillDir).filter(item => leaves.has(join(basename(dirname(item.dir)), basename(item.dir))))
  const projectTrust = value.projectTrust.filter(validTrust)
  const allowSet: PackageAllowSetV3 = {
    v: 3,
    keys: installed.filter(({ pkg }) => pkg.scope === "global").flatMap(({ pkg, key }) => ["bundle--" + key, ...pkg.entries.flatMap(item =>
      live(item) && item.hostName !== undefined && (item.entry.kind === "skill" || item.entry.kind === "agent" || item.entry.kind === "command") ? [item.entry.kind + "--" + item.hostName] : [])]),
    scoped: installed.flatMap(({ pkg, key }) => pkg.scope === "global" ? [] : [{ kind: "bundle" as const, name: key, projectPath: pkg.scope.projectPath }, ...pkg.entries.flatMap(item =>
      live(item) && item.hostName !== undefined && (item.entry.kind === "skill" || item.entry.kind === "agent" || item.entry.kind === "command" || item.entry.kind === "mcp")
        ? [{ kind: item.entry.kind, name: item.hostName, projectPath: (pkg.scope as { projectPath: string }).projectPath }] : [])]),
    mcp: kept.filter(({ pkg }) => pkg.scope === "global").flatMap(({ pkg }) => pkg.entries.flatMap(item => item.entry.kind === "mcp" && item.hostName ? [{ name: item.hostName, enabled: live(item) }] : [])),
  }
  const mcpToolFilters: IndexedMcpToolFilter[] = kept.flatMap(({ pkg }) => {
    const parsed = decodeForeignToolFilter(pkg.options[FOREIGN_TOOL_FILTER_OPTION])
    if (!parsed || parsed === "invalid") return []
    const projectPath = pkg.scope === "global" ? undefined : pkg.scope.projectPath
    return pkg.entries.flatMap(item =>
      item.entry.kind === "mcp" && live(item) && item.hostName
        ? [{ name: item.hostName, ...(projectPath ? { projectPath } : {}), ...parsed }]
        : [],
    )
  })
  const index: SnapshotIndex = {
    revision: value.revision,
    packageByKey,
    packagesList: kept.map(({ pkg }) => pkg),
    skillByPath,
    allSkills,
    allowSet,
    liveSkillDirs: [...new Set(enabledSkillDirs.map(item => item.dir))].sort(),
    diagnostics,
    withheldMcp,
    withheldUnnamed,
    mcpToolFilters,
  }
  shared.views.set(index, { v: 1, revision: value.revision, projectTrust, enabledSkillDirs, packages: [...index.packagesList] })
  return index
}

type Envelope = { v: 1; revision: number; packages: unknown[]; projectTrust: unknown[]; enabledSkillDirs: unknown[] }
function record(value: unknown): value is Record<string, unknown> { return !!value && typeof value === "object" && !Array.isArray(value) }
/** Only the envelope decides the whole file; packages, trust rows and skill directories are judged one by one. */
function validEnvelope(value: unknown): value is Envelope {
  return record(value) && value.v === 1 && Number.isSafeInteger(value.revision) && Number(value.revision) >= 0 && Array.isArray(value.packages) && Array.isArray(value.projectTrust) && Array.isArray(value.enabledSkillDirs)
}
function validSkillDir(entry: unknown): entry is RuntimeSnapshot["enabledSkillDirs"][number] {
  return record(entry) && typeof entry.dir === "string" && (entry.scope === "global" || record(entry.scope) && typeof entry.scope.scopeKey === "string")
}
function validTrust(entry: unknown): entry is RuntimeSnapshot["projectTrust"][number] {
  return record(entry) && typeof entry.scopeKey === "string" && typeof entry.projectPath === "string" && ["trusted", "denied"].includes(String(entry.decision))
}
function decodeForeignToolFilter(
  raw: unknown,
): { enabledTools?: ReadonlySet<string>; disabledTools: ReadonlySet<string> } | null | "invalid" {
  if (raw === undefined || raw === null || raw === "") return null
  if (typeof raw !== "string") return "invalid"
  try {
    const parsed: unknown = JSON.parse(raw)
    if (!record(parsed) || Object.keys(parsed).some(k => k !== "enabled_tools" && k !== "disabled_tools")) return "invalid"
    const validList = (v: unknown): v is string[] =>
      Array.isArray(v) && v.every(item => typeof item === "string" && item.trim() !== "" && !/[\x00-\x1f\x7f]/.test(item))
    if (parsed.enabled_tools !== undefined && !validList(parsed.enabled_tools)) return "invalid"
    if (parsed.disabled_tools !== undefined && !validList(parsed.disabled_tools)) return "invalid"
    const enabledTools = parsed.enabled_tools !== undefined ? new Set(parsed.enabled_tools) : undefined
    const disabledTools = new Set(parsed.disabled_tools ?? [])
    if (enabledTools === undefined && disabledTools.size === 0) return "invalid"
    return { ...(enabledTools ? { enabledTools } : {}), disabledTools }
  } catch {
    return "invalid"
  }
}
function validPackage(pkg: unknown): pkg is RuntimePackage {
  return record(pkg) && typeof pkg.packageId === "string" && typeof pkg.name === "string" && typeof pkg.provider === "string" && typeof pkg.packageRoot === "string" && typeof pkg.pluginData === "string" && typeof pkg.manifestDigest === "string" && typeof pkg.hostCode === "boolean" &&
    (pkg.executables === undefined || record(pkg.executables) && Object.entries(pkg.executables).every(([name, path]) => pluginExecutableName(name) && pluginRelativePath(path))) &&
    (pkg.scope === "global" || record(pkg.scope) && typeof pkg.scope.scopeKey === "string" && typeof pkg.scope.projectPath === "string") &&
    Array.isArray(pkg.entries) && pkg.entries.every((item) => record(item) && validatePluginStructure(item.entry, "entry").valid && typeof item.enabled === "boolean" && typeof item.tripped === "boolean" && (item.hostName === undefined || typeof item.hostName === "string")) &&
    Array.isArray(pkg.secrets) && record(pkg.options) && decodeForeignToolFilter(pkg.options[FOREIGN_TOOL_FILTER_OPTION]) !== "invalid" && record(pkg.secretRefs) && Object.values(pkg.secretRefs).every((ref) => typeof ref === "string" && /^\{file:[^}]+\}$/.test(ref)) && Array.isArray(pkg.grants) && pkg.grants.every((grant) => typeof grant === "string") &&
    (!pkg.hostCode || pkg.grants.includes("host-code")) && (pkg.mcpVersions === undefined || validMcpVersions(pkg.mcpVersions)) && (pkg.defaults === undefined || record(pkg.defaults) && (pkg.defaults.agent === undefined || typeof pkg.defaults.agent === "string"))
}
