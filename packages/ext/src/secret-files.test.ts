import { afterEach, expect, test } from "bun:test"
import { Effect } from "effect"
import { chmod, copyFile, mkdir, mkdtemp, readFile, rm, symlink, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import path from "node:path"
import { randomUUID } from "node:crypto"
import { createSecretFiles, sourceVersion } from "./secret-files"
import { ProtectedFiles } from "../../schema/src/codepuppy-protected-files"
import { __resetCodePuppyCredentialsForTests, publishCodePuppyCredentials } from "../../util/src/codepuppy-credentials"

const owned: string[] = []
const fixture = (name: string) => new URL(`./fixtures/secret-files/${name}`, import.meta.url)
afterEach(async () => {
  __resetCodePuppyCredentialsForTests()
  for (const root of owned.splice(0)) await rm(root, { recursive: true, force: true })
})
async function setup() {
  const root = await mkdtemp(path.join(tmpdir(), "secret-files-"))
  owned.push(root)
  await mkdir(path.join(root, "project"))
  await mkdir(path.join(root, "home"))
  const roots: ProtectedFiles.ProtectedRoots = {
    platform: "darwin",
    project: path.join(root, "project"),
    directory: path.join(root, "project"),
    home: path.join(root, "home"),
    appData: path.join(root, "home", "Library", "Application Support"),
    localAppData: path.join(root, "home", "Library"),
    pathVariables: {},
  }
  return { root, roots, files: createSecretFiles(roots) }
}
const contains = (files: ReturnType<typeof createSecretFiles>, value: string) =>
  files.values().some((bytes) => Buffer.from(bytes).equals(Buffer.from(value)))
// Grammar taken from Node's official dotenv fixture; the key gains a credential word (spec v5 BR-06), the RHS is generated.
const env = async (value: string) =>
  (await Bun.file(fixture("node-env.txt")).text()).split("\n")[0].replace(/=.*/, `_TOKEN=${value}`) + "\n"

test("cache identity includes every stat axis", () => {
  const original = { dev: 1n, ino: 2n, size: 3n, mtimeNs: 4n, ctimeNs: 5n }
  for (const key of Object.keys(original) as (keyof typeof original)[])
    expect(sourceVersion(original)).not.toBe(sourceVersion({ ...original, [key]: original[key] + 1n }))
})

test("changed sources retain old values and discover new files", async () => {
  const { roots, files } = await setup()
  const first = randomUUID(),
    second = randomUUID(),
    third = randomUUID()
  await writeFile(path.join(roots.project, ".env"), await env(first))
  await files.refresh()
  expect(contains(files, first)).toBe(true)
  await writeFile(path.join(roots.project, ".env"), await env(second))
  await mkdir(path.join(roots.project, "new", "nested"), { recursive: true })
  await writeFile(path.join(roots.project, "new", "nested", ".env.local"), await env(third))
  await mkdir(path.join(roots.home, ".docker"))
  await copyFile(fixture("docker.json"), path.join(roots.home, ".docker", "config.json"))
  await files.refresh()
  for (const value of [first, second, third]) expect(contains(files, value)).toBe(true)
  await rm(path.join(roots.project, ".env"))
  await files.refresh()
  expect(contains(files, second)).toBe(true)
  files.dispose()
  expect(files.values()).toEqual([])
  await expect(files.refresh()).rejects.toThrow("released")
})

test("source aliases share protected identity", async () => {
  const { roots, files } = await setup()
  const value = randomUUID()
  await writeFile(path.join(roots.project, ".env"), await env(value))
  await symlink(roots.project, path.join(roots.project, "loop"))
  await symlink(path.join(roots.project, ".env"), path.join(roots.project, ".env.alias"))
  await files.refresh()
  expect(files.values().filter((bytes) => Buffer.from(bytes).equals(Buffer.from(value))).length).toBe(1)
})

test("capture leaves source files unchanged", async () => {
  const { roots, files } = await setup()
  const target = path.join(roots.project, ".env")
  await writeFile(target, await env(randomUUID()))
  const before = await readFile(target)
  await files.refresh()
  expect((await readFile(target)).equals(before)).toBe(true)
})

test("sqlite captures selected cells through a read-only main database", async () => {
  const { root, roots } = await setup()
  const bundle = await Bun.build({
    entrypoints: [path.join(import.meta.dir, "secret-files.ts")],
    target: "node",
    format: "esm",
  })
  expect(bundle.success).toBe(true)
  await writeFile(path.join(root, "collector.mjs"), await bundle.outputs[0].text())
  await writeFile(
    path.join(root, "audit-sqlite.mjs"),
    `
import { DatabaseSync } from 'node:sqlite';
export let denied = 0;
export class AuditedDatabase extends DatabaseSync {
 constructor(...args) { super(...args); let writable = false;
  try { this.exec('DELETE FROM access_tokens'); writable = true; } catch { denied++; }
  if (writable) throw new Error('Credential capture database accepted writes');
 }
}
export { AuditedDatabase as DatabaseSync };
`,
  )
  await writeFile(
    path.join(root, "driver.mjs"),
    `
import { DatabaseSync } from 'node:sqlite';
import { registerHooks } from 'node:module';
import { mkdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { createSecretFiles } from './collector.mjs';
const roots = JSON.parse(process.argv[2]);
const directory = join(roots.home, '.config', 'gcloud'); mkdirSync(directory, {recursive:true});
const writer = new DatabaseSync(join(directory, 'access_tokens.db'));
writer.exec(readFileSync(process.argv[3], 'utf8')); writer.exec('PRAGMA journal_mode=WAL');
const first = 'fixture-first-sql-token', second = 'fixture-second-sql-token';
writer.prepare('INSERT INTO access_tokens(account_id,access_token,token_expiry) VALUES (?,?,?)').run('fixture-account', first, 'metadata-expiry');
// Audit the real production connection by attempting an actual write on that connection.
// The wrapper delegates construction/queries to Node SQLite; it is not a database substitute.
registerHooks({resolve(specifier, context, next) {
 if(specifier === 'node:sqlite' && context.parentURL?.endsWith('/collector.mjs')) return next(new URL('./audit-sqlite.mjs', import.meta.url).href,context);
 return next(specifier,context);
}});
const files = createSecretFiles(roots); await files.refresh();
writer.prepare('UPDATE access_tokens SET access_token=?').run(second); await files.refresh();
const values = files.values().map(value => Buffer.from(value).toString());
const audit = await import('./audit-sqlite.mjs');
console.log(JSON.stringify({first:values.includes(first),second:values.includes(second),metadata:values.includes('fixture-account')||values.includes('metadata-expiry'),denied:audit.denied>0}));
files.dispose(); writer.close();
`,
  )
  const child = Bun.spawn(
    ["node", path.join(root, "driver.mjs"), JSON.stringify(roots), new URL(fixture("gcloud.sql")).pathname],
    { stdout: "pipe", stderr: "pipe" },
  )
  const output = await new Response(child.stdout).text()
  const errors = await new Response(child.stderr).text()
  expect(await child.exited, errors).toBe(0)
  expect(JSON.parse(output)).toEqual({ first: true, second: true, metadata: false, denied: true })
})

// Integration on production Node; audit real filesystem calls, never substitute file data.
async function nodeCollector(root: string, roots: ProtectedFiles.ProtectedRoots, source: string) {
  const bundle = await Bun.build({ entrypoints: [path.join(import.meta.dir, "secret-files.ts")], target: "node", format: "esm" })
  expect(bundle.success).toBe(true)
  await writeFile(path.join(root, "collector.mjs"), await bundle.outputs[0].text())
  await writeFile(path.join(root, "driver.mjs"), source)
  const child = Bun.spawn(["node", path.join(root, "driver.mjs"), JSON.stringify(roots)], { stdout: "pipe", stderr: "pipe" })
  const [output, errors, exit] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited])
  expect(exit, errors).toBe(0)
  return JSON.parse(output)
}

