import { afterEach, expect, mock, test } from "bun:test"
import { transformAsync } from "@babel/core"
import presetTypescript from "@babel/preset-typescript"
import { GlobalRegistrator } from "@happy-dom/global-registrator"
import presetSolid from "babel-preset-solid"
import { createPluginSources } from "../src/main/plugin-sources"
import { fixtureFetch } from "../test-fixtures/plugin-helper/source-fetch"
import { rendererCatalogFixture } from "../test-fixtures/catalog-v2/fixture"
const catalog = await rendererCatalogFixture()
import type { SourceSearchResultV1 } from "../src/main/plugin-sources"

// Third-party bytes are the pinned A fixtures. These are main's own display DTOs.
const actual = catalog.entries.find((entry) => entry.id === "mcp:playwright")!
const sources = createPluginSources({
  catalog: async () => [
    {
      id: actual.id,
      source: "catalog",
      name: actual.name,
      displayName: actual.displayName,
      description: actual.description,
      kind: "mcp",
      upstream: { version: actual.version },
    },
  ],
  fetch: fixtureFetch,
})
const recorded = await sources.searchSources("playwright")
GlobalRegistrator.register()
const solid = await import("solid-js/dist/solid.js")
mock.module("solid-js", () => solid)
const web = await import("solid-js/web/dist/web.js")
mock.module("solid-js/web", () => web)
Bun.plugin({
  name: "plugin-source-results-dom",
  setup(builder) {
    builder.onLoad({ filter: /packages\/ui-mac\/src\/.*\.tsx$/ }, async (args) => {
      const result = await transformAsync(await Bun.file(args.path).text(), {
        filename: args.path,
        presets: [
          [presetSolid, { generate: "dom", hydratable: false }],
          [presetTypescript, { allExtensions: true, isTSX: true, onlyRemoveTypeImports: true }],
        ],
      })
      return { contents: result?.code ?? "", loader: "js" }
    })
  },
})
const { PluginSourceResults } = await import("../src/renderer/extensions/plugin-source-results")
const { setLocale } = await import("../src/renderer/i18n")
setLocale("zh")
const disposers: (() => void)[] = []
afterEach(() => {
  while (disposers.length) disposers.pop()!()
  document.body.innerHTML = ""
})
const flush = async () => {
  for (let n = 0; n < 6; n++) await new Promise((resolve) => setTimeout(resolve, 0))
}
function mount(over: Partial<Parameters<typeof PluginSourceResults>[0]> = {}) {
  const node = document.createElement("div")
  document.body.append(node)
  disposers.push(
    web.render(
      () =>
        solid.createComponent(PluginSourceResults, {
          query: "playwright",
          search: async () => structuredClone(recorded),
          install: async () => ({ ok: false, code: "unknown-id", detail: "not installed" }),
          installedMenu: () => undefined,
          ...over,
        }),
      node,
    ),
  )
  return node
}

test("BC1 main order, distinct same-name identities and real sources survive rendering; only selected ID installs", async () => {
  const requests: string[] = []
  const node = mount({
    install: async (candidate) => {
      requests.push(candidate.id)
      return { ok: false, code: "unknown-id", detail: "main candidate expired" }
    },
  })
  await flush()
  expect(
    [...node.querySelectorAll("[data-source-candidate]")].map((node) => node.getAttribute("data-source-candidate")),
  ).toEqual(recorded.candidates.map((candidate) => candidate.id))
  expect(node.textContent).toContain("Claude 插件市场")
  expect(node.textContent).toContain("定制中心")
  expect(node.querySelectorAll("button")).toHaveLength(2)
  node.querySelectorAll<HTMLButtonElement>("button")[1]!.click()
  await flush()
  expect(requests).toEqual([recorded.candidates[1]!.id])
  expect(node.textContent).toContain("该条目已不可用，请重新搜索。")
  expect(node.textContent).not.toContain("main candidate expired")
  expect(node.querySelectorAll('[role="dialog"]')).toHaveLength(0)
})

