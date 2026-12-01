// north-star:codepuppy-owned — main prepares managed runtime trees without running package scripts.
import { Effect } from "effect"
import { NpmConfig } from "./npm-config.js"

export async function reifyRuntimeDependencies(input: {
  dir: string
  add?: string[]
  config?: string
  registry?: string
}) {
  const { Arborist } = await import("@npmcli/arborist")
  const options = {
    ...(await Effect.runPromise(NpmConfig.load(input.config ?? input.dir))),
    ...(input.registry ? { registry: input.registry } : {}),
    path: input.dir,
    ignoreScripts: true,
    audit: false,
    windowsHide: true,
    progress: false,
    savePrefix: "",
    binLinks: true,
    omit: ["dev" as const],
  }
  return new Arborist(options).reify({ ...options, add: input.add ?? [], save: true, saveType: "prod" })
}
