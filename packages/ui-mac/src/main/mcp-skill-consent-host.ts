import {
  remoteSkillLocalId,
  skillConsentDigest,
  type McpSkill,
  type McpSkillConsentState,
  type RemoteSkillRef,
  type SkillConsentBinding,
  type SkillConsentObservation,
  type SkillConsentPreview,
  type SkillConsentReply,
  type SkillFile,
} from "@opencode/util/codepuppy-skill-consent"
import type { McpSkillConsentAction, McpSkillConsentItem } from "../shared/mcp-extension-views"
import type { Reader, Writer } from "./packages-store"
import { decideMcpSkillConsent, invalidateMcpSkillConsent, observeMcpSkillConsent, readMcpSkillConsent } from "./packages-store/mcp-skill-consents"
import { parseSkillConsentRequest, type EngineSkillConsentCommand, type SkillConsentReplyMessage } from "../../../ext/host/main/skill-consent-message"

export type SkillConsentStore = { read<T>(fn: (db: Reader) => T): T; write<T>(fn: (db: Writer) => T): Promise<T> }

type Snapshot = { entry: McpSkill; rootText?: string }
type Observed = {
  ref: RemoteSkillRef
  serverName: string
  entry: McpSkill
  /** Absent while a dynamic skill is only listed: no root bytes have been read, so there is nothing to bind yet. */
  digest?: { contentSha256: string; binding: SkillConsentBinding }
  rootText?: string
  revision: number
  revoked: boolean
  /** The last approved observation in this run: the "before" side of the update preview. */
  approved?: Snapshot
  /** The revision the user answered "not now"; the bar comes back when the revision moves. */
  dismissed?: number
}

const refKey = (ref: RemoteSkillRef) =>
  JSON.stringify([ref.scope.kind, ref.scope.kind === "project" ? ref.scope.projectKey : "", ref.serverKey, ref.uri])
const rootTextOf = (bytes: Uint8Array) => new TextDecoder("utf-8").decode(bytes)

/** Plain-text manifest differences for the update bar (§4.3): files by path, then the description. */
function changesOf(previous: McpSkill | undefined, current: McpSkill): SkillConsentPreview["changes"] {
  if (!previous) return []
  const directory = current.uri.slice(0, -"SKILL.md".length)
  const path = (uri: string) => decodeURIComponent(uri.startsWith(directory) ? uri.slice(directory.length) : uri)
  const files = (entry: McpSkill) => new Map(entry.resources === "dynamic" ? [] : entry.resources.map((file: SkillFile) => [file.uri, file] as const))
  const before = files(previous)
  const after = files(current)
  const changes: SkillConsentPreview["changes"] = []
  for (const [uri, file] of after) {
    const old = before.get(uri)
    if (!old) changes.push({ kind: "added", text: path(uri) })
    else if (old.digest !== file.digest || old.size !== file.size) changes.push({ kind: "changed", text: path(uri) })
  }
  for (const uri of before.keys()) if (!after.has(uri)) changes.push({ kind: "removed", text: path(uri) })
  if (previous.frontmatter.description !== current.frontmatter.description) changes.push({ kind: "changed", text: current.frontmatter.description })
  return changes
}

/**
 * Main's side of the skill consent port (design §4.3 / §4.8 / §5.1). The digest is always recomputed here from the static
 * manifest or the raw root bytes, never taken from the caller. Each ref keeps an increasing revision for the whole app run
 * (it spans sidecar generations); the consent rows stay the only persistent truth. The engine may only observe, read and
 * invalidate; `preview` and `decide` are the user's, reached only from the renderer through main IPC.
 */
