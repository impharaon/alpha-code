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
  expect(f.host.dismissNotice(reply.viewId)).toMatchObject({ ok: true, view: { notice: undefined } })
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
