import { expect, test } from "bun:test"
import type { McpViewState } from "../shared/mcp-app"
import { createMcpAppHost, mcpAppDocumentCsp, validateMcpAppOrigins, type McpAppCarrier } from "./mcp-app-host"

test("declared origins keep only exact public https origins", () => {
  const result = validateMcpAppOrigins([
    "https://api.example.com", "https://cdn.example.com:8443/", "https://api.example.com",
    "https://*.example.com", "http://api.example.com", "https://user:pw@api.example.com", "https://api.example.com/path",
    "https://api.example.com?x=1", "https://127.0.0.1", "https://10.0.0.2", "https://[::1]", "https://localhost",
    "https://printer.local", "wss://api.example.com", 42,
  ])
  expect(result.origins).toEqual(["https://api.example.com", "https://cdn.example.com:8443"])
  expect(result.rejected).toBe(12)
  expect(validateMcpAppOrigins(undefined)).toEqual({ origins: [], rejected: 0 })
})

test("app document CSP interpolates only validated origins and denies frames and base", () => {
  const none = mcpAppDocumentCsp({ connectOrigins: [], resourceOrigins: [] })
  expect(none).toContain("connect-src 'none';")
  expect(none).toContain("frame-src 'none'; object-src 'none'; base-uri 'none'")
  const some = mcpAppDocumentCsp({ connectOrigins: ["https://api.example.com"], resourceOrigins: ["https://cdn.example.com"] })
  expect(some).toContain("connect-src https://api.example.com;")
  for (const directive of ["script-src", "style-src", "img-src", "font-src", "media-src"]) expect(some).toMatch(new RegExp(`${directive} [^;]*https://cdn\\.example\\.com;`))
})

function fixture() {
  const opened: Array<Parameters<McpAppCarrier["open"]>[0]> = []
  const closed: string[] = []
  const published: McpViewState[] = []
  const carrier: McpAppCarrier = { open: async (input) => { opened.push(input) }, setBounds: () => {}, close: async (id) => { closed.push(id) } }
  const host = createMcpAppHost(carrier, (view) => published.push(view))
  const open = (csp?: object) => host.open({ owner: { serverKey: "s", sessionID: "ses", toolCallID: "t" }, resourceUri: "ui://chart", title: "Chart", serverName: "Srv", html: "<p>", csp })
  return { host, opened, closed, published, open }
}

test("each view gets distinct shell and app origins on the fixed scheme", async () => {
  const f = fixture()
  await f.open(); await f.open()
  const [a, b] = f.opened.map(item => item.policy)
  expect(a!.shellOrigin).toMatch(/^codepuppy-mcp-app:\/\/shell-[0-9a-f-]{36}$/)
  expect(a!.appOrigin).toBe(a!.shellOrigin.replace("shell-", "app-") as typeof a.appOrigin)
  expect(new Set([a!.shellOrigin, a!.appOrigin, b!.shellOrigin, b!.appOrigin]).size).toBe(4)
})

test("blocked requests and invalid declarations raise a notice that dismiss clears", async () => {
  const f = fixture()
  const reply = await f.open({ connectDomains: ["https://*.evil.com"] })
  if (!reply.ok) throw new Error("open failed")
  expect(reply.view.notice?.reason).toBe("request-denied")
  const dismissed = f.host.dismissNotice(reply.viewId)
  expect(dismissed).toMatchObject({ ok: true })
  expect(dismissed.ok && dismissed.view.notice).toBeUndefined()
  f.opened[0]!.blocked("https://tracker.example/?token=secret")
  expect(f.published.at(-1)?.notice?.message).not.toContain("secret")
})

test("closed views reject late messages and further actions; a reopened view has a new generation", async () => {
  const f = fixture()
  const first = await f.open()
  if (!first.ok) throw new Error("open failed")
  const generation = f.host.generationOf(first.viewId)!
  expect(f.host.accepts(first.viewId, generation)).toBe(true)
  expect(await f.host.close(first.viewId)).toMatchObject({ ok: true, view: { status: "closed" } })
  expect(f.closed).toEqual([first.viewId])
  expect(f.host.accepts(first.viewId, generation)).toBe(false)
  expect(f.host.setBounds(first.viewId, { x: 0, y: 0, width: 1, height: 1 })).toEqual({ ok: false, reason: "view-closed" })
  const second = await f.open()
  if (!second.ok) throw new Error("open failed")
  expect(f.host.accepts(second.viewId, generation)).toBe(false)
  await f.host.closeOwnedBy(owner => owner.sessionID === "ses")
  expect(f.host.generationOf(second.viewId)).toBeUndefined()
})

import { createMcpAppBridge, type McpAppServices } from "./mcp-app-bridge"
import { parseMcpViewAction } from "./mcp-app-host"

