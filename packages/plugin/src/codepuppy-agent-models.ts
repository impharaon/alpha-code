// north-star:codepuppy-owned — which model the user's own documents give an agent. The engine writes it down where it reads
// them, the extension asks when a subagent starts; both bundles run in one process. The app's engine reads no document of a
// project (`packages/core/src/config/discovery.ts`, #1994): what one says comes through the extension and is not among these.

export type AgentModel = { readonly providerID: string; readonly id: string }
type Configured = { readonly info: { readonly agents?: Readonly<Record<string, { readonly model?: { readonly providerID: string; readonly model: string } }>> } }

const slot = Symbol.for("codepuppy.agent-models.v1")
const scope = globalThis as typeof globalThis & { [slot]?: Map<string, ReadonlyMap<string, AgentModel>> }
const folders: NonNullable<(typeof scope)[typeof slot]> = (scope[slot] ??= new Map())

/** The models `documents` give the agents of `directory`, as it is configured now. A later document counts more. */
export function rememberAgentModels(directory: string, documents: readonly Configured[]) {
  const models = new Map<string, AgentModel>()
  for (const { info } of documents)
    for (const [name, { model }] of Object.entries(info.agents ?? {}))
      if (model) models.set(name, { providerID: model.providerID, id: model.model })
  folders.set(directory, models)
}

/** Whether `model` is the one the user gave `agent` in `directory`: no project, extension or model named it. */
export function isAgentModelOfTheUser(directory: string, agent: string, model: AgentModel) {
  const given = folders.get(directory)?.get(agent)
  return given !== undefined && given.providerID === model.providerID && given.id === model.id
}
