// Under bun's types `typeof fetch` also carries Bun's `fetch.preconnect`; a test stub is only the call.
// This gives a stub the whole `typeof fetch` shape the same way upstream's tests do
// (packages/core/test/lib/effect.ts), so a stub stays checked against fetch's real call signature.
export function fetchStub(call: (input: string | URL | Request, init?: RequestInit) => Promise<Response>): typeof fetch {
  return Object.assign(call, { preconnect: fetch.preconnect })
}
