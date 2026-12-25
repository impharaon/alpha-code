import { expect, test } from "bun:test"
import type { McpViewOwner } from "../shared/mcp-app"
import type { McpRuntimeRequest } from "../../../ext/host/main/mcp-runtime-message"
import { createMcpAppServices, mcpAppBindingKey, mcpToolIconsOf } from "./mcp-app-services"

// #1886 r6 Major 2: every App call goes to the Location of the view's own project. Red if a second project that uses the
// same serverKey could take over the first project's view (the old global serverKey → directory map).
test("two projects on the same serverKey each reach only their own Location", async () => {
  const requests: McpRuntimeRequest[] = []
  const services = createMcpAppServices(() => ({ request: async <T,>(request: McpRuntimeRequest) => (requests.push(request), undefined as T) }))
  const a: McpViewOwner = { directory: "/a", serverKey: "shared", sessionID: "ses_a", toolCallID: "call_a" }
  const b: McpViewOwner = { directory: "/b", serverKey: "shared", sessionID: "ses_b", toolCallID: "call_b" }
  const signal = new AbortController().signal
  await services.callTool(b, "refresh", { x: 1 }, signal)
  await services.callTool(a, "refresh", {}, signal)
  await services.readResource(a, "ui://data", signal)
  await services.setModelContext(a, "view-a", { content: "x" })
  expect(requests).toEqual([
    { op: "apps.callTool", directory: "/b", owner: { serverKey: "shared", sessionID: "ses_b", toolCallID: "call_b" }, name: "refresh", args: { x: 1 } },
    { op: "apps.callTool", directory: "/a", owner: { serverKey: "shared", sessionID: "ses_a", toolCallID: "call_a" }, name: "refresh", args: {} },
    { op: "apps.readResource", directory: "/a", serverKey: "shared", uri: "ui://data" },
    { op: "apps.modelContext", directory: "/a", sessionID: "ses_a", viewId: "view-a", context: { content: "x" } },
  ])
  expect(mcpAppBindingKey("/a", "shared")).not.toBe(mcpAppBindingKey("/b", "shared"))
  await expect(createMcpAppServices(() => undefined).callTool(a, "refresh", {}, signal)).rejects.toThrow("no longer connected")
})

// #1886 r6 Major 8: only validated inline raster icons leave main; remote, file and SVG icons are dropped per icon.
test("tool icons pass through the safe-icon entry: unsafe sources are dropped, the theme match is preferred", () => {
  const png = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="
  const icons = mcpToolIconsOf(
    "srv",
    {
      chart: [{ src: "https://cdn.example.com/chart.png" }, { src: png, mimeType: "image/png", theme: "light" }, { src: png, theme: "dark" }],
      remoteOnly: [{ src: "https://cdn.example.com/x.png" }, { src: "file:///etc/passwd" }],
      svg: [{ src: "data:image/svg+xml;base64,PHN2Zz48c2NyaXB0Lz48L3N2Zz4=" }],
    },
    "dark",
  )
  expect(icons).toEqual({ chart: { src: png, mimeType: "image/png", theme: "dark" } })
  expect(mcpToolIconsOf("srv", "not a map", "light")).toEqual({})
})
