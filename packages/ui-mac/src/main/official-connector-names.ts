import type { EntryV2 } from "@codepuppy/kernel"

export const OFFICIAL_CONNECTOR_NAMES = ["github-official", "dbhub-readonly"] as const
export type OfficialConnectorName = (typeof OFFICIAL_CONNECTOR_NAMES)[number]
export const isOfficialConnector = (name: string): name is OfficialConnectorName =>
  OFFICIAL_CONNECTOR_NAMES.some((entry) => entry === name)

export function officialConnectorName(entry: EntryV2): OfficialConnectorName | undefined {
  if (entry.kind !== "mcp") return
  // Both DBHub recipe revisions name one connector: its stored credential and recovery stay one generation family (#1889).
  return entry.officialRecipe === "github-remote-v1" ? "github-official" : entry.officialRecipe === "dbhub-readonly-v1" || entry.officialRecipe === "dbhub-readonly-v2" ? "dbhub-readonly" : undefined
}