test("realistic home collection never visits unrelated deep directories", async () => {
  const { root, roots } = await setup()
  for (const directory of ["Documents/unrelated/deep/tree", "Library/Unrelated/deep/tree", "Library/Keychains", ".aws", ".docker", ".kube"])
    await mkdir(path.join(roots.home, directory), { recursive: true })
  await copyFile(fixture("aws-credentials.ini"), path.join(roots.home, ".aws", "credentials"))
  await copyFile(fixture("docker.json"), path.join(roots.home, ".docker", "config.json"))
  await copyFile(fixture("kube.yaml"), path.join(roots.home, ".kube", "config"))
  await copyFile(fixture("kube-eks.yaml"), path.join(roots.home, ".kube", "eks"))
  roots.pathVariables = { KUBECONFIG: [path.join(roots.home, ".kube", "config"), path.join(roots.home, ".kube", "eks")].join(path.delimiter) }
  await writeFile(path.join(roots.home, "Library/Keychains", "login.keychain-db"), "fixture-encrypted-keychain")
  await writeFile(path.join(root, "audit.mjs"), `
import fs from 'node:fs/promises';export const visited=[];
export const stat=async (...args)=>{visited.push(String(args[0]));return fs.stat(...args)};
export const readdir=async (...args)=>{visited.push(String(args[0]));return fs.readdir(...args)};
export const readFile=fs.readFile,realpath=fs.realpath,readlink=fs.readlink;
`)
  expect(await nodeCollector(root, roots, `
import {registerHooks} from 'node:module';
registerHooks({resolve(name,context,next){return next(name==='node:fs/promises'&&context.parentURL?.endsWith('/collector.mjs')?new URL('./audit.mjs',import.meta.url).href:name,context)}});
const {createSecretFiles}=await import('./collector.mjs');const roots=JSON.parse(process.argv[2]);
const files=createSecretFiles(roots);await files.refresh();await files.refresh();
const {visited}=await import('./audit.mjs');const values=files.values().map(v=>Buffer.from(v).toString());
console.log(JSON.stringify({unrelatedCalls:visited.filter(p=>p.includes('/Documents')||p.includes('/Library/Unrelated')).length,keychain:values.includes('fixture-encrypted-keychain'),aws:values.includes('fixture-secret-key'),kube:values.includes('fixture-kube-token')}));files.dispose();
`)).toEqual({ unrelatedCalls: 0, keychain: true, aws: true, kube: true })
})

