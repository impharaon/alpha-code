import type { EntryV2, PackagePathBinding, Text } from "./plugin-package"

/** Visit only Text slots, never arbitrary JSON options or language-server settings. */
export function privilegedEntryBindings(entry: EntryV2): { binding: PackagePathBinding; path: string }[] {
  const texts: [string, Text | undefined][] = []
  if ("instruction" in entry) texts.push(["/instruction", entry.instruction])
  if (entry.kind === "skill") entry.dependencies.forEach((item, index) => texts.push(["/dependencies/" + index + "/url", item.url]))
  if (entry.kind === "monitor") texts.push(["/command", entry.command])
  if (entry.kind === "hook") {
    if (entry.hook.type === "prompt") texts.push(["/hook/prompt", entry.hook.prompt])
    if (entry.hook.type === "command") {
      texts.push(["/hook/command", entry.hook.command])
      entry.hook.args?.forEach((item, index) => texts.push(["/hook/args/" + index, item]))
    }
  }
  if (entry.kind === "mcp") {
    if (entry.transport === "stdio") {
      entry.command.forEach((item, index) => texts.push(["/command/" + index, item]))
      texts.push(["/cwd", entry.cwd])
      Object.entries(entry.environment).forEach(([key, value]) => texts.push(["/environment/" + pointer(key), value]))
    }
    if (entry.transport !== "stdio") {
      texts.push(["/url", entry.url])
      Object.entries(entry.headers).forEach(([key, value]) => texts.push(["/headers/" + pointer(key), value]))
      if (entry.oauth) texts.push(["/oauth/oauth/clientSecret", entry.oauth.oauth?.clientSecret])
    }
  }
  if (entry.kind === "lsp") {
    texts.push(["/server/command", entry.server.command], ["/server/workspaceFolder", entry.server.workspaceFolder])
    entry.server.args.forEach((item, index) => texts.push(["/server/args/" + index, item]))
    Object.entries(entry.server.env).forEach(([key, value]) => texts.push(["/server/env/" + pointer(key), value]))
    for (const field of ["initializationOptions", "settings"] as const)
      Object.entries(entry.server[field]?.bindings ?? {}).forEach(([key, value]) => texts.push(["/server/" + field + "/bindings/" + pointer(key), value]))
  }
  return texts.flatMap(([path, value]) => textPathBindings(value, path))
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

function pointer(key: string): string { return key.replaceAll("~", "~0").replaceAll("/", "~1") }
