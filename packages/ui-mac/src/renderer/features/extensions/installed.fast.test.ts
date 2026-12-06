// 已安装扩展的唯一投影:左栏「已安装」与 ⌘K「扩展」读同一份。名字永不取包键;包内组件不单列;
// 只列全局与当前项目的包;归属与条目键都带作用域。
import { describe, expect, test } from "bun:test"
import type { InstallLedgerView, InstallReceipt, InstalledPackageV1, InstalledPackagesResultV1 } from "../../../preload/types"
import { findManagedPackage, installedEntries, packageLabel, packageOwnerKey, packageOwners, packageSections, sectionOfType } from "./installed"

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

  test("packageSections:连接器恒在,另加组件落到的分区,按页签顺序不重复", () => {
    expect(packageSections(devtools)).toEqual(["connectors"])
    expect(packageSections(office)).toEqual(["connectors", "skills"])
    expect(packageSections(pack("p", [["agent", "a"], ["command", "c"], ["skill", "s"]]))).toEqual(["connectors", "skills", "agents"])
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
