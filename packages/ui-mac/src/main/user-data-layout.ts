// userData 下全部持久化名的唯一来源(#1569 AC1;方案 §8-1)。
// 读写这些文件的模块都从这里取名;旧名见 legacy-data-names.ts(ADR-053 数据根迁移认旧名用)。
// 零依赖:迁移模块的 import 闭包不得因为取一个文件名而拖进解密或钥匙串代码。
export const USER_DATA_LAYOUT = {
  pinnedFiles: "pinned-files",
  connectorLaunchers: "connector-launchers",
  connectorRuntime: "connector-runtime",
  firstPartyCache: "first-party-cache",
  documentRuntime: "document-runtime",
  auth: "codepuppy-auth.json",
  pkce: "codepuppy-pkce.json",
  byokKeys: "codepuppy-byok-keys.json",
  secrets: "codepuppy-secrets",
  mcpSecrets: "codepuppy-mcp-secrets",
  behavior: "codepuppy-behavior.md",
  identity: "codepuppy-identity.md",
  engineState: "state/engine",
  migrations: "state/migrations",
  engineConfig: "codepuppy-engine-config",
  endpoints: "codepuppy-endpoints.json",
  discoveredEndpoints: "codepuppy-discovered-endpoints.json",
  liveModels: "codepuppy-live-models.json",
  byokCatalog: "codepuppy-byok-catalog.json",
  appliedCatalog: "codepuppy-applied-catalog.json",
  shellEnv: "codepuppy-shell-env.json",
  dbBackups: "codepuppy-db-backups",
  surfaces: "codepuppy-surfaces.json",
  connections: "codepuppy-connections",
  envFile: "codepuppy.env",
} as const

export type UserDataItem = keyof typeof USER_DATA_LAYOUT

// Pure path authority: no filesystem, Electron or credential imports.
const LAYER_LAYOUT = {
  settings: "settings.json", config: "config.jsonc", credentials: "credentials",
  auth: "credentials/auth.json", pkce: "credentials/pkce.json", byokKeys: "credentials/byok-keys.json",
  envFile: "credentials/codepuppy.env", secrets: "credentials/secrets", mcpSecrets: "credentials/mcp",
  packageSecrets: "credentials/packages", connectorSecrets: "credentials/connectors",
  state: "state", packagesDb: "state/packages.db", packages: "state/packages", runtime: "state/runtime", staging: "state/staging", runtimeSnapshot: "state/engine/runtime-snapshot.json",
  engine: "state/engine", engineSkills: "state/engine/skills", endpointRoute: "state/engine/endpoint-route", instructions: "state/engine/instructions", behavior: "state/engine/codepuppy-behavior.md", identity: "state/engine/codepuppy-identity.md", connectors: "state/connectors", automations: "state/automations", fence: "state/fence",
  workspaces: "state/fence/workspaces.json", writeLocations: "state/fence/write-locations.json",
  customProviders: "state/custom-providers.json", egress: "state/egress", egressSites: "state/egress/sites.json",
  egressPasses: "state/egress/passes.jsonl", policyCapabilityRules: "state/policy/capability-rules.json", ecosystemImport: "state/ecosystem-import.json", ui: "state/ui",
  app: "state/app.json", backups: "state/backups", migrations: "state/migrations",
  cache: "cache", officePreview: "cache/office-preview", catalog: "cache/catalog", remoteCatalog: "cache/catalog/remote-catalog.json", catalogChannels: "cache/catalog/catalog-channel-state.json", models: "cache/models",
  liveModels: "cache/models/codepuppy-live-models.json", byokCatalog: "cache/models/codepuppy-byok-catalog.json", appliedCatalog: "cache/models/codepuppy-applied-catalog.json",
  engineConfig: "state/engine/user-last-good.jsonc", engineModels: "state/engine/models.json", engineGlobal: "state/engine/engine-global", governanceMaterialized: "state/engine/governance-materialized.json", layoutCleanup: "state/layout-cleanup-v1.json",
  discoveredEndpoints: "cache/endpoints-discovered.json", shellEnv: "cache/shell-env.json",
  runtimes: "runtimes", pinnedFiles: "runtimes/pinned-files", connectorLaunchers: "runtimes/connector-launchers",
  connectorRuntime: "runtimes/connector-runtime", documentRuntime: "runtimes/document-runtime",
  libreoffice: "runtimes/document-runtime/libreoffice", documentJobs: "runtimes/document-runtime/jobs",
  crashpad: "Crashpad", logs: "logs", partitions: "Partitions", engineScratchCwd: "engine-scratch-cwd",
  packageManagers: "package-managers", opencode: "opencode", chatArchiveCursor: "chat-archive-cursor.json",
} as const

export type LayoutPaths = { [K in keyof typeof LAYER_LAYOUT]: string }
export function layoutPaths(userDataPath: string): LayoutPaths {
  return Object.fromEntries(Object.entries(LAYER_LAYOUT).map(([key, name]) => [key, `${userDataPath.replace(/[\\/]$/, "")}/${name}`])) as LayoutPaths
}