test("outside protected files are tracked without scanning a realistic home", async () => {
  const { root, roots } = await setup()
  for (const directory of ["Documents/unrelated/deep/tree", "Library/Keychains", ".aws", "work/other-project/src/deep"])
    await mkdir(path.join(roots.home, directory), { recursive: true })
  await copyFile(fixture("aws-credentials.ini"), path.join(roots.home, ".aws", "credentials"))
  const other = path.join(roots.home, "work", "other-project", ".env")
  await writeFile(other, "API_KEY=fixture-other-project-token\nPORT=3000\n")
  const file = ProtectedFiles.match({ path: other, roots })
  expect(file?.profile).toBe("env")
  await writeFile(path.join(root, "audit.mjs"), `
import fs from 'node:fs/promises';export const stats=[],reads=[];
export const stat=async (...args)=>{stats.push(String(args[0]));return fs.stat(...args)};
export const readdir=async (...args)=>{reads.push(String(args[0]));return fs.readdir(...args)};
export const readFile=fs.readFile,realpath=fs.realpath,readlink=fs.readlink;
`)
  expect(await nodeCollector(root, roots, `
import {registerHooks} from 'node:module';
registerHooks({resolve(name,context,next){return next(name==='node:fs/promises'&&context.parentURL?.endsWith('/collector.mjs')?new URL('./audit.mjs',import.meta.url).href:name,context)}});
const {createSecretFiles}=await import('./collector.mjs');const roots=JSON.parse(process.argv[2]);const file=${JSON.stringify(file)};
const files=createSecretFiles(roots);const has=()=>files.values().some(v=>Buffer.from(v).toString()==='fixture-other-project-token');
await files.refresh();const before=has();files.track(file);await files.refresh();await files.refresh();
const {stats,reads}=await import('./audit.mjs');const under=(list,part)=>list.filter(p=>p.includes(part)).length;
console.log(JSON.stringify({before,after:has(),aws:files.values().some(v=>Buffer.from(v).toString()==='fixture-secret-key'),unrelatedCalls:under(stats,'/Documents')+under(reads,'/Documents')+under(stats,'/other-project/src')+under(reads,'/work'),trackedStats:stats.filter(p=>p===file.path).length}));files.dispose();
`)).toEqual({ before: false, after: true, aws: true, unrelatedCalls: 0, trackedStats: 2 })
})

test("Node collection includes protected files below dot directories", async () => {
  const { root, roots } = await setup()
  await mkdir(path.join(roots.project, ".devcontainer"))
  await writeFile(path.join(roots.project, ".devcontainer", ".env"), "KEY=fixture-dot-directory-token\n")
  expect(await nodeCollector(root, roots, `
import {createSecretFiles} from './collector.mjs';
const files=createSecretFiles(JSON.parse(process.argv[2]));await files.refresh();
console.log(JSON.stringify({captured:files.values().some(v=>Buffer.from(v).toString()==='fixture-dot-directory-token')}));files.dispose();
`)).toEqual({ captured: true })
})

// Every tool call and shell output chunk refreshes; a later refresh of an unchanged project stats, it does not re-resolve each entry.
test("later refreshes of an unchanged project resolve no entry again and still see in-place edits", async () => {
  const { root, roots } = await setup()
  for (const directory of ["src/a", "src/b", "docs"]) {
    await mkdir(path.join(roots.project, directory), { recursive: true })
    for (let index = 0; index < 5; index++) await writeFile(path.join(roots.project, directory, `file${index}.ts`), "export {}\n")
  }
  await writeFile(path.join(roots.project, "src", ".env"), "KEY=fixture-unchanged-before\n")
  await writeFile(path.join(root, "audit.mjs"), `
import fs from 'node:fs/promises';let resolved=0;export const count=()=>resolved,reset=()=>{resolved=0};
export const realpath=async (...args)=>{resolved++;return fs.realpath(...args)};
export const stat=fs.stat,readdir=fs.readdir,readFile=fs.readFile,readlink=fs.readlink;
`)
  expect(await nodeCollector(root, roots, `
import fs from 'node:fs/promises';import path from 'node:path';import {registerHooks} from 'node:module';
registerHooks({resolve(name,context,next){return next(name==='node:fs/promises'&&context.parentURL?.endsWith('/collector.mjs')?new URL('./audit.mjs',import.meta.url).href:name,context)}});
const roots=JSON.parse(process.argv[2]);const {createSecretFiles}=await import('./collector.mjs');const audit=await import('./audit.mjs');
const files=createSecretFiles(roots);await files.refresh();const first=audit.count();audit.reset();await files.refresh();const later=audit.count();
await fs.writeFile(path.join(roots.project,'src','.env'),'KEY=fixture-unchanged-after\\n');await files.refresh();
console.log(JSON.stringify({first:first>0,later,edited:files.values().some(v=>Buffer.from(v).toString()==='fixture-unchanged-after')}));files.dispose();
`)).toEqual({ first: true, later: 0, edited: true })
})

