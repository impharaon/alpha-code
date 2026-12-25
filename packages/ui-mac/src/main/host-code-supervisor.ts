import { setNativePluginPackageState } from "./packages-store/native-sources"
import { EXTENSIONS_CONSENT_VERSION } from "../../../ext/host/main/codepuppy-ext-trust"
import type { HostCodeRuntimeView, RuntimePluginRefusal, HostCodeResult } from "../../../ext/host/shared/host-code"
import type { PluginPackageV2 } from "@codepuppy/kernel"
import { HOST_CODE_TIMING } from "../../../ext/host/shared/host-code"
import { packageAfterCommit, setPackageState, uninstallPackage } from "./packages-store/packages"
import type { HostCodeRecoveryRequest } from "../../../ext/host/shared/host-code"
import { randomUUID } from "node:crypto"
import { realpathSync } from "node:fs"
import { join } from "node:path"
import { pluginTreeDigest, type TreeNode } from "@codepuppy/kernel"
import type { EnginePurpose, HostCodeBeginRequest, HostCodeError, HostCodeSettle } from "../../../ext/host/shared/host-code"
import type { PackagesStore, Reader, Writer } from "./packages-store/index"
import { packageScope } from "./packages-store/packages"
import { verifyPackageTree } from "./packages-store/trees"
import { layoutPaths } from "../../../ext/host/main/user-data-layout"
import { seedPackageIds } from "./first-party-seed"
import { resourcesRoot } from "./runtime-resources"

type Failure = {
  purpose: EnginePurpose
  generation: number
  stage: "pre-ready" | "post-ready"
  cause: "engine-exit" | "startup-stall" | "heartbeat-lost"
}
type Decision = "existing" | "clean-restart" | "recovery"
type Engine = {
  purpose: EnginePurpose
  generation: number
  started: number
  lastBeat: number
  healthySince: number
  ready: boolean
  planned: boolean
  clean: boolean
  kill(): void
  failed?: Promise<Decision>
  stopping?: Promise<void>
  refusals: RuntimePluginRefusal[]
}

