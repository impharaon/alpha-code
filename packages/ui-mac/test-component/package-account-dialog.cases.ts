import { afterEach, expect, mock, test } from "bun:test"
import { transformAsync } from "@babel/core"
import presetTypescript from "@babel/preset-typescript"
import presetSolid from "babel-preset-solid"
import { GlobalRegistrator } from "@happy-dom/global-registrator"
import type { PackageActionResultV1, PackageAuthorizationItemV1 } from "../src/shared/package-admission"
GlobalRegistrator.register()
const solid = await import("solid-js/dist/solid.js")
mock.module("solid-js", () => solid)
const web = await import("solid-js/web/dist/web.js")
mock.module("solid-js/web", () => web)
Bun.plugin({ name: "package-account-dialog-dom", setup(builder) {
  builder.onLoad({ filter: /packages\/ui-mac\/src\/.*\.tsx$/ }, async args => {
    const transformed = await transformAsync(await Bun.file(args.path).text(), { filename: args.path, presets: [[presetSolid, { generate: "dom", hydratable: false }], [presetTypescript, { allExtensions: true, isTSX: true, onlyRemoveTypeImports: true }]] })
    return { contents: transformed?.code ?? "", loader: "js" }
  })
} })
const { PackageAccountDialog, PackageApiKeyDialog, PackageOAuthDialog } = await import("../src/renderer/extensions/package-account-dialog")
const { setLocale } = await import("../src/renderer/i18n")
setLocale("zh")
const disposers: (() => void)[] = []
afterEach(() => { while (disposers.length) disposers.pop()!(); document.body.innerHTML = "" })
const flush = async () => { for (let n=0;n<8;n++) await Bun.sleep(0) }
const field = (id: string, componentId = "mcp_docs"): PackageAuthorizationItemV1 => ({ kind: "secret", componentId, prerequisiteId: id, serviceName: "docs", label: id, saved: false })
function mount(items: PackageAuthorizationItemV1[], needId = "FIRST", result: PackageActionResultV1 = { ok: true }) {
  const reads: string[] = []
  const writes: unknown[] = []
  let closed = 0
  Object.assign(window, { api: { ext: { onHubViewChanged: () => () => {}, packageAuthorization: async (id: string) => { reads.push(id); return { ok: true, packageId: id, items } } } } })
  const host=document.createElement("div");document.body.append(host)
  disposers.push(web.render(()=>solid.createComponent(PackageAccountDialog,{packageId:"main-package",source:undefined,label:"Docs",needId,save:async(input:unknown)=>{writes.push(input);return result},onClose:()=>{closed++},onSaved:()=>{}}),host))
  return { reads, writes, closed:()=>closed }
}
test("BC4 shared password dialog re-reads package needs, keeps fields optional, and submits only nonempty values",async()=>{
 const h=mount([field("FIRST"),field("SECOND"),field("OTHER","other_component")]);await flush()
 expect(h.reads).toEqual(["main-package"])
 const inputs=Array.from(document.querySelectorAll<HTMLInputElement>('input[type="password"]'))
 expect(inputs).toHaveLength(3)
 expect(inputs.map(input=>input.closest("label")?.textContent?.trim())).toEqual(["FIRST","SECOND","OTHER"])
 for(const input of inputs){expect(input.required).toBe(false);expect(input.autocomplete).toBe("off")}
 const canary="BC4_DIALOG_PRIVATE_CANARY_398d"
 inputs[0]!.value=canary;inputs[0]!.dispatchEvent(new Event("input",{bubbles:true}))
 inputs[1]!.value="";inputs[1]!.dispatchEvent(new Event("input",{bubbles:true}))
 expect(document.body.innerHTML).not.toContain(canary)
 document.querySelector<HTMLButtonElement>('.a-dialog-footer button')!.click();await flush()
 expect(h.writes).toEqual([{packageId:"main-package",secrets:{FIRST:canary}}])
 expect(h.closed()).toBe(1)
})
test("BC4 a removed need cannot submit a stale token and reports the same package as unavailable",async()=>{
 const h=mount([field("OTHER","other_component")]);await flush()
 expect(document.querySelector('input[type="password"]')).toBeNull()
 expect(document.querySelector('[role="alert"]')?.textContent).toContain("暂时无法读取账户状态")
 document.querySelector<HTMLButtonElement>('.a-dialog-footer button')!.click();await flush()
 expect(h.writes).toEqual([]);expect(h.closed()).toBe(0)
})
test("BC4 account save failure stays in the shared dialog and never displays the submitted value",async()=>{
 const h=mount([field("FIRST")],"FIRST",{ok:false,reason:""});await flush()
 const input=document.querySelector<HTMLInputElement>('input[type="password"]')!
 input.value="BC4_REFUSED_PRIVATE_TOKEN";input.dispatchEvent(new Event("input",{bubbles:true}))
 document.querySelector<HTMLButtonElement>('.a-dialog-footer button')!.click();await flush()
 expect(h.closed()).toBe(0)
 expect(document.querySelector('[role="alert"]')?.textContent).toBe("凭据未能保存，请检查填写内容后重试。")
 expect(document.body.innerHTML).not.toContain(input.value)
})

