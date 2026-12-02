// Host consent port for Skills over MCP (DESIGN-mcp-2026-extensions §4.3/§4.8/§5.1, R-C).
// The main process owns the consent store; the engine only reports observations and reads decisions.
import { createHash } from "node:crypto"

export type McpSkillScope = { kind: "global" } | { kind: "project"; projectKey: string }
export type RemoteSkillRef = { scope: McpSkillScope; serverKey: string; uri: string }
export type SkillFile = { uri: string; digest: `sha256:${string}`; size: number }
export type McpSkill = {
  uri: string
  frontmatter: { name: string; description: string; [key: string]: unknown }
  resources: SkillFile[] | "dynamic"
  _meta?: Record<string, unknown>
}
export type SkillDescriptor = {
  id: string
  name: string
  description?: string
  autoinvoke?: boolean
  origin: { kind: "local" } | { kind: "mcp"; ref: RemoteSkillRef; serverName: string }
}
export type SkillConsentBinding =
  | { kind: "static" }
  | { kind: "dynamic"; skillMdSha256: string; skillMdByteLength: number }
export type McpSkillConsentState =
  | { state: "unapproved"; binding?: never; contentSha256?: never }
  | { state: "unapproved" | "approved" | "changed"; binding: SkillConsentBinding; contentSha256: string }
export type SkillConsentObservation =
  | { entry: McpSkill & { resources: SkillFile[] } }
  | { entry: McpSkill & { resources: "dynamic" }; skillMdBytes: Uint8Array }
export type SkillConsentPreview = {
  ref: RemoteSkillRef
  descriptor: SkillDescriptor
  binding: SkillConsentBinding
  contentSha256: string
  revision: number
  description: string
  previousDescription?: string
  changes: { kind: "added" | "changed" | "removed"; text: string }[]
  rootText?: { current: string; previous?: string }
}
// `serverName` is the connection's display name, carried for the consent UI only; it never identifies the skill (that is `ref`).
export type SkillConsentCommand =
  | { action: "observe"; ref: RemoteSkillRef; serverName: string; observation: SkillConsentObservation }
  | { action: "preview"; ref: RemoteSkillRef }
  | { action: "decide"; ref: RemoteSkillRef; expectedSha256: string; expectedRevision: number; decision: "allow" | "not-now" }
  /** `entry` is the listed metadata of a dynamic skill whose root has not been read yet. */
  | { action: "read"; ref: RemoteSkillRef; serverName: string; entry?: McpSkill }
  /** Bytes or frontmatter contradicted the approved manifest: the grant is deleted until the user approves again. */
  | { action: "invalidate"; ref: RemoteSkillRef; serverName: string; reason: "content-mismatch" | "frontmatter-mismatch" }
export type SkillConsentReply =
  | { ok: true; action: "preview"; consent: McpSkillConsentState; revision: number; preview: SkillConsentPreview }
  | { ok: true; action: "observe" | "read" | "decide" | "invalidate"; consent: McpSkillConsentState; revision: number }
  | {
      ok: false
      reason: "content-changed" | "store-unavailable" | "connection-changed" | "resource-unavailable" | "integrity-error"
    }
export type SkillFileRead = { bytes: Uint8Array; mimeType: string; kind: "verified-skill-file" | "untrusted-resource" }

const sha256Hex = (input: string | Uint8Array) => createHash("sha256").update(input).digest("hex")
const utf8Order = (a: string, b: string) => Buffer.compare(Buffer.from(a, "utf8"), Buffer.from(b, "utf8"))

/**
 * The host-internal consent digest (§4.3): 64 lowercase hex characters, never a wire field.
 * Static manifests hash `[entry.uri, sortedResources]`; dynamic skills hash the root `SKILL.md` bytes actually read.
 */
export function skillConsentDigest(observation: SkillConsentObservation): {
  binding: SkillConsentBinding
  contentSha256: string
} {
  const { entry } = observation
  if (entry.resources === "dynamic") {
    if (!("skillMdBytes" in observation)) throw new Error("dynamic skill consent requires the root SKILL.md bytes")
    const skillMdSha256 = sha256Hex(observation.skillMdBytes)
    const skillMdByteLength = observation.skillMdBytes.byteLength
    return {
      binding: { kind: "dynamic", skillMdSha256, skillMdByteLength },
      contentSha256: sha256Hex(JSON.stringify([entry.uri, "dynamic", skillMdSha256, skillMdByteLength])),
    }
  }
  const sortedResources = entry.resources
    .toSorted((a, b) => utf8Order(a.uri, b.uri))
    .map((file) => [file.uri, file.digest, file.size])
  return { binding: { kind: "static" }, contentSha256: sha256Hex(JSON.stringify([entry.uri, sortedResources])) }
}

/** The engine-local id of a remote skill: `mcp-` plus SHA-256 of `[scope, serverKey, uri]`, a safe `skill://` segment. */
export const remoteSkillLocalId = (ref: RemoteSkillRef) => `mcp-${sha256Hex(JSON.stringify([ref.scope, ref.serverKey, ref.uri]))}`

export type SkillConsentHost = {
  command(command: SkillConsentCommand): Promise<SkillConsentReply>
}

const hostKey = Symbol.for("codepuppy.skill-consent.host")
export function publishSkillConsentHost(host: SkillConsentHost) {
  const target = globalThis as { [hostKey]?: SkillConsentHost }
  if (target[hostKey]) throw new Error("skill consent host already published for this process")
  target[hostKey] = host
}
/** The published host, or undefined when this engine was started without one; remote skills then stay unavailable. */
export function publishedSkillConsentHost(): SkillConsentHost | undefined {
  return (globalThis as { [hostKey]?: SkillConsentHost })[hostKey]
}
