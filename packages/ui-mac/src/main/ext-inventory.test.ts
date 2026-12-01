import { afterEach,beforeEach,describe,expect,test } from "bun:test"
import { existsSync,mkdirSync,mkdtempSync,readFileSync,rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import type { CatalogEntry } from "../renderer/extensions/catalog-types"
import type { InstallReceipt } from "../preload/types"
import type { InstallRecordV2 } from "../shared/installed-package-view"
import { packageStoreFixture,seedInstalledPackage } from "../../test-component/package-store-fixture"
import { packageView, packageVersionFromRecordsV1 } from "./packages-store/queries"
import { aggregateInventory,collectInventory,createInventoryQuery,type InventoryRow,type InventorySources } from "./ext-inventory"
const entry=(over:Partial<CatalogEntry>&{id:string;type:CatalogEntry["type"];name:string}):CatalogEntry=>({displayName:over.name,description:"fixture",source:"official",category:"test",...over})
const record=(over:Partial<InstallRecordV2>&{id:string;name:string;kind:InstallRecordV2["kind"]}):InstallRecordV2=>({schemaVersion:2,environment:"prod",scope:{kind:"global"},desiredState:"enabled",generation:1,origin:"catalog",installedAt:"2026-07-13T00:00:00.000Z",...over})
const v1=(over:Partial<InstallReceipt>&{id:string;name:string;type:InstallReceipt["type"]}):InstallReceipt=>({scope:"global",installedAt:"2026-07-13T00:00:00.000Z",origin:"catalog",...over})
const byId=(rows:InventoryRow[],id:string,scope?:InventoryRow["scope"])=>rows.filter(row=>row.id===id&&(scope===undefined||row.scope===scope))
describe("aggregateInventory(纯函数核心)", () => {
  const CATALOG: InventorySources["catalog"] = {
    entries: [
      entry({ id: "mcp:word", type: "mcp", name: "office-word-mcp-server", source: "community", installSpec: { kind: "mcp", mcpType: "local" } }),
      entry({ id: "skill:writer", type: "skill", name: "writer", source: "codepuppy", installSpec: { kind: "skill", source: "builtin", targetDir: "codepuppy-skills" } }),
    ],
    channel: "remote",
    version: "9.9.9",
  }

  test("catalog-only 条目 → 浏览行:scope=null、availability=catalog、activation=not-installed、五维按 catalog 推导", () => {
    const view = aggregateInventory({ catalog: CATALOG, seedAssets: [], ledgers: [] })
    const row = byId(view.rows, "skill:writer")[0]!
    expect(row.scope).toBeNull()
    expect(row.availability.state).toBe("catalog")
    expect(row.activation).toBe("not-installed")
    expect(row.ownership.authored).toBe("codepuppy")
    expect(row.ownership.supportTier).toBe("codepuppy")
    expect(view.catalogVersion).toBe("9.9.9")
  })

  test("安装行 join catalog:五维与浏览面同源;activation 取 record.desiredState;不再另出浏览行", () => {
    const view = aggregateInventory({
      catalog: CATALOG,
      seedAssets: [],
      ledgers: [
        {
          scope: "global",
          records: [record({ id: "skill:writer", name: "writer", kind: "skill", desiredState: "disabled", generation: 3, version: "1.2.0" })],
          v1Only: [],
          warnings: [],
        },
      ],
    })
    const rows = byId(view.rows, "skill:writer")
    expect(rows).toHaveLength(1)
    const row = rows[0]!
    expect(row.scope).toBe("global")
    expect(row.availability.state).toBe("installed")
    expect(row.availability.sources.catalog).toBe(true)
    expect(row.activation).toBe("disabled") // 已安装但关闭 ≠ 未安装(父 AC2)
    expect(row.health.state).toBe("ok")
    expect(row.ownership.authored).toBe("codepuppy")
    expect(row.generation).toBe(3)
    expect(row.version).toBe("1.2.0")
  })

  test("REQ-105 贯通:mcp:word 已安装且 enabled → health=degraded(archived),activation 不被塌缩", () => {
    const view = aggregateInventory({
      catalog: CATALOG,
      seedAssets: [],
      ledgers: [
        { scope: "global", records: [record({ id: "mcp:word", name: "office-word-mcp-server", kind: "mcp" })], v1Only: [], warnings: [] },
      ],
    })
    const row = byId(view.rows, "mcp:word")[0]!
    expect(row.activation).toBe("enabled")
    expect(row.health.state).toBe("degraded")
    expect(row.health.issues[0]).toEqual({ kind: "archived-upstream", catalogId: "mcp:word", archivedAt: "2026-03-03" })
    expect(row.ownership.authored).toBe("community") // authored 如实,绝非 alpha(AC1)
  })

  test("REQ-105 贯通:mcp:word 未安装的浏览行同样带 archived(health ⊥ availability)", () => {
    const view = aggregateInventory({ catalog: CATALOG, seedAssets: [], ledgers: [] })
    const row = byId(view.rows, "mcp:word")[0]!
    expect(row.scope).toBeNull()
    expect(row.health.state).toBe("degraded")
  })

  test("global 与 project 同名安装 = 两行,scope 可区分、可单独判断(父 AC5)", () => {
    const view = aggregateInventory({
      catalog: CATALOG,
      seedAssets: [],
      ledgers: [
        { scope: "global", records: [record({ id: "skill:writer", name: "writer", kind: "skill" })], v1Only: [], warnings: [] },
        {
          scope: "project",
          records: [
            record({
              id: "skill:writer",
              name: "writer",
              kind: "skill",
              desiredState: "disabled",
              scope: { kind: "project", projectPath: "/p", projectPathHash: "a".repeat(64) },
            }),
          ],
          v1Only: [],
          warnings: [],
        },
      ],
    })
    const rows = byId(view.rows, "skill:writer")
    expect(rows.map((r) => [r.scope, r.activation])).toEqual([
      ["global", "enabled"],
      ["project", "disabled"],
    ])
  })

  test("catalog 安装但条目已消失 → 五维如实降级(authored=unknown/tier=user),availability 无 catalog 来源", () => {
    const view = aggregateInventory({
      catalog: CATALOG,
      seedAssets: [],
      ledgers: [{ scope: "global", records: [record({ id: "mcp:gone", name: "gone", kind: "mcp" })], v1Only: [], warnings: [] }],
    })
    const row = byId(view.rows, "mcp:gone")[0]!
    expect(row.ownership.authored).toBe("unknown")
    expect(row.ownership.supportTier).toBe("user")
    expect(row.availability.sources.catalog).toBe(false)
  })

  test("user-created MCP → 五维 user/user/engine-config;availability 仅 installed", () => {
    const view = aggregateInventory({
      catalog: CATALOG,
      seedAssets: [],
      ledgers: [{ scope: "global", records: [record({ id: "user:my-mcp", name: "my-mcp", kind: "mcp", origin: "created" })], v1Only: [], warnings: [] }],
    })
    const row = byId(view.rows, "user:my-mcp")[0]!
    expect(row.ownership).toEqual({
      authored: "user",
      curated: "user",
      distributed: "engine-config",
      runtimeSurfaces: ["local-subprocess"],
      supportTier: "user",
    })
    expect(row.availability.sources).toEqual({ installed: true, bundled: false, catalog: false })
  })

  test("v1-only 存量 → activation=enabled(无 desired-state 通道)+ health=degraded(ledger-v1-compat)", () => {
    const view = aggregateInventory({
      catalog: CATALOG,
      seedAssets: [],
      ledgers: [{ scope: "global", records: [], v1Only: [v1({ id: "skill:writer", name: "writer", type: "skill" })], warnings: [] }],
    })
    const row = byId(view.rows, "skill:writer")[0]!
    expect(row.scope).toBe("global")
    expect(row.activation).toBe("enabled")
    expect(row.health.issues[0]!.kind).toBe("ledger-v1-compat")
  })

  test("seed:catalog 同 id 条目的浏览行带 bundled 来源;seed-only 资产单独成行(bundled/未安装/unknown)", () => {
    const view = aggregateInventory({
      catalog: CATALOG,
      seedAssets: [
        { id: "skill:writer", type: "skill", source: "codepuppy", platformCompatible: true },
        { id: "skill:seed-only", type: "skill", source: "official", platformCompatible: true },
        { id: "mcp:other-arch", type: "mcp", source: "official", platformCompatible: false },
      ],
      ledgers: [],
    })
    const inCatalog = byId(view.rows, "skill:writer")[0]!
    expect(inCatalog.availability.state).toBe("bundled")
    expect(inCatalog.availability.sources).toEqual({ installed: false, bundled: true, catalog: true })

    const seedOnly = byId(view.rows, "skill:seed-only")[0]!
    expect(seedOnly.scope).toBeNull()
    expect(seedOnly.name).toBe("seed-only")
    expect(seedOnly.ownership.distributed).toBe("bundled")
    expect(seedOnly.activation).toBe("not-installed")
    expect(seedOnly.health.state).toBe("unknown")

    // 平台不兼容的 seed 资产不可获得(bundledCompatible=false)。
    expect(byId(view.rows, "mcp:other-arch")[0]!.availability.state).toBe("unavailable")
  })

  test("输出为纯 JSON(IPC 序列化就绪):round-trip 深等;排序确定(id ↑,global<project<浏览行)", () => {
    const view = aggregateInventory({
      catalog: CATALOG,
      seedAssets: [{ id: "skill:seed-only", type: "skill", source: "codepuppy", platformCompatible: true }],
      ledgers: [
        { scope: "global", records: [record({ id: "skill:writer", name: "writer", kind: "skill" })], v1Only: [], warnings: ["w1"] },
      ],
    })
    expect(JSON.parse(JSON.stringify(view))).toEqual(view)
    expect(view.warnings).toContain("w1")
    const ids = view.rows.map((r) => r.id)
    expect(ids).toEqual([...ids].sort())
  })
})
describe("capability grant aggregation",()=>{
const grant = { capabilities: ["network:remote"], grantedAt: "2026-07-16T00:00:00.000Z" }
test("aggregateInventory:按 <kind>--<name> join;无记录行不出 granted 字段;global/project 各取各账;空能力集如实保留([] ≠ 无记录)", () => {
    const projGrant = { capabilities: [], grantedAt: "2026-07-17T00:00:00.000Z" }
    const view = aggregateInventory({
      catalog: null,
      seedAssets: [],
      ledgers: [
        {
          scope: "global",
          records: [record({ id: "mcp:fetch", name: "fetch", kind: "mcp" }), record({ id: "skill:writer", name: "writer", kind: "skill" })],
          v1Only: [],
          warnings: [],
          grants: { "mcp--fetch": grant },
        },
        {
          scope: "project",
          records: [
            record({
              id: "user:writer",
              name: "writer",
              kind: "skill",
              origin: "imported",
              scope: { kind: "project", projectPath: "/p", projectPathHash: "b".repeat(64) },
            }),
          ],
          v1Only: [],
          warnings: [],
          grants: { "skill--writer": projGrant },
        },
      ],
    })
    expect(byId(view.rows, "mcp:fetch", "global")[0]!.granted).toEqual(grant)
    // global writer 无授权记录 —— 不回填、不借 project 同名账。
    expect(byId(view.rows, "skill:writer", "global")[0]!.granted).toBeUndefined()
    expect(byId(view.rows, "user:writer", "project")[0]!.granted).toEqual(projGrant)
  })
test("v1-only 存量行恒无 granted(早于 #348 闸口;即便 grants map 里有同 key 也不回填)", () => {
    const view = aggregateInventory({
      catalog: null,
      seedAssets: [],
      ledgers: [{ scope: "global", records: [], v1Only: [v1({ id: "mcp:old", name: "old", type: "mcp" })], warnings: [], grants: { "mcp--old": grant } }],
    })
    expect(byId(view.rows, "mcp:old", "global")[0]!.granted).toBeUndefined()
  })
})


describe("SQLite inventory collection",()=>{
 let directory=""
 let ledger:ReturnType<typeof packageStoreFixture>
 beforeEach(()=>{directory=mkdtempSync(join(tmpdir(),"ledger-inventory-"));ledger=packageStoreFixture(directory)})
 afterEach(async()=>{await ledger.close();rmSync(directory,{recursive:true,force:true})})
 test("global and project rows come from one ledger and stay distinct",async()=>{
  const project=join(directory,"project");mkdirSync(project)
  await seedInstalledPackage({id:"created:global",kind:"mcp",name:"same",version:"1.0.0"},directory)
  await seedInstalledPackage({id:"created:project",kind:"mcp",name:"same",version:"2.0.0",scope:{project},desiredState:"disabled"},directory)
  const view=collectInventory({catalog:null,globalRoot:ledger.paths.engine,projectDir:project})
  expect(view.rows.filter(row=>row.name==="same").map(row=>[row.scope,row.activation])).toEqual([["global","enabled"],["project","disabled"]])
  const state=packageView()
  expect(state.packageGraphs.map(graph=>packageVersionFromRecordsV1(graph,state.records))).toEqual(["1.0.0","2.0.0"])
  expect(existsSync(join(ledger.paths.engine,"installs.json"))).toBe(false)
 })
 test("queries report catalog errors and invalid project input while keeping installed facts read-only",async()=>{
  await seedInstalledPackage({id:"created:inventory",kind:"agent",name:"inventory"},directory)
  const before=readFileSync(ledger.paths.runtimeSnapshot)
  const count=ledger.store.read(db=>db.prepare("SELECT count(*) AS total FROM tx_log").get()!.total)
  const query=createInventoryQuery({resolveCatalog:async()=>{throw Error("network down")},seedDir:null,globalRoot:()=>ledger.paths.engine})
  for(const input of [undefined,42,{evil:true},join(directory,"missing")]){
   const view=await query(input)
   expect(view.rows.some(row=>row.name==="inventory")).toBe(true)
   expect(view.warnings.some(line=>line.includes("catalog unavailable"))).toBe(true)
  }
  expect(readFileSync(ledger.paths.runtimeSnapshot)).toEqual(before)
  expect(ledger.store.read(db=>db.prepare("SELECT count(*) AS total FROM tx_log").get()!.total)).toBe(count)
 })
 test("only grants bound to the current installed manifest enter the capability view",async()=>{
  const installed=await seedInstalledPackage({id:"created:grant",kind:"mcp",name:"grant"},directory)
  const project=join(directory,"project");mkdirSync(project)
  await seedInstalledPackage({id:"created:project-grant",kind:"mcp",name:"grant",scope:{project}},directory)
  await ledger.store.mutate("save-config",async()=>{},db=>{
   db.prepare("INSERT INTO grants (pkg,capability,granted_at,manifest_digest) VALUES (?,'network:remote','2026-07-17T01:00:00.000Z',?)").run(installed.pkg,installed.manifestDigest)
   db.prepare("INSERT INTO grants (pkg,capability,granted_at,manifest_digest) VALUES (?,'process:spawn','2026-07-17T01:00:00.000Z','stale')").run(installed.pkg)
   return {value:undefined,afterCommit:[]}
  })
  const view=collectInventory({catalog:null,globalRoot:ledger.paths.engine,projectDir:project})
  const row=view.rows.find(row=>row.name==="grant"&&row.scope==="global")!
  expect(view.rows.find(row=>row.name==="grant"&&row.scope==="project")!.granted).toBeUndefined()
  expect(row.granted).toEqual({capabilities:["network:remote"],grantedAt:"2026-07-17T01:00:00.000Z"})
 })
})