test("BC4 changing the package target clears the previous input before a different package can save",async()=>{
 const [packageId,setPackageId]=solid.createSignal("first-package")
 const writes:unknown[]=[]
 Object.assign(window,{api:{ext:{onHubViewChanged:()=>()=>{},packageAuthorization:async(id:string)=>({ok:true,packageId:id,items:[field("FIRST")]})}}})
 const host=document.createElement("div");document.body.append(host)
 disposers.push(web.render(()=>solid.createComponent(PackageAccountDialog,{get packageId(){return packageId()},source:undefined,label:"Docs",needId:"FIRST",save:async(input:unknown)=>{writes.push(input);return {ok:true}},onClose:()=>{},onSaved:()=>{}}),host))
 await flush()
 const fieldBefore=document.querySelector<HTMLInputElement>('input[type="password"]')!
 fieldBefore.value="BC4_FIRST_PACKAGE_PRIVATE_TOKEN";fieldBefore.dispatchEvent(new Event("input",{bubbles:true}))
 setPackageId("second-package");await flush()
 expect(document.querySelector<HTMLInputElement>('input[type="password"]')!.value).toBe("")
 document.querySelector<HTMLButtonElement>('.a-dialog-footer button')!.click();await flush()
 expect(writes).toEqual([{packageId:"second-package",secrets:{}}])
 expect(JSON.stringify(writes)).not.toContain("BC4_FIRST_PACKAGE_PRIVATE_TOKEN")
})

// I-15(alpha-code#1726 审查)/ BR-05:令牌窗写明服务的获取位置。官方 MCP 注册表来源的 GitHub 服务器(已验命名空间
// io.github.github)与目录的 GitHub 包一样给「去 GitHub 获取」;其他服务、或只是名字叫 github 的本机包不给(名字不证明来源)。
test("I-15 the official Registry GitHub server's token form links to where GitHub issues the token, like the catalog GitHub packages", async () => {
 const opened: string[] = []
 const show = (packageId: string, source: unknown) => {
  document.body.innerHTML = ""
  Object.assign(window, { api: { openLink: async (url: string) => { opened.push(url) }, ext: { onHubViewChanged: () => () => {}, packageAuthorization: async (id: string) => ({ ok: true, packageId: id, items: [field("TOKEN", "mcp_github")] }) } } })
  const host = document.createElement("div"); document.body.append(host)
  disposers.push(web.render(() => solid.createComponent(PackageAccountDialog, { packageId, source, label: "GitHub", needId: "TOKEN", save: async () => ({ ok: true }), onClose: () => {}, onSaved: () => {} } as never), host))
 }
 const link = () => Array.from(document.querySelectorAll<HTMLButtonElement>("button.codepuppy-ext-link")).find(button => button.textContent === "去 GitHub 获取")
 const github = { kind: "mcp-registry", serverName: "io.github.github/github-mcp-server", version: "2.1.0", publisher: { kind: "github", account: "github" } }
 for (const [packageId, source] of [["mcpreg:github-mcp-server", github], ["package:github", { kind: "catalog" }], ["package:github-official", { kind: "catalog" }]] as const) {
  show(packageId, source); await flush()
  expect([packageId, !!link()]).toEqual([packageId, true])
  link()!.click(); await flush()
 }
 expect(opened).toEqual(Array(3).fill("https://github.com/settings/personal-access-tokens/new"))
 for (const [packageId, source] of [["mcpreg:mcp", { kind: "mcp-registry", serverName: "com.figma.mcp/mcp", version: "1.0.3", publisher: { kind: "domain", domain: "figma.com" } }], ["local:github", { kind: "local-folder", path: "/Users/me/plugins/local" }]] as const) {
  show(packageId, source); await flush()
  expect([packageId, !!link()]).toEqual([packageId, false])
 }
})


