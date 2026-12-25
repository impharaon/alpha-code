// Which model a subagent works with, and the title and the summary of a chat. Nobody but the user changes who pays: a model the
// user gave an agent counts whoever pays for the chat; one that somebody else names (the model that works, a project, an extension)
// is a suggestion, and `codepuppy-models` (`payer.rs`) says whether it counts in this chat. Where it does not, the work goes on with
// the model it would have had without the suggestion, and the answer of the call says so and its metadata keeps both.

import type { Plugin } from "@opencode/plugin"
import { isAgentModelOfTheUser, userImageModel } from "@opencode/plugin/codepuppy-agent-models"
import { Model } from "@opencode/schema/model"
import { renderWrapper, WORK_MODEL_ID } from "./context-injection"
import { handedOn, type SuggestionCounts } from "./model-facts"

type Ref = { readonly providerID: string; readonly id: string; readonly variant?: string }
/** The model a call's subagent works with, and the one that was named for it and did not count. */
export type WorkModel = { readonly model: Ref; readonly insteadOf?: Ref }

/** Where the metadata of a tool call keeps its {@link WorkModel}, for the card of the call. */
export const WORK_MODEL_KEY = "codepuppyWorkModel"

const record = (value: unknown): value is Record<string, unknown> => !!value && typeof value === "object" && !Array.isArray(value)
const isSame = (one: Ref, other: Ref) => one.providerID === other.providerID && one.id === other.id
const acceptsImages = (model: { readonly capabilities: { readonly input: readonly string[] } }) =>
  model.capabilities.input.some((item) => item.startsWith("image"))
const read = (value: unknown): Ref | undefined => {
  if (typeof value !== "string" || !value) return
  // The tool itself refuses what is no name of a model.
  try { return Model.Ref.parse(value) } catch { return }
}

type Input = {
  counts: SuggestionCounts
  /** The model in an agent the user imported on its own. */
  ownPackageModel(agent: string): Promise<string | undefined>
}

export async function registerWorkModels(context: Plugin.Context, input: Input) {
  const directory = context.location.directory
  const chatModel = async (sessionID: string): Promise<Ref | undefined> => {
    const session = await context.session.get({ sessionID: sessionID as never })
    return session.model ?? (await context.model.default()).data ?? undefined
  }
  /** One and the same provider needs no question. */
  const counts = async (chat: Ref, named: Ref) =>
    chat.providerID === named.providerID || (await input.counts({ chat: chat.providerID, named: named.providerID }))

  const workModel = async (sessionID: string, call: Record<string, unknown>): Promise<WorkModel | undefined> => {
    const chat = await chatModel(sessionID)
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

  await context.tool.transform((editor) => {
    editor.update("subagent", (tool) => {
      const execute = tool.execute
      tool.execute = async (value, call) => {
        const work = record(value) ? await workModel(call.sessionID, value) : undefined
        if (!work) return execute(value, call)
        const { model, insteadOf } = work
        const result = await execute(insteadOf ? { ...(value as Record<string, unknown>), model: handedOn(model) } : value, call)
        const metadata = { ...result.metadata, [WORK_MODEL_KEY]: work }
        if (!insteadOf) return { ...result, metadata }
        const said = renderWrapper(WORK_MODEL_ID, { label: handedOn(model), body: handedOn(insteadOf) })
        const content = typeof result.content === "string" ? `${result.content}\n${said}` : [...(result.content ?? []), { type: "text" as const, text: said }]
        return { ...result, content, metadata }
      }
    })

    // The picture tool falls back to the first image model it finds when none belongs to the chat's provider. Only the
    // user's own pick (`experimental.image_generate.model`) or a model with the same payer as the chat may run;
    // otherwise the tool says what is missing, as it does today without any image model.
    editor.update("generate_image", (tool) => {
      const execute = tool.execute
      tool.execute = async (value, call) => {
        if (!record(value)) return execute(value, call)
        // Ensure ConfigAgentPlugin's transform ran for the latest config before reading `userImageModel`.
        await context.agent.list().catch(() => undefined)
        const session = await context.session.get({ sessionID: call.sessionID as never })
        const chat: Ref | undefined = session.model ?? (await context.model.default()).data ?? undefined
        const configured = userImageModel(directory)
        const hasImages = Array.isArray(value.images) && value.images.length > 0
        const available = (await context.model.list({ types: ["image"] })).data
        const candidates = hasImages ? available.filter(acceptsImages) : available
        const pickSamePayer = async (): Promise<Ref | undefined> => {
          if (!chat) return undefined
          const sameProvider = candidates.find((model) => model.providerID === chat.providerID)
          if (sameProvider) return { providerID: sameProvider.providerID, id: sameProvider.id }
          for (const candidate of candidates) {
            if (await counts(chat, candidate)) return { providerID: candidate.providerID, id: candidate.id }
          }
          return undefined
        }
        const noImageModel = (): never => {
          throw new Error(
            hasImages
              ? "None of the available image models accept input images."
              : "No image model is available.",
          )
        }
        const preferred = configured
          ? available.find((model) => model.providerID === configured.providerID && model.id === configured.id)
          : undefined
        const configuredUsable =
          configured !== undefined &&
          preferred !== undefined &&
          (configured.variant === undefined || preferred.variants.some((variant) => variant.id === configured.variant)) &&
          (!hasImages || acceptsImages(preferred))

        if (typeof value.model === "string" && value.model) {
          const asked = read(value.model)
          if (!asked) return execute(value, call)
          const isUsersPick = configured !== undefined && isSame(asked, configured)
          if (isUsersPick || (chat && (await counts(chat, asked)))) return execute(value, call)
          if (configuredUsable) {
            const { model: _dropped, ...rest } = value
            return execute(rest, call)
          }
          const pick = await pickSamePayer()
          if (!pick) return noImageModel()
          return execute({ ...value, model: `${pick.providerID}/${pick.id}` }, call)
        }

        if (configuredUsable) return execute(value, call)
        const pick = await pickSamePayer()
        if (!pick) return noImageModel()
        const upstreamDefault =
          candidates.find((model) => model.providerID === session.model?.providerID) ?? candidates[0]
        if (upstreamDefault && isSame(upstreamDefault, pick)) return execute(value, call)
        return execute({ ...value, model: `${pick.providerID}/${pick.id}` }, call)
      }
    })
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
    const chat = await chatModel(event.sessionID)
    if (!chat || isAgentModelOfTheUser(directory, event.agent, event.model)) return
    if (!(await counts(chat, event.model))) event.model = chat as typeof event.model
  })
}