// Design §10 SPEC5-04: a link whose literal target (readlink, hop by hop) leaves every source is never walked, resolved or
// read — e.g. a workspace link into the app's own fenced credential stores; links that stay inside a source still alias.
// Files registered later (a command or the read tool named them) keep the same boundary; real files outside still register.
// A link a command names (spec v6 BR-05) registers the list file it literally points to; its walk reads no hop outside the
// sources unless that hop is a list file, so a link into a store costs nothing, and an unreadable listed target one readlink.
test("links whose literal target leaves every source are not followed, also through several hops", async () => {
  const { root, roots } = await setup()
  const outside = path.join(root, "outside")
  await mkdir(outside)
  await writeFile(path.join(outside, "store.json"), "{}")
  await writeFile(path.join(outside, "far.json"), "{}")
  await symlink(path.join(outside, "store.json"), path.join(roots.project, "link-store"))
  await symlink(path.join(roots.project, "hop-b"), path.join(roots.project, "hop-a"))
  await symlink(path.join(outside, "far.json"), path.join(roots.project, "hop-b"))
  await mkdir(path.join(roots.project, "data"))
  await writeFile(path.join(roots.project, "data", "env.txt"), "API_KEY=fixture-chain-token\n")
  await symlink(path.join(roots.project, "data", "env.txt"), path.join(roots.project, "hop-c"))
  await symlink(path.join(roots.project, "hop-c"), path.join(roots.project, ".env.chain"))
  await writeFile(path.join(outside, "linked.env"), "API_KEY=fixture-linked-token\n")
  await symlink(path.join(outside, "linked.env"), path.join(roots.project, ".env.link"))
  await mkdir(path.join(root, "other"))
  await writeFile(path.join(root, "other", ".env"), "API_KEY=fixture-registered-token\n")
  const registered = [path.join(roots.project, ".env.link"), path.join(root, "other", ".env")]
  await mkdir(path.join(root, "linked-project"))
  await writeFile(path.join(root, "linked-project", ".env"), "API_KEY=fixture-link-target-token\n")
  await symlink(path.join(root, "linked-project", ".env"), path.join(roots.project, "link-other-env"))
  const locked = path.join(outside, "locked")
  await mkdir(locked)
  await writeFile(path.join(locked, ".env"), "API_KEY=fixture-locked-token\n")
  await symlink(path.join(locked, ".env"), path.join(roots.project, "link-locked-env"))
  await chmod(locked, 0)
  const named = ["link-store", "link-locked-env", "link-other-env"].map((name) => path.join(roots.project, name))
  const followed = [path.join(roots.project, "link-store"), path.join(roots.project, "hop-a"), path.join(roots.project, "hop-b"), registered[0]]
  await writeFile(path.join(root, "audit.mjs"), `
import fs from 'node:fs/promises';export const touched=[];
const followed=${JSON.stringify(followed)},outside=${JSON.stringify(outside + path.sep)};
const audit=(name,run)=>async (...args)=>{const file=String(args[0]);if(followed.includes(file)||file.startsWith(outside))touched.push(name+' '+file);return run(...args)};
export const stat=audit('stat',fs.stat),realpath=audit('realpath',fs.realpath),readFile=audit('readFile',fs.readFile),readdir=fs.readdir;
export const readlink=async (...args)=>{const file=String(args[0]);if(file.startsWith(outside))touched.push('readlink '+file);return fs.readlink(...args)};
`)
  const result = await nodeCollector(root, roots, `
import {registerHooks} from 'node:module';
registerHooks({resolve(name,context,next){return next(name==='node:fs/promises'&&context.parentURL?.endsWith('/collector.mjs')?new URL('./audit.mjs',import.meta.url).href:name,context)}});
const {createSecretFiles,resolveProtectedFile}=await import('./collector.mjs');const audit=await import('./audit.mjs');
const roots=JSON.parse(process.argv[2]),files=createSecretFiles(roots);await files.refresh();
for(const file of ${JSON.stringify(registered)})files.track(await resolveProtectedFile(file,roots));
for(const file of ${JSON.stringify(named)})await files.trackLink(file);
await files.refresh();await files.refresh();
const has=(token)=>files.values().some(v=>Buffer.from(v).toString()===token);
console.log(JSON.stringify({touched:audit.touched,chain:has('fixture-chain-token'),linked:has('fixture-linked-token'),registered:has('fixture-registered-token'),linkTarget:has('fixture-link-target-token'),locked:has('fixture-locked-token')}));files.dispose();
`).finally(() => chmod(locked, 0o700))
  expect(result).toEqual({ touched: [`readlink ${path.join(locked, ".env")}`], chain: true, linked: false, registered: true, linkTarget: true, locked: false })
})

// Design §10 SPEC5-04 with the fence's own credential stores (credentialLayout().fence, the list C1 is planned from): HOME is a
// source root, and in production the stores live under it, so a link into a store must never count as inside a source.
test("links into the app's credential stores under HOME are never followed", async () => {
  const { root, roots } = await setup()
  const { credentialLayout } = await import("../host/main/codepuppy-secret-files")
  const userData = path.join(roots.home, "Library", "Application Support", "Code Puppy")
  const stores = credentialLayout({ userDataPath: userData }).fence
  await mkdir(userData, { recursive: true })
  const auth = path.join(userData, "credentials", "auth.json")
  await mkdir(path.dirname(auth), { recursive: true })
  await writeFile(auth, "{}")
  await mkdir(path.join(roots.home, "links"))
  await symlink(auth, path.join(roots.project, "link-auth"))
  await symlink(auth, path.join(roots.home, "links", "auth"))
  await symlink(path.join(roots.home, "links", "auth"), path.join(roots.project, "hop-auth"))
  await symlink(userData, path.join(roots.project, "link-userdata"))
  const followed = ["link-auth", "hop-auth", "link-userdata"].map((name) => path.join(roots.project, name))
  await writeFile(path.join(root, "audit.mjs"), `
import fs from 'node:fs/promises';export const touched=[];
const followed=${JSON.stringify(followed)},store=${JSON.stringify(userData + path.sep)};
const audit=(name,run)=>async (...args)=>{const file=String(args[0]);if(followed.includes(file)||file.startsWith(store))touched.push(name+' '+file);return run(...args)};
export const stat=audit('stat',fs.stat),realpath=audit('realpath',fs.realpath),readFile=audit('readFile',fs.readFile),readdir=audit('readdir',fs.readdir);
// Reading a workspace link itself is the literal walk; reading anything inside the store is a touch.
export const readlink=async (...args)=>{const file=String(args[0]);if(file.startsWith(store))touched.push('readlink '+file);return fs.readlink(...args)};
`)
  expect(await nodeCollector(root, roots, `
import {registerHooks} from 'node:module';
registerHooks({resolve(name,context,next){return next(name==='node:fs/promises'&&context.parentURL?.endsWith('/collector.mjs')?new URL('./audit.mjs',import.meta.url).href:name,context)}});
const {createSecretFiles}=await import('./collector.mjs');const audit=await import('./audit.mjs');
const files=createSecretFiles(JSON.parse(process.argv[2]),${JSON.stringify(stores)});
// I-54: a shell command naming the workspace links registers what they literally point to (SecretMask.command -> trackLink).
for(const link of ${JSON.stringify(followed)})await files.trackLink(link);
await files.refresh();await files.refresh();
console.log(JSON.stringify({touched:audit.touched}));files.dispose();
`)).toEqual({ touched: [] })
})

