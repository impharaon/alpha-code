// north-star:codepuppy-owned — the single pre-evaluation admission port, shared by engine and ext bundles.
import { createHash } from "node:crypto"
import { realpathSync } from "node:fs"
import { isAbsolute } from "node:path"
import { tryCodePuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"
import { runtimePluginPolicyNames } from "@opencode/util/codepuppy-npm-reify"
import type { RuntimePluginPackage, OpenCodePluginBinding } from "@opencode/schema/codepuppy-runtime-plugins"
import type { HostCodeError, HostCodeOutcome, RuntimePluginRefusal } from "@opencode/schema/codepuppy-runtime-plugins"

export type EnginePurpose = "interactive" | "automation"
export type RuntimePluginRef = { target: string; directory: string }
export type HostPluginAdmission =
  | { kind: "first-party" }
  | { kind: "refused"; code: HostCodeError | "automation" | "disabled" }
  | { kind: "admitted"; packageId: string; scopeKey: string; entryId: string; binding: OpenCodePluginBinding }
export type RuntimePluginHost = {
  purpose: EnginePurpose
  admit(ref: RuntimePluginRef): Promise<HostPluginAdmission>
  begin(
    admitted: Extract<HostPluginAdmission, { kind: "admitted" }>,
    directory: string,
  ): Promise<{ ok: true; attemptId: string } | { ok: false; code: HostCodeError }>
  settle(attemptId: string, outcome: HostCodeOutcome): Promise<void>
}
type SnapshotPackage = RuntimePluginPackage
type SnapshotEntry = SnapshotPackage["entries"][number]
const slot = Symbol.for("codepuppy.runtime-plugins.v1")
const marker = Symbol.for("codepuppy.runtime-plugin-attempt.v1")
const scope = globalThis as typeof globalThis & {
  [slot]?: {
    host?: RuntimePluginHost
    packages: readonly SnapshotPackage[]
    policies: Map<string, (resources: readonly string[]) => boolean>
    refusals: Map<string, RuntimePluginRefusal>
  }
}
const state: NonNullable<(typeof scope)[typeof slot]> = (scope[slot] ??= { packages: [], policies: new Map(), refusals: new Map() })
const policies = state.policies

export function runtimePluginRefused(admitted: Extract<HostPluginAdmission, { kind: "admitted" }>, directory: string, code: HostCodeError) {
  state.refusals.set(JSON.stringify([admitted.packageId, admitted.scopeKey, admitted.entryId, directory]), { packageId: admitted.packageId, scopeKey: admitted.scopeKey, entryId: admitted.entryId, directory, code })
}
export const runtimePluginRefusals = () => [...state.refusals.values()]

/** Core owns policy interpretation; the project fan-out consumes this same Location's evaluated statements. */
export function bindRuntimePluginPolicy(directory: string, allow: (resources: readonly string[]) => boolean) {
  policies.set(directory, allow)
}
export async function runtimePluginPolicyAllowed(ref: RuntimePluginRef, admission: HostPluginAdmission) {
  const policy = policies.get(ref.directory)
  const allowed = policy?.(await runtimePluginPolicyResources(ref, admission)) ?? false
  if (!allowed && admission.kind === "admitted") runtimePluginRefused(admission, ref.directory, policy ? "policy-denied" : "runtime-unavailable")
  return allowed
}

export function bindRuntimePluginHost(host: RuntimePluginHost): void {
  if (state.host) throw new Error("RuntimePluginHost is already bound")
  state.host = host
}
export function runtimePluginHost(): RuntimePluginHost | undefined {
  return state.host
}

export function projectable(
  pkg: SnapshotPackage,
  entry: SnapshotEntry,
  location: { directory: string; trusted: boolean },
): boolean {
  return (
    entry.hostCode?.materialization === "copy" &&
    entry.enabled &&
    !entry.tripped &&
    (pkg.scope === "global" ||
      (location.trusted &&
        pkg.scope.scopeKey === directoryKey(location.directory) &&
        pkg.scope.projectPath === location.directory))
  )
}
export function runtimePluginTargets(location: { directory: string; trusted: boolean }): string[] {
  return state.host?.purpose === "interactive"
    ? state.packages.flatMap((pkg) =>
        pkg.entries.flatMap((entry) =>
          projectable(pkg, entry, location) && entry.hostCode?.materialization === "copy"
            ? [entry.hostCode.loadTarget]
            : [],
        ),
      )
    : []
}
export function firstPartyRuntimePlugin(target: string): boolean {
  const entry = tryCodePuppyBootstrap()?.paths.extPlugin
  if (!entry || !isAbsolute(target)) return false
  try {
    return realpathSync(target) === realpathSync(entry)
  } catch {
    return false
  }
}
export async function admitRuntimePlugin(ref: RuntimePluginRef): Promise<HostPluginAdmission> {
  if (firstPartyRuntimePlugin(ref.target)) return { kind: "first-party" }
  if (!state.host) return { kind: "refused", code: "runtime-unavailable" }
  return state.host.admit(ref)
}
export async function runtimePluginPolicyResources(
  ref: RuntimePluginRef,
  admitted: HostPluginAdmission,
): Promise<string[]> {
  const resources = [ref.target, ...(admitted.kind === "admitted" ? admitted.binding.policyResources : [])]
  if (admitted.kind === "admitted" && admitted.binding.materialization === "copy")
    resources.push(admitted.binding.loadTarget)
  const real = resources.flatMap((resource) => {
    if (!isAbsolute(resource)) return []
    try {
      return [realpathSync(resource)]
    } catch {
      return []
    }
  })
  return [...new Set((await Promise.all([...resources, ...real].map(runtimePluginPolicyNames))).flat())]
}
export function markRuntimePluginGeneration<T extends object>(generation: T, attemptId: string): T {
  Object.defineProperty(generation, marker, { value: attemptId, enumerable: true })
  return generation
}
export function runtimePluginAttempt(generation: object): string | undefined {
  return (generation as { [marker]?: string })[marker]
}

/** Snapshot is captured for this process generation; all host-code state changes replace the process. */
export function createRuntimePluginHost(input: {
  purpose: EnginePurpose
  snapshot: {
    packages: readonly SnapshotPackage[]
    projectTrust: readonly { scopeKey: string; projectPath: string; decision: "trusted" | "denied" }[]
  }
  begin: RuntimePluginHost["begin"]
  settle: RuntimePluginHost["settle"]
}): RuntimePluginHost {
  state.packages = input.snapshot.packages
  return {
    purpose: input.purpose,
    async admit(ref) {
      if (firstPartyRuntimePlugin(ref.target)) return { kind: "first-party" }
      if (input.purpose === "automation") return { kind: "refused", code: "automation" }
      if (!isAbsolute(ref.target)) return { kind: "refused", code: "managed-install-required" }
      const trusted = input.snapshot.projectTrust.some(
        (item) =>
          item.projectPath === ref.directory &&
          item.scopeKey === directoryKey(ref.directory) &&
          item.decision === "trusted",
      )
      for (const pkg of input.snapshot.packages) {
        for (const item of pkg.entries) {
          const binding = item.hostCode
          if (!binding) continue
          const target = binding.materialization === "copy" ? binding.loadTarget : binding.sourceKey
          const actual =
            binding.materialization === "copy"
              ? ref.target
              : (() => {
                  try {
                    return realpathSync(ref.target)
                  } catch {
                    return undefined
                  }
                })()
          if (target !== actual) continue
          if (
            pkg.scope !== "global" &&
            (pkg.scope.scopeKey !== directoryKey(ref.directory) || pkg.scope.projectPath !== ref.directory || !trusted)
          )
            return { kind: "refused", code: "project-untrusted" }
          if (!pkg.grants.includes("host-code")) return { kind: "refused", code: "consent-required" }
          if (item.tripped) return { kind: "refused", code: "quarantined" }
          if (
            !item.enabled ||
            (binding.materialization === "copy" && !projectable(pkg, item, { directory: ref.directory, trusted }))
          )
            return { kind: "refused", code: "disabled" }
          return {
            kind: "admitted",
            packageId: pkg.packageId,
            scopeKey: pkg.scope === "global" ? "" : pkg.scope.scopeKey,
            entryId: item.entry.id,
            binding,
          }
        }
      }
      return { kind: "refused", code: "consent-required" }
    },
    begin: async (admitted, directory) => {
      const result = await input.begin(admitted, directory)
      if (!result.ok) runtimePluginRefused(admitted, directory, result.code)
      if (result.ok) state.refusals.delete(JSON.stringify([admitted.packageId, admitted.scopeKey, admitted.entryId, directory]))
      return result
    },
    settle: input.settle,
  }
}

function directoryKey(directory: string) {
  return createHash("sha256").update(directory).digest("hex")
}
