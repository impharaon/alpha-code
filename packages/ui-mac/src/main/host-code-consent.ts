import { randomUUID } from "node:crypto"
import type { HostCodeError, HostCodePreview, HostCodePreviewRequest, HostCodeResult } from "../../../ext/host/shared/host-code"
import { HostCodeFailure } from "./host-code-prepare"

export type HostCodeCandidate = {
  name: string
  sourceLabel: string
  revisionLabel: string
  sourceKey: string
  revision: string
  project: string
  generation: number
  consentRequired: boolean
  commit(): Promise<{ packageId: string; enabled: boolean }>
  release(): void
}

/** Sender identity comes from Electron, never from the renderer request. A window owns one unconsumed capture. */
export function createHostCodeConsent(resolve: (request: HostCodePreviewRequest) => Promise<HostCodeCandidate>) {
  const previews = new Map<
    number,
    { previewId: string; request: HostCodePreviewRequest; candidate: HostCodeCandidate }
  >()
  const results = new Map<number, Map<string, Promise<HostCodeResult<{ packageId: string; enabled: boolean }>>>>()
  const pending = new Map<number, string>()
  return {
    async preview(sender: number, request: HostCodePreviewRequest): Promise<HostCodeResult<HostCodePreview>> {
      const previewId = randomUUID()
      pending.set(sender, previewId)
      previews.get(sender)?.candidate.release()
      previews.delete(sender)
      try {
        const candidate = await resolve(request)
        if (pending.get(sender) !== previewId) {
          candidate.release()
          return { ok: false, code: "unknown-preview" }
        }
        previews.set(sender, { previewId, request, candidate })
        return {
          ok: true,
          value: {
            previewId,
            name: candidate.name,
            sourceLabel: candidate.sourceLabel,
            revisionLabel: candidate.revisionLabel,
            disclosure: "host-code-unsandboxed-v1",
            consentRequired: candidate.consentRequired,
          },
        }
      } catch (cause) {
        return { ok: false, code: code(cause) }
      }
    },
    confirm(
      sender: number,
      input: { previewId: string; requestId: string },
    ): Promise<HostCodeResult<{ packageId: string; enabled: boolean }>> {
      const cached = results.get(sender) ?? new Map()
      results.set(sender, cached)
      const replay = cached.get(input?.previewId) ?? cached.get("request:" + input?.requestId)
      if (replay) return replay
      const preview = previews.get(sender)
      if (
        !preview ||
        preview.previewId !== input?.previewId ||
        typeof input.requestId !== "string" ||
        !/^[0-9a-f-]{36}$/i.test(input.requestId)
      )
        return Promise.resolve({ ok: false, code: "unknown-preview" })
      previews.delete(sender)
      const result = (async (): Promise<HostCodeResult<{ packageId: string; enabled: boolean }>> => {
        try {
          const current = await resolve(preview.request)
          try {
            if (current.project !== preview.candidate.project) return { ok: false, code: "project-changed" }
            if (current.sourceKey !== preview.candidate.sourceKey) return { ok: false, code: "source-changed" }
            if (current.revision !== preview.candidate.revision || current.generation !== preview.candidate.generation)
              return { ok: false, code: "revision-changed" }
            if (pending.get(sender) !== preview.previewId) return { ok: false, code: "unknown-preview" }
            return { ok: true, value: await current.commit() }
          } finally {
            current.release()
          }
        } catch (cause) {
          return { ok: false, code: code(cause) }
        } finally {
          preview.candidate.release()
        }
      })()
      cached.set(input.previewId, result)
      cached.set("request:" + input.requestId, result)
      return result
    },
    dispose(sender: number) {
      pending.delete(sender)
      previews.get(sender)?.candidate.release()
      previews.delete(sender)
      results.delete(sender)
    },
  }
}

function code(cause: unknown): HostCodeError {
  return cause instanceof HostCodeFailure ? cause.code : "transaction-failed"
}