test("BC1 only main-proved sameAs folds; installed candidate renders the existing package menu", async () => {
  const answer = structuredClone(recorded)
  answer.candidates[1]!.sameAs = answer.candidates[0]!.id
  answer.candidates[0]!.installed = { packageId: "package-real-main-id", enabled: true }
  const managed: string[] = []
  const node = mount({
    search: async () => answer,
    installedMenu: (packageId) => {
      managed.push(packageId)
      return "existing menu"
    },
  })
  await flush()
  expect(node.querySelectorAll("[data-source-candidate]")).toHaveLength(1)
  expect(node.textContent).toContain("existing menu")
  expect(managed).toEqual(["package-real-main-id"])
  expect(node.querySelector("button")).toBeNull()
})

test("BC1 late search replies cannot replace the current query or leave stale rows actionable", async () => {
  const [query, setQuery] = solid.createSignal("first")
  const pending = new Map<string, (answer: SourceSearchResultV1) => void>()
  const node = document.createElement("div")
  document.body.append(node)
  disposers.push(
    web.render(
      () =>
        solid.createComponent(PluginSourceResults, {
          get query() {
            return query()
          },
          search: (query) => new Promise((resolve) => pending.set(query, resolve)),
          install: async () => {
            throw Error("no install")
          },
          installedMenu: () => undefined,
        }),
      node,
    ),
  )
  setQuery("second")
  // The stale-reply proof starts after the debounced second query is actually sent.
  await new Promise(resolve => setTimeout(resolve, 260))
  const answer = structuredClone(recorded)
  answer.query = "second"
  answer.candidates[0]!.displayName = "current result"
  pending.get("second")!(answer)
  await flush()
  expect(node.textContent).toContain("current result")
  pending.get("first")!({ ...recorded, query: "first" })
  await flush()
  expect(node.textContent).toContain("current result")
  expect(node.textContent).not.toContain("正在查找 first")
})

test("BC1 per-source failure stays visible alongside good results and is never reported as no matches", async () => {
  const answer = structuredClone(recorded)
  answer.sources[1] = {
    source: "claude-marketplace",
    status: "failed",
    reason: "network",
    detail: "source connection failed",
  }
  const node = mount({ search: async () => answer })
  await flush()
  expect(node.textContent).toContain("Claude 插件市场")
  expect(node.textContent).toContain("网络连接失败，请重试。")
  expect(node.textContent).not.toContain("source connection failed")
  expect(node.querySelectorAll("[data-source-candidate]")).toHaveLength(recorded.candidates.length)
})

test("BC1 an empty failed source does not claim a completed no-match search", async () => {
  const answer = structuredClone(recorded)
  answer.candidates = []
  answer.sources[1] = { source: "claude-marketplace", status: "failed", reason: "http", detail: "HTTP 503" }
  const failed = mount({ search: async () => answer })
  await flush()
  expect(failed.textContent).toContain("来源服务暂时不可用，请重试。")
  expect(failed.textContent).not.toContain("HTTP 503")
  expect(failed.textContent).not.toContain("本次查询没有匹配条目")
  const empty = mount({ search: async () => ({ ...answer, sources: answer.sources.map(source => ({ source: source.source, status: "ok", matched: 0, skipped: 0 })) }) })
  await flush()
  expect(empty.textContent).toContain("本次查询没有匹配条目")
})

test("a failed marketplace source command is shown with the command and its actual error", async () => {
  // main's detail for the recorded xcode entry on a Mac without Xcode (install-from-source.test.ts real-xcrun case).
  const detail = 'Command "xcrun agent plugin path --plugin-format claude" exited with 72: xcrun: error: unable to find utility "agent", not a developer tool or in PATH'
  const node = mount({ install: async () => ({ ok: false, code: "source-unreachable", detail }) })
  await flush()
  node.querySelectorAll<HTMLButtonElement>("button")[1]!.click()
  await flush()
  const row = node.querySelector(".codepuppy-ext-card-err")!
  expect(row.textContent).toContain("未能读取插件来源，请重试。")
  expect(row.textContent).toContain(detail)
  expect(node.querySelectorAll('[role="dialog"]')).toHaveLength(0)
})

test("other source failures keep only the localized sentence", async () => {
  const node = mount({ install: async () => ({ ok: false, code: "source-unreachable", detail: "Selected source could not be captured" }) })
  await flush()
  node.querySelectorAll<HTMLButtonElement>("button")[1]!.click()
  await flush()
  expect(node.querySelector(".codepuppy-ext-card-err")!.textContent).toBe("未能读取插件来源，请重试。")
})

