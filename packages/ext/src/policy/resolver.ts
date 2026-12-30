// Code Puppy tool policy — the three-state resolver (#724 CLOSE_DECIDE §2–§5) and the per-call snapshot.
// Moved from packages/opencode/src/permission/codepuppy-tool-policy.ts (deleted with v1, #1662 L4). The pure core
// (`resolveToolPolicy`, binding digests) is unchanged; the Effect service became a plain object because OpenCode 2
// plugins run on the promise API, and the partition comes from the plugin's Location instead of v1 InstanceState.
//
// Composition order (§4):
//   1. Unbreakable caps first: managed deny, server entitlement missing/deny, sovereignty / kill-switch deny.
//   2. Then the user's selector for this account + workspace (exact tool > service > class). User disabled cannot be
//      opened by a session approval; user enabled replaces the class-default ask but never a cap. Service/tool enabled
//      also passes the binding guard: a rebind returns to ask.
//   3. Without a deny, a remaining ask means "this call waits for approval", handed to OpenCode's permission engine.
import path from "node:path"
import { canonicalToolIdentity } from "../../../schema/src/tool-identity"
import {
  classDefaultState,
  classifyTool,
  selectorKey,
  selectorMatches,
  selectorSpecificity,
  toPermissionAction,
  type ToolClass,
  type ToolPolicyPartition,
  type ToolPolicyRecord,
  type ToolPolicySelector,
  type ToolPolicyState,
  type ToolPolicySubject,
} from "../../../schema/src/codepuppy-tool-policy"
import { USER_GLOBAL_WORKSPACE } from "../../host/shared/tool-policy-wire"
import { managedCapDenies, readManagedPolicy, type ManagedPolicyResult } from "./managed"
import {
  canonicalJsonDigest,
  loadPolicyDocument,
  policyFilePath,
  resetPolicyDocument,
  savePolicyDocument,
  type PolicyLoadResult,
} from "./store"

// ── binding digest (§5) ────────────────────────────────────────────────────────
// Code Puppy Cloud reuses the verified `authority.evidenceDigest`. A third-party MCP server's digest is derived from
// the de-secreted effective definition: headers / environment / oauth hold tokens, so they neither enter the digest
// nor count as a rebind when rotated; url (remote) or command + cwd (local) changing is a rebind.
export function mcpBindingEvidence(name: string, entry: McpEntry): unknown {
  if (entry.type === "remote") return { kind: "mcp-remote", name, url: entry.url }
  return { kind: "mcp-local", name, command: entry.command, cwd: entry.cwd ?? null }
}

/** The de-secreted part of an OpenCode 2 MCP server config the policy reads (`@opencode/schema/mcp` ServerConfig). */
export type McpEntry =
  | { readonly type: "remote"; readonly url: string }
  | { readonly type: "local"; readonly command: readonly string[]; readonly environment?: Readonly<Record<string, string>>; readonly cwd?: string }

export function mcpBindingDigest(name: string, entry: McpEntry): string {
  return canonicalJsonDigest(mcpBindingEvidence(name, entry))
}

export function subjectBindingDigest(subject: ToolPolicySubject): string | undefined {
  if (subject.authority.kind === "codepuppy-cloud") return subject.authority.evidenceDigest
  return subject.bindingDigest
}

// ── effective policy ─────────────────────────────────────────────────────────
export type EffectiveToolPolicyReason =
  | { kind: "invalid-identity"; detail: string }
  | { kind: "cap-managed" }
  | { kind: "cap-managed-unreadable"; detail: string }
  | { kind: "cap-entitlement"; verdict: "deny" | "missing" }
  | { kind: "cap-hard-deny"; sources: readonly string[] }
  | { kind: "quarantine"; detail: string }
  | { kind: "user"; level: "class" | "service" | "tool" }
  | { kind: "binding-changed"; level: "service" | "tool" }
  | { kind: "default"; class: ToolClass }

export interface EffectiveToolPolicy {
  readonly state: ToolPolicyState
  /** The OpenCode permission effect it compiles to (§2: no second approval engine). */
  readonly action: "allow" | "ask" | "deny"
  readonly reason: EffectiveToolPolicyReason
}

function effective(state: ToolPolicyState, reason: EffectiveToolPolicyReason): EffectiveToolPolicy {
  return { state, action: toPermissionAction(state), reason }
}

export interface ToolPolicyCaps {
  readonly managed: ManagedPolicyResult
  readonly entitlement?: "allow" | "deny" | "missing"
  /** Existing sovereignty / kill-switch deny sources; non-empty = cap hit. */
  readonly hardDeny?: readonly string[]
}

