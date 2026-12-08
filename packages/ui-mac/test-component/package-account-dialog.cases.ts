import { afterEach, expect, mock, test } from "bun:test"
import { transformAsync } from "@babel/core"
import presetTypescript from "@babel/preset-typescript"
import presetSolid from "babel-preset-solid"
import { GlobalRegistrator } from "@happy-dom/global-registrator"
import type { PackageAuthorizationItemV1 } from "../src/shared/package-admission"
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
const { PackageApiKeyDialog, PackageOAuthDialog, packageKeyUrl } = await import("../src/renderer/extensions/package-account-dialog")
const { setLocale } = await import("../src/renderer/i18n")
setLocale("zh")
const disposers: (() => void)[] = []
afterEach(() => { while (disposers.length) disposers.pop()!(); document.body.innerHTML = "" })
const flush = async () => { for (let n=0;n<8;n++) await Bun.sleep(0) }
type Setting = Extract<PackageAuthorizationItemV1, { kind: "option" | "mcp-version" }>
type Save = { packageId: string; scopeKey: string; componentId?: string; values: Record<string, string> }
/**
 * #2000 UX-03:一个对话框 —— 密钥、服务设置与连接器版本都在 PackageApiKeyDialog 里填,经 main 同一个写口
 * (`extensions.saveCredentials`)保存;旧的账户对话框已删。`settings` 是包的设置项(main 的授权清单原样)。
 */
function mountDialog(input: { keys?: { id: string; label: string }[]; settings?: Setting[] | (() => Setting[]); result?: unknown; packageId?: string | (() => string); getKeyUrl?: string }) {
  const saves: Save[] = []
  const links: string[] = []
  let closed = 0
  let result: unknown = input.result ?? { ok: true, status: { components: [] } }
  Object.assign(window, { api: { openLink: async (url: string) => { links.push(url) }, extensions: {
    saveCredentials: async (value: Save) => { saves.push(value); return result },
    cancelPrerequisite: async () => ({ ok: false, code: "not_found" }),
  } } })
  const host = document.createElement("div"); document.body.append(host)
  const settings = input.settings
  const packageId = input.packageId
  disposers.push(web.render(() => solid.createComponent(PackageApiKeyDialog, {
    open: true, get packageId() { return typeof packageId === "function" ? packageId() : packageId ?? "main-package" }, scopeKey: "", label: "Docs", keys: input.keys ?? [],
    get settings() { return typeof settings === "function" ? settings() : settings }, getKeyUrl: input.getKeyUrl, prerequisite: false, onClose: () => { closed++ },
  } as never), host))
  return { saves, links, closed: () => closed, setResult: (next: unknown) => { result = next } }
}
const type = (input: HTMLInputElement, value: string) => { input.value = value; input.dispatchEvent(new Event("input", { bubbles: true })) }
const pressSave = () => document.querySelector<HTMLButtonElement>("[data-stage-save]")!.click()

test("BC4 a failed save stays in the dialog, says why with 重试, and never displays the submitted value", async () => {
 const h = mountDialog({ keys: [{ id: "FIRST", label: "First" }], result: { ok: false, code: "io", message: "disk full at /Users/me/secret" } })
 await flush()
 const input = document.querySelector<HTMLInputElement>("[data-stage-api-key] input")!
 type(input, "BC4_REFUSED_PRIVATE_TOKEN"); await flush()
 pressSave(); await flush()
 expect(h.closed()).toBe(0)
 expect(document.querySelector("[data-stage-api-key] [role=\"alert\"]")?.textContent).toContain("没有保存成功")
 expect(document.body.innerHTML).not.toContain("BC4_REFUSED_PRIVATE_TOKEN")
 expect(document.body.textContent).not.toContain("disk full")
 // 重试 = 原样再存一次(不用重新填)。
 h.setResult({ ok: true, status: { components: [] } })
 document.querySelector<HTMLButtonElement>("[data-stage-retry]")!.click(); await flush()
 expect(h.saves.map((save) => save.values)).toEqual([{ FIRST: "BC4_REFUSED_PRIVATE_TOKEN" }, { FIRST: "BC4_REFUSED_PRIVATE_TOKEN" }])
 expect(h.closed()).toBe(1)
})

