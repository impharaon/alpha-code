// 已安装扩展的唯一投影:左栏「已安装」与 ⌘K「扩展」读同一份。名字永不取包键;包内组件不单列;
// 只列全局与当前项目的包;归属与条目键都带作用域。
import { describe, expect, test } from "bun:test"
import type { InstallLedgerView, InstallReceipt, InstalledPackageV1, InstalledPackagesResultV1 } from "../../../preload/types"
import type { CatalogPackageViewV1 } from "../../../shared/catalog-package-view"
import { catalogPackageSections, findManagedPackage, installedEntries, isInternalAgent, isMultiComponentPackage, packageEntityCards, packageLabel, packageOwnerKey, packageOwners, packageSections, provenanceLabel, recommendedOnPage, sectionOfType } from "./installed"

const HASH = "0123456789abcdef0123456789abcdef"
const pack = (packageId: string, components: Array<[string, string]>, extra: Partial<InstalledPackageV1> = {}): InstalledPackageV1 => ({
  packageId,
  desiredState: "enabled",
  installedGraphDigest: "sha256:" + "a".repeat(64),
  displayName: null,
  rootComponentName: components[0]?.[1] ?? packageId,
  version: null,
  origin: "catalog",
  components: components.map(([kind, name]) => ({ componentId: `${kind}:${name}`, kind, name, required: true, desiredState: "enabled" })),
  ...extra,
})
const receipt = (type: InstallReceipt["type"], name: string, scope: InstallReceipt["scope"] = "global"): InstallReceipt => ({
  id: `${type}:${name}`,
  name,
  type,
  scope,
  installedAt: "2026-12-06T00:00:00.000Z",
  origin: "catalog",
})
const ledger = (global: InstallReceipt[], project: InstallReceipt[] = []): InstallLedgerView => ({ global, project, warnings: [] })
const ok = (packages: InstalledPackageV1[]): InstalledPackagesResultV1 => ({ ok: true, packages })

const devtools = pack("package:chrome-devtools", [["mcp", "chrome-devtools"]], { displayName: "Chrome DevTools" })
const office = pack("package:office", [["mcp", "codepuppy-excel"], ["skill", "xlsx"]], { displayName: "Office Docs" })
const elsewhere = pack("package:elsewhere", [["mcp", "elsewhere-mcp"]], {
  displayName: "Elsewhere Pack",
  effect: { kind: "project", projectPath: "/work/other", projectPathHash: "h-other" },
})
const here = pack("package:here", [["skill", "here-skill"]], {
  displayName: "Here Pack",
  effect: { kind: "project", projectPath: "/work/app", projectPathHash: "h-app" },
})
const LEDGER = ledger(
  [
    receipt("bundle", HASH),
    receipt("mcp", "chrome-devtools"),
    receipt("mcp", "codepuppy-excel"),
    receipt("skill", "xlsx"),
    receipt("mcp", "git"),
  ],
  [receipt("skill", "here-skill", "project"), receipt("agent", "reviewer", "project")],
)

describe("installedEntries", () => {
  test("包按显示名成一条,包内组件与包键记录都不单列;独立安装的照常列出", () => {
    const entries = installedEntries(ok([devtools, office]), LEDGER)!
    expect(entries.map((entry) => entry.name)).toEqual(["Chrome DevTools", "git", "here-skill", "Office Docs", "reviewer"])
    expect(entries.map((entry) => entry.name).join(" ")).not.toContain(HASH)
    expect(entries.find((entry) => entry.name === "Office Docs")).toMatchObject({ kind: "package", key: "package:global:package:office", packageId: "package:office", scope: "global", sections: ["connectors", "skills"] })
    expect(entries.find((entry) => entry.name === "git")).toMatchObject({ kind: "item", key: "mcp:git", type: "mcp", scope: "global", sections: ["connectors"] })
  })

  test("只列全局与当前项目的包;别的项目的包不出现,当前项目的包带本项目作用域并认领自己的组件", () => {
    const names = (projectDir?: string) => installedEntries(ok([devtools, elsewhere, here]), LEDGER, projectDir)!.map((entry) => entry.name)
    expect(names("/work/app")).toEqual(["Chrome DevTools", "codepuppy-excel", "git", "Here Pack", "reviewer", "xlsx"])
    expect(names("/work/other")).toContain("Elsewhere Pack")
    expect(names("/work/other")).not.toContain("Here Pack")
    // 没有当前项目:只有全局包;项目包的组件也就没人认领,按账本照常列出。
    expect(names(undefined)).not.toContain("Here Pack")
    expect(names(undefined)).not.toContain("Elsewhere Pack")
    expect(installedEntries(ok([here]), LEDGER, "/work/app")!.find((entry) => entry.kind === "package")).toMatchObject({ key: "package:project:package:here", scope: "project" })
  })

  test("同名的全局包与项目包互不顶替:两条各自成一条,各自带着打开它时要用的作用域", () => {
    const global = pack("package:same", [["skill", "s"]], { displayName: "Same" })
    const project = pack("package:same", [["skill", "s"]], { displayName: "Same", effect: { kind: "project", projectPath: "/work/app", projectPathHash: "h" } })
    const entries = installedEntries(ok([global, project]), ledger([], []), "/work/app")!
    expect(entries.map((entry) => entry.key)).toEqual(["package:global:package:same", "package:project:package:same"])
    expect(entries.map((entry) => (entry.kind === "package" ? entry.packageScope : undefined))).toEqual([{ kind: "global" }, { kind: "project", projectPath: "/work/app" }])
  })

  test("包图读不出时返回 undefined(调用方说读不到),不退回账本里的包键记录", () => {
    expect(installedEntries({ ok: false, reasonCode: "ledger-unreadable", reason: "x" }, LEDGER)).toBeUndefined()
  })
})

