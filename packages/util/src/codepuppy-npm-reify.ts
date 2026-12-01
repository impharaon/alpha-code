// north-star:codepuppy-owned — main prepares managed runtime trees without running package scripts.
import { Effect } from "effect"
import { NpmConfig } from "./npm-config.js"
import { isAbsolute } from "node:path"
import { realpathSync } from "node:fs"

/** Policy checks keep the raw resource as well as npm's canonical package/alias or hosted Git name. */
export async function runtimePluginPolicyNames(target: string): Promise<string[]> {
  if (isAbsolute(target)) return [target]
  const { default: npa } = await import("npm-package-arg")
  try {
    const parsed = npa(target)
    const alias =
      parsed.type === "alias" ? (parsed as typeof parsed & { subSpec?: { name?: string } }).subSpec?.name : undefined
    const git = parsed.type === "git" ? parsed.hosted?.project : undefined
    return [...new Set([target, parsed.name, alias, git].filter((name): name is string => !!name))]
  } catch {
    return [target]
  }
}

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
    path: realpathSync(input.dir),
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