test("BC4 a malformed value is named as such in the dialog", async () => {
 mountDialog({ settings: [{ kind: "option", componentId: "c", prerequisiteId: "max", serviceName: "s", key: "MAX", label: "Max", type: "number", description: "", required: false, sensitive: false, configured: false }], result: { ok: false, code: "invalid_input" } })
 await flush()
 type(document.querySelector<HTMLInputElement>('[data-stage-api-key] input[type="number"]')!, "12"); await flush()
 pressSave(); await flush()
 expect(document.querySelector("[data-stage-api-key] [role=\"alert\"]")?.textContent).toContain("填写的内容格式不对")
})

test("BC4 changing the package target clears the previous input before a different package can save", async () => {
 const [packageId, setPackageId] = solid.createSignal("first-package")
 const h = mountDialog({ keys: [{ id: "FIRST", label: "First" }], packageId })
 await flush()
 type(document.querySelector<HTMLInputElement>("[data-stage-api-key] input")!, "BC4_FIRST_PACKAGE_PRIVATE_TOKEN")
 setPackageId("second-package"); await flush()
 expect(document.querySelector<HTMLInputElement>("[data-stage-api-key] input")!.value).toBe("")
 pressSave(); await flush()
 expect(h.saves).toEqual([])
})

// I-15(alpha-code#1726 审查)/ BR-05:密钥框写明服务的获取位置。官方 MCP 注册表来源的 GitHub 服务器(已验命名空间
// io.github.github)与目录的 GitHub 包一样指向 GitHub 的签发页;其他服务、或只是名字叫 github 的本机包不给(名字不证明来源)。
test("I-15 the official Registry GitHub server's key link points where GitHub issues the token, like the catalog GitHub packages", () => {
 const github = { kind: "mcp-registry", serverName: "io.github.github/github-mcp-server", version: "2.1.0", publisher: { kind: "github", account: "github" } }
 for (const [packageId, source] of [["mcpreg:github-mcp-server", github], ["package:github", { kind: "catalog" }], ["package:github-official", { kind: "catalog" }]] as const)
  expect([packageId, packageKeyUrl(packageId, source as never, [])]).toEqual([packageId, "https://github.com/settings/personal-access-tokens/new"])
 for (const [packageId, source] of [["mcpreg:mcp", { kind: "mcp-registry", serverName: "com.figma.mcp/mcp", version: "1.0.3", publisher: { kind: "domain", domain: "figma.com" } }], ["local:github", { kind: "local-folder", path: "/Users/me/plugins/local" }]] as const)
  expect([packageId, packageKeyUrl(packageId, source as never, [])]).toEqual([packageId, undefined])
})

test("package service settings preserve false zero empty text and keep sensitive input transient", async () => {
  const base = { kind: "option" as const, componentId: "bundle:langfuse", serviceName: "langfuse", configured: false, required: false, sensitive: false, description: "Source option description" }
  const h = mountDialog({ settings: [
    { ...base, prerequisiteId: "debug", key: "CC_LANGFUSE_DEBUG", label: "Debug logging", type: "boolean", value: true },
    { ...base, prerequisiteId: "max", key: "CC_LANGFUSE_MAX_CHARS", label: "Max characters", type: "number", value: 20000 },
    { ...base, prerequisiteId: "user", key: "LANGFUSE_USER_ID", label: "User ID", type: "string", value: "default user" },
    { ...base, prerequisiteId: "secret", key: "LANGFUSE_SECRET_KEY", label: "Langfuse Secret Key", type: "string", sensitive: true },
  ] })
  await flush()
  expect(document.querySelector("[data-stage-api-key]")?.closest(".ui-dialog")?.textContent).toContain("Docs 设置")
  const checkbox = document.querySelector<HTMLInputElement>('[data-stage-api-key] input[type="checkbox"]')!
  expect(checkbox.checked).toBe(true)
  checkbox.click(); await flush()
  type(document.querySelector<HTMLInputElement>('[data-stage-api-key] input[type="number"]')!, "0")
  type(document.querySelector<HTMLInputElement>('[data-stage-api-key] input[type="text"]')!, "")
  type(document.querySelector<HTMLInputElement>('[data-stage-api-key] input[type="password"]')!, "UI_TRANSIENT_TEST_TOKEN")
  await flush()
  expect(document.body.innerHTML).not.toContain("UI_TRANSIENT_TEST_TOKEN")
  expect(document.body.textContent).toContain("Source option description")
  pressSave(); await flush()
  expect(h.saves).toEqual([{ packageId: "main-package", scopeKey: "", values: { debug: "false", max: "0", user: "", secret: "UI_TRANSIENT_TEST_TOKEN" } }])
})

