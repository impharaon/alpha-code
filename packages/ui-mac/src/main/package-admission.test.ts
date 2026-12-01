import { afterEach, beforeEach, expect, spyOn, test } from "bun:test"
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import corpus from "../shared/host-extension-package-contract/testvectors/decoder-corpus.v1.json"
import type { PackageAdmissionPreviewV1 } from "../shared/package-admission"
import { canonicalArtifactJsonBytesV1 } from "../shared/host-extension-package-contract/generate-artifact"
import { hubPackageFixture } from "../../test-component/hub-package.fixture"
import { packageStoreFixture } from "../../test-component/package-store-fixture"
import { captureWholeFixture } from "../../test-fixtures/plugin-helper/fixture"
import { createPackageAdmissionCoordinator, installDesktopPackageV1, readPackageAuthorizationV1, savePackageSecretsV1, type PackageAdmissionDeps } from "./package-admission"
import { setPackageStateV1 } from "./ext-install-planner"
import { resolveVerifiedPackageV1 } from "./package-installability"
import { installedPackages, packageView } from "./packages-store/queries"
import { readRuntimeSnapshot } from "../shared/extension-runtime-snapshot-read"
import { uninstallPackageV1 } from "./ext-package-uninstall"

let directory = ""
let ledger: ReturnType<typeof packageStoreFixture>
let sample: ReturnType<typeof hubPackageFixture>
let snapshotDigest = "a".repeat(64)
let blocked = false
let payloadReads = 0
beforeEach(() => { directory=mkdtempSync(join(tmpdir(),"canonical-admission-"));ledger=packageStoreFixture(directory);sample=hubPackageFixture();snapshotDigest="a".repeat(64);blocked=false;payloadReads=0 })
afterEach(async () => { await ledger.close(); rmSync(directory,{recursive:true,force:true}) })
const deps = () => ({ userDataPath: directory, root: () => ledger.paths.engine, globalRoot: () => ledger.paths.engine, loadVerifiedCatalog: async () => ({ source:"remote" as const,catalog:sample.catalog,snapshotDigest }), fetchAsset:sample.fetchBytes, installability:{fetchPayload:async (ref:Parameters<typeof sample.fetchBytes>[0])=>{payloadReads++;return sample.fetchBytes(ref)}}, advisoryGate:()=>blocked?{allowed:false as const,advisoryId:"fixture-advisory",reason:"blocked"}:{allowed:true as const}, resolveEntry:async()=>null, resolvePackage:async(id:string,version:string)=>resolveVerifiedPackageV1(sample.catalog,id,version) })
function preview(result: Awaited<ReturnType<ReturnType<typeof createPackageAdmissionCoordinator>>>): PackageAdmissionPreviewV1 {
 if(result.ok||result.stage!=="authorize"||!("packageAuthorization" in result))throw Error("Expected exact package preview")
 return result.packageAuthorization
}
const confirmation = (shown:PackageAdmissionPreviewV1)=>({binding:shown.binding,confirmed:Object.fromEntries(shown.items.map(item=>[item.key,item.requested]))})
const credentials = (shown:PackageAdmissionPreviewV1)=>Object.fromEntries(shown.plan.items.flatMap(item=>item.included?item.prerequisites.map(need=>[need.prerequisiteId,"fixture-private-token"]):[]))
const txCount = () => ledger.store.read(db=>db.prepare("SELECT count(*) AS total FROM tx_log WHERE op IN ('install','update')").get()!.total)

test.each([null,[],42,{catalogId:"package:github",scope:{scope:"global"},attemptId:"bad",files:["/tmp/forged"]},{catalogId:"x".repeat(161),scope:{scope:"global"},attemptId:"bad"}])("forged admission input is refused before fetching or staging: %p",async input=>{
 expect((await createPackageAdmissionCoordinator(deps())(input)).ok).toBe(false)
 expect(payloadReads).toBe(0);expect(txCount()).toBe(0)
})

