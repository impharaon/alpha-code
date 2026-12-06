import { randomUUID } from "node:crypto"
import { Client, ProtocolError, INVALID_PARAMS, INVALID_REQUEST, fromJsonSchema } from "@modelcontextprotocol/client"
import type {
  ConnectorLaunchHost,
  DeclaredFirstParty,
  ManagedFirstPartyBinding,
  ManagedPinnedFilesResult,
  PinnedFilesCallPreparation,
  PinnedPreparationProgress,
} from "@opencode/util/codepuppy-connector-launch"
import type { PinnedFileId } from "@opencode/util/codepuppy-pinned-files"
import { isRecord } from "@opencode/util/record"
import { listedFirstPartyTools, listsDeclaration, sameTool } from "./codepuppy-first-party-mcp.js"

const CALL = "codepuppy/pinned-files.call"
const DEADLINE = "codepuppy/pinned-files.deadline"
const businessParams = fromJsonSchema<{ ids: PinnedFileId[] }>({
  type: "object",
  properties: { ids: { type: "array", minItems: 1, items: { type: "string" } } },
  required: ["ids"],
  additionalProperties: false,
})
// SDK 2.3.1 passes the complete params object to custom schemas, including protocol _meta.
// Validate only business fields here; correlation is read from ctx.mcpReq below.
const params = {
  "~standard": {
    ...businessParams["~standard"],
    validate(value: unknown) {
      if (!isRecord(value)) return businessParams["~standard"].validate(value)
      const { _meta, ...business } = value
      return businessParams["~standard"].validate(business)
    },
  },
}
const result = fromJsonSchema<ManagedPinnedFilesResult>({
  oneOf: [
    {
      type: "object",
      properties: {
        ok: { const: true },
        files: {
          type: "array",
          items: {
            type: "object",
            properties: { id: { type: "string" }, path: { type: "string" } },
            required: ["id", "path"],
            additionalProperties: false,
          },
        },
      },
      required: ["ok", "files"],
      additionalProperties: false,
    },
    {
      type: "object",
      properties: {
        ok: { const: false },
        error: { enum: ["unknown-file", "network", "integrity", "disk", "cancelled"] },
      },
      required: ["ok", "error"],
      additionalProperties: false,
    },
  ],
})

/**
 * DESIGN-v033-plugins-preview-office §4.8 / R11:a managed call that cannot carry a trusted preparation is refused by name,
 * never sent with an empty `_meta`. The message is what the tool card shows.
 */
export class McpToolError extends Error {
  readonly code: "trusted_preparation_missing" | "trusted_preparation_refuted"
  readonly tools?: string[]
  constructor(input: { code: "trusted_preparation_missing" } | { code: "trusted_preparation_refuted"; tools: string[] }) {
    super(
      input.code === "trusted_preparation_refuted"
        ? "视频组件和应用登记的不一致,这次没有调用。(trusted_preparation_refuted)"
        : "这次调用缺少应用的授权准备,没有调用。(trusted_preparation_missing)",
    )
    this.name = "McpToolError"
    this.code = input.code
    if (input.code === "trusted_preparation_refuted") this.tools = input.tools
  }
}

/** Declared tools the listing does not carry as declared, and listed tools the declaration does not have. */
function mismatched(declared: Parameters<typeof listsDeclaration>[0], listed: Parameters<typeof listsDeclaration>[1]) {
  const names = new Set<string>()
  for (const tool of declared) if (!listed.some((live) => live.name === tool.name && sameTool(tool, live))) names.add(tool.name)
  for (const live of listed) if (!declared.some((tool) => tool.name === live.name)) names.add(live.name)
  return [...names].sort()
}