test("connector version suggestion is prefilled and clearing it submits the original-command choice", async () => {
  const h = mountDialog({ settings: [{ kind: "mcp-version", componentId: "mcp:xcodebuildmcp", prerequisiteId: "version", serviceName: "xcodebuildmcp", label: "xcodebuildmcp", key: "mcp:xcodebuildmcp", token: "xcodebuildmcp@latest", value: "2.0.0", suggestion: "2.0.0" }] })
  await flush()
  const input = document.querySelector<HTMLInputElement>('[data-stage-api-key] input[type="text"]')!
  expect(input.value).toBe("2.0.0")
  expect(input.required).toBe(false)
  expect(document.body.textContent).toContain("留空使用原命令：xcodebuildmcp@latest")
  type(input, ""); await flush()
  pressSave(); await flush()
  expect(h.saves).toEqual([{ packageId: "main-package", scopeKey: "", values: { version: "" } }])
})

test("connector suggestion refreshes an open dialog without replacing user input", async () => {
  const [item, setItem] = solid.createSignal<Setting>({ kind: "mcp-version", componentId: "mcp:xcodebuildmcp", prerequisiteId: "version", serviceName: "xcodebuildmcp", label: "xcodebuildmcp", key: "mcp:xcodebuildmcp", token: "xcodebuildmcp@latest", value: "" })
  mountDialog({ settings: () => [item()] })
  await flush()
  const input = () => document.querySelector<HTMLInputElement>('[data-stage-api-key] input[type="text"]')!
  expect(input().value).toBe("")
  setItem({ ...item(), value: "2.0.0", suggestion: "2.0.0" } as Setting); await flush()
  expect(input().value).toBe("2.0.0")
  type(input(), "my-version"); await flush()
  setItem({ ...item(), value: "3.0.0", suggestion: "3.0.0" } as Setting); await flush()
  expect(input().value).toBe("my-version")
})

test("one save carries connector credentials, service settings and connector versions together", async () => {
  const base = { componentId: "bundle:grafana", serviceName: "grafana", configured: false, required: false, sensitive: false, description: "Source option description" }
  const h = mountDialog({ keys: [{ id: "TOKEN", label: "TOKEN" }], settings: [
    { ...base, kind: "option", prerequisiteId: "url", key: "grafana_url", label: "Grafana URL", type: "string", value: "http://localhost:3000" },
    { kind: "mcp-version", componentId: "mcp:grafana", prerequisiteId: "version", serviceName: "grafana", label: "grafana", key: "mcp:grafana", token: "mcp-grafana", value: "1.2.0", suggestion: "1.2.0" },
  ] })
  await flush()
  type(document.querySelector<HTMLInputElement>('[data-stage-api-key] input[type="password"]')!, "PRIVATE_TOKEN_VALUE")
  const texts = document.querySelectorAll<HTMLInputElement>('[data-stage-api-key] input[type="text"]')
  type(texts[0]!, "http://localhost:4000"); await flush()
  pressSave(); await flush()
  expect(h.saves).toEqual([{ packageId: "main-package", scopeKey: "", values: { TOKEN: "PRIVATE_TOKEN_VALUE", url: "http://localhost:4000", version: "1.2.0" } }])
})

test("a sensitive setting that names where its token is issued gets a plain link to that host", async () => {
  const setting: Setting = { kind: "option", componentId: "bundle:svc", prerequisiteId: "key", serviceName: "svc", key: "API_KEY", label: "API key", type: "string", sensitive: true, required: true, configured: false,
    description: "Create one at https://console.example.com/settings/keys. Keep it private." }
  const url = packageKeyUrl("bundle:svc", undefined, [setting])
  expect(url).toBe("https://console.example.com/settings/keys")
  const h = mountDialog({ settings: [setting], getKeyUrl: url })
  await flush()
  document.querySelector<HTMLButtonElement>("[data-get-api-key]")!.click(); await flush()
  expect(h.links).toEqual(["https://console.example.com/settings/keys"])
})

