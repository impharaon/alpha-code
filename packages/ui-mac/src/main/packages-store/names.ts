import { sha256Hex } from "@codepuppy/kernel"

export function packageKey(scope: string, scopeKey: string, packageId: string) {
  return sha256Hex(new TextEncoder().encode(scope + "\n" + scopeKey + "\n" + packageId)).slice(0, 32)
}

/** Same managed component names as the installer, shared by projection and credential placement. */
export function pluginHostName(
  entry: { kind: string; sourceName: string; sourcePath: string },
  packageId: string,
  occupied: Set<string>,
  available: (name: string) => boolean,
): string {
  const identity = sha256Hex(new TextEncoder().encode(JSON.stringify([packageId, entry.kind, entry.sourceName])))
  const prefix = entry.sourceName.toLowerCase().replace(/[^a-z0-9_-]+/g, "-").replace(/^[^a-z0-9]+|-+$/g, "") || entry.kind
  const budget = entry.kind === "mcp" ? 24 : 43
  for (let length = 10; length < budget; length++) {
    const name = prefix.slice(0, budget - length - 1).replace(/-+$/, "") + "-" + identity.slice(0, length)
    if (occupied.has("identity:" + name + ":" + identity)) return name
    if (occupied.has(entry.kind + ":" + name) || !available(name)) continue
    occupied.add(entry.kind + ":" + name)
    occupied.add("identity:" + name + ":" + identity)
    return name
  }
  throw Error("Plugin component identity collision")
}
