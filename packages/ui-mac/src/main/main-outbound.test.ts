import { expect, test } from "bun:test"
import { mainOutboundFetch, setMainOutboundFetch, electronMainOutboundFetch } from "./main-outbound"
import { EventEmitter } from "node:events"

test("outbound transport replaces live routing and preserves cancellation, headers, redirects and streaming", async () => {
  const calls: { label: string; init?: RequestInit }[] = []
  const signal = new AbortController().signal
  const transport = (label: string) => (async (_input: string | URL | Request, init?: RequestInit) => {
    calls.push({ label, init })
    return new Response(new ReadableStream({ start(controller) { controller.enqueue(new TextEncoder().encode("data: " + label + "\n\n")); controller.close() } }))
  }) as typeof fetch
  try {
    setMainOutboundFetch(transport("env"))
    expect(await (await mainOutboundFetch("https://example.test", { signal, redirect: "manual", headers: { "x-custom": "kept" } })).text()).toBe("data: env\n\n")
    setMainOutboundFetch(transport("system"))
    expect(await (await mainOutboundFetch("https://example.test", { signal, redirect: "error" })).text()).toBe("data: system\n\n")
    expect(calls.map(call => call.label)).toEqual(["env", "system"])
    expect(calls[0]!.init).toEqual({ signal, redirect: "manual", headers: { "x-custom": "kept" } })
    expect(calls[1]!.init?.signal).toBe(signal)
    expect(calls[1]!.init?.redirect).toBe("error")
  } finally { setMainOutboundFetch(((input, init) => fetch(input, init)) as typeof fetch) }
})

test("Electron manual redirects return the 302 Location and aborts cancel the native request", async () => {
  // Electron ClientRequest's documented redirect event: status, method, URL, responseHeaders.
  const calls: Electron.ClientRequestConstructorOptions[] = []
  let aborted = 0
  const native = new EventEmitter()
  Object.assign(native, {
    end() { queueMicrotask(() => native.emit("redirect", 302, "GET", "https://release-assets.githubusercontent.com/asset", { location: ["https://release-assets.githubusercontent.com/asset"], "x-response": ["kept"] })) },
    abort() { aborted++ },
  })
  const session = {} as Electron.Session
  const transport = electronMainOutboundFetch({
    fetch: async () => { throw new Error("net.fetch cannot return manual redirects") },
    request: (options) => { calls.push(options as Electron.ClientRequestConstructorOptions); return native as Electron.ClientRequest },
  }, session)
  const response = await transport("https://github.com/releases/asset", { redirect: "manual", headers: { "x-custom": "kept" } })
  expect(response.status).toBe(302)
  expect(response.headers.get("location")).toBe("https://release-assets.githubusercontent.com/asset")
  expect(response.headers.get("x-response")).toBe("kept")
  expect(calls[0]).toMatchObject({ redirect: "manual", session, credentials: "omit", headers: { "x-custom": "kept" } })
  native.removeAllListeners()
  Object.assign(native, { end() {} })
  const controller = new AbortController()
  const pending = transport("https://github.com/releases/asset", { redirect: "manual", signal: controller.signal })
  controller.abort(new Error("cancel download"))
  await expect(pending).rejects.toThrow("cancel download")
  expect(aborted).toBeGreaterThan(0)
})
