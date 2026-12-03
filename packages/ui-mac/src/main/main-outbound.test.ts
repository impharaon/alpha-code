import { expect, test } from "bun:test"
import { mainOutboundFetch, setMainOutboundFetch } from "./main-outbound"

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
