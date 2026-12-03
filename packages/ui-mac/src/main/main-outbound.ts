// Main installs its transport at the composition root. This module also belongs to Node/sidecar
// import closures, so it must never import Electron or authentication services.
let transport: typeof fetch | undefined
export function setMainOutboundFetch(next: typeof fetch): void { transport = next }
export const mainOutboundFetch = ((input: string | URL | Request, init?: RequestInit) =>
  (transport ?? fetch)(input, init)) as typeof fetch

type OutboundResponse = {
  statusCode: number
  statusMessage: string
  headers: Record<string, string | string[]>
  on(event: "data", listener: (chunk: Buffer | Uint8Array) => void): unknown
  on(event: "end" | "aborted", listener: () => void): unknown
  on(event: "error", listener: (error: Error) => void): unknown
}

type OutboundRequest = {
  on(event: "error", listener: (error: Error) => void): unknown
  on(event: "redirect", listener: (status: number, method: string, location: string, headers: Record<string, string | string[]>) => void): unknown
  on(event: "response", listener: (response: OutboundResponse) => void): unknown
  abort(): void
  end(data?: Buffer): void
}

/** Chromium's fetch cancels manual redirects. ClientRequest exposes their status and headers first. */
export function electronMainOutboundFetch<Session>(net: {
  fetch(input: string | Request, init?: RequestInit): Promise<Response>
  request(options: { url: string; method: string; headers: Record<string, string>; session: Session; redirect: "manual"; credentials: "omit" }): OutboundRequest
}, session: Session): typeof fetch {
  return (async (input: string | URL | Request, init?: RequestInit) => {
    if ((init?.redirect ?? (input instanceof Request ? input.redirect : undefined)) !== "manual")
      return net.fetch(input instanceof URL ? input.toString() : input, { ...init, credentials: "omit" })
    const request = new Request(input, init)
    request.signal.throwIfAborted()
    return new Promise<Response>((resolve, reject) => {
      const native = net.request({ url: request.url, method: request.method, headers: Object.fromEntries(request.headers), session, redirect: "manual", credentials: "omit" })
      let finished = false
      let body: ReadableStreamDefaultController<Uint8Array> | undefined
      const cleanup = () => request.signal.removeEventListener("abort", abort)
      const fail = (error: unknown) => {
        if (finished) return
        finished = true
        cleanup()
        body?.error(error)
        reject(error)
      }
      const abort = () => { fail(request.signal.reason); native.abort() }
      native.on("error", fail)
      native.on("redirect", (status, _method, location, headers) => {
        if (finished) return
        finished = true
        cleanup()
        const responseHeaders = electronResponseHeaders(headers)
        if (!responseHeaders.has("location")) responseHeaders.set("location", location)
        resolve(new Response(null, { status, headers: responseHeaders }))
        // Not calling followRedirect cancels the native request; its expected error is already handled.
      })
      native.on("response", response => {
        if (finished) return
        const stream = new ReadableStream<Uint8Array>({
          start(controller) {
            body = controller
            response.on("data", chunk => { if (!finished) controller.enqueue(chunk) })
            response.on("end", () => { if (finished) return; finished = true; cleanup(); controller.close() })
            response.on("error", fail)
            response.on("aborted", () => fail(new Error("response aborted")))
          },
          cancel() { finished = true; cleanup(); native.abort() },
        })
        resolve(new Response(request.method === "HEAD" || [204, 205, 304].includes(response.statusCode) ? null : stream, { status: response.statusCode, statusText: response.statusMessage, headers: electronResponseHeaders(response.headers) }))
      })
      request.signal.addEventListener("abort", abort, { once: true })
      if (request.signal.aborted) { abort(); return }
      if (!request.body) { native.end(); return }
      void request.arrayBuffer().then(bytes => { if (!finished) native.end(Buffer.from(bytes)) }, fail)
    })
  }) as typeof fetch
}

function electronResponseHeaders(values: Record<string, string | string[]>): Headers {
  const headers = new Headers()
  Object.entries(values).forEach(([name, value]) => {
    for (const part of Array.isArray(value) ? value : [value]) headers.append(name, part)
  })
  return headers
}
