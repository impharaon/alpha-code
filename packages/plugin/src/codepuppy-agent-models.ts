// north-star:codepuppy-owned — which model the user's own documents give an agent. The engine writes it down where it reads
// them, the extension asks when a subagent starts; both bundles run in one process. The app's engine reads no document of a
// project (`packages/core/src/config/discovery.ts`, #1994): what one says comes through the extension and is not among these.

export type AgentModel = { readonly providerID: string; readonly id: string }
export type ToolModel = { readonly providerID: string; readonly id: string; readonly variant?: string }
export type ImageModel = ToolModel
export type ToolModelKind = "image_generate" | "video_generate"
type ToolModelSetting = boolean | { readonly model?: { readonly providerID: string; readonly model: string; readonly variant?: string } }
type Configured = {
  readonly info: {
    readonly agents?: Readonly<Record<string, { readonly model?: { readonly providerID: string; readonly model: string } }>>
    readonly experimental?: {
      readonly image_generate?: ToolModelSetting
      readonly video_generate?: ToolModelSetting
    }
  }
}

const slot = Symbol.for("codepuppy.agent-models.v1")
const toolSlot = Symbol.for("codepuppy.tool-models.v1")
const scope = globalThis as typeof globalThis & {
  [slot]?: Map<string, ReadonlyMap<string, AgentModel>>
  [toolSlot]?: Map<string, ReadonlyMap<ToolModelKind, ToolModel>>
}
const folders: NonNullable<(typeof scope)[typeof slot]> = (scope[slot] ??= new Map())
const toolFolders: NonNullable<(typeof scope)[typeof toolSlot]> = (scope[toolSlot] ??= new Map())

const readToolModel = (setting: ToolModelSetting): ToolModel | undefined =>
  typeof setting === "object" && setting.model
    ? {
        providerID: setting.model.providerID,
        id: setting.model.model,
        ...(setting.model.variant === undefined ? {} : { variant: setting.model.variant }),
      }
    : undefined

/** The models `documents` give the agents (and `experimental.{image,video}_generate`) of `directory`, as it is configured now. A later document counts more. */
export function rememberAgentModels(directory: string, documents: readonly Configured[]) {
  const models = new Map<string, AgentModel>()
  const tools = new Map<ToolModelKind, ToolModel>()
  for (const { info } of documents) {
    for (const [name, { model }] of Object.entries(info.agents ?? {}))
      if (model) models.set(name, { providerID: model.providerID, id: model.model })
    for (const kind of ["image_generate", "video_generate"] as const) {
      const setting = info.experimental?.[kind]
      if (setting === undefined) continue
      const model = readToolModel(setting)
      if (model) tools.set(kind, model)
      else tools.delete(kind)
    }
  }
  folders.set(directory, models)
  if (tools.size > 0) toolFolders.set(directory, tools)
  else toolFolders.delete(directory)
}

/** Whether `model` is the one the user gave `agent` in `directory`: no project, extension or model named it. */
export function isAgentModelOfTheUser(directory: string, agent: string, model: AgentModel) {
  const given = folders.get(directory)?.get(agent)
  return given !== undefined && given.providerID === model.providerID && given.id === model.id
}

/** The model the user configured for `kind` in `directory` (`experimental.<kind>.model`), if any. */
export function userToolModel(directory: string, kind: ToolModelKind): ToolModel | undefined {
  return toolFolders.get(directory)?.get(kind)
}

/** The image model the user configured for `directory` (`experimental.image_generate.model`), if any. */
export function userImageModel(directory: string): ImageModel | undefined {
  return userToolModel(directory, "image_generate")
}