test("refresh arriving during capture waits for a fresh generation", async () => {
  const { root, roots } = await setup()
  const target = path.join(root, "external", "adc.json")
  await mkdir(path.dirname(target))
  const document = await Bun.file(fixture("gcp.json")).json()
  await writeFile(target, JSON.stringify({ ...document, refresh_token: "fixture-before-refresh" }))
  roots.pathVariables = { GOOGLE_APPLICATION_CREDENTIALS: target }
  await writeFile(path.join(root, "audit.mjs"), `
import fs from 'node:fs/promises';
let release,ready;export const blocked=new Promise(r=>ready=r);const resumed=new Promise(r=>release=r);export const resume=()=>release();let first=true;
export const readFile=async (...args)=>{const bytes=await fs.readFile(...args);if(first&&String(args[0]).endsWith('/adc.json')){first=false;ready();await resumed}return bytes};
export const stat=fs.stat,readdir=fs.readdir,realpath=fs.realpath,readlink=fs.readlink;
`)
  expect(await nodeCollector(root, roots, `
import fs from 'node:fs/promises';import path from 'node:path';import {registerHooks} from 'node:module';
registerHooks({resolve(name,context,next){return next(name==='node:fs/promises'&&context.parentURL?.endsWith('/collector.mjs')?new URL('./audit.mjs',import.meta.url).href:name,context)}});
const roots=JSON.parse(process.argv[2]);const {createSecretFiles}=await import('./collector.mjs');const audit=await import('./audit.mjs');
const files=createSecretFiles(roots);const first=files.refresh();await audit.blocked;
const target=roots.pathVariables.GOOGLE_APPLICATION_CREDENTIALS;const document=JSON.parse(await fs.readFile(target,'utf8'));document.refresh_token='fixture-after-refresh';await fs.writeFile(target,JSON.stringify(document));const second=files.refresh();audit.resume();await Promise.all([first,second]);
console.log(JSON.stringify({fresh:files.values().some(v=>Buffer.from(v).toString()==='fixture-after-refresh')}));files.dispose();
`)).toEqual({ fresh: true })
})

// Someone who opens HOME as a project has the folders of the web views below it: what a page keeps is no secret of theirs to look for.
test("what the web views keep is not walked when HOME is the project", async () => {
  const { roots } = await setup()
  const { storesBesideMask } = await import("../host/main/codepuppy-secret-files")
  const own = randomUUID()
  const kept = new Map<string, string>()
  const put = async (file: string, value: string) => {
    await mkdir(path.dirname(file), { recursive: true })
    await writeFile(file, await env(value))
  }
  await put(path.join(roots.home, "work", ".env"), own)
  for (const [data, application] of [
    ["com.tide.codepuppy.native", "com.tide.codepuppy"],
    ["com.tide.codepuppy.native.beta", "com.tide.codepuppy.beta"],
    ["com.tide.codepuppy", "com.tide.codepuppy"],
  ]) {
    const userData = path.join(roots.appData, data)
    const partition = path.join(userData, "Partitions", "wallet-epoch-1", ".env")
    const storage = path.join(roots.localAppData, "WebKit", application, "WebsiteDataStore", ".env")
    const other = path.join(roots.localAppData, "WebKit", "com.example.other", ".env")
    for (const file of [partition, storage, other]) await put(file, kept.get(file) ?? kept.set(file, randomUUID()).get(file)!)
    const files = createSecretFiles({ ...roots, project: roots.home, directory: roots.home }, storesBesideMask(userData))
    await files.refresh()
    expect([own, kept.get(other)!].map((value) => contains(files, value))).toEqual([true, true])
    expect([partition, storage].map((file) => contains(files, kept.get(file)!)), data).toEqual([false, false])
    files.dispose()
  }
})

