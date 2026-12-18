import { expect, test } from "bun:test"
import type { Session, WebContents } from "electron"
import { hardenPreviewContents, hardenPreviewSession, menuAcceleratorSignatures, previewAppShortcut } from "./preview-isolation"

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

// alpha-code#2000 11h:预览里的应用级快捷键转发判定(rail-preview-host 用它)。
test("preview shortcut forwarding skips page editing and the accelerators the native menu already fires", () => {
  const mac = menuAcceleratorSignatures("macos")
  const press = (input: object, owned = mac) => previewAppShortcut({ type: "keyDown", ...input }, owned)
  expect(press({ meta: true, key: "k", code: "KeyK" })).toEqual({ key: "k", code: "KeyK", ctrlKey: false, metaKey: true, shiftKey: false, altKey: false })
  expect(press({ meta: true, key: "1", code: "Digit1" })).toBeDefined()
  expect(press({ meta: true, key: "b", code: "KeyB" })).toBeDefined()
  expect(press({ meta: true, shift: true, key: "B", code: "KeyB" })).toBeDefined()
  for (const key of ["c", "v", "x", "a", "z", "y"]) expect(press({ meta: true, key })).toBeUndefined()
  expect(press({ key: "k" })).toBeUndefined()
  expect(press({ meta: true, key: "k", isAutoRepeat: true })).toBeUndefined()
  expect(press({ type: "keyUp", meta: true, key: "k" })).toBeUndefined()
  // 已发布菜单自己会触发的:⌘, / ⇧⌘S / ⌘O / ⇧⌘N —— 转了就跑两次(退休的菜单项不在表里)
  for (const input of [
    { meta: true, key: ",", code: "Comma" },
    { meta: true, shift: true, key: "S", code: "KeyS" },
    { meta: true, key: "o", code: "KeyO" },
    { meta: true, shift: true, key: "N", code: "KeyN" },
  ]) expect({ input, forwarded: press(input) !== undefined }).toEqual({ input, forwarded: false })
  // 同样的键在菜单没认领的集合里就转(证明上面的跳过来自菜单表,不是别的条件)
  expect(press({ meta: true, key: ",", code: "Comma" }, new Set())).toBeDefined()
  expect(menuAcceleratorSignatures(null).size).toBe(0)
})