test("package service settings preserve false zero empty text and keep sensitive input transient", async () => {
  const base = { kind: "option" as const, componentId: "bundle:langfuse", serviceName: "langfuse", configured: false, required: false, sensitive: false, description: "Source option description" }
  const h = mount([
    { ...base, prerequisiteId: "debug", key: "CC_LANGFUSE_DEBUG", label: "Debug logging", type: "boolean", value: true },
    { ...base, prerequisiteId: "max", key: "CC_LANGFUSE_MAX_CHARS", label: "Max characters", type: "number", value: 20000 },
    { ...base, prerequisiteId: "user", key: "LANGFUSE_USER_ID", label: "User ID", type: "string", value: "default user" },
    { ...base, prerequisiteId: "secret", key: "LANGFUSE_SECRET_KEY", label: "Langfuse Secret Key", type: "string", sensitive: true },
  ], "debug")
  await flush()
  const checkbox = document.querySelector<HTMLInputElement>('input[type="checkbox"]')!
  checkbox.checked = false; checkbox.dispatchEvent(new Event("change", { bubbles: true }))
  const number = document.querySelector<HTMLInputElement>('input[type="number"]')!
  number.value = "0"; number.dispatchEvent(new Event("input", { bubbles: true }))
  const text = document.querySelector<HTMLInputElement>('input[type="text"]')!
  text.value = ""; text.dispatchEvent(new Event("input", { bubbles: true }))
  const secret = document.querySelector<HTMLInputElement>('input[type="password"]')!
  secret.value = "UI_TRANSIENT_TEST_TOKEN"; secret.dispatchEvent(new Event("input", { bubbles: true }))
  expect(document.body.innerHTML).not.toContain("UI_TRANSIENT_TEST_TOKEN")
  expect(document.body.textContent).toContain("Source option description")
  document.querySelector<HTMLButtonElement>('.a-dialog-footer button')!.click(); await flush()
  expect(h.writes).toEqual([{ packageId: "main-package", options: { CC_LANGFUSE_DEBUG: false, CC_LANGFUSE_MAX_CHARS: 0, LANGFUSE_USER_ID: "", LANGFUSE_SECRET_KEY: "UI_TRANSIENT_TEST_TOKEN" } }])
})

