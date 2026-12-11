import type { EntryV2, PackagePathBinding, PluginPackageV2, Text } from "./plugin-package"

/** Visit only Text slots, never arbitrary JSON options or language-server settings. */
export function privilegedEntryBindings(entry: EntryV2): { binding: PackagePathBinding; path: string }[] {
  return entryTexts(entry).flatMap(([path, value]) => textPathBindings(value, path))
}

/**
 * Every `{ executable }` fragment of an entry, nested environment defaults included. `placed` is true only for the one
 * legal position: a whole stdio MCP command item that is exactly `[{ executable: name }]`.
 */
export function executableTextParts(entry: EntryV2): { name: string; path: string; placed: boolean }[] {
  return entryTexts(entry).flatMap(([path, value, commandItem]) => textExecutables(value, path, commandItem))
}

function entryTexts(entry: EntryV2): [string, Text | undefined, boolean][] {
  const texts: [string, Text | undefined, boolean][] = []
  if ("instruction" in entry) texts.push(["/instruction", entry.instruction, false])
  if (entry.kind === "skill") entry.dependencies.forEach((item, index) => texts.push(["/dependencies/" + index + "/url", item.url, false]))
  if (entry.kind === "monitor") texts.push(["/command", entry.command, false])
  if (entry.kind === "hook") {
    if (entry.hook.type === "prompt") texts.push(["/hook/prompt", entry.hook.prompt, false])
    if (entry.hook.type === "command") {
      texts.push(["/hook/command", entry.hook.command, false])
      entry.hook.args?.forEach((item, index) => texts.push(["/hook/args/" + index, item, false]))
    }
  }
  if (entry.kind === "mcp") {
    if (entry.transport === "stdio") {
      entry.command.forEach((item, index) => texts.push(["/command/" + index, item, true]))
      texts.push(["/cwd", entry.cwd, false])
      Object.entries(entry.environment).forEach(([key, value]) => texts.push(["/environment/" + pointer(key), value, false]))
    }
    if (entry.transport !== "stdio") {
      texts.push(["/url", entry.url, false])
      Object.entries(entry.headers).forEach(([key, value]) => texts.push(["/headers/" + pointer(key), value, false]))
      if (entry.oauth) texts.push(["/oauth/oauth/clientSecret", entry.oauth.oauth?.clientSecret, false])
    }
  }
  if (entry.kind === "lsp") {
    texts.push(["/server/command", entry.server.command, false], ["/server/workspaceFolder", entry.server.workspaceFolder, false])
    entry.server.args.forEach((item, index) => texts.push(["/server/args/" + index, item, false]))
    Object.entries(entry.server.env).forEach(([key, value]) => texts.push(["/server/env/" + pointer(key), value, false]))
    for (const field of ["initializationOptions", "settings"] as const)
      Object.entries(entry.server[field]?.bindings ?? {}).forEach(([key, value]) => texts.push(["/server/" + field + "/bindings/" + pointer(key), value, false]))
  }
  return texts
}

function textPathBindings(value: Text | undefined, path: string): { binding: PackagePathBinding; path: string }[] {
  return value?.flatMap((part, index) => {
    if (typeof part === "string") return []
    if ("binding" in part && ["bundledNode", "bundledOfficePython", "appResources", "firstPartyCacheRoot"].includes(part.binding))
      return [{ binding: part.binding, path: path + "/" + index + "/binding" }]
    if ("environment" in part) return textPathBindings(part.environment.default, path + "/" + index + "/environment/default")
    return []
  }) ?? []
}

function textExecutables(value: Text | undefined, path: string, commandItem: boolean): { name: string; path: string; placed: boolean }[] {
  return value?.flatMap((part, index) => {
    if (typeof part === "string") return []
    if ("executable" in part) return [{ name: part.executable, path: path + "/" + index + "/executable", placed: commandItem && value.length === 1 }]
    if ("environment" in part) return textExecutables(part.environment.default, path + "/" + index + "/environment/default", false)
    return []
  }) ?? []
}

function pointer(key: string): string { return key.replaceAll("~", "~0").replaceAll("/", "~1") }


/** Sensitive option identity comes from its source pointer, never its editable display label. */
export function optionSecretNeed(pkg: Pick<PluginPackageV2, "secrets" | "options">, key: string) {
  const option = pkg.options?.[key]
  const id = typeof option?.default === "object" ? option.default.secret : undefined
  const source = "/userConfig/" + pointer(key)
  return pkg.secrets.find(need => need.id === id || need.componentId === "$package" && need.targets.some(target => target.pointer === source || target.pointer === source + "/default"))
}

/** A package option keeps its original storage identity even when only one connector consumes it. */
export function entrySecretNeeds(pkg: Pick<PluginPackageV2, "secrets" | "options">, entry: EntryV2) {
  const referenced = new Set<string>()
  const visit = (text: Text | undefined): void => {
    for (const part of text ?? []) {
      if (typeof part === "string") continue
      if ("secret" in part) referenced.add(part.secret)
      if ("environment" in part) visit(part.environment.default)
      if ("option" in part) {
        const need = optionSecretNeed(pkg, part.option)
        if (need) referenced.add(need.id)
      }
    }
  }
  for (const [, value] of entryTexts(entry)) visit(value)
  return pkg.secrets.filter(need => need.componentId === entry.id || referenced.has(need.id))
}