export type ToolPolicyUserLayer =
  | { status: "ok"; records: readonly ToolPolicyRecord[] }
  | { status: "absent" }
  | { status: "quarantined"; reason: string }

/** One user layer's verdict on the subject: its most specific matching record, or none. */
function userVerdict(layer: ToolPolicyUserLayer, subject: ToolPolicySubject): EffectiveToolPolicy | undefined {
  if (layer.status === "quarantined") return effective("disabled", { kind: "quarantine", detail: layer.reason })
  if (layer.status !== "ok") return undefined
  const matches = layer.records.filter((record) => selectorMatches(record.selector, subject))
  if (matches.length === 0) return undefined
  const best = Math.max(...matches.map((record) => selectorSpecificity(record.selector)))
  const chosen = matches.filter((record) => selectorSpecificity(record.selector) === best)
  if (chosen.length > 1)
    return effective("disabled", {
      kind: "quarantine",
      detail: `conflicting policy records for ${selectorKey(chosen[0]!.selector)}`,
    })
  const record = chosen[0]!
  const level = record.selector.level
  if (record.state === "disabled") return effective("disabled", { kind: "user", level })
  if (record.state === "ask") return effective("ask", { kind: "user", level })
  if (level === "class") return effective("enabled", { kind: "user", level })
  const current = subjectBindingDigest(subject)
  if (current === undefined || current !== record.bindingDigest) return effective("ask", { kind: "binding-changed", level })
  return effective("enabled", { kind: "user", level })
}

export type PackageToolLimitVerdict = "allow" | "disabled" | "unreadable"

export type ToolPolicyPackageLayer = (subject: ToolPolicySubject) => PackageToolLimitVerdict

export function defaultToolState(
  cls: ToolClass,
  subject: ToolPolicySubject,
  packageLimits?: ToolPolicyPackageLayer,
): ToolPolicyState {
  return packageLimits?.(subject) === "disabled" ? "disabled" : classDefaultState(cls)
}

/** Pure composition core (§4): every fact is an input, no IO. */
export function resolveToolPolicy(input: {
  readonly subject: ToolPolicySubject
  readonly caps: ToolPolicyCaps
  readonly user: ToolPolicyUserLayer
  /**
   * #1994 (DESIGN §4.5.1, orchestrator ruling r1): inside a git project the user-global partition is the fallback — a project record
   * wins, and only a tool the project has no record for reads the user-global one (`project > user-global > default`).
   */
  readonly fallback?: ToolPolicyUserLayer
  /** Package-declared MCP tool limits (`user > package > class default`; unreadable limits fail closed). */
  readonly packageLimits?: ToolPolicyPackageLayer
}): EffectiveToolPolicy {
  // 0. Missing / invalid identity or a contradictory classification ⇒ disabled, never advertised.
  let canonical: string
  try {
    canonical = canonicalToolIdentity(input.subject.identity)
  } catch (error) {
    return effective("disabled", { kind: "invalid-identity", detail: error instanceof Error ? error.message : String(error) })
  }
  const cls = classifyTool(input.subject)
  if (cls === undefined) return effective("disabled", { kind: "invalid-identity", detail: "unclassifiable subject" })

  // 1. Caps: any hit is disabled, and nothing below (user enabled, saved approvals) opens it.
  if (input.caps.managed.status === "unreadable")
    return effective("disabled", { kind: "cap-managed-unreadable", detail: input.caps.managed.reason })
  if (managedCapDenies(canonical, input.caps.managed.ruleset)) return effective("disabled", { kind: "cap-managed" })
  if (input.caps.entitlement === "deny" || input.caps.entitlement === "missing")
    return effective("disabled", { kind: "cap-entitlement", verdict: input.caps.entitlement })
  if (input.caps.hardDeny !== undefined && input.caps.hardDeny.length > 0)
    return effective("disabled", { kind: "cap-hard-deny", sources: input.caps.hardDeny })

  const pkgVerdict = input.packageLimits?.(input.subject) ?? "allow"
  if (pkgVerdict === "unreadable")
    return effective("disabled", { kind: "quarantine", detail: "connector tool limits cannot be read" })

  // 2. User layers: the project's, then the user-global fallback. A quarantined layer that is consulted disables every
  //    user-configurable tool (caps above still apply); the fallback is consulted only when the project has no verdict.
  const own = userVerdict(input.user, input.subject)
  if (own) return own
  const inherited = input.fallback ? userVerdict(input.fallback, input.subject) : undefined
  if (inherited) return inherited

  // 2.5. Package-owned connector tool limits (`enabled_tools` / `disabled_tools`), when the user chose none.
  if (pkgVerdict === "disabled") return effective("disabled", { kind: "default", class: cls })

  // 3. The four class defaults (§2): local tools enabled, everything else ask.
  return effective(classDefaultState(cls), { kind: "default", class: cls })
}

