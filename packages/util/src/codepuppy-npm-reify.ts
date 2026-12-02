// north-star:codepuppy-owned — main prepares managed runtime trees without running package scripts.
import { Effect } from "effect"
import { NpmConfig } from "./npm-config.js"
import { isAbsolute, relative, sep } from "node:path"
import { existsSync, readFileSync, realpathSync } from "node:fs"

export class RuntimeDependencyEscape extends Error {
  readonly code = "path-escape"
  constructor(readonly spec: string) {
    super("dependency specifier escapes the staging root: " + spec)
  }
}

const DEPENDENCY_FIELDS = ["dependencies", "optionalDependencies", "peerDependencies", "devDependencies"] as const

/** Runs before reify: `link:` always, and `file:`/path specs resolving outside the staging root, never reach the installer. */
async function assertContainedDependencies(root: string) {
  const file = root + sep + "package.json"
  if (!existsSync(file)) return
  const manifest = JSON.parse(readFileSync(file, "utf8")) as Record<string, unknown>
  const { default: npa } = await import("npm-package-arg")
  const inside = (target: string) => {
    const rel = relative(root, existsSync(target) ? realpathSync(target) : target)
    return rel === "" || (!isAbsolute(rel) && rel !== ".." && !rel.startsWith(".." + sep))
  }
  for (const field of DEPENDENCY_FIELDS) {
    const deps = manifest[field]
    if (!deps || typeof deps !== "object") continue
    for (const [name, spec] of Object.entries(deps as Record<string, unknown>)) {
      if (typeof spec !== "string") continue
      if (spec.startsWith("link:")) throw new RuntimeDependencyEscape(name + "@" + spec)
      let parsed: ReturnType<typeof npa>
      try {
        parsed = npa.resolve(name, spec, root)
      } catch {
        continue
      }
      if ((parsed.type === "file" || parsed.type === "directory") && parsed.fetchSpec && !inside(parsed.fetchSpec))
        throw new RuntimeDependencyEscape(name + "@" + spec)
    }
  }
}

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
  const path = realpathSync(input.dir)
  await assertContainedDependencies(path)
  const options = {
    ...(await Effect.runPromise(NpmConfig.load(input.config ?? input.dir))),
    ...(input.registry ? { registry: input.registry } : {}),
    path,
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
