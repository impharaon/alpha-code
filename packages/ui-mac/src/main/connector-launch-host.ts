import { realpathSync } from "node:fs"
import type { PinnedFileId } from "../../../util/src/codepuppy-pinned-files"
import { isDeepStrictEqual } from "node:util"
import { connectorDiagnosticTranscript, isConnectorLaunchFailure, isManagedFirstPartyBinding, parseConnectorLaunchSidecarMessage, type AppEndpointsV1, type ConnectorAppRef, type ContainerStartV1, type ContainerStartedV1, type ConnectorEgressEvidence, type CuaHostGrantV1, type ConnectorLaunchApi, type ConnectorLaunchMainMessage, type LauncherEnvironment, type LaunchIdentity, type ManagedFirstPartyBinding, type PinnedFileDelivery, type PinnedPreparationProgress, type PinnedFileProgress, type PinnedFileReply, type RuntimeDependencyFacts } from "../../../util/src/codepuppy-connector-launch"
import { createPinnedFileAuthority, readPinnedFiles } from "./pinned-files"
import { sanitizeTransportError } from "./codepuppy-artifact-download"

// A host keeps the same authority through sidecar replacements. Different canonical app-data roots do not share files.
const authorities = new Map<string, ReturnType<typeof createPinnedFileAuthority>>()
export function pinnedFileAuthority(userData: string) {
  const root = realpathSync(userData)
  const existing = authorities.get(root)
  if (existing) return existing
  const authority = createPinnedFileAuthority({ userData: root, manifest: readPinnedFiles() })
  authorities.set(root, authority)
  return authority
}

/** Only this generation's built-in IDs reach the downloader; paths/URLs never cross the port. */
export function createPinnedFileMainBridge(files: Pick<ReturnType<typeof createPinnedFileAuthority>, "ensureFile"> & { ensureEntry?: (id: PinnedFileId, binding: ManagedFirstPartyBinding, signal: AbortSignal, progress: (update: PinnedPreparationProgress) => void) => Promise<PinnedFileDelivery> }, sidecarGeneration: string, post: (message: PinnedFileReply | PinnedFileProgress) => void) {
  const pending = new Map<number, { controller: AbortController; result: Promise<void> }>()
  let stopped = false
  const send = (message: PinnedFileReply | PinnedFileProgress) => { if (!stopped) { try { post(message) } catch { /* The sidecar may have exited while I/O settled. */ } } }
  return {
    receive(value: unknown) {
      if (!value || typeof value !== "object" || !("type" in value) || !["codepuppy.pinned-file.ensure", "codepuppy.pinned-file.cancel"].includes(String(value.type))) return false
      if (stopped || !("id" in value) || typeof value.id !== "number" || !Number.isSafeInteger(value.id) || value.id <= 0) return true
      const id = value.id
      if (!("sidecarGeneration" in value) || typeof value.sidecarGeneration !== "string") return true
      if (value.sidecarGeneration !== sidecarGeneration) {
        send({ type: "codepuppy.pinned-file.result", id, sidecarGeneration: value.sidecarGeneration, delivery: { result: { ok: false, error: "cancelled" } } })
        return true
      }
      if (value.type === "codepuppy.pinned-file.cancel") {
        if (Object.keys(value).length === 3) pending.get(id)?.controller.abort()
        return true
      }
      const hasEntry = "entryFor" in value
      const entryFor = hasEntry && isManagedFirstPartyBinding(value.entryFor) ? value.entryFor : undefined
      if (Object.keys(value).length !== (hasEntry ? 5 : 4) || !("fileId" in value) || typeof value.fileId !== "string" || (hasEntry && (!entryFor || entryFor.sidecarGeneration !== sidecarGeneration))) {
        send({ type: "codepuppy.pinned-file.result", id, sidecarGeneration, delivery: { result: { ok: false, error: "unknown-file" }, failure: { kind: "other", detail: "invalid pinned file request" } } })
        return true
      }
      if (pending.has(id)) return true
      const controller = new AbortController()
      const fileId = value.fileId as PinnedFileId
      const result = Promise.resolve().then(() => entryFor
        ? files.ensureEntry ? files.ensureEntry(fileId, entryFor, controller.signal, (preparation) => send({ type: "codepuppy.pinned-file.progress", id, sidecarGeneration, preparation })) : { result: { ok: false as const, error: "unknown-file" as const }, failure: { kind: "other" as const, detail: "Managed entry preparation was not registered for this port" } }
        : files.ensureFile(fileId, controller.signal, (received, total) => send({ type: "codepuppy.pinned-file.progress", id, sidecarGeneration, received, total }))).then((delivery) => {
        pending.delete(id)
        send({ type: "codepuppy.pinned-file.result", id, sidecarGeneration, delivery })
      }, (error) => {
        pending.delete(id)
        send({ type: "codepuppy.pinned-file.result", id, sidecarGeneration, delivery: { result: { ok: false, error: "disk" }, failure: { kind: "disk", detail: sanitizeTransportError(error instanceof Error ? error.message : String(error)) } } })
      })
      pending.set(id, { controller, result })
      return true
    },
    async dispose() {
      stopped = true
      for (const entry of pending.values()) entry.controller.abort()
      await Promise.all([...pending.values()].map((entry) => entry.result))
      pending.clear()
    },
  }
}