test("connector version suggestion is prefilled and clearing it submits the original-command choice", async () => {
  const h = mount([{ kind: "mcp-version", componentId: "mcp:xcodebuildmcp", prerequisiteId: "version", serviceName: "xcodebuildmcp", label: "xcodebuildmcp", key: "mcp:xcodebuildmcp", token: "xcodebuildmcp@latest", value: "2.0.0", suggestion: "2.0.0" }], "version")
  await flush()
  const input = document.querySelector<HTMLInputElement>('input[type="text"]')!
  expect(input.value).toBe("2.0.0")
  expect(input.required).toBe(false)
  expect(document.body.textContent).toContain("留空使用原命令：xcodebuildmcp@latest")
  input.value = ""; input.dispatchEvent(new Event("input", { bubbles: true }))
  document.querySelector<HTMLButtonElement>('.a-dialog-footer button')!.click(); await flush()
  expect(h.writes).toEqual([{ packageId: "main-package", mcpVersions: { "mcp:xcodebuildmcp": "" } }])
})

test("connector suggestion refreshes an open dialog without replacing user input", async () => {
  const item: PackageAuthorizationItemV1 = { kind: "mcp-version", componentId: "mcp:xcodebuildmcp", prerequisiteId: "version", serviceName: "xcodebuildmcp", label: "xcodebuildmcp", key: "mcp:xcodebuildmcp", token: "xcodebuildmcp@latest", value: "" }
  let changed: (() => void) | undefined
  let disposed = false
  Object.assign(window, { api: { ext: {
    onHubViewChanged: (listener: () => void) => { changed = listener; return () => { disposed = true } },
    packageAuthorization: async (packageId: string) => ({ ok: true, packageId, items: [{ ...item }] }),
  } } })
  const host = document.createElement("div"); document.body.append(host)
  const dispose = web.render(() => solid.createComponent(PackageAccountDialog, { packageId: "build-ios-apps", label: "Xcode", needId: "version", save: async () => ({ ok: true }), onClose: () => {}, onSaved: () => {} } as never), host)
  disposers.push(dispose)
  await flush()
  const input = () => document.querySelector<HTMLInputElement>('input[type="text"]')!
  expect(input().value).toBe("")
  Object.assign(item, { value: "2.0.0", suggestion: "2.0.0" }); changed?.(); await flush()
  expect(input().value).toBe("2.0.0")
  input().value = "my-version"; input().dispatchEvent(new Event("input", { bubbles: true }))
  Object.assign(item, { value: "3.0.0", suggestion: "3.0.0" }); changed?.(); await flush()
  expect(input().value).toBe("my-version")
  dispose(); disposers.pop()
  expect(disposed).toBe(true)
})

test("one save carries connector credentials, service settings and connector versions together", async () => {
  const base = { componentId: "bundle:grafana", serviceName: "grafana", configured: false, required: false, sensitive: false, description: "Source option description" }
  const h = mount([
    { kind: "secret", componentId: "mcp:grafana", prerequisiteId: "TOKEN", serviceName: "grafana", label: "TOKEN", saved: false },
    { ...base, kind: "option", prerequisiteId: "url", key: "grafana_url", label: "Grafana URL", type: "string", value: "http://localhost:3000" },
    { kind: "mcp-version", componentId: "mcp:grafana", prerequisiteId: "version", serviceName: "grafana", label: "grafana", key: "mcp:grafana", token: "mcp-grafana", value: "1.2.0", suggestion: "1.2.0" },
  ], "TOKEN")
  await flush()
  const token = document.querySelector<HTMLInputElement>('input[type="password"]')!
  token.value = "PRIVATE_TOKEN_VALUE"; token.dispatchEvent(new Event("input", { bubbles: true }))
  const url = document.querySelector<HTMLInputElement>('input[type="text"]')!
  url.value = "http://localhost:4000"; url.dispatchEvent(new Event("input", { bubbles: true }))
  document.querySelector<HTMLButtonElement>(".a-dialog-footer button")!.click(); await flush()
  expect(h.writes).toEqual([{ packageId: "main-package", secrets: { TOKEN: "PRIVATE_TOKEN_VALUE" }, options: { grafana_url: "http://localhost:4000" }, mcpVersions: { "mcp:grafana": "1.2.0" } }])
})

