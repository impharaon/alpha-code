// Which model a subagent, a model-picking tool, and the title/summary of a chat work with. Nobody but the user changes
// who pays: a model the user gave an agent or tool setting counts whoever pays for the step; one that somebody else
// names (the model that works, a project, an extension) is a suggestion, and `codepuppy-models` (`payer.rs`) says
// whether it counts for the step's payer. Where it does not, the work uses an allowed model or says why none was used,
// never changing who pays or exchanging a named model silently.

import type { Plugin } from "@opencode/plugin"
import { isAgentModelOfTheUser, userToolModel, type ToolModel } from "@opencode/plugin/codepuppy-agent-models"
import { Model } from "@opencode/schema/model"
import { renderWrapper, TOOL_MODEL_ID, WORK_MODEL_ID } from "./context-injection"
import { handedOn, type SuggestionCounts } from "./model-facts"

type Ref = { readonly providerID: string; readonly id: string; readonly variant?: string }
/** The model a call works with, and the one that was named for it and did not count. */
export type WorkModel = { readonly model: Ref; readonly insteadOf?: Ref }

/** Where the metadata of a tool call keeps its {@link WorkModel}, for the card of the call. */
export const WORK_MODEL_KEY = "codepuppyWorkModel"

const record = (value: unknown): value is Record<string, unknown> => !!value && typeof value === "object" && !Array.isArray(value)
const isSame = (one: Ref, other: Ref) => one.providerID === other.providerID && one.id === other.id
const acceptsImages = (model: { readonly capabilities: { readonly input: readonly string[] } }) =>
  model.capabilities.input.some((item) => item.startsWith("image"))
const configuredRef = (model: ToolModel) =>
  `${model.providerID}/${model.id}${model.variant ? `#${model.variant}` : ""}`
const read = (value: unknown): Ref | undefined => {
  if (typeof value !== "string" || !value) return
  // The tool itself refuses what is no name of a model.
  try { return Model.Ref.parse(value) } catch { return }
}
const appendNote = <T extends { content?: unknown; output?: unknown }>(result: T, note: string): T => {
  if (typeof result.content === "string") return { ...result, content: `${result.content}\n${note}` }
  if (Array.isArray(result.content)) return { ...result, content: [...result.content, { type: "text" as const, text: note }] }
  if (typeof result.output === "string") return { ...result, output: `${result.output}\n${note}` }
  return { ...result, content: note }
}

type Input = {
  counts: SuggestionCounts
  /** The model in an agent the user imported on its own. */
  ownPackageModel(agent: string): Promise<string | undefined>
}

type ToolModelSpec = {
  readonly name: "generate_image" | "generate_video" | "classify"
  readonly kind: "image" | "video" | "decision"
  readonly setting?: string
  readonly configured: () => ToolModel | undefined
  readonly accepts?: (model: { readonly capabilities: { readonly input: readonly string[] } }, input: Record<string, unknown>) => boolean
  readonly missing: (input: Record<string, unknown>) => string
  readonly keepFallbackNote?: boolean
}