/**
 * Main's end of the other §4.7 messages for one generation: core's changed snapshots into the current projection, the host's
 * requests answered by main's own authorities, egress evidence pushed to the attempt, and diagnostic queries by identity only.
 */
export function createConnectorLaunchMainBridge(input: {
  sidecarGeneration: string
  /** Main's own runtimeRoot; a diagnostic is accepted only at the file derived from its attempt there. */
  runtimeRoot: string
  changed: (snapshot: unknown) => boolean
  resolveAssets: () => Promise<LauncherEnvironment>
  runtimeDependencies: (identity: LaunchIdentity) => Promise<RuntimeDependencyFacts>
  beginEgress: (identity: LaunchIdentity) => Promise<{ proxyEnvironment: Record<string, string> }>
  endEgress: (identity: LaunchIdentity) => void
  /** DESIGN-connector-local-reach §4.4 (app-endpoints.ts): the app's open local endpoints now. Absent: none are granted. */
  appEndpoints?: (identity: LaunchIdentity, app: ConnectorAppRef) => Promise<AppEndpointsV1>
  /** §4.4 (container-connectors.ts): starts this attempt's container; `port` is the sidecar's end of its channel. */
  containerStart?: (identity: LaunchIdentity, start: ContainerStartV1) => Promise<{ started: ContainerStartedV1; port: unknown }>
  containerRelease?: (identity: LaunchIdentity) => void
  /** DESIGN-computer-use §4.2: the computer-use host's endpoint and a token for this bridge launch. Absent: no grant. */
  cuaHostGrant?: (identity: LaunchIdentity) => CuaHostGrantV1 & { revoke(): void }
  /** `transfer` carries a container's channel port with its reply (utilityProcess.postMessage). */
  post: (message: ConnectorLaunchMainMessage, transfer?: unknown[]) => void
}) {
  const diagnostics = new Map<number, { identity: LaunchIdentity; settle: (result: Awaited<ReturnType<ConnectorLaunchApi["diagnostic"]>>) => void }>()
  let next = 0
  let stopped = false
  const send = (message: ConnectorLaunchMainMessage, transfer?: unknown[]) => {
    if (stopped) return
    try {
      if (transfer) input.post(message, transfer)
      else input.post(message)
    } catch {
      /* The sidecar may have exited while main was answering. */
    }
  }
  const unavailable = { ok: false as const, error: "unavailable" as const }
  /** Each bridge launch's token, until the sidecar reports that launch ended (or this generation goes). */
  const cuaGrants = new Map<string, () => void>()
  const attemptKey = (identity: LaunchIdentity) => JSON.stringify([identity.directory, identity.server, identity.attempt])
  const grantCua = async (identity: LaunchIdentity): Promise<CuaHostGrantV1> => {
    if (!input.cuaHostGrant) throw new Error("computer use is unavailable")
    const { revoke, ...grant } = input.cuaHostGrant(identity)
    cuaGrants.get(attemptKey(identity))?.()
    cuaGrants.set(attemptKey(identity), revoke)
    return grant
  }
  return {
    receive(value: unknown): boolean {
      const message = parseConnectorLaunchSidecarMessage(value)
      if (!message) return false
      if (stopped) return true
      if (message.type === "codepuppy.connector-launch.changed") {
        input.changed(message.snapshot)
        return true
      }
      if (message.sidecarGeneration !== input.sidecarGeneration) return true
      if (message.type === "codepuppy.connector-launch.end-egress") {
        input.endEgress(message.identity)
        return true
      }
      if (message.type === "codepuppy.connector-launch.container-release") {
        input.containerRelease?.(message.identity)
        return true
      }
      if (message.type === "codepuppy.connector-launch.cua-host-revoke") {
        cuaGrants.get(attemptKey(message.identity))?.()
        cuaGrants.delete(attemptKey(message.identity))
        return true
      }
      if (message.type === "codepuppy.connector-launch.diagnostic.result") {
        const waiter = diagnostics.get(message.id)
        if (!waiter) return true
        diagnostics.delete(message.id)
        const result = message.result
        const expected = connectorDiagnosticTranscript(input.runtimeRoot, waiter.identity.attempt)
        waiter.settle(result.ok && (result.value.transcriptFile !== expected || !isDeepStrictEqual(result.value.identity, waiter.identity)) ? unavailable : result)
        return true
      }
      const request = message.request
      const reply = { type: "codepuppy.connector-launch.reply" as const, id: message.id, sidecarGeneration: input.sidecarGeneration }
      if (request.operation === "container-start") {
        const start = input.containerStart
        void (start ? start(request.identity, request.start) : Promise.reject(new Error("containers are unavailable"))).then(
          ({ started, port }) => (stopped ? (port as { close?: () => void }).close?.() : send({ ...reply, ok: true, value: started }, [port])),
          // A structured failure crosses as its JSON so the engine can tell Docker missing from Docker not running.
          (error) => send({ ...reply, ok: false, detail: isConnectorLaunchFailure(error)
            ? JSON.stringify("detail" in error && typeof error.detail === "string" ? { ...error, detail: sanitizeTransportError(error.detail) } : error)
            : sanitizeTransportError(error instanceof Error ? error.message : String(error)) }),
        )
        return true
      }
      const answer =
        request.operation === "resolve-assets"
          ? input.resolveAssets()
          : request.operation === "runtime-dependencies"
            ? input.runtimeDependencies(request.identity)
            : request.operation === "app-endpoints"
              ? input.appEndpoints?.(request.identity, request.app) ?? Promise.reject(new Error("app endpoints are unavailable"))
              : request.operation === "cua-host-grant"
                ? grantCua(request.identity)
                : input.beginEgress(request.identity)
      void answer.then(
        (result) => send({ type: "codepuppy.connector-launch.reply", id: message.id, sidecarGeneration: input.sidecarGeneration, ok: true, value: result }),
        (error) => send({ type: "codepuppy.connector-launch.reply", id: message.id, sidecarGeneration: input.sidecarGeneration, ok: false, detail: sanitizeTransportError(error instanceof Error ? error.message : String(error)) }),
      )
      return true
    },
    diagnostic(identity: LaunchIdentity): Promise<Awaited<ReturnType<ConnectorLaunchApi["diagnostic"]>>> {
      if (stopped) return Promise.resolve(unavailable)
      const id = ++next
      return new Promise((settle) => {
        diagnostics.set(id, { identity, settle })
        send({ type: "codepuppy.connector-launch.diagnostic", id, sidecarGeneration: input.sidecarGeneration, identity })
      })
    },
    evidence(value: ConnectorEgressEvidence) {
      send({ type: "codepuppy.connector-launch.egress-evidence", sidecarGeneration: input.sidecarGeneration, evidence: value })
    },
    dispose() {
      stopped = true
      for (const revoke of cuaGrants.values()) revoke()
      cuaGrants.clear()
      for (const waiter of diagnostics.values()) waiter.settle(unavailable)
      diagnostics.clear()
    },
  }
}