test("encrypted stores retain only the latest bytes at each path", async () => {
  const { roots, files } = await setup()
  const keychain = path.join(roots.home, "Library", "Keychains", "login.keychain-db")
  await mkdir(path.dirname(keychain), { recursive: true })
  await writeFile(keychain, "fixture-encrypted-before")
  await writeFile(path.join(roots.project, ".env"), await env("fixture-env-before"))
  await files.refresh()
  const previous = files.values().find((value) => Buffer.from(value).toString() === "fixture-encrypted-before")!
  await writeFile(keychain, "fixture-encrypted-after")
  await writeFile(path.join(roots.project, ".env"), await env("fixture-env-after"))
  await files.refresh()
  expect(contains(files, "fixture-encrypted-before")).toBe(false)
  expect(contains(files, "fixture-encrypted-after")).toBe(true)
  expect(contains(files, "fixture-env-before") && contains(files, "fixture-env-after")).toBe(true)
  expect(previous.every((byte) => byte === 0)).toBe(true)
  const snapshot = files.values()
  await files.refresh()
  expect(files.values()).toBe(snapshot)
})

// Spec v7 BR-03 (design v3.6 §4.3.2): the values the app registered, read from the engine process's credential table.
const registered = (values: Record<string, string>) =>
  publishCodePuppyCredentials(Object.fromEntries(Object.entries(values).map(([name, value]) => [`/u/data/codepuppy-secrets/${name}`, { value, use: { kind: "inline" as const } }])))

test("registered credential values join collection with the env credential units, however short", async () => {
  const { files } = await setup()
  const key = randomUUID()
  registered({ BYOK_KEY: `${key}\n`, MULTI: "first-line\nsecond-line", DSN: "postgres://app:p%40ss@db/x", SHORT: "x" })
  await files.refresh()
  for (const value of [key, "first-line\nsecond-line", "first-line", "second-line", "postgres://app:p%40ss@db/x", "p%40ss", "p@ss", "x"])
    expect([value, contains(files, value)]).toEqual([value, true])
  expect(contains(files, `${key}\n`)).toBe(false)
  files.dispose()
})

test("a value registered after collection began counts from the next refresh and stays once it leaves the table", async () => {
  const { files } = await setup()
  const late = randomUUID()
  await files.refresh()
  expect(contains(files, late)).toBe(false)
  registered({ LATE: late })
  await files.refresh()
  expect(contains(files, late)).toBe(true)
  registered({})
  await files.refresh()
  expect(contains(files, late)).toBe(true)
  files.dispose()
})

test("a credential table this bundle cannot parse rejects the refresh", async () => {
  const { files } = await setup()
  ;(globalThis as Record<symbol, unknown>)[Symbol.for("codepuppy.credentials")] = { relative: { value: "x", use: { kind: "inline" } } }
  await expect(files.refresh()).rejects.toThrow(/^Code Puppy credentials: /)
  registered({})
  await files.refresh()
  files.dispose()
})

// DESIGN-v033 §4.11.1 (#1943): a path no process can read is unavailable, not a masking failure. Red if ENOTDIR,
// ENAMETOOLONG or ELOOP on a tracked protected path rejects the refresh (every later output in the Location is then
// hidden), if the unavailability is not recorded, or if the record carries the path.
test("#1943 a tracked protected path no process can read is unavailable, recorded once without its path", async () => {
  const { roots } = await setup()
  const diagnostics: Record<string, unknown>[] = []
  const files = createSecretFiles(roots, [], (diagnostic) => void diagnostics.push(diagnostic))
  await writeFile(path.join(roots.project, "notes.txt"), "not a directory")
  await symlink("loop", path.join(roots.project, "loop"))
  for (const file of [
    path.join(roots.project, "notes.txt", ".env"),
    path.join(roots.project, "x".repeat(300), ".env"),
    path.join(roots.project, "loop", ".env"),
  ])
    files.track(ProtectedFiles.match({ path: file, roots })!)
  await files.refresh()
  await files.refresh()
  expect(diagnostics.map((diagnostic) => diagnostic.errorCode).toSorted()).toEqual(["ELOOP", "ENAMETOOLONG", "ENOTDIR"])
  for (const diagnostic of diagnostics)
    expect(diagnostic).toEqual({ event: "secret-mask.failed", phase: "scan", errorCode: diagnostic.errorCode, sourceKind: "env", outcome: "file-unavailable" })
  expect(JSON.stringify(diagnostics)).not.toContain(roots.project)
  files.dispose()
})