/** Writer-side failure; `kind` lets the RPC map quarantine and IO apart without parsing text. */
export class ToolPolicyWriteError extends Error {
  constructor(
    readonly kind: "quarantined" | "io",
    message: string,
  ) {
    super(message)
    this.name = "ToolPolicyWriteError"
  }
}

/** One read of the current state (§6: the executor re-reads on every call; nothing is cached across calls). */
export interface ToolPolicySnapshot {
  readonly partition: ToolPolicyPartition
  readonly managed: ManagedPolicyResult
  readonly user: ToolPolicyUserLayer
  /** #1994: the user-global partition's layer when this snapshot is a git project's; absent for the user-global partition itself. */
  readonly fallback?: ToolPolicyUserLayer
  /** Package-declared MCP tool limits from the runtime snapshot. */
  readonly packageLimits?: ToolPolicyPackageLayer
  readonly load: PolicyLoadResult
  /** Revision of the user document(s); identity-axis saved approvals bind to it (`<bindingDigest>@<revision>`). */
  readonly revision: string
}

/**
 * #366: what the user saved, as it reads for a tool the registry does not list. Its binding is not known, so an enable that is
 * bound to one is neither a yes for this tool nor out of date; every other record holds.
 */
export function withoutBoundEnables(snapshot: ToolPolicySnapshot): ToolPolicySnapshot {
  const unbound = (layer: ToolPolicyUserLayer): ToolPolicyUserLayer =>
    layer.status === "ok"
      ? { ...layer, records: layer.records.filter((record) => record.state !== "enabled" || record.bindingDigest === undefined) }
      : layer
  return { ...snapshot, user: unbound(snapshot.user), ...(snapshot.fallback ? { fallback: unbound(snapshot.fallback) } : {}) }
}

export function policyRevision(load: PolicyLoadResult): string {
  return load.status === "ok" ? canonicalJsonDigest(load.doc.records) : load.status
}

/**
 * K5 / S4: OpenCode 2 renamed three builtins (`v2:packages/core/src/database/v1-migration.bun.ts` `RENAMED_TOOLS`).
 * A saved tool-level record under the v1 name keeps applying to the renamed tool — a deny must not silently stop
 * matching — and every such record is reported loudly when the document loads.
 */
export const RENAMED_BUILTINS: Readonly<Record<string, string>> = { bash: "shell", task: "subagent", apply_patch: "patch" }

/** A tool-level selector under a v1 builtin name, as the renamed tool's selector; anything else unchanged. */
export function renamedSelector(selector: ToolPolicySelector): ToolPolicySelector {
  if (selector.level !== "tool") return selector
  const match = /^builtin::(.+)$/.exec(selector.canonical)
  const next = match ? RENAMED_BUILTINS[match[1]!] : undefined
  return next ? { level: "tool", canonical: `builtin::${next}` } : selector
}

export function renamedRecords(records: readonly ToolPolicyRecord[]): { records: ToolPolicyRecord[]; renamed: string[] } {
  const renamed: string[] = []
  const out = records.map((record) => {
    const selector = renamedSelector(record.selector)
    if (selector === record.selector) return record
    if (record.selector.level === "tool") renamed.push(record.selector.canonical)
    return { ...record, selector }
  })
  return { records: out, renamed }
}

export function userLayerFrom(load: PolicyLoadResult): ToolPolicyUserLayer {
  switch (load.status) {
    case "ok":
      return { status: "ok", records: renamedRecords(load.doc.records).records }
    case "absent":
      return { status: "absent" }
    case "quarantined":
      return { status: "quarantined", reason: load.reason }
  }
}

export interface ToolPolicyStoreOptions {
  /** Policy document root. */
  readonly baseDir: string
  /** Account subject; production reads the bootstrap document's `policy.account` (main writes `acct:<hash>` when signed in). */
  readonly account: () => string
  /** Workspace identity of the plugin's Location (project id, or `user-global` outside git — #1994). */
  readonly workspace: () => string
  /** The name of the Location's folder, which stays when the engine calls its project something else (`folderNames`). */
  readonly folder?: () => string
  /** Managed cap reader (production: `readManagedPolicy()`; the system directory cannot be replaced by env). */
  readonly managed?: () => Promise<ManagedPolicyResult>
  /**
   * Who writes the document (SPEC-engine-config-fence BR-03, DESIGN §4.5). Production: main, over the narrow channel (the hub bridge's
   * writer; `registerPolicy` passes it when the process has a parent port) — the directory is protected configuration the fenced
   * extension cannot write. Absent: `savePolicyDocument` / `resetPolicyDocument` directly (CLI, unit tests). Reads stay here.
   */
  readonly write?: ToolPolicyWriter
  /** Optional reader of package-declared MCP tool limits from the runtime snapshot. */
  readonly packageLimits?: () => { readonly revision: string; readonly judge: ToolPolicyPackageLayer }
}

