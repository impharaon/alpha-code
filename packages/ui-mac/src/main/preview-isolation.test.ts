import { expect, test } from "bun:test"
import type { Session, WebContents } from "electron"
import { hardenPreviewContents, hardenPreviewSession } from "./preview-isolation"

const network = { shellOrigin: "codepuppy-mcp-app://shell-1", appOrigin: "codepuppy-mcp-app://app-1", connectOrigins: ["https://api.example.com"], resourceOrigins: ["https://cdn.example.com"] } as const

function fakeSession() {
  const hooks: Record<string, (details: any, callback: (result: any) => void) => void> = {}
  const session = {
    setPermissionRequestHandler() {}, setPermissionCheckHandler() {}, setDevicePermissionHandler() {}, on() {},
    webRequest: {
      onBeforeRequest: (fn: any) => { hooks.request = fn },
      onBeforeSendHeaders: (fn: any) => { hooks.send = fn },
      onHeadersReceived: (fn: any) => { hooks.receive = fn },
    },
  } as unknown as Session
  const run = (hook: string, details: object) => { let out: any; hooks[hook]!(details, (result) => { out = result }); return out }
  return { session, run }
}

test("mcp-app session allows only its own hosts and declared origins by request type", () => {
  const blocked: string[] = []
  const f = fakeSession()
  hardenPreviewSession(f.session, { kind: "mcp-app", scheme: "codepuppy-mcp-app", packaged: true, network, blocked: url => blocked.push(url) })
  const cancel = (url: string, resourceType: string) => f.run("request", { url, resourceType }).cancel
  expect(cancel("codepuppy-mcp-app://app-1/", "subFrame")).toBe(false)
  expect(cancel("codepuppy-mcp-app://app-2/", "subFrame")).toBe(true)
  expect(cancel("https://api.example.com/data", "xhr")).toBe(false)
  expect(cancel("https://api.example.com/x.js", "script")).toBe(true)
  expect(cancel("https://cdn.example.com/x.js", "script")).toBe(false)
  expect(cancel("https://cdn.example.com/data", "xhr")).toBe(true)
  expect(cancel("https://cdn.example.com/", "subFrame")).toBe(true)
  expect(cancel("file:///etc/passwd", "image")).toBe(true)
  expect(blocked).toHaveLength(5)
})

test("mcp-app session strips credentials from requests and cookies from responses", () => {
  const f = fakeSession()
  hardenPreviewSession(f.session, { kind: "mcp-app", scheme: "codepuppy-mcp-app", packaged: true, network, blocked: () => {} })
  expect(f.run("send", { requestHeaders: { Cookie: "a", Authorization: "b", "Proxy-Authorization": "c", Referer: "d", Accept: "e" } }).requestHeaders).toEqual({ Accept: "e" })
  expect(f.run("receive", { responseHeaders: { "Set-Cookie": ["x"], "Content-Type": ["y"] } }).responseHeaders).toEqual({ "Content-Type": ["y"] })
})

test("mcp-app contents allow only the app iframe to its exact origin", () => {
  const handlers: Record<string, (event: any) => void> = {}
  const contents = { setWindowOpenHandler() {}, on: (name: string, fn: any) => { handlers[name] = fn } } as unknown as WebContents
  hardenPreviewContents(contents, "mcp-app", network)
  const prevented = (url: string, isMainFrame: boolean) => { let p = false; handlers["will-frame-navigate"]!({ url, isMainFrame, preventDefault: () => { p = true } }); return p }
  expect(prevented("codepuppy-mcp-app://app-1/", false)).toBe(false)
  expect(prevented("codepuppy-mcp-app://app-1/", true)).toBe(true)
  expect(prevented("https://evil.example/", false)).toBe(true)
})