for (const address of ["javascript:alert(1)", "file:///tmp/token", "http://console.example.com/keys", "https://user:password@console.example.com/keys"]) test("token issue links reject " + address.split(":")[0] + (address.includes("@") ? " userinfo" : ""), () => {
  expect(packageKeyUrl("bundle:svc", undefined, [{ kind: "option", sensitive: true, description: "Create one at " + address }])).toBeUndefined()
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
 expect(document.querySelector("[data-stage-waiting]")?.textContent).toBe("等待浏览器完成登录")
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

// #2000(样张 #hub-stage-oauth 只有说明 / 等待 / 失败三态):等待中只有「取消」与「重新打开浏览器」,没有「重置授权配置并重试」;
// 服务方不认客户端时由引擎在打开浏览器前重新注册,仍不认就以失败结束等待(core mcp-oauth.test.ts)。
test("#2000 OAuth dialog: waiting offers only cancel and reopen-browser, never 重置登录配置并重试", async () => {
 Object.assign(window, { api: { openLink: async () => {}, extensions: {
  trackOAuthAttempt: async () => true,
  cancelPrerequisite: async () => ({ ok: false, code: "not_found" }),
 } } })
 const authorize = (_name: string, hooks: { signal: AbortSignal; onSignIn(e: { url: string; paste: boolean; complete(url: string): Promise<void> }): void }) => {
  hooks.onSignIn({ url: "https://supabase.com/oauth/authorize", paste: true, complete: async () => {} })
  return new Promise((_, reject) => hooks.signal.addEventListener("abort", () => reject(new Error("aborted"))))
 }
 const host = document.createElement("div"); document.body.append(host)
 disposers.push(web.render(() => solid.createComponent(PackageOAuthDialog, { open: true, packageId: "package:supabase", scopeKey: "", label: "Supabase", serviceName: "supabase", authorize: authorize as never, onClose: () => {} }), host))
 await flush()
 press("[data-stage-authorize]"); await flush()
 expect(document.querySelector("[data-stage-waiting]")).not.toBeNull()
 expect(document.querySelector("[data-stage-reset-auth]")).toBeNull()
 expect([...document.querySelectorAll("[data-stage-cancel], [data-stage-reopen]")].map((button) => button.textContent)).toEqual(["取消", "重新打开浏览器"])
})

test("#1994 OAuth dialog: 取消 stops the attempt and leaves the package 需要登录", async () => {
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

// #2000 UX-03:登录没完成(被拒绝、过期、连不上)⇒ 说出原因,给「重试」—— 再走一遍登录;只有服务方不认客户端时才是
// 「重置登录配置并重试」(样张 #hub-oauth-client-error)。
test("#2000 OAuth dialog: a refused or failed sign-in says why and offers 重试, which signs in again", async () => {
 Object.assign(window, { api: { openLink: async () => {}, extensions: { trackOAuthAttempt: async () => true, cancelPrerequisite: async () => ({ ok: false, code: "not_found" }) } } })
 let calls = 0, authorized = 0
 const authorize = async () => (++calls === 1 ? { status: "failed", error: "access_denied", code: "access_denied" } : { status: "connected" })
 const host = document.createElement("div"); document.body.append(host)
 disposers.push(web.render(() => solid.createComponent(PackageOAuthDialog, { open: true, packageId: "package:supabase", scopeKey: "", label: "Supabase", serviceName: "supabase", authorize: authorize as never, onClose: () => {}, onAuthorized: () => { authorized++ } }), host))
 await flush()
 press("[data-stage-authorize]"); await flush()
 expect(document.querySelector("[data-stage-failure]")?.textContent).toBe("登录被拒绝")
 expect(document.querySelector("[data-stage-reset-auth]")).toBeNull()
 expect(document.querySelector("[data-stage-retry]")?.textContent).toBe("重试")
 press("[data-stage-retry]"); await flush()
 expect(calls).toBe(2)
 expect(authorized).toBe(1)
})
