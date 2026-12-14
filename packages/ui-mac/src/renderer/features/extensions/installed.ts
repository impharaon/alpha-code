// 已安装扩展的唯一投影(#1911 3A,#1908 F06,#1973):定制中心左栏「已安装」、⌘K 的「扩展」结果与定制中心里的组件归属
// 读同一份。包以包为一条(显示名,永不取包键),包内组件不单列;只看全局与当前项目的包,归属与条目键都带作用域 ——
// 同名的全局包与项目包、全局安装与项目安装各自成一条,互不顶替。
import type { InstallLedgerView, InstallReceiptType, InstalledPackageV1, InstalledPackagesResultV1 } from "../../../preload/types"
import type { CatalogPackageViewV1 } from "../../../shared/catalog-package-view"
import type { HubSection, PackageManagementTarget, PackageScopeRef } from "../../extensions/ext-hub-state"

type Scope = "global" | "project"

export type InstalledEntry =
  | { kind: "package"; key: `package:${Scope}:${string}`; packageId: string; name: string; sections: readonly HubSection[]; scope: Scope; packageScope: PackageScopeRef; scopeKey: string }
  | { kind: "item"; key: string; name: string; type: InstallReceiptType; sections: readonly [HubSection]; scope: Scope }

const HUB_ORDER: readonly HubSection[] = ["connectors", "skills", "agents"]

/** 账本类型 → 定制中心的页签:连接器收 MCP / 套件 / 插件 / 云;技能收技能与命令;助手收助手。 */
export function sectionOfType(type: InstallReceiptType): HubSection {
  if (type === "skill" || type === "command") return "skills"
  if (type === "agent") return "agents"
  return "connectors"
}

/** 一条安装物的归属键:作用域 + 类型 + 名字(包内组件与账本记录按它对上)。 */
export function packageOwnerKey(scope: Scope, kind: string, name: string): string {
  return `${scope}:${kind}:${name}`
}

const scopeOf = (pack: Pick<InstalledPackageV1, "effect">): Scope => (pack.effect ? "project" : "global")

/** 包装在哪里(打开它的管理页时带上,同一个包装在全局与项目里时才分得清)。 */
export function packageScopeOf(pack: Pick<InstalledPackageV1, "effect">): PackageScopeRef {
  return pack.effect ? { kind: "project", projectPath: pack.effect.projectPath } : { kind: "global" }
}

/** 管理目标对应的那个已装包:给了作用域就按 id 与作用域一起找,没给只按 id(第一份)。 */
export function findManagedPackage<T extends Pick<InstalledPackageV1, "packageId" | "effect">>(packages: readonly T[], target: PackageManagementTarget): T | undefined {
  const scope = target.scope
  return packages.find((pack) => {
    if (pack.packageId !== target.packageId) return false
    if (!scope) return true
    return scope.kind === "global" ? !pack.effect : pack.effect?.projectPath === scope.projectPath
  })
}

/** 当前看得见的包:全局包,加上落在当前项目的项目包。 */
const visible = (pack: InstalledPackageV1, projectDir?: string) => !pack.effect || pack.effect.projectPath === projectDir

/** 可见包的组件 → 认领它的包。键见 `packageOwnerKey`,作用域取包自己的作用域。 */
export function packageOwners(packages: readonly InstalledPackageV1[], projectDir?: string): Map<string, { packageId: string }> {
  const owners = new Map<string, { packageId: string }>()
  for (const pack of packages) {
    if (!visible(pack, projectDir)) continue
    for (const component of pack.components) owners.set(packageOwnerKey(scopeOf(pack), component.kind, component.name), { packageId: pack.packageId })
  }
  return owners
}

/**
 * 一个包出现在哪几页(#1992):组件落到的每一页,按页签顺序、不重复 —— 纯技能包只在技能页,纯助手包只在助手页。
 * 一个组件种类都说不出来的包(例如要先更新 Code Puppy 的那一行)放在连接器页,不让它无处可去。
 */
