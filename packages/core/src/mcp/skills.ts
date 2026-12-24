// north-star:codepuppy-owned
// Skills over MCP (SEP-2640, `io.modelcontextprotocol/skills`): DESIGN-mcp-2026-extensions §4.2, §4.3, §5.1.
export * as McpSkills from "./skills.js"

import { createHash } from "node:crypto"
import { Effect } from "effect"
import z from "zod"
import {
  publishedSkillConsentHost,
  remoteSkillLocalId,
  type McpSkill,
  type McpSkillScope,
  type RemoteSkillRef,
  type SkillConsentCommand,
  type SkillConsentHost,
  type SkillConsentReply,
  type SkillDescriptor,
  type SkillFile,
} from "@opencode/util/codepuppy-skill-consent"
import { isRecord } from "@opencode/util/record"
import matter from "gray-matter"
import { AbsolutePath } from "../schema.js"
import { Skill } from "../skill.js"
import { SkillDiscovery } from "../skill/discovery.js"

export const EXTENSION = "io.modelcontextprotocol/skills"

const SkillFileSchema = z.object({
  uri: z.string().min(1),
  digest: z.string().regex(/^sha256:[0-9a-f]{64}$/) as z.ZodType<`sha256:${string}`>,
  size: z.number().int().nonnegative().max(Number.MAX_SAFE_INTEGER),
})
const McpSkillSchema = z.object({
  uri: z.string().min(1),
  frontmatter: z.object({ name: z.string().min(1), description: z.string() }).catchall(z.unknown()),
  resources: z.union([z.array(SkillFileSchema), z.literal("dynamic")]),
  _meta: z.record(z.string(), z.unknown()).optional(),
})
const CacheSchema = { ttlMs: z.number().int().nonnegative().max(Number.MAX_SAFE_INTEGER), cacheScope: z.enum(["public", "private"]) }
export const ListSkillsResultSchema = z.object({ ...CacheSchema, skills: z.array(McpSkillSchema), nextCursor: z.string().optional() })
export const GetSkillResultSchema = z.object({ ...CacheSchema, skill: McpSkillSchema })
export type ListSkillsResult = z.infer<typeof ListSkillsResultSchema>
export type GetSkillResult = z.infer<typeof GetSkillResultSchema>

/** One server's skill directory with the server identity the host binds consent to. */
export interface Catalog {
  readonly server: string
  readonly serverKey: string
  readonly skills: ReadonlyArray<McpSkill>
}

/** Raw bytes of one `resources/read` content part: `text` as UTF-8, `blob` base64-decoded, never re-serialized. */
export interface ResourceBytes {
  readonly bytes: Uint8Array
  readonly mimeType?: string
}

export interface RemoteInput {
  readonly scope: McpSkillScope
  readonly catalogs: () => Effect.Effect<ReadonlyArray<Catalog>>
  readonly getSkill: (server: string, uri: string) => Effect.Effect<McpSkill, Error>
  readonly read: (server: string, uri: string) => Effect.Effect<ResourceBytes | undefined, Error>
  /** Defaults to the host published by the sidecar; without one, remote skills stay unavailable. */
  readonly consent?: () => SkillConsentHost | undefined
}

/** `mcp-` plus SHA-256 of `[scope, serverKey, uri]`: a safe `skill://` segment that never collides across servers. */
export const localId = (ref: RemoteSkillRef) => Skill.ID.make(remoteSkillLocalId(ref))

/** `serverKey` from what identifies the endpoint and the signed-in subject; token refreshes keep it, sign-ins replace it. */
export const serverKey = (identity: ReadonlyArray<unknown>) =>
  createHash("sha256").update(JSON.stringify(identity)).digest("hex")

export const contentBytes = (part: { readonly text?: string; readonly blob?: string; readonly mimeType?: string }) =>
  "text" in part && typeof part.text === "string"
    ? { bytes: new TextEncoder().encode(part.text), mimeType: part.mimeType }
    : { bytes: Uint8Array.from(Buffer.from(part.blob ?? "", "base64")), mimeType: part.mimeType }

const rootSuffix = "/SKILL.md"
const directoryOf = (entry: McpSkill) => entry.uri.slice(0, -"SKILL.md".length)

/** Rejects manifests the host cannot bind safely: no root, duplicates, or files outside the skill directory. */
export function validEntry(entry: McpSkill): boolean {
  if (!entry.uri.endsWith(rootSuffix) || /%(?![0-9A-Fa-f]{2})/.test(entry.uri)) return false
  if (entry.resources === "dynamic") return true
  const directory = directoryOf(entry)
  const uris = entry.resources.map((file) => file.uri)
  if (new Set(uris).size !== uris.length || !uris.includes(entry.uri)) return false
  return uris.every((uri) => {
    if (!uri.startsWith(directory)) return false
    const rest = decodeSafely(uri.slice(directory.length))
    return rest !== undefined && rest.split("/").every(SkillDiscovery.isSafeSegment)
  })
}