// DESIGN-v033 §4.11.1 (#1943): the read-only credential store connection waits out a brief write lock (250 ms busy
// timeout). #1994 (DESIGN-desktop-sole-authority-and-ux §4.4.2 point 3): a lock held longer defers the store — the refresh
// completes, its earlier values stay, one `file-deferred` record per version — and the store is opened again at the next
// refresh even though its stat never changed, so a busy store is never cached as failed. Runs on production Node SQLite.
test("#1994 a read-only SQLite store waits out a brief lock; a long lock defers it and the next refresh reopens it", async () => {
  const { root, roots } = await setup()
  const bundle = await Bun.build({
    entrypoints: [path.join(import.meta.dir, "secret-files.ts"), path.join(import.meta.dir, "secret-diagnostics.ts")],
    target: "node",
    format: "esm",
  })
  expect(bundle.success).toBe(true)
  for (const output of bundle.outputs) await writeFile(path.join(root, path.basename(output.path)), await output.text())
  await writeFile(
    path.join(root, "driver.mjs"),
    `
import { DatabaseSync } from 'node:sqlite';
import { spawn } from 'node:child_process';
import { mkdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { createSecretFiles } from './secret-files.js';
import { secretMaskDiagnostic } from './secret-diagnostics.js';
const roots = JSON.parse(process.argv[2]);
const directory = join(roots.home, '.config', 'gcloud'); mkdirSync(directory, {recursive:true});
const database = join(directory, 'access_tokens.db');
const writer = new DatabaseSync(database);
writer.exec(readFileSync(process.argv[3], 'utf8'));
writer.prepare('INSERT INTO access_tokens(account_id,access_token,token_expiry) VALUES (?,?,?)').run('fixture-account', 'fixture-early-sql-token', 'metadata-expiry');
writer.close();
// Held for ms, or until release() when no time is given: then the reads that have to meet the lock decide how long it lasts.
const lock = async (ms, write = true) => {
  const child = spawn(process.execPath, ['--no-warnings', '-e', "const {DatabaseSync}=require('node:sqlite');const d=new DatabaseSync(process.argv[1]);const w=process.argv[3]==='1';d.exec('BEGIN EXCLUSIVE');if(w)d.exec(\\"UPDATE access_tokens SET access_token='fixture-locked-sql-token'\\");console.log('locked');const end=()=>{d.exec(w?'COMMIT':'ROLLBACK');d.close();process.exit(0)};if(process.argv[2])setTimeout(end,Number(process.argv[2]));else process.stdin.on('end',end).resume()", database, ms === undefined ? '' : String(ms), write ? '1' : '0'], { stdio: ['pipe', 'pipe', 'inherit'] });
  const exited = new Promise((resolve) => child.on('exit', resolve));
  await new Promise((resolve) => child.stdout.once('data', resolve));
  return { exited, release: () => child.stdin.end() };
};
const diagnostics = [];
const files = createSecretFiles(roots, [], (diagnostic) => diagnostics.push(diagnostic));
const values = () => files.values().map((value) => Buffer.from(value).toString());
let held = await lock(120); await files.refresh(); await held.exited;
// The value the brief lock committed: the read waited for it instead of failing at once.
const brief = values().includes('fixture-locked-sql-token');
// A committed change first, so the next refresh sees a new store version and really opens the database again.
const changed = new DatabaseSync(database); changed.exec("UPDATE access_tokens SET access_token='fixture-second-sql-token'"); changed.close();
// A writer that holds the store without changing it: the stat stays the same before, during and after.
held = await lock(undefined, false);
const during = [await files.refresh(), await files.refresh()];
const kept = values().includes('fixture-locked-sql-token') && !values().includes('fixture-second-sql-token');
held.release(); await held.exited;
const after = await files.refresh();
console.log(JSON.stringify({ brief, during, kept, diagnostics, after, second: values().includes('fixture-second-sql-token') }));
files.dispose();
`,
  )
  const child = Bun.spawn(
    ["node", "--no-warnings", path.join(root, "driver.mjs"), JSON.stringify(roots), new URL(fixture("gcloud.sql")).pathname],
    { stdout: "pipe", stderr: "pipe" },
  )
  const [output, errors, exit] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited])
  expect(exit, errors).toBe(0)
  expect(JSON.parse(output)).toEqual({
    brief: true,
    during: [{ deferred: true }, { deferred: true }],
    kept: true,
    diagnostics: [{ event: "secret-mask.failed", phase: "refresh", errorCode: "SQLITE_BUSY", sourceKind: "gcp-access-tokens", outcome: "file-deferred" }],
    after: { deferred: false },
    second: true,
  })
}, 120_000)

// #1994 (DESIGN-desktop-sole-authority-and-ux §4.4.2): one protected file's failure is that file's, never the whole scan's.
// Red today: the execution host's typed failure reaches `unreadableCode` wrapped in a FiberFailure (UNKNOWN), a `.DS_Store`
// under ~/.ssh fails the private-key decode, an unparseable browser store fails its SQLite open — each rejecting every refresh.
const HOST = Symbol.for("codepuppy.execution.host")
function installFailingHost(failures: ReadonlyMap<string, unknown>, reads: string[] = []) {
  ;(globalThis as Record<symbol, unknown>)[HOST] = {
    files: () => ({
      read: (file: string) => {
        reads.push(file)
        return failures.has(file)
          ? Effect.fail(failures.get(file))
          : Effect.promise(async () => ({ info: { type: "file", size: 0, mtimeMs: 0 }, bytes: new Uint8Array(await readFile(file)) }))
      },
    }),
  }
  return () => void delete (globalThis as Record<symbol, unknown>)[HOST]
}

test("#1994 the execution host's EPERM and NotFound are unavailable files, and the scan completes", async () => {
  const { roots } = await setup()
  const diagnostics: Record<string, unknown>[] = []
  const files = createSecretFiles(roots, [], (diagnostic) => void diagnostics.push(diagnostic))
  const readable = randomUUID()
  await writeFile(path.join(roots.project, ".env"), await env(readable))
  for (const directory of ["denied", "vanished"]) {
    await mkdir(path.join(roots.project, directory))
    await writeFile(path.join(roots.project, directory, ".env"), await env(randomUUID()))
  }
  const restore = installFailingHost(new Map<string, unknown>([
    [path.join(roots.project, "denied", ".env"), { _tag: "Environment.Failed", path: "denied", cause: { code: "EPERM" } }],
    [path.join(roots.project, "vanished", ".env"), { _tag: "Environment.NotFound", path: "vanished" }],
  ]))
  try {
    await files.refresh()
  } finally { restore() }
  expect(contains(files, readable)).toBe(true)
  expect(diagnostics.map((diagnostic) => diagnostic.errorCode).toSorted()).toEqual(["ENOENT", "EPERM"])
  for (const diagnostic of diagnostics) expect(diagnostic).toMatchObject({ phase: "refresh", sourceKind: "env", outcome: "file-unavailable" })
  files.dispose()
})

