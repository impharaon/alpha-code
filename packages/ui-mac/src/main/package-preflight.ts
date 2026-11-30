import type { Entry, Text } from "../shared/host-extension-package-contract/plugin-package"
import { connectorPackageRunner } from "@opencode/util/codepuppy-command-head"
import { checkConnectorRuntimeDependencies } from "./connector-runtime-dependencies"

/** A command part written as plain text; a part that is a binding or setting only resolves after install, so it is not judged. */
function literal(text: Text | undefined): string | undefined {
  return text && text.every((part): part is string => typeof part === "string") ? text.join("") : undefined
}

/**
 * The programs a package's connectors and language servers start that this computer does not have, found before the
 * install so the user hears about it then rather than from a connector that never starts. Programs the app's own runners
 * supply (npx, uvx) are never listed; nothing is executed to find out.
 */
export async function missingPackagePrograms(entries: readonly Entry[], environment: Record<string, string>): Promise<string[]> {
  const missing = new Set<string>()
  for (const entry of entries) {
    const command = entry.kind === "mcp" && entry.transport === "stdio" ? entry.command.map(literal) : entry.kind === "lsp" ? [literal(entry.server.command)] : []
    const program = command[0]
    if (!program) continue
    const runner = command.every((part): part is string => part !== undefined) ? connectorPackageRunner(command) : undefined
    const facts = await checkConnectorRuntimeDependencies({ runtimeDep: [program], runner, environment })
    for (const name of facts.missing) missing.add(name)
  }
  return [...missing]
}
