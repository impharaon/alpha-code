// north-star:codepuppy-owned — which model the user's own documents give an agent. The engine writes it down where it reads
// them, the extension asks when a subagent starts; both bundles run in one process. The app's engine reads no document of a
// project (`packages/core/src/config/discovery.ts`, #1994): what one says comes through the extension and is not among these.

export type AgentModel = { readonly providerID: string; readonly id: string }
export type ImageModel = { readonly providerID: string; readonly id: string; readonly variant?: string }
type Configured = {
  readonly info: {
    readonly agents?: Readonly<Record<string, { readonly model?: { readonly providerID: string; readonly model: string } }>>
    readonly experimental?: {
      readonly image_generate?: boolean | { readonly model?: { readonly providerID: string; readonly model: string; readonly variant?: string } }
    }
  }
}

const slot = Symbol.for("codepuppy.agent-models.v1")
const imageSlot = Symbol.for("codepuppy.image-models.v1")
const scope = globalThis as typeof globalThis & {
  [slot]?: Map<string, ReadonlyMap<string, AgentModel>>
  [imageSlot]?: Map<string, ImageModel>
}
const folders: NonNullable<(typeof scope)[typeof slot]> = (scope[slot] ??= new Map())
const imageFolders: NonNullable<(typeof scope)[typeof imageSlot]> = (scope[imageSlot] ??= new Map())

/** The models `documents` give the agents (and `experimental.image_generate`) of `directory`, as it is configured now. A later document counts more. */
export function rememberAgentModels(directory: string, documents: readonly Configured[]) {
  const models = new Map<string, AgentModel>()
  let image: ImageModel | undefined
  for (const { info } of documents) {
    for (const [name, { model }] of Object.entries(info.agents ?? {}))
      if (model) models.set(name, { providerID: model.providerID, id: model.model })
    const setting = info.experimental?.image_generate
    if (setting !== undefined) {
      image =
        typeof setting === "object" && setting.model
          ? {
              providerID: setting.model.providerID,
              id: setting.model.model,
              ...(setting.model.variant === undefined ? {} : { variant: setting.model.variant }),
            }
          : undefined
    }
  }
  folders.set(directory, models)
  if (image) imageFolders.set(directory, image)
  else imageFolders.delete(directory)
}

/** Whether `model` is the one the user gave `agent` in `directory`: no project, extension or model named it. */
export function isAgentModelOfTheUser(directory: string, agent: string, model: AgentModel) {
  const given = folders.get(directory)?.get(agent)
  return given !== undefined && given.providerID === model.providerID && given.id === model.id
}

/** The image model the user configured for `directory` (`experimental.image_generate.model`), if any. */
export function userImageModel(directory: string): ImageModel | undefined {
  return imageFolders.get(directory)
}