test("a sensitive setting that names where its token is issued gets a plain link to that host", async () => {
  const opened: string[] = []
  mount([{ kind: "option", componentId: "bundle:svc", prerequisiteId: "key", serviceName: "svc", key: "API_KEY", label: "API key", type: "string", sensitive: true, required: true, configured: false,
    description: "Create one at https://console.example.com/settings/keys. Keep it private." }], "key")
  Object.assign((window as unknown as { api: Record<string, unknown> }).api, { openLink: async (url: string) => { opened.push(url) } })
  await flush()
  const link = Array.from(document.querySelectorAll<HTMLButtonElement>("button.codepuppy-ext-link")).find(button => button.textContent === "去 console.example.com 获取")
  expect(link).toBeDefined()
  link!.click(); await flush()
  expect(opened).toEqual(["https://console.example.com/settings/keys"])
})

for (const address of ["javascript:alert(1)", "file:///tmp/token", "http://console.example.com/keys", "https://user:password@console.example.com/keys"]) test("token issue links reject " + address.split(":")[0] + (address.includes("@") ? " userinfo" : ""), async () => {
  mount([{ kind: "option", componentId: "bundle:svc", prerequisiteId: "key", serviceName: "svc", key: "API_KEY", label: "API key", type: "string", sensitive: true, required: true, configured: false, description: "Create one at " + address }], "key")
  await flush()
  expect(document.querySelector("button.codepuppy-ext-link")).toBeNull()
})

// ── #1994 §4.3.3:安装后的密钥 / 授权对话框(样张 #hub-stage-api-key / #hub-stage-oauth)。只换 main 的 IPC 与引擎授权,组件是生产的。
const press = (selector: string) => { const node = document.querySelector<HTMLButtonElement>(selector); if (!node) throw Error("missing " + selector); node.click() }
test("#1994 API key dialog: masked with a reveal toggle, a rejected key stays in the dialog with its input, cancel leaves it 待配置", async () => {
 const saves: unknown[] = [], cancels: unknown[] = [], links: string[] = []
 Object.assign(window, { api: { openLink: async (url: string) => { links.push(url) }, extensions: {
  saveCredentials: async (input: unknown) => { saves.push(input); return { ok: false, code: "credential_rejected", message: "HTTP 401 Unauthorized" } },
  cancelPrerequisite: async (input: unknown) => { cancels.push(input); return { ok: false, code: "not_found" } },
 } } })
 let closed = 0
 const host = document.createElement("div"); document.body.append(host)
 disposers.push(web.render(() => solid.createComponent(PackageApiKeyDialog, { open: true, packageId: "package:pitchbook", scopeKey: "", label: "PitchBook", keys: [{ id: "PITCHBOOK_KEY", label: "API key" }], getKeyUrl: "https://pitchbook.com/keys", prerequisite: true, onClose: () => { closed++ } }), host))
 await flush()
 const input = document.querySelector<HTMLInputElement>("[data-stage-api-key] input")!
 expect(input.type).toBe("password")
 expect(document.querySelector<HTMLButtonElement>("[data-stage-save]")!.disabled || document.querySelector("[data-stage-save]")!.getAttribute("aria-disabled") === "true").toBe(true)
 press('[data-stage-api-key] button[aria-label="显示密钥"]'); await flush()
 expect(document.querySelector<HTMLInputElement>("[data-stage-api-key] input")!.type).toBe("text")
 input.value = "pk_live_1994"; input.dispatchEvent(new Event("input", { bubbles: true })); await flush()
 press("[data-stage-save]"); await flush()
 expect(saves).toEqual([{ packageId: "package:pitchbook", scopeKey: "", values: { PITCHBOOK_KEY: "pk_live_1994" } }])
 expect(document.body.textContent).toContain("密钥无效：服务方拒绝了此密钥（401）")
 expect(document.querySelector<HTMLInputElement>("[data-stage-api-key] input")!.value).toBe("pk_live_1994")
 expect(closed).toBe(0)
 press("[data-get-api-key]"); await flush()
 expect(links).toEqual(["https://pitchbook.com/keys"])
 press("[data-stage-cancel]"); await flush()
 expect(cancels).toEqual([{ packageId: "package:pitchbook", scopeKey: "" }])
 expect(closed).toBe(1)
})