test("manual admission binds the exact signed snapshot and confirmed capabilities to one canonical commit",async()=>{
 const admit=createPackageAdmissionCoordinator(deps())
 const intent={catalogId:"package:github",scope:{scope:"global"},attemptId:"manual-1"}
 const shown=preview(await admit(intent))
 expect(shown.binding.snapshotDigest).toBe(snapshotDigest)
 expect(txCount()).toBe(0)
 expect(await admit({...intent,authorization:confirmation(shown),grants:{secrets:credentials(shown)}})).toMatchObject({ok:true,kind:"mcp",installedDisabled:true})
 expect(txCount()).toBe(1)
 expect(ledger.store.read(db=>db.prepare("SELECT state FROM tx_log").get()!.state)).toBe("done")
 expect(installedPackages()[0]!.manifest.source.kind).toBe("listing")
 expect(existsSync(join(ledger.paths.engine,"installs.json"))).toBe(false)
 expect(readFileSync(ledger.paths.runtimeSnapshot,"utf8")).not.toContain("fixture-private-token")
})

test("confirmation tamper, stale snapshot and replay cannot create another committed revision",async()=>{
 const admit=createPackageAdmissionCoordinator(deps())
 const intent={catalogId:"package:github",scope:{scope:"global"},attemptId:"binding-1"}
 const shown=preview(await admit(intent))
 expect((await admit({...intent,authorization:{...confirmation(shown),binding:{...shown.binding,snapshotDigest:"0".repeat(64)}}})).ok).toBe(false)
 expect(txCount()).toBe(0)
 const staleIntent={...intent,attemptId:"binding-stale"};const stale=preview(await admit(staleIntent));snapshotDigest="b".repeat(64)
 expect((await admit({...staleIntent,authorization:confirmation(stale),grants:{secrets:credentials(stale)}})).ok).toBe(false)
 const freshIntent={...intent,attemptId:"binding-fresh"};const fresh=preview(await admit(freshIntent));const input={...freshIntent,authorization:confirmation(fresh),grants:{secrets:credentials(fresh)}}
 expect((await admit(input)).ok).toBe(true)
 expect((await admit(input)).ok).toBe(false)
 expect(txCount()).toBe(1)
})

test("an incomplete capability confirmation and undeclared credentials are refused before materialization",async()=>{
 const admit=createPackageAdmissionCoordinator(deps())
 const intent={catalogId:"package:github",scope:{scope:"global"},attemptId:"capability-1"}
 const shown=preview(await admit(intent))
 expect((await admit({...intent,authorization:{binding:shown.binding,confirmed:{}}})).ok).toBe(false)
 const secondIntent={...intent,attemptId:"credential-1"};const second=preview(await admit(secondIntent))
 expect((await admit({...secondIntent,authorization:confirmation(second),grants:{secrets:{...credentials(second),NOT_DECLARED:"value"}}})).ok).toBe(false)
 expect(txCount()).toBe(0);expect(installedPackages()).toEqual([])
})

test("the current advisory blocks a package before any durable mutation",async()=>{
 blocked=true
 expect((await installDesktopPackageV1("package:supabase",deps())).ok).toBe(false)
 expect(txCount()).toBe(0)
})

test("desktop install publishes usable declarative content before credentials, and package toggles cover every component",async()=>{
 expect(await installDesktopPackageV1("package:supabase",deps())).toMatchObject({ok:true})
 const pkg=installedPackages()[0]!
 expect(pkg.entries.filter(item=>item.entry.kind==="skill")).toHaveLength(2)
 expect(readRuntimeSnapshot(ledger.paths.engine)!.enabledSkillDirs).toHaveLength(2)
 for(const state of ["disabled","enabled"] as const){
  expect(await setPackageStateV1({packageId:pkg.manifest.id,state},deps())).toMatchObject({ok:true})
  expect(readRuntimeSnapshot(ledger.paths.engine)!.packages[0]!.entries.every(item=>item.enabled===(state==="enabled"))).toBe(true)
 }
})