describe("归属、分区与名字", () => {
  test("packageOwners 的键带作用域,只认领可见的包", () => {
    const owners = packageOwners([devtools, here, elsewhere], "/work/app")
    expect(owners.get(packageOwnerKey("global", "mcp", "chrome-devtools"))).toEqual({ packageId: "package:chrome-devtools" })
    expect(owners.get(packageOwnerKey("project", "skill", "here-skill"))).toEqual({ packageId: "package:here" })
    expect(owners.has(packageOwnerKey("global", "skill", "here-skill"))).toBe(false)
    expect(owners.has(packageOwnerKey("project", "mcp", "elsewhere-mcp"))).toBe(false)
  })

  // 包出现在它组件落到的每一页,按页签顺序不重复;纯技能包 / 纯助手包不再挤进连接器页。已装的包看账本组件,
  // 目录里的包看会装上的组件;一个组件种类都说不出来的(要先更新 Code Puppy 的那一行)放连接器页,不让它无处可去。
  const SECTION_CASES: Array<[string, Array<[kind: string, included?: boolean]>, string[]]> = [
    ["纯连接器(package:github)", [["mcp"]], ["connectors"]],
    ["纯技能(package:research / package:core-skills)", [["skill"], ["skill"]], ["skills"]],
    ["纯助手(agent:bug-triage)", [["agent"]], ["agents"]],
    ["技能 + 命令(package:design)", [["skill"], ["command"]], ["skills"]],
    ["助手 + 技能(package:dev-kit)", [["agent"], ["skill"]], ["skills", "agents"]],
    ["连接器 + 技能(package:office)", [["mcp"], ["skill"]], ["connectors", "skills"]],
    ["四类都有(package:supabase)", [["mcp"], ["skill"], ["agent"], ["command"]], ["connectors", "skills", "agents"]],
    ["没有组件(需要更新 Code Puppy)", [], ["connectors"]],
  ]
  const catalogView = (components: Array<[kind: string | undefined, included?: boolean]>): Pick<CatalogPackageViewV1, "components"> => ({
    components: components.map(([kind, included = true], index) => ({
      componentId: `${kind ?? "x"}:${index}`, ...(kind ? { kind: kind as never } : {}), role: index === 0 ? "root" : "leaf", required: true, included,
      skipReasonCode: included ? null : "component-profile-unsupported",
    })),
  })
  test.each(SECTION_CASES)("packageSections / catalogPackageSections:%s", (_name, components, sections) => {
    expect(packageSections(pack("p", components.map(([kind], index) => [kind, `c${index}`])))).toEqual(sections as never)
    expect(catalogPackageSections(catalogView(components))).toEqual(sections as never)
  })
  // 账本给非原生包合成一个包根(`kind: "bundle"`,排在组件第一位,见 main/packages-store/queries.ts 与 ext-ipc.ts):它不是组件,不决定页。
  test("packageSections:包根(kind bundle)不算组件 —— 真实已装的纯技能 / 纯助手包不落连接器页;只有包根的包放连接器页", () => {
    const real = (components: Array<[string, string]>) => pack("package:x", [["bundle", "bundle--global--package:x"], ...components])
    expect(real([["skill", "s"]]).components[0]?.kind).toBe("bundle")
    expect(packageSections(real([["skill", "s"], ["skill", "t"]]))).toEqual(["skills"])
    expect(packageSections(real([["agent", "a"]]))).toEqual(["agents"])
    expect(packageSections(real([["agent", "a"], ["skill", "s"]]))).toEqual(["skills", "agents"])
    expect(packageSections(real([["skill", "s"], ["command", "c"]]))).toEqual(["skills"])
    expect(packageSections(real([["mcp", "m"], ["skill", "s"]]))).toEqual(["connectors", "skills"])
    expect(packageSections(real([]))).toEqual(["connectors"])
    expect(installedEntries(ok([real([["skill", "s"]])]), ledger([]))!.find((entry) => entry.kind === "package")?.sections).toEqual(["skills"])
  })
  test("catalogPackageSections 只看会装上的组件;没写种类的组件按连接器算", () => {
    expect(catalogPackageSections(catalogView([["mcp", false], ["skill"]]))).toEqual(["skills"])
    expect(catalogPackageSections(catalogView([[undefined]]))).toEqual(["connectors"])
  })
  test("sectionOfType:连接器收 MCP / 插件 / 套件 / 云,技能收技能与命令,助手收助手", () => {
    expect(packageSections(devtools)).toEqual(["connectors"])
    expect(packageSections(office)).toEqual(["connectors", "skills"])
    expect(["mcp", "plugin", "bundle", "cloud", "skill", "command", "agent"].map((type) => sectionOfType(type as InstallReceipt["type"]))).toEqual(["connectors", "connectors", "connectors", "connectors", "skills", "skills", "agents"])
  })

  test("findManagedPackage:同一个包装在全局与本项目时按作用域取对那一份;没给作用域才只按 id 取第一份", () => {
    const global = pack("package:same", [["skill", "s"]], { displayName: "Same" })
    const project = pack("package:same", [["skill", "s"]], { displayName: "Same", effect: { kind: "project", projectPath: "/work/app", projectPathHash: "h" } })
    const packages = [global, project]
    expect(findManagedPackage(packages, { packageId: "package:same", scope: { kind: "project", projectPath: "/work/app" } })).toBe(project)
    expect(findManagedPackage(packages, { packageId: "package:same", scope: { kind: "global" } })).toBe(global)
    expect(findManagedPackage([project, global], { packageId: "package:same", scope: { kind: "global" } })).toBe(global)
    expect(findManagedPackage(packages, { packageId: "package:same" })).toBe(global)
    expect(findManagedPackage(packages, { packageId: "package:same", scope: { kind: "project", projectPath: "/work/other" } })).toBeUndefined()
    expect(findManagedPackage(packages, { packageId: "package:none" })).toBeUndefined()
  })

  test("packageLabel:显示名 → 目录名 → 根组件名;空白不算", () => {
    expect(packageLabel({ displayName: "Chrome DevTools", rootComponentName: "chrome-devtools" }, "目录名")).toBe("Chrome DevTools")
    expect(packageLabel({ displayName: "  ", rootComponentName: "chrome-devtools" }, "目录名")).toBe("目录名")
    expect(packageLabel({ displayName: null, rootComponentName: "chrome-devtools" })).toBe("chrome-devtools")
  })
})

