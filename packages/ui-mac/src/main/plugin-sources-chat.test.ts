// 对话里的市场搜索走到本进程的来源:工具与桥是 ext 的,来源与转发是旧端主进程的。
import { expect, test } from "bun:test"
import { createHubBridge, type HubPort } from "../../../ext/src/hub-bridge"
import { createHubTools } from "../../../ext/src/hub-tools"
import { buildSourcesSearchReply, parseCodePuppySidecarInbound } from "../../../ext/host/main/codepuppy-sidecar-messages"
import { fixtureFetch } from "../../test-fixtures/source-fetch"
import { createPluginSources } from "./plugin-sources"

function fakePort() {
  const sent: unknown[] = []
  const listeners: Array<(event: { data: unknown }) => void> = []
  const port: HubPort = { postMessage: (message) => void sent.push(message), on: (_event, listener) => void listeners.push(listener) }
  return { port, sent, deliver: (data: unknown) => listeners.forEach((listener) => listener({ data })) }
}
const searchTool = (port: HubPort) =>
  createHubTools(createHubBridge(port), { location: { directory: "/work/a" } } as never, async () => {}).find((tool) => tool.name === "codepuppy_hub_search")!

test("R14 chat search receives failed hung-source status within thirty seconds, before its bridge budget", async () => {
 const {jest}=await import("bun:test")
 let release!: (response:Response)=>void
 const stalled=new Promise<Response>(resolve=>{release=resolve})
 const fetching:Promise<Response>[]=[]
 const sources=createPluginSources({catalog:async()=>[],fetch:url=>{
  if(url.includes("raw.githubusercontent.com/openai"))return stalled
  const response=fixtureFetch(url);fetching.push(response);return response
 }})
 const wire=fakePort()
 const tool=searchTool(wire.port)
 jest.useFakeTimers()
 let output:Awaited<ReturnType<typeof tool.execute>>|undefined
 const pending=tool.execute({query:"context7"},{} as never).then(value=>{output=value})
 const request=parseCodePuppySidecarInbound(wire.sent[0])!
 if(request.type!=="codepuppy.sources.search.request")throw Error("wrong chat transport")
 const responding=sources.searchSources(request.query).then(result=>wire.deliver(buildSourcesSearchReply(request.id,{result})))
 try{
  // alpha-work#159 §4.7:清单先问香港转发入口(夹具回 404)再取原地址 —— 第二批请求在第一批落定后才发出,等到没有新请求为止。
  for(let seen=-1;seen!==fetching.length;){seen=fetching.length;await Promise.all(fetching);for(let n=0;n<60;n++)await Promise.resolve()}
  jest.advanceTimersByTime(30_000)
  for(let n=0;n<80;n++)await Promise.resolve()
  expect(output).toBeDefined()
  const result=JSON.parse(output!.content)
  expect(result.sources.find((source:{source:string})=>source.source==="codex-marketplace")).toMatchObject({status:"failed",reason:"network"})
  expect(result.candidates.some((candidate:{name:string})=>candidate.name==="context7")).toBe(true)
 }finally{release(await fixtureFetch("https://raw.githubusercontent.com/openai/plugins/main/.agents/plugins/marketplace.json"));await responding;await pending;jest.useRealTimers()}
})

test("R14 B11 chat search bounds each source while retaining full main results and status counts", async () => {
 const answer=await createPluginSources({catalog:async()=>[],fetch:fixtureFetch}).searchSources("")
 expect(answer.candidates.filter(candidate=>candidate.source==="claude-marketplace").length).toBeGreaterThan(25)
 const wire=fakePort()
 const pending=searchTool(wire.port).execute({query:""},{} as never)
 const request=parseCodePuppySidecarInbound(wire.sent[0])!
 if(request.type!=="codepuppy.sources.search.request")throw Error("wrong chat transport")
 wire.deliver(buildSourcesSearchReply(request.id,{result:answer}))
 const output=await pending
 const shown=JSON.parse(output.content) as typeof answer
 expect(shown.sources).toEqual(answer.sources)
 for(const status of answer.sources)
  expect(shown.candidates.filter(candidate=>candidate.source===status.source)).toEqual(answer.candidates.filter(candidate=>candidate.source===status.source).slice(0,25))
 expect(answer.candidates.filter(candidate=>candidate.source==="claude-marketplace").length).toBeGreaterThan(25)
 expect(output.metadata).toEqual({searchId:answer.searchId})
})
