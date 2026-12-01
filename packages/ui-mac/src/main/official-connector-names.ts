import type { EntryV2 } from "@codepuppy/kernel"

export const OFFICIAL_CONNECTOR_NAMES = ["github-official", "dbhub-readonly"] as const
export type OfficialConnectorName = (typeof OFFICIAL_CONNECTOR_NAMES)[number]
export const isOfficialConnector = (name: string): name is OfficialConnectorName =>
  OFFICIAL_CONNECTOR_NAMES.some((entry) => entry === name)

export function officialConnectorName(entry: EntryV2): OfficialConnectorName | undefined {
  if (entry.kind !== "mcp") return
  return entry.officialRecipe === "github-remote-v1" ? "github-official" : entry.officialRecipe === "dbhub-readonly-v1" ? "dbhub-readonly" : undefined
}