test("BC1 an IPC rejection stays an inline failure and never renders an old result", async () => {
  const failed = mount({ search: async () => { throw Error("transport unavailable") } })
  await flush()
  expect(failed.textContent).toContain("未能查询来源")
  expect(failed.querySelectorAll("[data-source-candidate]")).toHaveLength(0)
})


// DESIGN-v033-plugins-preview-office §4.6(`#1950`):整体失败与单个来源失败都带「重试」,重试同一查询。
test("#1950 a whole-search failure offers retry, which reruns the same query and shows its results", async () => {
  const queries: string[] = []
  const node = mount({
    search: async (query) => {
      queries.push(query)
      if (queries.length === 1) throw Error("transport unavailable")
      return structuredClone(recorded)
    },
  })
  await flush()
  expect(node.textContent).toContain("未能查询来源")
  const retry = node.querySelectorAll<HTMLButtonElement>("[data-source-retry]")
  expect(retry).toHaveLength(1)
  expect(retry[0]!.textContent).toContain("重试")
  retry[0]!.click()
  await flush()
  expect(queries).toEqual(["playwright", "playwright"])
  expect(node.textContent).not.toContain("未能查询来源")
  expect(node.querySelector("[data-source-retry]")).toBeNull()
  expect(node.querySelectorAll("[data-source-candidate]")).toHaveLength(recorded.candidates.length)
})

test("#1950 a single failed source offers retry of the same query beside the good results", async () => {
  const queries: string[] = []
  const node = mount({
    search: async (query) => {
      queries.push(query)
      const answer = structuredClone(recorded)
      if (queries.length === 1) answer.sources[1] = { source: "claude-marketplace", status: "failed", reason: "network", detail: "source connection failed" }
      return answer
    },
  })
  await flush()
  expect(node.textContent).toContain("网络连接失败，请重试。")
  expect(node.querySelectorAll("[data-source-candidate]")).toHaveLength(recorded.candidates.length)
  const retry = node.querySelectorAll<HTMLButtonElement>("[data-source-retry]")
  expect(retry).toHaveLength(1)
  retry[0]!.click()
  await flush()
  expect(queries).toEqual(["playwright", "playwright"])
  expect(node.textContent).not.toContain("网络连接失败，请重试。")
  expect(node.querySelector("[data-source-retry]")).toBeNull()
})

test("R12 B5 typing coalesces source queries without delaying the initial search",async()=>{
 const {jest}=await import("bun:test")
 const queries:string[]=[]
 const [query,setQuery]=solid.createSignal("initial")
 jest.useFakeTimers()
 try{
  const node=document.createElement("div")
  document.body.append(node)
  disposers.push(web.render(()=>solid.createComponent(PluginSourceResults,{get query(){return query()},search:async value=>{queries.push(value);return {...structuredClone(recorded),query:value}},install:async()=>({ok:false,code:"unknown-id",detail:"fixture"}),installedMenu:()=>undefined}),node))
  await Promise.resolve()
  expect(queries).toEqual(["initial"])
  setQuery("pl")
  jest.advanceTimersByTime(249)
  await Promise.resolve()
  expect(queries).toEqual(["initial"])
  setQuery("playwright")
  jest.advanceTimersByTime(250)
  await Promise.resolve()
  expect(queries).toEqual(["initial","playwright"])
 }finally{jest.useRealTimers()}
})

test("R14 hub shows a responding real source while another source index is still hung", async () => {
 let release!: (response:Response)=>void
 const stalled=new Promise<Response>(resolve=>{release=resolve})
 const sources=createPluginSources({catalog:async()=>[],fetch:url=>url.includes("raw.githubusercontent.com/openai")?stalled:fixtureFetch(url)})
 try{
  const node=mount({query:"context7",search:(query,progress)=>sources.searchSources(query,progress)})
  await flush()
  expect(node.textContent).toContain("context7")
  expect(node.querySelector('[data-source-candidate]')).not.toBeNull()
  expect(node.textContent).toContain("Claude 插件市场")
  expect(node.textContent).toContain("正在查找")
 }finally{release(await fixtureFetch("https://raw.githubusercontent.com/openai/plugins/main/.agents/plugins/marketplace.json"));await flush()}
})

