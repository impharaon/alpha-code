import { afterEach, expect, test } from "bun:test"
import {
  emitMcpRuntimeEvent,
  mcpRuntimes,
  onMcpRuntimeEvent,
  publishMcpRuntime,
  type McpLocationRuntime,
  type McpRuntimeEvent,
  type McpTaskOwner,
  type McpTaskView,
} from "@opencode/util/codepuppy-mcp-runtime"
import { createMcpRuntimeClient, serveMcpRuntime } from "../../../ext/host/main/mcp-runtime-message"

const owner = (directory: string): McpTaskOwner => ({ serverKey: `key-${directory}`, taskId: "t1", sessionID: "ses_1", messageID: "msg_1", toolCallID: "call_1" })
const view = (directory: string): McpTaskView => ({
  owner: owner(directory),
  status: "working",
  transport: "connected",
  cancelRequested: false,
  revision: 1,
  presentation: { title: "Build report", serverName: "Reports" },
})

/** A Location runtime that records what reached it; only its own task is known to it. */
function location(directory: string, seen: string[]) {
  const runtime: McpLocationRuntime = {
    directory,
    isTakenBack: async (server) => server === `Reports ${directory}`,
    tasks: {
      list: async () => [view(directory)],
      cancel: async (asked) => {
        if (asked.serverKey !== `key-${directory}`) throw new Error("Unknown MCP task")
        seen.push(`cancel:${directory}`)
      },
    },
    apps: {
      toolView: async (server, tool) => (seen.push(`view:${directory}:${server}:${tool}`), { serverKey: `key-${directory}`, resourceUri: "ui://reports/view" }),
      resource: async () => undefined,
      toolIcons: async () => ({}),
      toolVisibility: async () => ["app"],
      callTool: (_key, _name, _args, signal) =>
        new Promise((_, reject) => signal.addEventListener("abort", () => (seen.push(`aborted:${directory}`), reject(new Error("aborted"))))),
      readResource: async () => ({ contents: [] }),
    },
    modelContext: async (owner, context) => void seen.push(`context:${directory}:${owner.sessionID}:${owner.viewId}:${JSON.stringify(context)}`),
    skills: { readRoot: async () => (directory === "/b" ? new TextEncoder().encode("root") : undefined) },
  }
  return runtime
}

const unpublish: (() => void)[] = []
afterEach(() => {
  while (unpublish.length) unpublish.pop()!()
})

/** Main's client and the sidecar's server joined the way parentPort joins them: every message is structured-cloned. */
function wired() {
  const events: McpRuntimeEvent[] = []
  let server: ReturnType<typeof serveMcpRuntime> | undefined
  const client = createMcpRuntimeClient((message) => server!.receive(structuredClone(message)), (event) => events.push(event))
  server = serveMcpRuntime({ runtimes: mcpRuntimes, subscribe: onMcpRuntimeEvent, post: (message) => client.receive(structuredClone(message)) })
  return { client, server, events }
}

test("requests reach the published Locations: tasks from all of them, app calls only the named project's", async () => {
  const seen: string[] = []
  unpublish.push(publishMcpRuntime(location("/a", seen)), publishMcpRuntime(location("/b", seen)))
  const { client, server } = wired()
  expect((await client.request<McpTaskView[]>({ op: "tasks.list", sessionID: "ses_1" })).map((task) => task.owner.serverKey)).toEqual(["key-/a", "key-/b"])
  expect(await client.request({ op: "apps.toolView", directory: "/b", server: "Reports", tool: "show" })).toEqual({ serverKey: "key-/b", resourceUri: "ui://reports/view" })
  const takenBack = (directory: string) => client.request({ op: "servers.isTakenBack", directory, server: "Reports /b" })
  expect([await takenBack("/a"), await takenBack("/b")]).toEqual([false, true])
  await client.request({ op: "tasks.cancel", owner: owner("/b") })
  expect(seen).toEqual(["view:/b:Reports:show", "cancel:/b"])
  await expect(client.request({ op: "apps.toolView", directory: "/elsewhere", server: "Reports", tool: "show" })).rejects.toThrow("not open in the engine")
  await expect(client.request({ op: "tasks.cancel", owner: owner("/gone") })).rejects.toThrow("Unknown MCP task")
  const bytes = await client.request<Uint8Array>({ op: "skills.readRoot", ref: { scope: { kind: "global" }, serverKey: "k", uri: "skill://x/SKILL.md" } })
  expect(new TextDecoder().decode(bytes)).toBe("root")
  server.close()
})

test("aborting a call on main stops it in the engine, and engine task changes reach main", async () => {
  const seen: string[] = []
  unpublish.push(publishMcpRuntime(location("/a", seen)))
  const { client, server, events } = wired()
  const controller = new AbortController()
  const call = client.request(
    { op: "apps.callTool", directory: "/a", owner: { serverKey: "key-/a", sessionID: "ses_1", toolCallID: "call_1" }, name: "refresh", args: {} },
    controller.signal,
  )
  await Bun.sleep(0)
  controller.abort()
  await expect(call).rejects.toThrow("aborted")
  await Bun.sleep(0)
  expect(seen).toEqual(["aborted:/a"])
  emitMcpRuntimeEvent({ type: "mcp.task.changed", directory: "/a", task: { ...view("/a"), status: "completed", revision: 2 } })
  expect(events).toEqual([{ type: "mcp.task.changed", directory: "/a", task: { ...view("/a"), status: "completed", revision: 2 } }])
  // #1886 r6: closes reach main; model context reaches only the named project's Location.
  emitMcpRuntimeEvent({ type: "mcp.server.closed", directory: "/a", serverKey: "key-/a" })
  emitMcpRuntimeEvent({ type: "mcp.location.closed", directory: "/a" })
  expect(events.slice(1)).toEqual([{ type: "mcp.server.closed", directory: "/a", serverKey: "key-/a" }, { type: "mcp.location.closed", directory: "/a" }])
  await client.request({ op: "apps.modelContext", directory: "/a", sessionID: "ses_1", viewId: "v1", context: { content: "x" } })
  expect(seen.at(-1)).toBe(`context:/a:ses_1:v1:{"content":"x"}`)
  server.close()
  emitMcpRuntimeEvent({ type: "mcp.task.changed", directory: "/a", task: view("/a") })
  expect(events).toHaveLength(3)
})

test("a stopped engine answers every waiter with an error, never with a result", async () => {
  const pending = createMcpRuntimeClient(() => {}, () => {})
  const waiting = pending.request({ op: "tasks.list", sessionID: "ses_1" })
  pending.close()
  await expect(waiting).rejects.toThrow("The engine stopped.")
  await expect(pending.request({ op: "tasks.list", sessionID: "ses_1" })).rejects.toThrow("not running")
  // Foreign messages are left for the next receiver.
  expect(pending.receive({ type: "codepuppy.skill-consent.reply", id: 1 })).toBe(false)
})