test("#1994 metadata is not collected, a binary key is kept as bytes, and browser stores are never opened", async () => {
  const { roots, files } = await setup()
  const ssh = path.join(roots.home, ".ssh")
  await mkdir(ssh)
  const metadata = Buffer.from([0x00, 0x00, 0x00, 0x01, 0x42, 0x75, 0x64, 0x31, 0xff, 0xfe, 0x10])
  const binary = Buffer.from([0x30, 0x82, 0x04, 0xa4, 0xff, 0xfe, 0x00, 0x01, 0x80, 0x7f])
  await writeFile(path.join(ssh, ".DS_Store"), metadata)
  await writeFile(path.join(ssh, "id_binary"), binary)
  await writeFile(path.join(ssh, "id_ed25519"), "-----BEGIN OPENSSH PRIVATE KEY-----\nfixturePemBodyLine\n-----END OPENSSH PRIVATE KEY-----\n")
  const chrome = path.join(roots.appData, "Google", "Chrome", "Default")
  const firefox = path.join(roots.appData, "Firefox", "Profiles", "fixture.default")
  await mkdir(chrome, { recursive: true })
  await mkdir(firefox, { recursive: true })
  // Not databases at all: opening either would fail the refresh.
  await writeFile(path.join(chrome, "Cookies"), "fixture: not a database")
  await writeFile(path.join(chrome, "Login Data"), "fixture: not a database")
  await writeFile(path.join(firefox, "key4.db"), "fixture-key4-store-bytes")
  await files.refresh()
  const values = files.values().map((value) => Buffer.from(value))
  expect(values.some((value) => value.equals(binary))).toBe(true)
  expect(contains(files, "fixturePemBodyLine")).toBe(true)
  expect(values.some((value) => value.equals(metadata))).toBe(false)
  expect(contains(files, "fixture-key4-store-bytes")).toBe(false)
  files.dispose()
})

test("#1994 a file that does not decode is read and reported once per version, uncovered until its next version", async () => {
  const { roots } = await setup()
  const reads: string[] = []
  const diagnostics: Record<string, unknown>[] = []
  const restore = installFailingHost(new Map(), reads)
  const files = createSecretFiles(roots, [], (diagnostic) => void diagnostics.push(diagnostic))
  try {
    const good = randomUUID()
    await writeFile(path.join(roots.project, ".env"), await env(good))
    await mkdir(path.join(roots.project, "bad"))
    const bad = path.join(roots.project, "bad", ".env")
    await writeFile(bad, Buffer.from([0x41, 0x5f, 0x54, 0x4f, 0x4b, 0x45, 0x4e, 0x3d, 0xff, 0xfe, 0x0a]))
    // Every other file is still collected; this one's coverage stays unknown at every refresh of this version.
    expect((await files.refresh()).uncovered).toBeDefined()
    expect(contains(files, good)).toBe(true)
    expect((await files.refresh()).uncovered).toBeDefined()
    expect((await files.refresh()).uncovered).toBeDefined()
    expect(reads.filter((file) => file === bad)).toHaveLength(1)
    expect(diagnostics).toEqual([{ event: "secret-mask.failed", phase: "refresh", errorCode: "UTF8", sourceKind: "env", outcome: "file-uncovered" }])
    const fixed = randomUUID()
    await writeFile(bad, await env(fixed))
    expect((await files.refresh()).uncovered).toBeUndefined()
    expect(contains(files, fixed)).toBe(true)
    expect(reads.filter((file) => file === bad)).toHaveLength(2)
  } finally {
    restore()
    files.dispose()
  }
})

// #1994 R1: a read that fails for I/O is not remembered for the file's version. Red before R1: the second refresh skipped
// the file (same stat) and reported it covered, so its secret was never collected.
test("#1994 R1 a read that fails for I/O is retried at the next refresh and reported once per version and error class", async () => {
  const { roots } = await setup()
  const reads: string[] = []
  const diagnostics: Record<string, unknown>[] = []
  const target = path.join(roots.project, ".env")
  const secret = randomUUID()
  await writeFile(target, await env(secret))
  const failures = new Map<string, unknown>([[target, { _tag: "Environment.Failed", path: ".env", cause: { code: "EIO" } }]])
  const restore = installFailingHost(failures, reads)
  const files = createSecretFiles(roots, [], (diagnostic) => void diagnostics.push(diagnostic))
  try {
    expect((await files.refresh()).uncovered).toBeDefined()
    expect((await files.refresh()).uncovered).toBeDefined()
    expect(contains(files, secret)).toBe(false)
    expect(reads.filter((file) => file === target)).toHaveLength(2)
    expect(diagnostics).toEqual([{ event: "secret-mask.failed", phase: "refresh", errorCode: "IO_OTHER", sourceKind: "env", outcome: "file-uncovered" }])
    failures.clear()
    expect((await files.refresh()).uncovered).toBeUndefined()
    expect(contains(files, secret)).toBe(true)
  } finally {
    restore()
    files.dispose()
  }
})