test("R14 B12 a real third-party plus has no unreviewed default-off message or installation confirmation", async () => {
 const candidate=recorded.candidates.find(candidate=>candidate.source==="claude-marketplace")!
 const calls:string[]=[]
 const node=mount({install:async selected=>{calls.push(selected.id);return {ok:true,packageId:"claude:"+selected.name,displayName:selected.displayName,source:{kind:"marketplace",ecosystem:"claude",repository:selected.upstream.repository!,commit:selected.upstream.commit!,path:selected.upstream.path!,entryName:selected.name},installed:[],notRunning:[]}},installedMenu:()=>"installed package menu"})
 await flush()
 node.querySelector<HTMLButtonElement>(`[data-source-candidate="${candidate.id}"] button`)!.click()
 await flush()
 expect(calls).toEqual([candidate.id])
 expect(document.body.textContent).not.toContain("未经审核，装好后默认关闭")
 expect(document.querySelector('[role="dialog"]')).toBeNull()
 expect(node.textContent).toContain("installed package menu")
})

test("third-party entries without artwork use the customization center's visible fallback", async () => {
  const node = mount()
  await flush()
  const candidate = recorded.candidates.find(row => row.source === "claude-marketplace")!
  const icon = node.querySelector<HTMLElement>(`[data-source-candidate="${candidate.id}"] .codepuppy-ext-kit-ic`)!
  expect(icon).toBeInstanceOf(HTMLElement)
  expect(icon.textContent).toBe("P")
  expect(icon.style.background).not.toBe("")
})

// B5 / AC-11:官方目录的现场名字(`$.servers[3].server.name = "com.4xciv/explore"`,2026-12-17 公开查询)放进已录制的
// "blender" 页面第 4 条,其余字节不动;真 main 解析后与同页邻居一起出现在列表里。
const { fixtureRoot } = await import("../test-fixtures/plugin-helper/fixture")
const { join } = await import("node:path")
const blenderPage = await Bun.file(join(fixtureRoot, "registry/blender-registry-search.json")).json()
const registryPage = (name: string) => ({ ...blenderPage, servers: blenderPage.servers.map((entry: { server: Record<string, unknown> }, index: number) => index === 3 ? { ...entry, server: { ...entry.server, name } } : entry) })
const registrySearch = (page: unknown) => createPluginSources({ catalog: async () => [], fetch: (url) => url.startsWith("https://registry.modelcontextprotocol.io/v0.1/servers?") ? Promise.resolve(Response.json(page)) : fixtureFetch(url) })

test("B5 AC-11 the observed digit-led official MCP entry renders beside its page neighbours", async () => {
  const sources = registrySearch(registryPage("com.4xciv/explore"))
  const node = mount({ query: "blender", search: (query, progress) => sources.searchSources(query, progress) })
  await flush()
  await new Promise(resolve => setTimeout(resolve, 50))
  await flush()
  const shown = [...node.querySelectorAll("[data-source-candidate]")].map(row => row.getAttribute("data-source-candidate"))
  expect(shown).toContain("mcp-registry:com.4xciv/explore@1.3.0")
  for (const neighbour of blenderPage.servers.slice(0, 3)) expect(shown).toContain(`mcp-registry:${neighbour.server.name}@${neighbour.server.version}`)
  expect(node.querySelector("[data-source-failure]")).toBeNull()
})