export function createMcpSkillConsentHost(
  store: () => SkillConsentStore,
  deps: {
    /** Reads a dynamic skill's root bytes through the engine; undefined when no engine can answer now. */
    readRoot?: (ref: RemoteSkillRef) => Promise<Uint8Array | undefined>
  } = {},
) {
  const observed = new Map<string, Observed>()
  const listeners = new Set<() => void>()
  const changed = () => {
    for (const listener of listeners) listener()
  }
  const stored = (ref: RemoteSkillRef) => store().read((db) => readMcpSkillConsent(db, ref))?.contentSha256

  const consentOf = (current: Observed, row: string | undefined): McpSkillConsentState =>
    current.digest
      ? {
          state: row === current.digest.contentSha256 ? "approved" : current.revoked ? "changed" : "unapproved",
          binding: current.digest.binding,
          contentSha256: current.digest.contentSha256,
        }
      : { state: "unapproved" }

  /** Records a full observation; a new digest moves the revision. */
  async function observe(ref: RemoteSkillRef, serverName: string, observation: SkillConsentObservation) {
    const key = refKey(ref)
    const digest = skillConsentDigest(observation)
    const prior = observed.get(key)
    const fresh = prior?.digest?.contentSha256 !== digest.contentSha256
    const current: Observed = fresh
      ? {
          ref,
          serverName,
          entry: observation.entry,
          digest,
          ...("skillMdBytes" in observation ? { rootText: rootTextOf(observation.skillMdBytes) } : {}),
          revision: (prior?.revision ?? 0) + 1,
          revoked: prior?.revoked ?? false,
          ...(prior?.approved ? { approved: prior.approved } : {}),
        }
      : { ...prior!, serverName, entry: observation.entry }
    observed.set(key, current)
    // A different digest deletes the stored approval in the same write (OR-C3); returning to old bytes never revives it.
    const result = await store().write((db) => observeMcpSkillConsent(db, ref, digest.contentSha256))
    const wasRevoked = current.revoked
    if (result === "changed") current.revoked = true
    if (result === "approved") {
      current.revoked = false
      current.approved = { entry: current.entry, ...(current.rootText === undefined ? {} : { rootText: current.rootText }) }
    }
    if (fresh || wasRevoked !== current.revoked) changed()
    return { current, consent: consentOf(current, result === "approved" ? digest.contentSha256 : undefined) }
  }

  /** A listed dynamic skill gets its root read so it has something to bind; false when no engine can read it now. */
  async function prepare(current: Observed): Promise<boolean> {
    if (current.digest) return true
    if (current.entry.resources !== "dynamic") return false
    const bytes = await deps.readRoot?.(current.ref)
    if (!bytes) return false
    await observe(current.ref, current.serverName, { entry: { ...current.entry, resources: "dynamic" }, skillMdBytes: bytes })
    return true
  }

  async function engine(input: EngineSkillConsentCommand): Promise<SkillConsentReply> {
    const key = refKey(input.ref)
    try {
      if (input.action === "observe") {
        const { current, consent } = await observe(input.ref, input.serverName, input.observation)
        return { ok: true, action: "observe", consent, revision: current.revision }
      }
      if (input.action === "invalidate") {
        await store().write((db) => invalidateMcpSkillConsent(db, input.ref))
        const current = observed.get(key)
        if (!current) return { ok: true, action: "invalidate", consent: { state: "unapproved" }, revision: 0 }
        current.revoked = true
        current.revision += 1
        changed()
        return { ok: true, action: "invalidate", consent: consentOf(current, undefined), revision: current.revision }
      }
      let current = observed.get(key)
      // AC-02 / §5.1: a skill approved as a static manifest that is now listed as dynamic has nothing verified to bind.
      // The old static grant is revoked here, never carried over, and the skill waits for its root to be read again.
      if (input.entry?.resources === "dynamic" && current?.digest?.binding.kind === "static") {
        await store().write((db) => invalidateMcpSkillConsent(db, input.ref))
        current = { ref: input.ref, serverName: input.serverName, entry: input.entry, revision: current.revision + 1, revoked: true, ...(current.approved ? { approved: current.approved } : {}) }
        observed.set(key, current)
        changed()
        await prepare(current).catch(() => false)
        current = observed.get(key)!
      }
      if (input.entry && !current?.digest) {
        current = { ref: input.ref, serverName: input.serverName, entry: input.entry, revision: current?.revision ?? 0, revoked: current?.revoked ?? false }
        const isNew = !observed.has(key)
        observed.set(key, current)
        if (isNew) changed()
        // A dynamic grant from an earlier run is re-matched only against root bytes read now (§5.1), never assumed.
        if (stored(input.ref) !== undefined) await prepare(current).catch(() => false)
        current = observed.get(key)!
      }
      if (!current) return { ok: true, action: "read", consent: { state: "unapproved" }, revision: 0 }
      return { ok: true, action: "read", consent: consentOf(current, stored(input.ref)), revision: current.revision }
    } catch {
      // The decision cannot be read or recorded: the engine keeps the skill unavailable (fail-closed).
      return { ok: false, reason: "store-unavailable" }
    }
  }

  return {
    /** Remote skills waiting for a decision, for the connector rows. */
    list(): McpSkillConsentItem[] {
      let rows: Map<string, string | undefined>
      try {
        rows = new Map(Array.from(observed, ([key, current]) => [key, stored(current.ref)] as const))
      } catch {
        return []
      }
      const items: McpSkillConsentItem[] = []
      for (const [key, current] of observed) {
        const consent = consentOf(current, rows.get(key))
        if (consent.state === "approved" || current.dismissed === current.revision) continue
        items.push({
          ref: current.ref,
          serverName: current.serverName,
          name: current.entry.frontmatter.name,
          description: current.entry.frontmatter.description,
          state: consent.state === "changed" ? "changed" : "unapproved",
          revision: current.revision,
          ...(current.digest ? { contentSha256: current.digest.contentSha256 } : {}),
        })
      }
      return items
    },
    /** Renderer actions; nothing here grants consent except an `allow` that matches what the user saw. */
    async act(action: McpSkillConsentAction): Promise<SkillConsentReply> {
      const current = observed.get(refKey(action.ref))
      if (!current) return { ok: false, reason: "resource-unavailable" }
      try {
        if (action.action === "preview") {
          if (!(await prepare(current))) return { ok: false, reason: "resource-unavailable" }
          const now = observed.get(refKey(action.ref))!
          const digest = now.digest!
          const previous = now.approved
          const preview: SkillConsentPreview = {
            ref: now.ref,
            descriptor: {
              id: remoteSkillLocalId(now.ref),
              name: now.entry.frontmatter.name,
              description: now.entry.frontmatter.description,
              origin: { kind: "mcp", ref: now.ref, serverName: now.serverName },
            },
            binding: digest.binding,
            contentSha256: digest.contentSha256,
            revision: now.revision,
            description: now.entry.frontmatter.description,
            ...(previous ? { previousDescription: previous.entry.frontmatter.description } : {}),
            changes: changesOf(previous?.entry, now.entry),
            ...(now.rootText === undefined ? {} : { rootText: { current: now.rootText, ...(previous?.rootText === undefined ? {} : { previous: previous.rootText }) } }),
          }
          return { ok: true, action: "preview", consent: consentOf(now, stored(now.ref)), revision: now.revision, preview }
        }
        const digest = current.digest
        if (!digest) return { ok: false, reason: "content-changed" }
        const result = await store().write((db) =>
          decideMcpSkillConsent(db, {
            ref: action.ref,
            decision: action.decision,
            expectedSha256: action.expectedSha256,
            expectedRevision: action.expectedRevision,
            current: { contentSha256: digest.contentSha256, revision: current.revision },
          }),
        )
        if (!result.ok) return { ok: false, reason: "content-changed" }
        if (action.decision === "not-now") current.dismissed = current.revision
        else {
          current.revoked = false
          current.approved = { entry: current.entry, ...(current.rootText === undefined ? {} : { rootText: current.rootText }) }
          // A new user decision raises the revision, so a grant the engine revoked earlier counts again (§5.1).
          current.revision += 1
        }
        changed()
        return { ok: true, action: "decide", consent: consentOf(current, stored(current.ref)), revision: current.revision }
      } catch {
        return { ok: false, reason: "store-unavailable" }
      }
    },
    subscribe(listener: () => void): () => void {
      listeners.add(listener)
      return () => listeners.delete(listener)
    },
    /** parentPort glue: answers one sidecar request; anything else is left for the next receiver. */
    receive(message: unknown, post: (reply: SkillConsentReplyMessage) => void): boolean {
      const request = parseSkillConsentRequest(message)
      if (!request) return false
      const reply: Promise<SkillConsentReply> = request.command
        ? engine(request.command)
        : Promise.resolve({ ok: false, reason: "integrity-error" })
      void reply.then((value) => {
        try {
          post({ type: "codepuppy.skill-consent.reply", id: request.id, reply: value })
        } catch {
          /* The generation that asked has exited; its engine is gone with it. */
        }
      })
      return true
    },
  }
}