function bridgeFixture(visibility: readonly ("model" | "app")[] | undefined = undefined) {
  const sent: any[] = []
  const calls: string[] = []
  const contexts: unknown[] = []
  const sizes: unknown[] = []
  const services: McpAppServices = {
    resource: async () => undefined,
    toolVisibility: async () => visibility,
    callTool: async (serverKey, name) => { calls.push(`${serverKey}:${name}`); return { content: [] } },
    readResource: async (serverKey, uri) => { calls.push(`${serverKey}:${uri}`); return { contents: [] } },
    setModelContext: (_owner, context) => contexts.push(context),
  }
  const bridge = createMcpAppBridge({
    owner: { serverKey: "srv", sessionID: "ses", toolCallID: "t" }, services, send: (message) => sent.push(message),
    host: { protocolVersion: "2026-01-26", hostInfo: { name: "Code Puppy", version: "1" }, hostContext: () => ({ theme: "dark" }), maxSize: () => ({ width: 300, height: 200 }), resize: (size) => sizes.push(size) },
  })
  const rpc = (id: number, method: string, params?: unknown) => bridge.receive({ jsonrpc: "2.0", id, method, params })
  return { bridge, sent, calls, contexts, sizes, rpc }
}

test("bridge answers the closed method table and rejects everything else", async () => {
  const f = bridgeFixture()
  await f.rpc(1, "ui/initialize", {})
  await f.rpc(2, "ping")
  await f.rpc(3, "tools/call", { name: "chart", arguments: { range: "7d" } })
  await f.rpc(4, "resources/read", { uri: "ui://chart/data" })
  await f.rpc(5, "ui/update-model-context", { content: "a" })
  await f.rpc(6, "ui/update-model-context", { content: "b" })
  await f.rpc(7, "shell/exec", {})
  await f.rpc(8, "tools/call", { arguments: {} })
  expect(f.sent[0]).toMatchObject({ id: 1, result: { protocolVersion: "2026-01-26", hostContext: { theme: "dark" } } })
  expect(f.sent[1]).toEqual({ jsonrpc: "2.0", id: 2, result: {} })
  expect(f.calls).toEqual(["srv:chart", "srv:ui://chart/data"])
  expect(f.contexts).toEqual([{ content: "a" }, { content: "b" }])
  expect(f.sent[6]).toMatchObject({ id: 7, error: { code: -32601 } })
  expect(f.sent[7]).toMatchObject({ id: 8, error: { code: -32602 } })
})

test("model-only tools are denied to the view", async () => {
  const f = bridgeFixture(["model"])
  await f.rpc(1, "tools/call", { name: "secret" })
  expect(f.calls).toEqual([])
  expect(f.sent[0]).toMatchObject({ id: 1, error: { code: -32000, data: { reason: "denied" } } })
})

test("tool data waits for initialized, sizes are clamped and coalesced, teardown drops late work", async () => {
  const f = bridgeFixture()
  expect(f.bridge.notify("ui/notifications/tool-input", { arguments: {} })).toBe(false)
  await f.bridge.receive({ jsonrpc: "2.0", method: "ui/notifications/initialized" })
  expect(f.bridge.notify("ui/notifications/tool-input", { arguments: {} })).toBe(true)
  await f.bridge.receive({ jsonrpc: "2.0", method: "ui/notifications/size-changed", params: { width: 999, height: 50 } })
  await f.bridge.receive({ jsonrpc: "2.0", method: "ui/notifications/size-changed", params: { width: 120, height: 9999 } })
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(f.sizes).toEqual([{ width: 120, height: 200 }])
  f.bridge.teardown()
  expect(f.sent.at(-1)).toMatchObject({ method: "ui/resource-teardown" })
  const count = f.sent.length
  await f.rpc(9, "ping")
  expect(f.bridge.notify("ui/notifications/tool-result", {})).toBe(false)
  expect(f.sent).toHaveLength(count)
})

test("view actions from the renderer are parsed strictly", () => {
  expect(parseMcpViewAction({ action: "open", owner: { serverKey: "s", sessionID: "a", toolCallID: "t" }, resourceUri: "ui://x" })).toMatchObject({ action: "open" })
  expect(parseMcpViewAction({ action: "open", owner: { serverKey: "s", sessionID: "a", toolCallID: "t" }, resourceUri: "https://x" })).toBeUndefined()
  expect(parseMcpViewAction({ action: "bounds", viewId: "v", bounds: { x: 1.4, y: 0, width: 10, height: 10 } })).toEqual({ action: "bounds", viewId: "v", bounds: { x: 1, y: 0, width: 10, height: 10 } })
  expect(parseMcpViewAction({ action: "bounds", viewId: "v", bounds: { x: 0, y: 0, width: -1, height: 1 } })).toBeUndefined()
  expect(parseMcpViewAction({ action: "close", viewId: "v" })).toEqual({ action: "close", viewId: "v" })
  expect(parseMcpViewAction({ action: "eval", viewId: "v" })).toBeUndefined()
})