/**
 * What two documents of one project say: `own` of its folder first, and `shared`, of every copy of the repository, on what that says nothing
 * of. One nobody can read may hold a deny, so it counts for both.
 */
function layered(own: PolicyLoadResult, shared: PolicyLoadResult): PolicyLoadResult {
  if (own.status === "quarantined" || shared.status === "absent") return own
  if (shared.status === "quarantined" || own.status === "absent") return shared
  const key = (record: ToolPolicyRecord) => selectorKey(renamedSelector(record.selector))
  const said = new Set(own.doc.records.map(key))
  return { status: "ok", doc: { ...own.doc, records: [...own.doc.records, ...shared.doc.records.filter((record) => !said.has(key(record)))] } }
}

/** The document writer behind `setRecord` / `removeRecord` / `reset` (DESIGN-engine-config-fence §4.5). */
export type ToolPolicyWriter = {
  save(partition: ToolPolicyPartition, records: readonly ToolPolicyRecord[]): Promise<void>
  reset(partition: ToolPolicyPartition): Promise<{ backup?: string }>
}

/**
 * #1994 (orchestrator ruling r1): which partition a call reads or writes. Absent = this Location's (a git project's, or the user-global
 * one outside git); `"user"` = the user-global partition wherever the Location is (Settings' 全局 view).
 */
export type ToolPolicyTargetScope = "user" | undefined

export interface ToolPolicyStore {
  readonly snapshot: (scope?: ToolPolicyTargetScope) => Promise<ToolPolicySnapshot>
  readonly setRecord: (record: ToolPolicyRecord, scope?: ToolPolicyTargetScope) => Promise<void>
  readonly removeRecord: (selector: ToolPolicySelector, scope?: ToolPolicyTargetScope) => Promise<void>
  readonly reset: (scope?: ToolPolicyTargetScope) => Promise<{ backup?: string }>
  /** The partition a scope reads and writes (#1994: the RPC names it on reset so main clears the same partition's capability rules). */
  readonly partitionOf: (scope?: ToolPolicyTargetScope) => ToolPolicyPartition
}

/**
 * Review R1 #7 (DESIGN §4.5) and the slice-③ review's optional item: with the write answered by another process, two changes to ONE
 * document would each read the same old version and the later reply would drop the earlier record — also across stores: two Locations
 * of one project each have a store and write the same partition's document. So there is one «read → check → await the write» chain per
 * document file in the process. It lives on globalThis (the extension module is evaluated once per Location, plugin.ts PROCESS_STATE_KEY);
 * an entry goes when its chain is idle.
 */
const WRITE_CHAINS_KEY = Symbol.for("codepuppy.ext.tool-policy.write-chains")
function documentChain<T>(file: string, run: () => Promise<T>): Promise<T> {
  const holder = globalThis as { [WRITE_CHAINS_KEY]?: Map<string, Promise<unknown>> }
  const chains = (holder[WRITE_CHAINS_KEY] ??= new Map())
  const next = (chains.get(file) ?? Promise.resolve()).then(run)
  const tail = next.catch(() => undefined)
  chains.set(file, tail)
  void tail.then(() => {
    if (chains.get(file) === tail) chains.delete(file)
  })
  return next
}

