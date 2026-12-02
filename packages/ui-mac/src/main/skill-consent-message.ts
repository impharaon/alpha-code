import type {
  McpSkill,
  RemoteSkillRef,
  SkillConsentCommand,
  SkillConsentHost,
  SkillConsentReply,
  SkillFile,
} from "@opencode/util/codepuppy-skill-consent"

// MCP 2026 design §4.3 / §4.9: the sidecar's SkillConsentHost over its parentPort. The engine only reports what it observed
// (`observe`), asks for the current decision (`read`) and revokes a grant whose bytes contradicted it (`invalidate`);
// deciding is a user action that never comes from the engine process.

/** The commands the engine may send. `preview` / `decide` are renderer actions and are refused on this port. */
export type EngineSkillConsentCommand = Extract<SkillConsentCommand, { action: "observe" | "read" | "invalidate" }>
export type SkillConsentRequestMessage = { type: "codepuppy.skill-consent.request"; id: number; command: SkillConsentCommand }
export type SkillConsentReplyMessage = { type: "codepuppy.skill-consent.reply"; id: number; reply: SkillConsentReply }

const UNAVAILABLE: SkillConsentReply = { ok: false, reason: "store-unavailable" }
const record = (value: unknown): value is Record<string, unknown> => !!value && typeof value === "object" && !Array.isArray(value)
const text = (value: unknown): value is string => typeof value === "string" && value.length > 0

/** Sidecar side: one requester per generation, published before the engine is imported; closing answers every waiter. */
export function createSkillConsentRequester(post: (message: SkillConsentRequestMessage) => void) {
  const pending = new Map<number, (reply: SkillConsentReply) => void>()
  let next = 0
  let closed = false
  const host: SkillConsentHost = {
    command: (command) =>
      new Promise((resolve) => {
        if (closed) return resolve(UNAVAILABLE)
        const id = ++next
        pending.set(id, resolve)
        try {
          post({ type: "codepuppy.skill-consent.request", id, command })
        } catch {
          pending.delete(id)
          resolve(UNAVAILABLE)
        }
      }),
  }
  return {
    host,
    receive(value: unknown): boolean {
      if (!record(value) || value.type !== "codepuppy.skill-consent.reply") return false
      const resolve = typeof value.id === "number" ? pending.get(value.id) : undefined
      if (!resolve) return true
      pending.delete(value.id as number)
      // Main is the only writer of this reply; a malformed one is still never read as approval.
      resolve(record(value.reply) && typeof value.reply.ok === "boolean" ? (value.reply as SkillConsentReply) : UNAVAILABLE)
      return true
    },
    close() {
      closed = true
      for (const resolve of pending.values()) resolve(UNAVAILABLE)
      pending.clear()
    },
  }
}

function parseRef(value: unknown): RemoteSkillRef | undefined {
  if (!record(value) || !text(value.serverKey) || !text(value.uri) || !record(value.scope)) return
  const scope = value.scope
  if (scope.kind === "global") return { scope: { kind: "global" }, serverKey: value.serverKey, uri: value.uri }
  if (scope.kind === "project" && text(scope.projectKey))
    return { scope: { kind: "project", projectKey: scope.projectKey }, serverKey: value.serverKey, uri: value.uri }
}

function parseFile(value: unknown): SkillFile | undefined {
  if (!record(value) || !text(value.uri) || typeof value.digest !== "string" || !/^sha256:[0-9a-f]{64}$/.test(value.digest)) return
  if (!Number.isSafeInteger(value.size) || (value.size as number) < 0) return
  return { uri: value.uri, digest: value.digest as `sha256:${string}`, size: value.size as number }
}

function parseEntry(value: unknown, uri: string): McpSkill | undefined {
  if (!record(value) || value.uri !== uri || !record(value.frontmatter)) return
  const { name, description } = value.frontmatter
  if (!text(name) || typeof description !== "string") return
  const frontmatter = { ...value.frontmatter, name, description }
  if (value.resources === "dynamic") return { uri, frontmatter, resources: "dynamic" }
  if (!Array.isArray(value.resources)) return
  const resources = value.resources.map(parseFile)
  if (resources.some((file) => !file)) return
  return { uri, frontmatter, resources: resources as SkillFile[] }
}

/** Main side: the request id plus a well-formed engine command, or `command: undefined` when the payload must be refused. */
export function parseSkillConsentRequest(value: unknown): { id: number; command: EngineSkillConsentCommand | undefined } | undefined {
  if (!record(value) || value.type !== "codepuppy.skill-consent.request" || !Number.isSafeInteger(value.id)) return
  const id = value.id as number
  const command = record(value.command) ? value.command : {}
  const ref = parseRef(command.ref)
  const serverName = command.serverName
  if (!ref || !text(serverName)) return { id, command: undefined }
  if (command.action === "invalidate")
    return command.reason === "content-mismatch" || command.reason === "frontmatter-mismatch"
      ? { id, command: { action: "invalidate", ref, serverName, reason: command.reason } }
      : { id, command: undefined }
  if (command.action === "read") {
    if (command.entry === undefined) return { id, command: { action: "read", ref, serverName } }
    const listed = parseEntry(command.entry, ref.uri)
    return { id, command: listed ? { action: "read", ref, serverName, entry: listed } : undefined }
  }
  if (command.action !== "observe" || !record(command.observation)) return { id, command: undefined }
  const entry = parseEntry(command.observation.entry, ref.uri)
  if (!entry) return { id, command: undefined }
  if (entry.resources !== "dynamic") return { id, command: { action: "observe", ref, serverName, observation: { entry: { ...entry, resources: entry.resources } } } }
  // Dynamic consent binds the root bytes actually read; main recomputes every digest from these bytes (§4.3).
  const bytes = command.observation.skillMdBytes
  if (!(bytes instanceof Uint8Array)) return { id, command: undefined }
  return { id, command: { action: "observe", ref, serverName, observation: { entry: { ...entry, resources: "dynamic" }, skillMdBytes: bytes } } }
}