function sectionsOfKinds(kinds: readonly string[]): HubSection[] {
  if (kinds.length === 0) return ["connectors"]
  const found = new Set(kinds.map((kind) => sectionOfType(kind as InstallReceiptType)))
  return HUB_ORDER.filter((section) => found.has(section))
}

/** 已装的包:按账本里的组件种类;包根(`kind: "bundle"`,账本给非原生包合成的那个节点)不算组件。 */
export function packageSections(pack: Pick<InstalledPackageV1, "components">): HubSection[] {
  return sectionsOfKinds(pack.components.filter((component) => component.kind !== "bundle").map((component) => component.kind))
}

/** 目录里的包:按会装上的组件(`included`)的种类;没写种类的组件按连接器算。 */
export function catalogPackageSections(view: Pick<CatalogPackageViewV1, "components">): HubSection[] {
  return sectionsOfKinds(view.components.filter((component) => component.included).map((component) => component.kind ?? ""))
}

/** 包的名字:显示名 → 目录里的名字 → 根组件名;只有空白的不算。 */
export function packageLabel(pack: Pick<InstalledPackageV1, "displayName" | "rootComponentName">, catalogName?: string): string {
  return (pack.displayName ?? "").trim() || (catalogName ?? "").trim() || pack.rootComponentName
}

/**
 * 包图 + 安装账本 → 已安装列表,按名字排序。包图读不出来时返回 undefined(调用方说「读不到」),不退回账本里的包键记录;
 * 套件记录(包键)与被可见包认领的组件不单列;同名同类的项目安装盖过全局安装。
 */
export function installedEntries(packages: InstalledPackagesResultV1, ledger: InstallLedgerView, projectDir?: string): InstalledEntry[] | undefined {
  if (!packages.ok) return undefined
  const entries: InstalledEntry[] = []
  for (const pack of packages.packages) {
    if (!visible(pack, projectDir)) continue
    const scope = scopeOf(pack)
    entries.push({ kind: "package", key: `package:${scope}:${pack.packageId}`, packageId: pack.packageId, name: packageLabel(pack), sections: packageSections(pack), scope, packageScope: packageScopeOf(pack), scopeKey: pack.effect?.projectPathHash ?? "" })
  }
  const owners = packageOwners(packages.packages, projectDir)
  const items = new Map<string, InstalledEntry>()
  for (const receipt of [...ledger.global, ...ledger.project]) {
    if (receipt.type === "bundle" || owners.has(packageOwnerKey(receipt.scope, receipt.type, receipt.name))) continue
    const key = `${receipt.type}:${receipt.name}`
    items.set(key, { kind: "item", key, name: receipt.name, type: receipt.type, sections: [sectionOfType(receipt.type)], scope: receipt.scope })
  }
  return [...entries, ...items.values()].sort((a, b) => a.name.localeCompare(b.name))
}

// ── 0.3.7 r2 四频道(已批样张 `2026-12-10-037-ux-frames/frames.html#hub-skills-list` / `#hub-agents-list`):
// 连接器 / 技能 / 助手三个频道只列单个条目 —— 包里的连接器、技能、命令、助手各自一张卡,卡上写它从哪来;整包只在「扩展包」频道。

/** 卡片的来源:来自某个扩展包 / 本机全局 / 当前项目 / 系统内置(样张 r2 第 9 条)。永不写安装路径。 */
export type EntityProvenance =
  | { kind: "package"; packageId: string; label: string; packageScope: PackageScopeRef; scopeKey: string }
  | { kind: "global" }
  | { kind: "project" }
  | { kind: "builtin" }

export function provenanceLabel(provenance: EntityProvenance): string {
  if (provenance.kind === "package") return `来自 ${provenance.label}`
  return provenance.kind === "global" ? "本机全局" : provenance.kind === "project" ? "当前项目" : "系统内置"
}

