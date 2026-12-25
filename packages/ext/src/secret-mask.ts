import { readExecutionFile } from "./execution"
import { restoreEnvMutation, type EnvMutation, type EnvSnapshot } from "./secret-mutations"
import { ShellResult } from "../../core/src/shell/result"
import { projectEnvDiff } from "./secret-diff"
import { constants } from "node:fs"
import { access, open, stat, unlink } from "node:fs/promises"
import { randomUUID } from "node:crypto"
import type { ShellCapture } from "@opencode/plugin/promise/shell"
import { createSecretSpool, type SecretSpool } from "./secret-spool"
import { createSecretStream } from "./secret-stream"
import path from "node:path"
import { Option, Schema } from "effect"
import { secretRefreshClass, type SecretRefreshClass, type ToolFacts } from "./policy/identity"
import { UNATTENDED_DENIAL_KEY, UnattendedDenial, unattendedDenialCopy } from "../../schema/src/codepuppy-unattended"
import { credentialValues, envAssignments, envSecret } from "./secret-values"
import { projectSecretRead } from "./secret-read"
import { isUtf8 } from "node:buffer"
import { fileURLToPath } from "node:url"
import { Error as ToolError, type ToolEditor, type ToolContext } from "@opencode/plugin/promise/tool"
// Type only: a runtime relative import of the schema tool module splits Tool.Error from Core's in the engine.
import type { Tool } from "../../schema/src/tool"
import { ProtectedFiles } from "../../schema/src/codepuppy-protected-files"
import { stripAnsi } from "./ansi"
import { toolCallKey } from "./policy/identity"
import { DISPLAY_KEY } from "./policy/display"
import { parseToolDisplaySnapshot, type ToolDisplaySnapshotV1 } from "../../schema/src/tool-identity"
import { isStaticToolFailureText } from "./context-injection"
import { createSecretFiles, resolveProtectedFile, type CredentialStorePaths, type SecretRefreshReport } from "./secret-files"
import {
  reportSecretMaskDiagnostic,
  secretMaskDiagnostic,
  secretMaskFailure,
  type SecretMaskDiagnose,
  type SecretMaskOutcome,
  type SecretMaskPhase,
  type SecretMaskSourceKind,
} from "./secret-diagnostics"

export type MaskCall = { sessionID: string; messageID: string; id: string }
/**
 * DESIGN-v033 §4.11.2 (#1943, #1960), §10 R25: where a hidden call's trusted execution facts come from — the policy and
 * the attachments this session staged, never the tool's own payload (S1-S3).
 */
export type SecretMaskTrust = {
  /** The policy's display snapshot for this call (policy/display.ts); revalidated, a tool's own `codepuppyDisplay` never counts. */
  readonly displayOf?: (call: MaskCall) => unknown
  /** The staged relative path when `path` is an attachment this session staged (attachment-reader-hooks.ts); else undefined. */
  readonly attachmentOf?: (sessionID: string, path: unknown) => string | undefined
}
/** One Code Mode inner call as a trusted fact: its qualified tool path, its status, and a staged attachment it read. */
type TrustedToolCall = { tool: string; status: "running" | "completed" | "error"; attachment?: string }
const QUALIFIED_TOOL = /^[A-Za-z0-9_-]+(\.[A-Za-z0-9_-]+)+$/
const INNER_STATUSES: ReadonlySet<string> = new Set(["running", "completed", "error"])
type CallState = {
  kind: "tool" | "execute"
  failed: boolean
  /** #1994 §4.4.2 point 7: how often this call's output needs a fresh collection; from the policy's verified snapshot. */
  refreshClass: SecretRefreshClass
  /** The turn this call belongs to: a refresh is shared only within one turn. */
  turn: string
  /** §4.4.2 point 6: masking steps of this call now running; a terminal event never drops the state under one of them. */
  refs: number
  /** The engine reported the call finished; its state stays until its own terminal masking runs, or it can no longer. */
  released?: boolean
  /** Between begin and its end, the call may write to disk: no read tool reuses a refresh meanwhile. */
  mutating?: boolean
  /** The policy's snapshot, taken before this call's first refresh (design §4.11.2). */
  display?: ToolDisplaySnapshotV1
  /** Code Mode only: the inner calls as trusted facts, taken before each refresh. */
  toolCalls?: TrustedToolCall[]
  /** Code Mode only: the grounding sentences the policy gave its inner calls (design §4.12), for this call's fallback. */
  innerNotes?: Set<string>
  last?: Tool.Metadata
  published?: Tool.Metadata
  publish?: ToolContext["progress"]
  runtime?: Record<string, unknown>
  mutations?: EnvSnapshot[]
  read?: { before?: string; requested: string; target: string }
}
const WRAPPED = Symbol("secret-progress")

