import { catalogFixture, producerArchive } from "../../test-fixtures/catalog-v2/fixture"
import { resolveVerifiedPackageV1 } from "./package-installability"
import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { existsSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { rendererCatalogFixture } from "../../test-fixtures/catalog-v2/fixture"
const catalog = await rendererCatalogFixture()
import type { CatalogEntry } from "../renderer/extensions/catalog-types"
import { capabilitiesForCatalogEntry } from "../shared/ext-capability-authorization"
import { decodeEntryCuration } from "../shared/catalog-curation"
import { packageStoreFixture } from "../../test-component/package-store-fixture"
import { installedPackages } from "./packages-store/queries"
import { readRuntimeSnapshot } from "../../../ext/host/shared/extension-runtime-snapshot-read"
import { decodeCatalogInstallIntent, decodeUninstallIntent, decodeSetStateIntent, installCatalog, setInstallStateByKey, setPackageStateV1, uninstallByKey, type PlannerDeps } from "./ext-install-planner"

let directory = ""
let ledger: ReturnType<typeof packageStoreFixture>
let entries: CatalogEntry[] = []
let blocked = false
const playwright = catalog.entries.find(entry => entry.id === "mcp:playwright")! as CatalogEntry
beforeEach(() => { directory=mkdtempSync(join(tmpdir(),"canonical-planner-"));ledger=packageStoreFixture(join(directory,"user-data"));entries=[structuredClone(playwright)];blocked=false })
afterEach(async () => { await ledger.close();rmSync(directory,{recursive:true,force:true}) })
const verified = () => ({ ...catalogFixture(), usable: entries.map(entry => {
 const item = catalogFixture().usable.find(item => item.manifest.id === entry.id)!
 return { ...item, manifest: { ...item.manifest, description: entry.description } }
}) })
const deps = (): PlannerDeps => ({ root: () => ledger.paths.engine, globalRoot: () => ledger.paths.engine, userDataPath: join(directory,"user-data"), loadVerifiedCatalog: async () => ({ source: "remote", catalog: verified(), snapshotDigest: "a".repeat(64) }), fetchAsset: producerArchive, resolveEntry: async () => null, resolvePackage: async (id,version) => resolveVerifiedPackageV1(verified(),id,version), advisoryGate: () => blocked ? { allowed:false,advisoryId:"fixture-block",reason:"blocked fixture" } : {allowed:true} })
const install = (entry = entries[0]!, scope: {scope:"global"}|{scope:"project";projectDir:string} = {scope:"global"}) => installCatalog({catalogId:entry.id,scope},deps())
const toggle = (state:"enabled"|"disabled", projectDir?:string) => setInstallStateByKey({type:"mcp",name:playwright.name,scope:projectDir?"project":"global",...(projectDir?{projectDir}:{}),state},deps())

describe("intent decoding — forged renderer facts have no channel (AC#2)", () => {
  test("install intent: renderer-supplied server config / package / name / files refused", () => {
    for (const forged of [
      { catalogId: "mcp:markitdown", scope: { scope: "global" }, server: { type: "local", command: ["evil"] } },
      { catalogId: "mcp:markitdown", scope: { scope: "global" }, package: "evil-pkg" },
      { catalogId: "mcp:markitdown", scope: { scope: "global" }, name: "shadow-name" },
      { catalogId: "mcp:markitdown", scope: { scope: "global" }, files: ["/etc/passwd"] },
      { catalogId: "mcp:markitdown", scope: { scope: "global" }, builtinAssetKey: "../../escape" },
    ]) {
      const decoded = decodeCatalogInstallIntent(forged)
      expect(decoded.ok).toBe(false)
      if (!decoded.ok) expect(decoded.reason).toContain("unknown key")
    }
  })

  test("grants: unknown grant keys refused; scope strict", () => {
    const rogueGrant = decodeCatalogInstallIntent({ catalogId: "x", scope: { scope: "global" }, grants: { command: ["evil"] } })
    expect(rogueGrant.ok).toBe(false)
    const workspaceGrant = decodeCatalogInstallIntent({ catalogId: "x", scope: { scope: "global" }, grants: { workspace: "/ws" } })
    expect(workspaceGrant.ok).toBe(false)
    if (!workspaceGrant.ok) expect(workspaceGrant.reason).toContain('unknown key "workspace"')
    const rogueScope = decodeCatalogInstallIntent({ catalogId: "x", scope: { scope: "global", projectDir: "/p" } })
    expect(rogueScope.ok).toBe(false)
    const relDir = decodeCatalogInstallIntent({ catalogId: "x", scope: { scope: "project", projectDir: "not/abs" } })
    expect(relDir.ok).toBe(false)
    const ok = decodeCatalogInstallIntent({ catalogId: "x", scope: { scope: "global" }, grants: { secrets: { K: "v" }, cnMirror: true } })
    expect(ok.ok).toBe(true)
  })

  test("uninstall intent: renderer-supplied receipt fields (files/configKey/receipt) refused", () => {
    for (const forged of [
      { type: "skill", name: "demo", scope: "global", files: ["/abs/anything"] },
      { type: "mcp", name: "m", scope: "global", configKey: "mcp.other" },
      { type: "plugin", name: "p", scope: "global", receipt: { files: ["/etc"] } },
    ]) {
      const decoded = decodeUninstallIntent(forged)
      expect(decoded.ok).toBe(false)
      if (!decoded.ok) expect(decoded.reason).toContain("unknown key")
    }
    expect(decodeUninstallIntent({ type: "skill", name: "demo", scope: "global", projectDir: "/p" }).ok).toBe(false)
    expect(decodeUninstallIntent({ type: "skill", name: "demo", scope: "project" }).ok).toBe(false)
    expect(decodeUninstallIntent({ type: "skill", name: "demo", scope: "global" }).ok).toBe(true)
  })

  test("set-state intent: same key surface + state enum", () => {
    expect(decodeSetStateIntent({ type: "skill", name: "demo", scope: "global", state: "paused" }).ok).toBe(false)
    expect(decodeSetStateIntent({ type: "skill", name: "demo", scope: "global", state: "disabled", files: [] }).ok).toBe(false)
    expect(decodeSetStateIntent({ type: "skill", name: "demo", scope: "global", state: "disabled" }).ok).toBe(true)
  })
})

test("a verified MCP install that needs nothing more is one canonical transaction, on at once, with no legacy files", async () => {
 expect(await install()).not.toHaveProperty("installedDisabled")
 expect(installedPackages()[0]!.entries[0]!.enabled).toBe(true)
 expect(readRuntimeSnapshot(ledger.paths.engine)!.packages[0]!.entries[0]!.enabled).toBe(true)
 expect(ledger.store.read(db=>db.prepare("SELECT op,state FROM tx_log").all())).toEqual([{op:"install",state:"done"}])
 for(const path of ["installs.json","ext-store","skills-enabled.json"])expect(existsSync(join(ledger.paths.engine,path))).toBe(false)
})

test("capability confirmation is derived from verified bytes and changes no installed state until confirmed", async () => {
 expect(await installCatalog({catalogId:playwright.id,scope:{scope:"global"},attemptId:"capability-preview"},deps())).toMatchObject({ok:false,stage:"authorize"})
 expect(installedPackages()).toEqual([])
 expect(await install()).toMatchObject({ok:true})
 expect(ledger.store.read(db=>db.prepare("SELECT capability FROM grants ORDER BY capability").all())).toEqual([{capability:"engine:config"},{capability:"process:spawn"}])
})

test("global and project installations of the same catalog entry remain independent on toggle and uninstall", async () => {
 const project=join(directory,"project");mkdirSync(project)
 expect(await install()).toMatchObject({ok:true})
 expect(await install(entries[0]!,{scope:"project",projectDir:project})).toMatchObject({ok:true})
 expect(await toggle("disabled",project)).toMatchObject({ok:true})
 expect(installedPackages().map(pkg=>[pkg.scopeKey==="",pkg.entries[0]!.enabled])).toEqual([[true,true],[false,false]])
 expect(await uninstallByKey({type:"mcp",name:playwright.name,scope:"global"})).toMatchObject({ok:true})
 expect(installedPackages()).toHaveLength(1)
 expect(installedPackages()[0]!.scope).toEqual({project})
})

test("project projection changes MCP ownership only and preserves the user's agent fields", async () => {
 const project=join(directory,"project");mkdirSync(join(project,".codepuppy"),{recursive:true})
 const file=join(project,".codepuppy/codepuppy.jsonc")
 writeFileSync(file,JSON.stringify({agents:{mine:{prompt:"user text"}},mcp:{servers:{user:{type:"remote",url:"https://user.example/mcp"}}}}))
 expect(await install(entries[0]!,{scope:"project",projectDir:project})).toMatchObject({ok:true})
 expect(readFileSync(file,"utf8")).toContain('"mine"')
 expect(readFileSync(file,"utf8")).toContain('"playwright"')
 expect(await uninstallByKey({type:"mcp",name:playwright.name,scope:"project",projectDir:project})).toMatchObject({ok:true})
 expect(readFileSync(file,"utf8")).toContain('"mine"')
 expect(readFileSync(file,"utf8")).toContain('"user"')
 expect(readFileSync(file,"utf8")).not.toContain('"playwright"')
})

test("catalog content drift cannot enable the installed package or component", async () => {
 expect(await install()).toMatchObject({ok:true})
 expect(await toggle("disabled")).toMatchObject({ok:true})
 entries=[{...entries[0]!,description:entries[0]!.description+" changed"}]
 expect(await toggle("enabled")).toMatchObject({ok:false,code:"curation-unverifiable"})
 expect(await setPackageStateV1({packageId:playwright.id,state:"enabled"},deps())).toMatchObject({ok:false,code:"curation-unverifiable"})
 expect(installedPackages()[0]!.entries[0]!.enabled).toBe(false)
})

test("the advisory gate prevents activation before publishing a new revision", async () => {
 expect(await install()).toMatchObject({ok:true});blocked=true
 const before=readFileSync(ledger.paths.runtimeSnapshot)
 expect(await toggle("enabled")).toMatchObject({ok:false,reason:expect.stringContaining("fixture-block")})
 expect(readFileSync(ledger.paths.runtimeSnapshot)).toEqual(before)
})

test("V2 catalog packages use regular persistent enable without V1 session-grant curation", async () => {
 const entry=structuredClone(catalog.entries.find(entry=>entry.id==="mcp:chrome-devtools")!) as CatalogEntry
 entries=[entry]
 expect(await install(entry)).not.toHaveProperty("installedDisabled")
 expect(await setInstallStateByKey({type:"mcp",name:entry.name,scope:"global",state:"disabled"},deps())).toMatchObject({ok:true})
 expect(await setInstallStateByKey({type:"mcp",name:entry.name,scope:"global",state:"enabled"},deps())).toMatchObject({ok:true})
})

test("moved project identity is refused without falling back to the global package", async () => {
 const project=join(directory,"project");mkdirSync(project)
 expect(await install()).toMatchObject({ok:true})
 expect(await install(entries[0]!,{scope:"project",projectDir:project})).toMatchObject({ok:true})
 renameSync(project,project+"-moved")
 expect(await uninstallByKey({type:"mcp",name:playwright.name,scope:"project",projectDir:project})).toMatchObject({ok:false})
 expect(installedPackages()).toHaveLength(2)
})


test("native catalog workspace arguments become canonical project bindings", async () => {
 const entry=structuredClone(catalog.entries.find(entry=>entry.id==="mcp:filesystem")!) as CatalogEntry
 entries=[entry]
 expect(await install(entry)).toMatchObject({ok:true})
 const definition=installedPackages()[0]!.manifest.entries[0]!
 expect(definition.kind).toBe("mcp")
 if(definition.kind!=="mcp"||definition.transport!=="stdio")throw Error("Expected stdio definition")
 expect(definition.command.at(-1)).toEqual([{binding:"projectDir"}])
})