test("B5 AC-11 retrying the same query keeps the other sources' shown results until each settles again", async () => {
  const calls: { progress?: (result: SourceSearchResultV1) => void; resolve: (answer: SourceSearchResultV1) => void }[] = []
  const node = mount({ search: (_query, progress) => new Promise(resolve => calls.push({ progress, resolve })) })
  await flush()
  const first = structuredClone(recorded)
  first.sources[4] = { source: "mcp-registry", status: "failed", reason: "format", detail: "Registry namespace is invalid" }
  calls[0]!.resolve(first)
  await flush()
  expect(node.querySelector('[data-source-failure="mcp-registry"]')).not.toBeNull()
  expect(node.querySelectorAll("[data-source-candidate]")).toHaveLength(recorded.candidates.length)
  node.querySelector<HTMLButtonElement>('[data-source-failure="mcp-registry"] [data-source-retry]')!.click()
  await flush()
  // The retry has not heard from any source yet: everything that was shown stays, the retry says so, nothing claims empty.
  expect(calls).toHaveLength(2)
  expect(node.querySelectorAll("[data-source-candidate]")).toHaveLength(recorded.candidates.length)
  expect(node.querySelector("[data-source-retrying]")?.textContent).toBe("正在按原词重试，其余来源已显示的结果保留。")
  expect(node.textContent).not.toContain("本次查询没有匹配条目")
  // Only the catalog has answered this time: the Claude marketplace row from the earlier answer is still there, once.
  calls[1]!.progress?.({ ...structuredClone(recorded), sources: [recorded.sources[0]!], candidates: recorded.candidates.filter(candidate => candidate.source === "catalog") })
  await flush()
  expect([...node.querySelectorAll("[data-source-candidate]")].map(row => row.getAttribute("data-source-candidate"))).toEqual(recorded.candidates.map(candidate => candidate.id))
  calls[1]!.resolve(structuredClone(recorded))
  await flush()
  expect(node.querySelector("[data-source-failure]")).toBeNull()
  expect(node.querySelector("[data-source-retrying]")).toBeNull()
  expect([...node.querySelectorAll("[data-source-candidate]")].map(row => row.getAttribute("data-source-candidate"))).toEqual(recorded.candidates.map(candidate => candidate.id))
})

test("B5 AC-11 a changed query shows only its own results, never the previous query's", async () => {
  const [query, setQuery] = solid.createSignal("playwright")
  const pending = new Map<string, (answer: SourceSearchResultV1) => void>()
  const node = document.createElement("div")
  document.body.append(node)
  disposers.push(web.render(() => solid.createComponent(PluginSourceResults, { get query() { return query() }, search: (value) => new Promise(resolve => pending.set(value, resolve)), install: async () => ({ ok: false, code: "unknown-id", detail: "fixture" }), installedMenu: () => undefined }), node))
  await flush()
  pending.get("playwright")!(structuredClone(recorded))
  await flush()
  expect(node.querySelectorAll("[data-source-candidate]")).toHaveLength(recorded.candidates.length)
  setQuery("context7")
  await new Promise(resolve => setTimeout(resolve, 260))
  await flush()
  expect(node.querySelectorAll("[data-source-candidate]")).toHaveLength(0)
  expect(node.querySelector("[data-source-retrying]")).toBeNull()
})

test("B5 AC-11 no-match needs all five sources settled; one source still missing is not an empty search", async () => {
  const answer = structuredClone(recorded)
  answer.candidates = []
  answer.sources = answer.sources.slice(0, 4).map(source => ({ source: source.source, status: "ok" as const, matched: 0, skipped: 0 }))
  const node = mount({ search: async () => answer })
  await flush()
  expect(node.textContent).not.toContain("本次查询没有匹配条目")
})

test("B5 AC-13 a real Registry format failure shows its stage, reason, time and reference, and copies that redacted line", async () => {
  const failed = await registrySearch(registryPage("com.-xciv/explore")).searchSources("blender")
  const writes: string[] = []
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: async (text: string) => { writes.push(text) } } })
  const node = mount({ query: "blender", search: async () => failed })
  await flush()
  const notice = node.querySelector('[data-source-failure="mcp-registry"]')!
  expect(notice.textContent).toContain("官方 MCP")
  expect(notice.textContent).toContain("未能解析来源返回的内容，请重试。")
  // Collapsed by default: main's detail is not shown until the user asks for the diagnosis.
  expect(notice.textContent).not.toContain("Registry namespace is invalid")
  notice.querySelector<HTMLButtonElement>("[data-source-diagnose]")!.click()
  await flush()
  const line = notice.querySelector("[data-source-diagnostic]")!.textContent!
  expect(line).toMatch(new RegExp(`^来源 官方 MCP，阶段 校验返回内容，原因 Registry namespace is invalid，记录时刻 \\d{4}-\\d{2}-\\d{2}T[\\d:.]+Z，参考号 ${failed.searchId}`))
  notice.querySelector<HTMLButtonElement>("[data-source-copy]")!.click()
  await flush()
  expect(writes).toHaveLength(1)
  expect(line.startsWith(writes[0]!)).toBe(true)
  expect(writes[0]).not.toContain("blender")
  expect(notice.querySelector("[data-source-copy]")!.textContent).toContain("已复制脱敏诊断")
})
