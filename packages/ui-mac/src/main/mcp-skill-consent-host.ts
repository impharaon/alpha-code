import {
  skillConsentDigest,
  type McpSkillConsentState,
  type SkillConsentBinding,
  type SkillConsentReply,
} from "@opencode/util/codepuppy-skill-consent"
import type { Reader, Writer } from "./packages-store"
import { observeMcpSkillConsent, readMcpSkillConsent, type RemoteSkillRef } from "./packages-store/mcp-skill-consents"
import { parseSkillConsentRequest, type EngineSkillConsentCommand, type SkillConsentReplyMessage } from "./skill-consent-message"

export type SkillConsentStore = { read<T>(fn: (db: Reader) => T): T; write<T>(fn: (db: Writer) => T): Promise<T> }

type Observed = { contentSha256: string; binding: SkillConsentBinding; revision: number; revoked: boolean }

const refKey = (ref: RemoteSkillRef) =>
  JSON.stringify([ref.scope.kind, ref.scope.kind === "project" ? ref.scope.projectKey : "", ref.serverKey, ref.uri])

/**
 * Main's side of the skill consent port (design §4.3 / §4.8 / §5.1). The digest is always recomputed here from the static
 * manifest or the raw root bytes the engine read, never taken from the caller. Each ref keeps an increasing observation
 * revision for the whole app run, so it spans sidecar generations; the consent rows stay the only persistent truth.
 */
export function createMcpSkillConsentHost(store: () => SkillConsentStore) {
  const observed = new Map<string, Observed>()

  const state = (current: Observed, stored: string | undefined): McpSkillConsentState => ({
    state: stored === current.contentSha256 ? "approved" : current.revoked ? "changed" : "unapproved",
    binding: current.binding,
    contentSha256: current.contentSha256,
  })

  async function command(input: EngineSkillConsentCommand): Promise<SkillConsentReply> {
    const key = refKey(input.ref)
    try {
      if (input.action === "read") {
        const current = observed.get(key)
        // Never observed in this run: nothing to bind a decision to yet.
        if (!current) return { ok: true, action: "read", consent: { state: "unapproved" }, revision: 0 }
        const stored = store().read((db) => readMcpSkillConsent(db, input.ref))?.contentSha256
        return { ok: true, action: "read", consent: state(current, stored), revision: current.revision }
      }
      const digest = skillConsentDigest(input.observation)
      const prior = observed.get(key)
      const current =
        prior && prior.contentSha256 === digest.contentSha256
          ? prior
          : { ...digest, revision: (prior?.revision ?? 0) + 1, revoked: prior?.revoked ?? false }
      observed.set(key, current)
      // A different digest deletes the stored approval in the same write (OR-C3); returning to old bytes never revives it.
      const result = await store().write((db) => observeMcpSkillConsent(db, input.ref, digest.contentSha256))
      if (result === "changed") current.revoked = true
      if (result === "approved") current.revoked = false
      return {
        ok: true,
        action: "observe",
        consent: state(current, result === "approved" ? current.contentSha256 : undefined),
        revision: current.revision,
      }
    } catch {
      // The decision cannot be read or recorded: the engine keeps the skill unavailable (fail-closed).
      return { ok: false, reason: "store-unavailable" }
    }
  }

  return {
    command,
    /** parentPort glue: answers one sidecar request; anything else is left for the next receiver. */
    receive(message: unknown, post: (reply: SkillConsentReplyMessage) => void): boolean {
      const request = parseSkillConsentRequest(message)
      if (!request) return false
      const reply: Promise<SkillConsentReply> = request.command
        ? command(request.command)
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