test("#1994 OAuth dialog: waiting reports the attempt identity and can reopen the browser; a client failure stops waiting at once and reset retries", async () => {
 const attempts: unknown[] = [], resets: unknown[] = [], links: string[] = []
 Object.assign(window, { api: { openLink: async (url: string) => { links.push(url) }, extensions: {
  trackOAuthAttempt: async (input: unknown) => { attempts.push(input); return true },
  resetOAuthClient: async (input: unknown) => { resets.push(input); return { ok: true, status: {} } },
  cancelPrerequisite: async () => ({ ok: false, code: "not_found" }),
 } } })
 let release!: () => void
 const gate = new Promise<void>((resolve) => { release = resolve })
 let calls = 0, closed = 0, authorized = 0
 const authorize = async (_name: string, hooks: { onAttempt(a: { integrationID: string; attemptID: string }): void; onSignIn(e: { url: string; paste: boolean; complete(url: string): Promise<void> }): void }) => {
  calls++
  hooks.onAttempt({ integrationID: "mcp_supabase", attemptID: `att_${calls}` })
  hooks.onSignIn({ url: "https://supabase.com/oauth/authorize", paste: true, complete: async () => {} })
  if (calls === 1) { await gate; return { status: "failed", error: "Unrecognized client_id", code: "unrecognized_client_id" } }
  return { status: "connected" }
 }
 const host = document.createElement("div"); document.body.append(host)
 disposers.push(web.render(() => solid.createComponent(PackageOAuthDialog, { open: true, packageId: "package:supabase", scopeKey: "", label: "Supabase", serviceName: "supabase", authorize: authorize as never, onClose: () => { closed++ }, onAuthorized: () => { authorized++ } }), host))
 await flush()
 press("[data-stage-authorize]"); await flush()
 expect(document.querySelector("[data-stage-waiting]")?.textContent).toBe("等待浏览器完成授权")
 expect(attempts).toEqual([{ packageId: "package:supabase", scopeKey: "", integrationID: "mcp_supabase", attemptID: "att_1" }])
 press("[data-stage-reopen]"); await flush()
 expect(links).toEqual(["https://supabase.com/oauth/authorize"])
 release(); await flush()
 // 终态一到:不再等(没有等待行),说出原因并给复制诊断码与重置。
 expect(document.querySelector("[data-stage-waiting]")).toBeNull()
 expect(document.querySelector("[data-stage-failure]")?.getAttribute("data-stage-failure")).toBe("unrecognized_client_id")
 expect(document.body.textContent).toContain("服务方未识别此连接器的授权客户端")
 expect(document.querySelector("[data-stage-copy-diagnostic]")).not.toBeNull()
 press("[data-stage-reset-auth]"); await flush()
 expect(resets).toEqual([{ packageId: "package:supabase", scopeKey: "" }])
 expect(calls).toBe(2)
 expect(authorized).toBe(1)
 expect(closed).toBe(1)
})