export function createToolPolicyStore(options: ToolPolicyStoreOptions): ToolPolicyStore {
  const managedRead = options.managed ?? (() => readManagedPolicy())
  const partition = (scope?: ToolPolicyTargetScope): ToolPolicyPartition => ({
    account: options.account(),
    workspace: scope === "user" ? USER_GLOBAL_WORKSPACE : options.workspace(),
  })
  // The documents of a scope, the one that decides first. A change goes to each, so what a copy of the repository begins with is what it was.
  const partitions = (scope?: ToolPolicyTargetScope): ToolPolicyPartition[] => {
    const part = partition(scope)
    const folder = part.workspace === USER_GLOBAL_WORKSPACE ? undefined : options.folder?.()
    return folder === undefined || folder === part.workspace ? [part] : [{ account: part.account, workspace: folder }, part]
  }

  const reported = new Set<string>()
  const report = (loaded: PolicyLoadResult) => {
    const revision = policyRevision(loaded)
    if (loaded.status !== "ok" || reported.has(revision)) return
    reported.add(revision)
    const { renamed } = renamedRecords(loaded.doc.records)
    for (const canonical of renamed)
      console.warn(
        `[codepuppy-policy] tool policy record for ${canonical} uses the OpenCode 1 tool name; it now applies to builtin::${RENAMED_BUILTINS[canonical.slice("builtin::".length)]}`,
      )
  }
  const snapshot = async (scope?: ToolPolicyTargetScope): Promise<ToolPolicySnapshot> => {
    const managed = await managedRead()
    const part = partition(scope)
    const loaded = partitions(scope).map((item) => loadPolicyDocument(options.baseDir, item)).reduce(layered)
    const pkg = options.packageLimits?.()
    const pkgSuffix = pkg && pkg.revision !== "pkg:absent" ? `+${pkg.revision}` : ""
    report(loaded)
    if (part.workspace === USER_GLOBAL_WORKSPACE)
      return {
        partition: part,
        managed,
        user: userLayerFrom(loaded),
        ...(pkg ? { packageLimits: pkg.judge } : {}),
        load: loaded,
        revision: `${policyRevision(loaded)}${pkgSuffix}`,
      }
    const inherited = loadPolicyDocument(options.baseDir, { account: part.account, workspace: USER_GLOBAL_WORKSPACE })
    report(inherited)
    return {
      partition: part,
      managed,
      user: userLayerFrom(loaded),
      fallback: userLayerFrom(inherited),
      ...(pkg ? { packageLimits: pkg.judge } : {}),
      load: loaded,
      // A write to either document (or package limits) re-asks the saved identity approvals of this project.
      revision: `${policyRevision(loaded)}+${policyRevision(inherited)}${pkgSuffix}`,
    }
  }

  const write: ToolPolicyWriter = options.write ?? {
    save: async (part, records) => savePolicyDocument(options.baseDir, part, records),
    reset: async (part) => resetPolicyDocument(options.baseDir, part),
  }
  // One chain per document (documentChain): a whole «read → check → await the write» finishes before the next change to the same file
  // starts, whichever store asked; a failure fails its own caller only and the chain goes on.
  const mutate = async (
    scope: ToolPolicyTargetScope,
    description: string,
    change: (records: readonly ToolPolicyRecord[]) => readonly ToolPolicyRecord[],
  ) => {
    const parts = partitions(scope)
    const readable = (part: ToolPolicyPartition) => {
      const loaded = loadPolicyDocument(options.baseDir, part)
      if (loaded.status === "quarantined")
        throw new ToolPolicyWriteError(
          "quarantined",
          `refusing to ${description}: policy document is quarantined (${loaded.reason}); reset to defaults first`,
        )
      return loaded.status === "ok" ? loaded.doc.records : []
    }
    for (const part of parts)
      await documentChain(policyFilePath(options.baseDir, part), async () => {
        // None is changed while one of them cannot be.
        parts.forEach(readable)
        try {
          await write.save(part, change(readable(part)))
        } catch (error) {
          throw new ToolPolicyWriteError("io", error instanceof Error ? error.message : String(error))
        }
      })
  }

  return {
    snapshot,
    // Review R1 #9: writes and deletes compare selectors after the K5 rename, as reads do, so a record saved under the
    // v1 name is replaced or removed through the new name instead of surviving next to it (a conflict ⇒ disabled).
    setRecord: (record, scope) =>
      mutate(scope, "write a record", (records) => {
        const key = selectorKey(renamedSelector(record.selector))
        return [
          ...renamedRecords(records).records.filter((item) => selectorKey(item.selector) !== key),
          { ...record, selector: renamedSelector(record.selector) },
        ]
      }),
    removeRecord: (selector, scope) =>
      mutate(scope, "remove a record", (records) => {
        const key = selectorKey(renamedSelector(selector))
        return renamedRecords(records).records.filter((item) => selectorKey(item.selector) !== key)
      }),
    reset: async (scope) => {
      const backups: { backup?: string }[] = []
      for (const part of partitions(scope)) backups.push(await documentChain(policyFilePath(options.baseDir, part), () => write.reset(part)))
      return backups.find((item) => item.backup !== undefined) ?? {}
    },
    partitionOf: partition,
  }
}

/** Production document root: `<XDG data>/opencode/codepuppy-tool-policy`, the same directory v1 used. */
export function defaultPolicyBaseDir(dataDir: string): string {
  return path.join(dataDir, "codepuppy-tool-policy")
}
