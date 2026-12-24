// OpenCode 2.6.7 answers before a folder's plugins are there (upstream bcaf561d94). The reply shapes are the engine's own: `RpcError`
// from packages/protocol/src/errors.ts and the `{ location, data }` list of packages/protocol/src/groups/plugin.ts.
import { expect, test } from "bun:test"
import { fetchPluginRpc, pluginsLoaded } from "./engine-plugins-loaded"

const RPC = new URL("http://127.0.0.1:4096/api/rpc/codepuppy.tool-policy/setRecord")
const unavailable = () => Response.json({ _tag: "RpcError", type: "rpc.unavailable", message: "RPC is unavailable" }, { status: 400 })

/** An engine whose folder lists its plugins from the `loadedAt`-th list request on. */
function engine(loadedAt: number, answer = () => Response.json({ output: "written" })) {
  const seen: string[] = []
  let lists = 0
  const fetch = (async (url: URL, init?: RequestInit) => {
    seen.push(`${init?.method ?? "GET"} ${url.pathname} ${new Headers(init?.headers).get("x-opencode-directory")}`)
    if (url.pathname === "/api/plugin") return Response.json({ location: {}, data: ++lists >= loadedAt ? [{ id: "codepuppy.ext" }] : [] })
    return lists >= loadedAt ? answer() : unavailable()
  }) as unknown as typeof globalThis.fetch
  return { seen, fetch }
}
const init = { method: "POST", headers: { "x-opencode-directory": "%2Fw" }, body: "{}" }

test("a call to a folder still loading its plugins reaches the plugin once they are there", async () => {
  const cold = engine(3)
  expect(await (await fetchPluginRpc(cold.fetch, RPC, init)).json()).toEqual({ output: "written" })
  const list = "GET /api/plugin %2Fw"
  const call = `POST ${RPC.pathname} %2Fw`
  expect(cold.seen).toEqual([call, list, list, list, call])
})

test("a plugin that is loaded and still has no such RPC is reported as it is", async () => {
  const missing = engine(1, unavailable)
  const response = await fetchPluginRpc(missing.fetch, RPC, init)
  expect(response.status).toBe(400)
  expect(await response.json()).toMatchObject({ type: "rpc.unavailable" })
})

test("any other refusal is never sent twice", async () => {
  const refused = engine(0, () => Response.json({ _tag: "RpcError", type: "write-failed", message: "x" }, { status: 400 }))
  expect((await fetchPluginRpc(refused.fetch, RPC, init)).status).toBe(400)
  expect(refused.seen).toHaveLength(1)
})

test("the wait ends on an unreadable list, at its limit, and when the caller gives up", async () => {
  await pluginsLoaded(() => Promise.reject(new Error("engine gone")))
  let asked = 0
  const never = async () => (asked++, { data: [] })
  await pluginsLoaded(never, undefined, 60)
  expect(asked).toBeGreaterThan(0)
  asked = 0
  await pluginsLoaded(never, AbortSignal.abort())
  expect(asked).toBe(0)
})