// R1 #13:还没建出尝试就被服务方拒绝(动态注册客户端被拒)—— 显示确切原因,并把码报给 main(main 读不到尝试状态)。
test("#1994 OAuth dialog: a client refused before any attempt exists shows the exact failure and reports it to main", async () => {
 const reports: unknown[] = [], attempts: unknown[] = []
 Object.assign(window, { api: { openLink: async () => {}, extensions: {
  trackOAuthAttempt: async (input: unknown) => { attempts.push(input); return true },
  reportOAuthFailure: async (input: unknown) => { reports.push(input); return true },
  cancelPrerequisite: async () => ({ ok: false, code: "not_found" }),
 } } })
 const authorize = async () => ({ status: "failed", error: "The provider rejected this connector's OAuth client", code: "invalid_client" })
 const host = document.createElement("div"); document.body.append(host)
 disposers.push(web.render(() => solid.createComponent(PackageOAuthDialog, { open: true, packageId: "package:supabase", scopeKey: "", componentId: "mcp:supabase", label: "Supabase", serviceName: "supabase", authorize: authorize as never, onClose: () => {} }), host))
 await flush()
 press("[data-stage-authorize]"); await flush()
 expect(document.querySelector("[data-stage-failure]")?.getAttribute("data-stage-failure")).toBe("invalid_client")
 expect(attempts).toEqual([])
 expect(reports).toEqual([{ packageId: "package:supabase", scopeKey: "", componentId: "mcp:supabase", code: "invalid_client" }])
})

// R1 #14:等待中也能「重置授权配置并重试」—— 不必先等到失败。
test("#1994 OAuth dialog: waiting offers 重置授权配置并重试", async () => {
 const resets: unknown[] = []
 Object.assign(window, { api: { openLink: async () => {}, extensions: {
  trackOAuthAttempt: async () => true,
  resetOAuthClient: async (input: unknown) => { resets.push(input); return { ok: true, status: {} } },
  cancelPrerequisite: async () => ({ ok: false, code: "not_found" }),
 } } })
 let calls = 0, authorized = 0
 const authorize = (_name: string, hooks: { signal: AbortSignal; onSignIn(e: { url: string; paste: boolean; complete(url: string): Promise<void> }): void }) => {
  calls++
  if (calls > 1) return Promise.resolve({ status: "connected" })
  hooks.onSignIn({ url: "https://supabase.com/oauth/authorize", paste: true, complete: async () => {} })
  return new Promise((_, reject) => hooks.signal.addEventListener("abort", () => reject(new Error("aborted"))))
 }
 const host = document.createElement("div"); document.body.append(host)
 disposers.push(web.render(() => solid.createComponent(PackageOAuthDialog, { open: true, packageId: "package:supabase", scopeKey: "", label: "Supabase", serviceName: "supabase", authorize: authorize as never, onClose: () => {}, onAuthorized: () => { authorized++ } }), host))
 await flush()
 press("[data-stage-authorize]"); await flush()
 expect(document.querySelector("[data-stage-waiting]")).not.toBeNull()
 expect(document.querySelector("[data-stage-reset-auth]")?.textContent).toBe("重置授权配置并重试")
 press("[data-stage-reset-auth]"); await flush()
 expect(resets).toEqual([{ packageId: "package:supabase", scopeKey: "" }])
 expect(calls).toBe(2)
 expect(authorized).toBe(1)
})

test("#1994 OAuth dialog: 取消 stops the attempt and leaves the package 待授权", async () => {
 const cancels: unknown[] = []
 Object.assign(window, { api: { openLink: async () => {}, extensions: { trackOAuthAttempt: async () => true, cancelPrerequisite: async (input: unknown) => { cancels.push(input); return { ok: false, code: "not_found" } } } } })
 let aborted = false, closed = 0
 const authorize = (_name: string, hooks: { signal: AbortSignal }) => new Promise((_, reject) => { hooks.signal.addEventListener("abort", () => { aborted = true; reject(new Error("aborted")) }) })
 const host = document.createElement("div"); document.body.append(host)
 disposers.push(web.render(() => solid.createComponent(PackageOAuthDialog, { open: true, packageId: "package:supabase", scopeKey: "", label: "Supabase", serviceName: "supabase", authorize: authorize as never, onClose: () => { closed++ } }), host))
 await flush()
 press("[data-stage-authorize]"); await flush()
 press("[data-stage-cancel]"); await flush()
 expect(aborted).toBe(true)
 expect(cancels).toEqual([{ packageId: "package:supabase", scopeKey: "" }])
 expect(closed).toBe(1)
 expect(document.querySelector("[data-stage-failure]")).toBeNull()
})