function decodeSafely(value: string) {
  try {
    const decoded = decodeURIComponent(value)
    // An encoded slash or a second encoding layer makes the path ambiguous.
    return decoded.includes("%") || /%2f/i.test(value) ? undefined : decoded
  } catch {
    return undefined
  }
}

const sha256 = (bytes: Uint8Array) => createHash("sha256").update(bytes).digest("hex")

export const verifyFile = (file: SkillFile, bytes: Uint8Array) =>
  bytes.byteLength === file.size && `sha256:${sha256(bytes)}` === file.digest

const deepEqual = (a: unknown, b: unknown): boolean => {
  if (Object.is(a, b)) return true
  if (Array.isArray(a) && Array.isArray(b)) return a.length === b.length && a.every((item, i) => deepEqual(item, b[i]))
  if (isRecord(a) && isRecord(b)) {
    const keys = Object.keys(a)
    return keys.length === Object.keys(b).length && keys.every((key) => Object.hasOwn(b, key) && deepEqual(a[key], b[key]))
  }
  return false
}

/** Parses SKILL.md and requires its frontmatter to equal the listed entry's, field for field. */
export function parseRoot(entry: McpSkill, bytes: Uint8Array) {
  const text = new TextDecoder("utf-8", { fatal: true }).decode(bytes)
  // Remote bytes are untrusted: a `---js` header must never run.
  const parsed = matter(text, {
    engines: {
      javascript: () => {
        throw new Error("executable frontmatter")
      },
    },
  })
  if (!deepEqual(parsed.data, entry.frontmatter)) return undefined
  return parsed.content
}

type Known = { readonly ref: RemoteSkillRef; readonly server: string; readonly entry: McpSkill }

const integrity = (what: string) => new Skill.RemoteLoadError({ message: `Remote skill ${what}; it was not loaded.` })

