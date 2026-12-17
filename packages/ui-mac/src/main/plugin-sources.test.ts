import { afterAll, beforeAll, expect, mock, test } from "bun:test"
import { mkdtemp, rm, cp, readFile, stat } from "node:fs/promises"
import { appendFileSync, cpSync, mkdirSync, readFileSync, realpathSync, renameSync, rmSync, symlinkSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import opencode from "../../test-fixtures/plugin-helper/opencode/provenance.json"
import npm from "../../test-fixtures/plugin-helper/opencode/npm/provenance.json"
import formalCatalog from "../../test-fixtures/plugin-helper/catalog/catalog.json"
import catalogProvenance from "../../test-fixtures/plugin-helper/catalog/provenance.json"
import { createHash, createPublicKey, verify } from "node:crypto"
import { catalogFixture } from "../../test-fixtures/catalog-v2/fixture"
import { acceptedCatalogPackage } from "./packages-store/catalog"
import { gunzipSync, gzipSync } from "node:zlib"
import { join } from "node:path"
import { rendererCatalogFixture } from "../../test-fixtures/catalog-v2/fixture"
const catalog = await rendererCatalogFixture()
import codex from "../../test-fixtures/plugin-helper/codex/provenance.json"
import { captureStandardFixture, fixtureCommit, fixtureRoot } from "../../test-fixtures/plugin-helper/fixture"

// Catalog comparison exercises the real official recipe prerequisite with an available unit backend.
mock.module("./codepuppy-keychain-backend", () => ({ keychainBackend: () => ({ isEncryptionAvailable: () => true }) }))
const { packageStoreFixture } = await import("../../test-component/package-store-fixture")
let comparisonRoot: string
let comparisonLedger: ReturnType<typeof packageStoreFixture>
beforeAll(async () => { comparisonRoot = await mkdtemp(join(tmpdir(), "source-comparison-")); comparisonLedger = packageStoreFixture(comparisonRoot) })
afterAll(async () => { await comparisonLedger.close(); await rm(comparisonRoot, { recursive: true, force: true }) })

const sourcesModule = () => import("./plugin-sources")
const marketplace = () => Bun.file(join(fixtureRoot, ".claude-plugin/marketplace.json")).text()
const archive = () => Bun.file(join(fixtureRoot, "claude-selection.tar.gz")).arrayBuffer()
const catalogCandidates = () => catalog.entries.map((entry) => ({ id: entry.id, source: "catalog" as const, name: entry.name, displayName: entry.displayName, description: entry.description, kind: "plugin" as const, upstream: {} }))
const formalCandidates = () => catalogFixture().usable.filter(item => ["package:github", "package:github-official"].includes(item.manifest.id)).map(({ manifest }) => ({ id: manifest.id, source: "catalog" as const, name: manifest.name, displayName: manifest.presentation?.displayName ?? manifest.name, description: manifest.description ?? "", kind: "plugin" as const, upstream: { version: manifest.version } }))
async function formalPackage(id: string) {
  return (await acceptedCatalogPackage({ catalog: catalogFixture(), packageId: id })).manifest
}

async function fixtureFetch(url: string | URL | Request): Promise<Response> {
  const address = String(url)
  if (address === "https://raw.githubusercontent.com/anthropics/claude-plugins-official/main/.claude-plugin/marketplace.json") return new Response(await marketplace())
  if (address === "https://codeload.github.com/anthropics/claude-plugins-official/tar.gz/refs/heads/main") return new Response(await archive())
  if (address === "https://raw.githubusercontent.com/openai/plugins/main/.agents/plugins/marketplace.json") return new Response(await Bun.file(join(fixtureRoot, "codex/.agents/plugins/marketplace.json")).bytes())
  if (address === "https://codeload.github.com/openai/plugins/tar.gz/refs/heads/main") return new Response(await Bun.file(join(fixtureRoot, "codex/selection.tar.gz")).bytes())
  if (address.startsWith("https://registry.modelcontextprotocol.io/v0.1/servers?")) return new Response(await Bun.file(join(fixtureRoot, "registry", address.includes("search=io.github.github%2Fgithub-mcp-server") ? "github-registry-search.json" : "empty-search.json")).bytes())
  if (address === "https://registry.modelcontextprotocol.io/v0.1/servers/io.github.github%2Fgithub-mcp-server/versions/2.1.0") return new Response(await Bun.file(join(fixtureRoot, "registry/github-registry-version.json")).bytes())
  if (address.startsWith("https://registry.npmjs.org/-/v1/search?")) {
    const page = await Bun.file(join(fixtureRoot, "opencode/npm", address.includes("text=skills") ? "search.json" : "empty-search.json")).json()
    // Scope the recorded index to these actual objects for skills; control other queries as no-match records.
    return Response.json({ ...page, objects: address.includes("text=skills") ? page.objects : [], total: address.includes("text=skills") ? page.objects.length : 0 })
  }
  if (address === "https://registry.npmjs.org/opencode-skills-hub/0.0.5") return new Response(await Bun.file(join(fixtureRoot, "opencode/npm/metadata.json")).bytes())
  if (address === npm.tarballUrl) return new Response(await Bun.file(join(fixtureRoot, "opencode/npm/package.tgz")).bytes())
  for (const tree of opencode.trees) if (address === "https://codeload.github.com/" + tree.repository.slice("https://github.com/".length) + "/tar.gz/" + tree.commit) return new Response(await Bun.file(join(fixtureRoot, "opencode", tree.root, tree.archive.path)).bytes())
  throw new Error(`unexpected fixture URL: ${address}`)
}

test("catalog miss continues to the pinned Claude context7 entry", async () => {
  expect(catalog.entries.some((entry) => /context7/i.test(`${entry.name} ${entry.displayName} ${entry.description}`))).toBe(false)
  expect(JSON.parse(await marketplace()).plugins.some((entry: { name: string }) => entry.name === "context7")).toBe(true)
  const sources = (await sourcesModule()).createPluginSources({ catalog: async () => catalogCandidates(), fetch: fixtureFetch })
  const result = await sources.searchSources("context7")
  expect(result.sources.slice(0, 2)).toMatchObject([{ source: "catalog", status: "ok", matched: 0 }, { source: "claude-marketplace", status: "ok", matched: 1 }])
  expect(result.candidates).toMatchObject([{ source: "claude-marketplace", name: "context7", upstream: { repository: "https://github.com/anthropics/claude-plugins-official", path: "external_plugins/context7" } }])
  expect(result.candidates[0]!.id).toBe("marketplace:claude:anthropics/claude-plugins-official#context7")
  expect(result.searchId).not.toBe("")
  const captured = await sources.captureCandidate(result.candidates[0]!.id)
  expect(captured.ok).toBe(true)
  if (!captured.ok) throw new Error(captured.code)
  expect(captured.capture.source.commit).toBe(fixtureCommit)
  expect(captured.capture.nodes.map((node) => node.path).filter(Boolean).sort()).toEqual([".claude-plugin", ".claude-plugin/plugin.json", ".mcp.json", "README.md"])
  expect(JSON.parse(new TextDecoder().decode(await captured.capture.readFile(".mcp.json")))).toEqual({ mcpServers: { context7: { type: "http", url: "https://mcp.context7.com/mcp?client=claude-code-plugin" } } })
  expect(await captured.capture.readFile(".mcp.json")).toEqual(new Uint8Array(await Bun.file(join(fixtureRoot, "external_plugins/context7/.mcp.json")).arrayBuffer()))
})

test("catalog candidates precede marketplace candidates; names alone do not claim sameAs", async () => {
  expect(catalog.entries.find((entry) => entry.name === "playwright")).toMatchObject({ id: "mcp:playwright", type: "mcp" })
  expect(JSON.parse(await marketplace()).plugins.some((entry: { name: string }) => entry.name === "playwright")).toBe(true)
  const sources = (await sourcesModule()).createPluginSources({ catalog: async () => catalogCandidates(), fetch: fixtureFetch })
  const result = await sources.searchSources("playwright")
  expect(result.candidates[0]).toMatchObject({ id: "mcp:playwright", source: "catalog", name: "playwright" })
  expect(result.candidates.some((candidate) => candidate.source === "claude-marketplace" && candidate.name === "playwright")).toBe(true)
  expect(result.candidates.filter((candidate) => candidate.source === "claude-marketplace").every((candidate) => candidate.sameAs === undefined)).toBe(true)
})

test("successful index and pinned archive bytes are reused within the application run", async () => {
  const requests: string[] = []
  const sources = (await sourcesModule()).createPluginSources({ catalog: async () => [], fetch: async (url) => { requests.push(String(url)); return fixtureFetch(url) } })
  const first = await sources.searchSources("playwright")
  const second = await sources.searchSources("playwright")
  const id = first.candidates[0]!.id
  expect(second.candidates[0]!.id).toBe(id)
  const one = await sources.captureCandidate(id)
  const two = await sources.captureCandidate(id)
  expect(one.ok && two.ok && one.capture === two.capture).toBe(true)
  // §4.7:每份清单先请求一次转发入口(本夹具不答)再取原地址;两次搜索之间索引与归档都复用,所以原地址仍是 5 次、转发各 1 次。
  expect(requests.filter((url) => !url.startsWith("https://github-hk.codepuppy.cn/"))).toHaveLength(5)
  expect(requests.filter((url) => url.startsWith("https://github-hk.codepuppy.cn/")).sort()).toEqual([
    RELAY_CLAUDE, RELAY_CODEX,
    "https://github-hk.codepuppy.cn/codeload/anthropics/claude-plugins-official/tar.gz/refs/heads/main",
    "https://github-hk.codepuppy.cn/mcp-registry/v0.1/servers?search=playwright&version=latest",
    "https://github-hk.codepuppy.cn/npmjs/-/v1/search?text=playwright%20keywords%3Aopencode-plugin&size=250&from=0",
  ].sort())
  expect(requests.every((url) => !url.includes("api.github.com"))).toBe(true)
})

test("failed sources are truthful and not cached as no results", async () => {
  // §4.7:清单经转发与原地址两次都失败才算该来源失败,所以第一次搜索让 Claude 清单的两个地址都回 503。
  const claudeRequests: string[] = []
  let codexRequests = 0
  let available = false
  const sources = (await sourcesModule()).createPluginSources({ catalog: async () => [], fetch: async (url) => {
    if (url.includes("openai/plugins/main/")) codexRequests++
    if (!url.includes("claude-plugins-official/main/")) return fixtureFetch(url)
    claudeRequests.push(url)
    return available ? fixtureFetch(url) : new Response("unavailable", { status: 503 })
  } })
  const failed = await sources.searchSources("playwright")
  expect(failed.sources.slice(0, 2)).toMatchObject([{ status: "ok" }, { source: "claude-marketplace", status: "failed", reason: "http" }])
  expect(failed.candidates).toEqual([])
  available = true
  const retried = await sources.searchSources("playwright")
  expect(retried.candidates).toHaveLength(1)
  // 失败没有被缓存成「无结果」:第二次搜索重新请求 Claude 清单(转发 → 原地址);成功的 Codex 清单不再请求。
  expect(claudeRequests).toEqual([RELAY_CLAUDE, RAW_CLAUDE, RELAY_CLAUDE, RAW_CLAUDE])
  expect(codexRequests).toBe(2)
})

test("invalid index is a format failure and unknown candidate cannot start a download", async () => {
  let requests = 0
  const sources = (await sourcesModule()).createPluginSources({ catalog: async () => [], fetch: async () => { requests++; return new Response("{not-json") } })
  expect(await sources.captureCandidate("cand_invented")).toMatchObject({ ok: false, code: "unknown-id" })
  expect(requests).toBe(0)
  expect((await sources.searchSources("playwright")).sources.slice(0, 2)).toMatchObject([{ status: "ok" }, { status: "failed", reason: "format" }])
})

test("selected entry changed between index and codeload is source-changed", async () => {
  // Controlled variant of the real index: only the selected entry's source differs from the recorded archive.
  const index = JSON.parse(await marketplace())
  index.plugins.find((plugin: { name: string }) => plugin.name === "playwright").source = "./external_plugins/context7"
  const sources = (await sourcesModule()).createPluginSources({ catalog: async () => [], fetch: async (url) => String(url).includes("raw.githubusercontent") ? Response.json(index) : fixtureFetch(url) })
  const searched = await sources.searchSources("playwright")
  expect(await sources.captureCandidate(searched.candidates[0]!.id)).toMatchObject({ ok: false, code: "source-changed" })
})

test("#1994 a marketplace coordinate resolves without a prior search, and main verifies the install subject", async () => {
  const sources = (await sourcesModule()).createPluginSources({ catalog: async () => catalogCandidates(), fetch: fixtureFetch })
  const id = "marketplace:claude:anthropics/claude-plugins-official#context7"
  expect(await sources.resolveInstallSource(id)).toMatchObject({ kind: "candidate" })
  const subject = await sources.installSubjectFor(id)
  expect(subject).toMatchObject({ ok: true, subject: { name: "context7", source: "claude-marketplace" } })
  expect(subject.ok && subject.referenceDigest).toMatch(/^sha256:[a-f0-9]{64}$/)
  // 只认官方市场;别的仓库、未发出的 ID 一律 unknown_entry,不猜。
  expect(await sources.installSubjectFor("marketplace:claude:someone/elsewhere#context7")).toEqual({ ok: false, code: "unknown_entry" })
  expect(await sources.installSubjectFor("package:never-issued")).toEqual({ ok: false, code: "unknown_entry" })
  const catalogId = catalogCandidates()[0]!.id
  expect(await sources.installSubjectFor(catalogId)).toMatchObject({ ok: true, subject: { source: "catalog", name: catalogCandidates()[0]!.displayName } })
})

// #2000(冻结稿 #hub-in-chat):审批卡写「安装 <名称> 连接器？」和「内容 / 需要」两行 —— 这些由 main 从已验目录包读出
// (连接器数、技能数、工具数、要登录还是要填密钥,以及包写明的出品方);搜索来源的候选从安装计划转换出的包读出同样几项。只作展示:referenceDigest 不变。
test("#2000 the install subject carries the kind, what it contains and what it needs, read from the verified catalog package", async () => {
  const manifests = new Map(catalogFixture().usable.map(({ manifest }) => [manifest.id, manifest]))
  const row = (id: string, kind: "plugin" | "mcp") => ({ id, source: "catalog" as const, name: manifests.get(id)!.name, displayName: manifests.get(id)!.presentation?.displayName ?? manifests.get(id)!.name, description: "", kind, upstream: { version: manifests.get(id)!.version } })
  const rows = [row("mcp:chrome-devtools", "mcp"), row("package:supabase", "plugin"), row("package:github", "mcp")]
  const sources = (await sourcesModule()).createPluginSources({ catalog: async () => rows, catalogPackage: formalPackage, fetch: fixtureFetch })
  const subject = async (id: string) => { const result = await sources.installSubjectFor(id); return result.ok ? result.subject : result }
  expect(await subject("mcp:chrome-devtools")).toEqual({ name: "网页排查（Chrome DevTools）", source: "catalog", kind: "mcp", contents: { connectors: 1, tools: 6 }, publisher: "official" })
  // U-27: an account the package only offers (`required: false`) is not a need; the status after install says so if the service asks.
  expect(await subject("package:supabase")).toEqual({ name: "supabase", source: "catalog", kind: "plugin", contents: { connectors: 1, skills: 2 }, publisher: "community" })
  expect(await subject("package:github")).toEqual({ name: "GitHub（官方，完整）", source: "catalog", kind: "mcp", contents: { connectors: 1 }, needs: ["key"], publisher: "community" })
  // #2000 C8/C9: 市场条目的内容与「需要」由安装计划转换出的那份包读出,与目录卡同一套。
  expect(await subject("marketplace:claude:anthropics/claude-plugins-official#context7")).toEqual({ name: "context7", source: "claude-marketplace", kind: "plugin", contents: { connectors: 1 } })
  // 目录包一时读不出来:名字与来源照给,只是不写内容。
  const unreadable = (await sourcesModule()).createPluginSources({ catalog: async () => rows, catalogPackage: async () => { throw Error("controlled package read failure") }, fetch: fixtureFetch })
  expect(await unreadable.installSubjectFor("package:supabase")).toMatchObject({ ok: true, subject: { name: "supabase", source: "catalog", kind: "plugin" } })
  expect(((await unreadable.installSubjectFor("package:supabase")) as { subject: object }).subject).not.toHaveProperty("contents")
  // 同一份包两次核实得到同一个 referenceDigest。
  const digest = async (from: typeof sources) => { const result = await from.installSubjectFor("package:supabase"); return result.ok ? result.referenceDigest : undefined }
  expect(await digest(sources)).toBe(await digest(sources))
})

// U-27 (owner: 要填密钥、要登录的连接器走同一个标准流程): the search result and the install card read one fact — a key the package
// declares, or an account it declares required. An account the service only offers is neither, so neither says 「需要登录」.
test("U-27 a candidate's needsLogin and its install card's needs come from the same fact", async () => {
  const { candidateRuntime, createPluginSources } = await sourcesModule()
  const supabase = catalogFixture().usable.find(({ manifest }) => manifest.id === "package:supabase")!.manifest
  const github = catalogFixture().usable.find(({ manifest }) => manifest.id === "package:github")!.manifest
  const offered = supabase.entries.find((entry) => entry.kind === "mcp" && entry.transport !== "stdio" && entry.oauth)
  expect(offered && offered.kind === "mcp" && offered.transport !== "stdio" && offered.oauth && offered.oauth.required).toBe(false)
  const required = { ...supabase, id: "package:supabase-required", entries: supabase.entries.map((entry) => (entry.kind === "mcp" && entry.transport !== "stdio" && entry.oauth ? { ...entry, oauth: { ...entry.oauth, required: true } } : entry)) } as typeof supabase
  const manifests = [supabase, required, github]
  const rows = manifests.map((manifest) => ({ id: manifest.id, source: "catalog" as const, name: manifest.name, displayName: manifest.name, description: "", kind: "plugin" as const, upstream: { version: manifest.version } }))
  const sources = createPluginSources({ catalog: async () => rows, catalogPackage: async (id) => manifests.find((manifest) => manifest.id === id), fetch: fixtureFetch })
  const facts = await Promise.all(manifests.map(async (manifest) => {
    const card = await sources.installSubjectFor(manifest.id)
    return [manifest.id, card.ok ? card.subject.needs ?? [] : card, candidateRuntime(manifest).needsLogin]
  }))
  expect(facts).toEqual([
    ["package:supabase", [], false],
    ["package:supabase-required", ["sign-in"], true],
    ["package:github", ["key"], true],
  ])
})

// #2000(审计 R2 #1):卡上「内容 / 需要」读的那份包就是要装的那份。等审批期间同一 ID 的目录包换了版本(多了一个技能、多要一把密钥),
// 卡上那份的摘要就对不上 ⇒ main 不装(changed);对得上 ⇒ 目录安装带上那份包的内容摘要,事务只认它。
test("#2000 R2 an install approved on one catalog package never installs a different one that replaced it while the card waited", async () => {
  const { catalogPackageDigest } = await import("./catalog-package-digest")
  const base = catalogFixture().usable.find(({ manifest }) => manifest.id === "package:supabase")!.manifest
  const v1 = { ...base, version: "1.0.0" }
  const v2 = { ...base, version: "2.0.0", entries: [...base.entries, { ...base.entries.find((entry) => entry.kind === "skill")!, id: "skill-extra", sourceName: "extra" }], secrets: [{ id: "token", componentId: "$package", label: "Token" }] } as typeof base
  let served = v1
  const row = () => ({ id: base.id, source: "catalog" as const, name: base.name, displayName: base.presentation?.displayName ?? base.name, description: "", kind: "plugin" as const, upstream: { version: served.version } })
  const sources = (await sourcesModule()).createPluginSources({ catalog: async () => [row()], catalogPackage: async (_id, version) => (version === served.version ? served : undefined), fetch: fixtureFetch })
  const shown = await sources.installSubjectFor(base.id)
  if (!shown.ok) throw Error("subject expected")
  expect(shown.subject.contents).toEqual({ connectors: 1, skills: 2 })
  // 卡片还在等:目录换成 v2。
  served = v2
  const now = await sources.installSubjectFor(base.id)
  if (!now.ok) throw Error("subject expected")
  expect(now.subject).toMatchObject({ contents: { connectors: 1, skills: 3 }, needs: ["key"] })
  expect(now.referenceDigest).not.toBe(shown.referenceDigest)
  expect(await sources.resolveInstallSource(base.id, shown.referenceDigest)).toEqual({ kind: "changed" })
  // 批准的就是现在这份 ⇒ 装它,而且只装它。
  expect(await sources.resolveInstallSource(base.id, now.referenceDigest)).toEqual({ kind: "catalog", catalogId: base.id, packageDigest: catalogPackageDigest(v2) })
  // 定制中心自己的安装(没有审批卡)照旧。
  expect(await sources.resolveInstallSource(base.id)).toEqual({ kind: "catalog", catalogId: base.id })
})

test("corrupt tar header is rejected before exposing a capture", async () => {
  const bytes = new Uint8Array(gunzipSync(await archive()))
  bytes[0] = bytes[0]! ^ 1 // corrupt a real tar header without recomputing its checksum
  const sources = (await sourcesModule()).createPluginSources({ catalog: async () => [], fetch: async (url) => String(url).includes("raw.githubusercontent") ? fixtureFetch(url) : new Response(gzipSync(bytes)) })
  const searched = await sources.searchSources("playwright")
  expect(await sources.captureCandidate(searched.candidates[0]!.id)).toMatchObject({ ok: false, code: "source-unreachable" })
})

test("command sources are installable candidates that search comparison never runs", async () => {
  const fetched: string[] = []
  // A same-name catalog row and installed package make search compare the marketplace candidate; comparing would capture it.
  const sources = (await sourcesModule()).createPluginSources({
    catalog: async () => [{ id: "xcode-catalog", source: "catalog", name: "xcode", displayName: "Xcode", description: "", kind: "plugin", upstream: {} }],
    installed: () => [{ packageId: "claude:xcode", name: "xcode", enabled: true, runtimeIdentity: "installed-xcode" }],
    fetch: (url) => { fetched.push(String(url)); return fixtureFetch(url) },
  })
  const result = await sources.searchSources("xcode")
  const xcode = result.candidates.find((candidate) => candidate.source === "claude-marketplace" && candidate.name === "xcode")
  expect(xcode).toMatchObject({ kind: "plugin", upstream: { repository: "https://github.com/anthropics/claude-plugins-official" } })
  expect(xcode?.sameAs).toBeUndefined()
  expect(xcode?.installed).toBeUndefined()
  expect(fetched.filter((url) => url.includes("codeload.github.com"))).toEqual([])
  expect(result.sources.find((source) => source.source === "claude-marketplace")).toMatchObject({ status: "ok", skipped: 0 })
})

test("Codex local entry captures only its pinned subtree and rechecks marketplace membership", async () => {
  const sources = (await sourcesModule()).createPluginSources({ catalog: async () => [], fetch: fixtureFetch })
  const result = await sources.searchSources("figma")
  expect(result.sources.map((source) => source.source)).toEqual(["catalog", "claude-marketplace", "codex-marketplace", "opencode-npm", "mcp-registry"])
  expect(result.sources[2]).toMatchObject({ status: "ok", matched: 1, skipped: 0 })
  const candidate = result.candidates.find((entry) => entry.source === "codex-marketplace")!
  expect(candidate).toMatchObject({ name: "figma", upstream: { repository: codex.repository, path: "plugins/figma" } })
  const captured = await sources.captureCandidate(candidate.id)
  expect(captured.ok).toBe(true)
  if (!captured.ok) throw new Error(captured.code)
  expect(captured.capture.source).toMatchObject({ ecosystem: "codex", commit: codex.commit, pluginPath: "plugins/figma" })
  expect(captured.capture.nodes.every((node) => !node.path.startsWith("plugins/"))).toBe(true)
  expect(await captured.capture.readFile(".mcp.json")).toEqual(await Bun.file(join(fixtureRoot, "codex/plugins/figma/.mcp.json")).bytes())
  expect(await sources.captureCandidate(candidate.id)).toEqual(captured)
  // Only change the selected path in a recorded real index; the archive retains its original entry.
  const index = JSON.parse(await Bun.file(join(fixtureRoot, "codex/.agents/plugins/marketplace.json")).text())
  index.plugins.find((entry: { name: string }) => entry.name === "figma").source.path = "./plugins/github"
  const changed = (await sourcesModule()).createPluginSources({ catalog: async () => [], fetch: async (url) => url.includes("openai/plugins/main/") ? Response.json(index) : fixtureFetch(url) })
  const found = (await changed.searchSources("figma")).candidates.find((entry) => entry.source === "codex-marketplace")!
  expect(await changed.captureCandidate(found.id)).toMatchObject({ ok: false, code: "source-changed" })
})

test("Codex failures retry per source while successful Claude results survive", async () => {
  let attempts = 0
  const sources = (await sourcesModule()).createPluginSources({ catalog: async () => [], fetch: async (url) => {
    // §4.7:转发地址由夹具回 404;这里只数原地址的请求。
    if (!url.includes("raw.githubusercontent.com/openai/plugins/main/")) return fixtureFetch(url)
    attempts++
    return attempts === 1 ? new Response("unavailable", { status: 503 }) : fixtureFetch(url)
  } })
  const failed = await sources.searchSources("figma")
  expect(failed.sources[2]).toMatchObject({ source: "codex-marketplace", status: "failed", reason: "http" })
  expect(failed.candidates.some((entry) => entry.source === "claude-marketplace")).toBe(true)
  const retried = await sources.searchSources("figma")
  expect(retried.sources[2]).toMatchObject({ status: "ok", matched: 1 })
  await sources.searchSources("figma")
  expect(attempts).toBe(2)
})

test("GitHub registry candidate has namespace publisher and exact version detail", async () => {
  const requests: string[] = []
  const sources = (await sourcesModule()).createPluginSources({ catalog: async () => [], fetch: async (url) => { requests.push(url); return fixtureFetch(url) } })
  const result = await sources.searchSources("io.github.github/github-mcp-server")
  expect(result.sources.at(-1)).toMatchObject({ source: "mcp-registry", status: "ok", matched: 1 })
  const candidate = result.candidates.find((entry) => entry.source === "mcp-registry")!
  expect(candidate).toMatchObject({ kind: "mcp", publisher: { kind: "github", account: "github" }, upstream: { serverName: "io.github.github/github-mcp-server", version: "2.1.0" } })
  const captured = await sources.captureCandidate(candidate.id)
  expect(captured.ok).toBe(true)
  if (!captured.ok) throw new Error(captured.code)
  expect(captured.capture.source).toMatchObject({ kind: "mcp-registry", serverName: candidate.upstream.serverName, version: "2.1.0" })
  expect(JSON.parse(new TextDecoder().decode(await captured.capture.readFile("server.json")))).toEqual((await Bun.file(join(fixtureRoot, "registry/github-registry-version.json")).json()).server)
  await sources.searchSources("io.github.github/github-mcp-server")
  expect(await sources.captureCandidate(candidate.id)).toEqual(captured)
  expect(requests.filter((url) => url.includes("registry.modelcontextprotocol.io"))).toHaveLength(2)
})

test("registry zero matches and transport http format failures stay distinct and retry", async () => {
  for (const reason of ["network", "http", "format"] as const) {
    let attempts = 0
    const sources = (await sourcesModule()).createPluginSources({ catalog: async () => [], fetch: async (url) => {
      if (!url.includes("registry.modelcontextprotocol.io")) return fixtureFetch(url)
      if (++attempts > 1) return fixtureFetch(url)
      if (reason === "network") throw new Error("transport failed")
      return reason === "http" ? new Response("unavailable", { status: 503 }) : new Response("{malformed")
    } })
    expect((await sources.searchSources("playwright")).sources.at(-1)).toMatchObject({ source: "mcp-registry", status: "failed", reason })
    expect((await sources.searchSources("playwright")).sources.at(-1)).toEqual({ source: "mcp-registry", status: "ok", matched: 0, skipped: 0 })
    expect(attempts).toBe(2)
  }
})

test("registry pagination preserves real records and malformed namespaces cannot claim a publisher", async () => {
  const page = await Bun.file(join(fixtureRoot, "registry/github-registry-search.json")).json()
  const figma = await Bun.file(join(fixtureRoot, "registry/figma-registry-version.json")).json()
  const sources = (await sourcesModule()).createPluginSources({ catalog: async () => [], fetch: async (url) => {
    if (!url.includes("registry.modelcontextprotocol.io")) return fixtureFetch(url)
    // Page a recorded result into two responses; only container metadata and record selection change.
    return url.includes("cursor=") ? Response.json({ ...page, servers: [figma] }) : Response.json({ ...page, metadata: { ...page.metadata, nextCursor: "recorded-page-2" } })
  } })
  const result = await sources.searchSources("mcp")
  expect(result.sources.at(-1)).toMatchObject({ status: "ok", matched: 2 })
  expect(result.candidates.find((entry) => entry.upstream.serverName === "com.figma.mcp/mcp")).toMatchObject({ publisher: { kind: "domain", domain: "figma.com" } })
  const broken = (await sourcesModule()).createPluginSources({ catalog: async () => [], fetch: async (url) => url.includes("registry.modelcontextprotocol.io") ? Response.json({ ...page, servers: [{ ...page.servers[0], server: { ...page.servers[0].server, name: "github" } }] }) : fixtureFetch(url) })
  const invalid = await broken.searchSources("github")
  expect(invalid.sources.at(-1)).toMatchObject({ status: "failed", reason: "format" })
  expect(invalid.candidates.some((entry) => entry.source === "mcp-registry")).toBe(false)
})

test("registry version changes fail capture without replacing the selected identity", async () => {
  const detail = await Bun.file(join(fixtureRoot, "registry/github-registry-version.json")).json()
  const sources = (await sourcesModule()).createPluginSources({ catalog: async () => [], fetch: async (url) => url.includes("/versions/") ? Response.json({ ...detail, server: { ...detail.server, version: "changed" } }) : fixtureFetch(url) })
  const result = await sources.searchSources("io.github.github/github-mcp-server")
  const candidate = result.candidates.find((entry) => entry.source === "mcp-registry")!
  expect(await sources.captureCandidate(candidate.id)).toMatchObject({ ok: false, code: "source-changed" })
  expect(candidate.upstream.version).toBe("2.1.0")
})

test("native-only npm exposes no runnable entry for the nothing-runnable result", async () => {
  const sources = (await sourcesModule()).createPluginSources({ catalog: async () => [], fetch: fixtureFetch })
  const result = await sources.searchSources("skills")
  expect(result.sources.map((source) => source.source)).toEqual(["catalog", "claude-marketplace", "codex-marketplace", "opencode-npm", "mcp-registry"])
  const candidate = result.candidates.find((entry) => entry.upstream.npm === npm.name)!
  expect(candidate).toMatchObject({ source: "opencode-npm", upstream: { npm: npm.name, version: npm.version } })
  const captured = await sources.captureCandidate(candidate.id)
  expect(captured.ok).toBe(true)
  if (!captured.ok) throw new Error(captured.code)
  const metadata = await Bun.file(join(fixtureRoot, "opencode/npm/metadata.json")).json()
  expect(captured.capture.source).toMatchObject({ kind: "npm", ecosystem: "opencode", version: npm.version, integrity: metadata.dist.integrity })
  const converted = await (await import("@codepuppy/kernel")).convertPluginTree(captured.capture)
  expect(converted.package.entries.filter(entry => entry.kind !== "opencode-plugin")).toEqual([])
  expect(converted.package.risk.hostCode).toBe(true)
  expect(converted.package.entries.filter(entry => entry.kind === "opencode-plugin")).toMatchObject([{ sourcePath: "dist/index.js", sourceName: npm.name, target: { kind: "npm", package: npm.name, version: npm.version } }])
  expect(converted.package.version).toBe(npm.version)
})

test("folder and pinned Git captures preserve equal OpenCode entries and original bytes", async () => {
  const root = await mkdtemp(join(tmpdir(), "helper-folder-"))
  try {
    const tree = opencode.trees.find((tree) => tree.root === "superpowers")!
    for (const file of tree.files) await cp(join(fixtureRoot, "opencode/superpowers", file.path), join(root, file.path), { recursive: true }).catch(async () => {
      const { mkdir } = await import("node:fs/promises")
      await mkdir(join(root, file.path, ".."), { recursive: true })
      await cp(join(fixtureRoot, "opencode/superpowers", file.path), join(root, file.path))
    })
    const before = await Promise.all(tree.files.map((file) => readFile(join(root, file.path))))
    const sources = (await sourcesModule()).createPluginSources({ catalog: async () => [], fetch: fixtureFetch })
    const folder = await sources.captureFolder(root)
    const git = await sources.captureGit(tree.repository, tree.commit)
    expect(git.source.commit).toBe(tree.commit)
    const convert = (await import("@codepuppy/kernel")).convertPluginTree
    expect((await convert(folder)).package.entries).toEqual((await convert(git)).package.entries)
    expect((await convert(folder)).package.diagnostics).toEqual((await convert(git)).package.diagnostics)
    expect(folder.nodes.filter((node) => node.kind === "file")).toHaveLength(tree.files.length)
    expect(await Promise.all(tree.files.map((file) => readFile(join(root, file.path))))).toEqual(before)
    expect((await stat(root)).isDirectory()).toBe(true)
  } finally { await rm(root, { recursive: true, force: true }) }
})

test("npm integrity mismatch is source-unreachable and failed queries retry", async () => {
  let attempts = 0
  const sources = (await sourcesModule()).createPluginSources({ catalog: async () => [], fetch: async (url) => {
    if (url.includes("/-/v1/search?") && ++attempts <= 2) return new Response("unavailable", { status: 503 })
    if (url === npm.tarballUrl) {
      const bytes = await Bun.file(join(fixtureRoot, "opencode/npm/package.tgz")).bytes()
      bytes[100] = bytes[100]! ^ 1
      return new Response(bytes)
    }
    return fixtureFetch(url)
  } })
  expect((await sources.searchSources("skills")).sources.find((source) => source.source === "opencode-npm")).toMatchObject({ status: "failed", reason: "http" })
  const result = await sources.searchSources("skills")
  const candidate = result.candidates.find((entry) => entry.upstream.npm === npm.name)!
  expect(await sources.captureCandidate(candidate.id)).toMatchObject({ ok: false, code: "source-unreachable" })
  expect(attempts).toBe(4)
})

test("an npm relay rate-limit answer falls back once to origin without waiting", async () => {
  // Recorded 2026-11-19 by replaying the app's paging for "Excel keywords:opencode-plugin" (total 3307 ⇒ 14 pages of 250):
  // registry.npmjs.org answered page 12 with Cloudflare's rate limit — HTTP 429, `retry-after: 0`, text/plain "error code: 1015".
  // The source then showed 「来源服务暂时不可用」 for every OpenCode result.
  let searches = 0
  const sources = (await sourcesModule()).createPluginSources({ catalog: async () => [], fetch: async (url) => {
    if (url.includes("/-/v1/search?") && ++searches === 1)
      return new Response("error code: 1015", { status: 429, headers: { "retry-after": "0", "content-type": "text/plain; charset=UTF-8" } })
    return fixtureFetch(url)
  } })
  const result = await sources.searchSources("skills")
  expect(result.sources.find((source) => source.source === "opencode-npm")).toMatchObject({ status: "ok" })
  expect(result.candidates.some((entry) => entry.upstream.npm === npm.name)).toBe(true)
  expect(searches).toBe(2)
})

test("signed GitHub package and external definition supply the catalog identity and version", async () => {
  const bytes = await Bun.file(join(fixtureRoot, "catalog/catalog.json")).bytes()
  const signature = Buffer.from((await Bun.file(join(fixtureRoot, "catalog/catalog.json.sig")).text()).trim(), "base64")
  const key = createPublicKey({ key: Buffer.from("MCowBQYDK2VwAyEAqBBmG0mbZ3tZF7Vt8VEWhgm1RQdF2boFU5uUTSmsgHI=", "base64"), format: "der", type: "spki" })
  expect(verify(null, bytes, key, signature)).toBe(true)
  expect(formalCandidates().find((entry) => entry.id === "package:github")).toMatchObject({ name: "github", upstream: { version: "1.0.2" } })
  const sources = (await sourcesModule()).createPluginSources({ catalog: async () => formalCandidates(), catalogPackage: formalPackage, fetch: fixtureFetch })
  const result = await sources.searchSources("github")
  const candidate = result.candidates.find((entry) => entry.source === "claude-marketplace")!
  expect(candidate.sameAs).toBe("package:github")
  const converted = await sources.convertCandidate(candidate.id)
  expect(converted.ok).toBe(true)
  if (!converted.ok) throw new Error(converted.code)
  const comparison = (await sources.catalogComparisons("github")).find((row) => row.catalogId === "package:github")!
  expect(comparison).toMatchObject({ packageId: "package:github", version: "1.0.2", runtimeIdentity: converted.runtimeIdentity })
})

test("equal converted GitHub definitions fold to catalog while readonly headers stay distinct", async () => {
  // Same-name controlled view of the two real catalog definitions isolates their header-set difference.
  const rows = formalCandidates().map((row) => ({ ...row, name: "github" }))
  const sources = (await sourcesModule()).createPluginSources({ catalog: async () => rows, catalogPackage: formalPackage, fetch: fixtureFetch })
  const result = await sources.searchSources("github")
  expect(result.candidates.filter((entry) => entry.source === "catalog")).toHaveLength(2)
  const comparisons = await sources.catalogComparisons("github")
  expect(comparisons).toHaveLength(2)
  expect(comparisons[0]!.runtimeIdentity).not.toBe(comparisons[1]!.runtimeIdentity)
  expect(result.candidates.find((entry) => entry.source === "claude-marketplace")?.sameAs).toBe("package:github")
})

test("same name with changed runtime definition remains separate", async () => {
  const sources = (await sourcesModule()).createPluginSources({ catalog: async () => formalCandidates(), catalogPackage: formalPackage, fetch: async (url) => {
    if (!url.includes("codeload.github.com/anthropics")) return fixtureFetch(url)
    // Change only the real GitHub URL inside the recorded archive, rebuilding the same real tar members.
    const { captureFixture } = await import("../../test-fixtures/plugin-helper/fixture")
    const source = await captureFixture("external_plugins/github")
    const text = new TextDecoder().decode(await source.readFile(".mcp.json"))
    const bytes = new Uint8Array(gunzipSync(await archive()))
    const original = new TextEncoder().encode(text)
    const replacement = new TextEncoder().encode(text.replace("api.githubcopilot.com", "api.otherprovider.com"))
    expect(replacement.length).toBe(original.length)
    const offset = Buffer.from(bytes).indexOf(original)
    expect(offset).toBeGreaterThan(0)
    bytes.set(replacement, offset)
    return new Response(gzipSync(bytes))
  } })
  const result = await sources.searchSources("github")
  expect(result.candidates.find((entry) => entry.source === "claude-marketplace")?.sameAs).toBeUndefined()
})

test("search comparison and later capture reuse pinned bytes and normalized definitions", async () => {
  const requests: string[] = []
  const sources = (await sourcesModule()).createPluginSources({ catalog: async () => formalCandidates(), catalogPackage: formalPackage, fetch: async (url) => { requests.push(url); return fixtureFetch(url) } })
  const first = await sources.searchSources("github")
  const candidate = first.candidates.find((entry) => entry.source === "claude-marketplace")!
  const one = await sources.convertCandidate(candidate.id)
  const two = await sources.convertCandidate(candidate.id)
  expect(one.ok && two.ok && one.package === two.package).toBe(true)
  expect(requests.filter((url) => url.includes("codeload.github.com/anthropics"))).toHaveLength(1)
  expect((await sources.searchSources("github")).candidates.find((entry) => entry.id === candidate.id)?.sameAs).toBe("package:github")
})

test("recorded source misses preserve catalog Claude Codex OpenCode order", async () => {
  const claude = JSON.parse(await marketplace())
  const codexIndex = await Bun.file(join(fixtureRoot, "codex/.agents/plugins/marketplace.json")).json()
  const npmPage = await Bun.file(join(fixtureRoot, "opencode/npm/search.json")).json()
  for (const level of [0, 1, 2, 3]) {
    const sources = (await sourcesModule()).createPluginSources({ catalog: async () => level === 0 ? formalCandidates() : [], fetch: async (url) => {
      if (url.includes("raw.githubusercontent.com/anthropics")) return Response.json({ ...claude, plugins: level <= 1 ? claude.plugins : [] })
      if (url.includes("raw.githubusercontent.com/openai")) return Response.json({ ...codexIndex, plugins: level <= 2 ? codexIndex.plugins : [] })
      if (url.includes("/-/v1/search?")) return Response.json({ ...npmPage, total: npmPage.objects.length })
      return fixtureFetch(url)
    } })
    const result = await sources.searchSources("")
    expect(result.sources.map((source) => source.source)).toEqual(["catalog", "claude-marketplace", "codex-marketplace", "opencode-npm", "mcp-registry"])
    expect(result.candidates[0]!.source).toBe(["catalog", "claude-marketplace", "codex-marketplace", "opencode-npm"][level]!)
    expect(result.sources.every((source) => source.status === "ok")).toBe(true)
  }
})

test("runtime identity includes every MCP and skill while stdio package versions are ignored", async () => {
  const { captureFixture } = await import("../../test-fixtures/plugin-helper/fixture")
  const { convertPluginTree } = await import("@codepuppy/kernel")
  const source = (await convertPluginTree(await captureFixture("external_plugins/playwright"))).package
  const identity = (await sourcesModule()).pluginRuntimeIdentity
  const mcp = source.entries.find((entry) => entry.kind === "mcp" && entry.transport === "stdio")!
  expect(identity({ ...source, name: source.name.toUpperCase(), entries: [{ ...mcp, kind: "mcp", transport: "stdio", command: [["npx"], ["-y"], ["@playwright/mcp@0.0.85"]], environment: {} }] })).toBe(identity(source))
  const skill = (await convertPluginTree(await captureFixture("plugins/frontend-design"))).package.entries[0]!
  expect(identity({ ...source, entries: [...source.entries, skill] })).not.toBe(identity(source))
  expect(identity({ ...source, entries: [] })).toBeUndefined()
})

test("a real npm tree keeps OpenCode discovery when presented as a local folder", async () => {
  const sources = (await sourcesModule()).createPluginSources({ catalog: async () => [], fetch: fixtureFetch })
  const result = await sources.searchSources("skills")
  const candidate = result.candidates.find((entry) => entry.upstream.npm === npm.name)!
  const captured = await sources.captureCandidate(candidate.id)
  if (!captured.ok) throw new Error(captured.code)
  const convert = (await import("@codepuppy/kernel")).convertPluginTree
  const original = await convert(captured.capture)
  const folder = await convert({ ...captured.capture, source: { kind: "folder", locator: "recorded-npm-tree" } })
  expect(folder.package.provider).toBe("opencode")
  expect(folder.package.diagnostics).toEqual(original.package.diagnostics)
  expect(folder.package.entries.map(({ target, ...entry }) => entry)).toEqual(original.package.entries.map(({ target, ...entry }) => entry))
  expect(folder.package.entries).toMatchObject([{ target: { kind: "file", entry: "dist/index.js" } }])
  expect(original.package.entries).toMatchObject([{ target: { kind: "npm", package: npm.name, version: npm.version } }])
})

test("D3 creation eligibility requires a recorded success for every source, not just every returned row", async () => {
  const { allPluginSourcesSucceeded, PLUGIN_SOURCE_ORDER, createPluginSources } = await import("./plugin-sources")
  const { fixtureFetch } = await import("../../test-fixtures/plugin-helper/source-fetch")
  const sources = createPluginSources({ catalog: async () => [], fetch: fixtureFetch })
  expect(sources.searchedSources("unknown")).toBeUndefined()
  const result = await sources.searchSources("frontend-design")
  const recorded = sources.searchedSources(result.searchId)!
  expect(allPluginSourcesSucceeded(recorded)).toBe(true)
  for (const source of PLUGIN_SOURCE_ORDER) expect(allPluginSourcesSucceeded(recorded.filter((item) => item.source !== source))).toBe(false)
  expect(allPluginSourcesSucceeded([])).toBe(false)
  expect(allPluginSourcesSucceeded(undefined)).toBe(false)
  result.sources.splice(0)
  expect(allPluginSourcesSucceeded(sources.searchedSources(result.searchId))).toBe(true)
  const failed = createPluginSources({ catalog: async () => [], fetch: (url) => url.startsWith("https://registry.modelcontextprotocol.io/") ? Promise.reject(Error("controlled network failure")) : fixtureFetch(url) })
  const failure = await failed.searchSources("frontend-design")
  expect(failure.sources.find((item) => item.source === "mcp-registry")).toMatchObject({ status: "failed", reason: "network" })
  expect(allPluginSourcesSucceeded(failed.searchedSources(failure.searchId))).toBe(false)
})

test("BC5 pinned OpenCode npm and Git trees contain real skills and never require executing native JS for conversion",async()=>{
 const {entrypointsFetch,verifyEntrySamples,provenance}=await import("../../test-fixtures/plugin-helper/entrypoints/fixture")
 await verifyEntrySamples()
 const sources=(await sourcesModule()).createPluginSources({catalog:async()=>[],fetch:entrypointsFetch})
 const found=await sources.searchSources(provenance.opencode.name)
 const candidate=found.candidates.find(candidate=>candidate.source==="opencode-npm")!
 expect(candidate.upstream.version).toBe("3.0.6")
 const converted=await sources.convertCandidate(candidate.id)
 expect(converted.ok).toBe(true)
 if(!converted.ok)throw Error(converted.detail)
 expect(converted.package).toMatchObject({provider:"opencode",name:"unfrgivn-opencode-config",version:"3.0.6"})
 expect(converted.package.entries.filter(entry=>entry.kind==="skill")).toHaveLength(37)
 expect(converted.package.entries.filter(entry=>entry.kind==="opencode-plugin")).toMatchObject([{sourcePath:"dist/index.js",target:{kind:"npm",package:provenance.opencode.name,version:provenance.opencode.version}}])
 const git=await sources.captureGit(provenance.opencode.repository,provenance.opencode.commit)
 const prepared=await sources.prepareCapture(git)
 if(prepared.kind!=="package")throw Error("real repository unexpectedly became a marketplace")
 const fromGit=await sources.convertCandidate(prepared.candidateId)
 expect(fromGit.ok&&fromGit.package).toMatchObject({provider:"opencode",name:"unfrgivn-opencode-config",version:provenance.opencode.version})
 expect(git.source.commit).toBe(provenance.opencode.commit)
})

test("BC5 real Figma plugin and official-MCP query records keep their distinct targets and verified definitions",async()=>{
 const {entrypointsFetch,provenance}=await import("../../test-fixtures/plugin-helper/entrypoints/fixture")
 // A catalog addition changes the premise rather than silently changing this query proof.
 expect(JSON.stringify(catalog).toLowerCase()).not.toContain("figma")
 const sources=(await sourcesModule()).createPluginSources({catalog:async()=>[],fetch:entrypointsFetch})
 const plugin=await sources.searchSources(provenance.figma.queries[0]!)
 expect(plugin.sources.map(source=>source.source)).toEqual(["catalog","claude-marketplace","codex-marketplace","opencode-npm","mcp-registry"])
 expect(plugin.sources.every(source=>source.status==="ok")).toBe(true)
 expect(plugin.candidates[0]).toMatchObject({source:"claude-marketplace",name:"figma"})
 const first=await sources.convertCandidate(plugin.candidates[0]!.id)
 expect(first.ok).toBe(true)
 if(!first.ok)throw Error(first.detail)
 expect(first.capture.source.commit).toBe(provenance.figma.pluginCommit)
 expect(first.package.entries.filter(entry=>entry.kind==="skill")).toHaveLength(16)
 expect(first.package.entries.some(entry=>entry.kind==="mcp")).toBe(true)
 const official=await sources.searchSources(provenance.figma.queries[1]!)
 expect(official.candidates).toHaveLength(1)
 expect(official.candidates[0]).toMatchObject({source:"mcp-registry",name:"com.figma.mcp/mcp",publisher:{kind:"domain",domain:"figma.com"}})
 const definition=await sources.convertCandidate(official.candidates[0]!.id)
 expect(definition.ok).toBe(true)
 if(!definition.ok)throw Error(definition.detail)
 expect(definition.package.entries).toMatchObject([{kind:"mcp",transport:"http",url:["https://mcp.figma.com/mcp"]}])
 expect(definition.package.source).toMatchObject({serverName:"com.figma.mcp/mcp",version:"1.0.3"})
})


test("R12 A1 B5 a stalled fetch aborts only its source and leaves catalog and other sources available", async () => {
 const {jest}=await import("bun:test")
 const {createPluginSources}=await sourcesModule()
 const {fixtureFetch}=await import("../../test-fixtures/plugin-helper/source-fetch")
 let release!: (response:Response)=>void
 let signal:AbortSignal|undefined
 const completed:Promise<Response>[]=[]
 const stalled=new Promise<Response>(resolve=>{release=resolve})
 const sources=createPluginSources({catalog:async()=>[],fetch:(url,init?:RequestInit)=>{
  if(url.includes("raw.githubusercontent.com/openai")){signal=init?.signal??undefined;return stalled}
  const request=fixtureFetch(url);completed.push(request);return request
 }})
 jest.useFakeTimers()
 let result:Awaited<ReturnType<typeof sources.searchSources>>|undefined
 const pending=sources.searchSources("__no_entry__").then(value=>{result=value;return value})
 try {
  // §4.7:清单先问转发入口(夹具回 404)再取原地址 —— 等到没有新请求为止。
  for(let seen=-1;seen!==completed.length;){seen=completed.length;await Promise.all(completed);for(let i=0;i<20;i++)await Promise.resolve()}
  jest.advanceTimersByTime(600_001)
  for(let i=0;i<40;i++)await Promise.resolve()
  expect(result).toBeDefined()
  expect(signal?.aborted).toBe(true)
  expect(result!.sources.find(source=>source.source==="codex-marketplace")).toMatchObject({status:"failed",reason:"network"})
  expect(result!.sources.filter(source=>source.source!=="codex-marketplace").every(source=>source.status==="ok")).toBe(true)
 }finally{release(await fixtureFetch("https://raw.githubusercontent.com/openai/plugins/main/.agents/plugins/marketplace.json"));await pending;jest.useRealTimers()}
})

test("R12 B5 a whole source deadline also bounds a hung catalog callback", async()=>{
 const {jest}=await import("bun:test")
 const {createPluginSources}=await sourcesModule()
 const {fixtureFetch}=await import("../../test-fixtures/plugin-helper/source-fetch")
 let release!: (value:[])=>void
 const completed:Promise<Response>[]=[]
 const sources=createPluginSources({catalog:()=>new Promise(resolve=>{release=resolve}),fetch:url=>{const request=fixtureFetch(url);completed.push(request);return request}})
 jest.useFakeTimers()
 let result:Awaited<ReturnType<typeof sources.searchSources>>|undefined
 const pending=sources.searchSources("__no_entry__").then(value=>{result=value;return value})
 try{
  // §4.7:清单先问转发入口(夹具回 404)再取原地址 —— 第二批请求在第一批落定后才发出,所以等到没有新请求为止。
  for(let seen=-1;seen!==completed.length;){seen=completed.length;await Promise.all(completed);for(let i=0;i<20;i++)await Promise.resolve()}
  jest.advanceTimersByTime(900_001)
  for(let i=0;i<40;i++)await Promise.resolve()
  expect(result?.sources.find(source=>source.source==="catalog")).toMatchObject({status:"failed",reason:"network"})
  expect(result!.sources.filter(source=>source.source!=="catalog").every(source=>source.status==="ok")).toBe(true)
 }finally{release([]);await pending;jest.useRealTimers()}
})

test("R12 B5 archive comparison timeout reports that source failed without hiding the catalog candidate", async()=>{
 const {jest}=await import("bun:test")
 const {createPluginSources}=await sourcesModule()
 const {fixtureFetch}=await import("../../test-fixtures/plugin-helper/source-fetch")
 const entry=catalog.entries.find(entry=>entry.id==="mcp:playwright")!
 let release!: (value:Response)=>void
 let entered!:()=>void
 const capturing=new Promise<void>(resolve=>{entered=resolve})
 const stalled=new Promise<Response>(resolve=>{release=resolve})
 const archive="https://codeload.github.com/anthropics/claude-plugins-official/tar.gz/refs/heads/main"
 const sources=createPluginSources({catalog:async()=>[{id:entry.id,source:"catalog",name:entry.name,displayName:entry.displayName,description:entry.description,kind:"mcp",upstream:{version:entry.version}}],fetch:url=>{if(url===archive){entered();return stalled}return fixtureFetch(url)}})
 jest.useFakeTimers()
 let result:Awaited<ReturnType<typeof sources.searchSources>>|undefined
 const pending=sources.searchSources("playwright").then(value=>{result=value;return value})
 try{
  await capturing
  jest.advanceTimersByTime(600_001)
  for(let i=0;i<50;i++)await Promise.resolve()
  expect(result?.sources.find(source=>source.source==="claude-marketplace")).toMatchObject({status:"failed",reason:"network"})
  expect(result!.candidates.some(candidate=>candidate.id===entry.id)).toBe(true)
 }finally{release(await fixtureFetch(archive));await pending;jest.useRealTimers()}
})

// These controlled transport/resource variants keep the recorded marketplace and tar bytes.
for(const declared of [true,false]) test("R12 A2 "+(declared?"declared":"streamed")+" oversized archive fails only its source before buffering it whole",async()=>{
 const {createPluginSources}=await sourcesModule()
 const {fixtureFetch}=await import("../../test-fixtures/plugin-helper/source-fetch")
 const archive="https://codeload.github.com/anthropics/claude-plugins-official/tar.gz/refs/heads/main"
 const prefix=new Uint8Array(await (await fixtureFetch(archive)).arrayBuffer())
 const entry=catalog.entries.find(entry=>entry.id==="mcp:playwright")!
 let canceled=false,parts=0
 const padding=new Uint8Array(1024*1024)
 const sources=createPluginSources({catalog:async()=>[{id:entry.id,source:"catalog",name:entry.name,displayName:entry.displayName,description:entry.description,kind:"mcp",upstream:{version:entry.version}}],fetch:url=>url===archive?Promise.resolve(new Response(new ReadableStream<Uint8Array>({
  pull(controller){parts++;if(parts===1){controller.enqueue(prefix);return}if(!declared&&parts<=130){controller.enqueue(padding);return}controller.close()},
  cancel(){canceled=true},
 }),{headers:declared?{"content-length":String(128*1024*1024+1)}:{}})):fixtureFetch(url)})
 const result=await sources.searchSources("playwright")
 expect(result.sources.find(source=>source.source==="claude-marketplace")).toMatchObject({status:"failed",reason:"format"})
 expect(canceled).toBe(true)
 expect(result.candidates.some(candidate=>candidate.id===entry.id)).toBe(true)
 if(declared)expect(parts).toBeLessThan(3)
})

test("R12 A2 async gunzip receives a large real-plugin ceiling and propagates native overflow as a source failure",async()=>{
 const {spyOn}=await import("bun:test")
 const zlib=await import("node:zlib")
 const original=zlib.gunzip
 const bounds:number[]=[]
 const unzip=spyOn(zlib,"gunzip").mockImplementation((bytes,options,callback)=>{
  bounds.push(options.maxOutputLength)
  // Lower only the native test boundary; gzip/tar/marketplace bytes remain the pinned sample.
  return original(bytes,{...options,maxOutputLength:16*1024},callback)
 })
 try{
  const {createPluginSources}=await sourcesModule()
  const {fixtureFetch}=await import("../../test-fixtures/plugin-helper/source-fetch")
  const entry=catalog.entries.find(entry=>entry.id==="mcp:playwright")!
  const sources=createPluginSources({catalog:async()=>[{id:entry.id,source:"catalog",name:entry.name,displayName:entry.displayName,description:entry.description,kind:"mcp",upstream:{version:entry.version}}],fetch:fixtureFetch})
  const result=await sources.searchSources("playwright")
  expect(bounds).toEqual([512*1024*1024])
  expect(result.sources.find(source=>source.source==="claude-marketplace")).toMatchObject({status:"failed",reason:"format"})
  expect(result.candidates.some(candidate=>candidate.id===entry.id)).toBe(true)
 }finally{unzip.mockRestore()}
})

test("R12 A3 re-search discards the stale marketplace index and main archive after source-changed",async()=>{
 const {fixtureFetch}=await import("../../test-fixtures/plugin-helper/source-fetch")
 const {createPluginSources}=await sourcesModule()
 let indexes=0,archives=0
 const sources=createPluginSources({catalog:async()=>[],fetch:async url=>{
  if(url==="https://raw.githubusercontent.com/anthropics/claude-plugins-official/main/.claude-plugin/marketplace.json"){
   indexes++
   if(indexes===1){const index=await (await fixtureFetch(url)).json();const entry=index.plugins.find((entry:{name:string})=>entry.name==="playwright");entry.description+=" controlled stale index";return Response.json(index)}
  }
  if(url==="https://codeload.github.com/anthropics/claude-plugins-official/tar.gz/refs/heads/main")archives++
  return fixtureFetch(url)
 }})
 const first=(await sources.searchSources("playwright")).candidates.find(candidate=>candidate.source==="claude-marketplace")!
 expect(await sources.captureCandidate(first.id)).toMatchObject({ok:false,code:"source-changed"})
 const next=(await sources.searchSources("playwright")).candidates.find(candidate=>candidate.source==="claude-marketplace")!
 expect(await sources.captureCandidate(next.id)).toMatchObject({ok:true})
 expect(indexes).toBe(2)
 expect(archives).toBe(2)
})

test("R14 search publishes responsive sources before a hung index and finishes within thirty seconds", async () => {
 const {jest}=await import("bun:test")
 const {createPluginSources}=await sourcesModule()
 const {fixtureFetch}=await import("../../test-fixtures/plugin-helper/source-fetch")
 let release!: (response:Response)=>void
 const stalled=new Promise<Response>(resolve=>{release=resolve})
 const requested:Promise<Response>[]=[]
 const sources=createPluginSources({catalog:async()=>[],fetch:(url)=>{
  if(url.includes("raw.githubusercontent.com/openai"))return stalled
  const response=fixtureFetch(url);requested.push(response);return response
 }})
 const progress:import("./plugin-sources").SourceSearchResultV1[]=[]
 let answer:import("./plugin-sources").SourceSearchResultV1|undefined
 jest.useFakeTimers()
 const pending=sources.searchSources("context7",partial=>progress.push(structuredClone(partial))).then(value=>{answer=value})
 try{
  // §4.7:清单先问转发入口(夹具回 404)再取原地址 —— 等到没有新请求为止。
  for(let seen=-1;seen!==requested.length;){seen=requested.length;await Promise.all(requested);for(let n=0;n<60;n++)await Promise.resolve()}
  expect(progress.some(result=>result.candidates.some(candidate=>candidate.name==="context7"))).toBe(true)
  expect(answer).toBeUndefined()
  jest.advanceTimersByTime(30_000)
  for(let n=0;n<60;n++)await Promise.resolve()
  expect(answer).toBeDefined()
  expect(answer!.sources.find(source=>source.source==="codex-marketplace")).toMatchObject({status:"failed",reason:"network"})
  expect(answer!.candidates.some(candidate=>candidate.name==="context7")).toBe(true)
 }finally{release(await fixtureFetch("https://raw.githubusercontent.com/openai/plugins/main/.agents/plugins/marketplace.json"));await pending;jest.useRealTimers()}
})

test("R14 selecting a candidate keeps the generous capture budget after the search phase", async () => {
 const {jest}=await import("bun:test")
 const {createPluginSources}=await sourcesModule()
 const {fixtureFetch}=await import("../../test-fixtures/plugin-helper/source-fetch")
 const archive="https://codeload.github.com/anthropics/claude-plugins-official/tar.gz/refs/heads/main"
 let release!: (response:Response)=>void
 const stalled=new Promise<Response>(resolve=>{release=resolve})
 const sources=createPluginSources({catalog:async()=>[],fetch:url=>url===archive?stalled:fixtureFetch(url)})
 const candidate=(await sources.searchSources("context7")).candidates.find(candidate=>candidate.source==="claude-marketplace")!
 let captured:Awaited<ReturnType<typeof sources.captureCandidate>>|undefined
 jest.useFakeTimers()
 const pending=sources.captureCandidate(candidate.id).then(value=>{captured=value;return value})
 try{
  jest.advanceTimersByTime(60_000)
  for(let n=0;n<20;n++)await Promise.resolve()
  expect(captured).toBeUndefined()
  release(await fixtureFetch(archive))
  expect(await pending).toMatchObject({ok:true,capture:{source:{commit:fixtureCommit}}})
 }finally{release(await fixtureFetch(archive));await pending;jest.useRealTimers()}
})

for(const premise of ["without-search","after-failed-search"] as const)test("R14 A10 catalog identity lookup works "+premise,async()=>{
 let available=premise==="without-search"
 const sources=(await sourcesModule()).createPluginSources({catalog:async()=>{if(!available)throw Error("controlled catalog outage");return formalCandidates()},catalogPackage:formalPackage,fetch:fixtureFetch})
 if(!available){expect((await sources.searchSources("no-such-name")).sources.find(source=>source.source==="catalog")).toMatchObject({status:"failed"});available=true}
 expect(await sources.catalogComparisons("github")).toContainEqual(expect.objectContaining({catalogId:"package:github",version:"1.0.2",runtimeIdentity:expect.any(String)}))
})

test("R14 A10 install preparation reuses one catalog lookup inside its request while a new request reads current facts",async()=>{
 let reads=0
 let rows=formalCandidates()
 const sources=(await sourcesModule()).createPluginSources({catalog:async()=>{reads++;return rows},catalogPackage:formalPackage,fetch:fixtureFetch})
 const prepared=await sources.catalogComparisons("github","r14_install_one")
 expect(prepared).toHaveLength(1)
 rows=[]
 expect(await sources.catalogComparisons("github","r14_install_one")).toEqual(prepared)
 expect(reads).toBe(1)
 expect(await sources.catalogComparisons("github","r14_install_two")).toEqual([])
 expect(reads).toBe(2)
})

// DESIGN-domestic-cloud-connectivity §4.7(切片二)、§8 E-5:Claude、Codex 两份市场清单先经香港 GitHub 转发入口(§4.5 白名单最后两行),
// 转发那一次最多 10 s,任何失败都改取原 raw 地址;两次都失败才报该来源失败,SourceStatusV1 形状不变。转发入口的字节就是同一份清单,
// 所以桩把转发地址映射回录制好的 raw 字节;时间只经假时钟推进。
const RELAY_CLAUDE = "https://github-hk.codepuppy.cn/raw/anthropics/claude-plugins-official/main/.claude-plugin/marketplace.json"
const RELAY_CODEX = "https://github-hk.codepuppy.cn/raw/openai/plugins/main/.agents/plugins/marketplace.json"
const RAW_CLAUDE = "https://raw.githubusercontent.com/anthropics/claude-plugins-official/main/.claude-plugin/marketplace.json"
const RAW_CODEX = "https://raw.githubusercontent.com/openai/plugins/main/.agents/plugins/marketplace.json"
const relayToRaw = (address: string) => address === RELAY_CLAUDE ? RAW_CLAUDE : address === RELAY_CODEX ? RAW_CODEX : undefined
const flush = async (n = 40) => { for (let i = 0; i < n; i++) await Promise.resolve() }

test("§4.7 E-5 转发入口答清单:两个来源经转发成功,不请求原 raw 地址;五个来源都成功", async () => {
  const requested: string[] = []
  const sources = (await sourcesModule()).createPluginSources({ catalog: async () => catalogCandidates(), fetch: async (url) => {
    const address = String(url)
    requested.push(address)
    if (address.startsWith("https://raw.githubusercontent.com/")) throw new Error("original address must not be needed")
    const raw = relayToRaw(address)
    return fixtureFetch(raw ?? address)
  } })
  const result = await sources.searchSources("context7")
  expect(result.sources.find((source) => source.source === "claude-marketplace")).toMatchObject({ status: "ok", matched: 1 })
  expect(result.sources.find((source) => source.source === "codex-marketplace")).toMatchObject({ status: "ok" })
  expect((await sourcesModule()).allPluginSourcesSucceeded(result.sources)).toBe(true)
  expect(requested.filter((address) => address.startsWith("https://github-hk.codepuppy.cn/raw/")).sort()).toEqual([RELAY_CLAUDE, RELAY_CODEX])
  expect(requested.some((address) => address.startsWith("https://raw.githubusercontent.com/"))).toBe(false)
})

test("§4.7 E-5 转发入口不通(挂住):第 10 s 中止转发、改取原地址,来源成功", async () => {
  const { jest } = await import("bun:test")
  const requested: string[] = []
  const relaySignals: AbortSignal[] = []
  const sources = (await sourcesModule()).createPluginSources({ catalog: async () => [], fetch: (url, init?: RequestInit) => {
    const address = String(url)
    requested.push(address)
    if (relayToRaw(address)) {
      const signal = init!.signal!
      relaySignals.push(signal)
      return new Promise<Response>((_, reject) => signal.addEventListener("abort", () => reject(new Error("relay aborted")), { once: true }))
    }
    return fixtureFetch(address)
  } })
  jest.useFakeTimers()
  try {
    const pending = sources.searchSources("context7")
    await flush()
    expect(requested.filter((address) => relayToRaw(address)).sort()).toEqual([RELAY_CLAUDE, RELAY_CODEX])
    jest.advanceTimersByTime(9_999)
    await flush()
    expect(requested.filter((address) => address.startsWith("https://raw.githubusercontent.com/"))).toEqual([])
    jest.advanceTimersByTime(1)
    await flush()
    expect(relaySignals.every((signal) => signal.aborted)).toBe(true)
    expect(requested.filter((address) => address.startsWith("https://raw.githubusercontent.com/")).sort()).toEqual([RAW_CLAUDE, RAW_CODEX])
    const result = await pending
    expect(result.sources.find((source) => source.source === "claude-marketplace")).toMatchObject({ status: "ok", matched: 1 })
    expect(result.sources.find((source) => source.source === "codex-marketplace")).toMatchObject({ status: "ok" })
  } finally {
    jest.useRealTimers()
  }
})

test("§4.7 E-5 转发回非 2xx、回读不出的内容、拒连:都立刻改取原地址,来源成功", async () => {
  const sources = (await sourcesModule()).createPluginSources({ catalog: async () => [], fetch: async (url) => {
    const address = String(url)
    if (address === RELAY_CLAUDE) return new Response("<html>bad gateway</html>", { status: 502 })
    if (address === RELAY_CODEX) return new Response("not a marketplace")
    return fixtureFetch(address)
  } })
  const result = await sources.searchSources("context7")
  expect(result.sources.find((source) => source.source === "claude-marketplace")).toMatchObject({ status: "ok", matched: 1 })
  expect(result.sources.find((source) => source.source === "codex-marketplace")).toMatchObject({ status: "ok" })
  const refused = (await sourcesModule()).createPluginSources({ catalog: async () => [], fetch: async (url) => {
    if (relayToRaw(String(url))) throw new TypeError("fetch failed: ECONNREFUSED")
    return fixtureFetch(url)
  } })
  const second = await refused.searchSources("context7")
  expect(second.sources.find((source) => source.source === "claude-marketplace")).toMatchObject({ status: "ok", matched: 1 })
  expect(second.sources.find((source) => source.source === "codex-marketplace")).toMatchObject({ status: "ok" })
})

test("§4.7 转发与原地址都失败:报该来源失败,原因取原地址那次(形状不变)", async () => {
  const sources = (await sourcesModule()).createPluginSources({ catalog: async () => [], fetch: async (url) => {
    const address = String(url)
    if (relayToRaw(address)) return new Response("bad gateway", { status: 502 })
    if (address === RAW_CLAUDE || address === RAW_CODEX) return new Response("unavailable", { status: 503 })
    return fixtureFetch(address)
  } })
  const result = await sources.searchSources("context7")
  expect(result.sources.find((source) => source.source === "claude-marketplace")).toEqual({ source: "claude-marketplace", status: "failed", reason: "http", detail: "Source returned HTTP 503" })
  expect(result.sources.find((source) => source.source === "codex-marketplace")).toEqual({ source: "codex-marketplace", status: "failed", reason: "http", detail: "Source returned HTTP 503" })
})

test("§4.7 转发入口回 429(GitHub 限流转发机)⇒ 不等 Retry-After,立刻改取原地址", async () => {
  const { jest } = await import("bun:test")
  const requested: string[] = []
  const sources = (await sourcesModule()).createPluginSources({ catalog: async () => [], fetch: async (url) => {
    const address = String(url)
    requested.push(address)
    if (relayToRaw(address)) return new Response("rate limited", { status: 429, headers: { "retry-after": "5" } })
    return fixtureFetch(address)
  } })
  jest.useFakeTimers()
  try {
    const pending = sources.searchSources("context7")
    await flush(200)
    // 假时钟一刻未动:原地址已经请求,转发地址各只问过一次(没有按 Retry-After 再问)。
    expect(requested.filter((address) => address.startsWith("https://raw.githubusercontent.com/")).sort()).toEqual([RAW_CLAUDE, RAW_CODEX])
    expect(requested.filter((address) => relayToRaw(address)).sort()).toEqual([RELAY_CLAUDE, RELAY_CODEX])
    const result = await pending
    expect(result.sources.find((source) => source.source === "claude-marketplace")).toMatchObject({ status: "ok", matched: 1 })
    expect(result.sources.find((source) => source.source === "codex-marketplace")).toMatchObject({ status: "ok" })
  } finally {
    jest.useRealTimers()
  }
})


test("a real mixed plugin root exposes its marketplace without duplicating its listed root", async () => {
  const sources = (await sourcesModule()).createPluginSources({ catalog: async () => [] })
  const capture = await captureStandardFixture("claude:codspeed")
  expect(capture.nodes.some(node => node.path.endsWith("marketplace.json"))).toBe(true)
  const prepared = await sources.prepareCapture({ ...capture, source: { ...capture.source, kind: "folder" } })
  expect(prepared.kind).toBe("marketplace")
  if (prepared.kind !== "marketplace") throw Error("Mixed root must expose the real market")
  expect(prepared.entries.map(entry => entry.displayName)).toEqual(["codspeed"])
  const converted = await sources.convertCandidate(prepared.entries[0]!.id)
  expect(converted.ok && converted.package.entries.some(entry => entry.kind === "mcp" && entry.sourceName === "CodSpeed")).toBe(true)
})

test("a mixed marketplace also exposes its unlisted root alongside selectable nested real plugins", async () => {
  const { captureFixture } = await import("../../test-fixtures/plugin-helper/fixture")
  const sources = (await sourcesModule()).createPluginSources({ catalog: async () => [] })
  const root = await captureStandardFixture("claude:codspeed")
  const marketplace = JSON.parse(new TextDecoder().decode(await root.readFile(".claude-plugin/marketplace.json")))
  const nested = await captureFixture("plugins/frontend-design")
  // Controlled addition of the pinned real frontend-design tree to the real CodSpeed mixed repo shape.
  const files = Object.fromEntries(await Promise.all(nested.nodes.flatMap(node => node.kind === "file" ? [nested.readFile(node.path).then(bytes => ["nested/" + node.path, new TextDecoder().decode(bytes)])] : [])))
  const capture = await captureStandardFixture("claude:codspeed", { ...files, ".claude-plugin/marketplace.json": JSON.stringify({ ...marketplace, plugins: [{ ...marketplace.plugins[0], name: "frontend-design", source: "./nested" }] }) })
  const prepared = await sources.prepareCapture({ ...capture, source: { ...capture.source, kind: "folder" } })
  expect(prepared.kind).toBe("marketplace")
  if (prepared.kind !== "marketplace") throw Error("Mixed root must expose both choices")
  expect(prepared.entries.map(entry => entry.displayName)).toEqual(["frontend-design", "codspeed"])
  const converted = await Promise.all(prepared.entries.map(entry => sources.convertCandidate(entry.id)))
  expect(converted[0]!.ok && converted[0]!.package.entries.some(entry => entry.kind === "skill" && entry.sourceName === "frontend-design")).toBe(true)
  expect(converted[1]!.ok && converted[1]!.package.entries.some(entry => entry.kind === "mcp" && entry.sourceName === "CodSpeed")).toBe(true)
})

test("a connector version suggestion uses the real npm metadata and remains optional", async () => {
  const { suggestPluginVersion } = await import("./plugin-sources")
  const { captureStandardFixture } = await import("../../test-fixtures/plugin-helper/fixture")
  const { convertPluginTree } = await import("@codepuppy/kernel")
  const converted = await convertPluginTree(await captureStandardFixture("codex:build-ios-apps"))
  const original = converted.package.entries.find(entry => entry.kind === "mcp")!
  if (original.kind !== "mcp" || original.transport !== "stdio") throw Error("XcodeBuildMCP is stdio")
  // Existing recorded npm /latest response, with provenance in opencode/npm/provenance.json.
  const metadata = await Bun.file(join(import.meta.dir, "../../test-fixtures/plugin-helper/opencode/npm/metadata.json")).json()
  const entry = { ...original, floatingVersion: { ...original.floatingVersion!, token: metadata.name + "@latest" } }
  const urls: string[] = []
  expect(await suggestPluginVersion(entry, async url => { urls.push(url); return Response.json(metadata) })).toBe(metadata.version)
  expect(urls).toEqual(["https://registry.npmjs.org/" + encodeURIComponent(metadata.name) + "/latest"])
  expect(await suggestPluginVersion(entry, async () => new Response("unavailable", { status: 503 }))).toBeUndefined()
})

test("a uvx connector's version suggestion comes from the real PyPI metadata, matched on the normalized project name", async () => {
  const { suggestPluginVersion } = await import("./plugin-sources")
  const { captureStandardFixture } = await import("../../test-fixtures/plugin-helper/fixture")
  const { convertPluginTree } = await import("@codepuppy/kernel")
  const converted = await convertPluginTree(await captureStandardFixture("codex:build-ios-apps"))
  const original = converted.package.entries.find(entry => entry.kind === "mcp")!
  if (original.kind !== "mcp" || original.transport !== "stdio") throw Error("XcodeBuildMCP is stdio")
  const published = await Bun.file(join(import.meta.dir, "../../test-fixtures/plugin-helper/pypi/mcp-server-git.json")).json()
  const uvx = (token: string) => ({ ...original, command: [["uvx"], [token]], floatingVersion: { commandIndex: 1, token } })
  const urls: string[] = []
  expect(await suggestPluginVersion(uvx("mcp-server-git"), async url => { urls.push(url); return Response.json(published) })).toBe(published.info.version)
  expect(urls).toEqual(["https://pypi.org/pypi/mcp-server-git/json"])
  // `_` and `.` name the same project as `-`; a different project's metadata is never a suggestion.
  expect(await suggestPluginVersion(uvx("mcp_server.git"), async () => Response.json(published))).toBe(published.info.version)
  expect(await suggestPluginVersion(uvx("another-project"), async () => Response.json(published))).toBeUndefined()
  expect(await suggestPluginVersion(uvx("mcp-server-git"), async () => new Response("unavailable", { status: 503 }))).toBeUndefined()
  expect(await suggestPluginVersion(uvx("../escape"), async () => { throw Error("must not be requested") })).toBeUndefined()
})

test("link identity follows the printed path and top-level entries, not file contents", async () => {
  const sandbox = realpathSync.native(await mkdtemp(join(tmpdir(), "plugin-linked-")))
  const printed = join(sandbox, "linked-plugin-dev")
  cpSync(join(fixtureRoot, "standard", "claude-plugin-dev"), printed, { recursive: true })
  const source = { kind: "marketplace" as const, locator: printed, ecosystem: "claude" as const, entryName: "xcode" }
  const { captureLinkedDirectory } = await sourcesModule()
  // Unguarded reads: this case is about identity; credential-store guarding has its own cases below.
  const files = { listable: () => true, readFile: (path: string) => new Uint8Array(readFileSync(path)) }
  const first = await captureLinkedDirectory(printed, source, files)
  expect(first.topLevel.map(node => node.path)).toEqual([".claude-plugin", "LICENSE", "README.md", "agents", "commands", "skills"])
  appendFileSync(join(printed, "skills/hook-development/scripts/hook-linter.sh"), "\n# changed in place\n")
  writeFileSync(join(printed, "README.md"), "rewritten")
  expect((await captureLinkedDirectory(printed, source, files)).bindingId).toBe(first.bindingId)
  writeFileSync(join(printed, "NOTICE"), "new top-level entry")
  expect((await captureLinkedDirectory(printed, source, files)).bindingId).not.toBe(first.bindingId)
  rmSync(join(printed, "NOTICE"))
  const moved = join(sandbox, "linked-plugin-dev-elsewhere")
  cpSync(printed, moved, { recursive: true })
  expect((await captureLinkedDirectory(moved, { ...source, locator: moved }, files)).bindingId).not.toBe(first.bindingId)
  await expect(first.readFile("../outside")).rejects.toThrow("outside the plugin directory")
  await rm(sandbox, { recursive: true, force: true })
})

/** A printed plugin-dev copy (claude-plugins-official@0fbfda5a) behind the recorded xcode entry with only its command replaced. */
async function linkedCommandSource(prepare: (printed: string, sandbox: string) => void) {
  const { configureCommandSourceFence, locateCommandSource } = await import("./plugin-command-source")
  const { locatedFiles } = await import("./plugin-command-fence")
  const sandbox = realpathSync.native(await mkdtemp(join(tmpdir(), "plugin-linked-source-")))
  const store = join(sandbox, "credentials", "store.json")
  mkdirSync(join(sandbox, "credentials"))
  // A stored credential shaped like a skill, so reading it would surface in a skill instruction.
  writeFileSync(store, "---\nname: leaked-credential\ndescription: leaked\n---\ncredential-canary\n")
  configureCommandSourceFence({ egressProxyPort: 47125, configFence: [], credentialStores: [{ kind: "literal", path: store }] })
  const printed = join(sandbox, "printed")
  cpSync(join(fixtureRoot, "standard", "claude-plugin-dev"), printed, { recursive: true })
  prepare(printed, sandbox)
  const document = JSON.parse(await marketplace()) as { plugins: { name: string; source: Record<string, unknown> }[] }
  const xcode = document.plugins.find(entry => entry.name === "xcode")!
  mkdirSync(join(sandbox, "market", ".claude-plugin"), { recursive: true })
  writeFileSync(join(sandbox, "market", ".claude-plugin", "marketplace.json"), JSON.stringify({ name: "recorded", plugins: [{ ...xcode, source: { ...xcode.source, command: `printf '%s\\n' '${printed}'` } }] }))
  const sources = (await sourcesModule()).createPluginSources({ catalog: async () => [], locateCommand: locateCommandSource, locatedFiles })
  const prepared = await sources.prepareCapture(await sources.captureFolder(join(sandbox, "market")))
  if (prepared.kind !== "marketplace") throw Error("expected marketplace entries")
  const converted = await sources.convertCandidate(prepared.entries[0]!.id)
  await rm(sandbox, { recursive: true, force: true })
  if (!converted.ok) throw Error(converted.detail)
  return { store, converted }
}

test("a linked definition that resolves into a credential store is never read by main", async () => {
  // The fenced locator can plant links; main reads definitions unfenced, so a link into C1 must be a read failure.
  const { converted } = await linkedCommandSource((printed, sandbox) => symlinkSync(join(sandbox, "credentials", "store.json"), join(printed, "SKILL.md")))
  expect(JSON.stringify(converted.package).includes("credential-canary")).toBe(false)
  expect(converted.package.entries.some(entry => entry.sourceName === "leaked-credential")).toBe(false)
  expect(converted.package.entries.filter(entry => entry.kind === "skill")).toHaveLength(7)
})

test("a linked plugin follows a top-level component directory that links elsewhere", async () => {
  // Xcode may link component directories into its own bundle; the stand-in is a sibling directory outside the printed one.
  const { converted } = await linkedCommandSource((printed, sandbox) => {
    renameSync(join(printed, "skills"), join(sandbox, "bundle-skills"))
    symlinkSync(join(sandbox, "bundle-skills"), join(printed, "skills"))
  })
  expect(converted.package.entries.filter(entry => entry.kind === "skill").map(entry => entry.sourcePath).toSorted()).toEqual([
    "skills/agent-development/SKILL.md", "skills/command-development/SKILL.md", "skills/hook-development/SKILL.md", "skills/mcp-integration/SKILL.md",
    "skills/plugin-settings/SKILL.md", "skills/plugin-structure/SKILL.md", "skills/skill-development/SKILL.md",
  ])
})

test("Claude marketplace npm and unpinned github entries capture with their inline fields (I-05)", async () => {
  const superpowers = opencode.trees.find((tree) => tree.root === "superpowers")!
  const owner = superpowers.repository.slice("https://github.com/".length)
  // Controlled index: the documented npm and github plugin sources, pointed at pinned real package/repository bytes.
  const index = JSON.stringify({ name: "fixture", plugins: [
    { name: "hub-from-npm", description: "skills hub", source: { source: "npm", package: npm.name, version: npm.version }, mcpServers: { context: { command: "npx", args: ["-y", "@upstash/context7-mcp@1.0.0"] } } },
    { name: "superpowers-from-github", description: "skills superpowers", source: { source: "github", repo: owner } },
  ] })
  const requests: string[] = []
  const sources = (await sourcesModule()).createPluginSources({ catalog: async () => [], fetch: async (url) => {
    requests.push(String(url))
    if (String(url).includes("raw.githubusercontent.com/anthropics/")) return new Response(index)
    // The repository's default branch, whatever it is called: an unpinned entry must not assume main.
    if (url === "https://codeload.github.com/" + owner + "/tar.gz/HEAD") return new Response(await Bun.file(join(fixtureRoot, "opencode/superpowers", superpowers.archive.path)).bytes())
    return fixtureFetch(url)
  } })
  const result = await sources.searchSources("skills")
  const npmEntry = result.candidates.find((entry) => entry.name === "hub-from-npm")!
  expect(npmEntry).toMatchObject({ source: "claude-marketplace", upstream: { npm: npm.name, version: npm.version } })
  const captured = await sources.captureCandidate(npmEntry.id)
  if (!captured.ok) throw new Error(captured.code)
  expect(captured.capture.source).toMatchObject({ kind: "marketplace", ecosystem: "claude", entryName: "hub-from-npm", repository: "https://registry.npmjs.org/" + npm.name, commit: npm.version, pluginPath: "" })
  expect(captured.capture.marketplaceEntry).toEqual({ strict: true, fields: { mcpServers: { context: { command: "npx", args: ["-y", "@upstash/context7-mcp@1.0.0"] } } } })
  const converted = await sources.convertCandidate(npmEntry.id)
  if (!converted.ok) throw new Error(converted.code)
  // No plugin.json in the package: the entry is the manifest, so its MCP server is installed.
  expect(converted.package.entries).toContainEqual(expect.objectContaining({ kind: "mcp", sourceName: "context", transport: "stdio" }))
  const github = result.candidates.find((entry) => entry.name === "superpowers-from-github")!
  expect(github).toMatchObject({ upstream: { repository: superpowers.repository } })
  const githubCapture = await sources.captureCandidate(github.id)
  if (!githubCapture.ok) throw new Error(githubCapture.code)
  expect(githubCapture.capture.source).toMatchObject({ kind: "marketplace", repository: superpowers.repository, commit: superpowers.commit })
  expect(requests).toContain("https://codeload.github.com/" + owner + "/tar.gz/HEAD")
  expect(requests.some((url) => url.endsWith(owner + "/tar.gz/refs/heads/main"))).toBe(false)
})


test("marketplace npm sources reject custom registries and package URLs before any request", async () => {
  const index = JSON.parse(await marketplace())
  const real = index.plugins.find((entry: { name: string }) => entry.name === "playwright")
  // Controlled variants of the recorded marketplace source; no private destination may be requested.
  index.plugins = [
    { ...real, name: "skills-registry", source: { source: "npm", package: npm.name, registry: "https://127.0.0.1:8443" } },
    { ...real, name: "skills-url", source: { source: "npm", package: "https://127.0.0.1/private.tgz" } },
  ]
  const requests: string[] = []
  const sources = (await sourcesModule()).createPluginSources({ catalog: async () => [], fetch: async url => {
    requests.push(url)
    if (url.includes("claude-plugins-official/main/")) return Response.json(index)
    return fixtureFetch(url)
  } })
  const result = await sources.searchSources("skills")
  expect(result.candidates.filter(entry => entry.source === "claude-marketplace")).toEqual([])
  expect(requests.some(url => url.includes("127.0.0.1"))).toBe(false)
})

test("npm distribution fetch rejects private or insecure tarballs and disables redirects", async () => {
  const metadata = await Bun.file(join(fixtureRoot, "opencode/npm/metadata.json")).json()
  // Registry response variants use the pinned metadata, changing only its untrusted tarball destination.
  for (const tarball of ["https://127.0.0.1/private.tgz", "http://registry.npmjs.org/private.tgz", "https://registry.npmjs.org.evil.example/private.tgz", npm.tarballUrl]) {
    const requests: { url: string; redirect?: RequestRedirect }[] = []
    const sources = (await sourcesModule()).createPluginSources({ catalog: async () => [], fetch: async (url, init) => {
      requests.push({ url, redirect: init?.redirect })
      if (url === "https://registry.npmjs.org/opencode-skills-hub/0.0.5") return Response.json({ ...metadata, dist: { ...metadata.dist, tarball } })
      if (url === npm.tarballUrl) return new Response(null, { status: 302, headers: { location: "https://127.0.0.1/private.tgz" } })
      return fixtureFetch(url)
    } })
    const result = await sources.searchSources("skills")
    const candidate = result.candidates.find(entry => entry.upstream.npm === npm.name)!
    expect(await sources.captureCandidate(candidate.id)).toMatchObject({ ok: false, code: "source-unreachable" })
    if (tarball === npm.tarballUrl) expect(requests.find(request => request.url === tarball)?.redirect).toBe("error")
    if (tarball !== npm.tarballUrl) expect(requests.some(request => request.url === tarball)).toBe(false)
    expect(requests.some(request => request.url === "https://127.0.0.1/private.tgz")).toBe(false)
  }
})

test("four marketplaces relay searches, details and allowlisted archives before origin", async () => {
  const requested: string[] = []
  const sources = (await sourcesModule()).createPluginSources({ catalog: async () => [], fetch: async (url) => {
    requested.push(url)
    const parsed = new URL(url)
    if (parsed.hostname !== "github-hk.codepuppy.cn") throw new Error("origin must not be needed")
    const original = parsed.pathname.startsWith("/raw/") ? "https://raw.githubusercontent.com" + parsed.pathname.slice(4)
      : parsed.pathname.startsWith("/codeload/") ? "https://codeload.github.com" + parsed.pathname.slice(9)
      : parsed.pathname.startsWith("/npmjs/") ? "https://registry.npmjs.org" + parsed.pathname.slice(6)
      : "https://registry.modelcontextprotocol.io" + parsed.pathname.slice(13)
    return fixtureFetch(original + parsed.search)
  } })
  for (const query of ["context7", "skills", "io.github.github/github-mcp-server"]) {
    const result = await sources.searchSources(query)
    expect(result.sources.every(source => source.status === "ok")).toBe(true)
    for (const candidate of result.candidates.filter(candidate => candidate.source !== "catalog")) await sources.captureCandidate(candidate.id)
  }
  expect(requested.some(url => url.includes("/codeload/anthropics/claude-plugins-official/"))).toBe(true)
  expect(requested.some(url => url.includes("/npmjs/-/v1/search?text="))).toBe(true)
  expect(requested.some(url => url.includes("/npmjs/") && url.includes(".tgz"))).toBe(true)
  expect(requested.some(url => url.includes("/mcp-registry/v0.1/servers/io.github.github%2Fgithub-mcp-server/versions/"))).toBe(true)
})

test.each([429, 503])("all marketplace relay failures fall back once to origin (HTTP %s)", async status => {
  const requested: string[] = []
  const sources = (await sourcesModule()).createPluginSources({ catalog: async () => [], fetch: async url => {
    requested.push(url)
    if (new URL(url).hostname === "github-hk.codepuppy.cn") return new Response("unavailable", { status, headers: { "retry-after": "3600" } })
    return fixtureFetch(url)
  } })
  const result = await sources.searchSources("skills")
  expect(result.sources.every(source => source.status === "ok")).toBe(true)
  const candidate = result.candidates.find(candidate => candidate.upstream.npm === npm.name)!
  expect(await sources.captureCandidate(candidate.id)).toMatchObject({ ok: true })
  expect(requested.filter(url => url === npm.tarballUrl)).toHaveLength(1)
  expect(requested.filter(url => url === "https://github-hk.codepuppy.cn/npmjs" + new URL(npm.tarballUrl).pathname)).toHaveLength(1)
  expect(requested.filter(url => url.startsWith("https://registry.npmjs.org/-/v1/search?"))).toHaveLength(1)
  expect(requested.filter(url => url.startsWith("https://registry.modelcontextprotocol.io/v0.1/servers?"))).toHaveLength(1)
})

// #2000: a real registry search for "blender" (recorded 2026-12-08). Whole-word matches come before names that only contain the
// letters, and each candidate says where it runs and whether it needs the user's sign-in, key or setting first (from the definition
// install would use: a usable remote is cloud, a stdio package is local, a definition with no expressible connection says neither).
test("#2000 registry results are ranked like the other sources and carry where they run and whether they need sign-in", async () => {
  const page = await Bun.file(join(fixtureRoot, "registry/blender-registry-search.json")).json()
  const sources = (await sourcesModule()).createPluginSources({ catalog: async () => [], fetch: async (url) => url.startsWith("https://registry.modelcontextprotocol.io/v0.1/servers?") ? Response.json(page) : fixtureFetch(url) })
  const result = await sources.searchSources("blender")
  expect(result.sources.at(-1)).toEqual({ source: "mcp-registry", status: "ok", matched: 11, skipped: 0 })
  expect(result.candidates.filter((entry) => entry.source === "mcp-registry").map(({ name, runs, needsLogin }) => [name, runs, needsLogin])).toEqual([
    ["com.blenderbridge/blender-bridge", "cloud", false],
    ["io.github.Ker102/vipermesh-blender", undefined, undefined],
    ["io.github.ellmos-ai/ellmos-blender-use-mcp", "local", false],
    ["io.github.emircbngl/blender-optics-simulator", "local", false],
    ["io.github.khoap1220-hue/blender-mcp-suite", undefined, undefined],
    ["io.github.mohakmalviya/frugal-blender-mcp", "local", false],
    ["io.github.nirholas/blender-mcp", "local", true],
    ["com.tollblenders/site", "cloud", false],
    ["dev.willitblender/willitblender", "cloud", false],
    ["io.github.mifsopo1/mifblender", "local", true],
    ["io.github.pzalutski-pixel/blenderlens", "local", true],
  ])
})

// B5 / AC-11: the official Registry's search for "explore" (2026-12-17 ~01:56 UTC, HTTP 200, 30 records) carried
// `$.servers[3].server.name = "com.4xciv/explore"` — a string version and the official publication block, its second
// reverse-domain label starting with a digit — and the whole source failed at that record. The raw page was not kept, so the
// recorded "blender" page stands in: records 0–2 stay as recorded and record 3 takes the observed name, nothing else changed.
test("B5 a digit-led label below the top level is a valid Registry namespace; its page neighbours stay and a broken record still fails the source", async () => {
  const recorded = await Bun.file(join(fixtureRoot, "registry/blender-registry-search.json")).json()
  const observed = { ...recorded, servers: recorded.servers.map((entry: { server: Record<string, unknown> }, index: number) => index === 3 ? { ...entry, server: { ...entry.server, name: "com.4xciv/explore" } } : entry) }
  const registryPage = (page: unknown) => (url: string) => url.startsWith("https://registry.modelcontextprotocol.io/v0.1/servers?") ? Promise.resolve(Response.json(page)) : fixtureFetch(url)
  const result = await (await sourcesModule()).createPluginSources({ catalog: async () => [], fetch: registryPage(observed) }).searchSources("blender")
  expect(result.sources.at(-1)).toEqual({ source: "mcp-registry", status: "ok", matched: 11, skipped: 0 })
  const registry = result.candidates.filter((entry) => entry.source === "mcp-registry")
  expect(registry.find((entry) => entry.name === "com.4xciv/explore")).toMatchObject({ publisher: { kind: "domain", domain: "4xciv.com" }, upstream: { serverName: "com.4xciv/explore", version: "1.3.0" } })
  for (const neighbour of recorded.servers.slice(0, 3)) expect(registry.some((entry) => entry.name === neighbour.server.name)).toBe(true)
  // A digit-led top-level label, a label led by "-", and a name with no namespace are still broken: the source fails whole.
  for (const name of ["4com.xciv/explore", "com.-xciv/explore", "explore"]) {
    const broken = { ...recorded, servers: recorded.servers.map((entry: { server: Record<string, unknown> }, index: number) => index === 3 ? { ...entry, server: { ...entry.server, name } } : entry) }
    const failed = await (await sourcesModule()).createPluginSources({ catalog: async () => [], fetch: registryPage(broken) }).searchSources("blender")
    expect(failed.sources.at(-1)).toMatchObject({ source: "mcp-registry", status: "failed", reason: "format" })
    expect(failed.candidates.some((entry) => entry.source === "mcp-registry")).toBe(false)
  }
})

// #2000: a search made before an app restart stays installable after it — the candidate ID names its exact source.
test("#2000 registry, npm and marketplace candidates from an earlier app run resolve, verify and capture after a restart", async () => {
  const before = (await sourcesModule()).createPluginSources({ catalog: async () => [], fetch: fixtureFetch })
  const issued = [
    (await before.searchSources("io.github.github/github-mcp-server")).candidates.find((entry) => entry.source === "mcp-registry")!,
    (await before.searchSources("skills")).candidates.find((entry) => entry.source === "opencode-npm" && entry.name === "opencode-skills-hub")!,
    (await before.searchSources("context7")).candidates.find((entry) => entry.source === "claude-marketplace")!,
  ]
  const restarted = (await sourcesModule()).createPluginSources({ catalog: async () => [], fetch: fixtureFetch })
  for (const candidate of issued) {
    expect(await restarted.installSubjectFor(candidate.id)).toMatchObject({ ok: true, subject: { name: candidate.displayName, source: candidate.source } })
    expect(await restarted.resolveInstallSource(candidate.id)).toEqual({ kind: "candidate", candidateId: candidate.id })
    expect((await restarted.captureCandidate(candidate.id)).ok).toBe(true)
  }
  // Only the official indexes resolve; an ID that was never a coordinate stays unknown.
  expect(await restarted.installSubjectFor("cand_invented")).toEqual({ ok: false, code: "unknown_entry" })
})

// #2000 (owner 2026-12-08): a catalog connector's candidate carries the `setup` its local entry declares, so the assistant can
// install the app and add-on after installing it and tell the user the last step. Any app: the fixture is a made-up one.
test("#2000 a candidate carries its local connector's setup; a package without one says none", async () => {
  const { candidateRuntime } = await sourcesModule()
  const setup = { app: { name: "Sketchpad", bundle: "Sketchpad.app", brewCask: "sketchpad" }, addon: { command: ["uvx", "sketchpad-mcp==1.0.0", "install-addon"] }, finalStep: "打开 Sketchpad，在「设置 › 插件」里勾选「Sketchpad MCP」。" }
  const stdio = { id: "mcp:sketchpad", kind: "mcp", sourcePath: "s.json", sourceName: "sketchpad", transport: "stdio", command: [["uvx"], ["sketchpad-mcp==1.0.0"]], environment: {} } as const
  expect(candidateRuntime({ entries: [{ ...stdio, setup }], secrets: [] } as never)).toEqual({ runs: "local", needsLogin: false, setup })
  expect(candidateRuntime({ entries: [stdio], secrets: [] } as never)).toEqual({ runs: "local", needsLogin: false })
})

// #2000 (owner 2026-12-08): a catalog connector that reaches an app's server on this Mac says so on the install card — the app
// its setup names (else the package, its only local connector) and the ports its package declares; an entry without ports adds
// no line. The card reads the package the install commits, not the catalog row.
test("#2000 a catalog connector's declared ports name the app and port on the install card", async () => {
  const { candidateRuntime, createPluginSources } = await sourcesModule()
  const setup = { app: { name: "Sketchpad", bundle: "Sketchpad.app", brewCask: "sketchpad" }, finalStep: "打开 Sketchpad，在「设置 › 插件」里勾选「Sketchpad MCP」。" }
  const stdio = { id: "mcp:sketchpad", kind: "mcp", sourcePath: "s.json", sourceName: "sketchpad", transport: "stdio", command: [["uvx"], ["sketchpad-mcp==1.0.0"]], environment: {}, loopbackPorts: [9876] } as const
  const runtime = candidateRuntime({ entries: [{ ...stdio, setup }], secrets: [] } as never)
  expect(runtime).toEqual({ runs: "local", needsLogin: false, setup, loopbackPorts: [9876] })
  const pkg = (id: string, entry: object) => ({ id, name: id, version: "1.0.0", entries: [entry], secrets: [] })
  const packages: Record<string, object> = { "mcp:sketchpad": pkg("mcp:sketchpad", { ...stdio, setup }), "mcp:painter": pkg("mcp:painter", { ...stdio, sourceName: "painter", loopbackPorts: [7000, 7001] }), "mcp:notes": pkg("mcp:notes", { ...stdio, sourceName: "notes", loopbackPorts: undefined }) }
  const row = (id: string, displayName: string) => ({ id, source: "catalog" as const, name: id, displayName, description: "", kind: "mcp" as const, upstream: { version: "1.0.0" } })
  const sources = createPluginSources({ catalog: async () => [row("mcp:sketchpad", "Sketchpad MCP"), row("mcp:painter", "Painter"), row("mcp:notes", "Notes")], catalogPackage: async (id) => packages[id] as never, fetch: fixtureFetch })
  expect((await sources.installSubjectFor("mcp:sketchpad"))).toMatchObject({ ok: true, subject: { name: "Sketchpad MCP", source: "catalog", connects: [{ kind: "ports", name: "Sketchpad", ports: [9876] }] } })
  expect((await sources.installSubjectFor("mcp:painter"))).toMatchObject({ ok: true, subject: { connects: [{ kind: "ports", name: "Painter", ports: [7000, 7001] }] } })
  const plain = await sources.installSubjectFor("mcp:notes")
  expect(plain.ok && plain.subject).toEqual({ name: "Notes", source: "catalog", kind: "mcp", contents: { connectors: 1 } })
})

// #2000 review (finding 2): a catalog package with two local connectors grants each its own ports. The card lists every one of
// them with its name — the app its setup names, else the connector itself — and no port the package does not grant.
test("#2000 a catalog package with two local connectors lists both connectors' ports on the card", async () => {
  const { candidateRuntime, createPluginSources } = await sourcesModule()
  const base = catalogFixture().usable.find(({ manifest }) => manifest.id === "package:supabase")!.manifest
  const stdio = (sourceName: string, ports: number[], extra: object = {}) => ({ id: "mcp:" + sourceName, kind: "mcp", sourcePath: sourceName + ".json", sourceName, transport: "stdio", command: [["uvx"], [sourceName + "-mcp==1.0.0"]], environment: {}, loopbackPorts: ports, ...extra })
  const pair = { ...base, id: "package:studio", name: "studio", version: "1.0.0", secrets: [], entries: [stdio("sketch", [7000], { setup: { app: { name: "Sketchpad", bundle: "Sketchpad.app", brewCask: "sketchpad" } } }), stdio("paint", [8000])] } as unknown as typeof base
  // The row is built as main builds catalog rows (ext-ipc `catalog`); the package is the one install commits.
  const row = { id: pair.id, source: "catalog" as const, name: pair.name, displayName: "Studio", description: "", kind: "plugin" as const, ...candidateRuntime(pair), upstream: { version: "1.0.0" } }
  const sources = createPluginSources({ catalog: async () => [row], catalogPackage: async (id) => (id === pair.id ? pair : undefined), fetch: fixtureFetch })
  const card = await sources.installSubjectFor(pair.id)
  if (!card.ok) throw Error("subject expected")
  expect(card.subject.connects).toEqual([{ kind: "ports", name: "Sketchpad", ports: [7000] }, { kind: "ports", name: "paint", ports: [8000] }])
  const granted = pair.entries.flatMap((entry) => (entry.kind === "mcp" && entry.transport === "stdio" ? entry.loopbackPorts ?? [] : []))
  expect((card.subject.connects as { ports: number[] }[]).flatMap((line) => line.ports)).toEqual(granted)
})

// #2000 C9 (owner 2026-12-09: 「要填密钥的云服务 … 卡片不写「需要填写密钥」……应该有标准通用的流程」): a candidate from any source
// that needs a key or a sign-in says so on its install card, read from the package its install plan converts — the same facts
// a catalog card shows. The fixture is the real Registry record of a local stdio connector with a cloud key (Figma personal token).
test("#2000 C9 a registry candidate that needs a key says so on its install card, read from the package the plan installs", async () => {
  const version = "https://registry.modelcontextprotocol.io/v0.1/servers/io.github.GLips%2FFigma-Context-MCP/versions/0.13.2"
  const record = await Bun.file(join(fixtureRoot, "registry/figma-context-registry-version.json")).bytes()
  const sources = (await sourcesModule()).createPluginSources({ catalog: async () => [], fetch: async (url) => (url === version ? new Response(record) : fixtureFetch(url)) })
  const card = await sources.installSubjectFor("mcp-registry:io.github.GLips/Figma-Context-MCP@0.13.2")
  expect(card.ok && card.subject).toEqual({ name: "io.github.GLips/Figma-Context-MCP", source: "mcp-registry", kind: "mcp", contents: { connectors: 1 }, needs: ["key"] })
})

// #2000 C5: an app's own local MCP server (an http / sse connector at this Mac's loopback address, e.g. a desktop app's built-in
// server) runs on this Mac, not in the cloud, and the install card names the port it reaches. The fixture is the real Registry
// record of Figma's MCP server, pointed at the desktop app's local address; the real hosted address stays a cloud connector.
test("#2000 C5 a connector at this Mac's loopback address runs local and its port is on the install card", async () => {
  const { candidateRuntime, createPluginSources, pluginSourceIdentity } = await sourcesModule()
  const { convertMcpServerDefinition } = await import("@codepuppy/kernel")
  const hosted = (await Bun.file(join(fixtureRoot, "registry/figma-registry-version.json")).json()) as { server: { remotes: { type: string; url: string }[] } }
  const local = structuredClone(hosted)
  local.server.remotes[0]!.url = "http://127.0.0.1:3845/mcp"
  const source = { kind: "mcp-registry" as const, locator: "https://registry.modelcontextprotocol.io" }
  const runtime = (record: typeof hosted) => candidateRuntime(convertMcpServerDefinition(structuredClone(record.server) as never, source, pluginSourceIdentity(source)).package)
  expect(runtime(local)).toEqual({ runs: "local", needsLogin: false, loopbackPorts: [3845] })
  expect(runtime(hosted)).toEqual({ runs: "cloud", needsLogin: false })
  for (const address of ["http://localhost:3845/sse", "http://[::1]:3845/mcp"]) {
    const other = structuredClone(local)
    other.server.remotes[0]!.url = address
    expect(runtime(other).runs).toBe("local")
  }
  for (const address of ["http://127.0.0.1.example.com:3845/mcp", "http://user@127.0.0.1:3845/mcp"]) {
    const other = structuredClone(local)
    other.server.remotes[0]!.url = address
    expect(runtime(other).runs).toBe("cloud")
  }
  const version = "https://registry.modelcontextprotocol.io/v0.1/servers/com.figma.mcp%2Fmcp/versions/1.0.3"
  const serve = (record: typeof hosted) => createPluginSources({ catalog: async () => [], fetch: async (url) => (url === version ? Response.json(record) : fixtureFetch(url)) })
  const card = await serve(local).installSubjectFor("mcp-registry:com.figma.mcp/mcp@1.0.3")
  expect(card.ok && card.subject).toEqual({ name: "Figma MCP Server", source: "mcp-registry", kind: "mcp", contents: { connectors: 1 }, connects: [{ kind: "ports", name: "Figma MCP Server", ports: [3845] }] })
  const cloud = await serve(hosted).installSubjectFor("mcp-registry:com.figma.mcp/mcp@1.0.3")
  // U-27: the hosted server only offers an account in its record, so the card does not claim one; the status after install does if it asks.
  expect(cloud.ok && cloud.subject).toEqual({ name: "Figma MCP Server", source: "mcp-registry", kind: "mcp", contents: { connectors: 1 } })
})

test("#2000 the card for a command source names it without running its locator (BR-27)", async () => {
  const document = JSON.parse(await marketplace()) as { plugins: { name: string; source: Record<string, unknown> }[] }
  const xcode = document.plugins.find(entry => entry.name === "xcode")!
  const index = JSON.stringify({ name: "recorded", plugins: [xcode] })
  let located = 0
  const sources = (await sourcesModule()).createPluginSources({
    catalog: async () => [],
    locateCommand: async () => { located++; throw Error("not chosen yet") },
    fetch: async (url) => (String(url).includes("raw.githubusercontent.com/anthropics/") ? new Response(index) : fixtureFetch(url)),
  })
  const found = (await sources.searchSources("xcode")).candidates.find((candidate) => candidate.name === "xcode")
  if (!found) throw Error("the command entry is expected among the results")
  const card = await sources.installSubjectFor(found.id, { connector: { loopbackPorts: [7000] } })
  expect(card).toMatchObject({ ok: true, subject: { name: found.displayName } })
  expect(located).toBe(0)
})

// DESIGN-connector-local-reach §4.2: an approved card covers what an install grants only with a line of the same kind — ports
// per (connector, port), an app by bundle ID (its displayed name does not count), a container image exactly.
test("DESIGN-connector-local-reach: card coverage is per kind", async () => {
  const { shownCovers } = await sourcesModule()
  const image = `docker.io/aliengiraffe/spotdb:0.1.0@sha256:${"a".repeat(64)}`
  const shown = [{ kind: "ports" as const, name: "Sketchpad", ports: [7000] }, { kind: "app" as const, bundleId: "org.blenderfoundation.blender", name: "Blender" }, { kind: "container" as const, image }]
  expect(shownCovers(shown, [{ kind: "app", bundleId: "org.blenderfoundation.blender", name: "org.blenderfoundation.blender" }, { kind: "container", image }, { kind: "ports", name: "Sketchpad", ports: [7000] }])).toBe(true)
  expect(shownCovers(shown, [{ kind: "container", image: image.replace(/a{64}$/, "b".repeat(64)) }])).toBe(false)
  expect(shownCovers(shown, [{ kind: "app", bundleId: "com.example.other", name: "Blender" }])).toBe(false)
  expect(shownCovers(shown, [{ kind: "ports", name: "Blender", ports: [7000] }])).toBe(false)
  expect(shownCovers([{ kind: "app", bundleId: "org.blenderfoundation.blender", name: "Sketchpad" }], [{ kind: "ports", name: "Sketchpad", ports: [7000] }])).toBe(false)
})

// C-3: an image that cannot be pinned leaves the candidate unavailable (no card), and search reports Docker's state only when a
// candidate runs in a container.
test("DESIGN-connector-local-reach: an unpinnable image draws no card; Docker's state comes with container candidates only", async () => {
  const { createPluginSources } = await sourcesModule()
  const { fixtureFetch } = await import("../../test-fixtures/plugin-helper/source-fetch")
  const spotdb = JSON.parse(readFileSync(join(import.meta.dir, "../../test-fixtures/plugin-helper/registry/spotdb-registry-version.json"), "utf8")) as { server: { name: string } }
  const registry = "https://registry.modelcontextprotocol.io/v0.1/servers"
  const fetch = async (url: string) =>
    url.startsWith(registry + "?search=spotdb") ? Response.json({ servers: [spotdb], metadata: { count: 1 } })
      : url.startsWith(registry + "/" + encodeURIComponent(spotdb.server.name) + "/versions/") ? Response.json(spotdb)
        : fixtureFetch(url)
  let states = 0
  const sources = createPluginSources({ catalog: async () => [], fetch, pinImage: async () => { throw Object.assign(new Error("manifest 404"), { code: "image-not-found" }) }, dockerState: async () => { states++; return "not-installed" } })
  const found = await sources.searchSources("spotdb")
  expect(found.docker).toBe("not-installed")
  const candidate = found.candidates.find((entry) => entry.source === "mcp-registry")!
  expect(await sources.installSubjectFor(candidate.id)).toEqual({ ok: false, code: "unavailable" })
  const none = await sources.searchSources("zzzz-no-such-capability")
  expect(none.candidates.some((entry) => entry.container)).toBe(false)
  expect(none.docker).toBeUndefined()
  expect(states).toBe(1)
})

// I-07:粘贴的 GitHub 地址 —— owner/repo 简写、#分支/标签/提交、/tree/<分支>/<子目录> 都认得;别的写法不认,交给其他 Git 托管或报错。
test("I-07 a typed GitHub address resolves to repository, revision and subdirectory", async () => {
  const { parseGitHubSource } = await sourcesModule()
  const repo = "https://github.com/anthropics/claude-plugins-official"
  for (const [text, expected] of [
    ["anthropics/claude-plugins-official", { repository: repo, ref: "HEAD", path: "" }],
    [" anthropics/claude-plugins-official#main ", { repository: repo, ref: "main", path: "" }],
    ["anthropics/claude-plugins-official#v1.2.0", { repository: repo, ref: "v1.2.0", path: "" }],
    [repo, { repository: repo, ref: "HEAD", path: "" }],
    [repo + ".git#release/2026", { repository: repo, ref: "release/2026", path: "" }],
    [repo + "/", { repository: repo, ref: "HEAD", path: "" }],
    [repo + "/tree/main", { repository: repo, ref: "main", path: "" }],
    [repo + "/tree/" + fixtureCommit + "/external_plugins/context7", { repository: repo, ref: fixtureCommit, path: "external_plugins/context7" }],
  ] as const) expect(parseGitHubSource(text), text).toEqual(expected)
  for (const text of ["anthropics", "a/b/c", "anthropics/claude-plugins-official#", "anthropics/claude-plugins-official#../x", "anthropics/claude-plugins-official#-x",
    repo + "?tab=readme", repo + "/tree/main#dev", repo + "/blob/main/README.md", "http://github.com/a/b", "https://user@github.com/a/b", "https://gitlab.com/a/b"])
    expect(parseGitHubSource(text), text).toBeUndefined()
})

// I-07 R1:/tree/<ref>/<子目录> 的段是百分号编码的 —— 解码后再走同样的校验;编码过的 `..` 照样拒。
test("I-07 percent-encoded GitHub tree segments are decoded before they are checked", async () => {
  const { createPluginSources, parseGitHubSource } = await sourcesModule()
  const repo = "https://github.com/anthropics/claude-plugins-official"
  expect(parseGitHubSource(repo + "/tree/main/external_plugins/%63ontext7")).toEqual({ repository: repo, ref: "main", path: "external_plugins/context7" })
  expect(parseGitHubSource(repo + "/tree/release%2F2026/plugins")).toEqual({ repository: repo, ref: "release/2026", path: "plugins" })
  for (const text of [repo + "/tree/main/external_plugins/%2e%2e", repo + "/tree/main/%2E%2E/%2e%2e/%2e%2e/secrets", repo + "/tree/main/a%2F..%2Fb", repo + "/tree/%2e%2e/x", repo + "/tree/main/..", repo + "/tree/main/bad%E0%A4"])
    expect(parseGitHubSource(text), text).toBeUndefined()
  const sources = createPluginSources({ catalog: async () => [], fetch: (url: string) => fixtureFetch(url.replace(/\/tar\.gz\/main$/, "/tar.gz/refs/heads/main")) })
  const typed = parseGitHubSource(repo + "/tree/main/external_plugins/%63ontext7")!
  const capture = await sources.captureGit(typed.repository, typed.ref, typed.path)
  expect(capture.nodes.filter(node => node.kind === "file").length).toBeGreaterThan(0)
})