/** Main owns every checkpoint and failure. No timer or exception handler inside a plugin is trusted. */
export function createHostCodeSupervisor(deps: {
  store: PackagesStore
  userDataPath: string
  now?: () => number
  changed(): void
  failed(failure: Failure, decision: Decision): void
  log(line: string): void
}) {
  const now = deps.now ?? Date.now
  const engines = new Map<string, Engine>()
  const key = (purpose: EnginePurpose, generation: number) => `${purpose}:${generation}`
  let suspended = false
  let resumeUntil = 0
  let cleanNext = false
  let recoveryRequired = false
  let denyThirdParty = false
  const notified = new Set<string>()
  const notify = (failure: Failure, decision: Decision) => {
    const id = key(failure.purpose, failure.generation)
    if (notified.has(id)) return
    notified.add(id)
    deps.failed(failure, decision)
  }
  const quarantine = (db: Writer, attempts: { pkg: number; attempt_id: string }[], reason: string) => {
    for (const pkg of new Set(attempts.map((attempt) => attempt.pkg)))
      db.prepare(
        "UPDATE components SET enabled = 0, tripped_at = ?, trip_reason = ?, crash_count = crash_count + 1 WHERE pkg = ? AND kind = 'opencode-plugin' AND tripped_at IS NULL",
      ).run(new Date(now()).toISOString(), reason, pkg)
    for (const attempt of attempts)
      db.prepare(
        "UPDATE host_code_attempts SET phase = 'failed' WHERE attempt_id = ? AND phase IN ('importing','active','healthy')",
      ).run(attempt.attempt_id)
  }
  const attempts = (db: Reader | Writer, generation?: number) =>
    db
      .prepare(
        "SELECT pkg,attempt_id FROM host_code_attempts WHERE phase IN ('importing','active'" +
          (generation === undefined ? "" : ",'healthy'") +
          ")" +
          (generation === undefined ? "" : " AND engine_generation = ?"),
      )
      .all(...(generation === undefined ? [] : [generation]))
      .map((row) => ({ pkg: Number(row.pkg), attempt_id: String(row.attempt_id) }))
  const trip = async (selected: { pkg: number; attempt_id: string }[], reason: string) => {
    if (!selected.length) return false
    try {
      await deps.store.mutate(
        "host-code-quarantine",
        async () => {},
        (db) => {
          quarantine(db, selected, reason)
          return { value: undefined, afterCommit: [{ kind: "runtime-snapshot" }] }
        },
      )
      deps.changed()
    } catch {
      denyThirdParty = true
      deps.log("Host-code quarantine could not be persisted; the clean generation refuses all third-party code")
    }
    return true
  }
  const onEngineFailed = (failure: Failure): Promise<Decision> => {
    const engine = engines.get(key(failure.purpose, failure.generation))
    if (!engine || engine.planned || failure.purpose === "automation") return Promise.resolve("existing")
    if (engine.failed) return engine.failed
    engine.failed = (async () => {
      try {
        const selected = deps.store.read((db) => attempts(db, failure.generation))
        if (!(await trip(selected, failure.cause)) && !engine.clean) return "existing" as const
      } catch {
        denyThirdParty = true
      }
      if (engine.clean) {
        recoveryRequired = true
        return "recovery" as const
      }
      cleanNext = true
      return "clean-restart" as const
    })()
    void engine.failed.then((decision) => notify(failure, decision)).catch((error) => deps.log(String(error)))
    return engine.failed
  }
  const hasHostCodeAttempts = (purpose: EnginePurpose, generation: number) =>
    purpose === "interactive" && deps.store.read(db => attempts(db, generation).length > 0)
  return {
    hasHostCodeAttempts,
    onEngineFailed,
    generation: () =>
      deps.store.read((db) =>
        Number(
          db.prepare("SELECT coalesce(max(engine_generation),0) AS generation FROM host_code_attempts").get()
            ?.generation ?? 0,
        ),
      ),
    resetRecovery() {
      cleanNext = false
      recoveryRequired = false
    },
    requiresRecovery: () => recoveryRequired,
    refusesThirdParty: () => denyThirdParty,
    start(purpose: EnginePurpose, generation: number, kill: () => void) {
      const stamp = now()
      engines.set(key(purpose, generation), {
        purpose,
        generation,
        started: stamp,
        lastBeat: stamp,
        healthySince: stamp,
        ready: false,
        planned: false,
        clean: purpose === "interactive" && (cleanNext || recoveryRequired),
        refusals: [],
        kill,
      })
      if (purpose === "interactive") cleanNext = false
    },
    ready(purpose: EnginePurpose, generation: number) {
      const engine = engines.get(key(purpose, generation))
      if (engine) {
        engine.ready = true
        engine.lastBeat = now()
        engine.healthySince = now()
        deps.changed()
      }
    },
    async begin(purpose: EnginePurpose, generation: number, request: HostCodeBeginRequest) {
      const refuse = (code: HostCodeError) => ({ ok: false as const, code })
      const engine = engines.get(key(purpose, generation))
      if (
        !request ||
        typeof request.requestId !== "string" ||
        typeof request.packageId !== "string" ||
        typeof request.scopeKey !== "string" ||
        typeof request.entryId !== "string" ||
        typeof request.directory !== "string" ||
        !request.digest ||
        !["pinned", "observed"].includes(request.digest.kind)
      )
        return refuse("runtime-unavailable")
      if (purpose !== "interactive" || !engine || engine.planned || engine.failed || denyThirdParty)
        return refuse("runtime-unavailable")
      try {
        const directory = realpathSync(request.directory)
        return await deps.store.mutate(
          "host-code-attempt",
          async () => {},
          (db) => {
            if (engine.planned || engine.failed || denyThirdParty)
              return { value: refuse("runtime-unavailable"), afterCommit: [] }
            const row = db
              .prepare(
                "SELECT p.*, c.enabled, c.tripped_at, c.runtime_digest, g.pkg AS granted FROM packages p JOIN components c ON c.pkg = p.pkg LEFT JOIN grants g ON g.pkg = p.pkg AND g.capability = 'host-code' AND g.source_key = p.source_key AND g.manifest_digest = p.manifest_digest WHERE p.package_id = ? AND p.scope_key = ? AND c.kind = 'opencode-plugin' AND c.entry_id = ?",
              )
              .get(request.packageId, request.scopeKey, request.entryId)
            const result = (() => {
              if (!row || !row.granted) return refuse("consent-required")
              if (row.tripped_at) return refuse("quarantined")
              if (row.desired_state !== "enabled" || row.enabled !== 1) return refuse("consent-required")
              if (
                row.scope !== "global" &&
                (row.project_path !== directory ||
                  packageScope({ project: directory }).scopeKey !== row.scope_key ||
                  !db
                    .prepare(
                      "SELECT 1 FROM project_trust WHERE scope_key = ? AND project_path = ? AND decision = 'trusted' AND prompt_version = ?",
                    )
                    .get(String(row.scope_key), directory, EXTENSIONS_CONSENT_VERSION))
              )
                return refuse("project-untrusted")
              if (row.materialization === "copy") {
                if (request.digest.kind !== "pinned" || request.digest.runtimeDigest !== row.runtime_digest)
                  return refuse("integrity-mismatch")
                const tree = db
                  .prepare("SELECT * FROM package_files WHERE content_digest = ? ORDER BY path")
                  .all(String(row.runtime_digest))
                  .map(
                    (node): TreeNode =>
                      node.kind === "directory"
                        ? { path: String(node.path), kind: "directory", mode: Number(node.mode) }
                        : node.kind === "symlink"
                          ? { path: String(node.path), kind: "symlink", target: String(node.target) }
                          : {
                              path: String(node.path),
                              kind: "file",
                              mode: Number(node.mode),
                              bytes: Number(node.bytes),
                              digest: String(node.digest) as `sha256:${string}`,
                            },
                  )
                if (
                  !tree.length ||
                  pluginTreeDigest(tree) !== row.runtime_digest ||
                  tree.some((node) => node.kind === "symlink")
                )
                  return refuse("integrity-mismatch")
                verifyPackageTree(
                  join(layoutPaths(deps.userDataPath).runtime, String(row.runtime_digest).slice(7)),
                  tree,
                )
              } else if (request.digest.kind !== "observed" || realpathSync(String(row.source_key)) !== row.source_key)
                return refuse("source-changed")
              const attemptId = randomUUID()
              db.prepare(
                "INSERT INTO host_code_attempts (attempt_id,pkg,entry_id,directory,engine_generation,runtime_digest,started_at,phase) VALUES (?,?,?,?,?,?,?,'importing')",
              ).run(
                attemptId,
                row.pkg!,
                request.entryId,
                directory,
                generation,
                request.digest.kind === "pinned" ? request.digest.runtimeDigest : request.digest.entryDigest,
                new Date(now()).toISOString(),
              )
              return { ok: true as const, attemptId }
            })()
            return { value: result, afterCommit: [] }
          },
        )
      } catch {
        return refuse("integrity-mismatch")
      }
    },
    async settle(purpose: EnginePurpose, generation: number, request: HostCodeSettle) {
      const engine = engines.get(key(purpose, generation))
      if (
        purpose !== "interactive" ||
        !engine ||
        engine.planned ||
        engine.failed ||
        !request ||
        typeof request.attemptId !== "string" ||
        !["setup-complete", "load-failed"].includes(request.phase) ||
        (request.phase === "load-failed" && !["load-failed", "reserved-id"].includes(request.reason))
      )
        return
      const attempt = deps.store.read((db) =>
        db
          .prepare("SELECT pkg,attempt_id,phase FROM host_code_attempts WHERE attempt_id = ? AND engine_generation = ?")
          .get(request.attemptId, generation),
      )
      if (!attempt || !["importing", "active", "healthy"].includes(String(attempt.phase))) return
      if (request.phase === "setup-complete") {
        await deps.store.mutate(
          "host-code-attempt",
          async () => {},
          (db) => {
            db.prepare(
              "UPDATE host_code_attempts SET phase = 'active' WHERE attempt_id = ? AND phase = 'importing' AND NOT EXISTS (SELECT 1 FROM components WHERE pkg = host_code_attempts.pkg AND tripped_at IS NOT NULL)",
            ).run(request.attemptId)
            return { value: undefined, afterCommit: [] }
          },
        )
        deps.changed()
        return
      }
      await trip([{ pkg: Number(attempt.pkg), attempt_id: request.attemptId }], request.reason)
      // An exact import/setup failure has already been attributed; preserve that reason through the exit.
      if (engine.clean) return
      const decision = "clean-restart"
      engine.failed = Promise.resolve(decision)
      cleanNext = true
      notify({ purpose, generation, stage: engine.ready ? "post-ready" : "pre-ready", cause: "engine-exit" }, decision)
    },
    plannedStop(purpose: EnginePurpose, generation: number): Promise<void> {
      const engine = engines.get(key(purpose, generation))
      if (!engine) return Promise.resolve()
      if (engine.stopping) return engine.stopping
      engine.planned = true
      engine.stopping = deps.store.mutate(
        "host-code-attempt",
        async () => {},
        (db) => {
          if (purpose === "interactive")
            db.prepare(
              "UPDATE host_code_attempts SET phase = 'planned-stop' WHERE engine_generation = ? AND phase IN ('importing','active','healthy')",
            ).run(generation)
          return { value: undefined, afterCommit: [] }
        },
      ).catch(error => {
        engine.planned = false
        throw error
      })
      return engine.stopping
    },
    closed(purpose: EnginePurpose, generation: number) {
      const engine = engines.get(key(purpose, generation))
      if (engine) engine.failed ??= Promise.resolve("existing")
    },
    view(directory?: string): HostCodeRuntimeView[] {
      const scope = directory ? packageScope({ project: directory }) : undefined
      const live = [...engines.values()].filter(
        (engine) => engine.purpose === "interactive" && engine.ready && !engine.planned && !engine.failed,
      )
      return deps.store.read((db) =>
        db
          .prepare(
            "SELECT * FROM packages WHERE pkg IN (SELECT pkg FROM components WHERE kind='opencode-plugin') ORDER BY pkg",
          )
          .all()
          .filter((row) => row.scope === "global" || (scope && scope.scopeKey === row.scope_key))
          .map((row) => {
            const manifest = JSON.parse(String(row.manifest_json)) as PluginPackageV2
            const components = db
              .prepare("SELECT * FROM components WHERE pkg=? AND kind='opencode-plugin'")
              .all(row.pkg!)
            const tripped = components.find((component) => component.tripped_at !== null)
            const granted = !!db
              .prepare(
                "SELECT 1 FROM grants WHERE pkg=? AND capability='host-code' AND manifest_digest=? AND source_key=?",
              )
              .get(row.pkg!, row.manifest_digest!, row.source_key!)
            const trusted =
              row.scope === "global" ||
              !!db
                .prepare(
                  "SELECT 1 FROM project_trust WHERE scope_key=? AND project_path=? AND decision='trusted' AND prompt_version=?",
                )
                .get(row.scope_key!, row.project_path!, EXTENSIONS_CONSENT_VERSION)
            const refusal = live
              .flatMap((engine) => engine.refusals)
              .find(
                (item) =>
                  item.packageId === row.package_id &&
                  item.scopeKey === row.scope_key &&
                  (!directory || item.directory === directory),
              )
            const active =
              components
                .filter((component) => component.enabled === 1)
                .every((component) =>
                  live.some(
                    (engine) =>
                      !!db
                        .prepare(
                          "SELECT 1 FROM host_code_attempts WHERE pkg=? AND entry_id=? AND engine_generation=? AND phase IN ('active','healthy')",
                        )
                        .get(row.pkg!, component.entry_id!, engine.generation),
                  ),
                ) && components.some((component) => component.enabled === 1)
            const disabled =
              row.desired_state === "disabled" || (!tripped && components.every((component) => component.enabled !== 1))
            const state: HostCodeRuntimeView["state"] = disabled
              ? "disabled"
              : tripped
                ? "quarantined"
                : granted && trusted && !refusal && active
                  ? "normal"
                  : "pending"
            const reason: HostCodeRuntimeView["reason"] = !granted
              ? "consent-required"
              : !trusted
                ? "project-untrusted"
                : tripped && !disabled
                  ? "quarantined"
                  : disabled
                    ? "disabled"
                    : (refusal?.code ?? (!live.length ? "runtime-unavailable" : undefined))
            return {
              packageId: String(row.package_id),
              scopeKey: String(row.scope_key),
              ...(row.project_path ? { projectPath: String(row.project_path) } : {}),
              name: manifest.presentation?.displayName ?? manifest.name,
              sourceLabel: manifest.source.locator,
              revisionLabel:
                ("commit" in manifest.source ? manifest.source.commit : undefined) ??
                ("version" in manifest.source ? manifest.source.version : undefined) ??
                manifest.version ??
                manifest.source.locator,
              state,
              ...(reason ? { reason } : {}),
              ...(tripped
                ? {
                    tripReason: String(tripped.trip_reason) as HostCodeRuntimeView["tripReason"],
                    quarantinedAt: String(tripped.tripped_at),
                  }
                : {}),
            }
          }),
      )
    },
    async recover(request: HostCodeRecoveryRequest): Promise<HostCodeResult<{ packageId: string }>> {
      const refuse = (code: HostCodeError) => ({ ok: false as const, code })
      if (
        !request ||
        typeof request.packageId !== "string" ||
        typeof request.scopeKey !== "string" ||
        !["retry", "disable", "uninstall"].includes(request.action)
      )
        return refuse("runtime-unavailable")
      try {
        const row = deps.store.read((db) =>
          db
            .prepare("SELECT * FROM packages WHERE package_id = ? AND scope_key = ?")
            .get(request.packageId, request.scopeKey),
        )
        if (!row) return refuse("source-changed")
        const scope = row.scope === "global" ? ("global" as const) : { project: String(row.project_path) }
        const identity = packageScope(scope)
        if (identity.scopeKey !== row.scope_key) return refuse("project-changed")
        if (request.action === "uninstall") {
          await uninstallPackage(deps.store, request.packageId, scope, seedPackageIds(resourcesRoot()).has(request.packageId))
          deps.changed()
          return { ok: true as const, value: { packageId: request.packageId } }
        }
        if (request.action === "disable") {
          await setPackageState(deps.store, deps.userDataPath, request.packageId, scope, false)
          deps.changed()
          return { ok: true as const, value: { packageId: request.packageId } }
        }
        return await deps.store.mutate<void, HostCodeResult<{ packageId: string }>>(
          "host-code-retry",
          async () => {},
          (db) => {
            if (
              !db
                .prepare(
                  "SELECT 1 FROM grants WHERE pkg = ? AND capability = 'host-code' AND manifest_digest = ? AND source_key = ?",
                )
                .get(row.pkg!, row.manifest_digest!, row.source_key!)
            )
              return { value: refuse("consent-required"), afterCommit: [] }
            if (
              identity.scopeKey &&
              !db
                .prepare(
                  "SELECT 1 FROM project_trust WHERE scope_key = ? AND project_path = ? AND decision = 'trusted' AND prompt_version = ?",
                )
                .get(identity.scopeKey, identity.projectPath!, EXTENSIONS_CONSENT_VERSION)
            )
              return { value: refuse("project-untrusted"), afterCommit: [] }
            db.prepare(
              "UPDATE components SET tripped_at = NULL, trip_reason = NULL, enabled = 1 WHERE pkg = ? AND kind = 'opencode-plugin'",
            ).run(row.pkg!)
            db.prepare("UPDATE packages SET desired_state = 'enabled', updated_at = ? WHERE pkg = ?").run(
              new Date(now()).toISOString(),
              row.pkg!,
            )
            if (row.materialization === "link")
              setNativePluginPackageState(db, String(row.scope_key), String(row.source_key), "enabled")
            cleanNext = false
            recoveryRequired = false
            return {
              value: { ok: true as const, value: { packageId: request.packageId } },
              afterCommit: packageAfterCommit(identity),
            }
          },
        )
      } catch {
        return refuse("transaction-failed")
      }
    },
    async incompleteStart() {
      try {
        await trip(
          deps.store.read((db) => attempts(db)),
          "incomplete-start",
        )
      } catch {
        denyThirdParty = true
      }
    },
    heartbeat(purpose: EnginePurpose, generation: number, refusals?: unknown) {
      const engine = engines.get(key(purpose, generation))
      if (!engine || engine.planned || engine.failed || suspended) return
      if (Array.isArray(refusals)) {
        const next = refusals.filter(
          (item): item is RuntimePluginRefusal =>
            !!item &&
            typeof item === "object" &&
            typeof item.packageId === "string" &&
            typeof item.scopeKey === "string" &&
            typeof item.entryId === "string" &&
            typeof item.directory === "string" &&
            typeof item.code === "string",
        )
        if (JSON.stringify(next) !== JSON.stringify(engine.refusals)) {
          engine.refusals = next
          deps.changed()
        }
      }
      const stamp = now()
      if (stamp - engine.lastBeat > HOST_CODE_TIMING.heartbeatLost && stamp > resumeUntil) engine.healthySince = stamp
      engine.lastBeat = Math.max(stamp, resumeUntil)
    },
    async tick() {
      if (suspended) return
      for (const engine of engines.values()) {
        if (engine.planned || engine.failed) continue
        const stamp = now()
        const cause =
          !engine.ready && stamp - engine.started >= HOST_CODE_TIMING.startupStall
            ? "startup-stall"
            : engine.ready && stamp >= resumeUntil && stamp - engine.lastBeat >= HOST_CODE_TIMING.heartbeatLost
              ? "heartbeat-lost"
              : undefined
        if (cause && hasHostCodeAttempts(engine.purpose, engine.generation)) {
          const failure: Failure = {
            purpose: engine.purpose,
            generation: engine.generation,
            stage: engine.ready ? "post-ready" : "pre-ready",
            cause,
          }
          const decision = await onEngineFailed(failure)
          engine.kill()
          notify(failure, decision)
          continue
        }
        const cutoff = new Date(stamp - HOST_CODE_TIMING.healthy).toISOString()
        if (
          engine.purpose === "interactive" &&
          engine.ready &&
          stamp - engine.healthySince >= HOST_CODE_TIMING.healthy &&
          deps.store.read(
            (db) =>
              !!db
                .prepare(
                  "SELECT 1 FROM host_code_attempts WHERE engine_generation = ? AND phase = 'active' AND started_at <= ?",
                )
                .get(engine.generation, cutoff),
          )
        ) {
          await deps.store.mutate(
            "host-code-attempt",
            async () => {},
            (db) => {
              db.prepare(
                "UPDATE host_code_attempts SET phase = 'healthy' WHERE engine_generation = ? AND phase = 'active' AND started_at <= ?",
              ).run(engine.generation, cutoff)
              return { value: undefined, afterCommit: [] }
            },
          )
          deps.changed()
        }
      }
    },
    suspend() {
      suspended = true
    },
    resume() {
      suspended = false
      resumeUntil = now() + HOST_CODE_TIMING.resumeGrace
      for (const engine of engines.values()) {
        engine.started = now()
        engine.lastBeat = resumeUntil
        engine.healthySince = resumeUntil
      }
    },
  }
}

let current: ReturnType<typeof createHostCodeSupervisor> | undefined
export function bindHostCodeSupervisor(supervisor: ReturnType<typeof createHostCodeSupervisor>) {
  current = supervisor
}
export const hostCodeSupervisor = () => current