export async function registerWorkModels(context: Plugin.Context, input: Input) {
  const directory = context.location.directory
  /**
   * The model the engine recorded for the step making a tool call (`messageID`), falling back to the session's latest
   * recorded assistant step or explicit `session.model`. Never recomputes `SessionRunnerModel.select` or reads the
   * global `model.default()`, which follows the newest chat across all projects.
   */
  const stepModel = async (sessionID: string, messageID?: string): Promise<Ref | undefined> => {
    const messages = await context.session.context({ sessionID: sessionID as never }).catch(() => undefined)
    if (messages) {
      const exact = messageID
        ? messages.find((message) => message.type === "assistant" && message.id === messageID)
        : undefined
      if (exact?.type === "assistant") return exact.model
      for (let index = messages.length - 1; index >= 0; index -= 1) {
        const message = messages[index]
        if (message?.type === "assistant") return message.model
      }
    }
    const session = await context.session.get({ sessionID: sessionID as never }).catch(() => undefined)
    return session?.model ?? undefined
  }
  /** One and the same provider needs no question. */
  const counts = async (chat: Ref, named: Ref) =>
    chat.providerID === named.providerID || (await input.counts({ chat: chat.providerID, named: named.providerID }))

  const workModel = async (sessionID: string, messageID: string | undefined, call: Record<string, unknown>): Promise<WorkModel | undefined> => {
    const chat = await stepModel(sessionID, messageID)
    if (!chat || typeof call.agent !== "string") return
    const agentID = call.agent
    const child = typeof call.sessionID === "string" && call.sessionID
      ? await context.session.get({ sessionID: call.sessionID as never }).catch(() => undefined)
      : undefined
    const configured = read(await input.ownPackageModel(agentID))
    const given: Ref | undefined = configured ?? (await context.agent.get({ agentID: agentID as never }).then((found) => found.data?.model, () => undefined))
    const users = given && (configured || isAgentModelOfTheUser(directory, agentID, given)) ? given : undefined
    // What the engine goes by (`packages/core/src/tool/plugin/subagent.ts`): the call, then the agent, then what the child ran on.
    const asked = read(call.model)
    if (typeof call.model === "string" && call.model && !asked) return
    const named = asked ?? (child?.agent === agentID ? child.model : given) ?? child?.model
    if (!named || (isSame(named, chat) && !users)) return
    if (users && isSame(named, users)) return { model: named }
    if (await counts(chat, named)) return isSame(named, chat) ? undefined : { model: named }
    return { model: users ?? chat, insteadOf: named }
  }

  // Every built-in tool that picks a model by itself (`generate_image`, `generate_video`, `classify`) shares ONE rule:
  // honor the user's own setting if usable; otherwise pick only a model with the same payer as the step making the call;
  // never silently exchange or drop a model named in the call.
  const specs: readonly ToolModelSpec[] = [
    {
      name: "generate_image",
      kind: "image",
      setting: "experimental.image_generate.model",
      configured: () => userToolModel(directory, "image_generate"),
      accepts: (model, value) => !(Array.isArray(value.images) && value.images.length > 0) || acceptsImages(model),
      missing: (value) =>
        Array.isArray(value.images) && value.images.length > 0
          ? "None of the available image models accept input images."
          : "No image model is available.",
      keepFallbackNote: true,
    },
    {
      name: "generate_video",
      kind: "video",
      setting: "experimental.video_generate.model",
      configured: () => userToolModel(directory, "video_generate"),
      missing: () => "No video model is available.",
    },
    {
      name: "classify",
      kind: "decision",
      configured: () => undefined,
      missing: () => "No decision model is available.",
    },
  ]

  await context.tool.transform((editor) => {
    editor.update("subagent", (tool) => {
      const execute = tool.execute
      tool.execute = async (value, call) => {
        const work = record(value) ? await workModel(call.sessionID, call.messageID, value) : undefined
        if (!work) return execute(value, call)
        const { model, insteadOf } = work
        const result = await execute(insteadOf ? { ...(value as Record<string, unknown>), model: handedOn(model) } : value, call)
        const metadata = { ...result.metadata, [WORK_MODEL_KEY]: work }
        if (!insteadOf) return { ...result, metadata }
        const said = renderWrapper(WORK_MODEL_ID, { label: handedOn(model), body: handedOn(insteadOf) })
        return appendNote({ ...result, metadata }, said)
      }
    })

    for (const spec of specs) {
      editor.update(spec.name, (tool) => {
        const execute = tool.execute
        tool.execute = async (value, call) => {
          if (!record(value)) return execute(value, call)
          // Ensure ConfigAgentPlugin's transform ran for the latest config before reading `userToolModel`.
          await context.agent.list().catch(() => undefined)
          const chat = await stepModel(call.sessionID, call.messageID)
          const session = await context.session.get({ sessionID: call.sessionID as never }).catch(() => undefined)
          const configured = spec.configured()
          const available = (await context.model.list({ types: [spec.kind] })).data
          const candidates = spec.accepts ? available.filter((model) => spec.accepts!(model, value)) : available
          const pickSamePayer = async (): Promise<Ref | undefined> => {
            if (!chat) return undefined
            const sameProvider = candidates.find((model) => model.providerID === chat.providerID)
            if (sameProvider) return { providerID: sameProvider.providerID, id: sameProvider.id }
            for (const candidate of candidates) {
              if (await counts(chat, candidate)) return { providerID: candidate.providerID, id: candidate.id }
            }
            return undefined
          }
          const preferred = configured
            ? available.find((model) => model.providerID === configured.providerID && model.id === configured.id)
            : undefined
          const variantMissing =
            configured?.variant !== undefined &&
            preferred !== undefined &&
            !preferred.variants.some((variant) => variant.id === configured.variant)
          const configuredUsable =
            configured !== undefined &&
            preferred !== undefined &&
            !variantMissing &&
            (!spec.accepts || spec.accepts(preferred, value))

          if (typeof value.model === "string" && value.model) {
            const asked = read(value.model)
            if (!asked) return execute(value, call)
            const isUsersPick = configured !== undefined && isSame(asked, configured)
            if (isUsersPick || (chat && (await counts(chat, asked)))) return execute(value, call)
            const used = configuredUsable ? configured : await pickSamePayer()
            if (!used) {
              const where = spec.setting
                ? `To use it, set ${spec.setting}.`
                : "Switch the chat's model to use a model from another payer."
              throw new Error(
                `Model "${handedOn(asked)}" was not used because it would change who pays, and no ${spec.kind} model with the same payer is available. ${where}`,
              )
            }
            const next = configuredUsable
              ? (({ model: _dropped, ...rest }) => rest)(value)
              : { ...value, model: `${used.providerID}/${used.id}` }
            const result = await execute(next, call)
            const work: WorkModel = { model: used, insteadOf: asked }
            const metadata = { ...result.metadata, [WORK_MODEL_KEY]: work }
            const where = spec.setting
              ? `to use it, set ${spec.setting}`
              : "switch the chat's model to use another payer"
            const said = renderWrapper(TOOL_MODEL_ID, {
              label: handedOn(used),
              body: `${handedOn(asked)} (${where})`,
            })
            return appendNote({ ...result, metadata }, said)
          }

          if (configuredUsable) return execute(value, call)
          const pick = await pickSamePayer()
          if (!pick) throw new Error(spec.missing(value))
          const upstreamDefault =
            candidates.find((model) => model.providerID === session?.model?.providerID) ?? candidates[0]
          if (upstreamDefault && isSame(upstreamDefault, pick)) return execute(value, call)
          const result = await execute({ ...value, model: `${pick.providerID}/${pick.id}` }, call)
          if (spec.keepFallbackNote && configured !== undefined) {
            const reason = !preferred
              ? "isn't available"
              : variantMissing
                ? `has no variant "${configured.variant}"`
                : "doesn't accept input images"
            const note = `${configuredRef(configured)} ${reason}; used ${pick.providerID}/${pick.id}.`
            const anchor = "the notice gives the exact path."
            if (typeof result.output === "string" && result.output.includes(anchor)) {
              return { ...result, output: result.output.replace(anchor, `${anchor} ${note}`) }
            }
            return appendNote(result, note)
          }
          return result
        }
      })
    }
  })

  // A session with no explicit model (e.g. an automation running on 自动) falls back in `SessionRunnerModel.select` to
  // `agent.model` before `model.default()`. When that agent model is a suggestion from a project or extension rather
  // than the user's own config, check `suggestion_counts` against the default model and pin the default if it would
  // change who pays.
  await context.session.hook("prompt", async (event) => {
    const session = await context.session.get({ sessionID: event.sessionID }).catch(() => undefined)
    if (!session || session.model) return
    const agentID = session.agent ?? (await context.agent.list()).data[0]?.id
    if (!agentID) return
    const agentModel = await context.agent.get({ agentID: agentID as never }).then((found) => found.data?.model, () => undefined)
    if (!agentModel) return
    if (isAgentModelOfTheUser(directory, agentID, agentModel)) return
    if (await input.ownPackageModel(agentID)) return
    const fallback = (await context.model.default()).data
    if (!fallback || (await counts(fallback, agentModel))) return
    await context.session.switchModel({
      sessionID: event.sessionID,
      model: { providerID: fallback.providerID, id: fallback.id } as never,
    })
  })

  // A project can name the model of the agents `title` and `compaction`. An answer of another provider than the one that was asked
  // for makes the engine take the chat's own model (`packages/core/src/session/runner/model.ts`).
  await context.session.hook("experimental.model.resolve", async (event) => {
    if (event.kind !== "title" && event.kind !== "compaction") return
    const chat = (await stepModel(event.sessionID)) ?? (await context.model.default()).data ?? undefined
    if (!chat || isAgentModelOfTheUser(directory, event.agent, event.model)) return
    if (!(await counts(chat, event.model))) event.model = chat as typeof event.model
  })
}