/** 一张包内条目卡:名字与一句用途取 main 状态投影里这个组件的展示字段(包账本里条目自己写的),读不到时用组件名。 */
export type PackageEntityCard = {
  key: string
  kind: "mcp" | "skill" | "command" | "agent"
  componentId: string
  name: string
  displayName: string
  shortDescription?: string
  enabled: boolean
  provenance: Extract<EntityProvenance, { kind: "package" }>
}

type ComponentFacts = { componentId: string; displayName?: string; shortDescription?: string }
type ProjectionFacts = { packageId: string; scopeKey: string; components: readonly ComponentFacts[] }

const PAGE_KINDS: Record<Exclude<HubSection, "packages">, readonly PackageEntityCard["kind"][]> = {
  connectors: ["mcp"],
  skills: ["skill", "command"],
  agents: ["agent"],
}

/** 包里有不止一个条目,或条目跨了种类 —— 连接器频道里这种包按条目展开,只含一个连接器的包仍是一张卡(它就是那个连接器)。 */
export function isMultiComponentPackage(pack: Pick<InstalledPackageV1, "components">): boolean {
  return pack.components.filter((component) => component.kind !== "bundle").length > 1
}

/**
 * 当前看得见的包 → 这一页的条目卡(包内顺序;包按显示名排)。
 * `label` 是包在界面上的名字(目录里的中文名优先),与扩展包详情页头上的同一个。
 */
export function packageEntityCards(
  packages: readonly InstalledPackageV1[],
  page: Exclude<HubSection, "packages">,
  projections: readonly ProjectionFacts[] | undefined,
  label: (pack: InstalledPackageV1) => string,
  projectDir?: string,
): PackageEntityCard[] {
  const kinds = PAGE_KINDS[page]
  const cards: PackageEntityCard[] = []
  const shown = packages.filter((pack) => visible(pack, projectDir)).sort((a, b) => label(a).localeCompare(label(b)))
  for (const pack of shown) {
    const scopeKey = pack.effect?.projectPathHash ?? ""
    const facts = projections?.find((item) => item.packageId === pack.packageId && item.scopeKey === scopeKey)
    const provenance = { kind: "package" as const, packageId: pack.packageId, label: label(pack), packageScope: packageScopeOf(pack), scopeKey }
    for (const component of pack.components) {
      if (!(kinds as readonly string[]).includes(component.kind)) continue
      const fact = facts?.components.find((item) => item.componentId === component.componentId)
      const displayName = (fact?.displayName ?? "").trim() || component.name
      const shortDescription = (fact?.shortDescription ?? "").trim() || undefined
      cards.push({
        key: `${pack.packageId}:${scopeKey}:${component.componentId}`,
        kind: component.kind as PackageEntityCard["kind"],
        componentId: component.componentId,
        name: component.name,
        displayName,
        ...(shortDescription ? { shortDescription } : {}),
        enabled: pack.desiredState !== "disabled" && component.desiredState !== "disabled",
        provenance,
      })
    }
  }
  return cards
}

/** 权限档位与自动化用的内部助手:引擎里有,但不是用户挑的助手,助手频道不列。 */
export function isInternalAgent(name: string): boolean {
  return name === "codepuppy-ask" || name === "codepuppy-readonly" || name === "codepuppy-unsandboxed" || name.startsWith("codepuppy-automation")
}

/**
 * 某一页可推荐的目录包:连接器 / 技能 / 助手频道只列单个条目 —— 只含一个组件、且落在这一页的包;
 * 含不止一个组件的包(哪怕全是技能)是整个扩展包,只在「扩展包」频道出现。
 */
export function recommendedOnPage(view: Pick<CatalogPackageViewV1, "components">, page: HubSection): boolean {
  if (page === "packages") return true
  const sections = catalogPackageSections(view)
  return view.components.filter((component) => component.included).length === 1 && sections.length === 1 && sections[0] === page
}
