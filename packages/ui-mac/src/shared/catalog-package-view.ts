import type { CloudBehaviorV1, CloudPipelineBehavior, PackagePresentation, PluginPackageV2 } from "@codepuppy/kernel"
export const PACKAGE_COMPONENT_SKIP_REASONS_V1 = ["component-capability-unsupported", "component-media-type-mismatch", "component-profile-unsupported"] as const
export type PackageComponentSkipReasonV1 = (typeof PACKAGE_COMPONENT_SKIP_REASONS_V1)[number]

export const CATALOG_PACKAGE_REASON_CODES = [
  "package-compatible",
  "package-prerequisite-required",
  "package-host-update-required",
  "package-invalid",
  "package-payload-unavailable",
  "package-payload-integrity",
  "package-payload-invalid",
  "package-prerequisite-invalid",
  "package-platform-unsupported",
] as const

export type CatalogPackageReasonCodeV1 = (typeof CATALOG_PACKAGE_REASON_CODES)[number]
export type CatalogPackageVerdictV1 = "compatible" | "update-required" | "blocked"
export type CatalogPackageActionKindV1 = "install" | "update-codepuppy" | "resolve-prerequisite" | "none"

export type CatalogPackageActionV1 = {
  kind: CatalogPackageActionKindV1
  enabled: boolean
  reasonCode: CatalogPackageReasonCodeV1
}

/**
 * One row per signed component, root included. `included` is the only authority on whether a
 * component takes part in the install; `skipReasonCode` is the decoder's own token, carried
 * verbatim so the detail page, the plan preview, and the receipt cannot each invent their own
 * wording for the same fact. It is `null` — never absent — so the wire key set does not vary
 * between rows.
 */
export type CatalogPackageComponentV1 = {
  componentId: string
  /** The manifest entry's kind; the Customization Center files the package under the page of each kind (#1992). */
  kind?: PluginPackageV2["entries"][number]["kind"]
  role: "root" | "leaf"
  required: boolean
  included: boolean
  skipReasonCode: PackageComponentSkipReasonV1 | null
}

export type CatalogPackageViewV1 = {
  catalogId: string
  verdict: CatalogPackageVerdictV1
  action: CatalogPackageActionV1
  components: CatalogPackageComponentV1[]
  prerequisites: {
    status: "ready" | "required-action"
    items: Array<{
      prerequisiteId: string
      label: string
      required: boolean
    }>
  }
  ownership?: PluginPackageV2["ownership"]
  /** The manifest's presentation as declared, `locales` included (#1889); the renderer picks the interface language's copy. */
  presentation: PackagePresentation & {
    displayName: string
    description: string
    version: string
  }
  cloud?: CloudBehaviorV1 | CloudPipelineBehavior
  cloudEntries?: Array<{ id: string; behavior: CloudBehaviorV1 | CloudPipelineBehavior }>
}

/**
 * DESIGN-v033-plugins-preview-office §4.5 / R8:一个已安装包的能力,从 ADR-052 包账本(`manifest_json` 与组件行)
 * 得到,main 产出、只读。已安装事实的唯一权威是账本,不是目录 —— 目录里没有这个包时它照样完整。
 */
export type InstalledPackageCapabilitiesV1 = {
  packageId: string
  scope: "global" | { project: string }
  presentation: { displayName: string; description?: string; version: string; license?: string }
  /** `name` = 账本里的 hostName(引擎看到的名字)。 */
  components: Array<{ componentId: string; kind: "skill" | "agent" | "command" | "mcp" | "cloud"; name: string; displayName?: string; shortDescription?: string }>
  cloudEntries: Array<{ id: string; behavior: CloudBehaviorV1 | CloudPipelineBehavior }>
  /** 账本的密钥需求全是必需项(`SecretNeed` 没有可选之分)。 */
  secretNeeds: Array<{ needId: string; label: string; componentId: string; optional?: boolean }>
}