/** One verified client owns this table. No initialize context, server name or session lookup routes progress. */
export function registerPinnedFilesHandler(
  client: Client,
  managed: { binding: ManagedFirstPartyBinding; declaration: DeclaredFirstParty },
  prepareFiles: ConnectorLaunchHost["prepareFiles"],
) {
  const allowed = new Set(managed.declaration.recipe?.map((recipe) => recipe.id))
  const calls = new Map<
    string,
    {
      preparation: PinnedFilesCallPreparation
      signal: AbortSignal
      deadline: number
      sequence: number
      pending: Promise<void>
      failure?: { error: unknown }
    }
  >()
  const lifetime = new AbortController()
  // unlisted —(listed, as declared)→ matched; —(listed, not as declared)→ refuted; refuted —(listed again, as declared)→ matched.
  let association: "unlisted" | "matched" | "refuted" = "unlisted"
  let refutedTools: string[] = []
  const firstListing = Promise.withResolvers<void>()
  const tools = listedFirstPartyTools(managed.declaration) ?? []
  client.setRequestHandler("codepuppy/pinned-files.ensure", { params, result }, async (input, ctx) => {
    const meta = ctx.mcpReq._meta
    const token = meta?.[CALL]
    const call = typeof token === "string" ? calls.get(token) : undefined
    if (association !== "matched" || !call || !Number.isSafeInteger(meta?.[DEADLINE]) || meta?.[DEADLINE] !== call.deadline)
      throw new ProtocolError(INVALID_REQUEST, "Pinned files require an active managed tool call")
    if (!input.ids.every((id) => allowed.has(id)))
      throw new ProtocolError(INVALID_PARAMS, "Pinned file is outside this managed declaration")
    const signal = AbortSignal.any([ctx.mcpReq.signal, call.signal, lifetime.signal])
    if (signal.aborted || Date.now() >= call.deadline) return { ok: false, error: "cancelled" } as const
    const value = await prepareFiles({ binding: managed.binding, ids: [...new Set(input.ids)] }, signal, (update) => {
      if (calls.get(token as string) !== call || signal.aborted) return
      const progress: PinnedPreparationProgress = { ...update, sequence: ++call.sequence }
      call.pending = call.pending
        .then(() => {
          if (calls.get(token as string) === call && !signal.aborted) return call.preparation.report(progress)
        })
        .catch((error: unknown) => {
          call.failure = { error }
        })
    })
    await call.pending
    if (call.failure) throw call.failure.error
    return signal.aborted ? ({ ok: false, error: "cancelled" } as const) : value
  })
  return {
    /** Advances this connection's association; returns the tool names that do not match the declaration (for one log line). */
    listed(listed: Parameters<typeof listsDeclaration>[1]): string[] {
      association = tools.length > 0 && listsDeclaration(tools, listed) ? "matched" : "refuted"
      refutedTools = association === "refuted" ? mismatched(tools, listed) : []
      firstListing.resolve()
      return association === "refuted" ? refutedTools : []
    },
    async withCall<T>(input: {
      preparation?: PinnedFilesCallPreparation
      signal: AbortSignal
      deadline: number
      run: (meta: Record<string, string | number>, signal: AbortSignal) => Promise<T>
    }) {
      if (association === "unlisted") {
        const waiting = AbortSignal.any([input.signal, lifetime.signal])
        await new Promise<void>((resolve, reject) => {
          if (waiting.aborted) return reject(waiting.reason)
          const abort = () => reject(waiting.reason)
          waiting.addEventListener("abort", abort, { once: true })
          void firstListing.promise.then(() => {
            waiting.removeEventListener("abort", abort)
            resolve()
          })
        })
      }
      if (association === "refuted") throw new McpToolError({ code: "trusted_preparation_refuted", tools: refutedTools })
      if (!input.preparation) throw new McpToolError({ code: "trusted_preparation_missing" })
      const token = randomUUID()
      const scope = new AbortController()
      const signal = AbortSignal.any([input.signal, scope.signal, lifetime.signal])
      const call = {
        preparation: input.preparation,
        signal,
        deadline: input.deadline,
        sequence: 0,
        pending: Promise.resolve(),
      }
      calls.set(token, call)
      try {
        return await input.run({ [CALL]: token, [DEADLINE]: input.deadline }, signal)
      } finally {
        calls.delete(token)
        scope.abort()
        await call.pending
      }
    },
    close() {
      association = "unlisted"
      calls.clear()
      lifetime.abort()
    },
  }
}