/** The `Skill.Remote` port backed by MCP servers and the host's consent store. */
export function makeRemote(input: RemoteInput): Skill.Remote {
  const host = input.consent ?? publishedSkillConsentHost
  const known = new Map<string, Known>()
  const command = (cmd: SkillConsentCommand) =>
    Effect.tryPromise(() => {
      const current = host()
      return current ? current.command(cmd) : Promise.resolve<SkillConsentReply>({ ok: false, reason: "store-unavailable" })
    }).pipe(Effect.orElseSucceed((): SkillConsentReply => ({ ok: false, reason: "store-unavailable" })))
  // Skills this engine revoked for a mismatch, with the consent revision at revocation: only a later approval
  // (a new user decision raises the revision) makes them usable again; a failed revocation blocks until restart.
  const revokedAt = new Map<string, number>()
  const approved = (reply: SkillConsentReply, id?: string) => {
    if (!reply.ok || reply.consent.state !== "approved") return false
    const revoked = id === undefined ? undefined : revokedAt.get(id)
    if (revoked === undefined) return true
    if (reply.revision <= revoked) return false
    revokedAt.delete(id!)
    return true
  }
  // §4.8 / §5.1: bytes or frontmatter that contradict the approved manifest revoke the consent at once, so the skill
  // leaves the index and reverting to the old bytes still needs the user's approval.
  const revoke = Effect.fn("McpSkills.revoke")(function* (found: Known, reason: "content-mismatch" | "frontmatter-mismatch", what: string) {
    const reply = yield* command({ action: "invalidate", ref: found.ref, serverName: found.server, reason })
    revokedAt.set(localId(found.ref), reply.ok ? reply.revision : Number.POSITIVE_INFINITY)
    return yield* integrity(what)
  })

  const descriptors = Effect.fn("McpSkills.descriptors")(function* () {
    const catalogs = yield* input.catalogs()
    const result: SkillDescriptor[] = []
    for (const catalog of catalogs) {
      for (const entry of catalog.skills) {
        if (!validEntry(entry)) continue
        const ref: RemoteSkillRef = { scope: input.scope, serverKey: catalog.serverKey, uri: entry.uri }
        const id = localId(ref)
        known.set(id, { ref, server: catalog.server, entry })
        // A static manifest change revokes consent as soon as it is listed; dynamic roots are re-read on load.
        const reply =
          entry.resources === "dynamic"
            ? yield* command({ action: "read", ref, serverName: catalog.server, entry })
            : yield* command({ action: "observe", ref, serverName: catalog.server, observation: { entry: { ...entry, resources: entry.resources } } })
        if (!approved(reply, id)) continue
        const autoinvoke = entry.frontmatter["autoinvoke"]
        result.push({
          id,
          name: entry.frontmatter.name,
          description: entry.frontmatter.description,
          ...(typeof autoinvoke === "boolean" ? { autoinvoke } : {}),
          origin: { kind: "mcp", ref, serverName: catalog.server },
        })
      }
    }
    return result
  })

  // Refreshes the entry and confirms consent for exactly the bytes about to be used (§4.3 activation, §5.1).
  const activate = Effect.fn("McpSkills.activate")(function* (id: Skill.ID) {
    const found = known.get(id)
    if (!found) return undefined
    const entry = yield* input.getSkill(found.server, found.ref.uri).pipe(
      Effect.mapError(() => new Skill.RemoteLoadError({ message: "Remote skill is unavailable." })),
    )
    if (entry.uri !== found.ref.uri || !validEntry(entry)) return yield* integrity("has an invalid manifest")
    known.set(id, { ...found, entry })
    const root = yield* input.read(found.server, entry.uri).pipe(
      Effect.mapError(() => new Skill.RemoteLoadError({ message: "Remote skill is unavailable." })),
    )
    if (!root) return yield* new Skill.RemoteLoadError({ message: "Remote skill is unavailable." })
    const reply =
      entry.resources === "dynamic"
        ? yield* command({ action: "observe", ref: found.ref, serverName: found.server, observation: { entry: { ...entry, resources: "dynamic" }, skillMdBytes: root.bytes } })
        : yield* command({ action: "observe", ref: found.ref, serverName: found.server, observation: { entry: { ...entry, resources: entry.resources } } })
    if (!approved(reply, id))
      return yield* new Skill.RemoteLoadError({ message: "Remote skill changed or is not approved; it needs the user's consent before use." })
    if (entry.resources !== "dynamic") {
      const file = entry.resources.find((item) => item.uri === entry.uri)
      if (!file || !verifyFile(file, root.bytes)) return yield* revoke({ ...found, entry }, "content-mismatch", "content does not match its manifest")
    }
    return { ...found, entry, root: root.bytes }
  })

  return {
    descriptors,
    load: Effect.fn("McpSkills.load")(function* (id) {
      const active = yield* activate(id)
      if (!active) return undefined
      const content = yield* Effect.try({
        try: () => parseRoot(active.entry, active.root),
        catch: () => "unreadable" as const,
      }).pipe(Effect.orElseSucceed(() => "unreadable" as const))
      if (content === "unreadable") return yield* revoke(active, "frontmatter-mismatch", "SKILL.md is unreadable")
      if (content === undefined) return yield* revoke(active, "frontmatter-mismatch", "SKILL.md does not match its listed description")
      return Skill.Info.make({
        id,
        name: Skill.Name.make(active.entry.frontmatter.name),
        description: active.entry.frontmatter.description,
        path: AbsolutePath.make(Skill.uri(id, "SKILL.md")),
        content,
      })
    }),
    readFile: Effect.fn("McpSkills.readFile")(function* (id, file) {
      const found = known.get(id)
      if (!found) return undefined
      const rest = file.replace(/^\/+/, "")
      if (rest !== "" && !rest.split("/").every(SkillDiscovery.isSafeSegment)) return undefined
      const consent = yield* command({ action: "read", ref: found.ref, serverName: found.server })
      if (!approved(consent, id))
        return yield* new Skill.RemoteLoadError({ message: "Remote skill is not approved; it needs the user's consent before use." })
      const uri = directoryOf(found.entry) + rest.split("/").map(encodeURIComponent).join("/")
      const isRoot = rest === "SKILL.md"
      if (found.entry.resources === "dynamic" && !isRoot) {
        // Dynamic sub-files are plain tool data: no digest vouches for them and they grant nothing.
        const read = yield* input.read(found.server, uri).pipe(Effect.mapError(() => new Skill.RemoteLoadError({ message: "Remote skill file is unavailable." })))
        return read && { bytes: read.bytes, mimeType: read.mimeType ?? "application/octet-stream", kind: "untrusted-resource" as const }
      }
      if (isRoot) {
        const active = yield* activate(id)
        if (!active) return undefined
        return { bytes: active.root, mimeType: "text/markdown", kind: "verified-skill-file" as const }
      }
      const listed = found.entry.resources === "dynamic" ? undefined : found.entry.resources.find((item) => item.uri === uri)
      if (!listed) return undefined
      const read = yield* input.read(found.server, uri).pipe(Effect.mapError(() => new Skill.RemoteLoadError({ message: "Remote skill file is unavailable." })))
      if (!read) return undefined
      if (!verifyFile(listed, read.bytes)) {
        // The listed digest no longer holds: the approved manifest is contradicted, so its consent is revoked.
        return yield* revoke(found, "content-mismatch", "file does not match its manifest")
      }
      return { bytes: read.bytes, mimeType: read.mimeType ?? "application/octet-stream", kind: "verified-skill-file" as const }
    }),
  }
}