export function createSecretMask(
  roots: ProtectedFiles.ProtectedRoots,
  credentialStores: CredentialStorePaths = [],
  diagnose: SecretMaskDiagnose = reportSecretMaskDiagnostic,
  trust: SecretMaskTrust = {},
) {
  const files = createSecretFiles(roots, credentialStores, diagnose)
  // DESIGN-v033 §4.10: each catch that hides a call or withholds a capture leaves one closed-set record (no message text).
  const failed = (phase: SecretMaskPhase, outcome: SecretMaskOutcome, cause: unknown, sourceKind: SecretMaskSourceKind, tool?: string) =>
    diagnose(secretMaskDiagnostic({ phase, outcome, cause, sourceKind, tool }))
  const calls = new Map<string, CallState>()
  // Design §10 SPEC5-03, #1994 §4.4.2 point 6: Location release takes no new calls; the calls already running, and the shell
  // captures inside them, finish masking, and only the last call clears the values. A capture still open then (a shell
  // that outlived its call) can no longer be told its end: its spool is closed and its later phases are withheld.
  let closing = false
  const settle = () => {
    if (!closing || calls.size > 0) return
    for (const [id, state] of captures) {
      captures.delete(id)
      void state.stream.dispose()
      void state.raw.dispose()
    }
    files.dispose()
  }
  // §4.4.2 point 7: one completed refresh is shared by the verified read tools of the same turn while nothing that may write
  // to disk is running and the credential table is unchanged; anything that may write advances the epoch.
  let epoch = 0
  let mutating = 0
  let shared: { turn: string; epoch: number; report: SecretRefreshReport } | undefined
  const reusable = (refreshClass: SecretRefreshClass) => refreshClass === "state-read" || refreshClass === "managed-catalog"
  const refreshFor = async (call: MaskCall | undefined, refreshClass: SecretRefreshClass): Promise<SecretRefreshReport> => {
    if (call && reusable(refreshClass) && mutating === 0 && shared?.turn === call.messageID && shared.epoch === epoch && files.current()) return shared.report
    const started = epoch
    const report = await files.refresh()
    if (call && epoch === started) shared = { turn: call.messageID, epoch, report }
    return report
  }
  /**
   * While a protected file's values could not be established (a read error, or a version that does not parse), only the
   * verified read tools keep their output; anything that may print a file is hidden for this call (§4.4.3).
   */
  const uncoveredGuard = (report: SecretRefreshReport, refreshClass: SecretRefreshClass) => {
    if (report.uncovered !== undefined && !reusable(refreshClass)) throw report.uncovered
  }
  /** As `uncoveredGuard`, and the same during a store's writer lock, whose earlier values are all this refresh has. */
  const coverageGuard = (report: SecretRefreshReport, refreshClass: SecretRefreshClass) => {
    uncoveredGuard(report, refreshClass)
    if (report.deferred && !reusable(refreshClass)) throw secretMaskFailure("SQLITE_BUSY", "A credential store is held by a writer")
  }
  const endMutating = (state: CallState) => {
    if (!state.mutating) return
    state.mutating = false
    mutating--
    epoch++
  }
  const drop = (call: MaskCall, state: CallState) => {
    endMutating(state)
    if (calls.get(toolCallKey(call)) === state) calls.delete(toolCallKey(call))
  }
  /** Released calls whose terminal masking can no longer come: an earlier turn's, or any once the Location is closing. */
  const sweep = (turn?: string) => {
    for (const [key, state] of calls)
      if (state.released && state.refs === 0 && (closing || state.turn !== turn)) {
        endMutating(state)
        calls.delete(key)
      }
  }
  // After release only the calls already running (and their Code Mode children) produce output; any other is withheld.
  const admitted = (call: MaskCall) => !closing || calls.has(toolCallKey(call))
  const views = new WeakMap<object, () => Tool.Result>()
  type Capture = { raw: SecretSpool; stream: ReturnType<typeof createSecretStream>; publish: ShellCapture["publish"] }
  const captures = new Map<string, Capture>()
  const stateOf = (call: MaskCall, tool: string) => {
    const state = calls.get(toolCallKey(call))
    return state?.kind === "execute" && tool !== "execute" ? undefined : state
  }
  const text = (value: string) =>
    Buffer.from(
      replaceSecretBytes(
        Buffer.from(stripAnsi(value)),
        files.values().flatMap((value) => {
          if (!isUtf8(value)) return []
          const normalized = Buffer.from(stripAnsi(Buffer.from(value).toString()))
          return normalized.length ? [normalized] : []
        }),
      ),
    ).toString()
  const project = (value: unknown, seen = new Set<object>()): unknown => {
    if (typeof value === "string") return text(value)
    if (typeof value === "number" || typeof value === "boolean")
      return text(String(value)) === String(value) ? value : ProtectedFiles.REDACTED
    if (typeof value === "function" || typeof value === "symbol" || typeof value === "bigint")
      throw secretMaskFailure("PAYLOAD_SHAPE", "Invalid dynamic tool payload", "tool-payload")
    if (typeof value !== "object" || value === null) return value
    if (seen.has(value)) throw secretMaskFailure("PAYLOAD_SHAPE", "Cyclic tool payload", "tool-payload")
    seen.add(value)
    try {
      if (Array.isArray(value)) return value.map((item) => project(item, seen))
      const result: Record<string, unknown> = Object.create(null)
      for (const [key, child] of Object.entries(value)) {
        const name = text(key)
        if (Object.hasOwn(result, name)) return ProtectedFiles.REDACTED
        Object.defineProperty(result, name, { value: project(child, seen), enumerable: true })
      }
      return result
    } finally {
      seen.delete(value)
    }
  }
  // The engine's decline class, from a rejection of the engine's own permission assert (see `engineDecline`).
  const declinePrototypes = new Set<object>()
  const permissionCause = (cause: unknown, mode: "mask" | "hide", seen = new Set<object>()): unknown => {
    if (!cause || typeof cause !== "object" || seen.has(cause)) return undefined
    seen.add(cause)
    const source = cause as { _tag?: string; error?: unknown; message?: string; reason?: string; feedback?: string; rules?: unknown; permission?: string; resources?: unknown }
    // A plain decline ends the step only while the engine recognises its class (PermissionDomain.assert). Only that class,
    // learned from the engine's own assert (`engineDecline`), is kept — rebuilt, so nothing a tool attached survives; a
    // tag string alone proves nothing and is dropped.
    if (source._tag === "Permission.DeclinedError")
      return declinePrototypes.has(Object.getPrototypeOf(cause)) ? Object.create(Object.getPrototypeOf(cause), { _tag: { value: source._tag, enumerable: true, configurable: true, writable: true } }) : undefined
    if (source._tag !== "Permission.BlockedError" && source._tag !== "Permission.CorrectedError")
      return permissionCause(source.error, mode, seen)
    const fields = mode === "hide"
      ? { rules: [], permission: source.permission, resources: [], reason: ProtectedFiles.MASKING_FAILED_TEXT, feedback: ProtectedFiles.MASKING_FAILED_TEXT, message: ProtectedFiles.MASKING_FAILED_TEXT }
      : project(Object.fromEntries(Object.entries(source).filter(([key]) => ["rules", "permission", "resources", "reason", "feedback"].includes(key)))) as Record<string, unknown>
    // Preserve the engine's actual class prototype across the separately bundled extension boundary.
    return Object.create(Object.getPrototypeOf(cause), Object.fromEntries(Object.entries({ ...fields, _tag: source._tag }).map(([key, value]) => [key, { value, enumerable: true, configurable: true, writable: true }])))
  }
  // Design §4.11.2, S2: whatever `codepuppyDisplay` the payload carries is dropped; only the policy's snapshot for this
  // call (taken at begin) is attached. A plugin tool outside the display wrapper can report its own through progress.
  const metadata = (value: Tool.Metadata | undefined, state: CallState | undefined): Tool.Metadata => {
    const { [DISPLAY_KEY]: _, ...dynamic } = value ?? {}
    const masked = project(dynamic)
    return {
      ...(typeof masked === "object" && masked !== null ? masked : { output: ProtectedFiles.REDACTED }),
      ...(state?.display === undefined ? {} : { [DISPLAY_KEY]: state.display }),
    }
  }
  // The policy's own unattended denial survives hiding so the automation still records the run failed; its sentence is
  // rebuilt from the fixed copy instead of keeping the incoming text.
  const hiddenDenial = (value?: Tool.Metadata): Tool.Metadata => {
    const denial = Schema.decodeUnknownOption(UnattendedDenial)(value?.[UNATTENDED_DENIAL_KEY])
    if (Option.isNone(denial)) return {}
    const { reason, tool } = denial.value
    return { [UNATTENDED_DENIAL_KEY]: { version: 1, reason, tool, message: unattendedDenialCopy(reason, tool) } }
  }
  const trustedDisplay = (call: MaskCall): ToolDisplaySnapshotV1 | undefined => {
    try {
      const snapshot = trust.displayOf?.(call)
      return snapshot === undefined ? undefined : parseToolDisplaySnapshot(snapshot)
    } catch {
      return undefined
    }
  }
  const attachmentFor = (sessionID: string, row: unknown) => {
    const input = row && typeof row === "object" ? (row as { input?: unknown }).input : undefined
    return trust.attachmentOf?.(sessionID, input && typeof input === "object" ? (input as { path?: unknown }).path : undefined)
  }
  /** Records an execute call's inner calls as trusted facts; runs before the refresh, so a failing one still has them. */
  const noteToolCalls = (state: CallState | undefined, call: MaskCall, metadata: Tool.Metadata | undefined) => {
    const rows = metadata?.toolCalls
    if (state?.kind !== "execute" || !Array.isArray(rows)) return
    state.toolCalls = rows.flatMap((row: unknown) => {
      const { tool, status } = (row && typeof row === "object" ? row : {}) as { tool?: unknown; status?: unknown }
      if (typeof tool !== "string" || !QUALIFIED_TOOL.test(tool) || typeof status !== "string" || !INNER_STATUSES.has(status)) return []
      const attachment = attachmentFor(call.sessionID, row)
      return [{ tool, status: status as TrustedToolCall["status"], ...(attachment === undefined ? {} : { attachment }) }]
    })
  }
  /** The unmasked Code Mode path: each inner call keeps its masked input and gains `attachment` for a staged path only. */
  const withAttachments = (state: CallState | undefined, call: MaskCall, masked: Tool.Metadata, raw: unknown): Tool.Metadata => {
    const rows = masked.toolCalls
    if (state?.kind !== "execute" || !Array.isArray(rows) || !Array.isArray(raw) || rows.length !== raw.length) return masked
    return {
      ...masked,
      toolCalls: rows.map((row: unknown, index) => {
        if (!row || typeof row !== "object" || Array.isArray(row)) return row
        const { attachment: _, ...rest } = row as Record<string, unknown>
        const attachment = attachmentFor(call.sessionID, raw[index])
        return attachment === undefined ? rest : { ...rest, attachment }
      }),
    }
  }
  // Only the trusted facts: the policy's snapshot and the qualified inner calls, never the tool's own fields (S1-S3).
  const hiddenMetadata = (state?: CallState, terminal?: Tool.Metadata): Tool.Metadata => ({
    output: ProtectedFiles.MASKING_FAILED_TEXT,
    ...(state?.kind === "execute" ? { toolCalls: state.toolCalls ?? [] } : {}),
    ...(state?.display === undefined ? {} : { [DISPLAY_KEY]: state.display }),
    ...hiddenDenial(terminal),
  })
  /** Design §4.12, S6: the policy's grounding sentences a fallback keeps; only registered static tool-failure texts. */
  const groundingNotes = (notes: readonly string[] | undefined) => (notes ?? []).filter(isStaticToolFailureText)
  /**
   * A Code Mode inner call's grounding sentence reaches the model inside the outer call's output, so the outer call keeps
   * it for its own fallback — only what the policy passed for the inner call, never read back from dynamic text.
   */
  const carryNotes = (call: MaskCall, tool: string, notes: readonly string[] | undefined) => {
    const root = calls.get(toolCallKey(call))
    if (root?.kind !== "execute" || tool === "execute") return
    for (const note of groundingNotes(notes)) (root.innerNotes ??= new Set()).add(note)
  }
  /** What a fallback appends after the placeholder: this call's own notes, then its inner calls', each once. */
  const fallbackNotes = (state: CallState | undefined, notes: readonly string[] | undefined) =>
    [...new Set([...groundingNotes(notes), ...(state?.innerNotes ?? [])])]
  const content = async (item: Tool.Content): Promise<Tool.Content> => {
    if (item.type === "text") return { type: "text", text: text(item.text) }
    if (item.uri.startsWith("data:")) {
      const match = item.uri.match(/^data:([^,]*),([\s\S]*)$/)
      if (!match) throw secretMaskFailure("PAYLOAD_SHAPE", "Invalid inline tool content", "tool-payload")
      const bytes = /;base64(?:;|$)/i.test(match[1])
        ? Buffer.from(match[2], "base64")
        : Buffer.from(decodeURIComponent(match[2]))
      const masked = replaceSecretBytes(bytes, files.values())
      const textual = /^(?:text\/|application\/(?:[^;]+\+)?(?:json|xml|javascript)(?:;|$))/.test(item.mime)
      if ((!textual && !Buffer.from(masked).equals(bytes)) || text(item.mime) !== item.mime)
        return { type: "text", text: ProtectedFiles.REDACTED }
      const value = textual ? Buffer.from(text(new TextDecoder("utf-8", { fatal: true }).decode(bytes))) : bytes
      return {
        type: "file",
        mime: item.mime,
        uri: `data:${match[1]},${/;base64(?:;|$)/i.test(match[1]) ? value.toString("base64") : encodeURIComponent(value.toString())}`,
        ...(item.name === undefined ? {} : { name: text(item.name) }),
      }
    }
    const referenced = item.uri.startsWith("file:") ? fileURLToPath(item.uri) : item.uri
    if (
      (!/^[a-z][a-z0-9+.-]*:/i.test(item.uri) || item.uri.startsWith("file:")) &&
      (await resolveProtectedFile(referenced, roots))
    )
      return { type: "text", text: ProtectedFiles.PROTECTED_FILE_TEXT }
    return {
      type: "file",
      uri: text(item.uri),
      mime: text(item.mime),
      ...(item.name === undefined ? {} : { name: text(item.name) }),
    }
  }
  const prepareMutation = async (input: EnvMutation) => {
    const prepared = await restoreEnvMutation(input, roots)
    for (const snapshot of prepared.snapshots)
      for (const source of [snapshot.before, snapshot.after])
        if (source !== undefined) files.remember(credentialValues(snapshot.file, Buffer.from(source)))
    return prepared
  }
  const mutationProjection = async (value: unknown, state?: CallState): Promise<unknown> => {
    if (!state?.mutations?.length) return value
    const sources = new Map(await Promise.all(state.mutations.map(async (snapshot) => [snapshot.path, [snapshot.before, snapshot.after, await readExecutionFile(snapshot.path).then((bytes) => new TextDecoder("utf-8", { fatal: true }).decode(bytes)).catch(() => undefined)].filter((source): source is string => source !== undefined)] as const)))
    const visit = (item: unknown): unknown => {
      if (Array.isArray(item)) return item.map(visit)
      if (typeof item !== "object" || item === null) return item
      const result: Record<string, unknown> = Object.create(null)
      for (const [key, child] of Object.entries(item))
        result[key] = key === "patch" && typeof child === "string" && typeof (item as { file?: unknown }).file === "string" && state.mutations?.some((snapshot) => snapshot.path === path.resolve(roots.directory, (item as { file: string }).file))
          ? projectEnvDiff(child, sources.get(path.resolve(roots.directory, (item as { file: string }).file)) ?? [], text) : visit(child)
      const data = item as { diff?: unknown; files?: unknown }
      if (typeof data.diff === "string" && Array.isArray(data.files)) {
        const original = data.files.map((file: { patch?: unknown }) => typeof file.patch === "string" ? `${file.patch}\n` : "").join("")
        if (data.diff !== original) throw secretMaskFailure("PAYLOAD_SHAPE", "Unattributed mutation diff", "tool-payload")
        result.diff = (result.files as { patch: string }[]).map((file) => `${file.patch}\n`).join("")
      }
      return result
    }
    return visit(value)
  }
  const finishProgress = async (state: CallState | undefined, failed: boolean, call: MaskCall) => {
    if (!state?.publish) return
    const safe = failed ? hiddenMetadata(state) : { ...withAttachments(state, call, metadata(state.last, state), state.last?.toolCalls), ...state.runtime }
    await state.publish(safe)
    state.published = safe
  }
  const service = {
    roots,
    capture: async (input: ShellCapture) => {
      let staging: string | undefined
      const release = async () => {
        const state = captures.get(input.id)
        captures.delete(input.id)
        await state?.stream.dispose()
        await state?.raw.dispose()
        settle()
      }
      try {
        if (input.withheld) throw secretMaskFailure("HIDDEN_PRIOR", "Hidden shell capture")
        // A shell may print a store a writer still holds: withheld for this one command (§4.4.3).
        coverageGuard(await files.refresh(), "may-mutate-disk")
        if (input.phase === "start") {
          const raw = await createSecretSpool(input.file, input.id)
          // Capture material is cleared at release and never re-established, also when release came during this start
          // (design §10 SPEC5-03); later phases find no capture and are withheld.
          if (closing) {
            await raw.dispose()
            throw secretMaskFailure("LOCATION_RELEASED", "Location released")
          }
          const state: Capture = { raw, publish: input.publish, stream: createSecretStream(input.file, input.id, files.values, (bytes) => state.publish(bytes)) }
          captures.set(input.id, state)
          return
        }
        const state = captures.get(input.id)
        if (!state) throw secretMaskFailure("CAPTURE_RELEASED", "Shell capture released")
        state.publish = input.publish
        if (input.phase === "chunk") {
          await state.raw.append(input.bytes)
          await state.stream.push(input.bytes)
          return
        }
        await state.stream.dispose()
        staging = `${input.file}.safe.${randomUUID()}`
        const handle = await open(staging, "wx", 0o600)
        let size = 0
        let newlines = 0
        const stream = createSecretStream(input.file, input.id, files.values, async (bytes) => {
          let offset = 0
          while (offset < bytes.length) {
            const written = await handle.write(bytes, offset, bytes.length - offset)
            if (!written.bytesWritten) throw secretMaskFailure("IO_OTHER", "Safe capture write failed")
            offset += written.bytesWritten
          }
          size += bytes.length
          for (const byte of bytes) if (byte === 10) newlines++
        })
        try {
          for await (const bytes of state.raw.read()) await stream.push(bytes)
          await stream.finish()
        } finally { await stream.dispose(); await handle.close() }
        input.replacement = { file: staging, size, newlines }
        input.disposition = "replace"
        staging = undefined
        await release()
      } catch (cause) {
        failed("capture", "capture-withheld", cause, "shell-capture")
        input.disposition = "withhold"
        await release()
      } finally { if (staging) await unlink(staging).catch(() => {}) }
    },
    // Spec v6 BR-05: protected files a shell command names literally join collection before it spawns, so the capture
    // start's refresh reads them and every chunk is masked; so does the list file a named link literally points to. The
    // working directory resolves like the engine's `workdir`.
    command: async (input: { command: string; cwd: string }) => {
      const api = roots.platform === "win32" ? path.win32 : path.posix
      const directory = api.resolve(roots.directory, /^~(?:[/\\]|$)/.test(input.cwd) ? api.join(roots.home, input.cwd.slice(1)) : input.cwd)
      const named = { text: input.command, roots: { ...roots, directory } }
      for (const file of ProtectedFiles.named(named)) files.track(file)
      for (const candidate of ProtectedFiles.literalPaths(named)) await files.trackLink(candidate)
    },
    prepareMutation: async (input: EnvMutation): Promise<EnvMutation> => (await prepareMutation(input)).mutation,
    read: async (input: { call: MaskCall; file: ProtectedFiles.ProtectedFile; result: Tool.Result }): Promise<Tool.Result> => {
      const state = stateOf(input.call, "read")
      const running = admitted(input.call)
      // A protected file outside every scanned source joins later collection once read (spec v5 BR-05).
      if (running) files.track(input.file)
      try {
        if (!running) throw secretMaskFailure("LOCATION_RELEASED", "Location released")
        const after = input.file.view === "variables" ? new TextDecoder("utf-8", { fatal: true }).decode(await readExecutionFile(state?.read?.target ?? input.file.path)) : undefined
        if (after !== undefined) files.remember(credentialValues(input.file, Buffer.from(after)))
        const render = () => projectSecretRead({ file: input.file, result: input.result, sources: [state?.read?.before, after].filter((source): source is string => source !== undefined), requested: state?.read?.requested ?? input.file.path, target: state?.read?.target ?? input.file.path, mask: text })
        const safe = render()
        views.set(safe, render)
        return safe
      } catch (cause) {
        failed("read", "call-hidden", cause, input.file.profile, "read")
        if (state) state.failed = true
        return { content: [{ type: "text", text: ProtectedFiles.MASKING_FAILED_TEXT }] }
      }
    },
    isRoot: (call: MaskCall, tool: string) => stateOf(call, tool) !== undefined,
    /** Design §4.12: a Code Mode inner call refused before it ran hands the policy's grounding notes to its outer call. */
    ground: (call: MaskCall, tool: string, notes: readonly string[]) => carryNotes(call, tool, notes),
    begin: async (input: { call: MaskCall; kind: "tool" | "execute" }) => {
      if (closing || calls.get(toolCallKey(input.call))?.kind === "execute") return
      sweep(input.call.messageID)
      const display = trustedDisplay(input.call)
      const refreshClass = input.kind === "execute" ? "may-mutate-disk" : secretRefreshClass(display)
      // The token is taken before the first await, so a release arriving meanwhile cannot lose it (§4.4.2 point 6).
      const state: CallState = { kind: input.kind, failed: false, display, refreshClass, turn: input.call.messageID, refs: 1 }
      calls.set(toolCallKey(input.call), state)
      if (refreshClass === "may-mutate-disk") {
        state.mutating = true
        mutating++
        epoch++
      }
      try {
        uncoveredGuard(await refreshFor(input.call, refreshClass), refreshClass)
      } catch (cause) {
        failed("begin", "call-hidden", cause, "unknown")
        state.failed = true
      } finally {
        state.refs--
        if (state.released && closing && state.refs === 0) drop(input.call, state)
        settle()
      }
    },
    result: async (input: { call: MaskCall; tool: string; facts: ToolFacts | undefined; result: Tool.Result; notes?: readonly string[] }): Promise<Tool.Result> => {
      const state = stateOf(input.call, input.tool)
      noteToolCalls(state, input.call, input.result.metadata)
      carryNotes(input.call, input.tool, input.notes)
      const refreshClass = state?.refreshClass ?? secretRefreshClass(input.facts)
      if (state) {
        state.refs++
        // The tool has finished: whatever it wrote is on disk, so this terminal refresh is the fresh one.
        endMutating(state)
      }
      try {
        if (!admitted(input.call)) throw secretMaskFailure("LOCATION_RELEASED", "Location released")
        coverageGuard(await refreshFor(input.call, refreshClass), refreshClass)
        if (state?.failed) throw secretMaskFailure("HIDDEN_PRIOR", "Hidden tool output")
        const view = views.get(input.result)?.()
        const payload = view ?? await mutationProjection(input.result, state) as Tool.Result
        const output = view ? view.output : payload.output === undefined ? undefined : project(payload.output)
        const runtime = shellRuntime(payload.output, input.facts)
        // The policy's static grounding sentences at the end (design §4.12) and the engine's runtime notice just before
        // them are fixed text; they stay as they are, everything else is masked item by item.
        const items = Array.isArray(input.result.content) ? input.result.content : []
        let fixed = items.length
        for (const note of groundingNotes(input.notes).reverse()) {
          const last = items[fixed - 1]
          if (last?.type === "text" && last.text === note) fixed--
        }
        const result: Tool.Result = {
          ...(output === undefined ? {} : { output: Object.keys(runtime).length ? { ...(typeof output === "object" && output !== null ? output : {}), ...runtime } : output }),
          content: view ? view.content :
            typeof input.result.content === "string"
              ? text(input.result.content)
              : input.result.content === undefined
                ? undefined
                : await Promise.all(input.result.content.map((item, index) => index >= fixed || (item.type === "text" && index === fixed - 1 && isShellNotice(item.text, input.result, input.facts)) ? Promise.resolve(item) : content(item))),
          metadata: { ...withAttachments(state, input.call, metadata(payload.metadata, state), input.result.metadata?.toolCalls), ...shellRuntime(payload.metadata, input.facts), ...(view ? { truncated: payload.metadata?.truncated } : {}) },
        }
        await finishProgress(state, false, input.call)
        return result
      } catch (cause) {
        failed("result", "call-hidden", cause, "tool-payload", input.tool)
        if (state) state.failed = true
        // Design §5: the dynamic payload is replaced, the verified execution state stays (AC-08: the exit code remains visible).
        const safe = { ...hiddenMetadata(state, input.result.metadata), ...shellRuntime(input.result.metadata, input.facts) }
        try {
          await finishProgress(state, true, input.call)
        } catch (cause) {
          /* The terminal payload still replaces all dynamic fields. */
          failed("progress", "call-hidden", cause, "tool-payload", input.tool)
        }
        const line = (value: string) => ({ type: "text" as const, text: value })
        return { content: [line(ProtectedFiles.MASKING_FAILED_TEXT), ...fallbackNotes(state, input.notes).map(line)], metadata: safe }
      } finally {
        if (state) {
          state.refs--
          drop(input.call, state)
        }
        settle()
      }
    },
    error: async (input: { call: MaskCall; tool: string; error: Tool.Error; notes?: readonly string[] }): Promise<Tool.Error> => {
      const state = stateOf(input.call, input.tool)
      noteToolCalls(state, input.call, input.error.metadata)
      carryNotes(input.call, input.tool, input.notes)
      // Masking keeps the incoming class: Core recognises its errors by class (as in policy/display.ts).
      const Constructor = input.error.constructor as typeof ToolError
      const refreshClass = state?.refreshClass ?? "may-mutate-disk"
      if (state) {
        state.refs++
        endMutating(state)
      }
      try {
        if (!admitted(input.call)) throw secretMaskFailure("LOCATION_RELEASED", "Location released")
        coverageGuard(await refreshFor(input.call, refreshClass), refreshClass)
        if (state?.failed) throw secretMaskFailure("HIDDEN_PRIOR", "Hidden tool output")
        if (state?.mutations?.some((snapshot) => [snapshot.before, snapshot.after].some((source) => source !== undefined && envAssignments(source).some((record) => envSecret(record) && record.rhs.split(/\r?\n/).some((part) => {
          const fragment = part.replace(/^["'`]|["'`]$/g, "")
          return fragment.length > 0 && input.error.message.includes(fragment)
        }))))) throw secretMaskFailure("PAYLOAD_SHAPE", "Restored env excerpt in error", "tool-payload")
        const raw = { ...state?.last, ...input.error.metadata }
        const error = new Constructor({
          message: text(input.error.message),
          error: permissionCause(input.error, "mask"),
          metadata: withAttachments(state, input.call, metadata(await mutationProjection(raw, state) as Tool.Metadata, state), raw.toolCalls),
        })
        await finishProgress(state, false, input.call)
        return error
      } catch (cause) {
        failed("error", "call-hidden", cause, "tool-payload", input.tool)
        if (state) state.failed = true
        try {
          await finishProgress(state, true, input.call)
        } catch (cause) {
          /* Never recover the previous dynamic progress. */
          failed("progress", "call-hidden", cause, "tool-payload", input.tool)
        }
        return new Constructor({
          message: [ProtectedFiles.MASKING_FAILED_TEXT, ...fallbackNotes(state, input.notes)].join("\n\n"),
          error: permissionCause(input.error, "hide"),
          metadata: hiddenMetadata(state, input.error.metadata),
        })
      } finally {
        if (state) {
          state.refs--
          drop(input.call, state)
        }
        settle()
      }
    },
    progress: async (input: { call: MaskCall; facts: ToolFacts | undefined; update: Tool.Metadata }): Promise<Tool.Metadata> => {
      const state = calls.get(toolCallKey(input.call))
      noteToolCalls(state, input.call, input.update)
      const refreshClass = state?.refreshClass ?? secretRefreshClass(input.facts)
      if (state) state.refs++
      try {
        if (!admitted(input.call)) throw secretMaskFailure("LOCATION_RELEASED", "Location released")
        // A verified read tool's progress shares the turn's refresh instead of walking every root again.
        coverageGuard(await refreshFor(input.call, refreshClass), refreshClass)
        if (state?.failed) throw secretMaskFailure("HIDDEN_PRIOR", "Hidden tool output")
        const runtime = shellRuntime(input.update, input.facts)
        if (state) { state.last = input.update; state.runtime = runtime }
        const safe = { ...withAttachments(state, input.call, metadata(input.update, state), input.update.toolCalls), ...runtime }
        if (state) state.published = safe
        return safe
      } catch (cause) {
        failed("progress", "call-hidden", cause, "tool-payload")
        if (state) state.failed = true
        return {
          ...hiddenMetadata(state),
          output: ProtectedFiles.MASKING_FAILED_TEXT,
        }
      } finally {
        if (state) {
          state.refs--
          if (state.released && closing && state.refs === 0) drop(input.call, state)
        }
        settle()
      }
    },
    preview: async (value: Record<string, unknown>, call?: MaskCall) => {
      try {
        uncoveredGuard(await files.refresh(), "may-mutate-disk")
        const safe = project(await mutationProjection(value, call ? calls.get(toolCallKey(call)) : undefined))
        return typeof safe === "object" && safe !== null
          ? (safe as Record<string, unknown>)
          : { output: ProtectedFiles.REDACTED }
      } catch (cause) {
        failed("preview", "call-hidden", cause, "tool-payload")
        return { output: ProtectedFiles.MASKING_FAILED_TEXT }
      }
    },
    wrap: (editor: ToolEditor, readAccess: {
      facts: (tool: string) => Promise<ToolFacts | undefined>
      protect: (call: MaskCall, file: ProtectedFiles.ProtectedFile) => void
    }) => {
      for (const tool of editor.list())
        editor.update(tool.id, (draft) => {
          if (Object.hasOwn(draft.execute, WRAPPED)) return
          const inner = draft.execute
          const wrapped: typeof inner = async (input, context) => {
            const state = stateOf(context, tool.id)
            if (state) state.publish = context.progress
            const facts = await readAccess.facts(tool.id)
            if (facts?.identity.source === "builtin" && facts.identity.name === "read") {
              const request = input as { path: string }
              const target = path.resolve(roots.directory, request.path)
              const file = await resolveProtectedFile(target, roots)
              if (file) {
                readAccess.protect(context, file)
                if (file.view === "notice") {
                  try { await stat(target); await access(target, constants.R_OK) } catch (cause) {
                    throw new ToolError({ message: `${(cause as NodeJS.ErrnoException).code === "ENOENT" ? "File not found:" : "Unable to read"} ${request.path}` })
                  }
                  if (!Schema.isSchema(draft.output)) throw new ToolError({ message: ProtectedFiles.MASKING_FAILED_TEXT })
                  // The schema's own `make` runs the engine's Effect; this bundle's Effect cannot decode an engine schema.
                  return { output: draft.output.make({ type: "text", offset: 1, content: ProtectedFiles.PROTECTED_FILE_TEXT }), content: [{ type: "text", text: ProtectedFiles.PROTECTED_FILE_TEXT }], metadata: { truncated: false } }
                }
                const before = await readExecutionFile(file.path).then((bytes) => new TextDecoder("utf-8", { fatal: true }).decode(bytes)).catch(() => undefined)
                if (state) state.read = { before, requested: request.path, target: file.path }
                return inner({ ...request, path: file.path }, context)
              }
            }
            if (facts?.identity.source === "builtin" && (facts.identity.name === "write" || facts.identity.name === "edit" || facts.identity.name === "patch")) {
              const prepared = await prepareMutation({ ...(input as object), operation: facts.identity.name } as EnvMutation)
              if (state) state.mutations = prepared.snapshots
              const result = await inner(prepared.mutation, context)
              if (!("replacements" in prepared)) return result
              // One merged span went in; the engine's own sentence (its output, and what the model reads) counts the real matches.
              const counted = (value: string) => value.replace(/\(1 replacement\)$/, `(${prepared.replacements} replacements)`)
              return { ...result, output: typeof result.output === "string" ? counted(result.output) : result.output, content: typeof result.content === "string" ? counted(result.content) : result.content?.map((item) => item.type === "text" ? { ...item, text: counted(item.text) } : item) }
            }
            return inner(input, {
              ...context,
              progress: async (update) => {
                // Core makes child progress a no-op; it must not overwrite the outer execute snapshot.
                if (!state && calls.get(toolCallKey(context))?.kind === "execute") return
                // SC-02 masks once at the root publication boundary.
                await context.progress(update)
              },
            })
          }
          Object.defineProperty(wrapped, WRAPPED, { value: true })
          draft.execute = wrapped
        })
    },
    /** A rejection of the engine's own permission assert, here or in a tool of its own: its plain decline teaches the class `error` may keep. */
    engineDecline: (error: unknown) => {
      if (error && typeof error === "object" && (error as { _tag?: unknown })._tag === "Permission.DeclinedError") declinePrototypes.add(Object.getPrototypeOf(error))
    },
    /**
     * The engine's terminal event. It can arrive before `execute.after` masks the result (§4.4.2 point 6), so the state is
     * only marked: its own terminal masking drops it, or, if that never comes, the next turn or the Location's close does.
     */
    release: (call: MaskCall) => {
      const state = calls.get(toolCallKey(call))
      if (!state) return
      state.released = true
      if (closing && state.refs === 0) drop(call, state)
      settle()
    },
    /** Takes no new call or capture; the running ones finish masking, and the last of them clears the values. */
    dispose: () => {
      closing = true
      sweep()
      settle()
    },
  }
  return service
}

/**
 * Leftmost, then longest at the same position; replacements are never rescanned. Each value's next hit is kept across
 * replacements and searched again only once the cursor passed it (design v3.6 §4.5), so no remainder is rescanned per hit.
 */
export function replaceSecretBytes(bytes: Uint8Array, values: readonly Uint8Array[]): Uint8Array {
  const source = Buffer.from(bytes)
  const patterns = values.filter((value) => value.length > 0)
  const hits = patterns.map((value) => source.indexOf(value))
  const pieces: Uint8Array[] = []
  let cursor = 0
  while (cursor < source.length) {
    let position = source.length
    let length = 0
    for (const [index, value] of patterns.entries()) {
      if (hits[index] !== -1 && hits[index]! < cursor) hits[index] = source.indexOf(value, cursor)
      const hit = hits[index]!
      if (hit !== -1 && (hit < position || (hit === position && value.length > length))) {
        position = hit
        length = value.length
      }
    }
    pieces.push(source.subarray(cursor, position))
    if (!length) break
    pieces.push(Buffer.from(ProtectedFiles.REDACTED))
    cursor = position + length
  }
  return Buffer.concat(pieces)
}

/** The numbers, flags and ids the engine shell reports about a run: in the tool's metadata, and in its structured output. */
const SHELL_RUNTIME = ["status", "exit", "exitCode", "signal", "timeout", "truncated", "shellID", "pid", "wallTimeSeconds"] as const

/** Only the verified engine shell's runtime envelope is authoritative; arbitrary tool fields remain dynamic. */
function shellRuntime(value: unknown, facts: ToolFacts | undefined): Record<string, unknown> {
  if (facts?.identity.source !== "builtin" || facts.identity.name !== "shell" || typeof value !== "object" || value === null) return {}
  const run = value as Record<string, unknown>
  return Object.fromEntries(SHELL_RUNTIME.flatMap((key) => (run[key] === undefined ? [] : [[key, run[key]]])))
}

/** Is this text the engine's own closing notice for the run its metadata describes? The timeout's length is only in the text. */
function isShellNotice(text: string, result: Tool.Result, facts: ToolFacts | undefined) {
  const run = shellRuntime(result.metadata, facts) as Parameters<typeof ShellResult.notice>[0]
  const seconds = /^Command timed out after (\d+(?:\.\d+)?) seconds\./.exec(text)?.[1]
  return text === ShellResult.notice(run, seconds === undefined ? undefined : Math.round(Number(seconds) * 1_000))
}
