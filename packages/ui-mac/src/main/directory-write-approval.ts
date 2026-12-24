import { mkdirSync, statSync } from "node:fs"
import { dirname } from "node:path"
import { randomUUID } from "node:crypto"
import type { PermissionRequest } from "../shared/engine-types"
import { canonicalJson, requestFingerprint } from "../shared/permission-fingerprint"
import { directoryAccessMetadata, type DirectoryAccessDescriptionInput, type DirectoryAccessDescription, type DirectoryAccessTarget, type DirectoryWriteApproval, type DirectoryWriteApprovalResult, type WriteApprovalKind } from "../../../ext/host/shared/directory-write-approval"
import { plannedWritableTarget, plannedWriteCovered, planWriteApproval } from "./process-fence-plan"
import { fenceRealpath, LOCAL_SIDECAR_SERVER_KEY, type WorkspaceDirectoryInput } from "../../../ext/host/main/process-fence-profile"
import type { FenceWorkspaceTracker } from "./process-fence-workspaces"
import type { WriteScopeReply } from "../../../ext/host/main/codepuppy-sidecar-messages"
import type { SidecarListener } from "./server"

type ScopeAnswer = Extract<WriteScopeReply["result"], { targets: unknown }>["targets"][number]

export function createDirectoryWriteApproval(deps: {
  eligibility: WorkspaceDirectoryInput
  tracker: Pick<FenceWorkspaceTracker, "userOpened" | "grantWrite" | "grantNewPath" | "ancestorsRewritable">
  sidecar: () => SidecarListener | null
  current: (sessionID: string, requestID: string) => Promise<PermissionRequest | undefined>
}) {
  type Snapshot = { input: DirectoryAccessDescriptionInput; renderer: number; generation: SidecarListener; fingerprint: string; description: DirectoryAccessDescription; anchors: readonly { path: string; dev: string; ino: string }[]; kinds: readonly WriteApprovalKind[] }
  const snapshots = new Map<string, Snapshot>()
  const decisions = new Map<string, { identity: string; generation: SidecarListener | null; pending: Promise<DirectoryWriteApprovalResult> }>()
  const describe = (target: string) => {
    const planned = plannedWritableTarget(target, (p) => fenceRealpath(p))
    let ancestor = planned.target
    while (planned.missing.has(ancestor)) ancestor = dirname(ancestor)
    const stat = statSync(ancestor, { bigint: true })
    return { planned, anchor: { path: ancestor, dev: String(stat.dev), ino: String(stat.ino) } }
  }
  // NP1 per target (design v7 NP3): a new path directly in HOME is shown and granted as itself (anchored at HOME); anything
  // else as its folder, as before. A target that cannot be approved is shown as its folder and refused at the click.
  // One authority (D23; code review r1 F2): a folder this generation's scope answer asks for — the frozen node itself included,
  // never its parent — is judged as that folder; any other answer, or none, keeps the request's own target.
  const judge = (target: DirectoryAccessTarget, answer?: ScopeAnswer) => {
    const asked = answer?.outcome === "needs-approval" && answer.kind === "directory" ? { absolute: answer.realDirectory, directory: answer.realDirectory } : target
    const scope = planWriteApproval(deps.eligibility, asked)
    const kind: WriteApprovalKind = scope.eligible ? scope.kind : "directory"
    return { scope, kind, shown: describe(scope.eligible && scope.kind === "new-path" ? scope.root : asked.directory) }
  }
  const current = async (input: Omit<DirectoryAccessDescriptionInput, "targets">) => {
    const request = await deps.current(input.sessionID, input.requestID)
    if (!request) return
    const metadata = directoryAccessMetadata(request.metadata)
    const fingerprint = await requestFingerprint(request)
    if (request.sessionID !== input.sessionID || request.permission !== "external_directory" || !metadata || metadata.access !== "write" || input.requestFingerprint !== fingerprint) throw new Error("conflict")
    return { request, metadata, fingerprint }
  }
  return {
    async describeDirectoryAccess(input: DirectoryAccessDescriptionInput, renderer: number): Promise<DirectoryAccessDescription> {
      if (input.server !== LOCAL_SIDECAR_SERVER_KEY) throw new Error("not local")
      const generation = deps.sidecar()
      if (!generation) throw new Error("expired")
      const facts = await current(input)
      if (!facts) throw new Error("expired")
      if (canonicalJson(facts.metadata.targets) !== canonicalJson(input.targets)) throw new Error("conflict")
      // A description can be refreshed without accumulating snapshots for the same displayed request.
      for (const [id, snapshot] of snapshots) if (snapshot.renderer === renderer && snapshot.input.requestID === input.requestID) snapshots.delete(id)
      // The scope cannot answer now: shown as before, and the click (which reads it again) refuses.
      const reply = await generation.readWriteScope({ access: "write", targets: input.targets })
      const answers = "error" in reply ? [] : reply.targets
      const resolved = input.targets.map((target, index) => {
        const { kind, shown } = judge(target, answers[index])
        const file = plannedWritableTarget(target.absolute, (p) => fenceRealpath(p))
        return { target: { ...target, realDirectory: shown.planned.target, realTarget: file.target, dev: shown.anchor.dev, ino: shown.anchor.ino }, anchor: shown.anchor, kind }
      })
      const description = { snapshotID: randomUUID(), targets: resolved.map((item) => item.target) }
      snapshots.set(description.snapshotID, { input: structuredClone(input), renderer, generation, fingerprint: facts.fingerprint, description, anchors: resolved.map((item) => item.anchor), kinds: resolved.map((item) => item.kind) })
      return description
    },
    approveDirectoryWrite(input: DirectoryWriteApproval, renderer: number): Promise<DirectoryWriteApprovalResult> {
      const identity = canonicalJson({ ...input, renderer })
      const previous = decisions.get(input.decisionID)
      if (previous) return previous.identity === identity && previous.generation === deps.sidecar() ? previous.pending : Promise.resolve({ outcome: "conflict" })
      const pending = (async (): Promise<DirectoryWriteApprovalResult> => {
        const snapshot = snapshots.get(input.snapshotID)
        const generation = deps.sidecar()
        if (!snapshot || !generation) return { outcome: "expired" }
        if (snapshot.renderer !== renderer || input.server !== snapshot.input.server || input.sessionID !== snapshot.input.sessionID || input.requestID !== snapshot.input.requestID || input.requestFingerprint !== snapshot.input.requestFingerprint || (input.decision !== "once" && input.decision !== "always")) return { outcome: "conflict" }
        const facts = await current(input)
        if (!facts) return { outcome: "expired" }
        if (input.decision === "always" && !facts.request.always.length) return { outcome: "conflict" }
        if (facts.fingerprint !== snapshot.fingerprint || generation !== snapshot.generation || generation !== deps.sidecar()) return { outcome: "conflict" }
        if (!generation.fenced) return { outcome: "no-fence" }
        // The engine can cancel or time out the request, or the sidecar can be replaced, while anything here waits: each folder is
        // prepared, registered and granted only while the request is still the one approved, on this generation.
        const stale = async (): Promise<DirectoryWriteApprovalResult | undefined> => {
          const again = await current(input)
          if (!again) return { outcome: "expired" }
          if (again.fingerprint !== snapshot.fingerprint || generation !== deps.sidecar()) return { outcome: "conflict" }
        }
        const scope = await generation.readWriteScope({ access: "write", targets: snapshot.input.targets })
        if ("error" in scope) return { outcome: "failed", reason: "grant-failed" }
        if (scope.targets.some((target) => target.outcome === "protected")) return { outcome: "failed", reason: "protected-config" }
        // Writable now (another card granted it meanwhile): nothing to compare or grant (design v7 NP3 step 2, §5 concurrency).
        const open = snapshot.input.targets.flatMap((target, index) => (scope.targets[index]?.outcome === "writable" || scope.targets[index]?.outcome === "fixed" ? [] : [index]))
        const prepared = open.map((index) => {
          const actual = judge(snapshot.input.targets[index]!, scope.targets[index])
          if (actual.kind !== snapshot.kinds[index] || canonicalJson(actual.shown.anchor) !== canonicalJson(snapshot.anchors[index]) || actual.shown.planned.target !== snapshot.description.targets[index]!.realDirectory) throw new Error("conflict")
          return actual
        })
        // Validate every displayed identity before any directory is prepared or registered.
        for (const item of prepared) if (!item.scope.eligible) return { outcome: "failed", reason: item.scope.reason === "not-a-directory" ? "grant-failed" : item.scope.reason }
        const refused = (reason: string | undefined): DirectoryWriteApprovalResult => ({ outcome: "failed", reason: reason === "home-or-app-state" || reason === "protected-config" ? reason : "grant-failed" })
        for (const item of prepared) {
          const location = item.shown.planned.target
          if (plannedWriteCovered(generation.generationWrites, item.shown.planned, "directory")) continue
          const ended = await stale()
          if (ended) return ended
          if (item.kind === "new-path") {
            // Issued as itself: never created first, never registered as an opened folder (BR-08 v8).
            const result = await deps.tracker.grantNewPath({ server: input.server, path: location }, generation)
            if (result.grant !== "granted") return refused(result.reason)
            continue
          }
          // D22: main creates the folder only while no ancestor can be rewritten by fenced code (mkdir would follow a link put
          // there), and registers that very path (exact: a link put in its place meanwhile is not-a-directory, never followed).
          if (deps.tracker.ancestorsRewritable(location, generation)) return refused(undefined)
          mkdirSync(location, { recursive: true })
          const registered = deps.tracker.userOpened.register({ server: input.server, directory: location, exact: true })
          if (!registered.eligible) return refused(registered.reason)
          const result = await deps.tracker.grantWrite({ server: input.server, directory: registered.directory }, generation)
          if (result.grant !== "granted") return refused(result.reason)
        }
        return (await stale()) ?? { outcome: "granted" }
      })().catch((error): DirectoryWriteApprovalResult => error instanceof Error && error.message === "conflict" ? { outcome: "conflict" } : { outcome: "failed", reason: "grant-failed" })
      decisions.set(input.decisionID, { identity, generation: deps.sidecar(), pending })
      // A native failure remains retryable with the same human decision; successful OS grants cannot be undone.
      void pending.then((result) => { if (result.outcome === "failed") decisions.delete(input.decisionID) })
      return pending
    },
    forgetRenderer(renderer: number) { for (const [id, snapshot] of snapshots) if (snapshot.renderer === renderer) snapshots.delete(id) },
  }
}