test("credential replacement preserves logical state, uses private version paths, and rolls back on SQL failure",async()=>{
 expect((await installDesktopPackageV1("package:github",deps())).ok).toBe(true)
 const auth=await readPackageAuthorizationV1("package:github",deps());if(!auth.ok)throw Error(auth.reason)
 const id=auth.items[0]!.prerequisiteId
 expect((await savePackageSecretsV1({packageId:"package:github",secrets:{[id]:"first-fixture-token"}},deps())).ok).toBe(true)
 const file=()=>ledger.store.read(db=>String(db.prepare("SELECT credential_path FROM package_secrets").get()!.credential_path))
 const first=file()
 expect((await setPackageStateV1({packageId:"package:github",state:"disabled"},deps())).ok).toBe(true)
 expect((await savePackageSecretsV1({packageId:"package:github",secrets:{[id]:"second-fixture-token"}},deps())).ok).toBe(true)
 expect(existsSync(first)).toBe(false);expect(installedPackages()[0]!.enabled).toBe(false)
 const current=file();const snapshot=readFileSync(ledger.paths.runtimeSnapshot)
 const original=ledger.store.mutate.bind(ledger.store)
 const failure=spyOn(ledger.store,"mutate").mockImplementation((op,prepare,commit)=>original(op,prepare,(db,staged)=>{commit(db,staged);throw Error("injected commit failure")}))
 try{expect((await savePackageSecretsV1({packageId:"package:github",secrets:{[id]:"failed-fixture-token"}},deps())).ok).toBe(false)}finally{failure.mockRestore()}
 expect(file()).toBe(current);expect(readFileSync(current,"utf8")).toBe("second-fixture-token")
 expect(readFileSync(ledger.paths.runtimeSnapshot)).toEqual(snapshot)
})

test("installer and package settings preserve the user-owned config bytes",async()=>{
 const original='// user configuration\n{"mcp":{"servers":{"github":{"type":"remote","url":"https://user.example/mcp"}}}}\n'
 writeFileSync(ledger.paths.config,original)
 expect((await installDesktopPackageV1("package:github",deps())).ok).toBe(true)
 expect((await setPackageStateV1({packageId:"package:github",state:"disabled"},deps())).ok).toBe(true)
 expect(readFileSync(ledger.paths.config,"utf8")).toBe(original)
 expect((await uninstallPackageV1("package:github",{})).ok).toBe(true)
 expect(readFileSync(ledger.paths.config,"utf8")).toBe(original)
 expect(packageView().packageGraphs).toEqual([])
})

test("whole plugin profiles retain their signed tree and package defaults in the runtime snapshot",async()=>{
 const item=corpus.cases.find(item=>item.name==="plugin-package-real-superpowers-v1")!
 const payload=canonicalArtifactJsonBytesV1(item.components[0]!.payload)
 const capture=await captureWholeFixture("superpowers")
 const fetchBytes=async(ref:{sha256:string})=>{
  if(ref.sha256===item.envelope.components[0]!.payloadRef.sha256)return payload
  const node=capture.nodes.find(node=>node.kind==="file"&&node.digest==="sha256:"+ref.sha256);if(!node)throw Error("Unknown signed blob")
  return capture.readFile(node.path)
 }
 const catalog={version:"1",entries:[],packages:[item.envelope]}
 const pluginDeps:PackageAdmissionDeps={...deps(),loadVerifiedCatalog:async()=>({source:"bundled",catalog,snapshotDigest}),fetchAsset:fetchBytes,installability:{fetchPayload:fetchBytes}}
 expect(await installDesktopPackageV1(item.envelope.prelude.packageId,pluginDeps)).toMatchObject({ok:true,kind:"bundle"})
 const installed=installedPackages()[0]!
 expect(readFileSync(join(installed.root,"skills/using-superpowers/SKILL.md"),"utf8")).toContain("superpowers")
 expect(readRuntimeSnapshot(ledger.paths.engine)!.packages[0]!.entries.some(item=>item.entry.kind==="skill")).toBe(true)
 expect(packageView().packageGraphs[0]!.root.kind).toBe("bundle")
})