// 0.3.7 r2 四频道(样张 #hub-skills-list / #hub-agents-list):技能、助手、连接器频道只列单个条目,包里的条目各成一张卡并写明来自哪个包。
describe("packageEntityCards / 四频道条目卡", () => {
  const finance = pack("package:finance", [["bundle", "bundle--global--package:finance"], ["mcp", "finance-market"], ["mcp", "pitchbook"], ["skill", "filing"], ["skill", "peers"], ["agent", "analyst"], ["command", "brief"]], { displayName: "金融投研" })
  const projections = [{ packageId: "package:finance", scopeKey: "", components: [
    { componentId: "skill:filing", displayName: "财报速读", shortDescription: "读最近四个季度的财报,列出变化" },
    { componentId: "agent:analyst", displayName: "投研分析师" },
  ] }]
  const label = (item: InstalledPackageV1) => item.displayName ?? item.rootComponentName

  test("技能频道:包里的技能与命令各一张卡,名字与用途取状态投影,读不到用组件名;来源写「来自 包名」", () => {
    const cards = packageEntityCards([finance, devtools], "skills", projections, label)
    expect(cards.map((card) => [card.kind, card.displayName, card.shortDescription ?? null, provenanceLabel(card.provenance)])).toEqual([
      ["skill", "财报速读", "读最近四个季度的财报,列出变化", "来自 金融投研"],
      ["skill", "peers", null, "来自 金融投研"],
      ["command", "brief", null, "来自 金融投研"],
    ])
    // 卡片永远是单个条目:整包与包根都不成卡。
    expect(cards.some((card) => card.name.startsWith("bundle--"))).toBe(false)
    expect(cards[0]!.provenance).toEqual({ kind: "package", packageId: "package:finance", label: "金融投研", packageScope: { kind: "global" }, scopeKey: "" })
  })

  test("助手频道只列助手;连接器频道列包里的每个连接器;别的项目的包不出现,当前项目的包带项目作用域", () => {
    expect(packageEntityCards([finance], "agents", projections, label).map((card) => card.displayName)).toEqual(["投研分析师"])
    expect(packageEntityCards([finance, devtools], "connectors", projections, label).map((card) => card.name)).toEqual(["chrome-devtools", "finance-market", "pitchbook"])
    expect(packageEntityCards([elsewhere, here], "skills", undefined, label, "/work/app").map((card) => [card.name, card.provenance.scopeKey])).toEqual([["here-skill", "h-app"]])
    expect(packageEntityCards([elsewhere, here], "skills", undefined, label, undefined)).toEqual([])
  })

  test("停用的包或停用的条目卡上是停用", () => {
    const off = pack("package:off", [["skill", "a"], ["skill", "b"]], { desiredState: "disabled" })
    expect(packageEntityCards([off], "skills", undefined, label).map((card) => card.enabled)).toEqual([false, false])
    const one = pack("package:one", [["skill", "a"], ["skill", "b"]])
    one.components[1]!.desiredState = "disabled"
    expect(packageEntityCards([one], "skills", undefined, label).map((card) => card.enabled)).toEqual([true, false])
  })

  test("来源标签只有四种写法,没有安装路径", () => {
    expect([{ kind: "global" }, { kind: "project" }, { kind: "builtin" }].map((item) => provenanceLabel(item as never))).toEqual(["本机全局", "当前项目", "系统内置"])
  })

  test("连接器频道按条目展开的包:包根之外有不止一个条目;只含一个连接器的包仍是一张卡", () => {
    expect(isMultiComponentPackage(finance)).toBe(true)
    expect(isMultiComponentPackage(office)).toBe(true)
    expect(isMultiComponentPackage(devtools)).toBe(false)
    expect(isMultiComponentPackage(pack("package:gh", [["bundle", "bundle--global--package:gh"], ["mcp", "github"]]))).toBe(false)
  })

  test("内部档位助手与自动化助手不在助手频道里", () => {
    expect(["codepuppy-ask", "codepuppy-readonly", "codepuppy-unsandboxed", "codepuppy-automation", "codepuppy-automation-standard", "build", "explore", "analyst"].filter((name) => !isInternalAgent(name))).toEqual(["build", "explore", "analyst"])
  })

  test("连接器 / 技能 / 助手频道只推荐单组件的目录包;多组件包(哪怕全是技能)与混合包只在扩展包频道", () => {
    const view = (kinds: string[], skipped = 0) => ({ components: kinds.map((kind, index) => ({ componentId: `${kind}:${index}`, kind: kind as never, role: index === 0 ? "root" : "leaf", required: true, included: index < kinds.length - skipped, skipReasonCode: null })) }) as Pick<CatalogPackageViewV1, "components">
    expect(recommendedOnPage(view(["skill"]), "skills")).toBe(true)
    expect(recommendedOnPage(view(["skill", "skill"]), "skills")).toBe(false)
    expect(recommendedOnPage(view(["skill", "skill"]), "packages")).toBe(true)
    expect(recommendedOnPage(view(["agent", "agent", "agent"]), "agents")).toBe(false)
    expect(recommendedOnPage(view(["mcp", "mcp"]), "connectors")).toBe(false)
    // 只计入会装的组件:跳过一个之后只剩一个技能 ⇒ 是单个技能
    expect(recommendedOnPage(view(["skill", "skill"], 1), "skills")).toBe(true)
    expect(recommendedOnPage(view(["mcp", "skill"]), "skills")).toBe(false)
    expect(recommendedOnPage(view(["mcp", "skill"]), "connectors")).toBe(false)
    expect(recommendedOnPage(view(["mcp", "skill"]), "packages")).toBe(true)
    expect(recommendedOnPage(view(["agent"]), "agents")).toBe(true)
  })
})
